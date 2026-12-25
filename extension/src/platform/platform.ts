/** What differs between the browsers. `build.ts` picks one implementation. */

import type { Prepared, Route } from "../route.ts";
import type { UpstreamProxy } from "../shared/value.ts";

export interface Platform {
  /** The protocol for the desktop app's port, which speaks both. */
  readonly leaseScheme: "http" | "socks5";
  /** Fits a proxy to what this browser can do. */
  prepare(proxy: UpstreamProxy): Promise<Prepared>;
  /**
   * Sends all web traffic through `route`. A failed route is an error page, never a direct request.
   */
  apply(route: Route): Promise<void>;
  /** Why this extension does not control the proxy, or `null` when it does. */
  conflict(): Promise<string | null>;
  /** The proxy of `route` took this login, or turned it down. */
  noteLogin(route: Route, isAccepted: boolean): Promise<void>;
  /** The browser has started, so whatever it remembered in memory is gone. */
  browserStarted(): Promise<void>;
  /**
   * Whether a login goes out as the answer to a prompt. If not, the browser sends it unasked, and a
   * prompt means that the proxy turned it down.
   */
  readonly answersPrompts: boolean;
  /** Whether a `{session}` value has to stay the same until the browser restarts. */
  readonly keepsSessions: boolean;
  /** The strictest policy that this browser offers. */
  readonly webRtcPolicy: string;
}
