//! A newer release: finding it, checking who signed it and starting its installer. The server stands
//! in for GitHub, but the key, the signature, the download and the installer are real.

use std::{net::SocketAddr, time::Duration};

use ekorre_core::{
    Mode,
    ipc::{ErrorCode, Event, Request, Response},
};
use ekorre_net::testing::{
    ProxyKind, TestPlatform, TestProxy, release_service, release_with_files,
};
use ekorred::{Installer, Updates};
use tokio::process::Command;

use super::{
    Daemon, Session,
    connection::{SWEDEN, connect},
    proxy, within,
};

const GITHUB: &str = "github.com:443";
const VERSION: &str = "9.10.2";
const PACKAGE: &str = "ekorre-9.10.2-test.sh";
const SCRIPT: &[u8] = include_bytes!("update/ekorre-9.10.2-test.sh");
const SUMS: &[u8] = include_bytes!("update/SHA256SUMS.txt");
const SIGNATURE: &[u8] = include_bytes!("update/SHA256SUMS.txt.minisig");

fn updates() -> Updates {
    Updates {
        key: include_str!("update/test.pub").to_owned(),
        installer: Some(Installer {
            package: |version| format!("ekorre-{version}-test.sh"),
            saved_as: "update.sh",
            unpack: |_| Ok(None),
            command: |ready, _| {
                let mut command = Command::new("sh");
                command
                    .arg(&ready.package)
                    .arg(ready.package.with_file_name("installed"));
                Ok(command)
            },
        }),
    }
}

async fn release(package: &[u8], sums: &[u8]) -> SocketAddr {
    let files = vec![
        (PACKAGE, package.to_vec()),
        ("SHA256SUMS.txt", sums.to_vec()),
        ("SHA256SUMS.txt.minisig", SIGNATURE.to_vec()),
    ];
    release_with_files(VERSION, files).await
}

fn asked_through(proxy: &TestProxy) -> usize {
    let requests = proxy.requests();
    requests.iter().filter(|to| *to == GITHUB).count()
}

fn install(version: &str) -> Request {
    let version = version.to_owned();
    Request::InstallUpdate { version }
}

fn found() -> Response {
    let version = VERSION.to_owned();
    Response::LatestRelease { version }
}

/// The name reaches the proxy unresolved, and the firewall and the routes stay as they are.
#[tokio::test(flavor = "multi_thread")]
async fn a_check_goes_through_the_proxy_of_the_tunnel() {
    for mode in [Mode::Tunnel, Mode::SystemProxy] {
        let daemon = Daemon::start().await;
        let mut session = daemon.connect();
        let proxy = proxy(ProxyKind::Socks5, SWEDEN).await;
        proxy.route(GITHUB, release_service(VERSION).await);
        session.add(&proxy, "SE");
        session.change_settings(|settings| settings.mode = mode);
        connect(&session, "SE");
        session.connected().await;

        let before = daemon.platform.calls().len();
        assert_eq!(session.ask(Request::CheckForUpdate), found());
        assert_eq!(asked_through(&proxy), 1);
        assert_eq!(daemon.platform.calls()[before..], [], "{mode:?}");
        assert!(daemon.platform.dialed_directly().is_empty());
    }
}

/// Nobody needs a proxy to learn about a new version.
#[tokio::test(flavor = "multi_thread")]
async fn a_check_goes_out_directly_while_disconnected() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let error = session.refusal(Request::CheckForUpdate);
    assert_eq!(
        error.message,
        "GitHub gave no answer. Check your internet connection."
    );

    let server = release_service(VERSION).await;
    daemon.platform.route_direct(GITHUB, server);
    let before = daemon.platform.calls().len();
    assert_eq!(session.ask(Request::CheckForUpdate), found());
    assert_eq!(daemon.platform.calls()[before..], []);
    // A mark would let the socket through a block that comes in the meantime.
    assert_eq!(daemon.platform.marked_sockets(), 0);
}

