//! The map behind the main view, with one country in the colour of the state.
//!
//! `world-map.svg` has a path for each country, with the ISO code as its `id`, and
//! `country-points.json` says where the pin stands and how far to zoom in. A map is the same file
//! with another `viewBox` and one path filled in.

use std::{collections::BTreeMap, sync::LazyLock};

use ekorre_core::CountryCode;
use rune::{Image, ImageCache, Waker};

use crate::theme::{Look, theme};

const WORLD: &str = include_str!("../../../assets/backgrounds/world-map.svg");
const POINTS_JSON: &str = include_str!("../../../assets/backgrounds/country-points.json");

const VIEW_BOX: &str = r#"viewBox="0 0 2880 1933""#;
/// Without a country: Europe and Africa in the middle, and the poles left out.
const WORLD_VIEW_BOX: &str = r#"viewBox="80 -580 2800 2800""#;

/// The points that a map takes in the window. It is square, so a wide window shows more of the
/// world instead of a larger country.
pub const MAP_SIZE: f32 = 800.0;
/// The width in points that the `span` of a country fills.
const SPAN_WIDTH: f64 = 340.0;
/// Twice its size is sharp on the common displays, and a larger one costs a lot of memory.
const SCALE: f32 = 2.0;

/// The finished maps to keep, at about 14 MB each. A connection goes through disconnected,
/// connecting and connected, and a fourth place keeps "blocked" at hand.
const KEPT: usize = 4;

/// `[x, y, span]` in map units: the place of the pin, and the width of the map around it.
type Point = [f64; 3];

static POINTS: LazyLock<BTreeMap<String, Point>> = LazyLock::new(|| {
    serde_json::from_str(POINTS_JSON).expect("the embedded points are valid, and a test checks it")
});

fn point(code: &str) -> Option<Point> {
    POINTS.get(code).copied()
}

/// Whether the map knows where to put the pin.
pub fn has_pin(country: CountryCode) -> bool {
    point(country.as_str()).is_some()
}

