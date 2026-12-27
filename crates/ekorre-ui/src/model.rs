//! The state behind the window, and everything that changes it.
//!
//! The daemon owns the truth. This side keeps the last thing it said, the forms that the user is
//! filling in, and the preferences that only the window needs.

use std::{
    collections::{BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use ekorre_core::{
    CheckUrlError, ConfigError, ConfigExport, CountryCode, ImportError, ImportOutcome, Settings,
    SourceId, SourceView, TunnelState, UnixMillis,
    ipc::{Client, ClientError, Event},
    sentence,
};
use rune::{
    Image, ImageCache, LiveRegion, TextEdit, Tx, Waker,
    prefs::{Prefs, PrefsError},
};

use crate::{
    account::AccountForm,
    banner::{Action, Banner, Problem, SIGN_IN_MINUTES, deadline},
    flags::Flags,
    import::{ImportForm, proxies},
    launch::Browser,
    map::Maps,
    service::{BrowserCommand, Inventory, Reply, Service, Snapshot, Task, Update, spawn},
    setup::{Change, Outcome, Setup},
    status::{format_decimal_bytes, format_thousandths, parse_decimal_bytes, parse_thousandths},
    theme::{Logo, Look, MASK},
    tray::TrayLink,
};

const RECENT_COUNTRIES: usize = 5;
/// The points that the squirrel gets on the page about Ekorre.
pub const LOGO_SIZE: f32 = 96.0;
/// The points that the head is drawn at. The header and the pin show it a little smaller.
const HEAD_SIZE: f32 = 48.0;
/// Three times its size stays sharp on every common display scale.
const LOGO_SCALE: f32 = 3.0;

/// The keys of the preferences. They stay on this side, because the daemon has no use for them.
const RECENT: &str = "recent_countries";
const PRICE: &str = "price_per_gb_thousandths";
const CHECK_UPDATES: &str = "check_updates";
const LAST_UPDATE_CHECK: &str = "last_update_check";
const LATEST_RELEASE: &str = "latest_release";

/// The page of one release follows, such as "0.1.2".
const RELEASE_PAGE: &str = "https://github.com/Microck/ekorre/releases/tag/v";
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
/// After this long without a service, the window says so. The update can still end well.
const INSTALL_LIMIT: Duration = Duration::from_secs(5 * 60);

pub enum Daemon {
    Starting,
    Offline(Problem),
    Online(Box<Snapshot>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Session(SourceId, CountryCode),
    Countries,
    Proxies,
    Proxy(SourceId),
    Paste,
    Account,
    Pick(Pick),
    Settings,
    // The pages below open from the settings.
    Data,
    ExitCheck,
    Browser,
    Configuration,
    Service,
    Scope,
    Routes,
    OtherApp,
    About,
}

/// The two lists of countries. A country can be in both, and opens in each on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CountryList {
    Recent,
    All,
}

/// What a choice in the country picker applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Scope,
    /// The country of one static proxy.
    Proxy(SourceId),
    /// The country of every proxy in the pasted list.
    Paste,
    /// The countries of the account form. More than one can be on.
    Account,
    /// The country to connect to when the computer starts.
    AutoConnect,
}

/// A question that must be answered before something happens that is hard to undo.
#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    SignIn,
    Remove(SourceId),
    ReplaceConfig(Box<ConfigExport>),
    RemoveService,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub text: String,
    pub is_error: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Mb,
    Gb,
}

impl Unit {
    fn bytes(self) -> u64 {
        match self {
            Self::Mb => 1_000_000,
            Self::Gb => 1_000_000_000,
        }
    }

    fn exp(self) -> u32 {
        match self {
            Self::Mb => 6,
            Self::Gb => 9,
        }
    }
}

/// The settings that are typed. The switches need no form, because they save at once.
pub struct SettingsForm {
    pub cap: TextEdit,
    pub unit: Unit,
    pub price: TextEdit,
    pub exit_check: TextEdit,
    pub error: Option<(Field, String)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Cap,
    Price,
    ExitCheck,
}

/// What is known about newer releases. The user decides when one gets installed.
pub struct Updates {
    /// Whether to look once a day.
    pub is_automatic: bool,
    /// When the last check began, so that failures do not repeat all day either.
    last_check: Option<UnixMillis>,
    /// Monotonic timestamp of the last check in this session, preventing wall-clock or stale-now bypasses.
    last_check_mono: Option<Instant>,
    pub found: Found,
    /// Whether the user started an update. This window then waits for the newer service and starts again.
    pub installing: bool,
    /// Since when the service has been gone. The download before that may take long.
    gone_since: Option<UnixMillis>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// No newer release is known, and no check has ended since the program started.
    Unknown,
    Newest,
    /// The version of a newer release.
    Newer(String),
    /// Why the last check failed.
    Failed(String),
}

/// Something just happened that the squirrel answers with one short move. It lasts until the next
/// change or page, so that coming back to the main view does not play it again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cue {
    MaskOn,
    MaskOff,
    Blocked,
}

/// Which way the user went to the page on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Travel {
    In,
    Out,
}

pub struct State {
    pub browsers: Vec<Browser>,
    pub can_pick_window: bool,
    pub window_browser: Option<Browser>,
    pub route_offset: usize,
    pub launch_country: Option<CountryCode>,
    pub executable: Option<PathBuf>,
    pub picking_window: Option<Arc<()>>,
    pub launches: Vec<(uuid::Uuid, CountryCode, String)>,
    ended_leases: VecDeque<uuid::Uuid>,
    pub service: Service,
    pub daemon: Daemon,
    pub setup: Setup,
    /// Whether the header has the buttons that minimize and close the window.
    pub draws_window_buttons: bool,
    /// The open pages above the main view, the current one last.
    pub pages: Vec<Page>,
    /// `None` when the page must be there at once, as after a key.
    pub travel: Option<Travel>,
    pub cue: Option<Cue>,
    /// Whether this connection attempt follows a block. The daemon tries again every few seconds, and
    /// the squirrel must not shake its head each time.
    is_retrying: bool,
    pub notice: Option<Notice>,
    pub confirm: Option<Confirm>,
    /// The requests that the window waits for. See [`Self::is_waiting`].
    pub busy: Vec<Task>,
    /// Whether the panel of the main view shows the details of the connection.
    pub details_open: bool,
    pub ip_menu: bool,
    /// The countries whose proxies are on screen.
    pub opened: BTreeSet<(CountryList, CountryCode)>,
    pub chosen: Option<CountryCode>,
    pub recent: Vec<CountryCode>,
    /// In thousandths, for each GB. The currency is the user's own.
    pub price: Option<u64>,
    pub updates: Updates,
    /// Where the preferences are saved. `None` in tests and headless runs.
    prefs_file: Option<PathBuf>,
    /// The clock that countdowns and "5 min ago" read.
    pub now: UnixMillis,
    pub search: TextEdit,
    pub sticky: bool,
    pub session_minutes: TextEdit,
    pub import: ImportForm,
    pub account: AccountForm,
    pub account_error: Option<String>,
    pub settings: SettingsForm,
    /// What `ekorre-nmh` last printed.
    pub browser: Option<String>,
    pub tray: Option<TrayLink>,
    /// `Some(false)` on a desktop that shows no tray icons.
    pub tray_shown: Option<bool>,
    pub maps: Maps,
    pub flags: Flags,
    heads: [Image; 2],
    mask: Image,
    logos: [Image; 2],
    pub browser_icons: [Image; 4],
    /// What happens to a scene that moves, and when.
    #[cfg(any(test, debug_assertions))]
    pub story: crate::scenes::Story,
}

