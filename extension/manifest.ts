/** One manifest for each browser, from the parts they share. */

/**
 * The public half of the key that fixes the Chromium extension ID, so that `ekorre-nmh` can name it.
 * The private half is `chromium-key.pem`, which git ignores.
 */
export const CHROMIUM_KEY =
  "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA1wnwgzyTXG/SXum0RKV9FkisaNKuQZPHef60ArC+t+8SdEBS3gNb9wWYBrpO2jlW5o3Fr340fH6nW+EKap+XUV7x9XyVuU31S1sloXhA0eIEkp+afv25QbV0hWWa2DM0Tz2xeH7z1LH+xzNUFKbPdPpRcPL7fGdc/ko+IsPxqXG62nma+3pynpPyOl1FuzhpY4Bcc0oZrAYlGu93SJZkytPivy8D33UqEos83nEf9ET+3xR3RgQ6BXhBZV0Rb5fyrz9z+QWls6BekTNkuGN973bK1xSFO7Tpx4YuFqhSOHM3kiPzO7xC3ruEdYU7oLs3+R2Ewh+AFXJn9mj2pbujjQIDAQAB";

export const FIREFOX_ID = "ekorre@micr.dev";

const SIZES = [16, 32, 48, 128] as const;

function icons(name: "on" | "off"): Record<string, string> {
  return Object.fromEntries(SIZES.map((size) => [String(size), `icons/${name}-${size}.png`]));
}

function shared(version: string) {
  return {
    manifest_version: 3,
    name: "Ekorre",
    version,
    description: "Switches countries through your own proxies.",
    homepage_url: "https://github.com/Microck/ekorre",
    icons: icons("on"),
    action: { default_title: "Ekorre", default_popup: "popup.html", default_icon: icons("off") },
    options_ui: { page: "options.html", open_in_tab: true },
    host_permissions: ["<all_urls>"],
  };
}

const PERMISSIONS = ["proxy", "privacy", "storage", "nativeMessaging", "webRequest"];

export function chromiumManifest(version: string) {
  return {
    ...shared(version),
    key: CHROMIUM_KEY,
    // `Uint8Array.toHex` needs 140.
    minimum_chrome_version: "140",
    permissions: [...PERMISSIONS, "webRequestAuthProvider"],
    background: { service_worker: "background.js", type: "module" },
    incognito: "spanning",
  };
}

export function firefoxManifest(version: string) {
  return {
    ...shared(version),
    permissions: [...PERMISSIONS, "webRequestBlocking"],
    background: { scripts: ["background.js"], type: "module" },
    browser_specific_settings: {
      gecko: {
        id: FIREFOX_ID,
        strict_min_version: "140.0",
        // The proxy that the user chose sees the addresses they visit. Nothing goes to Ekorre.
        data_collection_permissions: { required: ["browsingActivity"] },
      },
    },
  };
}
