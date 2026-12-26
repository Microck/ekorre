//! What moves, where it comes to rest, and that it does come to rest.

use super::*;
use crate::theme::Look;

const FRAME: f64 = 1.0 / 60.0;

/// How far the mask is above its place on the face, in points, and how well it can be seen. `place`
/// is "logo" for the head in the header and "pin" for the one on the map.
fn mask(window: &Window, place: &str) -> (f32, f32) {
    let elements = window.elements();
    let part = |key: &str| {
        elements
            .iter()
            .find(|element| {
                element.key.as_deref() == Some(key)
                    && element.path.split('/').any(|part| part == place)
                    && !element.exiting
            })
            .unwrap_or_else(|| panic!("no {key} in {place}"))
    };
    let middle = |[_, y, _, height]: [f32; 4]| y + height / 2.0;
    let mask = part("mask");
    (
        middle(part("masked").rect) - middle(mask.rect),
        mask.opacity,
    )
}

fn is_worn(window: &Window, place: &str) -> bool {
    let (height, opacity) = mask(window, place);
    height.abs() < 4.0 && opacity > 0.0
}

/// Long enough for everything that ends by itself.
fn rest(window: &mut Window) {
    for _ in 0..60 {
        window.frame(FRAME);
    }
}

fn stage(stage: ConnectStage) -> TunnelState {
    connecting(Mode::Tunnel, stage)
}

const STAGES: [ConnectStage; 4] = [
    ConnectStage::Blocking,
    ConnectStage::ResolvingGateway,
    ConnectStage::StartingTunnel,
    ConnectStage::CheckingExit,
];

/// The mask is a safety claim, so the picture must say what `banner::logo` says.
#[test]
fn the_mask_is_on_the_face_only_when_the_banner_says_so() {
    for (name, _) in SCENES {
        let mut window = open(name, NORMAL);
        if window.state.page().is_some() {
            continue;
        }
        rest(&mut window);
        let is_on = window.state.banner().logo == Logo::On;
        assert_eq!(is_worn(&window, "logo"), is_on, "{name}");
        if window.find("pin").is_some() {
            assert_eq!(is_worn(&window, "pin"), is_on, "{name}");
        }
    }
}

#[test]
fn the_mask_comes_down_a_step_with_each_stage() {
    let mut window = open("disconnected", NORMAL);
    let mut last = f32::INFINITY;
    for step in STAGES {
        status(&mut window, stage(step));
        rest(&mut window);
        let (height, opacity) = mask(&window, "pin");
        assert_eq!(opacity, 1.0);
        // Never close enough to the face to look worn.
        assert!(height < last && height > 12.0, "{step:?}: {height}");
        last = height;
    }
    let now = window.state.now;
    status(&mut window, connected(now, Mode::Tunnel));
    rest(&mut window);
    assert!(is_worn(&window, "pin"));
}

/// Every change comes in the middle of the one before it, at many moments of it.
#[test]
fn a_change_halfway_turns_round_without_a_jump() {
    let now = State::detached().now;
    let states = [
        idle(false),
        stage(ConnectStage::Blocking),
        stage(ConnectStage::CheckingExit),
        connected(now, Mode::Tunnel),
        blocked(Mode::Tunnel, timeout(), None),
    ];
    let mut window = open("disconnected", NORMAL);
    for frames in [2, 7, 14] {
        for first in &states {
            for last in &states {
                status(&mut window, idle(false));
                rest(&mut window);
                let mut before = None;
                for state in [first, last] {
                    status(&mut window, state.clone());
                    for _ in 0..frames {
                        let (height, opacity) = mask(&window, "pin");
                        // Nobody sees where an invisible mask goes.
                        let seen = (opacity > 0.05).then_some(height);
                        if let Some((old, new)) = before.zip(seen) {
                            let step: f32 = new - old;
                            assert!(step.abs() < 14.0, "{old} to {new} in one frame");
                        }
                        before = seen;
                        window.frame(FRAME);
                    }
                }
                rest(&mut window);
                let is_on = window.state.banner().logo == Logo::On;
                for place in ["logo", "pin"] {
                    let is_there = is_worn(&window, place);
                    assert_eq!(is_there, is_on, "{first:?}, then {last:?}, in {place}");
                }
            }
        }
    }
}

/// The words, the colours and the buttons must be true in the very first frame.
#[test]
fn what_the_window_says_does_not_wait_for_the_motion() {
    let mut window = open("disconnected", NORMAL);
    let color = |window: &Window| element(window, "status-title").text_color.unwrap();
    for (state, look, button) in [
        (stage(ConnectStage::Blocking), Look::Connecting, "Cancel"),
        (
            connected(window.state.now, Mode::Tunnel),
            Look::Connected,
            "Disconnect",
        ),
        (idle(false), Look::Disconnected, "Connect"),
    ] {
        status(&mut window, state);
        window.frame(FRAME);
        let expected = theme().status(look).unwrap();
        assert!(words(&window).contains(&expected.label));
        assert_eq!(color(&window), expected.title, "{look:?}");
        let label = element(&window, "main-action").label;
        assert_eq!(label.as_deref(), Some(button));
    }
}

