//! The main view: the panel, its buttons, the map and the details.

use super::*;
use crate::tray;

#[test]
fn picking_an_app_country_leaves_the_device_disconnected() {
    let mut window = open("disconnected", NORMAL);
    let device = window.state.chosen;
    window.click("open-settings");
    window.click("open-scope");
    window.click("open-pick");
    window.click("pick-SE");
    assert_eq!(window.state.page(), Some(Page::Scope));
    assert_eq!(window.state.launch_country, Some(country("SE")));
    assert_eq!(window.state.chosen, device);
    assert!(window.state.busy.is_empty());
    window.click("chromium");
    assert!(!window.state.is_busy(&Task::Launch));
    window.click("launch-browser");
    assert!(window.state.is_busy(&Task::Launch));
    assert!(!window.state.is_busy(&Task::Connect));
    assert!(open("connected", NORMAL).find("open-scope").is_none());
}

#[test]
fn the_buttons_of_the_main_view_stay_inside_the_smallest_window() {
    for (name, _) in SCENES {
        let window = open(name, NARROW);
        if window.state.page().is_some() {
            continue;
        }
        let elements = window.elements();
        let rect = |wanted: &str| {
            elements
                .iter()
                .find(|element| element.key.as_deref() == Some(wanted))
                .map(|element| element.rect)
        };
        let last = if window.state.confirm.is_some() {
            "confirm-no"
        } else {
            "main-action"
        };
        let [_, top, _, height] = rect(last).unwrap();
        assert!(top + height <= NARROW.1, "{name}: {last} ends below");
        // The panel never grows over the header.
        let [_, canvas, ..] = rect("canvas").unwrap();
        let [_, panel, ..] = rect("panel").unwrap();
        assert!(panel >= canvas, "{name}: the panel starts at {panel}");
        // Enough to read and scroll the rest: the state, and what it means.
        let [_, _, _, scroll] = rect("scroll").unwrap();
        let [_, _, _, status] = rect("status").unwrap();
        let wanted = status.min(80.0);
        assert!(scroll >= wanted, "{name}: only {scroll} left to scroll");
    }
}

/// A missing kill switch, a block and direct traffic are not details.
#[test]
fn what_is_not_safe_is_in_view_without_opening_or_scrolling_anything() {
    for (name, sentence) in [
        ("system-proxy", "No kill switch."),
        (
            "blocked",
            "The internet is blocked on this device until Ekorre reconnects or you disconnect.",
        ),
        ("system-proxy-failed", "Other apps connect directly."),
        ("error", "Websites may see your public IP address."),
        ("offline", "so protection status is unknown."),
        ("closed", "closed the connection unexpectedly"),
        (
            "system-proxy-connecting",
            "Apps may connect directly until the system proxy is ready.",
        ),
        ("signing-in", "DNS bypass your proxy for"),
    ] {
        let window = open(name, NORMAL);
        assert!(!window.state.details_open, "{name}");
        let elements = window.elements();
        let said = elements.iter().find(|element| {
            let text = element.text.as_deref();
            text.is_some_and(|text| text.contains(sentence))
        });
        let [_, top, _, height] = said.unwrap_or_else(|| panic!("{name}: no {sentence}")).rect;
        let [_, scroll_top, _, scroll_height] = element(&window, "scroll").rect;
        assert!(top >= scroll_top, "{name}");
        assert!(top + height <= scroll_top + scroll_height + 0.5, "{name}");
    }
}

/// The drawing itself is tested in `map.rs`. This is the way from the state to the map.
#[test]
fn the_map_follows_the_state_and_not_the_drawer() {
    let mut window = open("connected", NORMAL);
    assert!(window.find("map").is_none());
    wait_for_map(&mut window);
    let size = crate::map::MAP_SIZE;
    let [x, _, width, height] = element(&window, "map").rect;
    assert_eq!((width, height), (size, size));
    // The pin is in the middle of the window, and so is its country.
    assert_eq!(x + width / 2.0, NORMAL.0 / 2.0);
    assert!(window.find("pin").is_some());

    let map = window.state.maps.shown().unwrap().1.id();
    window.click("details");
    for _ in 0..20 {
        window.frame(0.02);
        window.update(|state, tx| assert!(!poll(state, 0.0, tx)));
    }
    assert_eq!(window.state.maps.shown().unwrap().1.id(), map);

    // Without a country there is no place to stand on.
    assert!(open("empty", NORMAL).find("pin").is_none());
    assert!(open("offline", NORMAL).find("pin").is_none());
}

