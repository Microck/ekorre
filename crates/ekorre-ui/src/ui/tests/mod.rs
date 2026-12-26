//! The real views in Rune's headless runtime, driven with clicks and keys.

mod countries;
mod home;
mod proxies;
mod settings;
mod setup;
mod tray;

use ekorre_core::{
    ConnectStage, ImportRow, Mode, Protection, Settings, TunnelState,
    ipc::{Event, Status},
    parse_list,
};
use rune::{A11yAuditOptions, Env, Key, KeyEvent, Mods, Runtime, TrayItem};

use super::*;
use crate::{
    banner::Problem,
    model::{Confirm, Daemon, Found, Pick, poll},
    scenes::{self, SCENES, blocked, connected, connecting, country, id, idle, scene, timeout},
    service::{Inventory, Reply, Service, Task, Update},
    theme::{FONTS, Logo, TrayMark},
};

const NORMAL: (f32, f32) = crate::WINDOW;
const NARROW: (f32, f32) = crate::SMALLEST_WINDOW;

type Window = Runtime<State>;

fn open(name: &str, size: (f32, f32)) -> Window {
    // The text must have the size that it has in the program. The guard would take the fonts away
    // before the window is gone, and every test has a thread of its own.
    std::mem::forget(rune::text::with_fonts(
        FONTS,
        (&theme().sans, &theme().monospace),
    ));
    let mut state = State::detached();
    scene(&mut state, name);
    let mut window = Runtime::new(state, view, size, Env::new(true, 1.0));
    window.frame(0.0);
    window
}

fn apply(window: &mut Window, update: Update) {
    window.update(|state, tx| state.apply(update, tx));
    window.frame(0.0);
}

fn status(window: &mut Window, state: TunnelState) {
    let status = Status::new(state);
    apply(window, Update::Event(Event::StatusChanged { status }));
}

fn key(window: &mut Window, key: Key) {
    window.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    window.frame(0.0);
}

fn type_text(window: &mut Window, text: &str) {
    for letter in text.chars() {
        key(window, Key::Text(letter.to_string()));
    }
}

fn focused(window: &Window) -> Option<String> {
    window
        .elements()
        .into_iter()
        .find(|element| element.focused)
        .and_then(|element| element.key)
}

fn element(window: &Window, key: &str) -> rune::ElementInfo {
    window
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
}

