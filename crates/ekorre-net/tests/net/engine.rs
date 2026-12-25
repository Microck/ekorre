use std::{io::ErrorKind, time::Duration};

use ekorre_core::{Credentials, Secret};
use ekorre_net::{Access, Engine, LoopbackServer, PlatformNetwork};
use tokio::{net::TcpStream, sync::watch};

use super::{connector, support::TestPlatform, within};

async fn start(platform: &TestPlatform) -> (Engine, LoopbackServer) {
    let login = Credentials {
        username: "engine".into(),
        password: Secret::new("s3cret"),
    };
    let (_, route) = watch::channel(None);
    let access = Access::Login(login.clone());
    let server = LoopbackServer::bind(access, route, connector())
        .await
        .unwrap();
    let device = platform.open_tunnel().await.unwrap();
    (Engine::start(device, server.addr(), &login), server)
}

#[tokio::test]
async fn the_engine_runs_until_it_is_stopped() {
    let platform = TestPlatform::default();
    let (mut engine, _server) = start(&platform).await;
    let ended = tokio::time::timeout(Duration::from_millis(200), engine.ended()).await;
    assert!(ended.is_err(), "the engine is still running");
    within(engine.stop()).await;
}

#[tokio::test]
async fn the_engine_ends_with_its_device() {
    let platform = TestPlatform::default();
    let (mut engine, _server) = start(&platform).await;
    platform.break_tunnel();
    within(engine.ended()).await;
    within(engine.stop()).await;
}

#[tokio::test]
async fn a_dropped_server_closes_its_port() {
    let (engine, server) = start(&TestPlatform::default()).await;
    let address = server.addr();
    TcpStream::connect(address).await.unwrap();
    drop((engine, server));
    let refused = async {
        // A connection that was still in the queue ends with a reset.
        while TcpStream::connect(address)
            .await
            .err()
            .map(|error| error.kind())
            != Some(ErrorKind::ConnectionRefused)
        {
            tokio::task::yield_now().await;
        }
    };
    within(refused).await;
}