impl State {
    /// `prefs` is `Prefs::memory()` in tests, so that they never touch the user's file.
    pub fn new(service: Service, prefs: &Prefs, waker: Waker) -> Self {
        let images = ImageCache::new(waker.clone());
        let draw = |svg: &'static [u8], size| images.svg(svg, size, LOGO_SCALE);
        let recent = prefs
            .get::<Vec<String>>(RECENT)
            .unwrap_or_default()
            .iter()
            .filter_map(|code| code.parse().ok())
            .take(RECENT_COUNTRIES)
            .collect();
        let price = prefs.get(PRICE);
        Self {
            service,
            daemon: Daemon::Starting,
            setup: Setup::Elsewhere,
            draws_window_buttons: false,
            pages: Vec::new(),
            travel: None,
            cue: None,
            is_retrying: false,
            notice: None,
            confirm: None,
            busy: Vec::new(),
            details_open: false,
            ip_menu: false,
            opened: BTreeSet::new(),
            chosen: None,
            browsers: Vec::new(),
            can_pick_window: false,
            window_browser: None,
            route_offset: 0,
            launch_country: None,
            executable: None,
            picking_window: None,
            launches: Vec::new(),
            ended_leases: VecDeque::new(),
            recent,
            price,
            updates: Updates {
                is_automatic: prefs.get(CHECK_UPDATES).unwrap_or(true),
                last_check: prefs.get(LAST_UPDATE_CHECK).map(UnixMillis),
                last_check_mono: None,
                // The next check can be a day away, so a restart must not hide what is known.
                found: prefs
                    .get::<String>(LATEST_RELEASE)
                    .filter(|latest| is_newer(latest))
                    .map_or(Found::Unknown, Found::Newer),
                installing: false,
                gone_since: None,
            },
            prefs_file: prefs.path().map(Path::to_owned),
            now: SystemTime::now().into(),
            search: TextEdit::default(),
            sticky: false,
            session_minutes: TextEdit::default(),
            import: ImportForm::default(),
            account: AccountForm::default(),
            account_error: None,
            settings: SettingsForm {
                cap: TextEdit::default(),
                unit: Unit::Gb,
                price: TextEdit::new(price.map(format_thousandths).unwrap_or_default()),
                exit_check: TextEdit::default(),
                error: None,
            },
            browser: None,
            tray: None,
            tray_shown: None,
            maps: Maps::new(waker.clone()),
            flags: Flags::new(waker),
            heads: Logo::ALL.map(|logo| draw(logo.head(), HEAD_SIZE)),
            mask: draw(MASK, HEAD_SIZE),
            browser_icons: Browser::ALL.map(|b| draw(b.art(), 24.0)),
            logos: Logo::ALL.map(|logo| draw(logo.svg(), LOGO_SIZE)),
            #[cfg(any(test, debug_assertions))]
            story: &[],
        }
    }

    /// For tests and headless pictures: no daemon, no saved preferences.
    pub fn detached() -> Self {
        Self::new(Service::detached(), &Prefs::memory(), Arc::new(|| {}))
    }

    /// The whole squirrel.
    pub fn logo(&self, logo: Logo) -> &Image {
        &self.logos[logo as usize]
    }

    pub fn head(&self, logo: Logo) -> &Image {
        &self.heads[logo as usize]
    }

    /// The mask alone, in the same square as the head.
    pub fn mask(&self) -> &Image {
        &self.mask
    }

    pub fn online(&self) -> Option<&Snapshot> {
        match &self.daemon {
            Daemon::Online(snapshot) => Some(snapshot),
            Daemon::Starting | Daemon::Offline(_) => None,
        }
    }

    pub fn page(&self) -> Option<Page> {
        self.pages.last().copied()
    }

    pub fn banner(&self) -> Banner {
        match &self.daemon {
            Daemon::Starting => Banner::starting(),
            Daemon::Offline(_) if self.is_updating() => Banner::updating(),
            Daemon::Offline(problem) => {
                let banner = Banner::offline(problem, self.setup);
                if self.is_setting_up() {
                    banner.setting_up()
                } else {
                    banner
                }
            }
            Daemon::Online(snapshot) => {
                let mut banner = Banner::online(&snapshot.status, self.target(), self.now);
                if !self.launches.is_empty()
                    && matches!(
                        snapshot.status.state,
                        TunnelState::Disconnected {
                            blocking: false,
                            resume: None
                        }
                    )
                {
                    banner.lines = vec![
                        "Only separate windows use your proxy. Other apps connect directly, and \
                         websites may see your public IP address."
                            .to_owned(),
                    ];
                }
                banner
            }
        }
    }

    /// From a press on a button that needs the password until the change is made or refused.
    pub fn is_setting_up(&self) -> bool {
        self.busy.iter().any(|task| matches!(task, Task::Setup(_)))
    }

    /// Whether the app can replace the daemon with a newer one, as after an update of the app. A
    /// daemon that is newer than this window stays, because an old one may not read its files.
    pub fn has_update(&self) -> bool {
        matches!(self.setup, Setup::Ready { .. })
            && self.online().is_some_and(|online| {
                version(&online.daemon_version) < version(env!("CARGO_PKG_VERSION"))
            })
    }

    /// The proxies and countries, when there is a daemon and it gives them.
    pub fn inventory(&self) -> Option<&Inventory> {
        self.online()?.inventory.as_ref().ok()
    }

