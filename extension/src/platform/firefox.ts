/** Firefox asks the extension about every request, through `proxy.onRequest`. */

import type { Prepared, Route } from "../route.ts";
import { canonicalHost, isIpv4 } from "../shared/import.ts";
import type { Credentials, UpstreamProxy } from "../shared/value.ts";
import type { Platform } from "./platform.ts";

/** `proxy.ProxyInfo`, as far as Ekorre uses it. */
export interface ProxyInfo {
  readonly type: "direct" | "http" | "https" | "socks4" | "socks";
  readonly host?: string;
  readonly port?: number;
  readonly username?: string;
  readonly password?: string;
  readonly proxyDNS?: boolean;
  readonly proxyAuthorizationHeader?: string;
  readonly connectionIsolationKey?: string;
}

/** The final `null` ends the list. Without it Firefox goes on with its own settings. */
export type ProxyAnswer = undefined | ProxyInfo | readonly [ProxyInfo, null];

/** Nothing listens on port 1, so every request fails at once. */
const DEAD_PROXY: ProxyAnswer = [{ type: "http", host: "127.0.0.1", port: 1 }, null];

/** The answer for a request to `url`. */
export function answerRequest(route: Route, url: string): ProxyAnswer {
  if (route.kind === "direct") {
    // The browser's own proxy settings still count, and `{type: "direct"}` would override them.
    return undefined;
  }
  // Chromium always does this, so both browsers reach a server on this computer.
  if (isLocal(url)) {
    return { type: "direct" };
  }
  return route.kind === "blocked" ? DEAD_PROXY : [proxyInfo(route), null];
}

function proxyInfo(route: Extract<Route, { kind: "proxy" }>): ProxyInfo {
  const { scheme, host, port, login } = route;
  // Firefox reuses open connections, and a gateway's connections keep the country they began with.
  const isolation = login ? { connectionIsolationKey: JSON.stringify(login) } : {};
  if (scheme === "http" || scheme === "https") {
    // Only the TLS kind follows this. It also covers the requests that extensions may not see.
    const header =
      login && scheme === "https" ? { proxyAuthorizationHeader: basicAuth(login) } : {};
    return { type: scheme, host, port, ...header, ...isolation };
  }
  // SOCKS4a carries only a username (user ID), never a password.
  const auth = login
    ? scheme === "socks5"
      ? { username: login.username, password: login.password }
      : { username: login.username }
    : {};
  return {
    type: scheme === "socks5" ? "socks" : "socks4",
    host,
    port,
    // Firefox would look names up itself, which shows every website to the local network.
    proxyDNS: true,
    ...auth,
    ...isolation,
  };
}

function basicAuth({ username, password }: Credentials): string {
  return `Basic ${new TextEncoder().encode(`${username}:${password}`).toBase64()}`;
}

/** What Firefox says about the proxy of a request, in `webRequest` details. */
export interface RequestProxy {
  readonly type: string;
  readonly host: string;
  readonly port: number;
}

/**
 * The `Proxy-Authorization` header for a request, or `null` when it must not carry one.
 *
 * Firefox takes `proxyAuthorizationHeader` for an HTTP proxy and then ignores it. Answering its
 * login prompt instead would make Firefox remember the login, and send it for every later country
 * on the same gateway. A header on the request works: Firefox moves it to the `CONNECT` of a tunnel
 * and keeps it out of what the website gets. The request has to be on its way to exactly this
 * proxy, because on a direct route the website would read the login.
 */
export function proxyLoginHeader(route: Route, proxy: RequestProxy | null): string | null {
  const isForProxy =
    route.kind === "proxy" &&
    (route.scheme === "http" || route.scheme === "https") &&
    proxy?.type === route.scheme &&
    canonicalHost(proxy.host) === canonicalHost(route.host) &&
    proxy.port === route.port;
  return isForProxy && route.login ? basicAuth(route.login) : null;
}

/** The addresses that Chromium never sends to a proxy: this computer and link-local ones. */
export function isLocal(url: string): boolean {
  let host: string;
  try {
    host = new URL(url).hostname.replaceAll(/^\[|\]$/g, "").replace(/\.$/, "");
  } catch {
    return false;
  }
  if (isIpv4(host)) {
    return host.startsWith("127.") || host.startsWith("169.254.") || host === "0.0.0.0";
  }
  return (
    host === "localhost" ||
    host.endsWith(".localhost") ||
    host === "::1" ||
    host === "::" ||
    /^fe[89ab][0-9a-f]:/.test(host)
  );
}

export class FirefoxPlatform implements Platform {
  readonly leaseScheme = "socks5";
  readonly answersPrompts = false;
  readonly keepsSessions = false;
  readonly webRtcPolicy = "proxy_only";
  #route: Route = { kind: "blocked" };

  /** `ready` settles once the first route is known. Requests wait for it at browser start. */
  constructor(ready: () => Promise<void>) {
    browser.proxy.onRequest.addListener(
      async ({ url }) => {
        // Firefox goes direct when a listener throws, so nothing may escape from here.
        try {
          await ready();
          return answerRequest(this.#route, url);
        } catch {
          return DEAD_PROXY;
        }
      },
      { urls: ["<all_urls>"] },
    );
    browser.webRequest.onBeforeSendHeaders.addListener(
      async ({ proxyInfo, requestHeaders }) => {
        try {
          await ready();
        } catch {
          return {};
        }
        const login = proxyLoginHeader(this.#route, proxyInfo);
        if (login === null) {
          return {};
        }
        const others = (requestHeaders ?? []).filter(
          ({ name }) => !/^proxy-authorization$/i.test(name),
        );
        return { requestHeaders: [...others, { name: "Proxy-Authorization", value: login }] };
      },
      { urls: ["<all_urls>"] },
      ["blocking", "requestHeaders"],
    );
  }

  async prepare({ scheme, host, port, credentials }: UpstreamProxy): Promise<Prepared> {
    return { route: { kind: "proxy", scheme, host, port, login: credentials } };
  }

  async apply(route: Route): Promise<void> {
    this.#route = route;
  }

  /**
   * Without access to every website Firefox stops asking `onRequest`, and requests go direct.
   * Firefox does not tell when another extension answers `onRequest` as well.
   */
  async conflict(): Promise<string | null> {
    return (await chrome.permissions.contains({ origins: ["<all_urls>"] }))
      ? null
      : "Firefox no longer lets Ekorre see requests. Allow access to all websites in the add-on's permissions.";
  }

  async noteLogin(): Promise<void> {}

  async browserStarted(): Promise<void> {}
}
