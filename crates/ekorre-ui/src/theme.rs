//! Design tokens, fonts and artwork, embedded so that the program looks the same from any folder.
//!
//! `assets/theme.json` is the only source of colours, sizes and status labels. It is not in Rune's
//! theme format, so [`Theme::parse`] converts it once and resolves every token the views use into a
//! typed struct. A token that is missing or misspelled therefore fails at start and in the tests,
//! not on the one screen that needs it.

use std::{collections::BTreeMap, sync::LazyLock};

use rune::{Color, CubicBezier, Curve, Easing, Icon, Shadow, TextStyle};
use serde_json::{Value, json};

const THEME_JSON: &str = include_str!("../../../assets/theme.json");

/// The two typefaces that `typography.family` names first. They replace Rune's own Inter.
pub const FONTS: &[&[u8]] = &[
    include_bytes!("../../../assets/fonts/schibsted-grotesk.ttf"),
    include_bytes!("../../../assets/fonts/commit-mono.ttf"),
];

static THEME: LazyLock<Theme> = LazyLock::new(|| {
    Theme::parse(THEME_JSON).expect("the embedded theme is valid, and a test checks it")
});

pub fn theme() -> &'static Theme {
    &THEME
}

pub struct Theme {
    pub page: Color,
    pub header: Color,
    pub header_hover: Color,
    /// Translucent, so that the map shows through.
    pub panel: Color,
    pub surface: Color,
    pub surface_hover: Color,
    pub raised: Color,
    pub raised_hover: Color,
    pub sunken: Color,
    pub ocean: Color,
    pub text: Color,
    pub text_secondary: Color,
    pub text_tertiary: Color,
    pub text_disabled: Color,
    pub separator: Color,
    /// The part of the progress ring that is still to come.
    pub track: Color,
    /// The light line around the panel and the secondary buttons.
    pub highlight: Color,
    /// The edge of an input. The other border tokens are decorative and fall below 3:1.
    pub edge: Color,
    pub focus: Color,
    pub selection: Color,
    pub accent_text: Color,
    pub success_text: Color,
    pub success_solid: Color,
    pub success_indicator: Color,
    pub danger_text: Color,
    pub danger_indicator: Color,
    pub warning_text: Color,
    pub warning_indicator: Color,
    pub primary: ButtonColors,
    pub secondary: ButtonColors,
    pub connect: ButtonColors,
    pub danger: ButtonColors,
    status: BTreeMap<&'static str, StatusColors>,
    pub caption: TextStyle,
    pub label: TextStyle,
    pub body: TextStyle,
    pub strong: TextStyle,
    pub button: TextStyle,
    pub heading: TextStyle,
    pub title: TextStyle,
    pub status_title: TextStyle,
    pub wordmark: TextStyle,
    pub mono: TextStyle,
    pub mono_small: TextStyle,
    pub space: Space,
    pub size: Size,
    pub radius: Radius,
    pub border: f32,
    pub focus_width: f32,
    pub panel_shadow: Shadow,
    pub pin_shadow: Shadow,
    pub panel_blur: f32,
    pub motion: Motion,
    /// CSS font lists for `AppSpec::families`.
    pub sans: String,
    pub monospace: String,
}

#[derive(Clone, Copy)]
pub struct ButtonColors {
    pub bg: Color,
    pub hover: Color,
    pub active: Color,
    pub text: Color,
}

pub struct StatusColors {
    pub label: String,
    pub title: Color,
    /// The ring and the spot of the map pin.
    pub indicator: Color,
    /// The country on the map, as the text that goes into the SVG.
    pub map: String,
}

/// The `space` scale. The numbers in the names are the names in the file.
#[derive(Clone, Copy)]
pub struct Space {
    pub s1: f32,
    pub s2: f32,
    pub s3: f32,
    pub s4: f32,
    pub s6: f32,
}

