//! The settings and the pages below them.

use super::*;

#[test]
fn the_data_cap_opens_its_form_and_comes_back() {
    let mut window = open("blocked-cap", NORMAL);
    window.click("main-action");
    assert_eq!(window.state.page(), Some(Page::Data));
    assert!(window.find("cap").is_some());
    key(&mut window, Key::Escape);
    assert_eq!(window.state.page(), None);
    assert_eq!(focused(&window).as_deref(), Some("main-action"));
}

#[test]
fn a_switch_moves_only_when_the_daemon_has_saved_it() {
    let mut window = open("settings", NORMAL);
    let is_on = |window: &Window| {
        let online = window.state.online().unwrap();
        online.settings.as_ref().unwrap().block_when_disconnected
    };
    scroll_and_click(&mut window, "block-idle");
    assert!(window.state.is_busy(&Task::SaveSettings));
    assert!(!is_on(&window));

    let mut settings = window.state.online().unwrap().settings.clone().unwrap();
    settings.block_when_disconnected = true;
    // What the user is typing survives a change of something else.
    window.update(|state, _| state.settings.cap = TextEdit::new("7.5"));
    apply(
        &mut window,
        Update::Event(Event::SettingsChanged { settings }),
    );
    assert!(is_on(&window));
    assert_eq!(window.state.settings.cap.text, "7.5");
}

/// Nothing else on this page changes when the cap is saved.
#[test]
fn saving_the_cap_says_so() {
    let mut window = open("data", NORMAL);
    window.click("save-cap");
    assert!(window.state.is_busy(&Task::SaveSettings));
    apply(
        &mut window,
        Update::Reply(Task::SaveSettings, Ok(Reply::Done)),
    );
    assert!(words(&window).contains("Saved."));
}

#[test]
fn failover_can_be_turned_off() {
    let mut window = open("settings", NORMAL);
    assert!(is_checked(&window, "failover"));
    scroll_and_click(&mut window, "failover");
    assert!(window.state.is_busy(&Task::SaveSettings));
    let settings = Settings {
        failover: false,
        ..Settings::default()
    };
    apply(
        &mut window,
        Update::Event(Event::SettingsChanged { settings }),
    );
    assert!(!is_checked(&window, "failover"));
}

#[test]
fn connecting_at_the_start_names_its_country_and_can_change_it() {
    let mut window = open("settings", NORMAL);
    assert!(!is_checked(&window, "auto-connect"));
    assert!(window.find("open-pick").is_none());
    scroll_and_click(&mut window, "auto-connect");
    assert!(window.state.is_busy(&Task::SaveSettings));

    let mut window = open("settings-auto-connect", NORMAL);
    assert!(is_checked(&window, "auto-connect"));
    scroll_and_click(&mut window, "open-pick");
    assert_eq!(window.state.page(), Some(Page::Pick(Pick::AutoConnect)));
    assert!(is_checked(&window, "pick-SE"));
    // Nothing could connect to a country without a proxy.
    assert!(window.find("pick-JP").is_some() && window.find("pick-FR").is_none());

    scroll_and_click(&mut window, "pick-JP");
    assert!(window.state.is_busy(&Task::SaveSettings));
    let failed = Err("The configuration could not be saved.".to_owned());
    apply(&mut window, Update::Reply(Task::SaveSettings, failed));
    assert_eq!(window.state.page(), Some(Page::Pick(Pick::AutoConnect)));

    scroll_and_click(&mut window, "pick-JP");
    let saved = Ok(Reply::Done);
    apply(&mut window, Update::Reply(Task::SaveSettings, saved));
    assert_eq!(window.state.page(), Some(Page::Settings));
}

#[test]
fn connecting_at_the_start_needs_a_proxy() {
    let mut window = open("empty", NORMAL);
    window.click("open-settings");
    let switch = element(&window, "auto-connect");
    assert!(switch.disabled);
    assert!(words(&window).contains("Add a proxy first."));
}

/// The text must not promise a block that the mode cannot give.
#[test]
fn connecting_at_the_start_promises_a_block_only_with_a_firewall() {
    const BLOCKS: &str = "Internet traffic is blocked until connected.";
    let mut window = open("settings-auto-connect", NORMAL);
    let is_promised = |window: &Window| words(window).contains(BLOCKS);
    assert_eq!(is_promised(&window), !cfg!(target_os = "macos"));
    let settings = Settings {
        mode: Mode::SystemProxy,
        ..Settings::default()
    };
    apply(
        &mut window,
        Update::Event(Event::SettingsChanged { settings }),
    );
    assert!(!is_promised(&window));
}

