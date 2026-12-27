import { describe, expect, test } from "bun:test";
import nativeMessages from "../../fixtures/native-messages.json";
import type { Choice } from "../src/route.ts";
import { readHostMessage } from "../src/native/protocol.ts";
import { PROVIDER_PRESETS } from "../src/shared/template.ts";
import type { ProviderTemplate } from "../src/shared/template.ts";
import type { OwnAccount, OwnProxy } from "../src/store.ts";
import { CONNECTED_SE, DISCONNECTED, startWorld } from "./fakes.ts";
import type { World } from "./fakes.ts";

const SE: Choice = { via: "desktop", country: "SE" };
const DE: Choice = { via: "desktop", country: "DE" };
const PROXY: OwnProxy = {
  id: "p1",
  scheme: "http",
  host: "203.0.113.7",
  port: 8080,
  credentials: { username: "alice", password: "s3cret" },
  country: "SE",
};
const ACCOUNT: OwnAccount = {
  id: "a1",
  template: PROVIDER_PRESETS[0] as ProviderTemplate,
  scheme: "http",
  username: "alice",
  password: "s3cret",
  port: null,
  countries: ["DE", "SE"],
  session: "sticky",
};

describe("native-messages.json", () => {
  test("every message of the host is read whole", () => {
    for (const message of nativeMessages.host) {
      expect(readHostMessage(message) as unknown).toEqual(message);
    }
  });

  test("the extension sends only messages that the host accepts", async () => {
    const world = await startWorld();
    await world.controller.run({ type: "turn_on", choice: DE });
    await world.settle();
    await world.controller.run({ type: "turn_on", choice: SE });
    await world.settle();
    // The shape of each request type in the fixture, as a sorted list of its fields.
    const shape = ({ request, ...rest }: { request: { type: string } }) =>
      [request.type, Object.keys(request).toSorted(), Object.keys(rest)] as const;
    const allowed = nativeMessages.extension.map((message) => JSON.stringify(shape(message)));
    const sent = world.desktop.received.map((message) => JSON.stringify(shape(message)));
    expect(new Set(sent)).toEqual(new Set(allowed));
  });

  test("a message that the host cannot send is refused", () => {
    const lease = {
      id: "1",
      country: "DE",
      host: "127.0.0.1",
      port: 49_731,
      username: "u",
      password: "p",
    };
    const reply = (ok: unknown) => ({ kind: "response", id: 1, outcome: { ok } });
    expect(readHostMessage(reply({ type: "lease", lease }))).not.toBeNull();
    const bad = [
      null,
      [],
      { kind: "event", event: { type: "desktop_changed", desktop: { protection: "yes", country: null } } },
      { kind: "event", event: { type: "lease_ended" } },
      reply({ type: "countries", countries: ["QQ"] }),
      // A login must not travel to another computer in the clear.
      reply({ type: "lease", lease: { ...lease, host: "203.0.113.7" } }),
      reply({ type: "lease", lease: { ...lease, host: "127.evil.example" } }),
      reply({ type: "lease", lease: { ...lease, port: 0 } }),
      { kind: "response", id: 1, outcome: {} },
    ];
    for (const message of bad) {
      expect(readHostMessage(message)).toBeNull();
    }
  });
});

