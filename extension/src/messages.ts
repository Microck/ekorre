/** What the popup and the options page say to the background script, and what they see of it. */

import type { Choice, Situation } from "./route.ts";
import type { CountryCode } from "./shared/countries.ts";
import type { ProviderAccount } from "./shared/template.ts";
import type { Scheme } from "./shared/value.ts";

/** The name of the port that carries every `View`. It also tells the background that a page is open. */
export const VIEW_PORT = "view";

/** One saved proxy or account. Pages never get a password back. */
export interface SourceView {
  readonly id: string;
  /** `host:port`, or the name of the provider for an account. */
  readonly label: string;
  readonly isAccount: boolean;
  readonly scheme: Scheme;
  readonly username: string | null;
  /** Empty when the user set none. */
  readonly countries: ReadonlyArray<CountryCode>;
  /** Whether Ekorre can ask the provider for any other country through this proxy. */
  readonly asksForCountry: boolean;
}

export interface View {
  readonly situation: Situation;
  readonly choice: Choice | null;
  /** The countries of the desktop app, or `null` without it. */
  readonly desktopCountries: ReadonlyArray<CountryCode> | null;
  readonly sources: ReadonlyArray<SourceView>;
  readonly blockWebRtc: boolean;
  /** Set when WebRTC can still show the real address although it should not. */
  readonly webRtcProblem: string | null;
  /** The proxy turned down the login of the current route. */
  readonly isLoginRejected: boolean;
  /** The user has to allow private windows by hand, so the popup points it out. */
  readonly coversPrivateWindows: boolean;
}

export type Command =
  | { readonly type: "turn_on"; readonly choice: Choice }
  | { readonly type: "turn_off" }
  | { readonly type: "block_webrtc"; readonly isOn: boolean }
  | {
      readonly type: "add_proxies";
      readonly text: string;
      readonly scheme: Scheme;
      readonly country: CountryCode | null;
    }
  | { readonly type: "add_account"; readonly account: ProviderAccount }
  | { readonly type: "remove_source"; readonly id: string }
  | { readonly type: "backup" }
  | { readonly type: "restore"; readonly text: string };

export type Reply =
  | { readonly type: "done" }
  | { readonly type: "added"; readonly count: number }
  | { readonly type: "backup"; readonly text: string }
  | { readonly type: "failed"; readonly message: string };
