//! Runs the whole daemon on a platform that changes nothing, and talks to it with the real client.
//! The proxies, the packet engine and the web service behind them are real.

mod connection;
mod files;
mod leases;
mod protocol;
mod updates;

use std::{net::IpAddr, path::Path, sync::Arc, time::Duration};

use ekorre_core::{
    CountryCode, Scheme, Secret, Settings, SourceId, TunnelState,
    ipc::{Client, ClientError, Event, IpcAddress, Request, Response, Status},
};
use ekorre_net::testing::{ProxyKind, TestPlatform, TestProxy, client_tls, exit_service, fixture};
use ekorred::{Options, Updates};
use tempfile::TempDir;
use tokio::{
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};

const EXIT_CHECK: &str = "https://exit.test/cdn-cgi/trace";

struct Daemon {
    platform: Arc<TestPlatform>,
    folder: Arc<TempDir>,
    stop: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

/// A connection with a subscription.
struct Session {
    client: Client,
    events: mpsc::UnboundedReceiver<Event>,
}

impl Daemon {
    async fn start() -> Self {
        let folder = Arc::new(tempfile::tempdir().unwrap());
        Self::start_in(folder, TestPlatform::default()).await
    }

    async fn start_in(folder: Arc<TempDir>, platform: TestPlatform) -> Self {
        Self::start_all(folder, platform, no_updates()).await
    }

    async fn start_with(platform: TestPlatform, updates: Updates) -> Self {
        let folder = Arc::new(tempfile::tempdir().unwrap());
        Self::start_all(folder, platform, updates).await
    }

    async fn start_all(folder: Arc<TempDir>, platform: TestPlatform, updates: Updates) -> Self {
        let platform = Arc::new(platform);
        let options = Options {
            address: address(&folder),
            state_dir: folder.path().join("state"),
            countries: fixture("test-countries.mmdb"),
            updates,
        };
        let (stop, stopped) = oneshot::channel();
        let (ready, is_ready) = oneshot::channel();
        let running = Arc::clone(&platform);
        let task = tokio::spawn(async move {
            let ready = || ready.send(()).unwrap();
            let stop = async { drop(stopped.await) };
            ekorred::run(options, running, client_tls(), ready, stop)
                .await
                .unwrap();
        });
        within(is_ready).await.unwrap();
        Self {
            platform,
            folder,
            stop: Some(stop),
            task: Some(task),
        }
    }

    /// Stops in order, as after a signal.
    async fn stop(mut self) -> Arc<TempDir> {
        self.stop.take().unwrap().send(()).unwrap();
        within(self.task.take().unwrap()).await.unwrap();
        Arc::clone(&self.folder)
    }

    fn state_file(&self, name: &str) -> std::path::PathBuf {
        self.folder.path().join("state").join(name)
    }

    fn connect(&self) -> Session {
        let (client, events) =
            tokio::task::block_in_place(|| Client::connect(&address(&self.folder))).unwrap();
        let (sender, receiver) = mpsc::unbounded_channel();
        std::thread::spawn(move || events.for_each(|event| drop(sender.send(event))));
        let session = Session {
            client,
            events: receiver,
        };
        session.ask(Request::Subscribe);
        session
    }
}

/// As for a daemon that no installer put there.
fn no_updates() -> Updates {
    Updates {
        key: String::new(),
        installer: None,
    }
}

fn address(folder: &TempDir) -> IpcAddress {
    IpcAddress::new(folder.path().join("ekorred.sock"))
}

impl Session {
    fn try_ask(&self, request: Request) -> Result<Response, ClientError> {
        tokio::task::block_in_place(|| self.client.call(request))
    }

    fn ask(&self, request: Request) -> Response {
        self.try_ask(request).unwrap()
    }

    /// The code and text of a refusal.
    fn refusal(&self, request: Request) -> ekorre_core::ipc::IpcError {
        match self.try_ask(request) {
            Err(ClientError::Refused(error)) => error,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn status(&self) -> Status {
        match self.ask(Request::GetStatus) {
            Response::Status { status } => status,
            other => panic!("{other:?}"),
        }
    }

    fn settings(&self) -> Settings {
        match self.ask(Request::GetSettings) {
            Response::Settings { settings } => settings,
            other => panic!("{other:?}"),
        }
    }

    fn change_settings(&self, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.settings();
        change(&mut settings);
        self.ask(Request::SetSettings { settings });
    }

    /// Saves a proxy under a country, and sends the exit check to the test service.
    fn add(&self, proxy: &TestProxy, country: &str) -> SourceId {
        self.change_settings(|settings| settings.exit_check_url = EXIT_CHECK.into());
        let upstream = proxy.upstream();
        let scheme = match upstream.scheme {
            Scheme::Http => "http",
            Scheme::Https => "https",
            Scheme::Socks4 => "socks4",
            Scheme::Socks5 => "socks5",
        };
        let login = upstream
            .credentials
            .map(|login| format!("{}:{}@", login.username, login.password.expose()));
        let login = login.unwrap_or_default();
        let text = format!("{scheme}://{login}{}:{}", upstream.host, upstream.port);
        let before = self.sources();
        self.ask(Request::Import {
            text: Secret::new(text),
            default_scheme: Scheme::Http,
            country: Some(code(country)),
            dry_run: false,
        });
        let after = self.sources();
        after.into_iter().find(|id| !before.contains(id)).unwrap()
    }

    fn sources(&self) -> Vec<SourceId> {
        match self.ask(Request::ListSources) {
            Response::Sources { sources } => sources.iter().map(|source| source.id).collect(),
            other => panic!("{other:?}"),
        }
    }

    async fn event<T>(&mut self, mut pick: impl FnMut(Event) -> Option<T>) -> T {
        within(async {
            loop {
                let event = self.events.recv().await.expect("the connection ended");
                if let Some(found) = pick(event) {
                    return found;
                }
            }
        })
        .await
    }

    /// Waits for a state that `matches` accepts.
    async fn state(&mut self, matches: impl Fn(&TunnelState) -> bool) -> Status {
        self.event(|event| match event {
            Event::StatusChanged { status } if matches(&status.state) => Some(status),
            _ => None,
        })
        .await
    }

    async fn connected(&mut self) -> Status {
        self.state(|state| matches!(state, TunnelState::Connected { .. }))
            .await
    }

    async fn blocked(&mut self) -> Status {
        self.state(|state| matches!(state, TunnelState::Blocked { .. }))
            .await
    }
}

/// A proxy whose exit check says that it is at `exit`.
async fn proxy(kind: ProxyKind, exit: &str) -> TestProxy {
    let service = exit_service("127.0.0.1:0".parse().unwrap(), ip(exit)).await;
    let proxy = TestProxy::start(kind, Some(("alice", "s3cret-pw"))).await;
    proxy.route("exit.test:443", service);
    proxy
}

fn code(country: &str) -> CountryCode {
    country.parse().unwrap()
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

async fn within<T>(future: impl Future<Output = T>) -> T {
    timeout(Duration::from_secs(10), future)
        .await
        .expect("nothing happened for ten seconds")
}