    /// The country that "Connect" uses: the last one the user picked, as long as a proxy has it.
    pub fn target(&self) -> Option<CountryCode> {
        let mut picked = self.chosen.iter().chain(&self.recent).copied();
        match &self.online()?.inventory {
            Ok(Inventory { countries, .. }) => picked
                .find(|wanted| countries.iter().any(|entry| entry.country == Some(*wanted)))
                .or_else(|| {
                    // Not one that the user never named, although Ekorre could ask for it.
                    let mut named = countries.iter().filter(|entry| !entry.on_request);
                    named.find_map(|entry| entry.country)
                }),
            // The daemon may still know the way there, and it says so if not.
            Err(_) => picked.next(),
        }
    }

    /// Asks for the map that belongs to what the main view shows. Returns true when the map on
    /// screen changed.
    pub fn draw_map(&mut self) -> bool {
        if self.page() == Some(Page::Scope) {
            return self.maps.show(self.window_country(), Look::Disconnected);
        }
        let Banner { place, look, .. } = self.banner();
        self.maps.show(place, look)
    }

    pub fn window_country(&self) -> Option<CountryCode> {
        let countries = &self.inventory()?.countries;
        self.launch_country
            .filter(|country| countries.iter().any(|e| e.country == Some(*country)))
    }

    pub fn source(&self, id: SourceId) -> Option<&SourceView> {
        self.inventory()?
            .sources
            .iter()
            .find(|source| source.id == id)
    }

    pub fn is_busy(&self, task: &Task) -> bool {
        self.busy.contains(task)
    }

    /// From a press on "Connect" or "Disconnect" until the daemon reacts. The buttons wait for that,
    /// so a "Cancel" can never overtake the "Connect" before it.
    pub fn is_waiting(&self) -> bool {
        self.busy.iter().any(Task::changes_connection)
    }

    /// A new state answers every press before it. The reply to an older press can come later, and by
    /// then it must not end the wait of a newer one.
    fn stop_waiting(&mut self) {
        self.busy.retain(|task| !task.changes_connection());
    }

    // What the daemon says.

    pub fn apply(&mut self, update: Update, tx: &mut Tx) {
        // The window shows a change of protection at once and lets only a few parts move, although
        // nobody pressed anything.
        tx.animated();
        let before = self.banner();
        self.now = SystemTime::now().into();
        match update {
            Update::LaunchFailed(message) => self.fail(message, tx),
            Update::Online(snapshot) => {
                self.stop_waiting();
                self.details_open = false;
                self.ip_menu = false;
                self.daemon = Daemon::Online(snapshot);
                self.load_settings(None);
                self.note_country();
                self.updates.gone_since = None;
                self.finish_update(tx);
            }
            Update::Offline(problem) => {
                self.launches.clear();
                self.ended_leases.clear();
                self.stop_waiting();
                self.details_open = false;
                self.ip_menu = false;
                self.confirm = None;
                // Good news from before is out of date. An error still counts, and so does what a
                // removal said after the service had gone.
                if self.online().is_some() {
                    self.notice.take_if(|notice| !notice.is_error);
                }
                self.setup.refresh();
                self.updates.gone_since.get_or_insert(self.now);
                self.daemon = Daemon::Offline(problem);
            }
            Update::Event(event) => self.hear(event, tx),
            Update::Inventory(inventory) => {
                if let Daemon::Online(snapshot) = &mut self.daemon {
                    snapshot.inventory = inventory;
                }
            }
            Update::Reply(task, result) => {
                self.busy.retain(|busy| *busy != task);
                if task == Task::PickWindow
                    && (self.picking_window.take().is_none() || self.page() != Some(Page::OtherApp))
                {
                    return;
                }
                match result {
                    // Most checks start by themselves, so a failure shows only on their page.
                    Err(message) if task == Task::CheckForUpdate => {
                        self.note_release(Found::Failed(message), tx);
                    }
                    Err(message) if task == Task::InstallUpdate => {
                        self.update_failed(&message, tx);
                    }
                    Ok(reply) => self.finish(&task, reply, tx),
                    Err(message) => self.fail(format!("{} {message}", failed(&task)), tx),
                }
            }
        }
        self.check_when_due();
        self.give_cue(&before);
        self.refresh_tray();
    }

    fn give_cue(&mut self, before: &Banner) {
        let Banner { logo, look, .. } = self.banner();
        if (logo, look) == (before.logo, before.look) {
            return;
        }
        self.cue = match (before.logo, logo) {
            _ if look == Look::Blocked && logo == Logo::On => {
                (!self.is_retrying).then_some(Cue::Blocked)
            }
            (Logo::Off, Logo::On) => Some(Cue::MaskOn),
            // For another connection, the mask only waits above the head.
            (Logo::On, Logo::Off) if look != Look::Connecting => Some(Cue::MaskOff),
            _ => None,
        };
        self.is_retrying = match look {
            Look::Blocked => true,
            Look::Connecting => self.is_retrying,
            _ => false,
        };
    }

    fn hear(&mut self, event: Event, tx: &mut Tx) {
        let Daemon::Online(snapshot) = &mut self.daemon else {
            return;
        };
        match event {
            Event::StatusChanged { status } => {
                // A new connection asks the provider again.
                if matches!(status.state, TunnelState::Connecting { .. }) {
                    snapshot.refused_ports.clear();
                }
                if !is_same_connection(&snapshot.status.state, &status.state) {
                    self.details_open = false;
                    self.ip_menu = false;
                }
                snapshot.status = status;
                // The question belongs to the block that was on screen.
                // The daemon tries again every few seconds, and that must not take the question away.
                let is_held = matches!(
                    snapshot.status.state,
                    TunnelState::Blocked { .. } | TunnelState::Connecting { .. }
                );
                if self.confirm == Some(Confirm::SignIn) && !is_held {
                    self.confirm = None;
                }
                self.stop_waiting();
                self.note_country();
                if self.pages.is_empty() {
                    tx.scroll_to_instant("scroll", 0.0, 0.0);
                }
            }
            Event::UsageChanged { usage } => snapshot.usage = Some(usage),
            Event::SettingsChanged { settings } => {
                let before = snapshot.settings.replace(settings);
                self.load_settings(before.as_ref());
            }
            Event::PortRefused { port } => {
                if let Err(place) = snapshot.refused_ports.binary_search(&port) {
                    snapshot.refused_ports.insert(place, port);
                }
            }
            Event::VpnConflict { name } => snapshot.other_vpn = Some(name),
            Event::InventoryChanged => {}
            Event::LeaseEnded { lease } => {
                let before = self.launches.len();
                self.launches.retain(|(id, _, _)| *id != lease);
                if self.launches.len() == before {
                    if self.ended_leases.len() >= 64 {
                        self.ended_leases.pop_front();
                    }
                    self.ended_leases.push_back(lease);
                }
            }
            // Another window may have started it.
            Event::UpdateFailed { reason } if self.updates.installing => {
                self.update_failed(&reason, tx);
            }
            Event::UpdateFailed { .. } => {}
        }
    }