#[test]
fn blocking_while_idle_needs_a_firewall() {
    let mut window = open("settings", NORMAL);
    let settings = Settings {
        mode: Mode::SystemProxy,
        ..Settings::default()
    };
    apply(
        &mut window,
        Update::Event(Event::SettingsChanged { settings }),
    );
    assert!(element(&window, "block-idle").disabled);
    assert!(words(&window).contains("System proxy mode cannot block traffic."));
}

#[test]
fn a_bad_cap_is_refused_beside_the_field() {
    let mut window = open("data", NORMAL);
    window.update(|state, _| {
        state.settings.cap = TextEdit::new("lots");
        state.save_cap();
    });
    window.frame(0.0);
    assert!(words(&window).contains("Enter a number above 0, such as 5 or 1.5."));
    assert!(!window.state.is_busy(&Task::SaveSettings));

    window.update(|state, _| {
        state.settings.cap = TextEdit::new("");
        state.save_cap();
    });
    assert!(window.state.settings.error.is_none());
    assert!(window.state.is_busy(&Task::SaveSettings));
}

#[test]
fn the_window_stays_useful_when_the_configuration_cannot_be_read() {
    let gone = "The Ekorre service cannot read its configuration";
    // The forms are open while it happens.
    for name in ["settings", "data", "exit-check"] {
        let mut window = open(name, NORMAL);
        window.update(|state, _| {
            if let Daemon::Online(snapshot) = &mut state.daemon {
                snapshot.settings = None;
            }
        });
        window.frame(0.0);
        assert!(words(&window).contains(gone), "{name}");
    }

    let mut window = open("settings-offline", NORMAL);
    assert!(window.find("open-data").is_none());
    window.click("open-about");
    window.frame(0.0);
    assert!(words(&window).contains("IP Geolocation by DB-IP"));
}

#[test]
fn every_page_of_the_settings_opens_and_returns_the_focus() {
    let mut window = open("settings", NORMAL);
    for (row, page) in [
        ("open-data", Page::Data),
        ("open-exit-check", Page::ExitCheck),
        ("open-browser", Page::Browser),
        ("open-configuration", Page::Configuration),
        ("open-about", Page::About),
    ] {
        scroll_and_click(&mut window, row);
        assert_eq!(window.state.page(), Some(page));
        window.frame(0.0);
        key(&mut window, Key::Escape);
        assert_eq!(window.state.page(), Some(Page::Settings));
        assert_eq!(focused(&window).as_deref(), Some(row));
    }
}

#[test]
fn updates_are_looked_for_once_a_day_and_never_during_a_block() {
    let mut window = open("disconnected", NORMAL);
    let is_checking = |window: &Window| window.state.is_busy(&Task::CheckForUpdate);
    status(&mut window, idle(true));
    status(&mut window, blocked(Mode::Tunnel, timeout(), None));
    assert!(!is_checking(&window));
    // It needs no proxy.
    status(&mut window, idle(false));
    assert!(is_checking(&window));

    // A failure waits for the next day too, and disturbs nobody.
    let reply = Err("GitHub gave no answer through your proxy.".to_owned());
    apply(&mut window, Update::Reply(Task::CheckForUpdate, reply));
    let now = window.state.now;
    status(&mut window, connected(now, Mode::Tunnel));
    assert!(!is_checking(&window));
    assert_eq!(window.state.notice, None);
}

/// Disconnected, the service can be silent for days.
#[test]
fn a_check_that_is_due_needs_no_news_from_the_service() {
    let mut window = open("disconnected", NORMAL);
    window.update(|state, _| state.pass_time());
    assert!(window.state.is_busy(&Task::CheckForUpdate));
    let reply = Ok(Reply::LatestRelease(env!("CARGO_PKG_VERSION").to_owned()));
    apply(&mut window, Update::Reply(Task::CheckForUpdate, reply));
    window.update(|state, _| state.pass_time());
    assert!(!window.state.is_busy(&Task::CheckForUpdate));
}

#[test]
fn update_checks_can_be_turned_off_and_started_by_hand() {
    let mut window = open("disconnected", NORMAL);
    window.click("open-settings");
    scroll_and_click(&mut window, "open-about");
    window.frame(0.0);
    assert!(is_checked(&window, "check-updates"));
    status(&mut window, idle(true));
    assert!(element(&window, "check-for-update").disabled);
    assert!(words(&window).contains("Ekorre is blocking your traffic"));

    scroll_and_click(&mut window, "check-updates");
    status(&mut window, idle(false));
    assert!(!is_checked(&window, "check-updates"));
    assert!(!window.state.is_busy(&Task::CheckForUpdate));

    scroll_and_click(&mut window, "check-for-update");
    assert!(window.state.is_busy(&Task::CheckForUpdate));

    // Finishing the check and toggling automatic checks must not bypass the 24h cooldown.
    let reply = Ok(Reply::LatestRelease(env!("CARGO_PKG_VERSION").to_owned()));
    apply(&mut window, Update::Reply(Task::CheckForUpdate, reply));
    window.update(|state, _| state.toggle_update_checks());
    assert!(!window.state.is_busy(&Task::CheckForUpdate));
}

