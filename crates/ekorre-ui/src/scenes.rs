//! Sample states for the tests and for headless pictures of every view. Release builds leave them
//! out.
//!
//! `ekorre-ui --snap out.png --scene connected --size 340x600 --at 1` draws one of them, and
//! `--list-scenes` names them all. The scenes that start with "story" go through several states, for
//! `--strip` and `--video`.

use ekorre_core::{
    BlockReason, ByteCount, Check, Config, ConfigExport, ConnectStage, CountryCode, CountryEntry,
    CountryVerdict, ErrorReason, ExitObservation, Mode, PortCheck, ProbeReport, ProxySource,
    Resume, Scheme, Settings, SourceId, SourceView, StaticProxy, TunnelState, UnixMillis,
    UpstreamFailure, Usage, group_by_country,
    ipc::{Event, Status},
};
use rune::{SecretInput, TextEdit, Tx};

use crate::{
    banner::Problem,
    model::{Confirm, CountryList, Daemon, Found, Notice, Page, Pick, State},
    service::{Inventory, Snapshot, Task, Update},
    setup::{Change, Setup},
};

pub type Scene = (&'static str, fn(&mut State));

pub const SCENES: &[Scene] = &[
    ("starting", |_| {}),
    ("offline", |s| {
        s.daemon = Daemon::Offline(Problem::NotRunning)
    }),
    ("not-allowed", |s| {
        s.daemon = Daemon::Offline(Problem::NotAllowed)
    }),
    ("closed", |s| s.daemon = Daemon::Offline(Problem::Closed)),
    ("unexpected-reply", |s| {
        s.daemon = Daemon::Offline(Problem::UnexpectedReply)
    }),
    // The header of Windows, on the main view and on a page.
    ("windows", |s| {
        scene(s, "connected");
        s.draws_window_buttons = true;
    }),
    ("windows-settings", |s| {
        scene(s, "settings");
        s.draws_window_buttons = true;
    }),
    // The macOS app adds its own service.
    ("move-first", |s| {
        offline_mac(s, Problem::NotRunning, false);
        s.setup = Setup::MoveFirst;
    }),
    ("set-up", |s| offline_mac(s, Problem::NotRunning, false)),
    ("setting-up", |s| {
        scene(s, "set-up");
        s.busy = vec![Task::Setup(Change::Install)];
    }),
    ("set-up-failed", |s| {
        scene(s, "set-up");
        s.notice = Some(Notice {
            text: "Ekorre was not set up. This copy of Ekorre is damaged. Download it again."
                .to_owned(),
            is_error: true,
        });
    }),
    ("mac-stopped", |s| {
        offline_mac(s, Problem::NotRunning, true);
    }),
    ("mac-not-allowed", |s| {
        offline_mac(s, Problem::NotAllowed, true);
    }),
    ("mac-mismatch", |s| {
        offline_mac(s, Problem::UnexpectedReply, true);
    }),
    ("mac-update", |s| {
        online(s, connected(s.now, Mode::Tunnel));
        s.setup = Setup::Ready { is_installed: true };
        snapshot(s).daemon_version = "0.0.9".to_owned();
    }),
    ("mac-updating", |s| {
        scene(s, "mac-update");
        s.busy = vec![Task::Setup(Change::Install)];
    }),
    ("mac-removed", |s| {
        scene(s, "set-up");
        s.notice = Some(Notice {
            text: "The background service is gone. You can move Ekorre to the Trash now."
                .to_owned(),
            is_error: false,
        });
    }),
    ("empty", |s| {
        online(s, idle(false));
        let snapshot = snapshot(s);
        snapshot.inventory = Ok(Inventory::default());
        snapshot.usage = None;
    }),
    ("unread", |s| {
        online(s, idle(false));
        snapshot(s).inventory = Err("The answer is too long to send.".to_owned());
    }),
    ("unread-proxies", |s| {
        scene(s, "unread");
        s.pages = vec![Page::Proxies];
    }),
    ("unread-countries", |s| {
        scene(s, "unread");
        s.pages = vec![Page::Countries];
    }),
    ("scope", |s| {
        online(s, idle(false));
        s.pages.push(Page::Scope);
        s.window_browser = Some(crate::launch::Browser::Firefox);
        s.launch_country = Some(country("SE"));
    }),
    ("scope-all", |s| {
        scope_routes(s, 8);
        s.browsers.push(crate::launch::Browser::Edge);
        s.draws_window_buttons = true;
    }),
    ("scope-app", |s| {
        scope_routes(s, 8);
        s.can_pick_window = true;
        s.pages.push(Page::OtherApp);
    }),
    ("scope-many-list", |s| {
        scope_routes(s, 1000);
        s.pages.push(Page::Routes);
    }),
    ("scope-error", |s| {
        scene(s, "scope");
        s.notice = Some(Notice {
            text: "Firefox could not start. Check the installation and try again.".into(),
            is_error: true,
        });
    }),
    ("scope-routes", |s| {
        scope_routes(s, 8);
        s.pages.push(Page::Routes);
    }),
    ("scope-no-browser", |s| {
        scene(s, "scope");
        s.browsers.clear();
        s.window_browser = None;
    }),
    ("home-routes", |s| {
        scope_routes(s, 1);
        s.pages.clear();
    }),
    ("scope-one", |s| scope_routes(s, 1)),
    ("scope-worst", |s| scope_routes(s, 8)),
    ("scope-many", |s| scope_routes(s, 1000)),
    ("scope-empty", |s| {
        scene(s, "scope");
        snapshot(s).inventory = Ok(Inventory::default());
    }),
    ("scope-busy", |s| {
        scene(s, "scope");
        s.busy.push(Task::Launch);
    }),
    ("disconnected", |s| online(s, idle(false))),
    // The provider's own list warns before there is a connection.
    ("disconnected-ports", |s| {
        online(s, idle(false));
        document_ports(s);
    }),
    ("blocked-while-disconnected", |s| online(s, idle(true))),
    ("connect-failed", |s| {
        online(s, idle(false));
        s.notice = Some(Notice {
            text: "Could not connect. No proxy is set up for Sweden.".to_owned(),
            is_error: true,
        });
    }),
    ("connecting-first-stage", |s| {
        online(s, connecting(Mode::Tunnel, ConnectStage::Blocking));
    }),
    ("connecting", |s| {
        online(s, connecting(Mode::Tunnel, ConnectStage::StartingTunnel));
    }),
    ("system-proxy-connecting", |s| {
        online(
            s,
            connecting(Mode::SystemProxy, ConnectStage::StartingTunnel),
        );
    }),
    ("connected", |s| online(s, connected(s.now, Mode::Tunnel))),
    ("connected-details", |s| {
        scene(s, "connected");
        s.details_open = true;
    }),
    // The usual three warnings at once: one below the header and the others with the details.
    ("connected-ports", |s| {
        online(s, connected(s.now, Mode::Tunnel));
        let snapshot = snapshot(s);
        snapshot.refused_ports = vec![25, 993];
        snapshot.other_vpn = Some("Tailscale".to_owned());
        if let Some(usage) = &mut snapshot.usage {
            usage.month.down = 3_800_000_000;
        }
        s.price = Some(3000);
        s.details_open = true;
    }),
    ("connected-near-cap", |s| {
        online(s, connected(s.now, Mode::Tunnel));
        if let Some(usage) = &mut snapshot(s).usage {
            usage.month.down = 3_800_000_000;
        }
    }),
    ("ip-options", |s| {
        scene(s, "connected-sticky");
        s.ip_menu = true;
    }),
    ("ip-mode", |s| {
        scene(s, "connected-sticky");
        if let TunnelState::Connected {
            source, country, ..
        } = snapshot(s).status.state
        {
            s.pages.push(Page::Session(source, country));
            s.sticky = true;
            s.session_minutes = TextEdit::new("30".to_owned());
        }
    }),
    ("connected-sticky", |s| {
        online(s, connected(s.now, Mode::Tunnel));
        snapshot(s).status.session = Some(ekorre_core::IpSession {
            mode: ekorre_core::SessionMode::Sticky,
            minutes: Some(30),
            limits: Some([1, 1440]),
        });
    }),
    ("connected-disputed", |s| {
        let mut state = connected(s.now, Mode::Tunnel);
        if let TunnelState::Connected { exit: seen, .. } = &mut state {
            *seen = Some(exit(s.now, "BE", CountryVerdict::Disputed));
        }
        online(s, state);
    }),
    // A plain line of a provider that picks the country itself, saved under another one.
    ("connected-random-country", |s| {
        let mut state = connected(s.now, Mode::Tunnel);
        if let TunnelState::Connected {
            country: picked,
            exit: seen,
            ..
        } = &mut state
        {
            *picked = country("IL");
            *seen = Some(exit(s.now, "IN", CountryVerdict::Disputed));
        }
        online(s, state);
        if let Ok(inventory) = &mut snapshot(s).inventory {
            let source = &mut inventory.sources[0];
            source.label = "pr.oxylabs.io:7777".to_owned();
            source.countries = vec![country("IL")];
            source.country_override = Some(country("IL"));
        }
    }),
    // Right after connecting through a proxy that nothing has checked.
    ("connected-unchecked", |s| {
        let mut state = connected(s.now, Mode::Tunnel);
        if let TunnelState::Connected { exit, source, .. } = &mut state {
            *exit = None;
            *source = id(3);
        }
        online(s, state);
        s.details_open = true;
    }),
    ("system-proxy", |s| {
        online(s, connected(s.now, Mode::SystemProxy));
    }),
    ("system-proxy-failed", |s| {
        online(s, blocked(Mode::SystemProxy, timeout(), None));
    }),
    ("disconnecting", |s| online(s, TunnelState::Disconnecting)),
    ("blocked", |s| {
        let retry_at = Some(UnixMillis(s.now.0 + 12_000));
        online(s, blocked(Mode::Tunnel, timeout(), retry_at));
    }),
    // The longest name of a country, together with a warning and the longest advice.
    ("blocked-long", |s| {
        let reason = BlockReason::UpstreamFailed {
            failure: UpstreamFailure::AuthRejected,
        };
        let mut state = blocked(Mode::Tunnel, reason, None);
        if let TunnelState::Blocked { country: place, .. } = &mut state {
            *place = country("GS");
        }
        online(s, state);
        snapshot(s).other_vpn = Some("Tailscale".to_owned());
    }),
    ("blocked-cap", |s| {
        online(s, blocked(Mode::Tunnel, BlockReason::DataCapReached, None));
        if let Some(usage) = &mut snapshot(s).usage {
            usage.monthly_cap_bytes = Some(2_000_000_000);
        }
    }),
    ("blocked-no-proxy", |s| {
        online(
            s,
            blocked(Mode::Tunnel, BlockReason::NoProxyForCountry, None),
        );
    }),
    ("sign-in-question", |s| {
        scene(s, "blocked");
        s.confirm = Some(Confirm::SignIn);
    }),
    ("signing-in", |s| {
        let at = UnixMillis(s.now.0 + 240_000);
        online(
            s,
            TunnelState::Disconnected {
                blocking: false,
                resume: Some(Resume {
                    country: country("SE"),
                    at,
                }),
            },
        );
    }),
    ("error", |s| {
        online(
            s,
            TunnelState::Error {
                reason: ErrorReason::FirewallFailed {
                    detail: "nft: permission denied".to_owned(),
                },
            },
        );
    }),
    ("error-config", |s| {
        online(
            s,
            TunnelState::Error {
                reason: ErrorReason::ConfigUnreadable {
                    detail: "permission denied".to_owned(),
                },
            },
        );
    }),
    ("countries", |s| page(s, Page::Countries)),
    ("countries-open", |s| {
        scene(s, "connected");
        s.pages = vec![Page::Countries];
        for code in ["NL", "SE"] {
            s.opened.insert((CountryList::All, country(code)));
        }
    }),
    ("countries-search", |s| {
        page(s, Page::Countries);
        s.search = TextEdit::new("an");
    }),
    ("countries-no-match", |s| {
        page(s, Page::Countries);
        s.search = TextEdit::new("atlantis");
    }),
    ("countries-empty", |s| {
        scene(s, "empty");
        s.pages = vec![Page::Countries];
    }),
    ("proxies", |s| page(s, Page::Proxies)),
    ("proxies-empty", |s| {
        scene(s, "empty");
        s.pages = vec![Page::Proxies];
    }),
    ("proxy", |s| page(s, Page::Proxy(id(1)))),
    ("proxy-disputed", |s| page(s, Page::Proxy(id(2)))),
    ("proxy-failed", |s| page(s, Page::Proxy(id(4)))),
    ("proxy-account", |s| {
        page(s, Page::Proxy(id(3)));
        document_ports(s);
    }),
    ("remove-question", |s| {
        page(s, Page::Proxy(id(1)));
        s.confirm = Some(Confirm::Remove(id(1)));
    }),
    ("paste", |s| {
        page(s, Page::Paste);
        s.import.text = TextEdit::new(
            "203.0.113.7:8080:alice:s3cret\nproxy.example.com:8080:alice:12345\n203.0.113.8\n",
        );
        s.import.refresh();
    }),
    // Ekorre can ask this provider for a country.
    ("paste-any-country", |s| {
        scene(s, "paste-random-country");
        s.import.text = TextEdit::new(
            "gate.decodo.com:10001:alice:s3cret\ngate.decodo.com:10002:alice:s3cret\n",
        );
        s.import.refresh();
    }),
    ("any-country", |s| {
        page(s, Page::Countries);
        let sources: Vec<ProxySource> = (1..=2)
            .map(|number| {
                ProxySource::Static(StaticProxy {
                    id: id(number),
                    scheme: Scheme::Http,
                    host: "gate.decodo.com".to_owned(),
                    port: 10_000 + u16::from(number),
                    username: Some("alice".to_owned()),
                    country: Some(country("IL")),
                })
            })
            .collect();
        s.recent.clear();
        snapshot(s).inventory = Ok(Inventory {
            countries: group_by_country(&sources, |_| None),
            sources: sources.iter().map(|source| source.view(None)).collect(),
        });
    }),
    ("proxy-any-country", |s| {
        scene(s, "any-country");
        s.pages = vec![Page::Proxy(id(1))];
    }),
    ("paste-random-country", |s| {
        page(s, Page::Paste);
        s.import.text = TextEdit::new(
            "pr.oxylabs.io:7777:customer-alice:s3cret\npr.oxylabs.io:7777:customer-bob:s3cret\n",
        );
        s.import.country = Some(country("IL"));
        s.import.refresh();
    }),
    ("paste-empty", |s| page(s, Page::Paste)),
    ("account", |s| {
        page(s, Page::Account);
        s.account.username = TextEdit::new("alice");
        s.account.password = SecretInput::new("s3cret".to_owned());
        s.account.countries.insert(country("SE"));
    }),
    // A provider that knows its users by their address.
    ("account-no-login", |s| {
        page(s, Page::Account);
        let mut template = s.account.template();
        template.name = "Office gateway".to_owned();
        template.rotating.endpoint = "{country}.gate.example.com:7000".to_owned();
        template.rotating.username.clear();
        template.rotating.password.clear();
        template.sticky = None;
        s.account.presets.push(template);
        s.account.choose_preset(Some(s.account.presets.len() - 1));
        s.account.countries.insert(country("SE"));
    }),
    ("pick-account", |s| {
        scene(s, "account");
        s.pages.push(Page::Pick(Pick::Account));
    }),
    ("account-custom", |s| {
        page(s, Page::Account);
        s.account.choose_preset(None);
        s.account.session = ekorre_core::SessionMode::Sticky;
        s.account_error = Some("Give the provider a name.".to_owned());
    }),
    ("pick", |s| {
        page(s, Page::Proxy(id(1)));
        s.pages.push(Page::Pick(Pick::Proxy(id(1))));
    }),
    ("settings", |s| page(s, Page::Settings)),
    ("settings-auto-connect", |s| {
        page(s, Page::Settings);
        auto_connect(s);
    }),
    ("pick-auto-connect", |s| {
        scene(s, "settings-auto-connect");
        s.pages.push(Page::Pick(Pick::AutoConnect));
    }),
    ("settings-offline", |s| {
        s.daemon = Daemon::Offline(Problem::NotRunning);
        s.pages = vec![Page::Settings];
    }),
    ("data", |s| sub_page(s, Page::Data)),
    ("exit-check", |s| sub_page(s, Page::ExitCheck)),
    ("browser", |s| {
        sub_page(s, Page::Browser);
        s.browser = Some(
            "Firefox: ready to pair, through\n\
             /home/alice/.mozilla/native-messaging-hosts/dev.micr.ekorre.json\n\
             Chromium: not installed. Run ekorre-nmh install"
                .to_owned(),
        );
    }),
    ("configuration", |s| sub_page(s, Page::Configuration)),
    ("replace-question", |s| {
        sub_page(s, Page::Configuration);
        let proxy = |number| {
            ProxySource::Static(StaticProxy {
                id: id(number),
                scheme: Scheme::Http,
                host: format!("203.0.113.{number}"),
                port: 8080,
                username: None,
                country: None,
            })
        };
        s.confirm = Some(Confirm::ReplaceConfig(Box::new(ConfigExport {
            config: Config {
                sources: (1..=3).map(proxy).collect(),
                ..Config::default()
            },
            secrets: None,
        })));
    }),
    ("service", |s| {
        sub_page(s, Page::Service);
        s.setup = Setup::Ready { is_installed: true };
    }),
    ("service-stopped", |s| {
        offline_mac(s, Problem::NotRunning, true);
        s.pages = vec![Page::Settings, Page::Service];
    }),
    ("remove-service-question", |s| {
        scene(s, "service");
        s.confirm = Some(Confirm::RemoveService);
    }),
    ("about", |s| sub_page(s, Page::About)),
    ("update-available", |s| {
        online(s, connected(s.now, Mode::Tunnel));
        s.pages = vec![Page::Settings, Page::About];
        s.updates.found = Found::Newer("9.10.2".to_owned());
        // On macOS only the app can put a new one in its place.
        if cfg!(target_os = "macos") {
            s.setup = Setup::Ready { is_installed: true };
        }
    }),
    ("update-by-hand", |s| {
        scene(s, "update-available");
        snapshot(s).installs_updates = false;
    }),
    ("update-installing", |s| {
        scene(s, "update-available");
        s.updates.installing = true;
    }),
    ("update-restarting", |s| {
        s.daemon = Daemon::Offline(Problem::NotRunning);
        s.updates.installing = true;
    }),
    ("update-failed", |s| {
        scene(s, "update-available");
        s.updates.found = Found::Failed("GitHub gave no answer through your proxy.".to_owned());
    }),
];

/// The time in seconds and what happens then. The daemon says most of it, as it does in the program.
pub type Story = &'static [(f64, fn(&mut State, &mut Tx))];

/// Kept apart from [`SCENES`], because the tests look at each of those at rest.
pub const STORIES: &[Scene] = &[
    ("story-connect", |s| {
        online(s, idle(false));
        s.story = &[
            (0.5, |s, tx| hear(s, tx, stage(ConnectStage::Blocking))),
            (1.5, |s, tx| {
                hear(s, tx, stage(ConnectStage::ResolvingGateway));
            }),
            (2.5, |s, tx| {
                hear(s, tx, stage(ConnectStage::StartingTunnel));
            }),
            (3.5, |s, tx| hear(s, tx, stage(ConnectStage::CheckingExit))),
            (4.5, |s, tx| hear(s, tx, connected(s.now, Mode::Tunnel))),
        ];
    }),
    ("story-disconnect", |s| {
        online(s, connected(s.now, Mode::Tunnel));
        s.story = &[(0.5, |s, tx| hear(s, tx, idle(false)))];
    }),
    ("story-blocked", |s| {
        online(s, stage(ConnectStage::CheckingExit));
        s.story = &[(0.5, |s, tx| {
            hear(s, tx, blocked(Mode::Tunnel, timeout(), None));
        })];
    }),
    ("story-cancel", |s| {
        online(s, idle(false));
        s.story = &[
            (0.5, |s, tx| hear(s, tx, stage(ConnectStage::Blocking))),
            (0.6, |s, tx| hear(s, tx, idle(false))),
            (0.7, |s, tx| hear(s, tx, stage(ConnectStage::Blocking))),
            (0.9, |s, tx| hear(s, tx, connected(s.now, Mode::Tunnel))),
            (0.98, |s, tx| hear(s, tx, idle(false))),
        ];
    }),
    ("story-switch", |s| {
        online(s, connected(s.now, Mode::Tunnel));
        s.story = &[
            (0.5, |s, tx| {
                hear(s, tx, in_japan(stage(ConnectStage::Blocking)));
            }),
            (1.5, |s, tx| {
                hear(s, tx, in_japan(connected(s.now, Mode::Tunnel)));
            }),
        ];
    }),
    ("story-start", |s| {
        s.story = &[(2.5, |s, tx| {
            let mut later = State::detached();
            online(&mut later, idle(false));
            if let Daemon::Online(snapshot) = later.daemon {
                s.apply(Update::Online(snapshot), tx);
            }
        })];
    }),
    ("story-notice", |s| {
        online(s, idle(false));
        s.story = &[
            (0.5, |s, tx| {
                let refusal = "No proxy is set up for Sweden.".to_owned();
                s.apply(Update::Reply(Task::Connect, Err(refusal)), tx);
            }),
            (1.5, |s, tx| {
                s.notice = None;
                tx.animated();
            }),
        ];
    }),
    ("story-pages", |s| {
        online(s, idle(false));
        s.story = &[
            (0.5, |s, tx| s.open(Page::Settings, tx)),
            (1.5, |s, tx| s.back(tx)),
        ];
    }),
    ("story-check", |s| {
        online(s, connected(s.now, Mode::Tunnel));
        s.details_open = true;
        s.story = &[(0.5, |s, _| s.probe(id(1), None))];
    }),
    // For the video: from the first look at the service to a new country, a block and the end.
    ("story", |s| {
        s.story = &[
            (1.6, |s, tx| {
                let mut later = State::detached();
                online(&mut later, idle(false));
                if let Daemon::Online(snapshot) = later.daemon {
                    s.apply(Update::Online(snapshot), tx);
                }
            }),
            (2.8, |s, tx| hear(s, tx, stage(ConnectStage::Blocking))),
            (3.8, |s, tx| {
                hear(s, tx, stage(ConnectStage::ResolvingGateway));
            }),
            (4.6, |s, tx| {
                hear(s, tx, stage(ConnectStage::StartingTunnel));
            }),
            (5.4, |s, tx| hear(s, tx, stage(ConnectStage::CheckingExit))),
            (6.2, |s, tx| hear(s, tx, connected(s.now, Mode::Tunnel))),
            (8.0, |s, tx| {
                hear(s, tx, in_japan(stage(ConnectStage::Blocking)));
            }),
            (8.8, |s, tx| {
                hear(s, tx, in_japan(stage(ConnectStage::StartingTunnel)));
            }),
            (9.6, |s, tx| {
                hear(s, tx, in_japan(connected(s.now, Mode::Tunnel)));
            }),
            (11.2, |s, tx| {
                hear(s, tx, in_japan(stage(ConnectStage::CheckingExit)));
            }),
            (12.2, |s, tx| {
                hear(s, tx, in_japan(blocked(Mode::Tunnel, timeout(), None)));
            }),
            (14.0, |s, tx| {
                hear(s, tx, in_japan(connected(s.now, Mode::Tunnel)))
            }),
            (15.4, |s, tx| hear(s, tx, idle(false))),
        ];
    }),
];

/// For the command line.
pub fn all() -> &'static [Scene] {
    [SCENES, STORIES].concat().leak()
}

