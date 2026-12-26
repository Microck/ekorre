# Ekorre UI redesign

The visual and interaction spec for the desktop window (`crates/ekorre-ui`) and the browser popup (`extension/`). Colours, sizes and labels come from `assets/theme.json`. This file says how to combine them.

Every desktop screen and every Rune snippet below was compiled against Rune `fe9b5cfd5409a32d66958d3ecad4645197ae2c75` and drawn headless with the real theme, fonts, icons and map. The popup was drawn in Chromium. Section 10 lists what was not tested.

Sizes are in points on the desktop and CSS pixels in the popup.

## 1. The design in short

| Part | What it is | Source |
|---|---|---|
| Window | 340 x 600, at least 320 x 480 | Mullvad is 320 x 568, the same proportion |
| Header | A chestnut bar with the squirrel, the wordmark and two icon buttons | Mullvad's `MainHeader` |
| Canvas | A dark map, zoomed to the chosen country | Mullvad's globe |
| Panel | A translucent card at the bottom: state, country, address, actions | Mullvad's `ConnectionPanel` |
| Lit country | The whole country takes the colour of the state | Ekorre only. Its exits are countries, so the country is the honest unit |
| Squirrel pin | The squirrel stands on the country, with the mask on or off | Ekorre only |
| Progress ring | Four quarters, one for each `ConnectStage` | Ekorre only. A light runs along the quarter in progress |

### Departures from the brief

| The brief says | The spec says | Why |
|---|---|---|
| Mullvad's signature is a navy header | The header stays brown, as the brief asks | Mullvad's main header is green or red by state (`getVariantByTunnelState`). `#294D73` is only its default. Here the pin, the lit country and the label carry the state. For Mullvad's exact behaviour, change the one fill in section 5.1 |
| `#44AD4D` and `#E34039` buttons | `#168333` and `#d2352f` | White on Mullvad's green is 2.86:1 and on its red 4.15:1. Both fail AA |
| Tabular numerals through `tnum` | Changing figures use the monospaced font | Schibsted Grotesk's `tnum` also widens the full stop, comma and colon, so a sentence ends "directly ." |

## 2. References studied

| Product | Seen | Taken | Left out |
|---|---|---|---|
| Mullvad, 2025 and 2026 builds | Disconnected, connecting, connected, details, blocking, select location, settings, plus the source | Proportion, header, map, panel, action order, rows with an expand button, grouped settings | Spinner, chips on the resting view |
| IVPN | Main window with map and server list | A second line under each server name | Side-by-side columns |
| Proton VPN | Connected view | A map that shows the state by colour | Live traffic graph, icon rail |
| Tailscale | Window and mini window | Address in plain sight | Light, wide layout |
| Cloudflare WARP | Menu window | One obvious action | A bare toggle that explains nothing |

Mullvad's own values, read from `mullvad/mullvadvpn-app`: panel margin 16, padding 16, radius 12, blur 6, `rgba(16, 24, 35, 0.4)` closed and `0.8` open. Header 68 or 80. Spacing 4, 8, 16, 24, 32.

## 3. Tokens

### 3.1 Colour

The browns keep the order of Mullvad's navy steps at a hue of 50 to 55 in OKLCH.

| Token | Hex | Use |
|---|---|---|
| `bg.sunken` | `#16100c` | Inputs, notice strip, pin |
| `bg.page`, `map.ocean` | `#221813` | Page and sea |
| `bg.surface` | `#2d2019` | Rows inside an open country, preview rows |
| `bg.raised` | `#3b291f` | Rows |
| `bg.raised-hover`, `map.land` | `#4a3326` | Hovered row, land |
| `action.secondary.bg` | `#5b3d2c` | "Switch country" |
| `bg.header` | `#6b442d` | Header |
| `bg.panel` | `#16100cd1` | Panel, 82% opaque |
| `border.highlight` | `#f6ece61a` | The 1 pt edge of the panel and of secondary buttons |

Each `status` entry has what a state needs:

| Look | Label | `title` | `indicator` | `map` |
|---|---|---|---|---|
| `connected` | Connected | `#6de18b` | `#3cc96a` | `#345a39` |
| `connecting` | Connecting | `#f6ece6` | `#f6ece6` | `#6a4a38` |
| `disconnected` | Disconnected | `#f8907c` | `#f8554c` | `#6a4a38` |
| `blocked` | Blocked connection | `#fc675c` | `#f8554c` | `#75332c` |
| `proxy-bypass` | Partly connected | `#f8c970` | `#efb229` | `#6d5327` |

Amber means "works, with a gap". Connecting is therefore cream, as in Mullvad, and not amber.

`danger.text-strong` is for the page, the panel and `bg.surface` only. On `bg.raised-hover` it falls below 4.5:1.

