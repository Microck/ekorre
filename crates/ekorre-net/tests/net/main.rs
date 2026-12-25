//! Drives the public interface against real proxy servers on loopback.

#[path = "../support/mod.rs"]
mod support;

mod connector;
mod engine;
mod loopback;
mod meter;
mod probe;

use std::{
    net::{IpAddr, SocketAddr},
    sync::Arc,
    time::{Duration, SystemTime},
};

use ekorre_core::UsageLedger;
use ekorre_net::{Connector, Dialer, Meter, Target};
use support::{TestPlatform, client_tls};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpListener,
};

fn connector() -> Connector {
    connector_with(Arc::new(TestPlatform::default()), None)
}

fn connector_with(platform: Arc<TestPlatform>, cap: Option<u64>) -> Connector {
    let meter = Meter::new(UsageLedger::new(SystemTime::now().into()), cap);
    Connector::new(Dialer::new(platform), meter, client_tls())
}

fn name(host: &str, port: u16) -> Target {
    Target::Domain(host.to_owned(), port)
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn address(text: &str) -> SocketAddr {
    text.parse().unwrap()
}

/// Sends `text` and expects the same back.
async fn assert_echo(stream: &mut (impl AsyncRead + AsyncWrite + Unpin), text: &str) {
    stream.write_all(text.as_bytes()).await.unwrap();
    let mut reply = vec![0; text.len()];
    within(stream.read_exact(&mut reply)).await.unwrap();
    assert_eq!(reply, text.as_bytes());
}

/// Lets every time limit run out, once `is_waiting` says that only the clock can go on.
async fn run_out_of_time(is_waiting: impl Fn() -> bool) {
    within(async {
        while !is_waiting() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(60)).await;
    tokio::time::resume();
}

/// A server that takes connections and never says a word.
async fn silent_server() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut clients = Vec::new();
        while let Ok((client, _)) = listener.accept().await {
            clients.push(client);
        }
    });
    address
}

/// A test that hangs says where.
async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(5), future)
        .await
        .expect("nothing happened for five seconds")
}
