import { describe, expect, test } from "bun:test";
import { ProxyAuth } from "../src/auth.ts";
import type { Challenge } from "../src/auth.ts";
import type { LeaseState, Link } from "../src/native/pairing.ts";
import type { DesktopStatus } from "../src/native/protocol.ts";
import { ChromiumPlatform, RememberedLogins, chromiumProblem, pacScript, pickHost } from "../src/platform/chromium.ts";
import { answerRequest, isLocal, proxyLoginHeader } from "../src/platform/firefox.ts";
import { decide } from "../src/route.ts";
import type { ProxyRoute, Route } from "../src/route.ts";
import { CONNECTED_SE, DISCONNECTED, MemoryStore } from "./fakes.ts";

const LOGIN = { username: "alice", password: "s3cret" };
const PROXY: ProxyRoute = {
  kind: "proxy",
  scheme: "http",
  host: "gate.example.com",
  port: 7000,
  login: LOGIN,
};

const paired = (desktop: DesktopStatus): Link => ({
  state: "paired",
  desktop,
  countries: ["DE", "SE"],
});
const LEASE: LeaseState = {
  state: "open",
  lease: { id: "1", country: "DE", host: "127.0.0.1", port: 49_731, username: "k3v9", password: "b1" },
};

describe("a country of the desktop app", () => {
  const route = (country: "DE" | "SE", link: Link, lease: LeaseState = { state: "none" }) =>
    decide({
      choice: { via: "desktop", country },
      own: null,
      link,
      lease,
      leaseScheme: "http",
    });

  test("needs no second proxy when the desktop tunnel is already there", () => {
    expect(route("SE", paired(CONNECTED_SE))).toEqual({
      route: { kind: "direct" },
      situation: { kind: "desktop" },
      lend: null,
    });
  });

  test("keeps the desktop tunnel when websites see another country, and says which", () => {
    expect(route("SE", paired({ ...CONNECTED_SE, seen: "BE" }))).toEqual({
      route: { kind: "direct" },
      situation: { kind: "desktop", seen: "BE" },
      lend: null,
    });
  });

  test("goes through its own port when the desktop is elsewhere", () => {
    const { route: chosen, situation, lend } = route("DE", paired(CONNECTED_SE), LEASE);
    expect(chosen).toEqual({
      kind: "proxy",
      scheme: "http",
      host: "127.0.0.1",
      port: 49_731,
      login: { username: "k3v9", password: "b1" },
    });
    expect([situation.kind, lend]).toEqual(["connected", "DE"]);
  });

  test("gets no direct route from a desktop that covers less than the whole device", () => {
    const partial: Array<DesktopStatus> = [
      { protection: "proxy_aware_apps_only", country: "SE" },
      { protection: "blocking", country: null },
      DISCONNECTED,
    ];
    for (const desktop of partial) {
      expect(route("SE", paired(desktop)).route.kind).toBe("blocked");
    }
  });

  test("stays blocked while the port opens, and when it cannot", () => {
    const reason = "No proxy is set up for Germany.";
    const leases: Array<LeaseState> = [
      { state: "none" },
      { state: "opening", country: "DE" },
      { state: "failed", country: "DE", reason },
    ];
    const results = leases.map((lease) => route("DE", paired(DISCONNECTED), lease));
    expect(results.map((result) => result.route.kind)).toEqual(["blocked", "blocked", "blocked"]);
    expect(results.at(-1)?.situation).toEqual({ kind: "blocked", reason });
  });

  test("never uses the port of another country", () => {
    expect(route("SE", paired(DISCONNECTED), LEASE).route.kind).toBe("blocked");
  });

  test("stays blocked without the desktop app", () => {
    const links: Array<Link> = [
      { state: "idle" },
      { state: "connecting" },
      { state: "lost", reason: "The desktop app stopped." },
    ];
    for (const link of links) {
      expect(route("SE", link, LEASE).route.kind).toBe("blocked");
    }
  });
});

test("a proxy that is gone or cannot be used blocks instead of going direct", () => {
  const facts = {
    choice: { via: "own", source: "1", country: null },
    link: { state: "idle" },
    lease: { state: "none" },
    leaseScheme: "http",
  } as const;
  const problem = "A SOCKS5 login needs the desktop app.";
  expect(decide({ ...facts, own: { problem } })).toEqual({
    route: { kind: "blocked" },
    situation: { kind: "blocked", reason: problem },
    lend: null,
  });
  expect(decide({ ...facts, own: null }).route.kind).toBe("blocked");
  expect(decide({ ...facts, own: { route: PROXY } }).route).toBe(PROXY);
});

