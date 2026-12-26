/** Writes `dist/chromium` and `dist/firefox`, each ready to load. */

import { cp, mkdir, rm } from "node:fs/promises";
import { join } from "node:path";
import flags from "../assets/flags/flags.json" with { type: "json" };
import theme from "../assets/theme.json" with { type: "json" };
import { chromiumManifest, firefoxManifest } from "./manifest.ts";
import { version } from "./package.json" with { type: "json" };

const ROOT = import.meta.dir;
const ASSETS = join(ROOT, "../assets");

/** What a package takes from `assets/` besides the theme, and where it goes. */
const COPIES = [
  ["icons/extension", "icons"],
  ["icons/ui", "icons/ui"],
  // The heads only. The full drawings blur at the 28 to 42 px that the pages use.
  ["icons/ekorre-on-small.svg", "icons/ekorre-on-small.svg"],
  ["icons/ekorre-off-small.svg", "icons/ekorre-off-small.svg"],
  ["backgrounds", "map"],
  ["flags/country-flag-icons-MIT.txt", "flags/country-flag-icons-MIT.txt"],
  ...["schibsted-grotesk", "commit-mono"].flatMap((font) =>
    [`${font}.woff2`, `${font}-OFL.txt`].map((file) => [`fonts/${file}`, `fonts/${file}`] as const),
  ),
] as const;

/** `{bg: {page: {hex}}}` becomes `--bg-page: <hex>`. */
function colorVariables(tokens: object, prefix = ""): Array<string> {
  return Object.entries(tokens).flatMap(([name, value]: [string, unknown]) => {
    if (typeof value !== "object" || value === null) {
      return [];
    }
    return "hex" in value
      ? [`--${prefix}${name}: ${String(value.hex)};`]
      : colorVariables(value, `${prefix}${name}-`);
  });
}

/** The tokens that are not colours, as they are. */
function plainVariables(prefix: string, values: Record<string, string>): Array<string> {
  return Object.entries(values).map(([name, value]) => `--${prefix}-${name}: ${value};`);
}

/** `theme.json` as CSS variables, and one rule for the colours of each status. */
export function themeCss(): string {
  const { family, scale } = theme.typography;
  const { panel, pin, "panel-backdrop-sigma": blur } = theme.elevation;
  const shadow = ({ y, blur: spread, color }: typeof pin): string => `0 ${y} ${spread} ${color}`;
  const variables = [
    ...colorVariables(theme.color),
    ...colorVariables(theme.action, "action-"),
    ...plainVariables("space", theme.space),
    ...plainVariables("radius", theme.radius),
    ...plainVariables("border-width", theme["border-width"]),
    ...plainVariables("size", theme.size),
    ...plainVariables("elevation", { panel: shadow(panel), pin: shadow(pin), blur }),
    ...plainVariables("family", family),
    ...Object.entries(scale).flatMap(([name, { size, lineHeight, weight, letterSpacing }]) => [
      `--type-${name}: ${weight} ${size}/${lineHeight} var(--family-${name.startsWith("mono") ? "mono" : "sans"});`,
      `--tracking-${name}: ${letterSpacing};`,
    ]),
  ];
  const statuses = Object.entries(theme.status).map(
    ([name, colors]) =>
      `[data-status="${name}"] { ${colorVariables(colors, "status-").join(" ")} }`,
  );
  return `:root { color-scheme: ${theme.colorScheme}; ${variables.join(" ")} }\n${statuses.join("\n")}\n`;
}

async function build(browser: "chromium" | "firefox", manifest: object): Promise<void> {
  const out = join(ROOT, "dist", browser);
  await rm(out, { recursive: true, force: true });
  await mkdir(out, { recursive: true });
  const danger = theme.color.danger;
  const result = await Bun.build({
    entrypoints: [`src/background-${browser}.ts`, "src/ui/popup.ts", "src/ui/options.ts"].map(
      (path) => join(ROOT, path),
    ),
    outdir: out,
    target: "browser",
    format: "esm",
    // Store reviewers read this code, so it stays legible.
    minify: false,
    naming: "[name].js",
    define: {
      BADGE_COLORS: JSON.stringify({
        background: danger.solid.hex,
        text: danger["on-solid"].hex,
      }),
    },
  });
  if (!result.success) {
    throw new AggregateError(result.logs, `the ${browser} build failed`);
  }
  const background = Bun.file(join(out, `background-${browser}.js`));
  await Bun.write(join(out, "background.js"), background);
  await background.delete();
  const css = await Bun.file(join(ROOT, "src/ui/ui.css")).text();
  await Bun.write(join(out, "ui.css"), themeCss() + css);
  await Bun.write(join(out, "manifest.json"), `${JSON.stringify(manifest, null, 2)}\n`);
  for (const [from, to] of COPIES) {
    await cp(join(ASSETS, from), join(out, to), { recursive: true });
  }
  // A file for each flag, so that the popup reads only the ones in view.
  await Promise.all(
    Object.entries(flags).map(([code, svg]) => Bun.write(join(out, `flags/${code}.svg`), svg)),
  );
  await cp(join(ROOT, "src/ui/popup.html"), join(out, "popup.html"));
  await cp(join(ROOT, "src/ui/options.html"), join(out, "options.html"));
  await cp(join(ROOT, "../LICENSE"), join(out, "LICENSE"));
  console.log(`dist/${browser}`);
}

if (import.meta.main) {
  await Promise.all([
    build("chromium", chromiumManifest(version)),
    build("firefox", firefoxManifest(version)),
  ]);
}
