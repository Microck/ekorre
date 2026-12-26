/** Decides where the browser's traffic goes. Pure, so that every rule here has a test. */

import type { LeaseState, Link } from "./native/pairing.ts";
import type { CountryCode } from "./shared/countries.ts";
import type { Credentials, Scheme } from "./shared/value.ts";

export type Route =
  /** Ekorre is off, or the desktop tunnel already covers this country. */
  | { readonly kind: "direct" }
  | {
      readonly kind: "proxy";
      readonly scheme: Scheme;
      readonly host: string;
      readonly port: number;
      readonly login: Credentials | null;
    }
  /** Every request fails until the route changes. */
  | { readonly kind: "blocked" };

export type ProxyRoute = Extract<Route, { kind: "proxy" }>;

/** What the user picked. */
export type Choice =
  | { readonly via: "desktop"; readonly country: CountryCode }
  | { readonly via: "own"; readonly source: string; readonly country: CountryCode | null };

/** By field, because Chromium's storage gives the fields back in another order. */
export function isSameChoice(a: Choice | null, b: Choice | null): boolean {
  const source = (choice: Choice | null): string | null =>
    choice?.via === "own" ? choice.source : null;
  return a?.via === b?.via && a?.country === b?.country && source(a) === source(b);
}

export type Situation =
  | { readonly kind: "off" }
  | { readonly kind: "connecting" }
  | { readonly kind: "connected" }
  /**
   * The desktop tunnel carries this browser too. A second proxy would only slow it down. `seen` is
   * the country that websites see, when it is not the chosen one.
   */
  | { readonly kind: "desktop"; readonly seen?: CountryCode }
  | { readonly kind: "blocked"; readonly reason: string }
  /** Something else controls the proxy, so Ekorre can neither route nor block. */
  | { readonly kind: "unprotected"; readonly reason: string };

export interface Decision {
  readonly route: Route;
  readonly situation: Situation;
  /** The country that the desktop app should open a port for. */
  readonly lend: CountryCode | null;
}

/** A proxy of the user in the form this browser can use, or why it cannot. */
export type Prepared = { readonly route: ProxyRoute } | { readonly problem: string };

interface Facts {
  /** `null` while Ekorre is off. */
  readonly choice: Choice | null;
  /** Set when `choice` is one of the user's own proxies. */
  readonly own: Prepared | null;
  readonly link: Link;
  readonly lease: LeaseState;
  /** Chromium cannot log in to a SOCKS5 proxy, and Firefox needs no login prompt with one. */
  readonly leaseScheme: "http" | "socks5";
}

const DIRECT: Route = { kind: "direct" };
const BLOCKED: Route = { kind: "blocked" };

export function decide(facts: Facts): Decision {
  const { choice, own } = facts;
  if (!choice) {
    return { route: DIRECT, situation: { kind: "off" }, lend: null };
  }
  if (choice.via === "desktop") {
    return decideDesktop(choice.country, facts);
  }
  if (own && "route" in own) {
    return { route: own.route, situation: { kind: "connected" }, lend: null };
  }
  return block(own?.problem ?? "This proxy was removed. Choose another one.");
}

function decideDesktop(country: CountryCode, { link, lease, leaseScheme }: Facts): Decision {
  switch (link.state) {
    case "idle":
    case "connecting":
      return wait(country);
    case "lost":
      return block(link.reason, country);
    case "paired":
  }
  if (link.desktop.protection === "full_device" && link.desktop.country === country) {
    const { seen } = link.desktop;
    return { route: DIRECT, situation: { kind: "desktop", ...(seen && { seen }) }, lend: null };
  }
  // A lease for another country is on its way out.
  if (lease.state === "open" && lease.lease.country === country) {
    const { host, port, username, password } = lease.lease;
    const login = { username, password };
    return {
      route: { kind: "proxy", scheme: leaseScheme, host, port, login },
      situation: { kind: "connected" },
      lend: country,
    };
  }
  if (lease.state === "failed" && lease.country === country) {
    return block(lease.reason, country);
  }
  return wait(country);
}

/** Traffic waits, because going direct would show the real address. */
function wait(lend: CountryCode): Decision {
  return { route: BLOCKED, situation: { kind: "connecting" }, lend };
}

function block(reason: string, lend: CountryCode | null = null): Decision {
  return { route: BLOCKED, situation: { kind: "blocked", reason }, lend };
}

export function isSameRoute(a: Route, b: Route): boolean {
  if (a.kind !== "proxy" || b.kind !== "proxy") {
    return a.kind === b.kind;
  }
  return (
    a.scheme === b.scheme && a.host === b.host && a.port === b.port && isSameLogin(a.login, b.login)
  );
}

function isSameLogin(a: Credentials | null, b: Credentials | null): boolean {
  return a?.username === b?.username && a?.password === b?.password;
}