#[derive(Clone, Copy)]
pub struct Size {
    pub header: f32,
    /// The height of a control, above the 24 points of WCAG 2.5.8 and close to its larger target.
    pub control: f32,
    pub row: f32,
    pub icon: f32,
    /// The disc of the map pin.
    pub pin: f32,
}

#[derive(Clone, Copy)]
pub struct Radius {
    pub control: f32,
    /// A group of rows.
    pub surface: f32,
    pub panel: f32,
}

/// How the parts of the window move. Words, status colours and buttons are not among them, because
/// they must be true at once.
pub struct Motion {
    /// The details drawer.
    pub disclosure: Curve,
    pub mask_on: Curve,
    pub mask_off: Curve,
    /// From one height above the head to the next.
    pub mask_step: Curve,
    /// The map of another country, over the old one.
    pub map: Curve,
    /// The pin, onto its new place.
    pub drop: Curve,
    pub page: Curve,
    pub notice: Curve,
    pub press: Curve,
    // The rest are lengths in seconds. `ui/squirrel.rs` spreads its keyframes over them.
    pub nod: f64,
    pub wobble: f64,
    pub shake: f64,
    pub ripple: f64,
    pub bob: f64,
    pub sweep: f64,
    /// The frames for each second of an animation that runs for as long as something is pending.
    pub waiting_rate: f32,
}

/// The styles under `status` in the theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Connected,
    Connecting,
    Disconnected,
    Blocked,
    ProxyBypass,
    /// The state is not known, so no status colour fits. Drawn without a country or a pin.
    Unknown,
}

impl Look {
    /// The key under `status`. `None` for the look that has no status colours.
    fn key(self) -> Option<&'static str> {
        Some(match self {
            Self::Connected => "connected",
            Self::Connecting => "connecting",
            Self::Disconnected => "disconnected",
            Self::Blocked => "blocked",
            Self::ProxyBypass => "proxy-bypass",
            Self::Unknown => return None,
        })
    }
}

const STATUS_KEYS: [&str; 5] = [
    "connected",
    "connecting",
    "disconnected",
    "blocked",
    "proxy-bypass",
];

impl Theme {
    pub fn parse(text: &str) -> Result<Self, String> {
        let file: Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
        let colors = rune_theme(&file)?;
        let color = |name: &str| {
            colors
                .try_color(name)
                .ok_or_else(|| format!("the theme has no colour {name}"))
        };
        let button = |name: &str| {
            Ok::<_, String>(ButtonColors {
                bg: color(&format!("action.{name}.bg"))?,
                hover: color(&format!("action.{name}.bg-hover"))?,
                active: color(&format!("action.{name}.bg-active"))?,
                text: color(&format!("action.{name}.text"))?,
            })
        };
        let style = |name: &str| {
            let scale = &file["typography"]["scale"][name];
            let weight = scale["weight"]
                .as_f64()
                .ok_or_else(|| format!("typography.scale.{name}.weight is not a number"))?;
            let size = pixels(&scale["size"])?;
            // Without `typography.numeric`: tabular figures in Schibsted Grotesk also widen the
            // full stop, so every sentence would end in a gap.
            Ok::<_, String>(
                TextStyle::new(size, weight as f32)
                    .lh(pixels(&scale["lineHeight"])?)
                    .tracking(measure(&scale["letterSpacing"], "em")? * size),
            )
        };
        let shadow = |name: &str| {
            let token = &file["elevation"][name];
            Ok::<_, String>(Shadow {
                y: pixels(&token["y"])?,
                blur: pixels(&token["blur"])?,
                color: token["color"]
                    .as_str()
                    .and_then(rune::hex)
                    .ok_or_else(|| format!("elevation.{name}.color is not a colour"))?,
                ..Shadow::default()
            })
        };
        let family = |name: &str| {
            file["typography"]["family"][name]
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| format!("typography.family.{name} is not text"))
        };

