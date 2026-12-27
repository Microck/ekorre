import { describe, expect, test } from "bun:test";
import points from "../../assets/backgrounds/country-points.json";
import theme from "../../assets/theme.json";
import type { SourceView, View } from "../src/messages.ts";
import { isSameChoice } from "../src/route.ts";
import type { Choice, Situation } from "../src/route.ts";
import { COUNTRIES } from "../src/shared/countries.ts";
import { parseList } from "../src/shared/import.ts";
import { PROVIDER_PRESETS, readProviderLine, usesPortFor, validateAccount, validateTemplate } from "../src/shared/template.ts";
import type { ProviderAccount, ProviderTemplate } from "../src/shared/template.ts";
import { isMasked } from "../src/shell.ts";
import { EMPTY, addAccount, addProxies, readBackup, removeSource, resolveChoice, writeBackup } from "../src/store.ts";
import {
  connectChoice,
  describeRow,
  headline,
  mapViewBox,
  matchesSearch,
  pickerGroups,
  portNotice,
  readCountries,
} from "../src/ui/text.ts";

const ACCOUNT: ProviderAccount = {
  template: PROVIDER_PRESETS[0] as ProviderTemplate,
  scheme: "http",
  username: "alice",
  password: "s3cret",
  port: null,
  countries: ["SE"],
  session: "sticky",
};

/** Has a host for each of two schemes, and sells sticky exits on ports of their own. */
const SPLIT_TEMPLATE: ProviderTemplate = {
  id: "custom",
  name: "Split",
  schemes: ["http", "socks5"],
  rotating: {
    endpoint: "gw.example.com:823",
    scheme_endpoints: { socks5: "socks.example.com:824" },
    username: "{username}__cr.{country}",
    password: "{password}",
  },
  sticky: {
    endpoint: "gw.example.com:{port}",
    username: "{username}__cr.{country}",
    password: "{password}",
  },
  documented_ports: [],
  docs_url: null,
};

function filled() {
  const text = "203.0.113.7:8080:alice:s3cret\nsocks5://[2001:db8::7]:1080\nnonsense";
  const { saved } = addProxies(EMPTY, { text, scheme: "http", country: "SE" });
  return addAccount(saved, ACCOUNT);
}

test("an import saves each proxy once", () => {
  const list = { text: "203.0.113.7:8080\n203.0.113.7:8080\nnonsense", scheme: "http", country: null } as const;
  const first = addProxies(EMPTY, list);
  expect([first.added, first.saved.proxies.length]).toEqual([1, 1]);
  expect(addProxies(first.saved, list).added).toBe(0);
});

test("a pasted line asks for the country of the choice, and is saved as it was pasted", () => {
  const list = { text: "gate.decodo.com:10001:alice:s3cret\n203.0.113.7:8080:bob:pw", scheme: "http", country: "IL" } as const;
  const { saved } = addProxies(EMPTY, list);
  const [line, other] = saved.proxies;
  expect(line?.credentials?.username).toBe("alice");
  const login = (source: string | undefined, country: "IL" | "DE") => {
    const proxy = resolveChoice(saved, { via: "own", source: source ?? "", country });
    return "problem" in proxy ? proxy.problem : proxy.credentials;
  };
  expect(login(line?.id, "IL")).toEqual({ username: "user-alice-country-il", password: "s3cret" });
  expect(login(line?.id, "DE")).toEqual({ username: "user-alice-country-de", password: "s3cret" });
  expect(login(other?.id, "IL")).toEqual({ username: "bob", password: "pw" });
});