#[test]
fn the_details_open_and_close_in_place() {
    let mut window = open("connected", NORMAL);
    let height = |window: &Window| element(window, "drawer").rect[3];
    let bottom = |window: &Window| {
        let [_, top, _, height] = element(window, "panel").rect;
        top + height
    };
    assert_eq!(height(&window), 0.0);
    assert!(has_state(&window, "details", "collapsed"));
    let floor = bottom(&window);

    window.click("details");
    window.frame(0.0);
    assert!(has_state(&window, "details", "expanded"));
    window.frame(0.05);
    let halfway = height(&window);
    window.frame(0.5);
    let open = height(&window);
    assert!(0.0 < halfway && halfway < open, "{halfway} of {open}");
    // The buttons do not move under the pointer.
    assert_eq!(bottom(&window), floor);

    window.click("details");
    window.frame(0.5);
    window.frame(0.0);
    assert_eq!(height(&window), 0.0);
}

/// Tab would otherwise go through controls that nobody can see.
#[test]
fn nothing_in_the_closed_drawer_can_be_reached() {
    let mut window = open("connected-unchecked", NORMAL);
    window.update(|state, _| state.details_open = false);
    window.frame(0.0);
    for _ in 0..12 {
        key(&mut window, Key::Tab);
        assert_ne!(focused(&window).as_deref(), Some("check-active"));
    }
    window.update(|state, _| state.details_open = true);
    window.frame(0.0);
    scroll_and_click(&mut window, "check-active");
    assert!(window.state.is_busy(&Task::Probe(id(3))));
    assert!(words(&window).contains("Checking"));
}

/// The exit check reports the address a moment after connecting. That is no reason to close what
/// the user has just opened, but the end of the connection is.
#[test]
fn the_details_close_with_their_connection() {
    let mut window = open("connected-details", NORMAL);
    let mut same = window.state.online().unwrap().status.state.clone();
    if let TunnelState::Connected { exit, .. } = &mut same {
        *exit = None;
    }
    status(&mut window, same);
    assert!(window.state.details_open);
    assert!(words(&window).contains("Exit address not checked yet"));

    status(&mut window, blocked(Mode::Tunnel, timeout(), None));
    assert!(!window.state.details_open);
}

#[test]
fn a_new_state_scrolls_its_banner_into_view() {
    let mut window = open("connected-details", NARROW);
    window.update(|_, tx| tx.scroll_into_view("usage"));
    window.frame(0.0);
    let top = |window: &Window| {
        let elements = window.elements();
        let banner = elements
            .iter()
            .find(|element| element.key.as_deref() == Some("status"));
        banner.unwrap().rect[1] - element(window, "scroll").rect[1]
    };
    assert!(top(&window) < 0.0);
    status(&mut window, idle(false));
    assert!(top(&window) >= 0.0);
}

#[test]
fn the_main_view_shows_what_the_daemon_reports() {
    let window = open("connected-details", NORMAL);
    let text = words(&window);
    for expected in [
        "Connected",
        "Sweden",
        "203.0.113.7:8080",
        "198.51.100.24, Sweden",
        "UDP unsupported",
        "2.1 GB of 5.0 GB",
        "120.0 MB this session. Estimates only. Your provider's meter decides billing.",
    ] {
        assert!(text.contains(expected), "{expected} is not in:\n{text}");
    }

    let text = words(&open("connected-ports", NORMAL));
    assert!(text.contains("Provider blocks ports 25 and 993."));
    assert!(text.contains("Tailscale is active too."));
    assert!(text.contains("84% of monthly data cap used."));
    assert!(text.contains("Estimated monthly cost: 12.60."), "{text}");

    let text = words(&open("system-proxy", NORMAL));
    assert!(text.contains("Apps that ignore the system proxy connect directly. No kill switch."));
    assert!(text.contains("Partly connected"));
}