        let seconds = |name: &str| Ok::<_, String>(measure(&file["motion"][name], "ms")? / 1000.0);
        let tween = |name: &str, curve: &str| {
            let easing = Easing::CubicBezier(easing(&file["motion"][curve])?);
            Ok::<_, String>(Curve::tween(seconds(name)?, easing))
        };

        let mut status = BTreeMap::new();
        for key in STATUS_KEYS {
            let entry = &file["status"][key];
            let label = entry["label"]
                .as_str()
                .ok_or_else(|| format!("status.{key}.label is not text"))?;
            let map = entry["map"]["hex"]
                .as_str()
                .ok_or_else(|| format!("status.{key}.map is not a colour"))?;
            status.insert(
                key,
                StatusColors {
                    label: label.to_owned(),
                    title: color(&format!("status.{key}.title"))?,
                    indicator: color(&format!("status.{key}.indicator"))?,
                    map: map.to_owned(),
                },
            );
        }

        Ok(Self {
            page: color("bg.page")?,
            header: color("bg.header")?,
            header_hover: color("bg.header-hover")?,
            panel: color("bg.panel")?,
            surface: color("bg.surface")?,
            surface_hover: color("bg.surface-hover")?,
            raised: color("bg.raised")?,
            raised_hover: color("bg.raised-hover")?,
            sunken: color("bg.sunken")?,
            ocean: color("map.ocean")?,
            text: color("text.primary")?,
            text_secondary: color("text.secondary")?,
            text_tertiary: color("text.tertiary")?,
            text_disabled: color("text.disabled")?,
            separator: color("border.separator")?,
            track: color("border.default")?,
            highlight: color("border.highlight")?,
            edge: color("border.strong")?,
            focus: color("border.focus")?,
            selection: color("accent.border")?,
            accent_text: color("accent.text")?,
            success_text: color("success.text")?,
            success_solid: color("success.solid")?,
            success_indicator: color("success.indicator")?,
            danger_text: color("danger.text")?,
            danger_indicator: color("danger.indicator")?,
            warning_text: color("warning.text")?,
            warning_indicator: color("warning.indicator")?,
            primary: button("primary")?,
            secondary: button("secondary")?,
            connect: button("connect")?,
            danger: button("danger")?,
            status,
            caption: style("caption")?,
            label: style("label")?,
            body: style("body")?,
            strong: style("body-strong")?,
            button: style("button")?,
            heading: style("heading")?,
            title: style("title")?,
            status_title: style("status")?,
            wordmark: style("wordmark")?,
            mono: style("mono")?.mono(),
            mono_small: style("mono-small")?.mono(),
            space: Space {
                s1: pixels(&file["space"]["1"])?,
                s2: pixels(&file["space"]["2"])?,
                s3: pixels(&file["space"]["3"])?,
                s4: pixels(&file["space"]["4"])?,
                s6: pixels(&file["space"]["6"])?,
            },
            size: Size {
                header: pixels(&file["size"]["header"])?,
                control: pixels(&file["size"]["control"])?,
                row: pixels(&file["size"]["row"])?,
                icon: pixels(&file["size"]["icon"])?,
                pin: pixels(&file["size"]["pin"])?,
            },
            radius: Radius {
                control: pixels(&file["radius"]["control"])?,
                surface: pixels(&file["radius"]["surface"])?,
                panel: pixels(&file["radius"]["panel"])?,
            },
            border: pixels(&file["border-width"]["default"])?,
            focus_width: pixels(&file["border-width"]["focus"])?,
            panel_shadow: shadow("panel")?,
            pin_shadow: shadow("pin")?,
            panel_blur: pixels(&file["elevation"]["panel-backdrop-sigma"])?,
            motion: Motion {
                disclosure: tween("disclosure", "easing")?,
                mask_on: tween("mask-on", "easing")?,
                mask_off: tween("mask-off", "ease-out")?,
                mask_step: tween("mask-step", "ease-in-out")?,
                map: tween("map", "ease-out")?,
                drop: tween("drop", "easing")?,
                page: tween("page", "ease-out")?,
                notice: tween("notice", "ease-out")?,
                press: tween("press", "ease-out")?,
                nod: seconds("nod")?.into(),
                wobble: seconds("wobble")?.into(),
                shake: seconds("shake")?.into(),
                ripple: seconds("ripple")?.into(),
                bob: seconds("bob")?.into(),
                sweep: seconds("sweep")?.into(),
                waiting_rate: measure(&file["motion"]["waiting-rate"], "")?,
            },
            sans: family("sans")?,
            monospace: family("mono")?,
        })
    }

    pub fn status(&self, look: Look) -> Option<&StatusColors> {
        self.status.get(look.key()?)
    }
}