/// An idle window must not wake the computer.
#[test]
fn only_a_pending_state_asks_for_frames() {
    let mut window = open("disconnected", NORMAL);
    let is_asleep = |window: &Window| !window.animating() && window.next_wake().is_none();
    assert!(is_asleep(&window));
    for (state, sleeps) in [
        (stage(ConnectStage::Blocking), false),
        (connected(window.state.now, Mode::Tunnel), true),
        (stage(ConnectStage::StartingTunnel), false),
        (blocked(Mode::Tunnel, timeout(), None), true),
        (stage(ConnectStage::CheckingExit), false),
        (idle(false), true),
    ] {
        status(&mut window, state.clone());
        rest(&mut window);
        assert_eq!(is_asleep(&window), sleeps, "{state:?}");
    }

    // The look for the service, and a check of a proxy, stop with their reason too.
    let mut window = open("starting", NORMAL);
    rest(&mut window);
    assert!(!is_asleep(&window));
    apply(&mut window, Update::Offline(Problem::NotRunning));
    rest(&mut window);
    assert!(is_asleep(&window));

    let mut window = open("connected", NORMAL);
    window.update(|state, _| state.probe(id(1), None));
    rest(&mut window);
    assert!(!is_asleep(&window));
    apply(
        &mut window,
        Update::Reply(Task::Probe(id(1)), Err("No answer.".to_owned())),
    );
    rest(&mut window);
    assert!(is_asleep(&window));
}

#[test]
fn reduced_motion_ends_in_the_same_places_without_the_way_there() {
    let mut window = open("disconnected", NORMAL);
    window.set_system_reduced_motion(true);
    window.frame(0.0);
    for (state, height) in [
        (stage(ConnectStage::Blocking), 31.08),
        (connected(window.state.now, Mode::Tunnel), 0.0),
        (stage(ConnectStage::CheckingExit), 15.96),
        (blocked(Mode::Tunnel, timeout(), None), 0.0),
    ] {
        status(&mut window, state.clone());
        for _ in 0..30 {
            let (seen, _) = mask(&window, "pin");
            assert!((seen - height).abs() < 0.6, "{state:?}: {seen}");
            window.frame(FRAME);
        }
        // Nothing goes on, not even while it connects.
        assert!(!window.animating(), "{state:?}");
    }
}

#[test]
fn the_pin_drops_for_another_country_and_not_for_another_state() {
    let mut window = open("connected", NORMAL);
    wait_for_map(&mut window);
    let top = |window: &Window, country: &str| {
        let key = format!("pin-{country}");
        element(window, &key).rect[1]
    };
    let place = top(&window, "SE");
    status(&mut window, idle(false));
    window.frame(FRAME);
    assert_eq!(top(&window, "SE"), place);

    let mut other = connected(window.state.now, Mode::Tunnel);
    if let TunnelState::Connected { country, .. } = &mut other {
        *country = scenes::country("JP");
    }
    status(&mut window, other);
    // Until its map is there, the pin stays where it is right.
    assert!(window.find("pin-JP").is_none());
    wait_for_map(&mut window);
    window.frame(FRAME);
    assert!(top(&window, "JP") < place - 2.0);
    rest(&mut window);
    assert_eq!(top(&window, "JP"), place);
    // The old map is gone, and not only covered.
    let elements = window.elements();
    let is_map = |key: &Option<String>| key.as_ref().is_some_and(|key| key.starts_with("map-"));
    let maps = elements.iter().filter(|element| is_map(&element.key));
    assert_eq!(maps.count(), 1);
}

/// Beside each other, circles of 11 and 16 points round to different pixels.
#[test]
fn the_circles_of_the_pin_have_one_centre_at_every_scale() {
    for width in [NORMAL.0, NORMAL.0 + 1.0] {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0] {
            let mut window = open("connected", NORMAL);
            window.set_viewport((width, NORMAL.1), scale);
            window.frame(0.0);
            let [x, y, w, h] = element(&window, "pin-SE").rect;
            // The spot is at the lower end of the pin.
            let wanted = [(x + w / 2.0) * scale, (y + h - 28.0) * scale];
            let centres: Vec<[f32; 2]> = window
                .instances()
                .iter()
                .filter(|shape| {
                    let [_, _, w, h] = shape.rect;
                    let is_circle = (shape.radii[0] - w / 2.0).abs() < 1.0;
                    is_circle && w == h && w > 8.0 * scale && w < 60.0 * scale
                })
                .map(|shape| {
                    let [x, y, w, h] = shape.rect;
                    [x + w / 2.0, y + h / 2.0]
                })
                .filter(|centre| (0..2).all(|axis| (centre[axis] - wanted[axis]).abs() < 3.0))
                .collect();
            assert_eq!(centres.len(), 4, "{width} at {scale}: {centres:?}");
            let is_one = centres.iter().all(|centre| *centre == centres[0]);
            assert!(is_one, "{width} at {scale}: {centres:?}");
        }
    }
}