#[test]
fn a_disputed_country_leads_the_window_and_reconnect_keeps_the_choice() {
    let mut window = open("connected-disputed", NORMAL);
    let shown = |key: &str| element(&window, key).text.unwrap();
    assert_eq!(shown("status-country"), "Belgium");
    assert_eq!(shown("status-address"), "198.51.100.24");
    assert_eq!(
        shown("status-dispute"),
        "You picked Sweden, but websites see Belgium."
    );
    // This proxy is at no provider that Ekorre knows.
    assert!(window.find("open-account").is_none());

    window.click("reconnect");
    assert!(window.state.is_busy(&Task::Connect));
    assert_eq!(window.state.chosen, Some(country("SE")));
}

#[test]
fn the_list_of_countries_does_not_claim_a_disputed_one() {
    let mut window = open("connected-disputed", NORMAL);
    window.click("open-countries");
    let label = element(&window, "country-SE").label.unwrap();
    assert_eq!(label, "Sweden, connected, but websites see Belgium");
    let mut window = open("connected", NORMAL);
    window.click("open-countries");
    let label = element(&window, "country-SE").label.unwrap();
    assert_eq!(label, "Connected to Sweden");
}

/// The daemon does not give out the password, so that is all that is left to type.
#[test]
fn a_disputed_line_of_a_known_provider_leads_to_an_account() {
    let mut window = open("connected-random-country", NORMAL);
    assert_eq!(
        element(&window, "status-country").text.as_deref(),
        Some("India")
    );
    window.click("open-account");
    window.frame(0.0);
    assert_eq!(window.state.page(), Some(Page::Account));
    let form = &window.state.account;
    assert_eq!(form.template().id, "oxylabs-residential");
    assert_eq!(form.username.text, "alice");
    assert!(form.password.is_empty());
    assert_eq!(form.countries, [country("IL")].into());

    window.click("add-account");
    assert!(words(&window).contains("Enter the password."));
    key(&mut window, Key::Escape);
    assert_eq!(focused(&window).as_deref(), Some("open-account"));
}

/// The owner's lines. There is nothing to add, because Ekorre asks for the country itself.
#[test]
fn lines_that_ask_for_a_country_lead_to_any_of_them() {
    let mut window = open("any-country", NORMAL);
    assert_eq!(window.state.target(), Some(country("IL")));
    type_in(&mut window, "germany");
    assert_eq!(
        element(&window, "country-DE").label.as_deref(),
        Some("Connect to Germany")
    );
    window.click("country-DE");
    assert!(window.state.is_busy(&Task::Connect));
    assert_eq!(window.state.target(), Some(country("DE")));

    // Without a country of their own, the list of countries is the next step.
    let mut window = open("any-country", NORMAL);
    window.update(|state, _| {
        state.pages.clear();
        if let Daemon::Online(snapshot) = &mut state.daemon
            && let Ok(inventory) = &mut snapshot.inventory
        {
            for entry in &mut inventory.countries {
                entry.on_request = true;
            }
        }
    });
    window.frame(0.0);
    assert_eq!(window.state.target(), None);
    window.click("main-action");
    assert_eq!(window.state.page(), Some(Page::Countries));

    let page = words(&open("proxy-any-country", NORMAL));
    assert!(
        page.contains("Ekorre asks your provider for the country you choose."),
        "{page}"
    );
    assert!(page.contains("Check Israel"), "{page}");
}

fn type_in(window: &mut Window, text: &str) {
    window.click("search");
    type_text(window, text);
}