describe("an account", () => {
  /** What the account sends once it is saved, restored from a backup and connected. */
  function restoredProxy(account: ProviderAccount) {
    const restored = readBackup(writeBackup(addAccount(EMPTY, account)));
    const source = restored.accounts[0]?.id ?? "";
    const saved = { ...EMPTY, ...restored, sessions: { [`${source}/SE`]: "04821975" } };
    return resolveChoice(saved, { via: "own", source, country: "SE" });
  }
  const single = (username: string, password: string, endpoint: string): ProviderTemplate => ({
    ...SPLIT_TEMPLATE,
    schemes: ["http"],
    rotating: { endpoint, username, password },
    sticky: null,
  });
  const EMPTY_LOGIN = { username: "", password: "", session: "rotating" } as const;

  test("with only a key needs no password", () => {
    const template = single("{username}_country-{country_upper}", "", "proxy.example.com:31112");
    expect(restoredProxy({ ...ACCOUNT, ...EMPTY_LOGIN, template, username: "key" })).toMatchObject({
      host: "proxy.example.com",
      credentials: { username: "key_country-SE", password: "" },
    });
  });

  test("that the provider knows by its address sends no login", () => {
    const template = single("", "", "{country}.gate.example.com:8000");
    expect(restoredProxy({ ...ACCOUNT, ...EMPTY_LOGIN, template })).toEqual({
      scheme: "http",
      host: "se.gate.example.com",
      port: 8000,
      credentials: null,
    });
  });

  test("uses the endpoint of its scheme after a restore", () => {
    const account: ProviderAccount = { ...ACCOUNT, template: SPLIT_TEMPLATE, port: 10_000 };
    expect(restoredProxy({ ...account, scheme: "socks5", session: "rotating" })).toMatchObject({
      host: "socks.example.com",
      port: 824,
    });
    expect(restoredProxy({ ...account, scheme: "http", session: "sticky" })).toMatchObject({
      host: "gw.example.com",
      port: 10_000,
    });
  });
});

describe("a backup", () => {
  test("restores what it saved, and holds no connection state", () => {
    const { proxies, accounts, blockWebRtc } = filled();
    const text = writeBackup({ ...filled(), proxies, accounts });
    expect(readBackup(text)).toEqual({ proxies, accounts, blockWebRtc });
    const split = addAccount(EMPTY, { ...ACCOUNT, template: SPLIT_TEMPLATE, port: 10_000 });
    expect(readBackup(writeBackup(split)).accounts).toStrictEqual([...split.accounts]);
    expect(Object.keys(JSON.parse(text))).toEqual([
      "format",
      "version",
      "blockWebRtc",
      "proxies",
      "accounts",
    ]);
  });

  test("from elsewhere, from another version or damaged is refused with a reason", () => {
    const good = JSON.parse(writeBackup(filled()));
    const [proxy] = good.proxies;
    const [account] = good.accounts;
    const withEndpoints = (scheme_endpoints: unknown) => {
      const rotating = { ...account.template.rotating, scheme_endpoints };
      return { ...good, accounts: [{ ...account, template: { ...account.template, rotating } }] };
    };
    const cases: Array<[unknown, string]> = [
      ["{", "not JSON"],
      [{ config: {} }, "not a backup of the Ekorre extension"],
      [{ ...good, version: 2 }, "reads only version 1"],
      [{ ...good, proxies: [{ ...proxy, host: "bad host" }] }, "entry 1"],
      [{ ...good, proxies: [{ ...proxy, host: "a.example;DIRECT" }] }, "entry 1"],
      [{ ...good, proxies: [proxy, proxy] }, "entry 2"],
      [{ ...good, proxies: [{ ...proxy, port: 70_000 }] }, "entry 1"],
      [{ ...good, accounts: [{ ...good.accounts[0], countries: [] }] }, "entry 1"],
      [withEndpoints(null), "entry 1"],
      [withEndpoints("gate.example.com:80"), "entry 1"],
      [withEndpoints({ socks5: 1080 }), "entry 1"],
      [withEndpoints({ ftp: "gate.example.com:21" }), "entry 1"],
      // Decodo offers no SOCKS4.
      [withEndpoints({ socks4: "gate.example.com:1080" }), "entry 1"],
      [{ ...good, accounts: undefined }, "a list is missing"],
    ];
    for (const [backup, reason] of cases) {
      const text = typeof backup === "string" ? backup : JSON.stringify(backup);
      expect(() => readBackup(text)).toThrow(reason);
      expect(() => readBackup(text)).not.toThrow("s3cret");
    }
  });
});