All 112 pairs under `contrast` pass WCAG AA. The panel pairs are measured on the lightest map colour that can be behind it.

### 3.2 Type

| Scale | Size / line | Weight | Tracking | Use |
|---|---|---|---|---|
| `wordmark` | 18 / 24 | 800 | 0.05em | EKORRE |
| `title` | 26 / 32 | 700 | -0.015em | Country in the panel |
| `heading` | 16 / 22 | 700 | 0 | Page title |
| `button` | 15 / 20 | 600 | 0 | Buttons |
| `body-strong` | 14 / 20 | 600 | 0 | Row names, section headings |
| `body` | 14 / 20 | 400 | 0 | Input text |
| `status` | 13 / 18 | 700 | 0.04em | State label, upper case |
| `label` | 13 / 18 | 500 | 0 | Sentences in the panel, field labels, row values |
| `caption` | 12 / 16 | 400 | 0 | Second lines |
| `mono` | 13 / 18 | 400 | 0 | Addresses, ports, proxy text |
| `mono-small` | 12 / 16 | 400 | 0 | Long command output |

- UI font: Schibsted Grotesk, one variable file for weights 400 to 900.
- Technical font: Commit Mono, weight 400. Do not ask for bold.
- Do not turn on `tnum` for Schibsted Grotesk.
- Store labels in sentence case and change them to upper case when drawing. The accessible name stays in sentence case.

### 3.3 Shape, depth and motion

| Token | Value |
|---|---|
| `radius.control` | 8: buttons, inputs, icon buttons |
| `radius.surface` | 10: row groups |
| `radius.panel` | 14 |
| `elevation.panel` | 0 8 24 `#00000066` |
| `elevation.pin` | 0 4 12 `#00000080` |
| `elevation.panel-backdrop-sigma` | 6 |
| `motion.easing` | `cubic-bezier(0.175, 0.885, 0.32, 1.1)`: goes a little too far and comes back. For the drawer, the mask that lands and the pin that drops |
| `motion.ease-out` | `cubic-bezier(0.23, 1, 0.32, 1)`: for what comes and goes |
| `motion.ease-in-out` | `cubic-bezier(0.77, 0, 0.175, 1)`: for the mask between two heights |

A program that reports on protection must not ease from "blocked" to "connected". So the words, the status colours and the buttons change in the first frame. The squirrel, its mask, the pin and the map move on top of that.

| What | Motion | Token |
|---|---|---|
| Mask on | Drops from above with a tilt, goes a little too far and settles. The head nods under it, and one ripple in the status colour leaves the spot | `mask-on` 300 ms, `nod` 450 ms, `ripple` 500 ms |
| Mask off | Lifts, tilts and fades. The head wobbles once | `mask-off` 240 ms, `wobble` 320 ms |
| Connecting | The mask hangs above the head and bobs. Each `ConnectStage` lowers it a step. A light runs along the quarter of the ring in progress | `mask-step` 300 ms, `bob` 2200 ms, `sweep` 1400 ms |
| Blocked | One head shake when the block arrives. None when a new attempt ends in the same block | `shake` 360 ms |
| Another country | The old map fades out over the new one, and the pin drops onto it. The pin waits for the map, which another thread draws | `map` 250 ms, `drop` 300 ms |
| Looking for the service, or setting it up | A bare head in the disc looks to both sides, and the light goes round the ring. It starts after 250 ms, so a quick answer shows nothing | `sweep` |
| Checking a proxy, or waiting for the daemon | The light goes round the ring of the pin, and the refresh icon turns | `sweep` |
| Page | Slides 16 pt from the side that it is on, and fades in. The old page goes at once. After a key there is no motion | `page` 160 ms |
| Notice strip | Opens and closes like the drawer | `notice` 180 ms |
| Press | Buttons shrink to 97%, icon buttons to 92% | `press` 120 ms |
| Details drawer | Opens and closes | `disclosure` 200 ms |

- A state decides where everything comes to rest, and each part travels there from wherever it is. A change halfway through another turns round without a jump.
- The mask may rest on the face only when `banner::logo` says so. See section 6.2.
- What repeats runs only while something is pending, at `motion.waiting-rate` (30) frames a second. An idle window draws nothing.
- Reduce Motion leaves the end states and at most a short fade.
- The root has `instant_changes`. A part that moves lifts that for itself with `animated_changes`.

## 4. Rune at the pinned revision

### 4.1 What works