    fn finish(&mut self, task: &Task, reply: Reply, tx: &mut Tx) {
        match (task, reply) {
            (Task::PickWindow, Reply::PickedWindow(Some(path))) => self.select_program(path, tx),
            (_, Reply::Launched(id, country, name)) => {
                if let Some(pos) = self.ended_leases.iter().position(|ended| *ended == id) {
                    self.ended_leases.remove(pos);
                } else {
                    self.launches.push((id, country, name));
                }
            }
            (Task::Import, Reply::Imported(rows)) => {
                let saved = rows
                    .iter()
                    .filter(|row| matches!(row.outcome, ImportOutcome::Parsed { .. }))
                    .count();
                let duplicates = rows
                    .iter()
                    .filter(|row| {
                        matches!(
                            row.outcome,
                            ImportOutcome::Invalid {
                                reason: ImportError::Duplicate,
                            }
                        )
                    })
                    .count();
                let country = self.import.country.filter(|_| saved > 0);
                // Such proxies need no country of their own, only one to connect to.
                let next_page = if self.import.asks_for_country() {
                    Page::Countries
                } else {
                    Page::Proxies
                };
                // "Connect" goes there next.
                self.chosen = country.or(self.chosen);
                self.import.keep_unsaved(&rows);
                let on_paste = self.page() == Some(Page::Paste);
                let added = proxies(saved);
                if saved == 0 && duplicates == rows.len() && duplicates > 0 {
                    self.tell("All pasted proxies were already added.".to_owned(), tx);
                } else if saved + duplicates == rows.len() && country.is_some() {
                    // The main view has "Connect". Adding a proxy does not connect.
                    if on_paste {
                        self.leave_for(vec![]);
                    }
                    self.tell(format!("Added {added}."), tx);
                } else if saved + duplicates == rows.len() {
                    if on_paste {
                        self.leave_for(vec![next_page]);
                    }
                    self.tell(format!("Added {added}. Set a country to connect."), tx);
                } else {
                    self.tell(
                        format!("Added {added}. The lines below were not added."),
                        tx,
                    );
                }
            }
            (Task::AddAccount, _) => {
                self.account.clear();
                if self.page() == Some(Page::Account) {
                    self.leave_for(vec![]);
                }
                self.tell("Account added.".to_owned(), tx);
            }
            (Task::Remove, _) => {
                if matches!(self.page(), Some(Page::Proxy(_) | Page::Proxies)) {
                    self.leave_for(vec![Page::Proxies]);
                }
                self.tell("Proxy removed.".to_owned(), tx);
            }
            (Task::SetCountry, _) => {
                if matches!(self.page(), Some(Page::Pick(Pick::Proxy(_)))) {
                    self.pages.pop();
                }
            }
            (Task::SaveSettings, _) => {
                match self.page() {
                    Some(Page::Pick(Pick::AutoConnect)) => self.back(tx),
                    // Only the typed settings need this. A switch shows the change itself.
                    Some(Page::Data | Page::ExitCheck) => self.tell("Saved.".to_owned(), tx),
                    _ => {}
                }
            }
            (Task::Probe(id), Reply::Checked(report)) => {
                if let Daemon::Online(snapshot) = &mut self.daemon
                    && let Ok(Inventory { sources, .. }) = &mut snapshot.inventory
                    && let Some(source) = sources.iter_mut().find(|source| source.id == *id)
                {
                    source.last_probe = Some(report);
                }
                tx.announce("Check finished.", LiveRegion::Polite);
            }
            (Task::Export, Reply::Exported(path)) => {
                self.tell(format!("Saved to {}.", path.display()), tx);
            }
            (Task::ReadConfig, Reply::ConfigRead(document)) => {
                self.confirm = Some(Confirm::ReplaceConfig(document));
            }
            (Task::ImportConfig, _) => {
                self.tell("Configuration replaced.".to_owned(), tx);
            }
            (Task::BrowserLink, Reply::BrowserLink(text)) => self.browser = Some(text),
            (_, Reply::LatestRelease(latest)) => {
                let known = latest.clone();
                self.save(move |prefs| prefs.set(LATEST_RELEASE, &known));
                let found = if is_newer(&latest) {
                    Found::Newer(latest)
                } else {
                    Found::Newest
                };
                self.note_release(found, tx);
            }
            (Task::Setup(change), Reply::Setup(Outcome::Done)) => {
                self.setup.refresh();
                let news = if *change == Change::Remove {
                    self.leave_for(vec![]);
                    self.daemon = Daemon::Offline(Problem::NotRunning);
                    "Background service removed. You can move Ekorre to the Trash now."
                } else {
                    if matches!(self.daemon, Daemon::Offline(_)) {
                        self.daemon = Daemon::Starting;
                    }
                    self.service.retry();
                    "Ekorre is set up."
                };
                self.tell(news.to_owned(), tx);
            }
            // The daemon tells the rest as events.
            _ => {}
        }
    }

    pub fn fail(&mut self, text: String, tx: &mut Tx) {
        tx.announce(text.clone(), LiveRegion::Assertive);
        self.notice = Some(Notice {
            text,
            is_error: true,
        });
    }

    fn tell(&mut self, text: String, tx: &mut Tx) {
        tx.announce(text.clone(), LiveRegion::Polite);
        self.notice = Some(Notice {
            text,
            is_error: false,
        });
    }

    /// Follows the country of the connection, and remembers the ones that worked.
    fn note_country(&mut self) {
        let Some(snapshot) = self.online() else {
            return;
        };
        let state = &snapshot.status.state;
        let Some(country) = state.country() else {
            return;
        };
        let has_worked = matches!(state, TunnelState::Connected { .. });
        if has_worked && self.recent.first() != Some(&country) {
            self.recent.retain(|known| *known != country);
            self.recent.insert(0, country);
            self.recent.truncate(RECENT_COUNTRIES);
            let codes: Vec<String> = self.recent.iter().map(CountryCode::to_string).collect();
            self.save(move |prefs| prefs.set(RECENT, &codes));
        }
        self.chosen = Some(country);
    }

