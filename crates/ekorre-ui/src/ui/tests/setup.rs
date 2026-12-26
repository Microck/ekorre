//! The macOS app and its own service: adding, updating and removing it.

use super::*;
use crate::setup::{Change, Outcome, Setup};

const INSTALL: Task = Task::Setup(Change::Install);

#[test]
fn closing_the_password_prompt_brings_the_button_back_without_an_error() {
    let mut window = open("set-up", NORMAL);
    assert!(words(&window).contains("background"));
    window.click("main-action");
    window.frame(0.0);
    assert!(window.state.is_busy(&INSTALL));
    assert!(element(&window, "main-action").disabled);
    // The link keeps looking for the service meanwhile.
    apply(&mut window, Update::Offline(Problem::NotRunning));
    assert!(element(&window, "main-action").disabled);

    let cancelled = Ok(Reply::Setup(Outcome::Cancelled));
    apply(&mut window, Update::Reply(INSTALL, cancelled));
    assert!(!element(&window, "main-action").disabled);
    assert!(window.state.notice.is_none());
}

#[test]
fn a_failed_setup_says_why_and_can_be_tried_again() {
    let mut window = open("setting-up", NORMAL);
    let failed = Err("There is no room to set up Ekorre.".to_owned());
    apply(&mut window, Update::Reply(INSTALL, failed));
    assert!(words(&window).contains("Ekorre was not set up. There is no room to set up Ekorre."));
    window.click("main-action");
    assert!(window.state.is_busy(&INSTALL));
    assert!(window.state.notice.is_none());
}

#[test]
fn only_an_older_service_offers_an_update() {
    let mut window = open("mac-update", NORMAL);
    let mut offers = |version: &str, setup| {
        window.update(|state, _| {
            state.setup = setup;
            if let Daemon::Online(snapshot) = &mut state.daemon {
                snapshot.daemon_version = version.to_owned();
            }
        });
        window.frame(0.0);
        window.find("update-service").is_some()
    };
    let mac = Setup::Ready { is_installed: true };
    assert!(offers("0.0.9", mac));
    assert!(!offers("0.0.9", Setup::Elsewhere));
    assert!(!offers(env!("CARGO_PKG_VERSION"), mac));
    // As numbers, because "1000" comes before "9" as text.
    assert!(!offers("1000.0.0", mac));
    assert!(offers("0.0.9", mac));

    window.click("update-service");
    window.frame(0.0);
    assert!(window.state.is_busy(&INSTALL));
    assert!(element(&window, "update-service").disabled);
    // The old service stops first, and that is no news to someone who asked for it.
    apply(&mut window, Update::Offline(Problem::Closed));
    assert!(!words(&window).contains("has stopped"));
}

#[test]
fn removing_the_service_asks_first_and_ends_where_it_began() {
    let mut window = open("service", NORMAL);
    scroll_and_click(&mut window, "remove-service");
    window.frame(0.0);
    let text = words(&window);
    assert!(text.contains("apps will connect directly") && text.contains("passwords stay"));
    window.click("confirm-no");
    assert!(!window.state.is_setting_up());

    window.frame(0.0);
    scroll_and_click(&mut window, "remove-service");
    window.frame(0.0);
    window.click("confirm-yes");
    let removal = Task::Setup(Change::Remove);
    assert!(window.state.is_busy(&removal));
    let done = Ok(Reply::Setup(Outcome::Done));
    apply(&mut window, Update::Reply(removal, done));
    assert_eq!(window.state.page(), None);
    let farewell = "You can move Ekorre to the Trash now.";
    assert!(words(&window).contains(farewell));
    // The link looks for the service again and again.
    apply(&mut window, Update::Offline(Problem::NotRunning));
    assert!(words(&window).contains(farewell));
}

#[test]
fn good_news_goes_with_the_service() {
    let mut window = open("setting-up", NORMAL);
    apply(
        &mut window,
        Update::Reply(INSTALL, Ok(Reply::Setup(Outcome::Done))),
    );
    window.update(|state, _| scenes::online(state, idle(false)));
    window.frame(0.0);
    assert!(words(&window).contains("Ekorre is set up."));
    apply(&mut window, Update::Offline(Problem::Closed));
    assert!(!words(&window).contains("Ekorre is set up."));
}

/// Packages and installers do it there.
#[test]
fn nothing_about_the_setup_shows_elsewhere() {
    for name in ["offline", "settings", "settings-offline"] {
        let window = open(name, NORMAL);
        assert!(window.find("open-service").is_none(), "{name}");
        assert!(!words(&window).contains("Set up Ekorre"), "{name}");
    }
}