/// Plays what the story of the scene has for this moment. Returns true when something happened.
pub fn tell(s: &mut State, seconds: f64, tx: &mut Tx) -> bool {
    let mut has_changed = false;
    while let Some(((at, happens), later)) = s.story.split_first() {
        if *at > seconds {
            tx.wake_at(*at);
            break;
        }
        s.story = later;
        happens(s, tx);
        has_changed = true;
    }
    has_changed
}

fn hear(s: &mut State, tx: &mut Tx, state: TunnelState) {
    let status = Status::new(state);
    s.apply(Update::Event(Event::StatusChanged { status }), tx);
}

fn stage(stage: ConnectStage) -> TunnelState {
    connecting(Mode::Tunnel, stage)
}

fn in_japan(mut state: TunnelState) -> TunnelState {
    match &mut state {
        TunnelState::Connecting { country: place, .. }
        | TunnelState::Connected { country: place, .. }
        | TunnelState::Blocked { country: place, .. } => *place = country("JP"),
        _ => {}
    }
    state
}

/// Applies the scene with this name to `state`.
pub fn scene(state: &mut State, name: &str) {
    let (_, apply) = SCENES
        .iter()
        .find(|(known, _)| *known == name)
        .expect("the scene exists");
    apply(state);
}

fn offline_mac(s: &mut State, problem: Problem, is_installed: bool) {
    s.daemon = Daemon::Offline(problem);
    s.setup = Setup::Ready { is_installed };
}