describe("paired", () => {
  test("uses the desktop connection for the same country and a port for another", async () => {
    const world = await startWorld({}, (desktop) => (desktop.desktop = CONNECTED_SE));
    await world.controller.run({ type: "turn_on", choice: SE });
    await world.settle();
    expect(world.view().situation).toEqual({ kind: "desktop" });
    expect(world.platform.route).toEqual({ kind: "direct" });
    expect(world.desktop.openLeases.size).toBe(0);
    // The desktop tunnel covers WebRTC as well.
    expect(world.policies.at(-1)).toBeNull();

    await world.controller.run({ type: "turn_on", choice: DE });
    await world.settle();
    const [lease] = world.desktop.openLeases.values();
    expect(lease?.country).toBe("DE");
    expect(world.platform.route).toMatchObject({ kind: "proxy", port: lease?.port });
    expect(world.policies.at(-1)).toBe("disable_non_proxied_udp");
    expect(world.icons.at(-1)).toBe("connected");
  });

  test("a desktop that disconnects hands the browser over to a port, never to a direct route", async () => {
    const world = await startWorld({ isOn: true, choice: SE }, (desktop) => (desktop.desktop = CONNECTED_SE));
    expect(world.platform.route?.kind).toBe("direct");
    const before = world.platform.routes.length;
    world.desktop.setDesktop(DISCONNECTED);
    await world.settle();
    const after = world.platform.routes.slice(before).map(({ kind }) => kind);
    expect(after[0]).toBe("blocked");
    expect(after.at(-1)).toBe("proxy");
    expect(after).not.toContain("direct");
  });

  test("a new country blocks until its port is open, and closes the old port", async () => {
    const world = await startWorld({ isOn: true, choice: DE });
    world.desktop.holdsLeases = true;
    await world.controller.run({ type: "turn_on", choice: SE });
    await world.settle();
    expect(world.platform.route).toEqual({ kind: "blocked" });
    expect(world.view().situation.kind).toBe("connecting");
    world.desktop.release();
    await world.settle();
    expect([...world.desktop.openLeases.values()].map(({ country }) => country)).toEqual(["SE"]);
    expect(world.view().situation.kind).toBe("connected");
  });

  test("a late port for a country that nobody wants any more is closed", async () => {
    const world = await startWorld({}, (desktop) => (desktop.holdsLeases = true));
    await world.controller.run({ type: "turn_on", choice: DE });
    await world.settle();
    await world.controller.run({ type: "turn_on", choice: SE });
    await world.settle();
    world.desktop.release();
    await world.settle();
    expect([...world.desktop.openLeases.values()].map(({ country }) => country)).toEqual(["SE"]);
    expect(world.platform.route).toMatchObject({
      port: [...world.desktop.openLeases.values()][0]?.port,
    });
  });

  test("a refusal shows the desktop app's words, and the button tries again", async () => {
    const world = await startWorld({}, (desktop) => (desktop.countries = ["DE"]));
    await world.controller.run({ type: "turn_on", choice: SE });
    await world.settle();
    expect(world.view().situation).toEqual({ kind: "blocked", reason: "No proxy is set up." });
    world.desktop.countries = ["DE", "SE"];
    await world.controller.run({ type: "turn_on", choice: SE });
    await world.settle();
    expect(world.view().situation.kind).toBe("connected");
  });
});

describe("a port that the desktop app closed", () => {
  const port = ({ platform }: World): number | undefined =>
    platform.route?.kind === "proxy" ? platform.route.port : undefined;

  test("is replaced, and nothing goes direct in between", async () => {
    const world = await startWorld({ isOn: true, choice: DE });
    const [old, before] = [port(world), world.platform.routes.length];
    world.desktop.endLeases();
    await world.settle();
    const [lease] = world.desktop.openLeases.values();
    expect(lease?.port).not.toBe(old);
    expect(port(world)).toBe(lease?.port);
    expect(world.view().situation.kind).toBe("connected");
    const kinds = world.platform.routes.slice(before).map(({ kind }) => kind);
    expect(kinds[0]).toBe("blocked");
    expect(kinds).not.toContain("direct");
  });

  test("blocks with a reason when no proxy is left, and Connect repairs it", async () => {
    const world = await startWorld({ isOn: true, choice: DE });
    world.desktop.countries = ["SE"];
    world.desktop.endLeases();
    await world.settle();
    expect(world.platform.route).toEqual({ kind: "blocked" });
    expect(world.view().situation).toEqual({ kind: "blocked", reason: "No proxy is set up." });

    world.desktop.countries = ["DE", "SE"];
    await world.controller.run({ type: "turn_on", choice: DE });
    await world.settle();
    expect(world.view().situation.kind).toBe("connected");
    expect(port(world)).toBe([...world.desktop.openLeases.values()][0]?.port);
  });

  test("is not used when the news overtakes the reply", async () => {
    const world = await startWorld({}, (desktop) => (desktop.endsNextLeaseEarly = true));
    await world.controller.run({ type: "turn_on", choice: DE });
    await world.settle();
    // The dead port never became a route.
    const ports = world.platform.routes.flatMap((route) => (route.kind === "proxy" ? [route.port] : []));
    expect([...new Set(ports)]).toEqual([...world.desktop.openLeases.values()].map((lease) => lease.port));
    expect(ports).not.toEqual([]);
  });

  test("of another browser is no concern of this one", async () => {
    const world = await startWorld({ isOn: true, choice: DE });
    const old = port(world);
    world.desktop.emit({ type: "lease_ended", lease: "someone-else" });
    await world.settle();
    expect(port(world)).toBe(old);
    expect(world.desktop.openLeases.size).toBe(1);
  });

  test("without a word is replaced by Connect", async () => {
    const world = await startWorld({ isOn: true, choice: DE });
    const old = port(world);
    world.desktop.openLeases.clear();
    await world.controller.run({ type: "turn_on", choice: DE });
    await world.settle();
    const [lease] = world.desktop.openLeases.values();
    expect(lease?.port).not.toBe(old);
    expect(port(world)).toBe(lease?.port);
  });
});

