//! The Ekorre window and tray: an unprivileged client of the daemon. Closing the window leaves the
//! tray, and quitting leaves the connection as it is.

// Without this, Windows opens a console beside the window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod account;
mod banner;
mod flags;
mod import;
mod launch;
mod map;
mod model;
#[cfg(any(test, debug_assertions))]
mod scenes;
mod service;
mod setup;
mod status;
mod theme;
mod tray;
mod ui;
mod window_picker;

use std::{sync::Arc, thread, time::Duration};

use ekorre_core::ipc::IpcAddress;
use rune::{App, AppHandle, AppSpec, TrayEvent, prefs::Prefs};

use crate::{
    model::State,
    service::Service,
    setup::Setup,
    theme::{FONTS, theme},
    tray::{OPEN, QUIT, TrayLink},
};

const APP_ID: &str = "dev.micr.ekorre";
const WINDOW: (f32, f32) = (340.0, 600.0);
/// Its width is also the one at which WCAG 1.4.10 asks for no sideways scrolling.
const SMALLEST_WINDOW: (f32, f32) = (320.0, 480.0);

/// Opens the real window, draws it for this long and quits. It proves that a build can start on a
/// machine without a GPU.
const SMOKE_TEST: &str = "--smoke-test";
const SMOKE_TIME: Duration = Duration::from_secs(2);
/// Between looks at whether the daily check for an update is due.
const UPDATE_LOOK_EVERY: Duration = Duration::from_secs(60 * 60);

fn main() {
    let is_smoke_test = std::env::args().any(|argument| argument == SMOKE_TEST);
    // A second start only brings the first window forward.
    if !is_smoke_test && !rune::is_headless() && !rune::single_instance(APP_ID) {
        return;
    }

    let app = App::new(spec()).keep_running();
    // The header is the title bar. macOS keeps its own buttons, in the middle of the header. The three
    // of Windows are wider than the room beside the gear, so there the header draws two.
    #[cfg(any(target_os = "macos", windows))]
    let app = app.titlebar(rune::Titlebar::new(theme().size.header).controls(!cfg!(windows)));
    // The number that `build.rs` gives the icon.
    #[cfg(windows)]
    rune::set_app_icon_resource(1);
    let handle = app.handle();
    let waker = handle.clone();
    let app = app.init(move || {
        // Headless runs draw scenes, and smoke tests run on build machines. Neither may touch the
        // user's preferences.
        let prefs = if is_smoke_test || rune::is_headless() {
            Prefs::memory()
        } else {
            Prefs::open(APP_ID)
        };
        let mut state = State::new(Service::detached(), &prefs, Arc::new(move || waker.wake()));
        state.maps.waits = rune::is_headless();
        state.flags.waits = rune::is_headless();
        state.draws_window_buttons = cfg!(windows);
        // Scenes say themselves what they show, and nothing may ask for a password in a smoke test.
        if !is_smoke_test && !rune::is_headless() {
            state.setup = Setup::of_this_program();
            state.browsers = launch::Browser::installed();
            state.can_pick_window = window_picker::supported();
        }
        state
    });
    // The first frame does not wait for the daemon or the tray. Rune calls this again for every new
    // window, but there is only one link and one icon.
    let mut start = Some(move || {
        connect(&handle);
        if is_smoke_test {
            println!("ekorre-ui: the first frame is ready");
            thread::spawn(move || {
                thread::sleep(SMOKE_TIME);
                handle.quit();
            });
        } else {
            add_tray(&handle);
            thread::spawn(move || {
                loop {
                    thread::sleep(UPDATE_LOOK_EVERY);
                    handle.update(|state, _| state.pass_time());
                }
            });
        }
    });
    app.on_ready(move |_| {
        if let Some(start) = start.take() {
            start();
        }
    })
    .run();
    // `run` can end the process, so nothing may follow it.
}

/// Quits and starts the program that is now in the place of this one.
fn restart(tx: &mut rune::Tx) {
    // The package of Linux replaced the file, and the system then calls this program's own path
    // "... (deleted)". Rune takes that path as it is, so it would start nothing.
    #[cfg(target_os = "linux")]
    if let Ok(program) = std::env::current_exe()
        && let Some(path) = program
            .to_str()
            .and_then(|path| path.strip_suffix(" (deleted)"))
    {
        // The new program waits for this one to end, as after `Tx::relaunch`.
        let started = std::process::Command::new(path)
            .env("RUNE_RELAUNCH_AFTER", std::process::id().to_string())
            .spawn();
        if started.is_ok() {
            tx.quit();
        }
        return;
    }
    tx.relaunch();
}

fn spec() -> AppSpec<State> {
    AppSpec {
        min_size: Some(SMALLEST_WINDOW),
        #[cfg(any(test, debug_assertions))]
        scenes: scenes::all(),
        // The bundled fonts come first in both lists. The rest is for scripts that they lack.
        fonts: FONTS,
        families: (&theme().sans, &theme().monospace),
        poll: Some(model::poll),
        ..AppSpec::new("Ekorre", WINDOW, State::detached, ui::view)
    }
}

fn connect(handle: &AppHandle<State>) {
    let to_window = handle.clone();
    let service = Service::start(
        IpcAddress::system(),
        Arc::new(move |update| to_window.update(move |state, tx| state.apply(update, tx))),
    );
    handle.update(move |state, _| state.service = service);
}

fn add_tray(handle: &AppHandle<State>) {
    let window = handle.clone();
    let on_event = move |event| match event {
        TrayEvent::Activate { token: Some(token) } => window.activate(token),
        TrayEvent::Activate { token: None } => window.open(),
        TrayEvent::Menu(id) => match id.as_str() {
            OPEN => window.open(),
            QUIT => window.update(|state, tx| {
                state.service.stop_launches();
                tx.quit();
            }),
            _ => window.update(move |state, tx| state.pick_from_tray(&id, tx)),
        },
        TrayEvent::HostChanged(shown) => {
            window.update(move |state, _| state.tray_shown = Some(shown));
        }
        _ => {}
    };
    // The view of a fresh state. The first update from the daemon brings it up to date.
    let view = tray::view(&State::detached());
    let tray = TrayLink::new(APP_ID, view, on_event);
    handle.update(move |state, _| {
        match tray {
            Ok(tray) => state.tray = Some(tray),
            // The window works without it, and the settings say that there is no icon.
            Err(_) => state.tray_shown = Some(false),
        }
        state.refresh_tray();
    });
}