/// Another thread draws the map, and a debug build needs a moment.
fn wait_for_map(window: &mut Window) {
    for _ in 0..600 {
        let mut is_new = false;
        window.update(|state, tx| is_new = poll(state, 0.0, tx));
        if is_new {
            window.frame(0.0);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    panic!("the map did not come");
}

/// Presses something that the user would have to scroll to.
fn scroll_and_click(window: &mut Window, key: &str) {
    let wanted = key.to_owned();
    window.update(|_, tx| tx.scroll_into_view(wanted));
    window.frame(0.0);
    window.click(key);
}

fn is_checked(window: &Window, key: &str) -> bool {
    has_state(window, key, "checked")
}

/// What a screen reader says about a control, such as "checked" or "expanded".
fn has_state(window: &Window, key: &str, state: &str) -> bool {
    use serde_json::Value;

    fn states<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node["key"] == key {
            return Some(&node["states"]);
        }
        let mut children = node["children"].as_array()?.iter();
        children.find_map(|child| states(child, key))
    }
    let tree: Value = serde_json::from_str(&window.accessibility_json().to_string()).unwrap();
    let states = states(&tree, key).and_then(Value::as_array);
    let states = states.unwrap_or_else(|| panic!("{key} has no state"));
    states.contains(&state.into())
}

/// All words on screen, in order.
fn words(window: &Window) -> String {
    let texts: Vec<String> = window
        .elements()
        .into_iter()
        .filter_map(|element| element.text)
        .collect();
    texts.join("\n")
}

/// Names, targets, labels and contrast of every view, by the rules of WCAG 2.2 AA.
#[test]
fn every_view_passes_the_accessibility_audit() {
    for (name, _) in SCENES {
        let window = open(name, NORMAL);
        let issues = window.a11y_audit_with(&A11yAuditOptions::all());
        assert!(issues.is_empty(), "{name}: {issues:#?}");
    }
}

#[test]
fn nothing_is_cut_off_or_squeezed_in_the_smallest_window() {
    for (name, _) in SCENES {
        let window = open(name, NARROW);
        for element in window.elements() {
            let [x, _, width, _] = element.rect;
            assert!(
                x >= -0.5 && x + width <= NARROW.0 + 0.5,
                "{name}: {} is at {x} and {width} wide",
                element.path
            );
            // The title of a page may be cut, because its tooltip has the whole text.
            let has_whole_text = element.help.is_some() || !element.text_cut;
            assert!(has_whole_text, "{name}: {:?} is cut", element.text);
        }
    }
}

#[test]
fn the_window_draws_in_the_bundled_fonts() {
    let spec = crate::spec();
    assert_eq!(spec.fonts, FONTS);
    assert!(spec.families.0.starts_with("\"Schibsted Grotesk\""));
    assert!(spec.families.1.starts_with("CommitMono"));

    let window = open("connected", NORMAL);
    for (key, text, style) in [
        ("status-country", "Sweden", theme().title),
        ("status-address", "198.51.100.24", theme().mono),
    ] {
        let drawn = element(&window, key).text_size.unwrap();
        let (width, _) = rune::text::measure(text, &[], style, None);
        assert!((drawn[0] - width).abs() <= 1.0, "{key}: {drawn:?}, {width}");
    }
}

/// The header, the pin and the page about Ekorre all show the squirrel of the banner.
#[test]
fn the_mask_is_off_in_every_scene_where_nothing_is_protected() {
    for (name, _) in SCENES {
        let state = open(name, NORMAL).state;
        let protection = state.online().map(|online| online.status.protection);
        let phase = state.online().map(|online| &online.status.state);
        let is_tunnel_coming = matches!(
            phase,
            Some(TunnelState::Connecting {
                mode: Mode::Tunnel,
                ..
            })
        );
        let is_idle = matches!(phase, Some(TunnelState::Disconnected { .. }));
        let is_bare = matches!(protection, None | Some(Protection::None)) || is_idle;
        let mask = if is_bare && !is_tunnel_coming {
            Logo::Off
        } else {
            Logo::On
        };
        assert_eq!(state.banner().logo, mask, "{name}");
    }
}

/// Without this, a screen reader or a keyboard could reach a view that has no way back.
#[test]
fn every_page_has_a_way_back_and_the_main_view_has_one_main_button() {
    for (name, _) in SCENES {
        let window = open(name, NORMAL);
        let is_question = window.state.confirm.is_some();
        match window.state.page() {
            Some(_) => assert!(window.find("back").is_some(), "{name}"),
            None => assert_eq!(window.find("main-action").is_some(), !is_question, "{name}"),
        }
    }
}

/// "No proxies yet" would tell the user that their proxies are gone.
#[test]
fn a_list_that_cannot_be_read_never_looks_empty() {
    for name in ["unread", "unread-proxies", "unread-countries"] {
        let text = words(&open(name, NORMAL));
        let reason = "Ekorre could not read your proxies. The answer is too long to send.";
        assert!(text.contains(reason), "{name}:\n{text}");
        for empty in ["No proxies yet", "No countries yet"] {
            assert!(!text.contains(empty), "{name}:\n{text}");
        }
    }

    // Connecting needs no list, and the next good list replaces the error.
    let mut window = open("unread", NORMAL);
    assert_eq!(window.state.target(), Some(country("SE")));
    window.click("open-proxies");
    apply(&mut window, Update::Inventory(Ok(Inventory::default())));
    let text = words(&window);
    assert!(text.contains("No proxies yet") && !text.contains("could not read"));
}

#[test]
fn the_keyboard_reaches_and_presses_everything_on_the_way() {
    let mut window = open("disconnected", NORMAL);
    let mut stops = Vec::new();
    for _ in 0..4 {
        key(&mut window, Key::Tab);
        stops.extend(focused(&window));
    }
    assert_eq!(
        stops,
        [
            "open-proxies",
            "open-settings",
            "open-countries",
            "main-action"
        ]
    );
    key(&mut window, Key::Enter);
    assert!(window.state.is_busy(&Task::Connect));
}

/// The map arrives after the first frame, and warnings come and go. None of that may take the
/// focus away from a user who is on the way to a button.
#[test]
fn the_focus_stays_on_the_main_button_while_the_window_changes() {
    let mut window = open("connected", NORMAL);
    for _ in 0..12 {
        if focused(&window).as_deref() != Some("main-action") {
            key(&mut window, Key::Tab);
        }
    }
    let is_kept = |window: &Window, when: &str| {
        assert_eq!(focused(window).as_deref(), Some("main-action"), "{when}");
    };
    is_kept(&window, "before");
    wait_for_map(&mut window);
    is_kept(&window, "the map is there");
    let name = "Tailscale".to_owned();
    apply(&mut window, Update::Event(Event::VpnConflict { name }));
    is_kept(&window, "a warning came");
    status(
        &mut window,
        connecting(Mode::Tunnel, ConnectStage::StartingTunnel),
    );
    is_kept(&window, "connecting");
    status(&mut window, blocked(Mode::Tunnel, timeout(), None));
    is_kept(&window, "blocked");
    status(&mut window, idle(false));
    is_kept(&window, "disconnected");

    // The note that a change reconnects comes in above this switch.
    let mut window = open("settings", NORMAL);
    window.update(|_, tx| tx.focus("allow-lan", true));
    window.frame(0.0);
    assert_eq!(focused(&window).as_deref(), Some("allow-lan"));
    let now = window.state.now;
    status(&mut window, connected(now, Mode::Tunnel));
    assert!(words(&window).contains("Changing routing reconnects."));
    assert_eq!(focused(&window).as_deref(), Some("allow-lan"));
}

#[test]
fn escape_goes_back_and_returns_the_focus() {
    let mut window = open("disconnected", NORMAL);
    window.click("open-countries");
    assert_eq!(window.state.page(), Some(Page::Countries));
    assert_eq!(focused(&window).as_deref(), Some("back"));
    key(&mut window, Key::Escape);
    assert_eq!(window.state.page(), None);
    assert_eq!(focused(&window).as_deref(), Some("open-countries"));
}