describe("the popup", () => {
  const view: View = {
    situation: { kind: "off" },
    choice: null,
    desktopCountries: null,
    sources: [
      { id: "a1", label: "Decodo residential", isAccount: true, scheme: "http", username: "alice", countries: ["SE", "DE"], asksForCountry: false },
      { id: "p1", label: "203.0.113.7:8080", isAccount: false, scheme: "http", username: null, countries: [], asksForCountry: false },
    ],
    blockWebRtc: true,
    webRtcProblem: null,
    isLoginRejected: false,
    coversPrivateWindows: true,
  };

  const own: Choice = { via: "own", source: "a1", country: "SE" };
  const desktop: Choice = { via: "desktop", country: "SE" };
  const paired: View = { ...view, desktopCountries: ["SE"], choice: desktop };
  const blocked: Situation = { kind: "blocked", reason: "A SOCKS5 login needs the desktop app." };

  test("wears the mask in every state in which no traffic goes out directly", () => {
    const masks = (["off", "connecting", "connected", "desktop"] as const).map((kind) => isMasked({ kind }));
    expect(masks).toEqual([false, true, true, true]);
    expect(isMasked(blocked)).toBe(true);
    expect(isMasked({ kind: "unprotected", reason: "Another extension controls the proxy." })).toBe(false);
  });

  test("warns when private windows bypass the proxy during connection and blocking", () => {
    for (const situation of [{ kind: "connecting" } as const, blocked]) {
      const shown = headline({ ...view, choice: own, situation, coversPrivateWindows: false });
      expect(shown.sentences.join(" ")).toMatch(/private windows/i);
      expect(shown.sentences.join(" ")).not.toContain("No web traffic leaves this browser.");
    }
  });

  test("shows a block with its reason and both ways out", () => {
    expect(headline({ ...view, choice: own, situation: blocked })).toEqual({
      status: "blocked",
      title: "Blocked connection",
      country: "SE",
      place: "Sweden",
      address: "",
      isEndpoint: false,
      sentences: ["No web traffic leaves this browser. A SOCKS5 login needs the desktop app."],
      tone: "strong",
      connect: "Try again",
      disconnect: "Disconnect",
    });
  });

  test("names what carries the traffic", () => {
    const address = (next: View): Array<unknown> => {
      const shown = headline(next);
      return [shown.place, shown.address, shown.isEndpoint];
    };
    const connected: View = { ...view, situation: { kind: "connected" } };
    const [account, proxy] = view.sources as [SourceView, SourceView];
    const known: View = { ...connected, sources: [account, { ...proxy, countries: ["SE"] }] };
    expect(address({ ...connected, choice: own })).toEqual(["Sweden", "Decodo residential", false]);
    expect(address({ ...known, choice: { via: "own", source: "p1", country: "SE" } })).toEqual([
      "Sweden",
      "203.0.113.7:8080",
      true,
    ]);
    expect(address({ ...connected, choice: { via: "own", source: "p1", country: null } })).toEqual([
      "203.0.113.7:8080",
      "Country not set",
      false,
    ]);
    expect(address({ ...paired, situation: { kind: "desktop" } })).toEqual([
      "Sweden",
      "Using desktop connection",
      false,
    ]);
    expect(address({ ...paired, situation: { kind: "connected" } })).toEqual([
      "Sweden",
      "Through the desktop app",
      false,
    ]);
  });

  test("offers every country through lines that ask for one, and the named one first", () => {
    const line = (id: string, port: number): SourceView => ({
      id,
      label: `gate.decodo.com:${port}`,
      isAccount: false,
      scheme: "http",
      username: "alice",
      countries: ["IL"],
      asksForCountry: true,
    });
    const next: View = { ...view, sources: [line("l1", 10_001), line("l2", 10_002)] };
    expect(connectChoice(next)).toEqual({ via: "own", source: "l1", country: "IL" });
    const entries = pickerGroups(next).flatMap((group) => group.entries);
    // Both named ones, and each other country once.
    expect(entries).toHaveLength(COUNTRIES.length + 1);
    const used = new Set(entries.map(({ choice }) => choice.via === "own" && choice.source));
    expect(used).toEqual(new Set(["l1", "l2"]));
    // The list of the desktop app starts with the one that the user named.
    expect(connectChoice({ ...view, sources: [], desktopCountries: ["IL", "AF"] })).toEqual({
      via: "desktop",
      country: "IL",
    });
  });

  test("uses the labels of the theme", () => {
    const situations: Array<Situation> = [
      { kind: "off" },
      { kind: "connecting" },
      { kind: "connected" },
      blocked,
    ];
    for (const situation of situations) {
      const { status, title } = headline({ ...view, situation, choice: own });
      expect(title).toBe(theme.status[status].label);
    }
  });

  test("offers the last choice while it exists, and then the first entry", () => {
    const removed: Choice = { via: "own", source: "gone", country: "SE" };
    const first: Choice = { via: "own", source: "p1", country: null };
    expect(connectChoice({ ...view, choice: own })).toEqual(own);
    expect(connectChoice({ ...view, choice: removed })).toEqual(first);
    // The list of the desktop app is late, or the app is not running.
    expect(connectChoice({ ...view, choice: desktop })).toEqual(desktop);
    // While on, the popup is about the connection and not about what else there is.
    expect(connectChoice({ ...view, choice: removed, situation: blocked })).toEqual(removed);
    expect(connectChoice({ ...view, sources: [] })).toBeNull();
    expect(headline({ ...view, sources: [] })).toMatchObject({ connect: null, disconnect: null, place: "" });
  });

  test("knows a choice again whatever the order of its fields", () => {
    expect(isSameChoice(own, { country: "SE", source: "a1", via: "own" })).toBe(true);
    expect(isSameChoice(own, { ...own, source: "p1" })).toBe(false);
    expect(isSameChoice(own, desktop)).toBe(false);
    expect(isSameChoice(own, null)).toBe(false);
  });

  test("says what a connection does not cover", () => {
    const connected: View = { ...view, situation: { kind: "connected" }, choice: own };
    expect(headline(connected)).toMatchObject({
      sentences: ["Only this browser uses the proxy."],
      tone: "quiet",
    });
    expect(headline({ ...connected, situation: { kind: "desktop" } }).sentences).toEqual([]);
    expect(
      headline({ ...connected, choice: desktop, situation: { kind: "desktop", seen: "IN" } }),
    ).toMatchObject({
      country: "IN",
      place: "India",
      sentences: ["You picked Sweden, but websites see India."],
      tone: "warning",
    });
    const { title, status, sentences, tone } = headline({
      ...connected,
      isLoginRejected: true,
      coversPrivateWindows: false,
    });
    expect(title).toBe("Login failed");
    expect(status).toBe("blocked");
    expect(sentences).toHaveLength(2);
    expect(sentences[0]).toBe("The proxy rejected your username or password. Check your login in settings.");
    expect(sentences[1]).toContain("Private windows connect directly.");
    expect(tone).toBe("warning");
  });

  test("puts the pin of every country in the middle of the map", () => {
    expect(Object.keys(points).toSorted()).toEqual(COUNTRIES.toSorted());
    for (const [x = 0, y = 0, span = 0] of Object.values(points)) {
      const [left = 0, top = 0, width = 0, height = 0] = mapViewBox([x, y, span]).split(" ").map(Number);
      expect(left + width / 2).toBeCloseTo(x);
      expect(top + height / 2).toBeCloseTo(y);
      // 340 of the 800 pixels are in view.
      expect((width * 340) / 800).toBeCloseTo(span);
    }
    expect(mapViewBox(null)).toBe("80 -580 2800 2800");
  });

  test("lists the countries of both sides by name", () => {
    const groups = pickerGroups({ ...view, desktopCountries: ["SE", "AT"] });
    expect(groups.map(({ title, entries }) => [title, entries.map(({ label }) => label)])).toEqual([
      ["Desktop app", ["Austria", "Sweden"]],
      ["This browser", ["203.0.113.7:8080", "Germany", "Sweden"]],
    ]);
    const found = groups.flatMap(({ entries }) => entries).filter((entry) => matchesSearch(entry, " se"));
    expect(found.map(({ choice }) => choice.country)).toEqual(["SE", "SE"]);
  });
});

