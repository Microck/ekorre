/** Answers proxy login prompts, for the current route and for nothing else. */

import type { Route } from "./route.ts";
import type { Credentials } from "./shared/value.ts";

/** The part of `webRequest.onAuthRequired` details in use. */
export interface Challenge {
  readonly requestId: string;
  readonly isProxy: boolean;
  readonly challenger: { readonly host: string; readonly port: number };
}

export type Answer =
  /** Not a prompt of Ekorre's. The browser handles it. */
  | { readonly kind: "ignore" }
  | { readonly kind: "login"; readonly credentials: Credentials }
  /** `isRejected` when the proxy turned down the login of the current route. */
  | { readonly kind: "cancel"; readonly isRejected: boolean };

/** Enough for every request in flight. Older entries cannot come back. */
const REMEMBERED_REQUESTS = 1000;

export class ProxyAuth {
  /** Requests that already got the login. A second prompt means that it was wrong. */
  readonly #answered = new Set<string>();

  answer(route: Route, { requestId, isProxy, challenger }: Challenge): Answer {
    // Ekorre gives out the login of a proxy only to that proxy, never to a website.
    if (!isProxy || route.kind === "direct") {
      return { kind: "ignore" };
    }
    const isCurrent =
      route.kind === "proxy" &&
      challenger.port === route.port &&
      stripBrackets(challenger.host) === route.host;
    if (!isCurrent) {
      // A request that started on the last route. Its proxy must not get the new login, and a
      // prompt would only confuse.
      return { kind: "cancel", isRejected: false };
    }
    if (!route.login || this.#answered.has(requestId)) {
      return { kind: "cancel", isRejected: true };
    }
    this.#remember(requestId);
    return { kind: "login", credentials: route.login };
  }

  #remember(requestId: string): void {
    this.#answered.add(requestId);
    if (this.#answered.size > REMEMBERED_REQUESTS) {
      const [oldest] = this.#answered;
      this.#answered.delete(oldest ?? "");
    }
  }
}

function stripBrackets(host: string): string {
  return host.replace(/^\[(.*)\]$/, "$1");
}
