//! The list of countries, and the ones used before.

use super::*;

#[test]
fn a_press_on_a_country_connects_and_shows_the_progress() {
    let mut window = open("countries", NORMAL);
    window.click("country-JP");
    assert_eq!(window.state.page(), None);
    assert_eq!(window.state.target(), Some(country("JP")));
    assert!(window.state.is_busy(&Task::Connect));
}

#[test]
fn countries_can_be_searched() {
    let mut window = open("countries", NORMAL);
    let text = words(&window);
    let place = |word: &str| text.find(word).unwrap_or_else(|| panic!("no {word}"));
    assert!(place("Recent") < place("All countries"));
    // Sweden and Japan were used before, and the others are only in the whole list.
    assert_eq!(text.matches("Sweden").count(), 2);
    assert!(place("All countries") < place("Germany"));
    assert!(place("Germany") < place("Netherlands"));
    assert!(place("Netherlands") < place("No country"));

    window.click("search");
    type_text(&mut window, "jap");
    let text = words(&window);
    assert_eq!(text.matches("Japan").count(), 1);
    assert!(
        !text.contains("Sweden") && !text.contains("Recent"),
        "{text}"
    );
    type_text(&mut window, "x");
    assert!(words(&window).contains("No countries match \"japx\"."));
}

/// The mark has no words, so the description of the row must have them.
#[test]
fn each_country_says_what_the_checks_saw() {
    let window = open("countries", NORMAL);
    let tree = window.accessibility_json().to_string();
    for expected in [
        "1 proxy, not checked",
        "1 proxy, exit check saw Belgium",
        "2 proxies, exit check matched this country",
    ] {
        assert!(tree.contains(expected), "{expected} is not in:\n{tree}");
    }
}

#[test]
fn a_country_opens_to_show_its_proxies() {
    let mut window = open("countries", NORMAL);
    assert!(!words(&window).contains("203.0.113.7:8080"));
    assert!(has_state(&window, "country-SE-proxies", "collapsed"));
    scroll_and_click(&mut window, "country-SE-proxies");
    window.frame(0.0);
    assert!(has_state(&window, "country-SE-proxies", "expanded"));
    // The same country under "Recent" stays closed.
    assert!(has_state(&window, "recent-SE-proxies", "collapsed"));
    let text = words(&window);
    assert!(text.contains("HTTP, checked 5 min ago"), "{text}");
    // The account has no check of its own for Sweden.
    assert!(text.contains("SOCKS5, not checked"), "{text}");

    scroll_and_click(&mut window, "country-NL-proxies");
    window.frame(0.0);
    let text = words(&window);
    assert!(
        text.contains("GeoIP databases can lag behind residential IPs."),
        "{text}"
    );
    assert!(text.contains("HTTP, check saw Belgium"), "{text}");

    // Opening one connects to nothing. A press on a proxy opens its page.
    assert!(!window.state.is_busy(&Task::Connect));
    let row = format!("country-SE-{}", id(1).short());
    scroll_and_click(&mut window, &row);
    assert_eq!(window.state.page(), Some(Page::Proxy(id(1))));
}

#[test]
fn recent_countries_keep_the_last_five_that_worked() {
    let mut window = open("disconnected", NORMAL);
    window.update(|state, _| state.recent.clear());
    for code in ["SE", "DE", "JP", "NL", "FR", "ES", "SE"] {
        let mut state = connected(window.state.now, Mode::Tunnel);
        if let TunnelState::Connected { country, .. } = &mut state {
            *country = scenes::country(code);
        }
        status(&mut window, state);
    }
    let codes: Vec<String> = window.state.recent.iter().map(|c| c.to_string()).collect();
    assert_eq!(codes, ["SE", "ES", "FR", "NL", "JP"]);
}

#[test]
fn lease_ended_before_launched_leaves_no_ghost_window_and_select_program_finds_browsers() {
    let mut window = open("disconnected", NORMAL);
    let lease = uuid::Uuid::new_v4();
    apply(&mut window, Update::Event(Event::LeaseEnded { lease }));
    apply(
        &mut window,
        Update::Reply(
            Task::Launch,
            Ok(Reply::Launched(lease, country("SE"), "Firefox".into())),
        ),
    );
    assert!(window.state.launches.is_empty());

    window.update(|state, _| {
        state.browsers = vec![
            crate::launch::Browser::Chrome,
            crate::launch::Browser::Edge,
            crate::launch::Browser::Chromium,
            crate::launch::Browser::Firefox,
        ];
    });
    for (path, expected) in [
        (
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            crate::launch::Browser::Chrome,
        ),
        (
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            crate::launch::Browser::Edge,
        ),
        (
            "/usr/lib/firefox/firefox-bin",
            crate::launch::Browser::Firefox,
        ),
        (
            "/usr/lib/chromium/chromium-bin",
            crate::launch::Browser::Chromium,
        ),
    ] {
        window.update(|state, tx| {
            state.window_browser = None;
            state.select_program(std::path::PathBuf::from(path), tx);
        });
        assert_eq!(window.state.window_browser, Some(expected), "{path}");
    }
}

#[test]
fn last_check_does_not_reuse_another_country_probe_on_proxies_page() {
    let window = open("countries", NORMAL);
    let source = ekorre_core::SourceView {
        id: id(99),
        label: "Decodo residential".into(),
        scheme: ekorre_core::Scheme::Socks5,
        username: Some("alice".into()),
        countries: vec![country("SE")],
        country_override: None,
        is_account: true,
        documented_ports: Vec::new(),
        last_probe: Some(ekorre_core::ProbeReport {
            source: id(99),
            country: Some(country("DE")),
            tcp: ekorre_core::Check::Works,
            remote_dns: ekorre_core::Check::Works,
            udp: ekorre_core::Check::Works,
            ports: Vec::new(),
            exit: None,
            checked_at: window.state.now,
        }),
    };
    let health = crate::ui::countries::Health::of_source(&source, None);
    assert_eq!(health, crate::ui::countries::Health::Unchecked);
    assert_eq!(
        crate::ui::countries::last_check(&window.state, &source, None, health),
        "not checked"
    );
}