/// Only one sentence fits below the header. The others must not get lost.
#[test]
fn each_warning_shows_once() {
    let mut window = open("connected-ports", NORMAL);
    let warnings = [
        "Tailscale is active too.",
        "Provider blocks ports 25 and 993",
        "84% of monthly data cap used.",
    ];
    let strip = |window: &Window| {
        let elements = window.elements();
        let at = elements
            .iter()
            .position(|e| e.key.as_deref() == Some("notice"));
        let after = &elements[at.unwrap()..];
        after
            .iter()
            .find_map(|element| element.text.clone())
            .unwrap()
    };
    for warning in warnings {
        assert_eq!(words(&window).matches(warning).count(), 1, "{warning}");
    }
    assert!(strip(&window).contains(warnings[0]));

    // The result of an action comes first, and the warning moves to the details.
    window.update(|state, tx| state.fail("The check did not finish.".to_owned(), tx));
    window.frame(0.0);
    assert_eq!(strip(&window), "The check did not finish.");
    for warning in warnings {
        assert_eq!(words(&window).matches(warning).count(), 1, "{warning}");
    }
}

#[test]
fn each_state_offers_its_own_buttons() {
    let labels = |name: &str| -> Vec<String> {
        let window = open(name, NORMAL);
        let elements = window.elements();
        let keys = [
            "sign-in",
            "open-countries",
            "reconnect",
            "main-action",
            "disconnect",
        ];
        keys.iter()
            .filter_map(|key| elements.iter().find(|e| e.key.as_deref() == Some(*key)))
            .filter_map(|element| element.label.clone())
            .collect()
    };
    let sign_in = "Sign in to Wi-Fi";
    let switch = "Switch country";
    for (name, expected) in [
        ("connected", &[switch, "Reconnect", "Disconnect"][..]),
        ("system-proxy", &[switch, "Reconnect", "Disconnect"]),
        ("connecting", &[switch, "Cancel"]),
        ("system-proxy-connecting", &[switch, "Cancel"]),
        ("disconnected", &[switch, "Connect"]),
        ("blocked-while-disconnected", &[switch, "Connect"]),
        ("blocked", &[sign_in, switch, "Try again", "Disconnect"]),
        ("blocked-cap", &[switch, "Change data cap", "Disconnect"]),
        ("blocked-no-proxy", &[switch, "Disconnect"]),
        ("signing-in", &["Reconnect now", "Disconnect"]),
        ("system-proxy-failed", &[switch, "Try again", "Disconnect"]),
        ("error", &["Try again", "Disconnect"]),
        ("error-config", &["Disconnect"]),
        ("disconnecting", &["Disconnect"]),
        ("empty", &["Add proxies"]),
        ("offline", &["Try again"]),
    ] {
        assert_eq!(labels(name), expected, "{name}");
    }
    assert!(element(&open("disconnecting", NORMAL), "main-action").disabled);
}

/// "Add proxies" would send the user to do again what is done already.
#[test]
fn proxies_without_a_country_ask_for_one() {
    let mut window = open("empty", NORMAL);
    assert!(words(&window).contains("Add a proxy to pick a country."));
    let mut inventory = open("proxies", NORMAL).state.inventory().unwrap().clone();
    inventory.countries.clear();
    inventory.sources.retain(|source| source.id == id(4));
    apply(&mut window, Update::Inventory(Ok(inventory)));
    let text = words(&window);
    assert!(text.contains("Your proxies have no country yet. Set one to connect."));
    assert_eq!(
        element(&window, "main-action").label.as_deref(),
        Some("Set country")
    );
    window.click("main-action");
    assert_eq!(window.state.page(), Some(Page::Proxies));
}

#[test]
fn reconnect_connects_to_the_same_country_again() {
    let mut window = open("connected", NORMAL);
    window.click("reconnect");
    assert!(window.state.is_busy(&Task::Connect));
    assert_eq!(window.state.chosen, Some(country("SE")));
    // Until the daemon answers, a second press would only race the first.
    window.frame(0.0);
    assert!(element(&window, "reconnect").disabled);
    assert!(element(&window, "main-action").disabled);
}

