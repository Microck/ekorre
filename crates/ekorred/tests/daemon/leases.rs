use ekorre_core::{
    BlockReason, ProxySource, Secret, TunnelState,
    ipc::{ClientError, ErrorCode, Event, Lease, Request, Response},
};
use ekorre_net::testing::{Call, ProxyKind, TestPlatform, echo_server, exit_service};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::{Daemon, Session, code, ip, proxy, within};

fn open(session: &Session, country: &str) -> Lease {
    let request = Request::OpenLease {
        country: code(country),
    };
    match session.ask(request) {
        Response::Lease { lease } => lease,
        other => panic!("{other:?}"),
    }
}

/// Base64 for the login of a test. It works on bits as text.
pub fn basic(login: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits: String = login.bytes().map(|byte| format!("{byte:08b}")).collect();
    let padding = (3 - login.len() % 3) % 3;
    bits += &"0".repeat(padding * 8);
    let text: String = (0..bits.len() / 6 - padding)
        .map(|at| usize::from_str_radix(&bits[at * 6..at * 6 + 6], 2).unwrap())
        .map(|index| char::from(ALPHABET[index]))
        .collect();
    text + &"=".repeat(padding)
}

/// The status line that a browser gets for `CONNECT echo.test:7`, and the connection.
async fn browse(lease: &Lease, password: &Secret, target: &str) -> (String, TcpStream) {
    let mut browser = TcpStream::connect((lease.host, lease.port)).await.unwrap();
    let login = basic(&format!("{}:{}", lease.username, password.expose()));
    let request =
        format!("CONNECT {target} HTTP/1.1\r\nProxy-Authorization: Basic {login}\r\n\r\n");
    browser.write_all(request.as_bytes()).await.unwrap();
    let mut status = [0; 12];
    within(browser.read_exact(&mut status)).await.unwrap();
    (String::from_utf8(status.to_vec()).unwrap(), browser)
}

async fn is_closed(lease: &Lease) -> bool {
    TcpStream::connect((lease.host, lease.port)).await.is_err()
}