| Need | API | Source in Rune |
|---|---|---|
| Bundled fonts | `AppSpec { fonts, families, .. }` | `rune-host/src/app/spec.rs:31` |
| Letter spacing | `TextStyle::tracking(points)` | `rune-core/src/tok.rs:138` |
| Icon from an SVG file | `Icon::svg(name, include_str!(..))` | `rune-text-types/src/icon/mod.rs:35` |
| Large SVG as an image | `ImageCache::svg(bytes, points, scale)` | `rune-image/src/cache/load.rs:389` |
| Layers | `.absolute_frac(x, y)`, `.pin(l, t, r, b)`, `.offset(x, y)` | `rune-el/src/el/layout/place.rs:401` |
| Blur behind the panel | `.backdrop_blur(6.0)` | `rune-el/src/el/backdrop.rs:261` |
| Vignette | `.radial_gradient(center, radius, stops)` | `rune-el/src/el/visuals/paint.rs:152` |
| Shadow | `.box_shadow(Shadow { y, blur, color, .. })` | `rune-el/src/el/visuals/paint.rs:121` |
| Hover and press fills | `.hover_fill(c)`, `.press_fill(c)` | `rune-el/src/el/visuals/interaction.rs:41` |
| Drawer | `.animated_height_auto(open, anim)` | `rune-el/src/el/layout/animated.rs:65` |
| Scrolling | `.scroll(ScrollSpec::default())` | already used in `ui.rs` |

### 4.2 Traps

| Trap | Do this |
|---|---|
| There is no `flex_none`. Children keep their size | Add `.shrink()` to the child that may get smaller |
| There is no `clip()` | `.clip_corners([0.0; 4])` for a square clip, `.clip_rounded(10.0)` for a group |
| `.hover(c)` draws over the fill | Use `.hover_fill(c)`, which replaces it |
| `tracking` is in points and the theme is in em | Multiply by the size |
| `fonts` replaces the built-in Inter | Drop `", Inter"` from the family list in `main.rs`. The theme's list goes on with `system-ui` for other scripts |
| Commit Mono's family name is `CommitMono` | Without a space |
| A scrolling or clipped parent cuts focus rings | Keep the chevron outside the scrolling part. Use an inset ring, `.focus_ring(2.0, -2.0, c)`, in groups |
| A large picture takes a few frames to reach the graphics card, and nothing is drawn until then | Keep the old map above the new one for 60 ms, then fade it out. The CPU painter does not show this, and it does not turn pictures either |
| Images decode on another thread | Draw the old map until `Image::is_ready()` is true. A map took about 0.4 s in a debug build |
| A change that no input in the window caused does not animate | Call `tx.animated()` for it, as `State::apply` does |
| Boxes beside each other round to the pixels on their own, so circles of 11 and 16 pt on one centre line are not concentric at every scale | Put one in the other with `.center()`. Rune then keeps the gaps on both sides equal |
| A border takes no room, so `.absolute(3.0, 3.0)` counts from the outer edge | Add the border yourself |
| Rune does not scale text with the system | `Cx::system_text_scale()` reports the factor. Multiply the sizes if large text is to work |

`App::srgb_blend` is on by default, so translucent colours match the popup.

### 4.3 Fonts

```rust
const FONTS: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/schibsted-grotesk.ttf"),
    include_bytes!("../../../assets/fonts/commit-mono.ttf"),
];

AppSpec {
    min_size: Some((320.0, 480.0)),
    fonts: FONTS,
    families: (&families.0, &families.1), // typography.family.sans and .mono, unchanged
    ..AppSpec::new("Ekorre", (340.0, 600.0), State::detached, ui::view)
}
```

```rust
let em = letter_spacing.trim_end_matches("em").parse::<f32>()?; // "0.04em" or "0"
TextStyle::new(size, weight).lh(line_height).tracking(em * size) // no .features("'tnum' 1")
```

### 4.4 Icons

```rust
pub static GEAR: Icon = Icon::svg("gear", include_str!("../../../assets/icons/ui/gear.svg"));

icon(&GEAR, 20.0).color(t.text).a11y_hidden()
```

The files draw with `currentColor`, so `.color()` sets every state.

### 4.5 Map

`world-map.svg` has one path for each country, with the ISO code as its `id`. `country-points.json` gives `[x, y, span]` for each code: the place of the pin, and how many map units fill 340 points.

```rust
const MAP_SIZE: f32 = 800.0; // drawn square, so a wide window shows more of the world
const PIN_Y: f32 = 132.0;    // from the top of the canvas

/// The map around one country, with that country in `fill`. `fill` is `status.<look>.map`.
fn map_svg(code: &str, [x, y, span]: [f64; 3], fill: &str) -> Vec<u8> {
    let side = span * f64::from(MAP_SIZE) / 340.0;
    let (left, top) = (x - side / 2.0, y - side / 2.0);
    MAP.replacen(
        r#"viewBox="0 0 2880 1933""#,
        &format!(r#"viewBox="{left} {top} {side} {side}""#),
        1,
    )
    .replacen(&format!(r#"id="{code}""#), &format!(r#"id="{code}" fill="{fill}""#), 1)
    .into_bytes()
}

let map = images.svg(map_svg(code, point, fill), MAP_SIZE, 2.0);
```

