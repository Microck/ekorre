//! The squirrel and its mask, and the ring around it: what they show, and how they move.
//!
//! A state decides where everything comes to rest, and the elements travel there from wherever they
//! are. So a change that comes halfway through another turns round without a jump, and the mask can
//! never stay behind in the wrong place. The short extras, such as the nod under the mask, belong to
//! a [`Cue`] instead, because they start and end at rest.

use std::{
    f32::consts::{FRAC_PI_2, PI},
    sync::LazyLock,
};

use rune::{
    Anim, AnimExt, Beat, Color, CubicBezier, Curve, Easing, El, LoopSpec, Sequence, SurfaceFit,
    Transition, el, icon,
};

use crate::{
    banner::Banner,
    model::{Cue, State},
    theme::{Logo, RING_QUARTER, RING_SPARK, theme},
};

/// How high the mask hangs above the head in each `ConnectStage`, in heads, and its tilt in degrees.
/// Even the lowest one leaves both eyes free, so nobody can take it for a worn mask.
const HANGING: [(f32, f32); 4] = [(-0.74, -10.0), (-0.62, -8.0), (-0.5, -6.0), (-0.38, -5.0)];
/// Where the mask appears from and leaves to. It cannot be seen there.
const AWAY: (f32, f32) = (-0.9, 12.0);

/// The mask is over the face from here on. The head without it is drawn until then, and the head with
/// it after that, because the ears and the cheeks of the two differ a little.
const CONTACT: f32 = 0.08;
const SWAP: f32 = 0.05;

/// The drawing sits a little to the left in its square. This moves its middle to the middle.
const HEAD_SHIFT: f32 = 0.015;

const OUT: Easing = Easing::CubicBezier(CubicBezier::new(0.23, 1.0, 0.32, 1.0));

/// The keyframes, spread over the lengths in the theme.
struct Beats {
    nod: [Beat; 4],
    wobble: [Beat; 5],
    shake: [Beat; 6],
    ripple: [Beat; 3],
    bob: [Beat; 3],
    search: [Beat; 7],
    quarter: [Beat; 4],
    /// Work that ends within a moment shows nothing.
    late: [Beat; 3],
}

static BEATS: LazyLock<Beats> = LazyLock::new(|| {
    let motion = &theme().motion;
    let turn = |degrees: f32| degrees.to_radians();
    let at = |length: f64, part: f64| Beat::new(length * part);
    let search = |part| at(motion.sweep * 2.0, part);
    Beats {
        // Still until the mask is there, then down with it and back.
        nod: [
            Beat::new(0.0),
            Beat::new(f64::from(CONTACT)),
            at(motion.nod, 0.5).translate(0.0, 1.75).easing(OUT),
            at(motion.nod, 1.0),
        ],
        wobble: [
            at(motion.wobble, 0.0),
            at(motion.wobble, 0.3).rotate(turn(-7.0)).easing(OUT),
            at(motion.wobble, 0.6).rotate(turn(5.0)),
            at(motion.wobble, 0.8).rotate(turn(-2.0)),
            at(motion.wobble, 1.0),
        ],
        shake: [
            at(motion.shake, 0.0),
            at(motion.shake, 0.2).translate(-3.0, 0.0).easing(OUT),
            at(motion.shake, 0.45).translate(3.0, 0.0),
            at(motion.shake, 0.67).translate(-2.0, 0.0),
            at(motion.shake, 0.85).translate(1.0, 0.0),
            at(motion.shake, 1.0),
        ],
        ripple: [
            at(motion.ripple, 0.0).scale(0.4).opacity(0.0),
            at(motion.ripple, 0.05).scale(0.5),
            at(motion.ripple, 1.0).scale(1.6).opacity(0.0).easing(OUT),
        ],
        bob: [
            at(motion.bob, 0.0),
            at(motion.bob, 0.5).translate(0.0, -2.0).rotate(turn(4.0)),
            at(motion.bob, 1.0),
        ],
        // A look to each side, with a rest between.
        search: [
            search(0.0),
            search(0.15).translate(-2.0, 0.0).rotate(turn(-6.0)),
            search(0.4).translate(-2.0, 0.0).rotate(turn(-6.0)),
            search(0.6).translate(2.0, 0.0).rotate(turn(6.0)),
            search(0.85).translate(2.0, 0.0).rotate(turn(6.0)),
            search(0.95),
            search(1.0),
        ],
        // The light runs along one quarter, and fades before it would reach the next.
        quarter: [
            at(motion.sweep, 0.0).opacity(0.0),
            at(motion.sweep, 0.25).rotate(turn(12.0)).opacity(1.0),
            at(motion.sweep, 0.6).rotate(turn(45.0)).opacity(1.0),
            at(motion.sweep, 1.0).rotate(turn(58.0)).opacity(0.0),
        ],
        late: [
            Beat::new(0.0).opacity(0.0),
            Beat::new(0.25).opacity(0.0),
            Beat::new(0.45),
        ],
    }
});