describe("the PAC script", () => {
  /** Runs the script the way Chromium does. */
  const run = (route: Route, url = "https://example.com/"): string =>
    new Function(`${pacScript(route)}; return FindProxyForURL(${JSON.stringify(url)}, "");`)();

  test.each([
    ["http", "PROXY gate.example.com:7000"],
    ["https", "HTTPS gate.example.com:7000"],
    ["socks5", "SOCKS5 gate.example.com:7000"],
    ["socks4", "SOCKS gate.example.com:7000"],
  ] as const)("sends everything to one %s proxy", (scheme, expected) => {
    for (const url of ["http://a.example/", "https://a.example/", "wss://a.example/"]) {
      expect(run({ ...PROXY, scheme }, url)).toBe(expected);
    }
  });

  test("puts brackets around an IPv6 address", () => {
    expect(run({ ...PROXY, host: "2001:db8::7" })).toBe("PROXY [2001:db8::7]:7000");
  });

  test("never mentions DIRECT or a login", () => {
    const routes: Array<Route> = [PROXY, { ...PROXY, scheme: "https" }, { kind: "blocked" }];
    for (const route of routes) {
      expect(pacScript(route)).not.toMatch(/DIRECT|alice|s3cret|;.*;.*;/);
    }
    expect(run({ kind: "blocked" })).toBe("PROXY 127.0.0.1:1");
    expect(pacScript({ kind: "direct" })).toBeNull();
  });
});

test("Chromium refuses the proxies that it would use wrongly", () => {
  const proxy = { host: "gate.example.com", port: 1080, credentials: LOGIN };
  const problem = (scheme: "http" | "https" | "socks4" | "socks5", credentials: typeof LOGIN | null) =>
    chromiumProblem({ ...proxy, scheme, credentials });
  expect(problem("socks5", LOGIN)).toBe("A SOCKS5 login needs the desktop app.");
  expect(problem("socks5", null)).toBeNull();
  expect(problem("socks4", null)).toBe("SOCKS4 needs the desktop app.");
  expect(problem("http", LOGIN)).toBeNull();
  expect(problem("https", LOGIN)).toBeNull();
});

/** Chromium would send the first country's login for the second country without asking. */
test("a gateway takes two logins in Chromium, and then refuses a third", () => {
  const gate = { scheme: "http", host: "gate.example.com", port: 7000 } as const;
  const [plain, dotted] = ["http://gate.example.com:7000", "http://gate.example.com.:7000"];
  expect(pickHost(gate, "se", {})).toBe("gate.example.com");
  expect(pickHost(gate, "se", { [plain]: "se" })).toBe("gate.example.com");
  expect(pickHost(gate, "de", { [plain]: "se" })).toBe("gate.example.com.");
  const full = { [plain]: "se", [dotted]: "de" };
  expect(pickHost(gate, "de", full)).toBe("gate.example.com.");
  expect(pickHost(gate, "fr", full)).toBeNull();
  // Another port is another proxy to Chromium.
  expect(pickHost({ ...gate, port: 7001 }, "fr", full)).toBe("gate.example.com");
  for (const host of ["203.0.113.7", "2001:db8::7"]) {
    const key = host.includes(":") ? `http://[${host}]:7000` : `http://${host}:7000`;
    expect(pickHost({ ...gate, host }, "de", { [key]: "se" })).toBeNull();
  }
  expect(pickHost({ ...gate, scheme: "https" }, "de", { "https://gate.example.com:7000": "se" })).toBeNull();
});

describe("the logins that Chromium remembers", () => {
  test("those of the last run go, even when prompts come at the same time as the start", async () => {
    const local = new MemoryStore();
    const before = new RememberedLogins(local, new MemoryStore());
    await before.add("http://gate:7000", "se");
    await before.add("http://gate.:7000", "de");

    const logins = new RememberedLogins(local, new MemoryStore());
    await Promise.all([
      logins.add("http://first:1", "alice"),
      logins.browserStarted(),
      logins.add("http://second:1", "bob"),
    ]);
    expect(await logins.read()).toEqual({ "http://first:1": "alice", "http://second:1": "bob" });
  });

  test("a login of this run stays when the start is announced after it", async () => {
    const [local, session] = [new MemoryStore(), new MemoryStore()];
    const logins = new RememberedLogins(local, session);
    await logins.add("http://gate:7000", "se");
    // The service worker can stop between the prompt and the event.
    await new RememberedLogins(local, session).browserStarted();
    expect(await logins.read()).toEqual({ "http://gate:7000": "se" });
  });

  test("a new start of the extension alone forgets nothing", async () => {
    const local = new MemoryStore();
    await new RememberedLogins(local, new MemoryStore()).add("http://gate:7000", "se");
    const logins = new RememberedLogins(local, new MemoryStore());
    expect(await logins.read()).toEqual({ "http://gate:7000": "se" });
    await logins.remove("http://gate:7000");
    expect(await logins.read()).toEqual({});
  });
});

