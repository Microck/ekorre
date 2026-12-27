/** Chromium takes a PAC script and asks for HTTP proxy logins through `onAuthRequired`. */

import type { Prepared, Route } from "../route.ts";
import { formatEndpoint } from "../shared/value.ts";
import type { Credentials, UpstreamProxy } from "../shared/value.ts";
import type { Platform } from "./platform.ts";

const PAC_NAMES = { http: "PROXY", https: "HTTPS", socks4: "SOCKS", socks5: "SOCKS5" } as const;

/** Nothing listens on port 1, so every request fails at once. */
const DEAD_PROXY = "PROXY 127.0.0.1:1";

const REMEMBERED_LOGIN =
  "Chromium keeps this gateway's last logins until it restarts. Restart the browser to use this country, or connect through the desktop app.";


/**
 * The PAC script for a route, or `null` for no proxy setting at all.
 *
 * The script names one proxy and never `DIRECT`, so Chromium has nothing to fall back to. Chromium
 * itself sends localhost and link-local addresses direct, before it asks the script.
 */
export function pacScript(route: Route): string | null {
  switch (route.kind) {
    case "direct":
      return null;
    case "blocked":
      return script(DEAD_PROXY);
    case "proxy":
      return script(`${PAC_NAMES[route.scheme]} ${formatEndpoint(route.host, route.port)}`);
  }
}

function script(proxy: string): string {
  return `function FindProxyForURL() { return ${JSON.stringify(proxy)}; }`;
}

/** What Chromium cannot do, for a proxy that it would otherwise use wrongly. */
export function chromiumProblem({ scheme, credentials }: UpstreamProxy): string | null {
  if (scheme === "socks5" && credentials) {
    return "A SOCKS5 login needs the desktop app.";
  }
  // Chromium looks names up itself for SOCKS4, which shows every website to the local network.
  return scheme === "socks4" ? "SOCKS4 needs the desktop app." : null;
}

/**
 * Chromium remembers the login of each proxy until it restarts, sends it without asking, and gives
 * extensions no way to clear it. Accounts put the country in the login, so a second country on the
 * same gateway would silently use the first one.
 *
 * `gate.example.com.` with a final dot is the same host in DNS and another one to Chromium, so a
 * gateway has room for two logins. An address has no such form. A TLS proxy gets one as well,
 * because the dot could break the check of its certificate.
 */
export function pickHost(
  { scheme, host, port }: Pick<UpstreamProxy, "scheme" | "host" | "port">,
  login: string,
  remembered: Readonly<Record<string, string>>,
): string | null {
  const isName = !host.includes(":") && !/^[\d.]+$/.test(host) && !host.endsWith(".");
  const hosts = scheme === "http" && isName ? [host, `${host}.`] : [host];
  const loginAt = (candidate: string): string | undefined =>
    remembered[loginKey({ scheme, host: candidate, port })];
  return (
    hosts.find((candidate) => loginAt(candidate) === login) ??
    hosts.find((candidate) => loginAt(candidate) === undefined) ??
    null
  );
}

function loginKey({ scheme, host, port }: Pick<UpstreamProxy, "scheme" | "host" | "port">): string {
  return `${scheme}://${formatEndpoint(host, port)}`;
}

/** Tells two logins apart without a second copy of the password on disk. */
async function fingerprint({ username, password }: Credentials): Promise<string> {
  const bytes = new TextEncoder().encode(JSON.stringify([username, password]));
  return new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)).toHex();
}

interface Logins {
  readonly [proxy: string]: { readonly login: string; readonly run: string };
}

export interface StoredItems {
  readonly rememberedLogins?: Logins;
  readonly browserRun?: string;
}

/** The part of `storage.StorageArea` in use. */
export interface Store {
  get(key: keyof StoredItems): Promise<StoredItems>;
  set(items: StoredItems): Promise<void>;
}

/**
 * The login that Chromium remembers for each proxy.
 *
 * Several prompts can come at once, and the start of the browser can fall between them. So each
 * change waits for the one before, or one would write back what another has just removed.
 *
 * Chromium forgets its logins when it ends, and keeps them when only this extension starts again.
 * Both empty `session`, but only the first comes with an `onStartup` event, and a prompt of the
 * first page can overtake that event. So each login names the run of the browser that it belongs
 * to, and the event removes those of earlier runs.
 */
export class RememberedLogins {
  #queue: Promise<unknown> = Promise.resolve();

  constructor(
    private readonly local: Store,
    private readonly session: Store,
  ) {}