/// Runs for as long as something is pending. Few frames are enough for it, and "reduce motion" holds
/// it at its first keyframe.
fn pending(frames: &'static [Beat]) -> LoopSpec {
    let sequence = Sequence::new(frames).repeating();
    LoopSpec::sequence(sequence.fps(theme().motion.waiting_rate))
}

/// Plays once and leaves the element as it was.
fn once(frames: &'static [Beat]) -> Sequence {
    Sequence::new(frames).release()
}

/// The head, with the mask where the banner says. The panel says in words what it shows, so a screen
/// reader can skip it. Only the one on the map has the room for a mask that `hangs`.
pub fn squirrel(s: &State, banner: &Banner, size: f32, hangs: bool) -> El {
    let motion = &theme().motion;
    let is_on = banner.logo == Logo::On;
    let picture = |image: &rune::Image| {
        el().absolute(0.0, 0.0)
            .size(size, size)
            .pixels_fit(image.pixels(), SurfaceFit::Fit)
    };
    // Taking the mask off shows the bare head at once: it is under the mask in that frame.
    let swap = |delay: f32| -> Anim {
        if is_on {
            Curve::linear(SWAP).delay(delay)
        } else {
            Anim::INSTANT
        }
    };
    let bare = picture(s.head(Logo::Off))
        .key("bare")
        .opacity(if is_on { 0.0 } else { 1.0 })
        .opacity_motion(swap(CONTACT + SWAP));
    let masked = picture(s.head(Logo::On))
        .key("masked")
        .opacity(if is_on { 1.0 } else { 0.0 })
        .opacity_motion(swap(CONTACT));

    let stage = banner.progress.filter(|_| hangs && !is_on);
    let ((lift, tilt), opacity, travel, fade) = match stage {
        _ if is_on => ((0.0, 0.0), 1.0, motion.mask_on, 0.08),
        Some(stage) => {
            let pose = HANGING[usize::from(stage.clamp(1, 4)) - 1];
            (pose, 1.0, motion.mask_step, 0.15)
        }
        None => (AWAY, 0.0, motion.mask_off, 0.16),
    };
    let mut mask = picture(s.mask()).key("mask-picture");
    if stage.is_some() {
        mask = mask.looping(pending(&BEATS.bob));
    }
    let mask = el()
        .key("mask")
        .absolute(0.0, 0.0)
        .size(size, size)
        .offset(0.0, lift * size)
        .offset_motion(travel)
        .rotate(tilt.to_radians())
        .rotate_motion(travel)
        .opacity(opacity)
        .opacity_motion(Curve::linear(fade))
        .child(mask);

    let head = el()
        .key("head")
        .size(size, size)
        .offset(size * HEAD_SHIFT, 0.0)
        .animated_changes()
        .a11y_hidden();
    let mut moving = el().key("nod").size(size, size);
    moving = match s.cue {
        Some(Cue::MaskOn) => moving.sequence(once(&BEATS.nod)),
        Some(Cue::MaskOff) => moving.sequence(once(&BEATS.wobble)),
        // The mask comes down first.
        Some(Cue::Blocked) => moving.sequence(once(&BEATS.shake).delay(0.2)),
        None => moving,
    };
    head.child(moving.child(bare).child(masked).child(mask))
}