#[test]
fn nothing_of_a_connection_stays_after_the_daemon_has_gone() {
    let mut window = open("connected", NORMAL);
    apply(&mut window, Update::Offline(Problem::NotRunning));
    let text = words(&window);
    assert!(text.contains("The Ekorre service is not running"));
    assert!(text.contains("so protection status is unknown."));
    for gone in ["Connected", "Sweden", "198.51.100.24", "GB"] {
        assert!(!text.contains(gone), "{gone} is still in:\n{text}");
    }
    assert_eq!(tray::view(&window.state).mark, TrayMark::Off);

    window.click("main-action");
    assert!(matches!(window.state.daemon, Daemon::Starting));
}

#[test]
fn connecting_waits_for_the_daemon_before_it_offers_cancel() {
    let mut window = open("disconnected", NORMAL);
    window.click("main-action");
    assert!(window.state.is_waiting());
    assert!(window.state.is_busy(&Task::Connect));
    // Still "Disconnected": the window reports the daemon, not the press.
    assert!(words(&window).contains("Disconnected"));

    status(
        &mut window,
        connecting(Mode::Tunnel, ConnectStage::Blocking),
    );
    assert!(!window.state.is_waiting());
    assert!(words(&window).contains("Cancel"));
    window.click("main-action");
    assert!(window.state.is_busy(&Task::Disconnect));
}

/// The reply to "Connect" can come after a "Cancel" that the user pressed in the meantime.
#[test]
fn a_late_answer_does_not_free_the_buttons_for_a_newer_press() {
    let mut window = open("disconnected", NORMAL);
    window.click("main-action");
    status(
        &mut window,
        connecting(Mode::Tunnel, ConnectStage::Blocking),
    );
    window.click("main-action");
    window.frame(0.0);
    assert!(element(&window, "main-action").disabled);

    apply(&mut window, Update::Reply(Task::Connect, Ok(Reply::Done)));
    assert!(window.state.is_waiting());
    assert!(element(&window, "main-action").disabled);

    apply(
        &mut window,
        Update::Reply(Task::Disconnect, Ok(Reply::Done)),
    );
    assert!(!window.state.is_waiting());
    assert!(!element(&window, "main-action").disabled);
}

/// Otherwise the button would stay off after a request that changes nothing.
#[test]
fn an_answer_without_a_new_state_frees_the_button() {
    let mut window = open("disconnected", NORMAL);
    window.click("main-action");
    apply(
        &mut window,
        Update::Reply(
            Task::Connect,
            Err("No proxy is set up for Sweden.".to_owned()),
        ),
    );
    assert!(!window.state.is_waiting());
    assert!(words(&window).contains("Could not connect. No proxy is set up for Sweden."));
}

/// Every control that can be pressed is a Tab stop, in the order on screen.
#[test]
fn tab_reaches_every_control_of_the_main_view() {
    for (name, _) in SCENES {
        let mut window = open(name, NORMAL);
        if window.state.page().is_some() {
            continue;
        }
        let elements = window.elements();
        let wanted: Vec<String> = elements
            .iter()
            .filter(|element| element.role == "button" && !element.disabled && !element.inert)
            .filter_map(|element| element.key.clone())
            .collect();
        let mut stops = Vec::new();
        for _ in 0..wanted.len() {
            key(&mut window, Key::Tab);
            stops.extend(focused(&window));
        }
        stops.sort();
        let mut wanted = wanted;
        wanted.sort();
        assert_eq!(stops, wanted, "{name}");
    }
}

#[test]
fn opening_the_network_needs_an_answer_first() {
    let mut window = open("blocked", NORMAL);
    window.click("sign-in");
    assert_eq!(window.state.confirm, Some(Confirm::SignIn));
    assert!(!window.state.is_busy(&Task::SignIn));
    assert!(words(&window).contains("bypass your proxy"));
    assert_eq!(focused(&window).as_deref(), Some("confirm-no"));

    key(&mut window, Key::Escape);
    assert_eq!(window.state.confirm, None);

    window.click("sign-in");
    window.click("confirm-yes");
    assert!(window.state.is_busy(&Task::SignIn));
}