#[test]
fn only_a_newer_release_is_offered() {
    let mut window = open("update-failed", NORMAL);
    assert!(words(&window).contains("Could not check for updates. GitHub gave no answer"));
    let mut found = |latest: &str| {
        let reply = Ok(Reply::LatestRelease(latest.to_owned()));
        apply(&mut window, Update::Reply(Task::CheckForUpdate, reply));
        window.state.updates.found.clone()
    };
    assert_eq!(found("0.0.99"), Found::Newest);
    assert_eq!(found(env!("CARGO_PKG_VERSION")), Found::Newest);
    assert_eq!(
        found(&format!("{}.0", env!("CARGO_PKG_VERSION"))),
        Found::Newest
    );
    let newer = Found::Newer("9.10.2".to_owned());
    assert_eq!(found("9.10.2"), newer);
    assert!(words(&window).contains("Ekorre 9.10.2 is available."));

    // The release is still there when the next check fails.
    let reply = Err("The connection changed. Try again.".to_owned());
    apply(&mut window, Update::Reply(Task::CheckForUpdate, reply));
    assert_eq!(window.state.updates.found, newer);
    key(&mut window, Key::Escape);
    assert!(words(&window).contains("9.10.2 available"));
}

#[test]
fn one_press_installs_an_update_and_starts_the_new_version() {
    let mut window = open("update-available", NORMAL);
    scroll_and_click(&mut window, "install-update");
    assert!(window.state.is_busy(&Task::InstallUpdate));
    window.frame(0.0);
    assert!(element(&window, "install-update").disabled);
    assert!(words(&window).contains("Downloading Ekorre 9.10.2."));

    // The service stops, and nobody has to find it.
    apply(&mut window, Update::Offline(Problem::NotRunning));
    window.update(|state, _| state.pages.clear());
    window.frame(0.0);
    assert!(words(&window).contains("Updating Ekorre"));
    assert!(window.take_shell_request().is_none());

    let mut newer = open("disconnected", NORMAL).state.online().unwrap().clone();
    newer.daemon_version = "9.10.2".to_owned();
    apply(&mut window, Update::Online(Box::new(newer)));
    assert!(matches!(
        window.take_shell_request(),
        Some(rune::Shell::Relaunch)
    ));
}

#[test]
fn an_update_that_fails_says_so_and_can_be_tried_again() {
    let mut window = open("update-available", NORMAL);
    scroll_and_click(&mut window, "install-update");
    let reply = Err("The download was damaged. Try again.".to_owned());
    apply(&mut window, Update::Reply(Task::InstallUpdate, reply));
    window.frame(0.0);
    assert!(words(&window).contains("Ekorre was not updated. The download was damaged."));

    // The installer ended, and the service still runs.
    scroll_and_click(&mut window, "install-update");
    apply(
        &mut window,
        Update::Reply(Task::InstallUpdate, Ok(Reply::Done)),
    );
    let reason = "The installer said: no room.".to_owned();
    apply(&mut window, Update::Event(Event::UpdateFailed { reason }));
    window.frame(0.0);
    assert!(words(&window).contains("Ekorre was not updated. The installer said: no room."));

    // The installer put the version from before back.
    scroll_and_click(&mut window, "install-update");
    let same = window.state.online().unwrap().clone();
    apply(
        &mut window,
        Update::Reply(Task::InstallUpdate, Ok(Reply::Done)),
    );
    apply(&mut window, Update::Offline(Problem::NotRunning));
    apply(&mut window, Update::Online(Box::new(same)));
    let notice = window.state.notice.clone().unwrap();
    assert!(notice.is_error && notice.text.contains("The version from before"));
    assert!(window.take_shell_request().is_none());
    assert!(!window.state.updates.installing);
}

/// Scoop and others look after their own files.
#[test]
fn a_copy_that_cannot_update_itself_links_to_the_release() {
    let window = open("update-by-hand", NORMAL);
    assert!(!element(&window, "download-update").disabled);
    assert!(!words(&window).contains("Update\n"));
}

/// The next check can be a day away.
#[test]
fn a_restart_remembers_a_newer_release_until_it_is_installed() {
    let found = |latest: &str| {
        let mut prefs = rune::prefs::Prefs::memory();
        prefs.set("latest_release", latest).unwrap();
        State::new(Service::detached(), &prefs, std::sync::Arc::new(|| {}))
            .updates
            .found
    };
    assert_eq!(found("9.10.2"), Found::Newer("9.10.2".to_owned()));
    assert_eq!(found(env!("CARGO_PKG_VERSION")), Found::Unknown);
}