/// An update may not show the user's own address, nor become a way around the block.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_reaches_github_while_traffic_is_blocked() {
    let daemon = Daemon::start_with(TestPlatform::default(), updates()).await;
    let mut session = daemon.connect();
    daemon
        .platform
        .route_direct(GITHUB, release(SCRIPT, SUMS).await);
    let assert_refused = |session: &Session, when: &str| {
        for request in [Request::CheckForUpdate, Request::PrepareUpdate] {
            let error = session.refusal(request);
            assert_eq!(error.code, ErrorCode::InvalidRequest, "{when}");
            assert!(error.message.contains("blocking your traffic"), "{when}");
        }
    };
    session.change_settings(|settings| settings.block_when_disconnected = true);
    assert_refused(&session, "disconnected with a block");
    session.change_settings(|settings| settings.block_when_disconnected = false);

    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    session.add(&proxy, "SE");
    proxy.reject_logins();
    connect(&session, "SE");
    session.blocked().await;
    assert_refused(&session, "blocked");
    assert_eq!(asked_through(&proxy), 0);
    assert!(daemon.platform.dialed_directly().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_ends_when_the_connection_changes() {
    let daemon = Daemon::start().await;
    let mut session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, SWEDEN).await;
    proxy.ignore(GITHUB);
    session.add(&proxy, "SE");
    connect(&session, "SE");
    session.connected().await;

    let other = daemon.connect();
    let check = tokio::task::spawn_blocking(move || other.client.check_for_update());
    within(async {
        while asked_through(&proxy) == 0 {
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
async fn a_failed_check_leaves_the_connection_alone() {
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

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_release_is_fetched_and_its_installer_runs() {
    let daemon = Daemon::start_with(TestPlatform::default(), updates()).await;
    let mut session = daemon.connect();
    assert!(session.client.installs_updates());
    let error = session.refusal(install(VERSION));
    assert_eq!(error.message, "No update is ready.");

    // Everything takes the same way as the check: directly here, and through the proxy below.
    let server = release(SCRIPT, SUMS).await;
    daemon.platform.route_direct(GITHUB, server);
    let ready = Response::UpdateReady {
        version: VERSION.to_owned(),
        app: None,
    };
    assert_eq!(session.ask(Request::PrepareUpdate), ready);
    assert_eq!(
        std::fs::read(daemon.state_file("update.sh")).unwrap(),
        SCRIPT
    );
    assert!(!daemon.state_file("installed").exists());

    let direct = daemon.platform.dialed_directly().len();
    let proxy = proxy(ProxyKind::Socks5, SWEDEN).await;
    proxy.route(GITHUB, server);
    session.add(&proxy, "SE");
    connect(&session, "SE");
    session.connected().await;
    assert_eq!(session.ask(Request::PrepareUpdate), ready);
    assert_eq!(daemon.platform.dialed_directly().len(), direct);
    // The page, and then three files that are each behind a redirect.
    assert_eq!(asked_through(&proxy), 7);

    // A real installer ends the daemon. This one fails, and the user must hear why.
    let error = session.refusal(install("9.10.1"));
    assert_eq!(error.message, "No update is ready.");
    assert_eq!(session.ask(install(VERSION)), Response::Done);
    let reason = session.event(|event| match event {
        Event::UpdateFailed { reason } => Some(reason),
        _ => None,
    });
    assert_eq!(reason.await, "The installer said: no room for the update");
    let mark = super::read(&daemon.state_file("installed"));
    assert_eq!(mark, "installed 9.10.2\n");
    // The next try begins with a new download.
    let error = session.refusal(install(VERSION));
    assert_eq!(error.message, "No update is ready.");
}

/// Whoever controls the way to GitHub, such as a proxy with a certificate that this device trusts,
/// must not get a program of their own to run.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_that_ekorre_did_not_sign_is_installed() {
    let evil = b"echo evil > \"$1\"\n".as_slice();
    let evil_sums = String::from_utf8(SUMS.to_vec())
        .unwrap()
        .replace(PACKAGE, "other.sh")
        + &format!("{}  {PACKAGE}\n", "0".repeat(64));
    for (package, sums, reason) in [
        (evil, SUMS, "The download was damaged. Try again."),
        (
            evil,
            evil_sums.as_bytes(),
            "The update is not signed by Ekorre, so it was not installed.",
        ),
    ] {
        let daemon = Daemon::start_with(TestPlatform::default(), updates()).await;
        let session = daemon.connect();
        let server = release(package, sums).await;
        daemon.platform.route_direct(GITHUB, server);
        assert_eq!(session.refusal(Request::PrepareUpdate).message, reason);
        // Not even under another name.
        let left = std::fs::read_dir(daemon.folder.path().join("state")).unwrap();
        let is_update = |name: String| name.starts_with("update");
        assert!(
            !left
                .flatten()
                .any(|file| is_update(file.file_name().into_string().unwrap()))
        );
        let error = session.refusal(install(VERSION));
        assert_eq!(error.message, "No update is ready.");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_newest_version_does_not_install_itself_again() {
    let daemon = Daemon::start_with(TestPlatform::default(), updates()).await;
    let session = daemon.connect();
    let server = release_service(env!("CARGO_PKG_VERSION")).await;
    daemon.platform.route_direct(GITHUB, server);
    let error = session.refusal(Request::PrepareUpdate);
    assert_eq!(error.message, "Ekorre is already up to date.");
}

/// Scoop, an archive and other package managers look after their own files.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_that_something_else_installed_only_hears_of_updates() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    assert!(!session.client.installs_updates());
    let error = session.refusal(Request::PrepareUpdate);
    assert!(error.message.contains("the way you installed it"));
}
