/**
 * Checks the colors of both modes against WCAG 2.2 AA and exits with 1 when a pair fails.
 * Text needs 4.5:1. Borders, focus rings and icons need 3:1. It reads the values from global.css and
 * code-themes.ts, so there is no second list of colors to keep in step.
 *
 * Run it with `pnpm check:contrast`, or `pnpm check:contrast --markdown` for a table.
 */
import { readFileSync } from 'node:fs';
import { codeColors } from '../src/lib/code-themes.ts';

type Rgb = readonly [number, number, number];
interface Color {
  rgb: Rgb;
  alpha: number;
}
type Mode = 'light' | 'dark';

const css = readFileSync(new URL('../src/app/global.css', import.meta.url), 'utf8').replaceAll(
  /\/\*[\s\S]*?\*\//g,
  '',
);
const problems: Array<string> = [];

function mapRgb([r, g, b]: Rgb, change: (value: number, index: number) => number): Rgb {
  return [change(r, 0), change(g, 1), change(b, 2)];
}

/** OKLCH to gamma-encoded sRGB, with the matrices of CSS Color 4. */
function oklch(name: string, l: number, c: number, h: number): Rgb {
  const angle = (h * Math.PI) / 180;
  const a = c * Math.cos(angle);
  const b = c * Math.sin(angle);
  const L = (l + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const M = (l - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const S = (l - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const linear: Rgb = [
    4.0767416621 * L - 3.3077115913 * M + 0.2309699292 * S,
    -1.2684380046 * L + 2.6097574011 * M - 0.3413193965 * S,
    -0.0041960863 * L - 0.7034186147 * M + 1.707614701 * S,
  ];
  if (linear.some((v) => v < -0.001 || v > 1.001)) {problems.push(`${name} is outside sRGB`);}

  return mapRgb(linear, (v) => {
    const x = Math.min(1, Math.max(0, v));
    return x <= 0.0031308 ? 12.92 * x : 1.055 * x ** (1 / 2.4) - 0.055;
  });
}

function hex(value: string): Color {
  const channel = (at: number) => Number.parseInt(value.slice(at, at + 2), 16) / 255;
  return { rgb: [channel(1), channel(3), channel(5)], alpha: 1 };
}

function readTokens(isBlock: (selector: string) => boolean) {
  const tokens = new Map<string, Color>();
  for (const [, selector, body] of css.matchAll(/([^{};]+)\{([^{}]*)\}/g)) {
    if (!isBlock(selector.trim())) {continue;}
    for (const [, name, value] of body.matchAll(/--color-fd-([a-z-]+):\s*([^;]+);/g)) {
      const parts = /^oklch\(([\d.]+) ([\d.]+) ([\d.]+)(?: \/ ([\d.]+))?\)$/.exec(value.trim());
      if (!parts) {throw new Error(`--color-fd-${name}: cannot read "${value}"`);}
      const [, l, c, h, alpha = '1'] = parts;
      tokens.set(name, { rgb: oklch(name, Number(l), Number(c), Number(h)), alpha: Number(alpha) });
    }
  }
  return tokens;
}

function over(top: Color, bottom: Rgb): Rgb {
  return mapRgb(top.rgb, (v, i) => v * top.alpha + bottom[i] * (1 - top.alpha));
}

function luminance(rgb: Rgb) {
  const [r, g, b] = mapRgb(rgb, (v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function ratio(a: Rgb, b: Rgb) {
  const [one, other] = [luminance(a), luminance(b)];
  return (Math.max(one, other) + 0.05) / (Math.min(one, other) + 0.05);
}

const light = readTokens((selector) => selector.startsWith('@theme'));
const tokens: Record<Mode, Map<string, Color>> = {
  light,
  dark: new Map([...light, ...readTokens((selector) => selector.startsWith('.dark'))]),
};

/** `primary/10 on card` is the primary color at 10% over a card, as Fumadocs paints active items. */
function surface(mode: Mode, name: string): Rgb {
  const [top, base] = name.split(' on ');
  if (!base) {return color(mode, name).rgb;}
  const [token, percent] = top.split('/');
  const paint = color(mode, token);
  return over({ rgb: paint.rgb, alpha: percent ? Number(percent) / 100 : paint.alpha }, surface(mode, base));
}

function color(mode: Mode, name: string): Color {
  const found = tokens[mode].get(name);
  if (!found) {throw new Error(`global.css has no --color-fd-${name}`);}
  return found;
}

const surfaces = ['background', 'card', 'popover', 'muted', 'secondary'];
const active = ['primary/10 on background', 'primary/10 on card'];
const status = ['info', 'warning', 'error', 'success', 'idea'];

const pairs: Array<[foreground: string, backgrounds: Array<string>, minimum: number]> = [
  ['foreground', [...surfaces, 'accent', ...active], 4.5],
  ['card-foreground', ['card'], 4.5],
  ['popover-foreground', ['popover'], 4.5],
  ['secondary-foreground', ['secondary'], 4.5],
  ['accent-foreground', ['accent', 'accent/50 on background', 'accent/50 on card'], 4.5],
  ['muted-foreground', [...surfaces, 'accent'], 4.5],
  ['primary', [...surfaces, 'accent', ...active], 4.5],
  ['primary-foreground', ['primary', 'primary/80 on background'], 4.5],
  ['border', surfaces, 3],
  ['ring', [...surfaces, 'accent'], 3],
  ...status.map((name): [string, Array<string>, number] => [name, ['background', 'card'], 3]),
  ['diff-add-symbol', ['card', 'diff-add on card'], 4.5],
  ['diff-remove-symbol', ['card', 'diff-remove on card'], 4.5],
];

const codeSurfaces = ['card', 'secondary', 'primary/10 on card', 'diff-add on card', 'diff-remove on card'];

const rows: Array<{ pair: string; light: number; dark: number; minimum: number }> = [];
for (const [foreground, backgrounds, minimum] of pairs) {
  for (const background of backgrounds) {
    const measure = (mode: Mode) => ratio(color(mode, foreground).rgb, surface(mode, background));
    rows.push({ pair: `${foreground} on ${background}`, light: measure('light'), dark: measure('dark'), minimum });
  }
}
for (const [name, lightColor] of Object.entries(codeColors.light)) {
  const darkColor = Object.entries(codeColors.dark).find(([key]) => key === name)?.[1] ?? '';
  for (const background of codeSurfaces) {
    rows.push({
      pair: `code ${name} on ${background}`,
      light: ratio(hex(lightColor).rgb, surface('light', background)),
      dark: ratio(hex(darkColor).rgb, surface('dark', background)),
      minimum: 4.5,
    });
  }
}

// Rounded down, so a printed 4.50 is never a 4.496.
const show = (value: number) => (Math.floor(value * 100) / 100).toFixed(2);

for (const row of rows) {
  for (const mode of ['light', 'dark'] as const) {
    if (row[mode] < row.minimum) {problems.push(`${mode}: ${row.pair} is ${show(row[mode])}, needs ${row.minimum}`);}
  }
}

if (process.argv.includes('--markdown')) {
  console.log('| Pair | Light | Dark | Minimum |\n| --- | --- | --- | --- |');
  for (const row of rows) {console.log(`| ${row.pair} | ${show(row.light)} | ${show(row.dark)} | ${row.minimum} |`);}
} else {
  for (const row of rows) {console.log(`${show(row.light).padStart(6)} ${show(row.dark).padStart(6)}  >= ${row.minimum}  ${row.pair}`);}
}

if (problems.length > 0) {
  console.error(`\n${problems.length} problems:\n${problems.join('\n')}`);
  process.exit(1);
}
console.log(`\n${rows.length * 2} pairs pass, ${rows.length} in each mode.`);