/// The question is about the block on screen. It must not stay for the next state, but it must
/// outlive the retries of the daemon, which come every few seconds.
#[test]
fn only_the_end_of_the_block_withdraws_the_question() {
    let mut window = open("sign-in-question", NORMAL);
    for retry in [
        connecting(Mode::Tunnel, ConnectStage::Blocking),
        blocked(Mode::Tunnel, timeout(), None),
    ] {
        status(&mut window, retry);
        assert_eq!(window.state.confirm, Some(Confirm::SignIn));
    }
    status(&mut window, idle(false));
    assert_eq!(window.state.confirm, None);
}

#[test]
fn the_buttons_of_a_macos_window_cover_nothing() {
    const CONTROLS: f32 = 78.0;
    let mut insets = rune::ChromeInsets::default();
    insets.leading = CONTROLS;
    for (name, first) in [("connected", "logo"), ("settings", "back")] {
        let mut window = open(name, NARROW);
        window.set_chrome_insets(insets);
        window.frame(0.0);
        let [x, ..] = element(&window, first).rect;
        assert!(x >= CONTROLS, "{first} starts at {x}");
    }
    let mut window = open("connected", NARROW);
    window.set_chrome_insets(insets);
    window.frame(0.0);
    let [x, _, width, _] = element(&window, "open-settings").rect;
    assert!(x + width <= NARROW.0, "the gear ends at {}", x + width);
}

/// Windows draws no title bar, so without these two the window could not be closed.
#[test]
fn the_window_buttons_fit_in_the_smallest_header() {
    for (name, before) in [("connected", "open-settings"), ("settings", "title")] {
        let mut window = open(name, NARROW);
        assert!(
            window
                .elements()
                .iter()
                .all(|e| e.key.as_deref() != Some("close"))
        );
        window.update(|state, _| state.draws_window_buttons = true);
        window.frame(0.0);
        let edges = [before, "minimize", "close"].map(|key| {
            let [x, _, width, _] = element(&window, key).rect;
            (x, x + width)
        });
        assert!(
            edges[0].1 <= edges[1].0 && edges[1].1 <= edges[2].0,
            "{edges:?}"
        );
        assert!(edges[2].1 <= NARROW.0, "{edges:?}");
        let [x, _, width, _] = element(&window, "minimize").rect;
        assert!(
            width >= theme().size.control,
            "minimize at {x} is {width} wide"
        );
    }
}

#[test]
fn session_controls_follow_the_current_connection() {
    let mut window = open("connected-sticky", NARROW);
    assert!(window.find("new-ip").is_none());
    window.click("ip-options");
    assert!(window.find("new-ip").is_some());
    key(&mut window, Key::Escape);
    assert!(!window.state.ip_menu);
    window.click("ip-options");
    window.click("open-session");
    assert!(is_checked(&window, "duration-1"));
    window.click("duration-3");
    assert_eq!(window.state.session_minutes.text, "1440");
    window.click("ip-mode-0");
    assert!(!words(&window).contains("Session duration"));
    window.click("ip-mode-1");
    window.update(|s, _| s.session_minutes = rune::TextEdit::new("1441"));
    window.frame(0.);
    assert!(words(&window).contains("Enter 1 to 1440 minutes"));
    status(&mut window, idle(false));
    assert!(words(&window).contains("connection changed"));
}

#[test]
fn ip_options_close_on_a_new_session_or_lost_connection() {
    let mut window = open("connected-sticky", NORMAL);
    window.click("ip-options");
    window.click("new-ip");
    assert!(window.state.is_busy(&Task::Connect));
    assert!(window.find("ip-sheet").is_none());

    let mut window = open("connected-sticky", NORMAL);
    window.click("ip-options");
    status(&mut window, idle(false));
    assert!(!window.state.ip_menu);
    assert!(window.find("ip-options").is_none());
}