    // Updates of the app.

    pub fn newer_release(&self) -> Option<&str> {
        match &self.updates.found {
            Found::Newer(version) => Some(version),
            Found::Unknown | Found::Newest | Found::Failed(_) => None,
        }
    }

    /// Whether the daemon can reach GitHub: through the proxy, or directly while Ekorre is idle. It
    /// refuses while it blocks traffic.
    pub fn can_check_for_update(&self) -> bool {
        self.online().is_some_and(|online| {
            let state = &online.status.state;
            state.is_idle() || matches!(state, TunnelState::Connected { .. })
        })
    }

    /// Whether Ekorre can install a newer release itself. Otherwise something else installed it.
    pub fn can_install_update(&self) -> bool {
        self.online().is_some_and(|online| online.installs_updates)
            && self.setup != Setup::MoveFirst
            // The archive of macOS has no app that this window could replace.
            && !(cfg!(target_os = "macos") && self.setup == Setup::Elsewhere)
    }

    /// Everything that the daemon says ends here. An idle one says nothing for days, so `main` calls
    /// [`Self::pass_time`] as well.
    fn check_when_due(&mut self) {
        if self.is_busy(&Task::CheckForUpdate) {
            return;
        }
        if self
            .updates
            .last_check_mono
            .is_some_and(|at| at.elapsed() < UPDATE_CHECK_EVERY)
        {
            return;
        }
        // A clock that went back across restarts must not put the next check off.
        let is_due = since(self.updates.last_check, self.now)
            .is_none_or(|since| since >= UPDATE_CHECK_EVERY);
        if self.updates.is_automatic && is_due && self.can_check_for_update() {
            self.check_for_update();
        }
    }

    /// For the hours in which nothing else happens.
    pub fn pass_time(&mut self) {
        self.now = SystemTime::now().into();
        self.check_when_due();
    }

    pub fn check_for_update(&mut self) {
        let now: UnixMillis = SystemTime::now().into();
        self.now = now;
        self.updates.last_check = Some(now);
        self.updates.last_check_mono = Some(Instant::now());
        self.save(move |prefs| prefs.set(LAST_UPDATE_CHECK, &now.0));
        self.ask(Task::CheckForUpdate, |client| {
            client.check_for_update().map(Reply::LatestRelease)
        });
    }

    pub fn toggle_update_checks(&mut self) {
        let is_automatic = !self.updates.is_automatic;
        self.updates.is_automatic = is_automatic;
        self.now = SystemTime::now().into();
        self.save(move |prefs| prefs.set(CHECK_UPDATES, &is_automatic));
        self.check_when_due();
    }

    fn note_release(&mut self, found: Found, tx: &mut Tx) {
        // A release does not go away because a later check fails.
        if matches!(found, Found::Failed(_)) && self.newer_release().is_some() {
            return;
        }
        self.updates.found = found;
        if self.page() == Some(Page::About) {
            tx.announce(self.update_status(), LiveRegion::Polite);
        }
    }

    pub fn update_status(&self) -> String {
        match &self.updates.found {
            Found::Newer(version) if self.updates.installing => format!(
                "Downloading Ekorre {version}. Your internet pauses for a few seconds while it \
                 installs, and then Ekorre opens again."
            ),
            Found::Newer(version) => format!("Ekorre {version} is available."),
            _ if self.is_busy(&Task::CheckForUpdate) => "Checking for updates.".to_owned(),
            _ if self.online().is_none() => {
                "Ekorre cannot check while its background service is not running.".to_owned()
            }
            _ if !self.can_check_for_update() => {
                "Ekorre is blocking your traffic, so it cannot check now.".to_owned()
            }
            Found::Unknown => "Not checked since Ekorre started.".to_owned(),
            Found::Newest => "Ekorre is up to date.".to_owned(),
            Found::Failed(message) => format!("{} {message}", failed(&Task::CheckForUpdate)),
        }
    }

    pub fn install_update(&mut self) {
        if self.can_install_update() && !self.updates.installing {
            self.notice = None;
            self.updates.installing = true;
            self.start(Task::InstallUpdate, Service::install_update);
        }
    }

    /// Whether the service is gone because an update replaces it.
    fn is_updating(&self) -> bool {
        let gone = since(self.updates.gone_since, self.now);
        self.updates.installing && gone.is_none_or(|gone| gone < INSTALL_LIMIT)
    }

    fn update_failed(&mut self, reason: &str, tx: &mut Tx) {
        self.updates.installing = false;
        self.service.undo_update();
        self.fail(format!("{} {reason}", failed(&Task::InstallUpdate)), tx);
    }

    /// A daemon is there again after the user started an update. The files of this program are new
    /// as well when the daemon is.
    fn finish_update(&mut self, tx: &mut Tx) {
        let Some(running) = self.online().map(|online| online.daemon_version.clone()) else {
            return;
        };
        if running == env!("CARGO_PKG_VERSION") && !self.updates.installing {
            self.service.finish_update();
        }
        if !std::mem::take(&mut self.updates.installing) {
            return;
        }
        if is_newer(&running) {
            crate::restart(tx);
        } else {
            self.update_failed("The version from before is running again.", tx);
        }
    }

    /// Opens the page of the newer release in the browser, when Ekorre cannot install it itself.
    pub fn open_release(&mut self, tx: &mut Tx) {
        if let Some(version) = self.newer_release() {
            let page = format!("{RELEASE_PAGE}{version}");
            self.visit(&page, tx);
        }
    }

    // What the user does.

    pub fn visit(&mut self, url: &str, tx: &mut Tx) {
        if tx.open_url(url).is_err() {
            self.fail(format!("Could not open browser. Visit {url}"), tx);
        }
    }

    /// Starts one request of a kind at a time, so two presses cannot race each other.
    pub fn start(&mut self, task: Task, run: impl FnOnce(&Service)) {
        if !self.is_busy(&task) {
            self.busy.push(task);
            run(&self.service);
        }
    }

    fn ask(
        &mut self,
        task: Task,
        request: impl FnOnce(&Client) -> Result<Reply, ClientError> + Send + 'static,
    ) {
        self.start(task.clone(), |service| service.ask(task, request));
    }

    /// For requests that the daemon only confirms.
    fn tell_daemon(
        &mut self,
        task: Task,
        request: impl FnOnce(&Client) -> Result<(), ClientError> + Send + 'static,
    ) {
        self.ask(task, |client| request(client).map(|()| Reply::Done));
    }