describe("Firefox's answer to a request", () => {
  const URL_ = "https://example.com/";

  test("ends with null, so a failed proxy is an error page", () => {
    const routes: Array<Route> = [
      PROXY,
      { ...PROXY, scheme: "https" },
      { ...PROXY, scheme: "socks5" },
      { ...PROXY, scheme: "socks4", login: null },
      { kind: "blocked" },
    ];
    for (const route of routes) {
      const answer = answerRequest(route, URL_);
      expect(answer).toBeArrayOfSize(2);
      expect(Array.isArray(answer) && answer.at(-1)).toBeNull();
      expect(JSON.stringify(answer)).not.toContain('"direct"');
    }
  });

  test("logs in to TLS proxies with a header and to SOCKS5 in the handshake", () => {
    const isolation = { connectionIsolationKey: JSON.stringify(LOGIN) };
    expect(answerRequest({ ...PROXY, scheme: "https", login: { username: "ä", password: "p:w" } }, URL_)).toMatchObject([
      // The UTF-8 bytes of "ä:p:w".
      { type: "https", proxyAuthorizationHeader: "Basic w6Q6cDp3" },
      null,
    ]);
    expect(answerRequest({ ...PROXY, scheme: "socks5" }, URL_)).toEqual([
      { type: "socks", host: "gate.example.com", port: 7000, proxyDNS: true, ...LOGIN, ...isolation },
      null,
    ]);
  });

  test("keeps the connections of two countries apart", () => {
    const key = (username: string) => {
      const answer = answerRequest({ ...PROXY, login: { username, password: "p" } }, URL_);
      return Array.isArray(answer) ? answer[0].connectionIsolationKey : undefined;
    };
    expect(key("user-country-se")).not.toBe(key("user-country-de"));
  });

  test("puts the login only on a request that is bound for the proxy", () => {
    const proxy = { type: "http", host: "gate.example.com", port: 7000 };
    expect(proxyLoginHeader(PROXY, proxy)).toBe("Basic YWxpY2U6czNjcmV0");
    const refused: Array<Parameters<typeof proxyLoginHeader>> = [
      [PROXY, null],
      [PROXY, { ...proxy, type: "direct" }],
      [PROXY, { ...proxy, host: "other.example.com" }],
      [PROXY, { ...proxy, port: 7001 }],
      [{ ...PROXY, scheme: "socks5" }, { ...proxy, type: "socks" }],
      [{ ...PROXY, login: null }, proxy],
      [{ kind: "blocked" }, proxy],
      [{ kind: "direct" }, proxy],
    ];
    expect(refused.map((facts) => proxyLoginHeader(...facts))).toEqual(refused.map(() => null));
  });

  test("leaves the browser's own settings alone while Ekorre is off", () => {
    expect(answerRequest({ kind: "direct" }, URL_)).toBeUndefined();
  });

  test("sends only this computer and link-local addresses direct", () => {
    const local = ["localhost", "a.localhost:3000", "localhost.", "127.0.0.1:8080", "127.9.9.9", "[::1]", "169.254.1.1", "[fe80::1]"];
    for (const host of local) {
      expect(isLocal(`http://${host}/`)).toBe(true);
      expect(answerRequest({ kind: "blocked" }, `http://${host}/`)).toEqual({ type: "direct" });
    }
    const remote = ["192.168.1.1", "10.0.0.1", "example.com", "localhost.example.com", "127.0.0.1.example.com", "127.example.com", "[2001:db8::1]", "notlocalhost"];
    for (const host of remote) {
      expect(isLocal(`http://${host}/`)).toBe(false);
    }
    expect(isLocal("not a url")).toBe(false);
  });
});