/// "14px" as 14.0.
fn pixels(value: &Value) -> Result<f32, String> {
    measure(value, "px")
}

/// "0.04em" as 0.04. A zero has no unit, as in CSS.
fn measure(value: &Value, unit: &str) -> Result<f32, String> {
    value
        .as_str()
        .and_then(|text| match text {
            "0" => Some(0.0),
            _ => text.strip_suffix(unit)?.parse().ok(),
        })
        .ok_or_else(|| format!("{value} is not a size in {unit}"))
}

/// "cubic-bezier(0.175, 0.885, 0.32, 1.1)".
fn easing(value: &Value) -> Result<CubicBezier, String> {
    let points: Option<Vec<f32>> = value.as_str().and_then(|text| {
        text.strip_prefix("cubic-bezier(")?
            .strip_suffix(')')?
            .split(',')
            .map(|number| number.trim().parse().ok())
            .collect()
    });
    match points.as_deref() {
        Some(&[x1, y1, x2, y2]) => Ok(CubicBezier::new(x1, y1, x2, y2)),
        _ => Err(format!("{value} is not a cubic-bezier")),
    }
}

/// Names every object that has a `hex` by its dotted path. `color` adds no prefix, so the names
/// match the ones in `assets/README.md`.
fn rune_theme(file: &Value) -> Result<rune::Theme, String> {
    fn walk(value: &Value, path: &str, found: &mut serde_json::Map<String, Value>) {
        let Some(object) = value.as_object() else {
            return;
        };
        if let Some(hex) = object.get("hex") {
            found.insert(path.to_owned(), hex.clone());
            return;
        }
        for (key, child) in object {
            let path = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            walk(child, &path, found);
        }
    }

    let mut colors = serde_json::Map::new();
    walk(&file["color"], "", &mut colors);
    for section in ["action", "status", "tray"] {
        walk(&file[section], section, &mut colors);
    }
    rune::Theme::from_json(
        &json!({ "name": file["name"], "dark": colors }).to_string(),
        true,
    )
}

/// The squirrel in the window: masked while Ekorre is on. The SVG masters stay sharp at every
/// display scale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Logo {
    On,
    Off,
}

impl Logo {
    pub const ALL: [Self; 2] = [Self::On, Self::Off];

    /// The whole squirrel, for 48 points and up.
    pub fn svg(self) -> &'static [u8] {
        match self {
            Self::On => include_bytes!("../../../assets/icons/ekorre-on.svg"),
            Self::Off => include_bytes!("../../../assets/icons/ekorre-off.svg"),
        }
    }

    /// The head alone, for the header and the map pin.
    pub fn head(self) -> &'static [u8] {
        match self {
            Self::On => include_bytes!("../../../assets/icons/ekorre-on-small.svg"),
            Self::Off => include_bytes!("../../../assets/icons/ekorre-off-small.svg"),
        }
    }
}

/// The mask of the squirrel without the head, at the place that it has in `Logo::On.head()`.
pub const MASK: &[u8] = include_bytes!("../../../assets/icons/ekorre-mask-small.svg");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayMark {
    On,
    Off,
    Connecting,
    Blocked,
}