    pub fn change_session(&mut self, mode: ekorre_core::SessionMode, minutes: Option<u16>) {
        let Some(status) = self.online().map(|online| &online.status) else {
            return;
        };
        let TunnelState::Connected {
            source, country, ..
        } = status.state
        else {
            return;
        };
        if self.is_waiting() || status.session.is_none() {
            return;
        }
        self.ip_menu = false;
        self.leave_for(vec![]);
        self.tell_daemon(Task::Connect, move |client| {
            client.change_session(source, country, mode, minutes)
        });
    }

    pub fn act(&mut self, action: Action, tx: &mut Tx) {
        if tx.by_keys() {
            tx.instant();
        }
        self.notice = None;
        match action {
            Action::Connect(country) | Action::Retry(country) | Action::Reconnect(country) => {
                self.connect(country, tx);
            }
            Action::Cancel | Action::Disconnect => {
                self.tell_daemon(Task::Disconnect, Client::disconnect);
            }
            Action::SignIn => {
                self.confirm = Some(Confirm::SignIn);
                tx.focus("confirm-no", tx.by_keys());
            }
            Action::ChooseCountry => self.open(Page::Countries, tx),
            Action::AddProxies => {
                // Proxies without a country may still be able to ask for one.
                let can_ask = self
                    .inventory()
                    .is_some_and(|known| known.countries.iter().any(|entry| entry.on_request));
                let page = if can_ask {
                    Page::Countries
                } else {
                    Page::Proxies
                };
                self.open(page, tx);
            }
            Action::RaiseCap => self.open(Page::Data, tx),
            Action::FindService => {
                self.daemon = Daemon::Starting;
                self.service.retry();
                self.refresh_tray();
            }
            Action::SetUp | Action::Repair => self.set_up(Change::Install),
            Action::Allow => self.set_up(Change::Authorize),
            Action::Quit => {
                self.service.stop_launches();
                tx.quit();
            }
        }
    }

    /// One change at a time, because each has a password prompt.
    pub fn set_up(&mut self, change: Change) {
        self.notice = None;
        if !self.is_setting_up() {
            self.start(Task::Setup(change), |service| service.set_up(change));
        }
    }

    /// Connects and shows the main view, where the progress is.
    pub fn connect(&mut self, country: CountryCode, tx: &mut Tx) {
        if tx.by_keys() {
            tx.instant();
        }
        self.chosen = Some(country);
        self.leave_for(vec![]);
        self.travel = self.travel.filter(|_| !tx.by_keys());
        self.notice = None;
        // An older "Connect" may still wait for its answer. The newest one counts.
        self.busy.retain(|task| *task != Task::Connect);
        self.tell_daemon(Task::Connect, move |client| client.connect_to(country));
    }

    /// Shows a page that is closer to the main view, or that view itself.
    fn leave_for(&mut self, pages: Vec<Page>) {
        if self.pages != pages {
            self.travel = Some(Travel::Out);
            self.cue = None;
            self.pages = pages;
        }
    }

    pub fn open(&mut self, page: Page, tx: &mut Tx) {
        tx.instant();
        self.travel = (!tx.by_keys()).then_some(Travel::In);
        self.cue = None;
        self.notice = None;
        self.confirm = None;
        self.search.clear();
        match page {
            Page::Settings | Page::Data | Page::ExitCheck => self.load_settings(None),
            Page::Countries => self.opened.clear(),
            Page::Scope => {
                self.launch_country = self.launch_country.or_else(|| self.target());
                if !self
                    .window_browser
                    .is_some_and(|b| self.browsers.contains(&b))
                {
                    self.window_browser = self.browsers.first().copied();
                }
            }
            Page::Routes => self.route_offset = 0,
            _ => {}
        }
        self.ip_menu = false;
        self.pages.push(page);
        tx.focus("back", tx.by_keys());
    }

    pub fn select_program(&mut self, path: PathBuf, tx: &mut Tx) {
        self.executable = None;
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        let kind = match stem.as_str() {
            "chrome" | "google chrome" | "google-chrome" | "google-chrome-stable" => {
                Some(Browser::Chrome)
            }
            "msedge" | "microsoft edge" | "microsoft-edge" | "microsoft-edge-stable" => {
                Some(Browser::Edge)
            }
            "chromium" | "chromium-bin" | "chromium-browser" => Some(Browser::Chromium),
            "firefox" | "firefox-bin" | "firefox-esr" => Some(Browser::Firefox),
            _ => None,
        };
        if let Some(browser) = kind {
            if self.browsers.contains(&browser) {
                self.window_browser = Some(browser);
                self.back(tx);
                self.tell(
                    format!(
                        "Existing windows keep their current connection. Select \"Open {}\" to \
                         start a separate window.",
                        browser.name()
                    ),
                    tx,
                );
            } else {
                self.fail(
                    "Ekorre could not find this browser for a separate window. Install it in a \
                     standard location and restart Ekorre."
                        .into(),
                    tx,
                );
            }
        } else if path.is_absolute()
            && path.to_str().is_some_and(|s| {
                !s.chars().any(|c| {
                    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                })
            })
        {
            self.executable = Some(path);
        } else {
            self.fail(
                "That app path contains unsupported characters. Choose another app.".into(),
                tx,
            );
        }
    }

    pub fn back(&mut self, tx: &mut Tx) {
        if self.picking_window.take().is_some() {
            return;
        }
        tx.instant();
        self.travel = (!tx.by_keys()).then_some(Travel::Out);
        self.cue = None;
        self.notice = None;
        self.confirm = None;
        self.search.clear();
        let trigger = match self.pages.pop() {
            Some(Page::Session(..)) => "ip-options".to_owned(),
            Some(Page::Countries) => "open-countries".to_owned(),
            Some(Page::Proxies) => "open-proxies".to_owned(),
            Some(Page::Settings) => "open-settings".to_owned(),
            Some(Page::Proxy(id)) => format!("proxy-{}", id.short()),
            Some(Page::Paste) => "open-paste".to_owned(),
            Some(Page::Account) => "open-account".to_owned(),
            Some(Page::Pick(_)) => {
                // It is at the end of a long form, which would open at its top.
                tx.scroll_into_view("open-pick");
                "open-pick".to_owned()
            }
            // The main view opens this page too, when the cap blocks the connection.
            Some(Page::Data) if self.pages.is_empty() => "main-action".to_owned(),
            Some(Page::Data) => "open-data".to_owned(),
            Some(Page::ExitCheck) => "open-exit-check".to_owned(),
            Some(Page::Browser) => "open-browser".to_owned(),
            Some(Page::Configuration) => "open-configuration".to_owned(),
            Some(Page::Service) => "open-service".to_owned(),
            Some(Page::Scope) => "open-scope".to_owned(),
            Some(Page::Routes) => "open-routes".to_owned(),
            Some(Page::OtherApp) => "other-app".to_owned(),
            Some(Page::About) => "open-about".to_owned(),
            None => return,
        };
        tx.focus(trigger, tx.by_keys());
    }

