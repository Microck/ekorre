use std::{sync::Arc, time::Duration};

use ekorre_core::{
    AccountSpec, BlockReason, CountryVerdict, EndpointTemplate, ErrorReason, Mode, Protection,
    ProviderTemplate, Scheme, Secret, SessionMode, TunnelState, UpstreamFailure,
    ipc::{ErrorCode, Event, NewAccount, Request, Response},
};
use ekorre_net::{
    FirewallPolicy, PlatformEvent,
    testing::{Call, ProxyKind, TestPlatform, TestProxy, echo_server, release_service},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::{Daemon, Session, code, ip, proxy, within};

const SWEDEN: &str = "192.0.2.24";

fn connect(session: &Session, country: &str) {
    session.ask(Request::Connect {
        country: code(country),
    });
}

fn block_reason(state: &TunnelState) -> &BlockReason {
    match state {
        TunnelState::Blocked { reason, .. } => reason,
        other => panic!("{other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_firewall_is_first_in_and_last_out() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Socks5, SWEDEN).await;
    let source = session.add(&proxy, "SE");
    let upstreams = vec![ip("127.0.0.1")];
    let before = daemon.platform.calls().len();

    connect(&session, "SE");
    let status = session.connected().await;
    assert_eq!(status.protection, Protection::FullDevice);
    let TunnelState::Connected {
        source: used, exit, ..
    } = status.state
    else {
        unreachable!()
    };
    assert_eq!(used, source);
    let exit = exit.unwrap();
    assert_eq!(exit.ip, ip(SWEDEN));
    assert_eq!(exit.verdict, CountryVerdict::Match);

    let block = |upstreams| {
        Call::Firewall(FirewallPolicy::Block {
            upstreams,
            lan: true,
            tunnel: None,
        })
    };
    assert_eq!(
        daemon.platform.calls()[before..],
        [
            block(vec![]),
            block(upstreams.clone()),
            Call::Pin(upstreams.clone()),
            Call::OpenTunnel,
            Call::Firewall(FirewallPolicy::Tunnel {
                interface: "test0".into(),
                upstreams,
                lan: true,
                // This proxy carries it.
                allow_udp: true,
            }),
        ]
    );

    let before = daemon.platform.calls().len();
    session.ask(Request::Disconnect);
    let status = session
        .state(|state| matches!(state, TunnelState::Disconnected { .. }))
        .await;
    assert_eq!(status.protection, Protection::None);
    let platform = Arc::clone(&daemon.platform);
    drop(session);
    daemon.stop().await;
    assert_eq!(
        platform.calls()[before..],
        [
            Call::CloseTunnel,
            // The way to the proxy ends after the tunnel that used it.
            block(vec![]),
            Call::Pin(vec![]),
            Call::Firewall(FirewallPolicy::Open)
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_firewall_that_fails_stops_everything() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&proxy, "SE");
    daemon.platform.fail_firewall(true);
    connect(&session, "SE");
    let status = session
        .state(|state| matches!(state, TunnelState::Error { .. }))
        .await;
    assert_eq!(status.protection, Protection::None, "nothing to promise");
    assert!(!daemon.platform.calls().contains(&Call::OpenTunnel));
    assert_eq!(proxy.requests(), Vec::<String>::new());

    daemon.platform.fail_firewall(false);
    connect(&session, "SE");
    session.connected().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn failover_stays_in_the_country() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let first = proxy(ProxyKind::Http, SWEDEN).await;
    let second = proxy(ProxyKind::Socks5, SWEDEN).await;
    let german = proxy(ProxyKind::Http, "198.51.100.24").await;
    session.add(&first, "SE");
    let fallback = session.add(&second, "SE");
    session.add(&german, "DE");

    first.reject_logins();
    connect(&session, "SE");
    let status = session.connected().await;
    assert!(
        matches!(status.state, TunnelState::Connected { source, .. } if source == fallback),
        "{status:?}"
    );

    // The last Swedish proxy fails while programs use it. Another country must not take over.
    second.reject_logins();
    let lease = match session.ask(Request::OpenLease {
        country: code("SE"),
    }) {
        Response::Lease { lease } => lease,
        other => panic!("{other:?}"),
    };
    let mut program = TcpStream::connect((lease.host, lease.port)).await.unwrap();
    let request = connect_request("exit.test:443", &lease.username, &lease.password);
    program.write_all(request.as_bytes()).await.unwrap();
    let status = session.blocked().await;
    assert_eq!(status.protection, Protection::Blocking);
    assert_eq!(
        *block_reason(&status.state),
        BlockReason::UpstreamFailed {
            failure: UpstreamFailure::AuthRejected
        }
    );
    assert_eq!(german.requests(), Vec::<String>::new());
}

fn connect_request(target: &str, username: &str, password: &Secret) -> String {
    let login = super::leases::basic(&format!("{username}:{}", password.expose()));
    format!("CONNECT {target} HTTP/1.1\r\nProxy-Authorization: Basic {login}\r\n\r\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sticky_account_never_fails_over() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let service =
        ekorre_net::testing::exit_service("127.0.0.1:0".parse().unwrap(), ip(SWEDEN)).await;
    // No fixed login, because the session token in it is random.
    let provider = TestProxy::start(ProxyKind::Http, None).await;
    provider.route("exit.test:443", service);
    let form = |username: &str| EndpointTemplate {
        endpoint: "127.0.0.1:{port}".into(),
        scheme_endpoints: Default::default(),
        username: username.into(),
        password: "{password}".into(),
    };
    session.ask(Request::AddAccount {
        account: NewAccount {
            spec: AccountSpec {
                template: ProviderTemplate {
                    id: "test".into(),
                    name: "Test".into(),
                    schemes: vec![Scheme::Http],
                    rotating: form("{username}-{country}"),
                    sticky: Some(form("{username}-{country}-{session}")),
                    documented_ports: vec![80, 443],
                    docs_url: None,
                },
                scheme: Scheme::Http,
                username: "alice".into(),
                port: Some(provider.address().port()),
                countries: vec![code("SE")],
                session: SessionMode::Sticky,
            },
            password: Secret::new("pw"),
        },
    });
    let spare = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&spare, "SE");

    connect(&session, "SE");
    let initial = session.connected().await;
    let TunnelState::Connected { source, .. } = initial.state else {
        panic!()
    };
    assert_eq!(initial.session.unwrap().mode, SessionMode::Sticky);
    assert_eq!(provider.requests(), ["exit.test:443"]);
    let change = |mode, minutes| Request::ChangeSession {
        source,
        country: code("SE"),
        mode,
        minutes,
    };
    session.refusal(change(SessionMode::Sticky, Some(60)));
    assert_eq!(session.status(), initial);
    for mode in [
        SessionMode::Rotating,
        SessionMode::Sticky,
        SessionMode::Sticky,
    ] {
        session.ask(change(mode, None));
        let next = session.connected().await;
        assert_eq!(next.session.unwrap().mode, mode);
        assert!(
            matches!(next.state,TunnelState::Connected{source:actual,country,..} if actual==source && country==code("SE"))
        );
    }
    assert_eq!(provider.requests().len(), 4);
    provider.reject_logins();
    daemon.platform.emit(PlatformEvent::Woke);
    let status = session.blocked().await;
    assert_eq!(
        *block_reason(&status.state),
        BlockReason::UpstreamFailed {
            failure: UpstreamFailure::AuthRejected
        }
    );
    assert_eq!(spare.requests(), Vec::<String>::new());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_cap_blocks_and_a_higher_cap_reconnects() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&proxy, "SE");
    connect(&session, "SE");
    session.connected().await;
    let used = session
        .event(|event| match event {
            Event::UsageChanged { usage } => Some(usage.month.billing_estimate()),
            _ => None,
        })
        .await;
    assert!(
        used > 1000,
        "the exit check alone takes more than {used} bytes"
    );

    session.change_settings(|settings| settings.monthly_cap_bytes = Some(1000));
    let status = session.blocked().await;
    assert_eq!(*block_reason(&status.state), BlockReason::DataCapReached);
    assert_eq!(status.protection, Protection::Blocking);

    session.change_settings(|settings| settings.monthly_cap_bytes = Some(1_000_000));
    session.connected().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_network_change_blocks_until_the_exit_is_checked_again() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&proxy, "SE");
    connect(&session, "SE");
    session.connected().await;

    for event in [PlatformEvent::Woke, PlatformEvent::RouteChanged] {
        let checks = proxy.requests().len();
        daemon.platform.emit(event);
        session
            .state(|state| matches!(state, TunnelState::Connecting { .. }))
            .await;
        session.connected().await;
        assert_eq!(proxy.requests().len(), checks + 1, "a new exit check");
    }
    daemon.platform.emit(PlatformEvent::Offline);
    let status = session.blocked().await;
    assert_eq!(*block_reason(&status.state), BlockReason::Offline);
    daemon.platform.emit(PlatformEvent::Online);
    session.connected().await;

    daemon
        .platform
        .emit(PlatformEvent::VpnConflict("Tailscale".into()));
    let name = session
        .event(|event| match event {
            Event::VpnConflict { name } => Some(name),
            _ => None,
        })
        .await;
    assert_eq!(name, "Tailscale");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_tunnel_blocks_and_comes_back() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&proxy, "SE");
    connect(&session, "SE");
    session.connected().await;
    daemon.platform.break_tunnel();
    let status = session.blocked().await;
    assert!(
        matches!(
            block_reason(&status.state),
            BlockReason::TunnelFailed { .. }
        ),
        "{status:?}"
    );
    assert_eq!(status.protection, Protection::Blocking);
    // The first retry comes after two seconds, also while a client keeps the daemon busy.
    within(async {
        while !matches!(session.status().state, TunnelState::Connected { .. }) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unanswered_exit_check_still_connects() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    // Leads nowhere, so the service cannot answer. The proxy itself works.
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    session.add(&proxy, "SE");
    connect(&session, "SE");
    let status = session.connected().await;
    assert!(
        matches!(status.state, TunnelState::Connected { exit: None, .. }),
        "{status:?}"
    );
}

/// The service of the check is one destination. Whatever the proxy answers about it, programs can
/// use the proxy for every other one.
#[tokio::test(flavor = "multi_thread")]
async fn a_strange_answer_about_the_exit_check_does_not_cost_the_connection() {
    for kind in [ProxyKind::Http, ProxyKind::Socks5] {
        let daemon = Daemon::start().await;
        let mut session = daemon.connect();
        // HTTP status 500, or its like in SOCKS.
        let proxy = TestProxy::start(kind, None).await;
        proxy
            .stumble("exit.test:443")
            .route("echo.test:7", echo_server().await);
        let source = session.add(&proxy, "SE");
        let spare = super::proxy(kind, SWEDEN).await;
        session.add(&spare, "SE");
        connect(&session, "SE");
        let status = session.connected().await;
        assert!(
            matches!(status.state, TunnelState::Connected { source: used, exit: None, .. }
                if used == source),
            "{status:?}"
        );
        assert_eq!(status.protection, Protection::FullDevice);
        assert!(spare.requests().is_empty(), "nothing failed over");
    }
}

/// It ignores UDP and answers "general failure" for the check alone. Programs can use it.
#[tokio::test(flavor = "multi_thread")]
async fn a_usable_proxy_with_flaws_connects() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = TestProxy::start(ProxyKind::Socks5SilentOnUdp, None).await;
    proxy
        .fail("exit.test:443")
        .route("echo.test:7", echo_server().await);
    session.add(&proxy, "SE");
    connect(&session, "SE");
    let status = session.connected().await;
    assert!(
        matches!(status.state, TunnelState::Connected { exit: None, .. }),
        "{status:?}"
    );
    assert_eq!(status.protection, Protection::FullDevice);
    assert!(
        matches!(
            daemon.platform.firewall(),
            Some(FirewallPolicy::Tunnel {
                allow_udp: false,
                ..
            })
        ),
        "{:?}",
        daemon.platform.firewall()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn blocking_while_disconnected_is_confirmed_before_it_is_claimed() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    assert_eq!(session.status().protection, Protection::None);
    session.change_settings(|settings| settings.block_when_disconnected = true);
    let status = session
        .state(|state| matches!(state, TunnelState::Disconnected { blocking: true, .. }))
        .await;
    assert_eq!(status.protection, Protection::Blocking);
    let block = FirewallPolicy::Block {
        upstreams: vec![],
        lan: true,
        tunnel: None,
    };
    assert_eq!(daemon.platform.firewall(), Some(block));
    let boot_block = |enabled, lan| Call::BootBlock { enabled, lan };
    assert!(daemon.platform.calls().contains(&boot_block(true, true)));

    session.change_settings(|settings| settings.allow_lan = false);
    session.change_settings(|settings| settings.block_when_disconnected = false);
    let boot_blocks: Vec<Call> = within(async {
        loop {
            let mut calls = daemon.platform.calls();
            calls.retain(|call| matches!(call, Call::BootBlock { .. }));
            if calls.last() == Some(&boot_block(false, false)) {
                return calls;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        boot_blocks.contains(&boot_block(true, false)),
        "it follows the LAN setting"
    );
    session
        .state(|state| {
            matches!(
                state,
                TunnelState::Disconnected {
                    blocking: false,
                    ..
                }
            )
        })
        .await;
    within(async {
        while daemon.platform.firewall() != Some(FirewallPolicy::Open) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

/// Connects to a proxy that is gone, which blocks, and asks for direct access.
async fn sign_in(session: &mut Session, minutes: u8) {
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&proxy, "SE");
    proxy.reject_logins();
    connect(session, "SE");
    session.blocked().await;
    session.ask(Request::SignInToNetwork { minutes });
    let status = session
        .state(|state| {
            matches!(
                state,
                TunnelState::Disconnected {
                    resume: Some(_),
                    ..
                }
            )
        })
        .await;
    assert_eq!(status.protection, Protection::None, "traffic is direct");
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_to_a_network_opens_only_what_it_needs() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let error = session.refusal(Request::SignInToNetwork { minutes: 5 });
    assert_eq!(error.code, ErrorCode::InvalidRequest, "nothing is blocked");
    for minutes in [0, 11] {
        let error = session.refusal(Request::SignInToNetwork { minutes });
        assert_eq!(error.code, ErrorCode::InvalidRequest);
    }
    sign_in(&mut session, 5).await;
    within(async {
        while daemon.platform.firewall() != Some(FirewallPolicy::SignIn) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    // Connecting early ends it, block first.
    connect(&session, "SE");
    let status = session
        .state(|state| {
            matches!(
                state,
                TunnelState::Connecting {
                    stage: ekorre_core::ConnectStage::ResolvingGateway,
                    ..
                }
            )
        })
        .await;
    assert_eq!(status.protection, Protection::Blocking);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "waits for a whole minute"]
async fn the_block_returns_by_itself_after_signing_in() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    sign_in(&mut session, 1).await;
    tokio::time::sleep(Duration::from_secs(55)).await;
    assert_eq!(daemon.platform.firewall(), Some(FirewallPolicy::SignIn));
    let status = session.blocked().await;
    assert_eq!(status.protection, Protection::Blocking);
    // Nothing comes between direct access and the full block.
    let calls = daemon.platform.calls();
    let sign_in = Call::Firewall(FirewallPolicy::SignIn);
    let after = calls.iter().rposition(|call| *call == sign_in).unwrap() + 1;
    let block = FirewallPolicy::Block {
        upstreams: vec![],
        lan: true,
        tunnel: None,
    };
    assert_eq!(calls[after], Call::Firewall(block));
}

#[tokio::test(flavor = "multi_thread")]
async fn system_proxy_mode_serves_programs_without_a_login() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    proxy.route("echo.test:7", echo_server().await);
    session.add(&proxy, "SE");
    session.change_settings(|settings| settings.mode = Mode::SystemProxy);
    connect(&session, "SE");
    let status = session.connected().await;
    assert_eq!(status.protection, Protection::ProxyAwareAppsOnly);
    let find_proxy = |calls: &[Call]| {
        calls.iter().rev().find_map(|call| match call {
            Call::SystemProxy(address) => Some(*address),
            _ => None,
        })
    };
    let address = find_proxy(&daemon.platform.calls()).unwrap().unwrap();
    assert_eq!(address.ip(), ip("127.0.0.1"));

    let mut program = TcpStream::connect(address).await.unwrap();
    program
        .write_all(b"CONNECT echo.test:7 HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    let mut reply = [0; 12];
    within(program.read_exact(&mut reply)).await.unwrap();
    assert_eq!(&reply, b"HTTP/1.1 200");

    // Back to the tunnel: the block comes first, and then the desktop gets its setting back.
    let before = daemon.platform.calls().len();
    session.change_settings(|settings| settings.mode = Mode::Tunnel);
    let status = session.connected().await;
    assert_eq!(status.protection, Protection::FullDevice);
    let calls = &daemon.platform.calls()[before..];
    let position = |wanted: fn(&Call) -> bool| calls.iter().position(wanted).unwrap();
    let blocked = position(|call| matches!(call, Call::Firewall(FirewallPolicy::Block { .. })));
    let restored = position(|call| *call == Call::SystemProxy(None));
    let opened = position(|call| *call == Call::OpenTunnel);
    assert!(blocked < restored && restored < opened, "{calls:?}");
}

fn desktop_changes(platform: &TestPlatform) -> Vec<Option<std::net::SocketAddr>> {
    let calls = platform.calls().into_iter();
    calls
        .filter_map(|call| match call {
            Call::SystemProxy(address) => Some(address),
            _ => None,
        })
        .collect()
}

/// After a reboot the daemon runs long before anyone logs in. The desktop still points at the port
/// of the last run, so nothing works in it until the old setting is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_desktop_that_was_missing_at_the_start_is_restored_later() {
    let folder = Arc::new(tempfile::tempdir().unwrap());
    let state = folder.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::write(state.join("access.json"), r#"{"users":[1000]}"#).unwrap();
    let platform = TestPlatform::default();
    platform.hide_desktop(true);
    // No client connects, so only the daemon itself can notice.
    let daemon = Daemon::start_in(folder, platform).await;
    assert_eq!(desktop_changes(&daemon.platform), []);

    daemon.platform.hide_desktop(false);
    within(async {
        while desktop_changes(&daemon.platform).is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    // Once is enough. The user may change the setting from now on.
    daemon.connect();
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(desktop_changes(&daemon.platform), [None]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_restore_never_undoes_a_new_connection() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&proxy, "SE");
    session.change_settings(|settings| settings.mode = Mode::SystemProxy);
    connect(&session, "SE");
    session.connected().await;
    // The user logs out first.
    daemon.platform.hide_desktop(true);
    session.ask(Request::Disconnect);
    session
        .state(|state| matches!(state, TunnelState::Disconnected { .. }))
        .await;

    daemon.platform.hide_desktop(false);
    connect(&session, "SE");
    session.connected().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let changes = desktop_changes(&daemon.platform);
    assert!(matches!(changes.last(), Some(Some(_))), "{changes:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_goes_on_with_the_connection() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&proxy, "SE");
    connect(&session, "SE");
    session.connected().await;
    let calls = Arc::clone(&daemon.platform);
    drop(session);
    let folder = daemon.stop().await;
    assert!(
        matches!(calls.firewall(), Some(FirewallPolicy::Tunnel { .. })),
        "a stopped daemon leaves the traffic blocked"
    );

    // The rules are still in the kernel.
    let daemon = Daemon::start_in(folder.clone(), TestPlatform::with_firewall_loaded()).await;
    assert!(matches!(
        daemon.platform.calls()[0],
        Call::Firewall(FirewallPolicy::Block { .. })
    ));
    let session = daemon.connect();
    within(async {
        while !matches!(session.status().state, TunnelState::Connected { .. }) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    session.ask(Request::Disconnect);
    drop(session);
    daemon.stop().await;

    // The user disconnected, so old rules mean nothing now.
    let daemon = Daemon::start_in(folder, TestPlatform::with_firewall_loaded()).await;
    let session = daemon.connect();
    assert_eq!(
        session.status().state,
        TunnelState::Disconnected {
            blocking: false,
            resume: None
        }
    );
    within(async {
        while daemon.platform.firewall() != Some(FirewallPolicy::Open) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_damaged_configuration_leaves_the_block_in_place() {
    let folder = Arc::new(tempfile::tempdir().unwrap());
    let state = folder.path().join("state");
    std::fs::create_dir(&state).unwrap();
    std::fs::write(state.join("config.json"), "{ s3cret-pw").unwrap();
    let daemon = Daemon::start_in(folder, TestPlatform::with_firewall_loaded()).await;
    let session = daemon.connect();
    let TunnelState::Error {
        reason: ErrorReason::ConfigUnreadable { detail },
    } = session.status().state
    else {
        panic!("{:?}", session.status());
    };
    assert!(!detail.contains("s3cret"), "{detail}");
    let error = session.refusal(Request::Connect {
        country: code("SE"),
    });
    assert_eq!(error.code, ErrorCode::InvalidConfig);
    let error = session.refusal(Request::Import {
        text: Secret::new("192.0.2.1:8080"),
        default_scheme: Scheme::Http,
        country: None,
        dry_run: false,
    });
    assert_eq!(error.code, ErrorCode::InvalidConfig);
    assert_eq!(super::read(&state.join("config.json")), "{ s3cret-pw");
    assert!(matches!(
        daemon.platform.firewall(),
        Some(FirewallPolicy::Block { .. })
    ));
}

/// Disconnecting while a country switch is resolving a proxy hostname closes the tunnel before
/// `EndLookup` runs; the resolver pin must still be cleared so no stale host route remains.
#[tokio::test(flavor = "multi_thread")]
async fn disconnecting_during_a_lookup_still_unpins_the_resolver() {
    let daemon = Daemon::start().await;
    // An unroutable test IP guarantees the lookup stays in flight long enough for Disconnect.
    let resolver = ip("198.51.100.53");
    daemon.platform.set_resolvers(vec![resolver]);
    let mut session = daemon.connect();
    let swedish = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&swedish, "SE");
    session.ask(Request::Import {
        text: Secret::new("http://proxy.test:8080"),
        default_scheme: Scheme::Http,
        country: Some(code("DE")),
        dry_run: false,
    });

    connect(&session, "SE");
    session.connected().await;

    let before = daemon.platform.calls().len();
    connect(&session, "DE");
    // Wait until the lookup has pinned the resolver.
    within(async {
        loop {
            let calls = daemon.platform.calls();
            if calls[before..]
                .iter()
                .any(|call| matches!(call, Call::Pin(ips) if ips.contains(&resolver)))
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;

    session.ask(Request::Disconnect);
    session
        .state(|state| matches!(state, TunnelState::Disconnected { .. }))
        .await;
    // Wait for `EndLookup` to flush through the network task and clear the pin.
    within(async {
        loop {
            let calls = daemon.platform.calls();
            let last_pin = calls.iter().rev().find_map(|call| match call {
                Call::Pin(ips) => Some(ips),
                _ => None,
            });
            if last_pin == Some(&Vec::new()) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

const RELEASES: &str = "github.com:443";

fn update_checks(proxy: &TestProxy) -> usize {
    let requests = proxy.requests();
    requests.iter().filter(|to| *to == RELEASES).count()
}

/// The name reaches the proxy unresolved, and the firewall and the routes stay as they are.
#[tokio::test(flavor = "multi_thread")]
async fn a_check_for_an_update_goes_through_the_proxy_of_the_tunnel() {
    for mode in [Mode::Tunnel, Mode::SystemProxy] {
        let daemon = Daemon::start().await;
        let mut session = daemon.connect();
        let proxy = proxy(ProxyKind::Socks5, SWEDEN).await;
        proxy.route(RELEASES, release_service("0.10.2").await);
        session.add(&proxy, "SE");
        session.change_settings(|settings| settings.mode = mode);
        connect(&session, "SE");
        session.connected().await;

        let before = daemon.platform.calls().len();
        let version = "0.10.2".to_owned();
        assert_eq!(
            session.ask(Request::CheckForUpdate),
            Response::LatestRelease { version }
        );
        assert_eq!(update_checks(&proxy), 1);
        assert_eq!(daemon.platform.calls()[before..], [], "{mode:?}");
    }
}

/// Neither the user's own address nor a way around the block may serve an update check.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_checks_for_an_update_without_a_connection() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    proxy.route(RELEASES, release_service("0.10.2").await);
    session.add(&proxy, "SE");
    let assert_refused = |session: &Session, when: &str| {
        let error = session.refusal(Request::CheckForUpdate);
        assert_eq!(error.code, ErrorCode::InvalidRequest, "{when}");
    };
    assert_refused(&session, "disconnected");

    proxy.reject_logins();
    connect(&session, "SE");
    session.blocked().await;
    assert_refused(&session, "blocked");
    assert_eq!(update_checks(&proxy), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_for_an_update_ends_with_the_connection() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    proxy.ignore(RELEASES);
    session.add(&proxy, "SE");
    connect(&session, "SE");
    session.connected().await;

    let other = daemon.connect();
    let check = tokio::task::spawn_blocking(move || other.client.check_for_update());
    within(async {
        while update_checks(&proxy) == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await;
    session.ask(Request::Disconnect);
    let error = within(check).await.unwrap().unwrap_err();
    assert_eq!(error.to_string(), "The connection changed. Try again.");
}

/// GitHub can be out of reach while everything else works.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_check_for_an_update_leaves_the_connection_alone() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&proxy, "SE");
    connect(&session, "SE");
    let connected = session.connected().await;
    let error = session.refusal(Request::CheckForUpdate);
    assert_eq!(error.message, "GitHub gave no answer through your proxy.");
    assert_eq!(session.status(), connected);
}
