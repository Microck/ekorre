/** `Shell` on the browser's own APIs. The two browsers agree on everything in this file. */

import type { Shell } from "./controller.ts";
import type { View } from "./messages.ts";
import type { Situation } from "./route.ts";
import { EMPTY } from "./store.ts";
import type { Saved } from "./store.ts";

const SAVED_KEY = "saved";
const ICON_SIZES = [16, 32, 48, 128] as const;

/** Written by `build.ts` from `assets/theme.json`. */
declare const BADGE_COLORS: { readonly background: string; readonly text: string };

/**
 * The squirrel wears its mask while nothing leaves this browser with the real address, so also while
 * traffic is blocked. The desktop app follows the same rule.
 */
export function isMasked({ kind }: Situation): boolean {
  return kind !== "off" && kind !== "unprotected";
}

export function browserShell(publish: (view: View) => void): Shell {
  return {
    publish,
    async load() {
      const stored = await chrome.storage.local.get<Record<string, Saved>>(SAVED_KEY);
      return stored[SAVED_KEY] ?? EMPTY;
    },
    async save(saved) {
      await chrome.storage.local.set({ [SAVED_KEY]: saved });
    },
    async setWebRtcPolicy(policy) {
      const problem =
        "Another extension or a policy controls WebRTC, so websites may see your public IP address.";
      try {
        // Firefox has a value that Chromium's types do not know.
        const setting = chrome.privacy.network
          .webRTCIPHandlingPolicy as chrome.types.ChromeSetting<string>;
        if (policy === null) {
          await setting.clear({});
          return null;
        }
        await setting.set({ value: policy });
        const { value } = await setting.get({});
        return value === policy ? null : problem;
      } catch {
        return policy === null ? null : problem;
      }
    },
    coversPrivateWindows: () => chrome.extension.isAllowedIncognitoAccess(),
    async showIcon(situation, title) {
      const name = isMasked(situation) ? "on" : "off";
      const path = Object.fromEntries(
        ICON_SIZES.map((size) => [size, `/icons/${name}-${size}.png`]),
      );
      const needsUser = situation.kind === "blocked" || situation.kind === "unprotected";
      await Promise.all([
        chrome.action.setIcon({ path }),
        chrome.action.setTitle({ title }),
        chrome.action.setBadgeText({ text: needsUser ? "!" : "" }),
        chrome.action.setBadgeBackgroundColor({ color: BADGE_COLORS.background }),
        chrome.action.setBadgeTextColor({ color: BADGE_COLORS.text }),
      ]);
    },
  };
}