describe("a login prompt", () => {
  const challenge = (changes: Partial<Challenge> = {}): Challenge => ({
    requestId: "1",
    isProxy: true,
    challenger: { host: "127.0.0.1", port: 49_731 },
    ...changes,
  });
  const lease: Route = { ...PROXY, host: "127.0.0.1", port: 49_731 };

  test("gets the login once for each request", () => {
    const auth = new ProxyAuth();
    expect(auth.answer(lease, challenge())).toEqual({ kind: "login", credentials: LOGIN });
    // The second prompt for one request means that the login was wrong.
    expect(auth.answer(lease, challenge())).toEqual({ kind: "cancel", isRejected: true });
    expect(auth.answer(lease, challenge({ requestId: "2" })).kind).toBe("login");
  });

  test("from another port or host never gets it", () => {
    const auth = new ProxyAuth();
    for (const challenger of [
      { host: "127.0.0.1", port: 49_732 },
      { host: "gate.example.com", port: 49_731 },
    ]) {
      expect(auth.answer(lease, challenge({ challenger }))).toEqual({ kind: "cancel", isRejected: false });
    }
    expect(auth.answer({ kind: "blocked" }, challenge()).kind).toBe("cancel");
  });

  test("from a website or while Ekorre is off is not ours", () => {
    const auth = new ProxyAuth();
    expect(auth.answer(lease, challenge({ isProxy: false }))).toEqual({ kind: "ignore" });
    expect(auth.answer({ kind: "direct" }, challenge())).toEqual({ kind: "ignore" });
  });

  test("matches an IPv6 proxy with or without brackets", () => {
    const route: Route = { ...PROXY, host: "2001:db8::7" };
    const challenger = { host: "[2001:db8::7]", port: 7000 };
    expect(new ProxyAuth().answer(route, challenge({ challenger })).kind).toBe("login");
  });

  test("matches uppercase and non-canonical IPv6 challengers", () => {
    const v6: Route = { ...PROXY, host: "2001:0db8:0000:0000::7" };
    expect(new ProxyAuth().answer(v6, challenge({ challenger: { host: "[2001:db8::7]", port: 7000 } })).kind).toBe("login");
    expect(new ProxyAuth().answer(PROXY, challenge({ challenger: { host: "GATE.EXAMPLE.COM", port: 7000 } })).kind).toBe("login");
  });
});

describe("Chromium platform enforcement (#33)", () => {
  test("RememberedLogins survives a rejected operation and guards stale remove()", async () => {
    let shouldFail = true;
    const base = new MemoryStore();
    const flaky = {
      get: async () => {
        if (shouldFail) {
          shouldFail = false;
          throw new Error("transient storage failure");
        }
        return base.get();
      },
      set: (items: Parameters<MemoryStore["set"]>[0]) => base.set(items),
    };
    const logins = new RememberedLogins(flaky, new MemoryStore());
    await expect(logins.add("http://first:1", "alice")).rejects.toThrow("transient storage failure");
    await logins.add("http://gate:7000", "country-b");
    // A stale rejection for country-a must not evict country-b's remembered login.
    await logins.remove("http://gate:7000", "country-a");
    expect(await logins.read()).toEqual({ "http://gate:7000": "country-b" });
    await logins.remove("http://gate:7000", "country-b");
    expect(await logins.read()).toEqual({});
  });

  test("ChromiumPlatform re-applies PAC when existing setting is direct or non-mandatory", async () => {
    const sets: Array<chrome.types.ChromeSettingSetDetails<chrome.proxy.ProxyConfig>> = [];
    const prev = Object.getOwnPropertyDescriptor(globalThis, "chrome");
    const script = pacScript({ kind: "blocked" }) ?? "";
    Object.defineProperty(globalThis, "chrome", {
      configurable: true,
      writable: true,
      value: {
        storage: {
          local: new MemoryStore(),
          session: new MemoryStore(),
        },
        proxy: {
          settings: {
            get: async () => ({
              levelOfControl: "controlled_by_this_extension",
              value: { mode: "direct", pacScript: { data: script, mandatory: false } },
            }),
            set: async (details: chrome.types.ChromeSettingSetDetails<chrome.proxy.ProxyConfig>) => {
              sets.push(details);
            },
            clear: async () => {},
          },
        },
      },
    });
    try {
      const platform = new ChromiumPlatform();
      await platform.apply({ kind: "blocked" });
      expect(sets).toHaveLength(1);
      expect(sets[0]?.value).toEqual({
        mode: "pac_script",
        pacScript: { data: script, mandatory: true },
      });
    } finally {
      if (prev) {
        Object.defineProperty(globalThis, "chrome", prev);
      } else {
        Reflect.deleteProperty(globalThis, "chrome");
      }
    }
  });
});

describe("Firefox proxy edge cases (#35)", () => {
  test("SOCKS4 omits password while preserving username", () => {
    const answer = answerRequest({ ...PROXY, scheme: "socks4" }, "https://example.com/");
    expect(Array.isArray(answer)).toBe(true);
    if (Array.isArray(answer)) {
      expect(answer[0]).toMatchObject({ type: "socks4", username: "alice" });
      expect("password" in answer[0]).toBe(false);
    }
  });

  test("proxyLoginHeader matches uppercase and non-canonical IPv6 hosts", () => {
    const v6: Route = { ...PROXY, host: "2001:0db8::7" };
    expect(proxyLoginHeader(v6, { type: "http", host: "[2001:db8::7]", port: 7000 })).toBe("Basic YWxpY2U6czNjcmV0");
    expect(proxyLoginHeader(PROXY, { type: "http", host: "GATE.EXAMPLE.COM", port: 7000 })).toBe("Basic YWxpY2U6czNjcmV0");
  });
});