fn page(s: &mut State, page: Page) {
    online(s, idle(false));
    s.pages = vec![page];
}

/// Gives the sample account a provider that opens only two ports.
fn document_ports(s: &mut State) {
    if let Ok(inventory) = &mut snapshot(s).inventory {
        for source in &mut inventory.sources {
            if source.id == id(3) {
                source.documented_ports = vec![80, 443];
            }
        }
    }
}

/// A page that opens from the settings.
fn sub_page(s: &mut State, page: Page) {
    online(s, idle(false));
    s.pages = vec![Page::Settings, page];
}

fn auto_connect(s: &mut State) {
    if let Some(settings) = &mut snapshot(s).settings {
        settings.auto_connect = Some(country("SE"));
    }
}

pub fn country(code: &str) -> CountryCode {
    code.parse().expect("a real country")
}

/// Fixed IDs, so that pictures and element keys stay the same between runs.
pub fn id(number: u8) -> SourceId {
    let text = format!("\"000000{number:02}-0000-4000-8000-000000000000\"");
    serde_json::from_str(&text).expect("a well-formed ID")
}

fn snapshot(s: &mut State) -> &mut Snapshot {
    match &mut s.daemon {
        Daemon::Online(snapshot) => snapshot,
        Daemon::Starting | Daemon::Offline(_) => panic!("the scene is not online"),
    }
}