describe("a lost desktop app", () => {
  const losses: Array<[string, (world: World) => void]> = [
    ["the host ends", ({ desktop }) => desktop.crash()],
    ["the service stops", ({ desktop }) => desktop.emit({ type: "daemon_lost" })],
  ];
  test.each(losses)("keeps traffic blocked when %s, and recovers by itself", async (_name, lose) => {
    const world = await startWorld({ isOn: true, choice: DE });
    expect(world.platform.route?.kind).toBe("proxy");
    const before = world.platform.routes.length;
    world.desktop.isInstalled = false;
    lose(world);
    await world.settle();
    expect(world.platform.route).toEqual({ kind: "blocked" });
    expect(world.icons.at(-1)).toBe("blocked");
    expect(world.view().situation).toMatchObject({ kind: "blocked" });

    world.desktop.isInstalled = true;
    await world.settle();
    expect(world.platform.route?.kind).toBe("proxy");
    const kinds = world.platform.routes.slice(before).map(({ kind }) => kind);
    expect(kinds).not.toContain("direct");
  });

  test("is explained when the service does not run", async () => {
    const world = await startWorld({ isOn: true, choice: DE }, (desktop) => {
      desktop.isServiceRunning = false;
    });
    expect(world.view().situation).toEqual({
      kind: "blocked",
      reason: "The Ekorre desktop service is not running.",
    });
    expect(world.platform.routes.map(({ kind }) => kind)).not.toContain("direct");
  });

  test("still lets the user turn Ekorre off", async () => {
    const world = await startWorld({ isOn: true, choice: DE }, (desktop) => {
      desktop.isInstalled = false;
    });
    await world.controller.run({ type: "turn_off" });
    expect(world.platform.route).toEqual({ kind: "direct" });
    expect(world.view().situation.kind).toBe("off");
  });
});