test("the import preview shows no password", () => {
  const rows = parseList(
    "203.0.113.7:8080:alice:s3cret\nnonsense\n203.0.113.7:8080:198.51.100.9:3128",
    "http",
  ).map(describeRow);
  expect(rows[0]).toEqual({ proxy: "http://203.0.113.7:8080", note: "Login alice, with password" });
  expect(rows[1]).toEqual({ proxy: "Line 2 skipped", note: "Port is missing." });
  expect(rows[2]?.note).toStartWith("This could be 203.0.113.7:8080 or 198.51.100.9:3128.");
  expect(JSON.stringify(rows)).not.toContain("s3cret");
});

test("country codes are read in either case", () => {
  expect(readCountries("se, DE;fr se")).toEqual({ countries: ["SE", "DE", "FR"] });
  expect(readCountries("SE, Sweden")).toEqual({ unknown: "Sweden" });
});

test("a provider with few ports is announced", () => {
  expect(portNotice(ACCOUNT.template)).toBe(
    "Decodo residential opens only ports 80 and 443 by default. Sites on other ports may not load.",
  );
  expect(portNotice({ ...ACCOUNT.template, documented_ports: [] })).toBe("");
});

describe("import, template, backup, and UI edge cases (#35)", () => {
  test("parseList splits bare CR, collapses identical ambiguous readings, rejects URL path-@, and canonicalizes IPv6", () => {
    expect(parseList("203.0.113.7:8080\r203.0.113.8:8080", "http")).toHaveLength(2);
    const same = parseList("1.2.3.4:8080:1.2.3.4:8080", "http");
    expect(same[0]?.outcome.type).toBe("parsed");
    const hijacked = parseList("http://good.example:8080/foo@evil.example:9090", "http");
    expect(hijacked[0]?.outcome.type).toBe("invalid");
    const v6 = parseList("[2001:0db8::0007]:8080\n[2001:db8::7]:8080", "http");
    expect(v6[0]?.outcome).toMatchObject({ type: "parsed", host: "2001:db8::7" });
    const batch = addProxies(EMPTY, {
      text: "[2001:0db8::0007]:8080\n[2001:db8::7]:8080",
      scheme: "http",
      country: null,
    });
    expect(batch.added).toBe(1);
    expect(batch.saved.proxies).toHaveLength(1);
  });

  test("removeSource prunes sessions and resolveChoice checks account.countries", () => {
    const withAccount = addAccount(EMPTY, ACCOUNT);
    const id = withAccount.accounts[0]?.id ?? "";
    const withSession = { ...withAccount, sessions: { [`${id}/SE`]: "abcd1234", "other/DE": "99999999" } };
    expect(removeSource(withSession, id).sessions).toEqual({ "other/DE": "99999999" });
    expect("problem" in resolveChoice(withAccount, { via: "own", source: id, country: "US" })).toBe(true);
  });

  test("validateTemplate and validateAccount reject equivalent IPv6 sticky endpoints, control chars, and duplicate countries", () => {
    const fakeSticky: ProviderTemplate = {
      ...SPLIT_TEMPLATE,
      schemes: ["http"],
      rotating: { endpoint: "[2001:0db8::1]:8000", username: "{username}", password: "{password}" },
      sticky: { endpoint: "[2001:db8::1]:8000", username: "{username}", password: "{password}" },
    };
    expect(() => validateTemplate(fakeSticky)).toThrow();
    expect(() => validateAccount({ ...ACCOUNT, username: "alice\n" })).toThrow();
    expect(() => validateAccount({ ...ACCOUNT, countries: ["SE", "SE"] })).toThrow();
    expect(() => validateAccount({ ...ACCOUNT, username: "" })).toThrow();
    const portStickyOnly: ProviderTemplate = {
      ...SPLIT_TEMPLATE,
      schemes: ["http"],
      rotating: { endpoint: "gw.example.com:823", username: "{username}", password: "{password}" },
      sticky: { endpoint: "gw.example.com:{port}", username: "{username}", password: "{password}" },
    };
    expect(usesPortFor(portStickyOnly, "rotating")).toBe(false);
    expect(usesPortFor(portStickyOnly, "sticky")).toBe(true);
  });

  test("readCountries and readProviderLine ignore non-ASCII sharp-s uppercasing", () => {
    expect(readCountries("ß")).toEqual({ unknown: "ß" });
    const line = readProviderLine({
      scheme: "http",
      host: "gate.decodo.com",
      port: 7000,
      credentials: { username: "user-alice-country-ß", password: "pw" },
    });
    expect(line).toBeNull();
  });

  test("connectChoice drops a removed desktop country once desktopCountries has loaded", () => {
    const base: View = {
      situation: { kind: "off" },
      choice: { via: "desktop", country: "FR" },
      sources: [],
      desktopCountries: ["DE", "SE"],
      blockWebRtc: false,
      webRtcProblem: null,
      isLoginRejected: false,
      coversPrivateWindows: true,
    };
    expect(connectChoice(base)).toEqual({ via: "desktop", country: "DE" });
    expect(connectChoice({ ...base, desktopCountries: null })).toEqual({ via: "desktop", country: "FR" });
  });

  test("readBackup rejects empty credentials objects and control characters", () => {
    const raw = JSON.parse(writeBackup(addProxies(EMPTY, { text: "203.0.113.7:8080", scheme: "http", country: null }).saved)) as {
      proxies: Array<Record<string, unknown>>;
    };
    const [first] = raw.proxies;
    if (!first) {
      throw new Error("expected proxy in backup");
    }
    first["credentials"] = { username: "", password: "" };
    expect(() => readBackup(JSON.stringify(raw))).toThrow();
    first["credentials"] = { username: "alice\r\n", password: "pw" };
    expect(() => readBackup(JSON.stringify(raw))).toThrow();
  });
});