- Make a new image only when the country or the look changes, never in `view`.
- With no country, use `viewBox="80 -580 2800 2800"` and draw no pin.
- 44 small territories and Antarctica have a point and no shape. Their pin still lands in the right place.
- The world repeats to the left and right, so Fiji and New Zealand need no special case.

### 4.6 Canvas

```rust
let ocean = t.map_ocean;
let vignette = el().absolute(0.0, 0.0).w_full().h_full().radial_gradient(
    [0.5, 0.25],
    [400.0, 420.0],
    [(0.0, ocean.alpha(0.0)), (0.45, ocean.alpha(0.0)), (0.75, ocean.alpha(0.45)), (1.0, ocean)],
);

el().key("canvas").w_full().grow(1.0).min_h(0.0).clip_corners([0.0; 4]).fill(ocean)
    .child(
        el().key("map")
            .absolute_frac(0.5, 0.0)
            .offset(-MAP_SIZE / 2.0, PIN_Y - MAP_SIZE / 2.0)
            .size(MAP_SIZE, MAP_SIZE)
            .pixels(map.pixels())
            .a11y_hidden(),
    )
    .child(vignette)
    .children(pin)
    .child(panel)
```

### 4.7 Panel

```rust
// The column fills the canvas and packs the panel to its end, so a long panel scrolls
// and the actions stay in view.
col().absolute(0.0, 0.0).w_full().h_full().justify_end().items_center().padding(12.0).child(
    col().key("panel")
        .w_full().max_w(480.0).min_h(0.0).shrink()
        .padding(16.0).radius(14.0)
        .backdrop_blur(6.0).fill(t.panel).border(1.0, t.highlight)
        .box_shadow(Shadow { y: 8.0, blur: 24.0, color: t.panel_shadow, ..Shadow::default() })
        .child(
            col().key("scroll").w_full().min_h(0.0).shrink()
                .scroll(ScrollSpec::default())
                .child(words)
                .child(col().w_full().animated_height_auto(s.details_open, drawer).child(details)),
        )
        .children(chevron)
        .child(actions),
)
```

```rust
let drawer = Curve::tween(0.2, Easing::CubicBezier(CubicBezier::new(0.175, 0.885, 0.32, 1.1)));

let chevron = el().key("details").role("button").label("Connection details")
    .expanded(s.details_open)
    .pin(None, Some(5.0), Some(5.0), None).size(40.0, 40.0).center().radius(8.0)
    .hover_fill(t.surface_hover).focus_ring(2.0, -2.0, t.focus)
    .on_press(|s: &mut State| s.details_open = !s.details_open)
    .child(icon(&CHEVRON_UP, 20.0).icon_rotation(if s.details_open { PI } else { 0.0 }).color(t.text));
```

### 4.8 Pin

All parts are in one box on the centre line, so they move and round to the pixels as one. Circles with one centre are inside each other, which keeps them concentric at every display scale:

```rust
let circle = |size: f32, fill: Color| el().size(size, size).center().radius(size / 2.0).fill(fill);
let spot = circle(56.0, halo).child(circle(20.0, t.sunken).child(circle(16.0, t.text).child(circle(11.0, ring))));
```

| Order | Part | Size | Centre y | Fill |
|---|---|---|---|---|
| 1 | Halo | 56 | 132 | `indicator` at 25% |
| 2 | Spot edge | 20 | 132 | `bg.sunken` |
| 3 | Spot rim | 16 | 132 | `text.primary` |
| 4 | Spot | 11 | 132 | `indicator`, or `bg.sunken` while connecting |
| 5 | Tail | 16, radius 3, `.rotate(PI / 4.0)` | 106 | `bg.sunken` |
| 6 | Disc | 64 | 74 | `bg.sunken`, with `elevation.pin` |
| 7 | Ring, inside the disc at 2, 2 | 60, border 2.5 | 74 | `indicator` |
| 8 | Squirrel head | 42 | 74, and 0.6 to the right, because the drawing is left of the middle of its square | `ekorre-off-small.svg` with `ekorre-mask-small.svg` above it, or `ekorre-on-small.svg` once the mask has landed |

While connecting, four quarters replace the ring. Quarters that are done take `indicator`, the one in progress takes it at 40% and the others `border.default`. `ring-spark.svg` is the light that runs along the one in progress:

```rust
for quarter in 0..4 {
    let color = match quarter.cmp(&(stage - 1)) {
        Ordering::Less => ring,
        Ordering::Equal => ring.alpha(0.4),
        Ordering::Greater => t.track,
    };
    disc = disc.child(
        icon(&RING_QUARTER, 64.0).absolute(0.0, 0.0).icon_rotation(quarter as f32 * FRAC_PI_2).color(color),
    );
}
```