    /// Shows or hides the proxies of a country.
    pub fn toggle_country(&mut self, list: CountryList, country: CountryCode, tx: &mut Tx) {
        tx.instant();
        if !self.opened.remove(&(list, country)) {
            self.opened.insert((list, country));
        }
    }

    /// Carries out the question on screen.
    pub fn confirm(&mut self, tx: &mut Tx) {
        tx.instant();
        match self.confirm.take() {
            Some(Confirm::SignIn) => {
                self.tell_daemon(Task::SignIn, |client| {
                    client.sign_in_to_network(SIGN_IN_MINUTES)
                });
            }
            Some(Confirm::Remove(source)) => {
                self.tell_daemon(Task::Remove, move |client| client.remove_source(source));
            }
            Some(Confirm::ReplaceConfig(document)) => {
                self.tell_daemon(Task::ImportConfig, |client| client.import_config(*document));
            }
            Some(Confirm::RemoveService) => self.set_up(Change::Remove),
            None => {}
        }
    }

    pub fn pick(&mut self, pick: Pick, country: Option<CountryCode>, tx: &mut Tx) {
        tx.instant();
        match (pick, country) {
            (Pick::Scope, country) => {
                self.launch_country = country;
                self.back(tx);
            }
            (Pick::Proxy(source), country) => {
                self.tell_daemon(Task::SetCountry, move |client| {
                    client.set_source_country(source, country)
                });
            }
            (Pick::Paste, country) => {
                self.import.country = country;
                self.back(tx);
            }
            (Pick::Account, Some(country)) => {
                // It may say that a country is missing.
                self.account_error = None;
                if !self.account.countries.remove(&country) {
                    self.account.countries.insert(country);
                }
            }
            (Pick::Account, None) => self.account.countries.clear(),
            // The page closes when the daemon has saved it.
            (Pick::AutoConnect, country) => {
                self.change_settings(|settings| settings.auto_connect = country);
            }
        }
    }

    pub fn add_pasted(&mut self, tx: &mut Tx) {
        let counts = self.import.counts();
        if counts.ready == 0 {
            let text = if counts.unclear + counts.wrong == 0 {
                "Paste at least one proxy."
            } else {
                "No line is ready to add. Correct the lines below."
            };
            self.fail(text.to_owned(), tx);
            return;
        }
        self.notice = None;
        let request = self.import.request();
        self.ask(Task::Import, |client| request(client).map(Reply::Imported));
    }

    pub fn add_account(&mut self) {
        match self.account.build() {
            Ok(account) => {
                self.account_error = None;
                self.notice = None;
                self.tell_daemon(Task::AddAccount, |client| {
                    client.add_account(account).map(|_id| ())
                });
            }
            Err(message) => self.account_error = Some(message),
        }
    }

    /// The provider whose gateway a single proxy goes to, into the presets of the account form.
    /// `None` when Ekorre asks for the country itself, because an account would do no better.
    pub fn provider_of(&self, source: &SourceView) -> Option<usize> {
        let host = source.host().filter(|_| !source.asks_for_country())?;
        self.account
            .presets
            .iter()
            .position(|preset| preset.has_host(host))
    }

    /// Opens the account form with the login of the pasted lines whose country nobody chose.
    pub fn account_from_paste(&mut self, tx: &mut Tx) {
        let Some((preset, proxy)) = self.import.random_country(&self.account.presets) else {
            return;
        };
        let (username, password) = proxy
            .credentials
            .as_ref()
            .map_or(("", ""), |login| (&login.username, login.password.expose()));
        self.account.start_from(
            preset,
            proxy.scheme,
            username,
            password,
            self.import.country,
        );
        self.account_error = None;
        self.open(Page::Account, tx);
    }

    /// The same for a saved proxy. The user has to type the password again.
    pub fn account_from_source(&mut self, id: SourceId, country: CountryCode, tx: &mut Tx) {
        let Some(source) = self.source(id).cloned() else {
            return;
        };
        let Some(preset) = self.provider_of(&source) else {
            return;
        };
        let username = source.username.as_deref().unwrap_or_default();
        self.account
            .start_from(preset, source.scheme, username, "", Some(country));
        self.account_error = None;
        self.open(Page::Account, tx);
    }

    pub fn probe(&mut self, source: SourceId, country: Option<CountryCode>) {
        self.notice = None;
        self.ask(Task::Probe(source), move |client| {
            client.probe(source, country).map(Reply::Checked)
        });
    }