/// A bare head that looks around, before anything is known about protection.
pub fn searching(s: &State) -> El {
    let t = theme();
    let size = t.size.pin;
    let head = el()
        .size(42.0, 42.0)
        .offset(42.0 * HEAD_SHIFT, 0.0)
        .looping(pending(&BEATS.search))
        .pixels_fit(s.head(Logo::Off).pixels(), SurfaceFit::Fit);
    el().key("searching")
        .size(size, size)
        .a11y_hidden()
        .animated_changes()
        .transition(Transition::none())
        // The service usually answers before anyone can see this.
        .sequence(Sequence::new(&BEATS.late))
        .child(disc().child(edge(t.track)).child(light()).child(head))
}

pub fn disc() -> El {
    let t = theme();
    circle(t.size.pin, t.sunken).box_shadow(t.pin_shadow)
}

/// A circle that keeps what is in it in its middle. Rune gives a centred child the same whole number
/// of pixels on both sides, so circles inside circles stay concentric at every display scale. Beside
/// each other, each would round to the pixels on its own.
pub fn circle(size: f32, fill: Color) -> El {
    el().size(size, size).center().radius(size / 2.0).fill(fill)
}

/// The ring in the disc, in one colour.
fn edge(color: Color) -> El {
    let size = theme().size.pin;
    el().absolute(2.0, 2.0)
        .size(size - 4.0, size - 4.0)
        .radius(size / 2.0 - 2.0)
        .border(2.5, color)
}

/// The ring in the colour of the state. While connecting, a quarter for each step, with a light that
/// runs along the one in progress. While something else is pending, the light goes all the way round.
pub fn ring(progress: Option<u8>, color: Color, is_pending: bool) -> Vec<El> {
    let t = theme();
    let size = t.size.pin;
    let Some(stage) = progress else {
        let mut ring = vec![edge(color)];
        ring.extend(is_pending.then(light));
        return ring;
    };
    let current = stage.saturating_sub(1);
    let turned = |quarter: u8| f32::from(quarter) * FRAC_PI_2;
    let mut ring: Vec<El> = (0..4)
        .map(|quarter| {
            let color = match quarter.cmp(&current) {
                std::cmp::Ordering::Less => color,
                std::cmp::Ordering::Equal => color.alpha(0.4),
                std::cmp::Ordering::Greater => t.track,
            };
            icon(&RING_QUARTER, size)
                .absolute(0.0, 0.0)
                .icon_rotation(turned(quarter))
                .color(color)
        })
        .collect();
    ring.push(
        el().key(format!("light-{current}"))
            .absolute(0.0, 0.0)
            .size(size, size)
            .looping(pending(&BEATS.quarter))
            .child(
                icon(&RING_SPARK, size)
                    .icon_rotation(turned(current))
                    .color(color),
            ),
    );
    ring
}

/// The light that goes round the whole ring.
fn light() -> El {
    let t = theme();
    let size = t.size.pin;
    el().key("light")
        .absolute(0.0, 0.0)
        .size(size, size)
        .sequence(Sequence::new(&BEATS.late))
        .child(
            icon(&RING_SPARK, size)
                .looping(LoopSpec::rotation(t.motion.sweep).fps(t.motion.waiting_rate))
                .color(t.text),
        )
}

/// One wave from the place of the pin, as the mask lands.
pub fn ripple(s: &State, size: f32, color: Color) -> Option<El> {
    (s.cue == Some(Cue::MaskOn)).then(|| {
        circle(size, Color::TRANSPARENT)
            .border(2.0, color)
            .key("ripple")
            .transition(Transition::none())
            .sequence(Sequence::new(&BEATS.ripple).delay(f64::from(CONTACT)))
    })
}

/// The corner of a turned square, below the disc.
pub fn tail(size: f32) -> El {
    circle(size, theme().sunken).radius(3.0).rotate(PI / 4.0)
}
