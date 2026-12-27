//! The tray icon and its menu. Both follow the same banner as the window, so they can never
//! disagree about protection.

use ekorre_core::{CountryCode, Protection};
use rune::{Tray, TrayError, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx};

use crate::{
    banner::{Action, Banner},
    model::State,
    theme::TrayMark,
};

pub const OPEN: &str = "open";
pub const QUIT: &str = "quit";
const UPDATE: &str = "update";
const MAIN_ACTION: &str = "main-action";
const COUNTRY: &str = "country-";

#[derive(Clone, Debug, PartialEq)]
pub struct TrayView {
    pub mark: TrayMark,
    pub tooltip: String,
    pub menu: Vec<TrayItem>,
}

pub fn view(state: &State) -> TrayView {
    let banner = state.banner();
    let status = status_line(&banner);
    let mut menu = vec![
        TrayItem::action("status", status.clone()).enabled(false),
        TrayItem::Separator,
    ];
    if let Some(action) = banner.quick {
        let label = match action {
            Action::Connect(country) => format!("Connect to {}", country.name()),
            other => other.label().to_owned(),
        };
        let is_enabled = banner.main_enabled && !state.is_waiting();
        menu.push(TrayItem::action(MAIN_ACTION, label).enabled(is_enabled));
    }
    if state.online().is_some() && !state.recent.is_empty() {
        let connected = banner.connection.as_ref().and(banner.country);
        let recent = state.recent.iter().map(|country| {
            TrayItem::check(
                format!("{COUNTRY}{country}"),
                country.name(),
                connected == Some(*country),
            )
        });
        menu.push(TrayItem::submenu("Recent countries", recent));
    }
    menu.push(TrayItem::Separator);
    if let Some(version) = state.newer_release() {
        let label = if state.updates.installing {
            "Updating Ekorre".to_owned()
        } else if state.can_install_update() {
            format!("Update to Ekorre {version}")
        } else {
            format!("Download Ekorre {version}")
        };
        let is_enabled = !state.updates.installing;
        menu.push(TrayItem::action(UPDATE, label).enabled(is_enabled));
    }
    menu.extend([
        TrayItem::action(OPEN, "Open Ekorre"),
        TrayItem::action(QUIT, quit_label(state)),
    ]);
    TrayView {
        mark: banner.tray,
        tooltip: format!("Ekorre: {status}"),
        menu,
    }
}

/// "Connected, Sweden". The country is the one that the window shows, but only while Ekorre has one.
fn status_line(banner: &Banner) -> String {
    match banner.country.and(banner.place) {
        Some(country) => format!("{}, {}", banner.title, country.name()),
        None => banner.title.clone(),
    }
}

/// Closing the program leaves the daemon tunnel intact, but ends any open separate windows.
fn quit_label(state: &State) -> &'static str {
    let has_windows = !state.launches.is_empty();
    match state.online().map(|online| online.status.protection) {
        Some(Protection::FullDevice | Protection::ProxyAwareAppsOnly) if has_windows => {
            "Quit, stay connected, and end separate windows"
        }
        Some(Protection::FullDevice | Protection::ProxyAwareAppsOnly) => "Quit and stay connected",
        Some(Protection::Blocking) if has_windows => {
            "Quit, keep blocking, and end separate windows"
        }
        Some(Protection::Blocking) => "Quit and keep blocking",
        Some(Protection::None) | None if has_windows => "Quit and end separate windows",
        Some(Protection::None) | None => "Quit",
    }
}

impl State {
    /// Everything in the menu except [`OPEN`] and [`QUIT`], which need no state.
    pub fn pick_from_tray(&mut self, id: &str, tx: &mut Tx) {
        if id == MAIN_ACTION {
            // The menu can be older than the state, so take the action that is right now.
            if let Some(action) = self.banner().quick {
                self.act(action, tx);
            }
        } else if id == UPDATE {
            if self.can_install_update() {
                self.install_update();
            } else {
                self.open_release(tx);
            }
        } else if let Some(country) = id
            .strip_prefix(COUNTRY)
            .and_then(|code| code.parse::<CountryCode>().ok())
        {
            self.connect(country, tx);
        }
        self.refresh_tray();
    }
}

/// The live icon, and what it shows now.
pub struct TrayLink {
    tray: Tray,
    shown: TrayView,
}

impl TrayLink {
    /// Call it on the main thread. macOS needs that.
    pub fn new(
        id: &str,
        view: TrayView,
        on_event: impl Fn(TrayEvent) + Send + Sync + 'static,
    ) -> Result<Self, TrayError> {
        let icon = TrayIcon::from_png(view.mark.png())?;
        let spec = TraySpec::new(id, "Ekorre", icon)
            .menu(view.menu.clone())
            .tooltip(view.tooltip.clone());
        Ok(Self {
            tray: Tray::new(spec, on_event)?,
            shown: view,
        })
    }

    /// Sends only what changed, because each part is a message to the desktop.
    pub fn show(&mut self, view: TrayView) {
        if view.mark != self.shown.mark {
            // The four files are checked by a test, so this cannot fail on their content.
            if let Ok(icon) = TrayIcon::from_png(view.mark.png()) {
                let _ = self.tray.set_icon(icon);
            }
        }
        if view.tooltip != self.shown.tooltip {
            self.tray.set_tooltip(view.tooltip.clone());
        }
        if view.menu != self.shown.menu {
            self.tray.set_menu(view.menu.clone());
        }
        self.shown = view;
    }
}