`stage` is 1 for `Blocking`, 2 for `ResolvingGateway`, 3 for `StartingTunnel` and 4 for `CheckingExit`.

## 5. Shared parts

### 5.1 Headers

| | Main | Other pages |
|---|---|---|
| Height, fill | 56, `bg.header` | 56, `bg.header` |
| Padding | 12 left, 8 right | 8 on both sides |
| Left | Squirrel head 32, gap 8, wordmark | Back button, gap 4, title in `heading`, cut with "…" |
| Right | Proxies, then Settings | Nothing |

On macOS and Windows the header is also the title bar, and dragging it moves the window. macOS keeps its own three buttons on the left. On Windows, the header ends with **Minimize** and **Close**, because the native three need 138 of the 340 points.

An icon button is 40 x 40 with a 20 icon in `text.primary`, radius 8, hover `bg.header-hover`. Each has an accessible name. Without the service, leave out Proxies.

### 5.2 Buttons

At least 40 high, padding 16, radius 8, centred `button` text.

| Kind | Tokens | Use |
|---|---|---|
| Connect | `action.connect` | Connect, Try again |
| Danger | `action.danger` | Disconnect, Cancel, confirmations |
| Primary | `action.primary` | Add proxies, Add account |
| Secondary | `action.secondary`, 1 pt `border.highlight` | Everything else |

"Switch country" is secondary with a 16 chevron in a 40 wide end cap, and 40 of padding on the left, so the text stays centred. While connected it splits: the button, a 1 pt gap, then a 44 wide "Reconnect" button with the refresh icon. Corners are `[8, 0, 0, 8]` and `[0, 8, 8, 0]`, and each half has the edge on its three outer sides. Reconnect calls `State::connect` with the current country, which the state machine accepts while connected.

### 5.3 Rows and groups

- A group is a column with a 1 pt gap, `.radius(10.0).clip_rounded(10.0)`. The page shows through the gap as a hairline.
- A row is at least 48 high with padding 16 and gap 12. Fill `bg.raised`, hover `bg.raised-hover`, inset focus ring.
- A row that opens a page ends with a 16 chevron in `text.tertiary`.
- Page padding is 12 at the sides and top and 24 at the bottom, with a gap of 8. A section heading is `body-strong` in `text.primary` with 12 above it.

### 5.4 Health mark

12 x 12, before a country or a proxy. The shapes differ, so colour is never the only sign. The words also go in the row's accessible description.

| Mark | Meaning | Colour |
|---|---|---|
| Disc, 8 | Observed there | `success.indicator` |
| Ring, 8, border 1.5 | Not checked | `text.tertiary` |
| `alert` icon, 14 | A check saw another country | `warning.indicator` |
| `close` icon, 14 | Last check failed | `danger.indicator` |
| `check` icon, 16 | Connected now | `success.text`, as is the name |

### 5.5 Form controls

| Control | Spec |
|---|---|
| Text field | 40 high, padding 12 and 10, radius 8, `bg.sunken`, 1 pt `border.strong`. Label above in `label`, gap 6. An error turns the edge `danger.indicator` and adds a `caption` line in `danger.text` |
| Search | The same box with a 16 search icon, no label above, and the accessible name "Search countries" |
| Switch | 40 x 24, knob 16. On: `success.solid`, knob at 20. Off: `bg.sunken`, knob at 4. Edge `border.strong` |
| Radio | 20, edge `border.strong`. Chosen: 2 pt edge and a 10 dot in `accent.text` |
| Segments | 40 high, padding 3, `bg.sunken`, edge `border.strong`. The chosen one is `action.secondary.bg` with radius 5 |
| Footer | Main button on `bg.page` with a 1 pt `border.separator` above, padding 12 |

### 5.6 Interaction states

| State | Look |
|---|---|
| Hover | The `-hover` fill, at once |
| Pressed | The `-active` fill. Buttons shrink to 97% and icon buttons to 92% in 120 ms |
| Focus | 2 pt `border.focus`, 2 pt outside. Inset in rows, groups and both halves of the split button |
| Disabled | `bg.surface` with `text.disabled` |
| Waiting for the daemon | The buttons are disabled, and the label stays |

Keep `web_focus`, `press_on_return`, `tab_into_view` and the pointer cursor from `ui::view`.

## 6. Main screen

```text
window 340 x 600
├─ header 56
├─ notice (only if there is a warning)
└─ canvas, the rest
   ├─ map, vignette, pin
   └─ panel, 12 from the left, right and bottom
      ├─ scrolls: state label, country, address or sentences, details drawer
      ├─ chevron, at the top right
      └─ actions, 16 below, gap 8
```

### 6.1 States

The state still comes from `Protection` first, as `Banner::online` does. The label is `status.<look>.label` unless the table gives another one.

