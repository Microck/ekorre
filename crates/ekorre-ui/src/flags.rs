//! The small flags beside the names in the lists of countries.
//!
//! `flags.json` has the SVG of every country that Ekorre knows, by ISO code. See `assets/README.md`
//! for where they come from. A flag only helps to find a name, and never stands alone: some are
//! nearly the same.

use std::{cell::RefCell, collections::BTreeMap, sync::LazyLock};

use ekorre_core::CountryCode;
use rune::{El, Image, ImageCache, Waker, el};

use crate::theme::theme;

const FLAGS_JSON: &str = include_str!("../../../assets/flags/flags.json");

/// Every file is 3:2. Whole points keep the edges sharp.
const WIDTH: f32 = 21.0;
const HEIGHT: f32 = 14.0;
/// Sharp on the common displays with a high density.
const SCALE: f32 = 3.0;

static FLAGS: LazyLock<BTreeMap<String, String>> = LazyLock::new(|| {
    serde_json::from_str(FLAGS_JSON).expect("the embedded flags are valid, and a test checks it")
});

/// The flags that a list has shown so far. Another thread draws them, each one once.
pub struct Flags {
    images: ImageCache,
    drawn: RefCell<BTreeMap<CountryCode, Image>>,
    /// Holds up the frame until a flag is ready. Only for headless pictures.
    pub waits: bool,
}

impl Flags {
    pub fn new(waker: Waker) -> Self {
        Self {
            images: ImageCache::new(waker),
            drawn: RefCell::default(),
            waits: false,
        }
    }

    fn image(&self, country: CountryCode) -> Option<Image> {
        let svg = FLAGS.get(country.as_str())?;
        let mut drawn = self.drawn.borrow_mut();
        let image = drawn
            .entry(country)
            .or_insert_with(|| self.images.svg(svg.as_bytes(), WIDTH, SCALE));
        if self.waits {
            // The file is part of the program and a test draws it, so this cannot fail.
            let _ = image.wait();
        }
        Some(image.clone())
    }

    /// The place stays empty without a flag, so that the names line up. Screen readers get the name.
    pub fn view(&self, country: CountryCode) -> El {
        let t = theme();
        let place = el().size(WIDTH, HEIGHT).radius(2.0).a11y_hidden();
        match self.image(country) {
            // The line keeps a white or black flag apart from the row.
            Some(image) => place.pixels(image.pixels()).border(t.border, t.highlight),
            None => place,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    #[test]
    fn every_country_that_ekorre_knows_has_a_flag_that_draws() {
        let flags = Flags::new(Arc::new(|| {}));
        let known = CountryCode::all();
        assert_eq!(FLAGS.len(), known.len());
        for country in known.iter().copied() {
            let image = flags.image(country).expect("a flag");
            assert_eq!(image.wait().unwrap(), [63, 42], "{country}");
            // Some files leave an edge a little transparent. More than that means that a part of
            // the flag did not draw.
            let (width, height, rgba) = image.to_rgba().unwrap();
            let (pixels, _) = rgba.as_chunks::<4>();
            let clear = pixels.iter().filter(|pixel| pixel[3] < u8::MAX).count();
            assert!(clear * 10 < (width * height) as usize, "{country}: {clear}");
        }
    }
}