pub fn idle(blocking: bool) -> TunnelState {
    TunnelState::Disconnected {
        blocking,
        resume: None,
    }
}

pub fn connecting(mode: Mode, stage: ConnectStage) -> TunnelState {
    TunnelState::Connecting {
        country: country("SE"),
        mode,
        stage,
    }
}

pub fn blocked(mode: Mode, reason: BlockReason, retry_at: Option<UnixMillis>) -> TunnelState {
    TunnelState::Blocked {
        country: country("SE"),
        mode,
        reason,
        retry_at,
    }
}

pub fn timeout() -> BlockReason {
    BlockReason::UpstreamFailed {
        failure: UpstreamFailure::Timeout,
    }
}

pub fn connected(now: UnixMillis, mode: Mode) -> TunnelState {
    TunnelState::Connected {
        country: country("SE"),
        mode,
        source: id(1),
        exit: Some(exit(now, "SE", CountryVerdict::Match)),
        since: now,
    }
}

fn exit(now: UnixMillis, code: &str, verdict: CountryVerdict) -> ExitObservation {
    ExitObservation {
        ip: "198.51.100.24".parse().expect("an address"),
        country: Some(country(code)),
        verdict,
        observed_at: now,
    }
}

/// A daemon with four proxies in this state.
pub fn online(s: &mut State, state: TunnelState) {
    use crate::launch::Browser;
    s.browsers = vec![Browser::Firefox, Browser::Chrome, Browser::Chromium];
    let now = s.now;
    let report = |source, seen, verdict| ProbeReport {
        source,
        country: None,
        tcp: Check::Works,
        remote_dns: Check::Works,
        udp: Check::Failed {
            failure: UpstreamFailure::UdpUnsupported,
        },
        ports: vec![PortCheck {
            port: 443,
            check: Check::Works,
        }],
        exit: Some(exit(now, seen, verdict)),
        checked_at: UnixMillis(now.0 - 300_000),
    };
    let failed_report = ProbeReport {
        tcp: Check::Failed {
            failure: UpstreamFailure::Unreachable,
        },
        remote_dns: Check::NotTested,
        udp: Check::NotTested,
        ports: vec![],
        exit: None,
        ..report(id(4), "SE", CountryVerdict::Unknown)
    };
    let single = |number: u8, label: &str, codes: &[&str], last_probe| SourceView {
        id: id(number),
        label: label.to_owned(),
        scheme: Scheme::Http,
        username: Some("alice".to_owned()),
        countries: codes.iter().map(|code| country(code)).collect(),
        documented_ports: vec![],
        last_probe,
        is_account: false,
        country_override: None,
    };
    let entry = |code: Option<&str>, sources, disputed| CountryEntry {
        country: code.map(country),
        sources,
        disputed,
        on_request: false,
    };
    let inventory = Inventory {
        countries: vec![
            entry(Some("DE"), 1, false),
            entry(Some("JP"), 1, false),
            entry(Some("NL"), 1, true),
            entry(Some("SE"), 2, false),
            entry(None, 1, false),
        ],
        sources: vec![
            single(
                1,
                "203.0.113.7:8080",
                &["SE"],
                Some(report(id(1), "SE", CountryVerdict::Match)),
            ),
            SourceView {
                country_override: Some(country("NL")),
                ..single(
                    2,
                    "proxy-with-a-very-long-name.datacenter.example.com:31280",
                    &["NL"],
                    Some(report(id(2), "BE", CountryVerdict::Disputed)),
                )
            },
            SourceView {
                scheme: Scheme::Socks5,
                is_account: true,
                ..single(3, "Decodo residential", &["DE", "JP", "SE"], None)
            },
            SourceView {
                username: None,
                ..single(4, "203.0.113.9:3128", &[], Some(failed_report))
            },
        ],
    };
    let settings = Settings {
        monthly_cap_bytes: Some(5_000_000_000),
        ..Settings::default()
    };
    s.settings.cap = TextEdit::new("5");
    s.settings.exit_check = TextEdit::new(settings.exit_check_url.clone());
    s.recent = vec![country("SE"), country("JP")];
    s.daemon = Daemon::Online(Box::new(Snapshot {
        status: Status::new(state),
        daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
        installs_updates: true,
        settings: Some(settings),
        usage: Some(Usage {
            session: ByteCount {
                up: 12_000_000,
                down: 108_000_000,
            },
            month: ByteCount {
                up: 400_000_000,
                down: 1_700_000_000,
            },
            monthly_cap_bytes: Some(5_000_000_000),
        }),
        inventory: Ok(inventory),
        refused_ports: vec![],
        other_vpn: None,
    }));
}

fn scope_routes(s: &mut State, count: usize) {
    scene(s, "scope");
    let long = country("GS");
    if count > 1 {
        s.launch_country = Some(long);
        snapshot(s)
            .inventory
            .as_mut()
            .unwrap()
            .countries
            .push(CountryEntry {
                country: Some(long),
                sources: 1,
                disputed: false,
                on_request: false,
            });
        s.executable = Some(
            "/home/Jo/Downloads/northwind-remote-inventory-client-2026.3.1-x86_64.AppImage".into(),
        );
    }
    let names = [
        "Firefox",
        "northwind-remote-inventory-client-2026.3.1-x86_64.AppImage",
        "Q",
        "Ångström & Co",
        "東京",
        "Google Chrome",
        "Chromium",
        "Microsoft Edge",
    ];
    for n in 0..count {
        let place = [country("JP"), long, country("SE")][n % 3];
        s.launches.push((
            uuid::Uuid::from_u128(n as u128 + 1),
            place,
            names[n % names.len()].into(),
        ));
    }
}