| State | Label | Below the country | Actions, top to bottom |
|---|---|---|---|
| Connected | CONNECTED | Exit address in `mono` | Switch country with Reconnect, Disconnect |
| System proxy | PARTLY CONNECTED | Exit address, then "Apps that ignore the system proxy connect directly. No kill switch." in `warning.text` | Switch country with Reconnect, Disconnect |
| Connecting (tunnel) | CONNECTING | The stage, then "The internet is blocked until the connection is ready." | Switch country, Cancel |
| Connecting (system proxy) | CONNECTING | The stage, then "Apps may connect directly until the system proxy is ready." | Switch country, Cancel |
| Disconnected | DISCONNECTED | None unless separate windows are active. Then explain which apps connect directly. | Switch country, Connect |
| Disconnected and blocking | DISCONNECTED in `text.primary` | "The internet is blocked on this device until you connect." | Switch country, Connect |
| Blocked | BLOCKED CONNECTION | "The internet is blocked on this device until Ekorre reconnects or you disconnect.", the reason, the next try | Switch country, then Try again beside Disconnect |
| Data cap reached | BLOCKED CONNECTION | The same | Switch country, then Change data cap beside Disconnect |
| Signing in to Wi-Fi | SIGN IN TO WI-FI in `warning.text` | The time left, from `banner.rs` | Reconnect now, Disconnect |
| System proxy failed | THE PROXY FAILED | The sentences from `banner.rs` | Switch country, then Try again beside Disconnect |
| Error | NOT PROTECTED in `danger.text-strong` | The sentences from `banner.rs` | Try again beside Disconnect, or Disconnect alone |
| Disconnecting | DISCONNECTING | Warn about possible public IP exposure. | Disconnect, disabled |
| No proxies | DISCONNECTED | Explain how to add a proxy. | Add proxies |
| No service | STATUS UNKNOWN in `text.secondary` | The sentences from `banner.rs` | Try again |

Rules:

- **Safety sentences stay in view.** Keep warnings about missing protection, blocked traffic and partial coverage on the main screen. The ordinary disconnected state needs only its label.
- If the exit check sees another country than the user picked, the map, the pin and the title show the country that websites see. Below the address, `warning.text` says "You picked Israel, but websites see India." If the proxy goes to the gateway of a preset, is not an account, and Ekorre cannot ask for a country through it, "Add account to choose countries" follows as a 32 high text button in `accent.text`. It opens the account form with everything but the password.
- Before the first check the address line says "Exit address not checked yet", and the title is the country that the user picked.
- "Sign in to Wi-Fi" is a 32 high text button in `accent.text` with the Wi-Fi icon. It takes the place of the sentence that `advice` adds, and shows when `Action::SignIn` is offered.
- The sign-in question replaces the sentences and the actions in the same panel: "Allow Wi-Fi sign-in (5 min)" in danger, then "Keep blocking" in secondary.
- The sentences are `label` text. The first is `text.primary` when traffic is blocked or its state is unknown, and `text.secondary` otherwise.

### 6.2 Mask

The squirrel wears the mask when `protection` is not `None` and the state is neither `Disconnected` nor `Connecting`. While connecting, the mask hangs above the head on the map, high enough to leave both eyes free, and lands on the face with `Connected`. The head in the header has no room for that and stays bare until then. The two always agree on whether the mask is worn.

This logic lives in `banner::logo`.

### 6.3 Details drawer

Only while connected. Closed by default, and closed again when the state changes. Gap 12, starting with a 1 pt `border.separator`:

1. `Proxy` and `Exit`, a 64 wide `label` column and a selectable `mono` value.
2. Three pills for TCP, DNS and UDP, from `capabilities`: 24 high, radius 6, `bg.surface-hover`, a 14 `check` or `alert` icon and `caption` text. A capability that works needs only its name. Without a check, show a "Check proxy" button here.
3. "Data this month" with the figure on the right, then a 4 high meter. The fill turns amber from 80% and red at the cap. Keep the `progressbar` role and value.
4. The estimate and price sentence as a `caption`.

### 6.4 Notice strip

Between the header and the canvas, so it never covers the pin. `bg.sunken`, padding 16 and 10, a 16 `alert` icon in `warning.indicator`, one `label` sentence. Show only the first that applies: the last action's result, another VPN, refused ports, 80% of the data cap, documented ports. Any others go at the top of the drawer.

## 7. Other desktop screens

### 7.1 Switch country

Header, search box, then the scrolling list.

1. **Recent**, up to three countries. Hidden during a search.
2. **All countries**, by name. This replaces the three groups by verdict, which the health marks now show.
3. **No country**, one row with the number of proxies. It opens Proxies.