describe("standalone", () => {
  test("does not start the desktop host unless a page is open", async () => {
    const world = await startWorld({ proxies: [PROXY] });
    const choice: Choice = { via: "own", source: "p1", country: "SE" };
    await world.controller.run({ type: "turn_on", choice });
    await world.settle();
    expect(world.platform.route).toMatchObject({ host: "203.0.113.7", login: PROXY.credentials });
    expect(world.desktop.ports).toBe(0);

    await world.controller.setPageOpen(true);
    await world.settle();
    expect(world.view().desktopCountries).toEqual(["DE", "SE"]);
    await world.controller.setPageOpen(false);
    await world.settle();
    expect(world.view().desktopCountries).toBeNull();
  });

  test("the browser starts with traffic blocked until the first route is known", async () => {
    const choice: Choice = { via: "own", source: "p1", country: "SE" };
    const world = await startWorld({ proxies: [PROXY], isOn: true, choice });
    expect(world.platform.routes).toEqual([
      { kind: "proxy", scheme: "http", host: "203.0.113.7", port: 8080, login: PROXY.credentials },
    ]);
  });

  test("removing the proxy in use blocks traffic", async () => {
    const choice: Choice = { via: "own", source: "p1", country: "SE" };
    const world = await startWorld({ proxies: [PROXY], isOn: true, choice });
    await world.controller.run({ type: "remove_source", id: "p1" });
    expect(world.platform.route).toEqual({ kind: "blocked" });
  });

  test("a sticky address stays until the user disconnects", async () => {
    const choice: Choice = { via: "own", source: "a1", country: "DE" };
    const world = await startWorld({ accounts: [ACCOUNT], isOn: true, choice });
    const username = (): string => {
      const { route } = world.platform;
      return route?.kind === "proxy" ? (route.login?.username ?? "") : "";
    };
    const first = username();
    expect(first).toMatch(/^user-alice-country-de-session-\d{8}-sessionduration-1440$/);
    await world.controller.refresh();
    await world.controller.run({ type: "turn_on", choice });
    expect(username()).toBe(first);
    await world.controller.run({ type: "turn_off" });
    await world.controller.run({ type: "turn_on", choice });
    expect(username()).toMatch(/^user-alice-country-de-session-\d{8}-sessionduration-1440$/);
    expect(username()).not.toBe(first);
  });

  test("a sticky address stays when the same choice has its fields in another order", async () => {
    // As Chromium's storage gives them back.
    const stored: Choice = { country: "DE", source: "a1", via: "own" };
    const world = await startWorld({ accounts: [ACCOUNT], isOn: true, choice: stored });
    const { sessions } = world.saved();
    expect(Object.keys(sessions)).toEqual(["a1/DE"]);
    await world.controller.run({ type: "turn_on", choice: { via: "own", source: "a1", country: "DE" } });
    expect(world.saved().sessions).toEqual(sessions);
    await world.controller.run({ type: "turn_on", choice: { via: "own", source: "a1", country: "SE" } });
    expect(Object.keys(world.saved().sessions)).toEqual(["a1/SE"]);
  });

  test("a rejected login is reported and not repeated", async () => {
    const choice: Choice = { via: "own", source: "p1", country: "SE" };
    const world = await startWorld({ proxies: [PROXY], isOn: true, choice });
    const challenge = {
      requestId: "1",
      isProxy: true,
      challenger: { host: "203.0.113.7", port: 8080 },
    };
    expect((await world.controller.answerChallenge(challenge)).kind).toBe("login");
    expect(world.view().isLoginRejected).toBe(false);
    expect((await world.controller.answerChallenge(challenge)).kind).toBe("cancel");
    await world.settle();
    expect(world.view().isLoginRejected).toBe(true);
    expect(world.platform.route?.kind).toBe("proxy");
  });

  test("a prompt is a rejection in a browser that sends the login unasked", async () => {
    const choice: Choice = { via: "own", source: "p1", country: "SE" };
    const world = await startWorld({ proxies: [PROXY], isOn: true, choice });
    world.platform.answersPrompts = false;
    const challenger = { host: "203.0.113.7", port: 8080 };
    const answer = await world.controller.answerChallenge({ requestId: "1", isProxy: true, challenger });
    expect(answer).toEqual({ kind: "cancel", isRejected: true });
    await world.settle();
    expect(world.view().isLoginRejected).toBe(true);
  });

  test("another extension in control is not called protection", async () => {
    const choice: Choice = { via: "own", source: "p1", country: "SE" };
    const world = await startWorld({ proxies: [PROXY] });
    world.platform.conflictReason = "Another extension controls the proxy.";
    await world.controller.run({ type: "turn_on", choice });
    expect(world.view().situation.kind).toBe("unprotected");
    expect(world.icons.at(-1)).toBe("unprotected");
  });

  test("pages never see a password", async () => {
    const world = await startWorld({ proxies: [PROXY], accounts: [ACCOUNT] });
    expect(JSON.stringify(world.view())).not.toContain("s3cret");
  });
});