  /** Waits for the changes before it, so that a new route knows about every login that went out. */
  async read(): Promise<Record<string, string>> {
    const logins = await this.#change((all) => all);
    return Object.fromEntries(Object.entries(logins).map(([proxy, { login }]) => [proxy, login]));
  }

  async add(proxy: string, login: string): Promise<void> {
    await this.#change((all, run) => ({ ...all, [proxy]: { login, run } }));
  }

  async remove(proxy: string, expectedLogin?: string): Promise<void> {
    await this.#change((all) => {
      if (expectedLogin !== undefined && all[proxy]?.login !== expectedLogin) {
        return all;
      }
      const { [proxy]: _, ...others } = all;
      return others;
    });
  }

  async browserStarted(): Promise<void> {
    await this.#change((all, run) =>
      Object.fromEntries(Object.entries(all).filter(([, entry]) => entry.run === run)),
    );
  }

  #change(edit: (logins: Logins, run: string) => Logins): Promise<Logins> {
    const result = this.#queue.then(async () => {
      const { rememberedLogins: before = {} } = await this.local.get("rememberedLogins");
      const after = edit(before, await this.#run());
      if (after !== before) {
        await this.local.set({ rememberedLogins: after });
      }
      return after;
    });
    this.#queue = result.catch(() => {});
    return result;
  }

  /** The same until the browser ends, also when the service worker stops and starts again. */
  async #run(): Promise<string> {
    const { browserRun } = await this.session.get("browserRun");
    if (browserRun !== undefined) {
      return browserRun;
    }
    const run = crypto.randomUUID();
    await this.session.set({ browserRun: run });
    return run;
  }
}

export class ChromiumPlatform implements Platform {
  readonly leaseScheme = "http";
  readonly answersPrompts = true;
  readonly keepsSessions = true;
  readonly webRtcPolicy = "disable_non_proxied_udp";
  readonly #logins = new RememberedLogins(chrome.storage.local, chrome.storage.session);

  async prepare(proxy: UpstreamProxy): Promise<Prepared> {
    const problem = chromiumProblem(proxy);
    if (problem !== null) {
      return { problem };
    }
    const { scheme, port, credentials: login } = proxy;
    const host = login
      ? pickHost(proxy, await fingerprint(login), await this.#logins.read())
      : proxy.host;
    return host === null
      ? { problem: REMEMBERED_LOGIN }
      : { route: { kind: "proxy", scheme, host, port, login } };
  }

  async apply(route: Route): Promise<void> {
    const wanted = pacScript(route);
    if (wanted === null) {
      await chrome.proxy.settings.clear({ scope: "regular" });
      return;
    }
    // The setting outlives the service worker. Writing it again would break requests in flight,
    // but only when the active config actually enforces this exact mandatory PAC script.
    const { value, levelOfControl } = await chrome.proxy.settings.get({});
    const isApplied =
      levelOfControl === "controlled_by_this_extension" &&
      value.mode === "pac_script" &&
      value.pacScript?.mandatory === true &&
      value.pacScript.data === wanted;
    if (isApplied) {
      return;
    }
    if (route.kind === "proxy" && route.login) {
      // The caller already holds the new login, so the listener is ready once this returns.
      // Requests that arrive in between must fail instead of leaving on the old route.
      await setScript(script(DEAD_PROXY));
    }
    await setScript(wanted);
  }

  async conflict(): Promise<string | null> {
    const { levelOfControl } = await chrome.proxy.settings.get({});
    switch (levelOfControl) {
      case "controlled_by_other_extensions":
        return "Another extension controls the proxy. Turn it off to use Ekorre.";
      case "not_controllable":
        return "A policy on this computer controls the proxy.";
      default:
        return null;
    }
  }

  async noteLogin(route: Route, isAccepted: boolean): Promise<void> {
    if (route.kind !== "proxy" || !route.login) {
      return;
    }
    const fp = await fingerprint(route.login);
    if (isAccepted) {
      await this.#logins.add(loginKey(route), fp);
    } else {
      // Chromium drops a login that the proxy turned down; never remove a newer country's login.
      await this.#logins.remove(loginKey(route), fp);
    }
  }

  browserStarted(): Promise<void> {
    return this.#logins.browserStarted();
  }
}

function setScript(data: string): Promise<void> {
  return chrome.proxy.settings.set({
    scope: "regular",
    // Without `mandatory`, Chromium goes direct when it cannot run the script.
    value: { mode: "pac_script", pacScript: { data, mandatory: true } },
  });
}
