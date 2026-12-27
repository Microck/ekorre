use std::sync::Arc;

use ekorre_core::{Scheme, Secret, UpstreamFailure, UpstreamProxy};
use ekorre_net::{ConnectError, Scope};
use tokio::{io::AsyncWriteExt, net::TcpListener};

use super::{
    Target, address, assert_echo, connector, connector_with, name, run_out_of_time, silent_server,
    support::{ProxyKind, TestPlatform, TestProxy, echo_server, udp_responder},
    within,
};

const LOGIN: Option<(&str, &str)> = Some(("alice-country-se", "p:a ss%"));
const TCP_KINDS: [ProxyKind; 4] = [
    ProxyKind::Http,
    ProxyKind::Https,
    ProxyKind::Socks4,
    ProxyKind::Socks5,
];

fn proxy_error(failure: UpstreamFailure) -> ConnectError {
    ConnectError {
        failure,
        scope: Scope::Proxy,
    }
}

fn target_error(failure: UpstreamFailure) -> ConnectError {
    ConnectError {
        failure,
        scope: Scope::Target,
    }
}

async fn failure(via: &UpstreamProxy, to: &Target) -> ConnectError {
    within(connector().connect(via, to)).await.err().unwrap()
}

#[tokio::test]
async fn every_kind_of_proxy_carries_a_connection() {
    let echo = echo_server().await;
    for kind in TCP_KINDS {
        for login in [None, LOGIN] {
            let platform = Arc::new(TestPlatform::default());
            let proxy = TestProxy::start(kind, login).await;
            proxy.route("echo.test:7", echo).route("192.0.2.7:7", echo);
            let connector = connector_with(Arc::clone(&platform), None);
            for target in [name("echo.test", 7), Target::Ip(address("192.0.2.7:7"))] {
                let stream = connector.connect(&proxy.upstream(), &target).await;
                let mut stream = stream.unwrap_or_else(|error| panic!("{kind:?}: {error}"));
                assert_echo(&mut stream, "hello").await;
            }
            // The name arrived as a name, so nothing here looked it up.
            assert_eq!(proxy.requests(), ["echo.test:7", "192.0.2.7:7"], "{kind:?}");
            assert_eq!(platform.marked_sockets(), 2, "each socket is marked");
        }
    }
}