#[tokio::test(flavor = "multi_thread")]
async fn each_lease_leads_to_its_own_country() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let swedish = proxy(ProxyKind::Http, "192.0.2.24").await;
    let german = proxy(ProxyKind::Socks5, "198.51.100.24").await;
    let echo = echo_server().await;
    swedish.route("echo.test:7", echo);
    german.route("echo.test:7", echo);
    session.add(&swedish, "SE");
    session.add(&german, "DE");

    // The tunnel is not connected, and leases work all the same.
    let (first, second) = (open(&session, "SE"), open(&session, "DE"));
    assert_eq!(
        (first.host, second.host),
        (ip("127.0.0.1"), ip("127.0.0.1"))
    );
    assert_ne!(first.port, second.port);
    assert_ne!(first.password, second.password);
    assert_eq!(
        browse(&first, &first.password, "echo.test:7").await.0,
        "HTTP/1.1 200"
    );
    assert_eq!(
        browse(&second, &second.password, "echo.test:7").await.0,
        "HTTP/1.1 200"
    );
    assert_eq!(swedish.requests(), ["echo.test:7"]);
    assert_eq!(german.requests(), ["echo.test:7"]);

    // The login of one port opens no other.
    let (status, _) = browse(&first, &second.password, "echo.test:7").await;
    assert_eq!(status, "HTTP/1.1 407");

    let error = session.refusal(Request::OpenLease {
        country: code("FR"),
    });
    assert_eq!(error.code, ErrorCode::NoProxyForCountry);
    assert_eq!(error.message, "No proxy is set up for France.");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lease_ends_with_its_connection() {
    let daemon = Daemon::start().await;
    let (session, other) = (daemon.connect(), daemon.connect());
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    proxy.route("echo.test:7", echo_server().await);
    session.add(&proxy, "SE");

    let (closed, kept) = (open(&session, "SE"), open(&session, "SE"));
    let error = other.refusal(Request::CloseLease { lease: closed.id });
    assert_eq!(
        error.code,
        ErrorCode::NotFound,
        "it belongs to someone else"
    );
    session.ask(Request::CloseLease { lease: closed.id });
    within(async {
        while !is_closed(&closed).await {
            tokio::task::yield_now().await;
        }
    })
    .await;

    let (_, mut browser) = browse(&kept, &kept.password, "echo.test:7").await;
    drop(session);
    within(async {
        while !is_closed(&kept).await {
            tokio::task::yield_now().await;
        }
    })
    .await;
    let mut rest = Vec::new();
    let _ = within(browser.read_to_end(&mut rest)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_proxy_takes_its_leases_along() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    let source = session.add(&proxy, "SE");
    let lease = open(&session, "SE");
    session.ask(Request::RemoveSource { source });
    within(async {
        while !is_closed(&lease).await {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

/// A browser that does not hear of it would keep sending its traffic to a closed port.
#[tokio::test(flavor = "multi_thread")]
async fn the_owner_of_a_lease_hears_when_the_daemon_ends_it() {
    let daemon = Daemon::start().await;
    let (mut browser, window) = (daemon.connect(), daemon.connect());
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    proxy.route("echo.test:7", echo_server().await);
    let source = window.add(&proxy, "SE");
    let document = match window.ask(Request::ExportConfig {
        include_secrets: true,
    }) {
        Response::Config { document } => document,
        other => panic!("{other:?}"),
    };
    let changes = [
        Request::SetCountry {
            source,
            country: Some(code("DE")),
        },
        // Brings the proxy back to Sweden.
        Request::ImportConfig {
            document: document.clone(),
        },
        Request::RemoveSource { source },
    ];
    for change in changes {
        let country = match change {
            Request::ImportConfig { .. } => "DE",
            _ => "SE",
        };
        let lease = open(&browser, country);
        window.ask(change);
        let ended = browser
            .event(|event| match event {
                Event::LeaseEnded { lease } => Some(lease),
                _ => None,
            })
            .await;
        assert_eq!(ended, lease.id);
        within(async {
            while !is_closed(&lease).await {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    // The browser asks again, and gets a port that works as soon as there is a proxy.
    let error = browser.refusal(Request::OpenLease {
        country: code("SE"),
    });
    assert_eq!(error.code, ErrorCode::NoProxyForCountry);
    window.ask(Request::ImportConfig { document });
    let lease = open(&browser, "SE");
    assert_eq!(
        browse(&lease, &lease.password, "echo.test:7").await.0,
        "HTTP/1.1 200"
    );
}

/// Asks for a Swedish lease, and makes `change` while the daemon is still opening it.
async fn open_during(
    daemon: &Daemon,
    window: &Session,
    change: Request,
) -> Result<Response, ClientError> {
    // Whatever the daemon still had to do with the routes is done after this.
    open(window, "SE");
    let pins = || {
        let calls = daemon.platform.calls();
        calls
            .iter()
            .filter(|call| matches!(call, Call::Pin(_)))
            .count()
    };
    let routes = daemon.platform.hold_routes().await;
    let before = pins();
    let browser = daemon.connect();
    let opening = tokio::spawn(async move {
        let answer = browser.try_ask(Request::OpenLease {
            country: code("SE"),
        });
        // The lease lives as long as its connection.
        (answer, browser)
    });
    within(async {
        while pins() == before {
            tokio::task::yield_now().await;
        }
    })
    .await;
    window.ask(change);
    drop(routes);
    let (answer, _browser) = within(opening).await.unwrap();
    if let Ok(Response::Lease { lease }) = &answer {
        let (status, _) = browse(lease, &lease.password, "echo.test:7").await;
        assert_eq!(status, "HTTP/1.1 200");
    }
    answer
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lease_does_not_outlive_a_new_country_while_it_opens() {
    let daemon = Daemon::start().await;
    let window = daemon.connect();
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    let source = window.add(&proxy, "SE");
    let change = Request::SetCountry {
        source,
        country: Some(code("DE")),
    };
    match open_during(&daemon, &window, change).await {
        Err(ClientError::Refused(error)) => assert_eq!(error.code, ErrorCode::NoProxyForCountry),
        other => panic!("{other:?}"),
    }
}

/// The source keeps its ID and its country, and only its address is another one.
#[tokio::test(flavor = "multi_thread")]
async fn a_lease_does_not_outlive_an_import_while_it_opens() {
    let daemon = Daemon::start().await;
    let window = daemon.connect();
    let old = proxy(ProxyKind::Http, "192.0.2.24").await;
    let new = proxy(ProxyKind::Http, "192.0.2.25").await;
    let echo = echo_server().await;
    old.route("echo.test:7", echo);
    new.route("echo.test:7", echo);
    window.add(&old, "SE");
    let mut document = match window.ask(Request::ExportConfig {
        include_secrets: true,
    }) {
        Response::Config { document } => document,
        other => panic!("{other:?}"),
    };
    match &mut document.config.sources[..] {
        [ProxySource::Static(proxy)] => proxy.port = new.upstream().port,
        other => panic!("{other:?}"),
    }
    let answer = open_during(&daemon, &window, Request::ImportConfig { document }).await;
    assert!(matches!(answer, Ok(Response::Lease { .. })), "{answer:?}");
    assert_eq!(new.requests(), ["echo.test:7"]);
    assert!(old.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_lease_avoids_a_proxy_that_failed() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let first = proxy(ProxyKind::Http, "192.0.2.24").await;
    let second = proxy(ProxyKind::Http, "192.0.2.25").await;
    second.route("echo.test:7", echo_server().await);
    session.add(&first, "SE");
    session.add(&second, "SE");
    first.reject_logins();
    let lease = open(&session, "SE");
    let (status, _) = browse(&lease, &lease.password, "echo.test:7").await;
    assert_eq!(status, "HTTP/1.1 502");
    within(async {
        loop {
            let lease = open(&session, "SE");
            let (status, _) = browse(&lease, &lease.password, "echo.test:7").await;
            if status == "HTTP/1.1 200" {
                return;
            }
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clients_hear_of_a_refused_port_once() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    proxy.refuse_port(993).refuse_port(587);
    session.add(&proxy, "SE");
    let lease = open(&session, "SE");
    for target in ["mail.test:993", "mail.test:993", "mail.test:587"] {
        let (status, _) = browse(&lease, &lease.password, target).await;
        assert_eq!(status, "HTTP/1.1 403");
    }
    let mut refused = Vec::new();
    while refused.last() != Some(&587) {
        let port = session
            .event(|event| match event {
                Event::PortRefused { port } => Some(port),
                _ => None,
            })
            .await;
        refused.push(port);
    }
    assert_eq!(refused, [993, 587]);
}

/// The set of addresses that the routes lead around the tunnel now.
fn pinned(platform: &TestPlatform) -> Option<Vec<std::net::IpAddr>> {
    let calls = platform.calls();
    calls.into_iter().rev().find_map(|call| match call {
        Call::Pin(upstreams) => Some(upstreams),
        _ => None,
    })
}

async fn until_pinned(platform: &TestPlatform, expected: &[std::net::IpAddr]) {
    within(async {
        while pinned(platform).as_deref() != Some(expected) {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

/// The firewall admits the daemon to a proxy only while something uses it.
#[tokio::test(flavor = "multi_thread")]
async fn the_way_to_a_proxy_ends_with_what_uses_it() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    let source = session.add(&proxy, "SE");
    let here = [ip("127.0.0.1")];

    let (first, second) = (open(&session, "SE"), open(&session, "SE"));
    session.ask(Request::CloseLease { lease: first.id });
    // This one goes the same way, so the answer to its closing shows that the first is over.
    let third = open(&session, "SE");
    assert_eq!(pinned(&daemon.platform).as_deref(), Some(&here[..]));
    for lease in [second, third] {
        session.ask(Request::CloseLease { lease: lease.id });
    }
    until_pinned(&daemon.platform, &[]).await;

    let before = daemon.platform.calls().len();
    session.ask(Request::Probe {
        source,
        country: None,
    });
    until_pinned(&daemon.platform, &[]).await;
    assert!(daemon.platform.calls()[before..].contains(&Call::Pin(here.to_vec())));

    // A client that leaves takes its leases along.
    let browser = daemon.connect();
    open(&browser, "SE");
    until_pinned(&daemon.platform, &here).await;
    drop(browser);
    until_pinned(&daemon.platform, &[]).await;
}

/// The provider moved the proxy. What the user started for Sweden must not go on in Germany.
#[tokio::test(flavor = "multi_thread")]
async fn a_probe_that_finds_another_country_ends_what_used_the_old_one() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    let source = session.add(&proxy, "SE");
    let probe = Request::Probe {
        source,
        country: None,
    };
    session.ask(Request::SetCountry {
        source,
        country: None,
    });
    session.ask(probe.clone());
    let lease = open(&session, "SE");
    let connect = Request::Connect {
        country: code("SE"),
    };
    session.ask(connect);
    session.connected().await;

    // The service of the check is down for a while, which says nothing about the proxy. A probe
    // that finds the same country again changes nothing either.
    let any = "127.0.0.1:0".parse().unwrap();
    proxy.route("exit.test:443", "127.0.0.1:1".parse().unwrap());
    session.ask(probe.clone());
    let service = exit_service(any, ip("192.0.2.25")).await;
    proxy.route("exit.test:443", service);
    session.ask(probe.clone());
    assert!(
        matches!(session.status().state, TunnelState::Connected { .. }),
        "{:?}",
        session.status()
    );
    assert!(!is_closed(&lease).await);

    let service = exit_service(any, ip("198.51.100.24")).await;
    proxy.route("exit.test:443", service);
    session.ask(probe);
    let ended = session
        .event(|event| match event {
            Event::LeaseEnded { lease } => Some(lease),
            _ => None,
        })
        .await;
    assert_eq!(ended, lease.id);
    let status = session.blocked().await;
    assert!(
        matches!(
            status.state,
            TunnelState::Blocked {
                reason: BlockReason::NoProxyForCountry,
                ..
            }
        ),
        "{status:?}"
    );
    within(async {
        while !is_closed(&lease).await {
            tokio::task::yield_now().await;
        }
    })
    .await;
    // It serves the other country from now on.
    open(&session, "DE");
}

/// The attempt chose the proxy before the change, and nothing uses it yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_proxy_that_moves_while_the_tunnel_connects_is_not_used() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    let source = session.add(&proxy, "SE");
    let routes = daemon.platform.hold_routes().await;
    session.ask(Request::Connect {
        country: code("SE"),
    });
    until_pinned(&daemon.platform, &[ip("127.0.0.1")]).await;
    session.ask(Request::SetCountry {
        source,
        country: Some(code("DE")),
    });
    drop(routes);
    let status = session.blocked().await;
    assert!(
        matches!(
            status.state,
            TunnelState::Blocked {
                reason: BlockReason::NoProxyForCountry,
                ..
            }
        ),
        "{status:?}"
    );
    assert!(proxy.requests().is_empty(), "{:?}", proxy.requests());
}

/// The user knows better than the database, so a probe that disagrees only reports it.
#[tokio::test(flavor = "multi_thread")]
async fn a_probe_never_overrules_the_country_that_the_user_set() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, "198.51.100.24").await;
    let source = session.add(&proxy, "SE");
    let lease = open(&session, "SE");
    session.ask(Request::Connect {
        country: code("SE"),
    });
    session.connected().await;
    session.ask(Request::Probe {
        source,
        country: None,
    });
    assert!(matches!(
        session.status().state,
        TunnelState::Connected { .. }
    ));
    assert!(!is_closed(&lease).await);
}
