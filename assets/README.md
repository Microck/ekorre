# Ekorre assets

| Path | Contents |
| --- | --- |
| `theme.json` | Color, type, spacing, elevation, and contrast tokens |
| `icons/` | Squirrel masters, app, tray, browser extension, and UI icons |
| `fonts/` | Bundled typefaces and SIL OFL 1.1 licenses |
| `flags/` | One small flag SVG per country, with its MIT license |
| `backgrounds/` | World map SVG and per-country pin coordinates |

See `docs/UI_REDESIGN.md` for how each screen uses these tokens.

## Swapping the logo

Four SVG files generate every raster icon in the project:

1. Replace these files in `icons/` using the exact same filenames, a square `viewBox`, a transparent background, and `width="512" height="512"` on the root `<svg>`.
2. Run `bash assets/icons/build.sh`. Copy `icons/ekorre-on.svg` to `../docs-site/public/brand/ekorre.svg` when the full logo changes.

| Master | State | Used for |
| --- | --- | --- |
| `ekorre-on.svg` | Connected / blocked (masked) | 48 px and up |
| `ekorre-off.svg` | Disconnected (unmasked) | 48 px and up |
| `ekorre-on-small.svg` | Connected / blocked (head only) | 32 px and below, header, map pin, and tray |
| `ekorre-off-small.svg` | Disconnected (head only) | 32 px and below, header, map pin, and tray |

The small masters omit the body so the face stays legible at small sizes. Both sizes use a white outline for contrast on dark panels. A simpler replacement logo can use the same SVG for both sizes.

`build.sh` requires `rsvg-convert`, ImageMagick 7 (`magick`), and `jq` (and uses `optimo` if installed). It wipes and regenerates `app/`, `tray/`, and `extension/`, so never hand-edit generated PNGs. All output PNGs are 8-bit RGBA. Keep the four filenames unchanged and no application code needs updating, except for the mask below.

`ekorre-mask-small.svg` is the mask of `ekorre-on-small.svg` alone, in the same `viewBox`, so it lies exactly on the mask in that picture. The window lets it hang above the unmasked head and lowers it onto the face. It holds the paths of the mask as they are in the master, from the white face to the beard, over the face path in black with an 8 unit stroke for the outline. `build.sh` does not make it: after a change to `ekorre-on-small.svg`, copy the paths again.

## Generated icons

| Path in `icons/` | Role |
| --- | --- |
| `ekorre-on.png`, `ekorre-off.png` | 512 px rendered logos |
| `app/ekorre-{32,64,128,256,512}.png` | Desktop app icons |
| `app/ekorre.ico` | Multi-size Windows icon (16, 24, 32, 48, 64, 128, 256 px) |
| `tray/tray-{state}-{22,32,64}.png` | Fixed-size tray icons |
| `tray/tray-{state}.png` | 64 px tray icon for toolkits that scale a single image |
| `extension/{on,off}-{16,32,48,128}.png` | Browser extension toolbar and manifest icons |

Each tray state uses a distinct shape in addition to color, so status never relies on color alone. `build.sh` reads tray badge colors from `tray` in `theme.json`.

| Tray state | Face | Badge shape |
| --- | --- | --- |
| `on` | Masked | Solid green disc |
| `off` | Unmasked | Neutral ring |
| `connecting` | Masked | Amber ring |
| `blocked` | Masked | Red disc with white bar |

`ekorre-on.svg` and `ekorre-off.svg` share the same `viewBox`, ground line, and scale so the mascot never shifts when toggling states.

## Flags