    /// The daemon answers with `settings_changed`, and only that moves the switch.
    pub fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        let Some(mut settings) = self.online().and_then(|online| online.settings.clone()) else {
            return;
        };
        change(&mut settings);
        self.notice = None;
        self.tell_daemon(Task::SaveSettings, |client| client.set_settings(settings));
    }

    pub fn save_cap(&mut self) {
        let text = self.settings.cap.text.trim();
        let cap = if text.is_empty() {
            None
        } else {
            let bytes =
                parse_decimal_bytes(text, self.settings.unit.exp()).filter(|bytes| *bytes > 0);
            if bytes.is_none() {
                self.settings.error = Some((
                    Field::Cap,
                    "Enter a number above 0, such as 5 or 1.5. Leave it empty for no cap."
                        .to_owned(),
                ));
                return;
            }
            bytes
        };
        self.settings.error = None;
        self.change_settings(|settings| settings.monthly_cap_bytes = cap);
    }

    pub fn save_price(&mut self, tx: &mut Tx) {
        let text = self.settings.price.text.trim();
        let price = parse_thousandths(text).filter(|price| *price > 0);
        if price.is_none() && !text.is_empty() {
            self.settings.error = Some((
                Field::Price,
                "Enter a number above 0, such as 3 or 2.75.".to_owned(),
            ));
            return;
        }
        self.settings.error = None;
        self.price = price;
        self.save(move |prefs| match price {
            Some(price) => prefs.set(PRICE, &price),
            None => prefs.remove(PRICE),
        });
        self.tell("Saved.".to_owned(), tx);
    }

    /// Writes a preference away from the UI thread, because a slow disk must not hold up the
    /// window. A failure costs little: the value still counts for as long as the program runs.
    fn save(&self, change: impl FnOnce(&mut Prefs) -> Result<(), PrefsError> + Send + 'static) {
        if let Some(file) = self.prefs_file.clone() {
            spawn("ekorre-prefs", move || {
                let _ = change(&mut Prefs::at(file));
            });
        }
    }

    pub fn save_exit_check(&mut self) {
        let address = self.settings.exit_check.text.trim().to_owned();
        let checked = Settings {
            exit_check_url: address.clone(),
            ..Settings::default()
        };
        if let Err(error) = checked.validate() {
            let message = match error {
                ConfigError::BadExitCheckUrl(CheckUrlError::NotHttps) => {
                    "The URL must start with https://, or the proxy could forge the answer."
                        .to_owned()
                }
                other => sentence(&other.to_string()),
            };
            self.settings.error = Some((Field::ExitCheck, message));
            return;
        }
        self.settings.error = None;
        self.change_settings(|settings| settings.exit_check_url = address);
    }

    pub fn export(&mut self, path: PathBuf) {
        self.notice = None;
        self.start(Task::Export, |service| service.export(path));
    }

    pub fn read_config(&mut self, path: PathBuf) {
        self.notice = None;
        self.start(Task::ReadConfig, |service| service.read_config(path));
    }

    pub fn browser_link(&mut self, command: BrowserCommand) {
        self.notice = None;
        self.start(Task::BrowserLink, |service| service.browser_link(command));
    }

    /// Fills the typed settings from the daemon's. With `before`, only the ones that changed, so a
    /// press on a switch does not wipe what the user is typing below it.
    fn load_settings(&mut self, before: Option<&Settings>) {
        let Some(settings) = self.online().and_then(|online| online.settings.clone()) else {
            return;
        };
        if before.is_none_or(|old| old.monthly_cap_bytes != settings.monthly_cap_bytes) {
            let cap = settings.monthly_cap_bytes;
            let unit = match cap {
                Some(bytes) if bytes < Unit::Gb.bytes() => Unit::Mb,
                _ => Unit::Gb,
            };
            let text = cap.map(|bytes| format_decimal_bytes(bytes, unit.exp()));
            self.settings.unit = unit;
            self.settings.cap.replace_text(text.unwrap_or_default());
        }
        if before.is_none_or(|old| old.exit_check_url != settings.exit_check_url) {
            self.settings
                .exit_check
                .replace_text(settings.exit_check_url);
        }
        if before.is_none() {
            let price = self.price.map(format_thousandths);
            self.settings.price.replace_text(price.unwrap_or_default());
            self.settings.error = None;
        }
    }

    pub fn refresh_tray(&mut self) {
        // Taken out for the moment, because the menu depends on the rest of the state.
        if let Some(mut tray) = self.tray.take() {
            tray.show(crate::tray::view(self));
            self.tray = Some(tray);
        }
    }
}

/// The numbers of a release, to compare. Trailing zeros are stripped so "0.1.0.0" equals "0.1.0".
/// Text that is not a dotted version counts as the oldest.
fn version(text: &str) -> Vec<u32> {
    let mut numbers: Vec<u32> = text
        .split('.')
        .map(str::parse)
        .collect::<Result<_, _>>()
        .unwrap_or_default();
    while numbers.last() == Some(&0) {
        numbers.pop();
    }
    numbers
}

/// How long ago something was. `None` when it never was, or when the clock went back.
fn since(then: Option<UnixMillis>, now: UnixMillis) -> Option<Duration> {
    now.0.checked_sub(then?.0).map(Duration::from_millis)
}

/// Whether a release is newer than this program. A build from source can be ahead of all of them.
fn is_newer(release: &str) -> bool {
    version(release) > version(env!("CARGO_PKG_VERSION"))
}

/// Whether one state follows from the other within the same connection, as when the exit check
/// reports the address.
fn is_same_connection(old: &TunnelState, new: &TunnelState) -> bool {
    matches!(
        (old, new),
        (TunnelState::Connected { since: old, .. }, TunnelState::Connected { since: new, .. })
            if old == new
    )
}

/// Runs before each frame, and returns true only when it changed something on screen.
#[cfg_attr(not(debug_assertions), allow(unused_variables))]
pub fn poll(state: &mut State, seconds: f64, tx: &mut Tx) -> bool {
    #[cfg(any(test, debug_assertions))]
    let is_told = crate::scenes::tell(state, seconds, tx);
    #[cfg(not(any(test, debug_assertions)))]
    let is_told = false;
    let has_moved = count_down(state, tx);
    let has_new_map = state.draw_map();
    if has_new_map {
        // Another country fades in and gets its pin, although nobody pressed anything.
        tx.animated();
    }
    is_told || has_moved || has_new_map
}

/// Asks for the next second only while there is a countdown, so an idle window does no work.
fn count_down(state: &mut State, tx: &mut Tx) -> bool {
    let is_counting = state
        .online()
        .is_some_and(|online| deadline(&online.status.state).is_some());
    if !is_counting {
        return false;
    }
    tx.wake_after(Duration::from_secs(1));
    let now: UnixMillis = SystemTime::now().into();
    let moved = now.0 / 1000 != state.now.0 / 1000;
    if moved {
        state.now = now;
        tx.instant();
    }
    moved
}

/// The outcome first. The reason follows it.
fn failed(task: &Task) -> &'static str {
    match task {
        Task::PickWindow => "Could not identify that window.",
        Task::Launch => "Could not open the app.",
        Task::Connect => "Could not connect.",
        Task::Disconnect => "Could not disconnect.",
        Task::SignIn => "Could not open the network for signing in.",
        Task::Import => "No proxy was added.",
        Task::AddAccount => "The account was not added.",
        Task::Remove => "The proxy was not removed.",
        Task::SetCountry => "The country was not changed.",
        Task::Probe(_) => "The check did not finish.",
        Task::SaveSettings => "The setting was not changed.",
        Task::Export => "The configuration was not saved.",
        Task::ReadConfig => "The file cannot be used, and nothing was changed.",
        Task::ImportConfig => "The configuration was not replaced.",
        Task::BrowserLink => "Could not run the browser native host.",
        Task::CheckForUpdate => "Could not check for updates.",
        Task::InstallUpdate => "Ekorre was not updated.",
        Task::Setup(Change::Install) => "Ekorre was not set up.",
        Task::Setup(Change::Authorize) => "This account was not allowed.",
        Task::Setup(Change::Remove) => "The background service was not removed.",
    }
}