/** The one rule that matters most, under every order of events that the generator finds. */
test("while Ekorre is on, a direct route needs a desktop tunnel to the same country", async () => {
  const worlds = Array.from({ length: 40 }, async (_, seed) => {
    // A fixed generator, so that a failure can be repeated from its seed.
    let state = seed + 1;
    const random = (below: number): number => {
      state = (state * 48_271) % 2_147_483_647;
      return state % below;
    };
    const world = await startWorld({ proxies: [PROXY], accounts: [ACCOUNT] });
    const apply = world.platform.apply.bind(world.platform);
    world.platform.apply = async (route) => {
      const { isOn, choice } = world.saved();
      const { protection, country } = world.desktop.desktop;
      const isCovered = protection === "full_device" && choice?.via === "desktop" && country === choice.country;
      // The desktop's news can cross with this route, so check against the last state it sent too.
      if (route.kind === "direct" && isOn && !isCovered && !wasCovered(choice)) {
        throw new Error(`seed ${seed}: direct while on`);
      }
      await apply(route);
    };
    let previous = world.desktop.desktop;
    const wasCovered = (choice: Choice | null): boolean =>
      previous.protection === "full_device" && choice?.via === "desktop" && previous.country === choice.country;
    const failures: Array<unknown> = [];
    const steps: Array<() => unknown> = [
      () => world.controller.run({ type: "turn_on", choice: SE }),
      () => world.controller.run({ type: "turn_on", choice: DE }),
      () => world.controller.run({ type: "turn_on", choice: { via: "own", source: "p1", country: "SE" } }),
      () => world.controller.run({ type: "turn_on", choice: { via: "own", source: "a1", country: "DE" } }),
      () => world.controller.run({ type: "turn_off" }),
      () => world.controller.run({ type: "remove_source", id: "p1" }),
      () => world.controller.setPageOpen(random(2) === 0),
      () => world.desktop.setDesktop(CONNECTED_SE),
      () => world.desktop.setDesktop(DISCONNECTED),
      () => world.desktop.crash(),
      () => world.desktop.emit({ type: "daemon_lost" }),
      () => world.desktop.endLeases(),
      () => (world.desktop.endsNextLeaseEarly = random(2) === 0),
      () => (world.desktop.isInstalled = random(3) > 0),
      () => (world.desktop.holdsLeases = random(2) === 0),
      () => world.desktop.release(),
    ];
    for (let step = 0; step < 60; step += 1) {
      previous = world.desktop.desktop;
      const result = steps[random(steps.length)]?.();
      if (result instanceof Promise) {
        result.catch((error: unknown) => failures.push(error));
      }
      if (random(3) === 0) {
        await Bun.sleep(random(3));
      }
    }
    await world.settle();
    expect(failures).toEqual([]);
    return world.platform.routes.length;
  });
  const routes = await Promise.all(worlds);
  expect(Math.min(...routes)).toBeGreaterThan(10);
});

describe("protocol validation and pairing race safety (#34)", () => {
  test("readHostMessage rejects non-integer, negative, and out-of-range ids and protocol versions", () => {
    for (const protocol of [-1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, 4_294_967_296]) {
      expect(
        readHostMessage({
          kind: "response",
          id: 1,
          outcome: { ok: { type: "welcome", protocol, desktop: DISCONNECTED } },
        }),
      ).toBeNull();
    }
    for (const id of [-1, 1.5, Number.NaN, Number.POSITIVE_INFINITY, Number.MAX_SAFE_INTEGER + 1]) {
      expect(readHostMessage({ kind: "response", id, outcome: { ok: { type: "done" } } })).toBeNull();
    }
  });

  test("stale open_lease refusal for an earlier DE attempt never clobbers a newer DE lease", async () => {
    const world = await startWorld({}, (desktop) => {
      desktop.holdsLeases = true;
    });
    await world.controller.run({ type: "turn_on", choice: DE });
    await world.controller.run({ type: "turn_on", choice: SE });
    await world.controller.run({ type: "turn_on", choice: DE });
    expect(world.desktop.received.filter((m) => m.request.type === "open_lease")).toHaveLength(3);
    // First (stale) DE attempt fails while DE is unavailable; second (current) DE attempt succeeds.
    world.desktop.countries = ["SE"];
    world.desktop.releaseOne();
    world.desktop.releaseOne();
    world.desktop.countries = ["DE", "SE"];
    world.desktop.releaseOne();
    await world.settle();
    expect(world.view().situation).toEqual({ kind: "connected" });
    expect(world.desktop.openLeases.size).toBe(1);
    const active = [...world.desktop.openLeases.values()][0];
    expect(active?.country).toBe("DE");
  });
});