impl TrayMark {
    pub fn png(self) -> &'static [u8] {
        match self {
            Self::On => include_bytes!("../../../assets/icons/tray/tray-on.png"),
            Self::Off => include_bytes!("../../../assets/icons/tray/tray-off.png"),
            Self::Connecting => include_bytes!("../../../assets/icons/tray/tray-connecting.png"),
            Self::Blocked => include_bytes!("../../../assets/icons/tray/tray-blocked.png"),
        }
    }
}

/// The outline icons of `assets/icons/ui` that the window has a use for. They draw in the colour of their element, so one file
/// serves every state.
macro_rules! icons {
    ($($name:ident = $file:literal;)*) => {
        $(
            pub static $name: Icon = Icon::svg(
                $file,
                include_str!(concat!("../../../assets/icons/ui/", $file, ".svg")),
            );
        )*

        #[cfg(test)]
        const ICONS: &[&Icon] = &[$(&$name),*];
    };
}

icons! {
    ACCOUNT = "account";
    ALERT = "alert";
    CHECK = "check";
    CHEVRON_DOWN = "chevron-down";
    CHEVRON_LEFT = "chevron-left";
    CHEVRON_RIGHT = "chevron-right";
    CHEVRON_UP = "chevron-up";
    CLOSE = "close";
    EXTERNAL = "external";
    GEAR = "gear";
    MINIMIZE = "minimize";
    PASTE = "paste";
    PROXIES = "proxies";
    PLUS = "plus";
    REFRESH = "refresh";
    RING_QUARTER = "ring-quarter";
    RING_SPARK = "ring-spark";
    SEARCH = "search";
    SLIDERS = "sliders";
    TRASH = "trash";
    WIFI = "wifi";
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{ImageCache, TrayIcon, hex};

    use super::*;

    #[test]
    fn every_token_resolves_from_the_embedded_file() {
        let theme = Theme::parse(THEME_JSON).unwrap();
        assert_eq!(theme.page, hex("#221813").unwrap());
        assert_eq!(theme.header, hex("#6b442d").unwrap());
        assert_eq!(theme.panel, hex("#16100cd1").unwrap());
        assert_eq!(theme.text, hex("#f6ece6").unwrap());
        assert_eq!(theme.connect.bg, hex("#168333").unwrap());
        assert_eq!(theme.connect.hover, hex("#13792e").unwrap());
        assert_eq!((theme.body.size, theme.body.line_height), (14.0, 20.0));
        assert_eq!(theme.status_title.weight, 700.0);
        assert_eq!((theme.space.s1, theme.space.s6), (4.0, 24.0));
        assert_eq!((theme.radius.control, theme.focus_width), (8.0, 2.0));
        assert_eq!((theme.panel_shadow.y, theme.panel_shadow.blur), (8.0, 24.0));
        assert_eq!(theme.status(Look::Blocked).unwrap().map, "#75332c");
    }

    /// The count in `docs/ARCHITECTURE.md`. A change here means that the file gained or lost one.
    #[test]
    fn the_file_has_the_documented_number_of_colours() {
        let file: Value = serde_json::from_str(THEME_JSON).unwrap();
        let mut hexes = 0;
        let mut open = vec![
            &file["color"],
            &file["action"],
            &file["status"],
            &file["tray"],
        ];
        while let Some(value) = open.pop() {
            match value.as_object() {
                Some(object) if object.contains_key("hex") => hexes += 1,
                Some(object) => open.extend(object.values()),
                None => {}
            }
        }
        assert_eq!(hexes, 110);
        rune_theme(&file).unwrap();
    }

    #[test]
    fn a_missing_token_is_an_error_that_names_it() {
        let broken = THEME_JSON.replace("\"focus\"", "\"fokus\"");
        let error = Theme::parse(&broken).err().unwrap();
        assert!(error.contains("focus"), "{error}");
    }

    /// The theme names a tray icon for each state. The files in the program must be those.
    #[test]
    fn each_state_uses_the_tray_icon_that_the_theme_names() {
        let file: Value = serde_json::from_str(THEME_JSON).unwrap();
        let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/icons/tray");
        for (state, mark) in [
            ("connected", TrayMark::On),
            ("connecting", TrayMark::Connecting),
            ("disconnected", TrayMark::Off),
            ("blocked", TrayMark::Blocked),
        ] {
            let name = file["status"][state]["tray"].as_str().unwrap();
            let icon = std::fs::read(format!("{folder}/{name}.png")).unwrap();
            assert_eq!(icon, mark.png(), "{state}");
        }
        assert!(file["status"]["proxy-bypass"]["tray"].is_null());
    }

    #[test]
    fn sizes_with_another_unit_are_errors() {
        assert_eq!(measure(&json!("0.04em"), "em"), Ok(0.04));
        assert_eq!(measure(&json!("0"), "em"), Ok(0.0));
        assert!(measure(&json!("4px"), "em").is_err());
        assert!(easing(&json!("ease-out")).is_err());
    }

    /// Without a bundled font the window falls back to whatever the system has, and nothing else
    /// would say so.
    #[test]
    fn the_bundled_fonts_are_the_ones_that_the_theme_names() {
        let theme = theme();
        let width = |fonts: &[&'static [u8]], families: (&str, &str), style| {
            let _fonts = rune::text::with_fonts(fonts, families);
            rune::text::measure("Exit 198.51.100.24, WWW", &[], style, None).0
        };
        let families = (theme.sans.as_str(), theme.monospace.as_str());
        for (style, name) in [
            (theme.body, ("Schibsted Grotesk", "CommitMono")),
            (theme.mono, ("Schibsted Grotesk", "CommitMono")),
        ] {
            // The theme's whole list picks the same face as its first name alone.
            let listed = width(FONTS, families, style);
            assert_eq!(listed, width(FONTS, name, style));
            assert_ne!(listed, width(&[], ("Inter", "Inter"), style));
        }

        // Every letter of a monospaced font has one width.
        let _fonts = rune::text::with_fonts(FONTS, families);
        let one = |text| rune::text::measure(text, &[], theme.mono, None).0;
        assert_eq!(one("iiii"), one("WWWW"));
        // The bold title must come from the variable file and not from a made-up bold.
        let sans = |style| rune::text::measure("Sweden", &[], style, None).0;
        assert!(sans(theme.strong) > sans(theme.body));
    }

    #[test]
    fn every_interface_icon_is_embedded_and_draws_in_the_colour_of_its_element() {
        assert_eq!(ICONS.len(), 21);
        for icon in ICONS {
            assert!(icon.view_box().is_some(), "{}", icon.name);
            assert!(icon.body.contains("currentColor"), "{}", icon.name);
        }
    }

    #[test]
    fn the_artwork_is_embedded_and_differs_by_state() {
        // Decodes each one, so an empty or damaged file fails here.
        let images = ImageCache::new(Arc::new(|| {}));
        for logo in Logo::ALL {
            for svg in [logo.svg(), logo.head()] {
                let image = images.svg(svg, 160.0, 2.0);
                assert_eq!(image.wait().unwrap(), [320, 320]);
            }
        }
        assert_ne!(Logo::On.svg(), Logo::Off.svg());
        assert_ne!(Logo::On.head(), Logo::Off.head());

        let marks = [
            TrayMark::On,
            TrayMark::Off,
            TrayMark::Connecting,
            TrayMark::Blocked,
        ];
        for (index, mark) in marks.iter().enumerate() {
            TrayIcon::from_png(mark.png()).unwrap();
            assert!(marks[..index].iter().all(|other| other.png() != mark.png()));
        }
    }
}