A country row has two parts with a 1 pt gap: the health mark, a 21 x 14 flag and the name, which connects, and a 48 wide chevron, which opens the country. An open country lists its proxies in `bg.surface` rows, 28 from the left: health mark, name in `mono`, then type and age of the check in `caption`. A press opens the proxy, because the daemon connects by country and not by proxy. A disputed country starts with "A check saw another country. Address databases can be wrong."

The pickers for proxies, accounts and automatic connection use the same search and rows, with the flag before the name and a radio or a `check` on the right.

| Case | Text |
|---|---|
| No match | "No country matches. Clear the search to see all of them." |
| No proxies | "No countries yet. Add a proxy, and its country appears here." with Add proxies |
| List refused | The daemon's reason in `danger.text` |

### 7.2 Proxies

- First a group of two rows with 20 icons in `accent.text`: Paste a list (`paste`) and Add an account (`account`).
- Then **Saved proxies**, rows at least 56 high: health mark, name in `mono` on one line, then type, country and check in `caption`.
- The proxy page keeps its content, with rows and groups in the new style. Remove is a secondary button with the `trash` icon, and its question follows section 6.1.

### 7.3 Paste a list

1. Text area in `mono`, at least 104 high, label "One proxy on each line".
2. The formats that work, as a `caption`.
3. **Type, for lines that name none**, four segments.
4. A row for the country with a `caption`. If Ekorre can ask for a country through every proxy in the list, the row is "Country" and the caption "Ekorre asks the provider for this country. You can switch to any other later." Otherwise it is "Proxies are in", and the caption says it is only a label.
5. **2 ready, 1 skipped**, a group of `bg.surface` rows. A `check` in `success.text` or an `alert` in `warning.text`, the proxy in `mono`, then the login or the problem. An unclear line shows its readings as secondary buttons.
6. Footer: "Add 2 proxies" in primary.

If a line goes to the gateway of a preset, its login names no country, and Ekorre cannot ask for one, a `bg.sunken` box below the formats says in `warning.text` "Oxylabs residential picks a random country for these lines. Add your account to choose countries." Its secondary button opens the account form with the provider, type, login and country filled in.

Never show a password in the preview.

### 7.4 Add an account

Sections in this order: Provider (radio rows, with "Another provider" last), Login, Template and Template that keeps one address (only for another provider), Connection, a Countries row, then "Ekorre sends" in a `bg.sunken` box with the example in `mono`. The footer holds Add account, with any error above it. The placeholder help stays under Template, names in `mono`.

### 7.5 Settings

| Group | Rows |
|---|---|
| Routing | The whole device, Only apps that follow the system proxy: radios with a `caption` |
| Connection | Connect when the computer starts (switch), Startup country (row, when on), Use another proxy when one fails (switch) |
| Network | Block when disconnected, Allow the local network: switches |
| No heading | Data, Exit check, Browser extension, Configuration file, About: rows that open a page |

The last group moves the forms off the main list, as Mullvad does. Each page keeps the controls and words it has now. About also holds the update check, the limits and the DB-IP credit. "Data" shows this month's use as its value.

The address ranges for the local network move to a second paragraph inside the same row.

## 8. Browser popup

Exactly 340 x 540 in every state, below the limit of 580. A fixed size keeps the popup from jumping. Longer text scrolls inside the panel, and the buttons stay in view.

```text
body 340 x 540, flex column
├─ header 48: squirrel 28, wordmark, settings button 40
└─ main: canvas and panel, or the country list
```

### 8.1 Differences from the desktop

| Part | Popup |
|---|---|
| Header | 48 high. The gear opens the options page |
| Pin | Spot at 110 from the top of the canvas, so the map box starts at -290 |
| Address line | The proxy's `host:port`, or "Using desktop connection" |
| Drawer | None |
| Gaps | Private windows, WebRTC and a refused login stay in view in `warning.text` |
| Blocked | Mask on, red ring, red country, Try again beside Disconnect |
| No proxies | World map, no pin, "Import proxies" in primary |
| Country list | A second view in the same popup: header with Back, search, **Desktop app**, **This browser**, DB-IP credit. The same flags stand before the names |

A press on a country connects at once and returns to the main view, so the radio buttons and the Connect button below the list go away.

### 8.2 CSS

`backdrop-filter`, `color-mix` and `:has` all work in the minimum browser versions. The test in `build.test.ts` rejects the letters `rgb` in `ui.css`, so mix colours `in oklab`.