`flags/flags.json` maps each ISO code that Ekorre knows to a 3:2 SVG. The files come unchanged from [country-flag-icons](https://github.com/catamphetamine/country-flag-icons) 1.6.20, folder `3x2`. To update them, replace the values with the files of a newer npm package. Always show the country name beside a flag, because some flags are nearly the same. Ship `country-flag-icons-MIT.txt` in every distribution.

## Interface icons

`icons/ui/` contains 21 monochrome outline icons drawn on a 20 x 20 grid with a 1.75 stroke and round caps. They use `currentColor` and render cleanly from 14 to 20 px.

`ring-quarter.svg` draws one quarter of the map-pin progress ring on an 80 x 80 grid; rotate by 90 degrees per connection stage. `ring-spark.svg` is the short light that runs along the same ring while something is pending.

`build.sh` leaves `icons/ui/` untouched. All UI icons are original to Ekorre and share its license.

## Fonts

| File | Typeface | Weights | Role |
| --- | --- | --- | --- |
| `schibsted-grotesk.ttf`, `.woff2` | Schibsted Grotesk 1.100 (Bakken & Bæck, Henrik Kongsvoll) | 400 to 900, variable | Interface copy |
| `commit-mono.ttf`, `.woff2` | Commit Mono 1.143 (Eigil Nikolajsen) | 400 | IPs, ports, proxy strings, byte counts |

Both typefaces use the SIL Open Font License 1.1 with no Reserved Font Names. Ship `schibsted-grotesk-OFL.txt` and `commit-mono-OFL.txt` in every distribution.

- Copyright 2023 The Schibsted-Grotesk Project Authors, https://github.com/schibsted/schibsted-grotesk
- Copyright 2023 Commit Mono authors, https://github.com/eigilnikolajsen/commit-mono

`ekorre-ui` embeds the TTF files; `extension/` bundles the WOFF2 files (compressed copies of the exact same TTFs). Both cover every country name in `ekorre-core`.

Family names: `Schibsted Grotesk` and `CommitMono`. Keep `tnum` disabled on Schibsted Grotesk because it widens periods and commas; use CommitMono for tabular numeric readouts.

## World map

| File | Contents |
| --- | --- |
| `backgrounds/world-map.svg` | 205 country paths keyed by ISO alpha-2 `id` (196 kB) |
| `backgrounds/country-points.json` | `[x, y, span]` pin coordinates for all 250 `ekorre-core` country codes |

Mercator projection at 2880 x 1933 units (8 units per degree of longitude). `[x, y]` marks the pin tip; `span` sets the visible map width across 340 px (200 for small countries up to 600 for large ones). The 45 codes without SVG paths are 44 micro-territories and Antarctica.

Land and ocean fills match `map.land` and `map.ocean` in `theme.json`; update both if those tokens change. Shapes and coordinates come from public-domain [Natural Earth](https://www.naturalearthdata.com/) data and take no position on territorial disputes.

## Theme tokens

`theme.json` defines every color in both `hex` (8-digit hex ends with alpha) and `oklch` within sRGB.

| Key | Role |
| --- | --- |
| `primitive` | Raw color ramps (do not reference directly from components) |
| `color` | Semantic roles: `bg`, `text`, `border`, `map`, `accent`, `success`, `danger`, `warning` |
| `action` | Button resting, hover, pressed, and label colors |
| `status` | Per-state label, text, pin ring (`indicator`), map fill (`map`), and tray asset |
| `tray` | Tray badge colors (`build.sh` reads these; rebuild icons after editing) |
| `typography`, `space`, `radius`, `border-width`, `size` | Type scale and layout geometry |
| `elevation`, `motion` | Shadows, panel blur, and the length and easing of every animation |
| `contrast` | Verified WCAG 2.2 pairs asserted in tests |

Always pair status colors with explicit text labels. Amber indicates partial or degraded protection.

`border.subtle`, `border.default`, `border.separator`, and `border.highlight` are decorative (below 3:1). Use `border.strong` for input outlines and `border.focus` for focus rings.

## Contrast verification

All 112 pairs pass WCAG 2.2 (rounded down; minimum 4.5:1 for text, 3:1 for controls/indicators; `text.disabled` is exempt). The translucent `panel` column is measured over `#261c11`, the lightest possible map color behind it.

| Foreground | `page` | `surface` | `raised` | `raised-hover` | `sunken` | `panel` |
| --- | --- | --- | --- | --- | --- | --- |
| `text.primary` | 14.94 | 13.55 | 11.85 | 10.07 | 16.21 | 14.37 |
| `text.secondary` | 9.57 | 8.68 | 7.59 | 6.45 | 10.38 | 9.20 |
| `text.tertiary` | 6.94 | 6.29 | 5.50 | 4.67 | 7.53 | 6.67 |
| `accent.text` | 8.76 | 7.95 | 6.95 | 5.90 | 9.51 | 8.42 |
| `success.text` | 10.58 | 9.60 | 8.40 | 7.13 | 11.48 | 10.18 |
| `danger.text` | 7.67 | 6.95 | 6.08 | 5.17 | 8.32 | 7.37 |
| `warning.text` | 11.24 | 10.19 | 8.91 | 7.57 | 12.19 | 10.80 |
| `danger.text-strong` | 5.98 | 5.42 | do not use | do not use | 6.49 | 5.75 |
| `border.strong` | 4.70 | 4.26 | 3.73 | do not use | 5.10 | 4.52 |
| `border.focus` | 8.76 | 7.95 | 6.95 | 5.90 | 9.51 | 8.42 |
| `success.indicator` | 8.07 | 7.32 | 6.40 | 5.44 | 8.76 | 7.76 |
| `danger.indicator` | 5.29 | 4.80 | 4.19 | 3.56 | 5.74 | 5.08 |
| `warning.indicator` | 9.16 | 8.30 | 7.26 | 6.17 | 9.94 | 8.80 |

Additional verified pairs:

| Foreground | Background | Ratio | Minimum |
| --- | --- | --- | --- |
| `text.primary` | `bg.header` | 7.25 | 4.5 |
| `border.focus` | `bg.header` | 4.25 | 3 |
| `text.primary` | `bg.header-hover` | 5.99 | 4.5 |
| `border.focus` | `bg.header-hover` | 3.51 | 3 |
| `text.secondary` | `bg.header` | 4.64 | 3 |
| `success.on-solid` | `success.solid` | 4.63 | 4.5 |
| `success.on-solid` | `success.solid-hover` | 5.28 | 4.5 |
| `success.on-solid` | `success.solid-active` | 6.27 | 4.5 |
| `danger.on-solid` | `danger.solid` | 4.68 | 4.5 |
| `danger.on-solid` | `danger.solid-hover` | 5.31 | 4.5 |
| `danger.on-solid` | `danger.solid-active` | 6.23 | 4.5 |
| `warning.on-solid` | `warning.solid` | 9.94 | 4.5 |
| `warning.on-solid` | `warning.solid-hover` | 8.65 | 4.5 |
| `text.on-accent` | `accent.solid` | 5.82 | 4.5 |
| `text.on-accent` | `accent.solid-hover` | 5.09 | 4.5 |
| `text.on-accent` | `accent.solid-active` | 7.34 | 4.5 |
| `action.secondary.text` | `action.secondary.bg` | 8.40 | 4.5 |
| `action.secondary.text` | `action.secondary.bg-hover` | 5.99 | 4.5 |
| `action.secondary.text` | `action.secondary.bg-active` | 10.07 | 4.5 |
| `status.connected.title` | `status.connected.bg` | 8.69 | 4.5 |
| `status.connected.body` | `status.connected.bg` | 12.28 | 4.5 |
| `status.connected.indicator` | `bg.sunken` | 8.76 | 3 |
| `status.connecting.title` | `status.connecting.bg` | 11.85 | 4.5 |
| `status.connecting.body` | `status.connecting.bg` | 11.85 | 4.5 |
| `status.connecting.indicator` | `bg.sunken` | 16.21 | 3 |
| `status.disconnected.title` | `status.disconnected.bg` | 6.59 | 4.5 |
| `status.disconnected.body` | `status.disconnected.bg` | 12.84 | 4.5 |
| `status.disconnected.indicator` | `bg.sunken` | 5.74 | 3 |
| `status.blocked.title` | `status.blocked.bg` | 5.14 | 4.5 |
| `status.blocked.body` | `status.blocked.bg` | 12.84 | 4.5 |
| `status.blocked.indicator` | `bg.sunken` | 5.74 | 3 |
| `status.proxy-bypass.title` | `status.proxy-bypass.bg` | 9.16 | 4.5 |
| `status.proxy-bypass.body` | `status.proxy-bypass.bg` | 12.19 | 4.5 |
| `status.proxy-bypass.indicator` | `bg.sunken` | 9.94 | 3 |
| `accent.text` | `accent.subtle` | 7.24 | 4.5 |
| `text.primary` | `accent.subtle` | 12.34 | 4.5 |
| `text.inverse` | `text.primary` | 16.21 | 4.5 |

## Logo provenance

Nano Banana restyled the previous full logo using the in-app head as a reference. The unmasked version pairs the same body with the head from `ekorre-off-small.svg`, cropped from an OpenVector trace of artwork supplied by the project owner.

OpenVector 0.3.1 traced both full-size masters from 1024 px transparent renders of the cleaned artwork. The batch used stacked SVG output, a 16-pixel minimum region and a fixed palette of black, white, `#8a5430`, `#f3e3d0`, `#b3b3b3` and transparency.

The previous mask and pose came from the logo of the Spanish political party Se Acabó La Fiesta (SALF) on [Wikipedia](https://en.wikipedia.org/wiki/File:Logo_of_the_Se_Acab%C3%B3_La_Fiesta.png), hosted there as non-free fair-use media. No reuse license is on file for the SALF logo, so replace the four master SVGs before shipping public builds.