#[tokio::test]
async fn a_wrong_login_is_the_fault_of_the_proxy() {
    for kind in TCP_KINDS {
        let proxy = TestProxy::start(kind, LOGIN).await;
        let mut via = proxy.upstream();
        let login = via.credentials.as_mut().unwrap();
        login.username = "mallory".into();
        login.password = Secret::new("wrong");
        assert_eq!(
            failure(&via, &name("echo.test", 443)).await,
            proxy_error(UpstreamFailure::AuthRejected),
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn a_proxy_that_wants_a_login_rejects_a_client_without_one() {
    for kind in [ProxyKind::Http, ProxyKind::Socks5] {
        let proxy = TestProxy::start(kind, LOGIN).await;
        let mut via = proxy.upstream();
        via.credentials = None;
        assert_eq!(
            failure(&via, &name("echo.test", 443)).await,
            proxy_error(UpstreamFailure::AuthRejected),
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn a_refused_port_differs_from_a_refused_site() {
    for kind in [ProxyKind::Http, ProxyKind::Https, ProxyKind::Socks5] {
        let proxy = TestProxy::start(kind, None).await;
        proxy.refuse_port(993).refuse_port(443);
        let via = proxy.upstream();
        assert_eq!(
            failure(&via, &name("mail.test", 993)).await,
            target_error(UpstreamFailure::PortRefused { port: 993 }),
            "{kind:?}"
        );
        assert_eq!(
            failure(&via, &name("bank.test", 443)).await,
            target_error(UpstreamFailure::TargetRefused),
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn an_unreachable_site_differs_from_an_unreachable_proxy() {
    for kind in TCP_KINDS {
        let proxy = TestProxy::start(kind, None).await;
        let via = proxy.upstream();
        assert_eq!(
            failure(&via, &name("nowhere.test", 443)).await,
            target_error(UpstreamFailure::Unreachable),
            "{kind:?}"
        );
        drop(proxy);
        // The port closes when the server task ends.
        while tokio::net::TcpStream::connect((via.host.as_str(), via.port))
            .await
            .is_ok()
        {
            tokio::task::yield_now().await;
        }
        assert_eq!(
            failure(&via, &name("nowhere.test", 443)).await,
            proxy_error(UpstreamFailure::Unreachable),
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn a_certificate_for_another_host_is_refused() {
    // The certificate covers 127.0.0.1 and not this hostname (which resolves locally without DNS).
    let proxy = TestProxy::start(ProxyKind::Https, None).await;
    let mut via = proxy.upstream();
    via.host = "wrong.localhost".into();
    assert_eq!(
        failure(&via, &name("echo.test", 443)).await,
        proxy_error(UpstreamFailure::TlsFailed)
    );
}

#[tokio::test]
async fn a_name_that_the_daemon_did_not_resolve_is_not_dialled() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    let mut via = proxy.upstream();
    via.host = "proxy.example".into();
    assert_eq!(
        failure(&via, &name("echo.test", 443)).await,
        proxy_error(UpstreamFailure::GatewayUnresolved)
    );
}

#[tokio::test]
async fn an_ipv6_address_reaches_the_proxy_in_brackets() {
    let echo = echo_server().await;
    let target = Target::Ip(address("[2001:db8::7]:7"));
    for kind in [ProxyKind::Http, ProxyKind::Socks5] {
        let proxy = TestProxy::start(kind, None).await;
        proxy.route("[2001:db8::7]:7", echo);
        let stream = connector().connect(&proxy.upstream(), &target).await;
        assert_echo(&mut stream.unwrap(), "hello").await;
    }
    let proxy = TestProxy::start(ProxyKind::Socks4, None).await;
    assert_eq!(
        failure(&proxy.upstream(), &target).await,
        target_error(UpstreamFailure::TargetRefused),
        "SOCKS4 has no IPv6"
    );
}

#[tokio::test]
async fn an_unexpected_reply_is_reported_without_quoting_it() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            let _ = client
                .write_all(b"220 mail.secret-host.test ready\r\n\r\n")
                .await;
        }
    });
    for scheme in [Scheme::Http, Scheme::Socks5] {
        let via = UpstreamProxy {
            scheme,
            host: "127.0.0.1".into(),
            port,
            credentials: None,
        };
        let error = failure(&via, &name("echo.test", 443)).await;
        let UpstreamFailure::Protocol { detail } = error.failure else {
            panic!("{error:?}");
        };
        assert!(!detail.contains("secret-host"), "{detail}");
    }
}

#[tokio::test]
async fn failures_reach_the_daemon_with_their_proxy() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    proxy.refuse_port(25);
    let connector = connector();
    let mut reports = connector.reports();
    let _ = connector
        .connect(&proxy.upstream(), &name("mail.test", 25))
        .await;
    let report = within(reports.recv()).await.unwrap();
    assert_eq!(report.via, proxy.upstream());
    assert_eq!(
        report.error,
        target_error(UpstreamFailure::PortRefused { port: 25 })
    );
}

#[tokio::test]
async fn socks5_carries_datagrams() {
    let responder = udp_responder().await;
    for login in [None, LOGIN] {
        let proxy = TestProxy::start(ProxyKind::Socks5, login).await;
        proxy.route("192.0.2.53:53", responder);
        let connector = connector();
        let mut relay = connector.associate_udp(&proxy.upstream()).await.unwrap();
        // RFC 1928, section 7: reserved, fragment, IPv4, address, port, data.
        let frame = b"\0\0\0\x01\xc0\x00\x02\x35\x00\x35question";
        relay.send_frame(frame).await.unwrap();
        let mut answer = [0; 64];
        let length = within(relay.receive_frame(&mut answer)).await.unwrap();
        assert_eq!(
            &answer[..length],
            b"\0\0\0\x01\xc0\x00\x02\x35\x00\x35QUESTION"
        );
        assert_eq!(proxy.requests(), ["udp 192.0.2.53:53"]);
    }
}

#[tokio::test]
async fn proxies_without_datagrams_say_so() {
    for kind in [
        ProxyKind::Http,
        ProxyKind::Https,
        ProxyKind::Socks4,
        ProxyKind::Socks5WithoutUdp,
        // The firewall admits the proxy only, so another relay is as good as none.
        ProxyKind::Socks5WithForeignRelay,
    ] {
        let proxy = TestProxy::start(kind, None).await;
        let error = connector().associate_udp(&proxy.upstream()).await.err();
        assert_eq!(
            error,
            Some(target_error(UpstreamFailure::UdpUnsupported)),
            "{kind:?}"
        );
    }
}

/// Some proxies drop the request instead of refusing it. Their TCP works all the same.
#[tokio::test]
async fn a_proxy_that_ignores_udp_still_carries_tcp() {
    let proxy = TestProxy::start(ProxyKind::Socks5SilentOnUdp, LOGIN).await;
    proxy.route("echo.test:7", echo_server().await);
    let via = proxy.upstream();
    let connector = connector();
    let (associated, ()) = tokio::join!(
        connector.associate_udp(&via),
        run_out_of_time(|| proxy.requests() == ["udp associate"]),
    );
    assert_eq!(
        associated.err(),
        Some(target_error(UpstreamFailure::UdpUnsupported))
    );
    let mut stream = connector
        .connect(&via, &name("echo.test", 7))
        .await
        .unwrap();
    assert_echo(&mut stream, "hello").await;
}

#[tokio::test]
async fn a_failure_without_a_reason_is_about_the_destination() {
    let proxy = TestProxy::start(ProxyKind::Socks5, None).await;
    proxy.fail("down.test:443");
    assert_eq!(
        failure(&proxy.upstream(), &name("down.test", 443)).await,
        target_error(UpstreamFailure::Unreachable)
    );
}

/// The destination is not to blame before the proxy has heard of it.
#[tokio::test]
async fn a_slow_destination_differs_from_a_silent_proxy() {
    let proxy = TestProxy::start(ProxyKind::Socks5, None).await;
    proxy.ignore("slow.test:443");
    let (via, target) = (proxy.upstream(), name("slow.test", 443));
    let connector = connector();
    let (slow, ()) = tokio::join!(
        connector.connect(&via, &target),
        run_out_of_time(|| proxy.requests() == ["slow.test:443"]),
    );
    assert_eq!(slow.err(), Some(target_error(UpstreamFailure::Timeout)));

    let server = silent_server().await;
    let silent = UpstreamProxy {
        host: server.ip().to_string(),
        port: server.port(),
        ..via
    };
    let start = tokio::time::Instant::now();
    let has_dialled = || start.elapsed() > std::time::Duration::from_millis(100);
    let (tcp, udp, ()) = tokio::join!(
        connector.connect(&silent, &target),
        connector.associate_udp(&silent),
        run_out_of_time(has_dialled),
    );
    let timeout = Some(proxy_error(UpstreamFailure::Timeout));
    assert_eq!((tcp.err(), udp.err()), (timeout.clone(), timeout));
}

#[tokio::test]
async fn target_named_rejects_port_zero_and_socks4_rejects_sentinel_ipv4() {
    assert_eq!(ekorre_net::Target::named("example.com", 0), None);
    let proxy = TestProxy::start(ProxyKind::Socks4, None).await;
    let sentinel = ekorre_net::Target::Ip("0.0.0.1:443".parse().unwrap());
    assert_eq!(
        failure(&proxy.upstream(), &sentinel).await,
        target_error(UpstreamFailure::TargetRefused)
    );
}
