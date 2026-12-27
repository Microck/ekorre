//! The menu and the icon of the tray.

use super::*;
use crate::tray;

/// The labels of the menu, with a mark for what cannot be pressed.
fn menu(state: &State) -> Vec<String> {
    tray::view(state)
        .menu
        .iter()
        .map(|item| match item {
            TrayItem::Action {
                label,
                enabled: true,
                ..
            } => label.clone(),
            TrayItem::Action { label, .. } => format!("({label})"),
            TrayItem::Submenu { label, items, .. } => format!("{label}: {}", items.len()),
            TrayItem::Separator => "-".to_owned(),
            other => panic!("unexpected {other:?}"),
        })
        .collect()
}

#[test]
fn the_tray_follows_the_state_and_says_what_quitting_leaves() {
    let marks = [
        ("starting", TrayMark::Off),
        ("offline", TrayMark::Off),
        ("disconnected", TrayMark::Off),
        ("connecting", TrayMark::Connecting),
        ("connected", TrayMark::On),
        ("system-proxy", TrayMark::On),
        ("blocked", TrayMark::Blocked),
        ("error", TrayMark::Blocked),
        ("system-proxy-failed", TrayMark::Blocked),
    ];
    for (name, mark) in marks {
        assert_eq!(tray::view(&open(name, NORMAL).state).mark, mark, "{name}");
    }
    let shown = |name| menu(&open(name, NORMAL).state);
    assert_eq!(
        shown("disconnected"),
        [
            "(Disconnected)",
            "-",
            "Connect to Sweden",
            "Recent countries: 2",
            "-",
            "Open Ekorre",
            "Quit"
        ]
    );
    assert_eq!(
        shown("connected"),
        [
            "(Connected, Sweden)",
            "-",
            "Disconnect",
            "Recent countries: 2",
            "-",
            "Open Ekorre",
            "Quit and stay connected"
        ]
    );
    assert_eq!(shown("blocked").last().unwrap(), "Quit and keep blocking");

    let mut connected = open("connected", NORMAL);
    connected.update(|state, _| {
        state
            .launches
            .push((uuid::Uuid::new_v4(), country("SE"), "Firefox".into()));
    });
    assert_eq!(
        menu(&connected.state).last().unwrap(),
        "Quit, stay connected, and end separate windows"
    );

    let mut blocked = open("blocked", NORMAL);
    blocked.update(|state, _| {
        state
            .launches
            .push((uuid::Uuid::new_v4(), country("SE"), "Firefox".into()));
    });
    assert_eq!(
        menu(&blocked.state).last().unwrap(),
        "Quit, keep blocking, and end separate windows"
    );
    // The amber notice must reach people who only look at the tray.
    assert_eq!(
        tray::view(&open("system-proxy", NORMAL).state).tooltip,
        "Ekorre: Partly connected, Sweden"
    );
    let disputed = tray::view(&open("connected-disputed", NORMAL).state);
    assert_eq!(disputed.tooltip, "Ekorre: Connected, Belgium");
}

#[test]
fn the_tray_menu_connects_and_disconnects() {
    let mut window = open("disconnected", NORMAL);
    window.update(|state, tx| state.pick_from_tray("country-JP", tx));
    assert_eq!(window.state.target(), Some(country("JP")));
    assert!(window.state.is_busy(&Task::Connect));

    let mut window = open("connected", NORMAL);
    assert_eq!(
        window.state.online().unwrap().status.protection,
        Protection::FullDevice
    );
    window.update(|state, tx| state.pick_from_tray("main-action", tx));
    assert!(window.state.is_busy(&Task::Disconnect));
}

/// The window can stay closed for weeks.
#[test]
fn the_tray_offers_a_newer_release() {
    let state = open("update-available", NORMAL).state;
    assert!(menu(&state).contains(&"Update to Ekorre 9.10.2".to_owned()));
    let state = open("update-by-hand", NORMAL).state;
    assert!(menu(&state).contains(&"Download Ekorre 9.10.2".to_owned()));
}