#[test]
fn separate_windows_keep_the_launch_controls_in_reach() {
    for size in [NARROW, NORMAL] {
        for scene in [
            "scope",
            "scope-worst",
            "scope-all",
            "scope-many",
            "scope-error",
        ] {
            let mut w = open(scene, size);
            if scene == "scope-all" {
                wait_for_map(&mut w);
                let [x, y, width, height] = element(&w, "window-pin").rect;
                assert_eq!(x + width / 2., size.0 / 2.);
                assert!(y + height <= element(&w, "window-panel").rect[1]);
            }
            let [x, y, width, height] = element(&w, "launch-browser").rect;
            assert!(
                x >= 0. && x + width <= size.0 && y + height <= size.1,
                "{scene}: {x} {y} {width} {height}"
            );
            if !w.state.launches.is_empty() {
                let [_, top, _, h] = element(&w, "open-routes").rect;
                assert!(top + h <= element(&w, "open-pick").rect[1], "{scene}");
            }
        }
    }
}

#[test]
fn launch_selection_stays_put_until_failure_then_allows_retry() {
    let mut w = open("scope-busy", NARROW);
    let initial = w.state.window_browser;
    w.click("chromium");
    w.click("open-pick");
    assert_eq!(w.state.window_browser, initial);
    assert_eq!(w.state.page(), Some(Page::Scope));
    apply(
        &mut w,
        Update::Reply(Task::Launch, Err("Could not start".into())),
    );
    w.click("chromium");
    assert_ne!(w.state.window_browser, initial);
    w.click("launch-browser");
    assert!(w.state.is_busy(&Task::Launch));
}

#[test]
fn losing_a_country_does_not_launch_a_different_route() {
    let mut w = open("scope-worst", NORMAL);
    let mut inventory = w.state.inventory().unwrap().clone();
    inventory
        .countries
        .retain(|entry| entry.country != w.state.launch_country);
    apply(&mut w, Update::Inventory(Ok(inventory)));
    assert_eq!(w.state.window_country(), None);
    w.click("launch-browser");
    assert!(!w.state.is_busy(&Task::Launch));
    apply(&mut w, Update::Inventory(Ok(Inventory::default())));
    w.click("open-routes");
    assert_eq!(w.state.page(), Some(Page::Routes));
}

#[test]
fn route_list_handles_processes_exiting_on_the_next_page() {
    let mut w = open("scope-many", NARROW);
    w.click("open-routes");
    w.click("next-routes");
    assert_eq!(w.state.route_offset, 12);
    w.click("previous-routes");
    assert_eq!(w.state.route_offset, 0);
    w.click("next-routes");
    w.update(|s, _| s.launches.truncate(1));
    w.frame(0.);
    assert!(w.find("next-routes").is_none());
    assert!(
        w.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("Firefox"))
    );
    let mut home = open("home-routes", NARROW);
    assert!(home.find("open-scope").is_some());
    home.update(|s, _| s.launches.clear());
    home.frame(0.);
    assert!(home.find("open-scope").is_none());
}

#[test]
fn picking_a_window_requires_explicit_launch_and_discards_late_replies() {
    let mut w = open("scope-app", NORMAL);
    // Exercise the reply path without grabbing the developer's desktop.
    let picking = |w: &mut Window| {
        w.update(|s, _| {
            s.executable = None;
            s.busy.push(Task::PickWindow);
            s.picking_window = Some(std::sync::Arc::new(()));
        });
        w.frame(0.);
    };
    picking(&mut w);
    key(&mut w, Key::Escape);
    apply(
        &mut w,
        Update::Reply(
            Task::PickWindow,
            Ok(Reply::PickedWindow(Some("/tmp/unwanted".into()))),
        ),
    );
    assert!(w.state.executable.is_none());
    picking(&mut w);
    apply(
        &mut w,
        Update::Reply(
            Task::PickWindow,
            Ok(Reply::PickedWindow(Some("/usr/bin/chromium".into()))),
        ),
    );
    assert_eq!(w.state.page(), Some(Page::Scope));
    assert_eq!(
        w.state.window_browser,
        Some(crate::launch::Browser::Chromium)
    );
    assert!(!w.state.is_busy(&Task::Launch));
    let mut no_browser = open("scope-no-browser", NORMAL);
    assert!(no_browser.find("launch-browser").is_none());
    no_browser.click("other-app");
    assert_eq!(no_browser.state.page(), Some(Page::OtherApp));
}
