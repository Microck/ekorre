import { beforeAll, expect, test } from "bun:test";
import { join } from "node:path";
import theme from "../../assets/theme.json";
import { COUNTRIES } from "../src/shared/countries.ts";
import { CHROMIUM_KEY, FIREFOX_ID } from "../manifest.ts";

const ROOT = join(import.meta.dir, "..");
const BROWSERS = ["chromium", "firefox"] as const;

const file = (browser: string, name: string) => Bun.file(join(ROOT, "dist", browser, name));

beforeAll(async () => {
  const build = Bun.spawn(["bun", "run", "build.ts"], { cwd: ROOT, stdout: "ignore" });
  expect(await build.exited).toBe(0);
});

test("the host allows exactly these two extensions", async () => {
  const source = await Bun.file(join(ROOT, "../crates/ekorre-nmh/src/install.rs")).text();
  // Chromium's own rule: the first 16 bytes of the hash, with a to p for the hex digits.
  const hash = new Bun.CryptoHasher("sha256")
    .update(Uint8Array.fromBase64(CHROMIUM_KEY))
    .digest("hex");
  const id = Array.from(hash.slice(0, 32), (digit) =>
    String.fromCodePoint(97 + Number.parseInt(digit, 16)),
  ).join("");
  expect(source).toContain(`CHROMIUM_EXTENSION_ID: &str = "${id}"`);
  expect(source).toContain(`FIREFOX_EXTENSION_ID: &str = "${FIREFOX_ID}"`);
});

test.each(BROWSERS)("every file that the %s manifest and pages name exists", async (browser) => {
  const manifest = await file(browser, "manifest.json").json();
  const names = [
    ...Object.values<string>(manifest.icons),
    ...Object.values<string>(manifest.action.default_icon),
    manifest.action.default_popup,
    manifest.options_ui.page,
    ...(manifest.background.scripts ?? [manifest.background.service_worker]),
    ...["popup.js", "options.js", "ui.css"],
    ...["on", "off"].flatMap((name) => [16, 32, 48, 128].map((size) => `icons/${name}-${size}.png`)),
  ];
  // The fonts must ship with their licences.
  const fonts = ["schibsted-grotesk", "commit-mono"].map((font) => `fonts/${font}-OFL.txt`);
  const heads = ["on", "off"].map((name) => `icons/ekorre-${name}-small.svg`);
  const css = await file(browser, "ui.css").text();
  const linked = [...css.matchAll(/url\("([^"]+)"\)/g)].map(([, name]) => name ?? "");
  expect(linked).toContain("fonts/schibsted-grotesk.woff2");
  const map = ["map/world-map.svg", "map/country-points.json"];
  const flags = [
    "flags/country-flag-icons-MIT.txt",
    ...COUNTRIES.map((country) => `flags/${country}.svg`),
  ];
  for (const name of [...names, ...fonts, ...heads, ...map, ...flags, ...linked]) {
    expect([name, await file(browser, name).exists()]).toEqual([name, true]);
  }
});

test("each browser asks for the permissions that its code uses", async () => {
  const chromium = await file("chromium", "manifest.json").json();
  const firefox = await file("firefox", "manifest.json").json();
  const shared = ["proxy", "privacy", "storage", "nativeMessaging", "webRequest"];
  expect(chromium.permissions).toEqual([...shared, "webRequestAuthProvider"]);
  expect(firefox.permissions).toEqual([...shared, "webRequestBlocking"]);
  for (const { manifest_version, host_permissions } of [chromium, firefox]) {
    expect([manifest_version, host_permissions]).toEqual([3, ["<all_urls>"]]);
  }
  expect(firefox.browser_specific_settings.gecko).toEqual({
    id: "ekorre@micr.dev",
    strict_min_version: "140.0",
    data_collection_permissions: { required: ["browsingActivity"] },
  });
});

test("each package holds only its own browser's code", async () => {
  expect(await file("chromium", "background.js").text()).not.toContain("browser.proxy.onRequest");
  expect(await file("firefox", "background.js").text()).not.toContain("FindProxyForURL");
});

test("every colour comes from the theme, and every variable in use exists", async () => {
  const css = await file("chromium", "ui.css").text();
  expect(css).toContain(`--bg-page: ${theme.color.bg.page.hex};`);
  expect(css).toContain(`--action-connect-bg: ${theme.action.connect.bg.hex};`);
  expect(await Bun.file(join(ROOT, "src/ui/ui.css")).text()).not.toMatch(/#[0-9a-f]{3,8}\b|rgb|oklch/i);
  const defined = new Set([...css.matchAll(/(--[\w-]+):/g)].map(([, name]) => name));
  const used = [...css.matchAll(/var\((--[\w-]+)\)/g)].map(([, name]) => name);
  expect(used.filter((name) => !defined.has(name))).toEqual([]);
});
