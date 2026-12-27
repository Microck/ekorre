use std::sync::Arc;

use ekorre_core::{ByteCount, UpstreamFailure};
use ekorre_net::Scope;
use tokio::io::AsyncReadExt;

use super::{
    assert_echo, connector, connector_with, name,
    support::{ProxyKind, TestPlatform, TestProxy, echo_server, udp_responder},
    within,
};

#[tokio::test]
async fn handshake_and_payload_count_in_both_directions() {
    let proxy = TestProxy::start(ProxyKind::Socks5, None).await;
    proxy.route("echo.test:7", echo_server().await);
    let connector = connector();
    let target = name("echo.test", 7);
    let mut stream = connector.connect(&proxy.upstream(), &target).await.unwrap();
    assert_echo(&mut stream, "hello").await;
    // Up: greeting 3, request 4 + 1 + 9 + 2, "hello" 5. Down: choice 2, reply 10, "hello" 5.
    let expected = ByteCount { up: 24, down: 17 };
    assert_eq!(connector.meter().usage().session, expected);
    assert_eq!(connector.meter().usage().month, expected);
    connector.meter().start_session();
    assert_eq!(connector.meter().usage().session, ByteCount::default());
    assert_eq!(connector.meter().usage().month, expected);
}

#[tokio::test]
async fn tls_counts_as_it_crosses_the_wire() {
    let proxy = TestProxy::start(ProxyKind::Https, None).await;
    proxy.route("echo.test:7", echo_server().await);
    let connector = connector();
    let target = name("echo.test", 7);
    let mut stream = connector.connect(&proxy.upstream(), &target).await.unwrap();
    assert_echo(&mut stream, "hello").await;
    let down = connector.meter().usage().session.down;
    assert!(
        down > 500,
        "{down} bytes cannot hold the certificate of the proxy"
    );
}

#[tokio::test]
async fn datagrams_count() {
    let proxy = TestProxy::start(ProxyKind::Socks5, None).await;
    proxy.route("192.0.2.53:53", udp_responder().await);
    let connector = connector();
    let mut relay = connector.associate_udp(&proxy.upstream()).await.unwrap();
    let before = connector.meter().usage().session;
    relay
        .send_frame(b"\0\0\0\x01\xc0\x00\x02\x35\x00\x35question")
        .await
        .unwrap();
    within(relay.receive_frame(&mut [0; 64])).await.unwrap();
    let after = connector.meter().usage().session;
    assert_eq!((after.up - before.up, after.down - before.down), (18, 18));
}

#[tokio::test]
async fn the_cap_closes_open_connections_and_refuses_new_ones() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    proxy.route("echo.test:7", echo_server().await);
    let connector = connector_with(Arc::new(TestPlatform::default()), Some(2000));
    let mut capped = connector.meter().capped();
    let (via, target) = (proxy.upstream(), name("echo.test", 7));
    let mut idle = connector.connect(&via, &target).await.unwrap();
    let mut busy = connector.connect(&via, &target).await.unwrap();
    assert!(!*capped.borrow_and_update());

    let idle_read = tokio::spawn(async move { idle.read(&mut [0; 8]).await });
    while assert_echo_until_closed(&mut busy).await {}

    // The idle connection wakes up without any traffic of its own.
    let error = within(idle_read).await.unwrap().unwrap_err();
    assert_eq!(error.to_string(), "the monthly data cap is reached");
    within(capped.wait_for(|capped| *capped)).await.unwrap();
    let error = connector.connect(&via, &target).await.err().unwrap();
    assert_eq!(error.failure, UpstreamFailure::DataCapReached);
    assert_eq!(error.scope, Scope::Proxy, "no other destination would work");
    let total = connector.meter().usage().month.billing_estimate();
    assert!(
        (2000..2200).contains(&total),
        "{total} bytes for a cap of 2000"
    );

    connector.meter().set_cap(Some(1_000_000));
    assert!(!*capped.borrow_and_update());
    let mut stream = connector.connect(&via, &target).await.unwrap();
    assert_echo(&mut stream, "hello").await;
}

async fn assert_echo_until_closed(stream: &mut ekorre_net::ProxiedStream) -> bool {
    use tokio::io::AsyncWriteExt;
    let mut reply = [0; 100];
    stream.write_all(&[b'x'; 100]).await.is_ok()
        && within(stream.read_exact(&mut reply)).await.is_ok()
}

#[tokio::test]
async fn the_cap_ends_a_datagram_relay() {
    let proxy = TestProxy::start(ProxyKind::Socks5, None).await;
    let connector = connector();
    let mut relay = connector.associate_udp(&proxy.upstream()).await.unwrap();
    connector.meter().set_cap(Some(1));
    within(relay.receive_frame(&mut [0; 64])).await.unwrap_err();
    relay
        .send_frame(b"\0\0\0\x01\0\0\0\0\0\0x")
        .await
        .unwrap_err();
}

#[tokio::test]
async fn raising_the_cap_does_not_panic_on_an_already_capped_stream() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    proxy.route("echo.test:7", echo_server().await);
    let connector = connector();
    let via = proxy.upstream();
    let target = name("echo.test", 7);

    let mut stream = connector.connect(&via, &target).await.unwrap();
    assert_echo(&mut stream, "hello").await;
    // Lower cap below current usage so the stream hits DataCapReached.
    connector.meter().set_cap(Some(1));
    let err = stream.read(&mut [0; 8]).await.unwrap_err();
    assert_eq!(err.to_string(), "the monthly data cap is reached");
    // Lift the cap; polling the existing stream again must not panic.
    connector.meter().set_cap(Some(1_000_000));
    assert_echo(&mut stream, "after-raise").await;
}