```css
@font-face {
  font-family: "Schibsted Grotesk";
  src: url("fonts/schibsted-grotesk.woff2") format("woff2");
  font-weight: 400 900;
}

@font-face {
  font-family: CommitMono;
  src: url("fonts/commit-mono.woff2") format("woff2");
  font-weight: 400;
}

.popup {
  display: flex;
  flex-direction: column;
  width: 340px;
  height: 540px;
  overflow: hidden;
}

.canvas {
  position: relative;
  flex: 1;
  min-height: 0;
  overflow: hidden;
  background: var(--map-ocean);
}

.map {
  position: absolute;
  top: -290px;
  left: 50%;
  width: 800px;
  height: 800px;
  margin-left: -400px;
}

.map [data-on] {
  fill: var(--status-map);
}

.halo {
  background: color-mix(in oklab, var(--status-indicator) 25%, transparent);
}

.panel {
  position: absolute;
  inset: auto 12px 12px;
  display: flex;
  flex-direction: column;
  max-height: calc(100% - 24px);
  padding: 16px;
  background: var(--bg-panel);
  backdrop-filter: blur(6px);
  border: 1px solid var(--border-highlight);
  border-radius: var(--radius-panel);
  box-shadow: var(--elevation-panel);
}

.panel .words {
  min-height: 0;
  overflow-y: auto;
}
```

### 8.3 Map

```ts
const text = await (await fetch("map/world-map.svg")).text();
const map = new DOMParser().parseFromString(text, "image/svg+xml").documentElement;
const [x, y, span] = points[code];
const side = (span * 800) / 340;
map.setAttribute("viewBox", `${x - side / 2} ${y - side / 2} ${side} ${side}`);
map.setAttribute("aria-hidden", "true");
map.classList.add("map");
map.querySelector("[data-on]")?.removeAttribute("data-on");
map.querySelector(`#${code}`)?.setAttribute("data-on", "");
canvas.prepend(document.importNode(map, true));
```

Load the map once and change its `viewBox` and `data-on` after that. `data-status` moves from the header to the canvas, and `--status-map` then colours the country with no more code.

### 8.4 Options page

Same tokens, fonts and controls, one column of at most 720. No map. Rows and groups follow section 5.3.

## 9. Work for each phase

The new `theme.json` keeps every key that existed, so both apps still read it. It changes colours, the control radius (4 to 8), the `title` and `status` sizes and three labels, so these places need an update.

### 9.1 `ekorre-ui`

| File | Change |
|---|---|
| `src/theme.rs` | Read `bg.header`, `bg.header-hover`, `bg.panel`, `border.highlight`, `map.*`, `status.*.map`, `status.*.indicator`, the new type styles, `letterSpacing`, `elevation`. Drop `tnum`. Replace the three inline icons |
| `src/theme.rs:346-353, 374` | Expect page `#221813`, connect `#168333`, its hover `#13792e`, radius 8 and 110 colours |
| `src/main.rs` | Fonts, families, window sizes |
| `src/model.rs` | `details_open`, the open country, the map image, small squirrel masters at 48 points and scale 3 |
| `src/status.rs` | Labels in the tests (lines 787, 832, 889), and the mask rule in section 6.2 |
| `src/ui/tests.rs:234, 235, 675, 700` | Labels |
| `crates/ekorred/examples/e2e-lab.rs:87, 459` | It waits for "Not connected" and "Traffic blocked" in the window |
| `docs/ARCHITECTURE.md`, section 10 | Window size, colour count, icon table |

### 9.2 `extension`

| File | Change |
|---|---|
| `build.ts` | Copy `fonts/*.woff2`, both licences, `backgrounds/*` as `map/`, a file for each flag and the UI icons. Emit `--size-*`, `--elevation-panel`, `--elevation-pin` and `--tracking-*` |
| `src/ui/popup.html`, `popup.ts`, `ui.css` | Section 8. Keep the IDs that the browser tests read: `title` is the state label, `details` the sentences, `logo` the header squirrel, `search` the search box |
| `src/ui/text.ts` | "Disconnected" and "Blocked connection" |
| `test/store.test.ts:99`, `test/browser/chromium.ts:278, 346, 355, 438, 452, 493` | Labels |

## 10. Checks

Run the first two for every scene in `scenes.rs`:

```sh
ekorre-ui --snap out.png --scene connected --size 340x600 --at 1
ekorre-ui --snap small.png --scene blocked --size 320x480 --at 1
```

- [ ] The actions are in view at 320 x 480 in every state, also with the longest country name, "South Georgia and the South Sandwich Islands".
- [ ] No sentence shows a gap before its full stop.
- [ ] Every control shows a whole focus ring with Tab.
- [ ] The kill switch sentence is in view in system-proxy mode with the drawer closed.
- [ ] Every text field has an accessible name. Rune prints a warning in debug builds.
- [ ] `document.body.scrollHeight` is 540 in every popup state.

Already checked with a trial build: all main states, the pages in section 7, 320 x 480 and 900 x 600, hover, a click on the chevron, and focus rings. Six popup states measured 540 high in Chromium.

Not checked: a real window with a GPU, Windows, macOS, Firefox, a screen reader, and the speed of the map in a release build.