/// The map around `code` with that country in `fill`. Without a known country, the whole world with
/// no country lit. A territory that is too small to have a path is centred but not lit.
fn draw(code: Option<&str>, fill: &str) -> String {
    let Some((code, [x, y, span])) = code.and_then(|code| Some((code, point(code)?))) else {
        return WORLD.replacen(VIEW_BOX, WORLD_VIEW_BOX, 1);
    };
    let side = span * f64::from(MAP_SIZE) / SPAN_WIDTH;
    let (left, top) = (x - side / 2.0, y - side / 2.0);
    WORLD
        .replacen(
            VIEW_BOX,
            &format!(r#"viewBox="{left} {top} {side} {side}""#),
            1,
        )
        .replacen(
            &format!(r#"id="{code}""#),
            &format!(r#"id="{code}" fill="{fill}""#),
            1,
        )
}

type Key = (Option<CountryCode>, Look);

/// The map on screen, and the latest ones.
///
/// Building a map copies 200 kB of SVG and draws 250 countries, so it happens once for each country
/// and look and never while the view is built.
pub struct Maps {
    images: ImageCache,
    /// The newest first. The first one is wanted now.
    drawn: Vec<(Key, Image)>,
    shown: Option<(Option<CountryCode>, Image)>,
    /// Whether the map on screen has another country than the one before it.
    pub has_moved: bool,
    /// Holds up the frame until the map is ready. Only for headless pictures, which have no later
    /// frame that could show it.
    pub waits: bool,
}

impl Maps {
    /// `waker` runs when a map is ready, so that the window can ask for it with [`Self::show`].
    pub fn new(waker: Waker) -> Self {
        Self {
            images: ImageCache::new(waker),
            drawn: Vec::new(),
            shown: None,
            has_moved: false,
            waits: false,
        }
    }

    /// Asks for the map of this country and look. The old map stays until the new one is ready,
    /// because another thread draws it. Returns true when the map on screen changed.
    pub fn show(&mut self, country: Option<CountryCode>, look: Look) -> bool {
        // The world has no country to light, so it is the same in every state.
        let country = country.filter(|country| has_pin(*country));
        let key = (country, country.map_or(Look::Unknown, |_| look));
        if self.drawn.first().is_none_or(|(wanted, _)| *wanted != key) {
            let known = self.drawn.iter().position(|(drawn, _)| *drawn == key);
            let map = known.map_or_else(
                || {
                    let code = country.as_ref().map(CountryCode::as_str);
                    let fill = theme().status(look).map_or("", |status| &status.map);
                    let svg = draw(code, fill).into_bytes();
                    (key, self.images.svg(svg, MAP_SIZE, SCALE))
                },
                |place| self.drawn.remove(place),
            );
            self.drawn.insert(0, map);
            self.drawn.truncate(KEPT);
        }
        let wanted = &self.drawn[0].1;
        if self.waits {
            // The file is part of the program and a test draws it, so this cannot fail.
            let _ = wanted.wait();
        }
        let is_shown = |(_, shown): &(_, Image)| shown.id() == wanted.id();
        if self.shown.as_ref().is_some_and(is_shown) || !wanted.is_ready() {
            return false;
        }
        self.has_moved = self.shown.as_ref().is_some_and(|(old, _)| *old != country);
        self.shown = Some((country, wanted.clone()));
        true
    }

    /// The country in the middle of the map, or `None` for the world, and the map itself. There is
    /// nothing until the first map is ready.
    pub fn shown(&self) -> Option<(Option<CountryCode>, &Image)> {
        self.shown.as_ref().map(|(country, map)| (*country, map))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn country(code: &str) -> CountryCode {
        code.parse().unwrap()
    }

    fn maps() -> Maps {
        Maps::new(Arc::new(|| {}))
    }

    fn settle(maps: &mut Maps, code: &str, look: Look) {
        maps.waits = true;
        maps.show(Some(country(code)), look);
        maps.waits = false;
        assert!(maps.drawn[0].1.is_ready());
        assert_eq!(maps.shown().unwrap().1.id(), maps.drawn[0].1.id());
    }

    fn view_box(svg: &str) -> [f64; 4] {
        let (_, rest) = svg.split_once("viewBox=\"").unwrap();
        let numbers = rest.split('"').next().unwrap().split(' ');
        let numbers: Vec<f64> = numbers.map(|number| number.parse().unwrap()).collect();
        numbers.try_into().unwrap()
    }

    /// A map file that changed its root element would otherwise show the whole world for ever.
    #[test]
    fn a_map_is_centred_on_the_pin_and_lights_only_its_country() {
        let svg = draw(Some("SE"), "#345a39");
        let [x, y, span] = point("SE").unwrap();
        let [left, top, width, height] = view_box(&svg);
        assert_eq!((left + width / 2.0, top + height / 2.0), (x, y));
        // 340 of the 800 points show `span` map units.
        assert!((width * 340.0 / 800.0 - span).abs() < 1e-6);
        assert_eq!(width, height);
        assert_eq!(svg.matches(r##"fill="#345a39""##).count(), 1);
        assert!(svg.contains(r##"id="SE" fill="#345a39""##));
    }

    #[test]
    fn every_country_that_ekorre_knows_has_a_pin() {
        let known = CountryCode::all();
        assert_eq!(known.len(), POINTS.len());
        for country in known.iter().copied() {
            assert!(has_pin(country), "{country}");
        }
    }

    #[test]
    fn an_unknown_country_shows_the_world_with_nothing_lit() {
        assert_eq!(point("ZZ"), None);
        let world = draw(None, "");
        assert_eq!(draw(Some("ZZ"), "#345a39"), world);
        assert_eq!(view_box(&world), [80.0, -580.0, 2800.0, 2800.0]);
        assert!(!world.contains("#345a39"));
    }

    /// Gibraltar and 43 others have a pin but no shape.
    #[test]
    fn a_territory_without_a_shape_is_centred_and_not_lit() {
        assert!(!WORLD.contains(r#"id="GI""#));
        let svg = draw(Some("GI"), "#345a39");
        let [left, _, width, _] = view_box(&svg);
        assert_eq!(left + width / 2.0, point("GI").unwrap()[0]);
        assert!(!svg.contains("#345a39"));
    }

    #[test]
    fn a_map_is_drawn_once_for_each_country_and_look() {
        let mut maps = maps();
        settle(&mut maps, "SE", Look::Disconnected);
        let first = maps.shown().unwrap().1.id();
        // An idle window and an open drawer ask for the same map again and again.
        for _ in 0..3 {
            assert!(!maps.show(Some(country("SE")), Look::Disconnected));
        }
        assert_eq!(maps.drawn.len(), 1);

        settle(&mut maps, "SE", Look::Connected);
        assert_ne!(maps.shown().unwrap().1.id(), first);
        // The way back needs no drawing, so the map is there at once.
        assert!(maps.show(Some(country("SE")), Look::Disconnected));
        assert_eq!(maps.shown().unwrap().1.id(), first);
        assert_eq!(maps.drawn.len(), 2);
    }

    #[test]
    fn the_old_map_stays_until_the_new_one_is_ready_and_only_a_few_are_kept() {
        let mut maps = maps();
        settle(&mut maps, "SE", Look::Connected);
        let first = maps.shown().unwrap().1.id();
        if !maps.show(Some(country("JP")), Look::Connected) {
            assert_eq!(maps.shown().unwrap().1.id(), first);
        }
        for code in ["DE", "NL", "FR", "ES"] {
            maps.show(Some(country(code)), Look::Connected);
        }
        assert_eq!(maps.drawn.len(), KEPT);
    }

    #[test]
    fn without_a_country_every_state_shares_one_map() {
        let mut maps = maps();
        maps.show(None, Look::Disconnected);
        maps.show(None, Look::Unknown);
        assert_eq!(maps.drawn.len(), 1);
    }
}
