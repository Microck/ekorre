//! The link to the daemon. No request ever runs on the UI thread.
//!
//! One thread connects, reads the first snapshot and then waits for events. Each request is a task
//! of its own, because a [`Client`] waits for as long as the daemon needs: a slow proxy check must
//! not hold back a "Disconnect". Both hand their results to one [`Sink`], which puts them on the UI
//! thread.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{Arc, Mutex, PoisonError, mpsc},
    time::Duration,
};

use ekorre_core::{
    ConfigExport, CountryEntry, ImportRow, ProbeReport, Settings, SourceId, SourceView, Usage,
    ipc::{Client, ClientError, Event, IpcAddress, Status},
    sentence, write_private_file,
};

use crate::{
    banner::Problem,
    setup::{self, Change, Outcome},
};

const RETRY_EVERY: Duration = Duration::from_secs(3);

/// Everything that the window shows about a running daemon. It exists only while there is one, so
/// nothing old can stay on screen after the daemon has gone.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub status: Status,
    pub daemon_version: String,
    /// Whether the daemon can put a newer release in place of itself and this app.
    pub installs_updates: bool,
    /// `None` when the daemon cannot read its configuration. The status says why.
    pub settings: Option<Settings>,
    pub usage: Option<Usage>,
    /// Or why the daemon refused to give it. An empty one says that nothing is set up, and a user
    /// with proxies must never read that.
    pub inventory: Result<Inventory, String>,
    /// Ports that the provider refused since the connection began.
    pub refused_ports: Vec<u16>,
    pub other_vpn: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inventory {
    pub countries: Vec<CountryEntry>,
    pub sources: Vec<SourceView>,
}

/// What a request was for. The reply comes back with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Task {
    PickWindow,
    Launch,
    Connect,
    Disconnect,
    SignIn,
    Import,
    AddAccount,
    Remove,
    SetCountry,
    Probe(SourceId),
    SaveSettings,
    Export,
    ReadConfig,
    ImportConfig,
    BrowserLink,
    CheckForUpdate,
    InstallUpdate,
    Setup(Change),
}

impl Task {
    /// Whether the main buttons wait for this one.
    pub fn changes_connection(&self) -> bool {
        matches!(self, Self::Connect | Self::Disconnect | Self::SignIn)
    }
}

#[derive(Debug)]
pub enum Update {
    LaunchFailed(String),
    Online(Box<Snapshot>),
    Offline(Problem),
    Event(Event),
    Inventory(Result<Inventory, String>),
    Reply(Task, Result<Reply, String>),
}

#[derive(Debug)]
pub enum Reply {
    PickedWindow(Option<PathBuf>),
    Launched(uuid::Uuid, ekorre_core::CountryCode, String),
    /// It is done. What changed in the daemon arrives as events.
    Done,
    Imported(Vec<ImportRow>),
    Checked(ProbeReport),
    Exported(PathBuf),
    /// A configuration file that was read and checked. Nothing has changed yet.
    ConfigRead(Box<ConfigExport>),
    /// What `ekorre-nmh` printed.
    BrowserLink(String),
    /// The version of the newest release.
    LatestRelease(String),
    Setup(Outcome),
}

pub type Sink = Arc<dyn Fn(Update) + Send + Sync>;

#[derive(Clone)]
pub struct Service {
    client: Arc<Mutex<Option<Arc<Client>>>>,
    launches: Arc<Mutex<Vec<(uuid::Uuid, crate::launch::LaunchHandle)>>>,
    retry: mpsc::Sender<()>,
    sink: Sink,
}

impl Service {
    /// Connects in the background and keeps trying for as long as the program runs.
    pub fn start(address: IpcAddress, sink: Sink) -> Self {
        let (retry, wanted) = mpsc::channel();
        let service = Self {
            client: Arc::default(),
            launches: Arc::default(),
            retry,
            sink,
        };
        let link = service.clone();
        spawn("ekorre-service", move || {
            loop {
                let problem = link.stay_connected(&address);
                link.set_client(None);
                (link.sink)(Update::Offline(problem));
                // Several presses count once, and a press during a session is out of date.
                let _ = wanted.recv_timeout(RETRY_EVERY);
                while wanted.try_recv().is_ok() {}
            }
        });
        service
    }

    /// A link to nothing: every request fails. For the first frame, scenes and tests.
    pub fn detached() -> Self {
        Self {
            client: Arc::default(),
            launches: Arc::default(),
            retry: mpsc::channel().0,
            sink: Arc::new(|_| {}),
        }
    }

    /// Stops every separate browser/app window and removes its temporary profile directory.
    pub fn stop_launches(&self) {
        let handles: Vec<_> = {
            let mut guard = self.launches.lock().unwrap_or_else(PoisonError::into_inner);
            guard.drain(..).collect()
        };
        for (_, handle) in handles {
            handle.stop();
        }
    }

    /// Looks for the daemon now instead of after the next pause.
    pub fn retry(&self) {
        let _ = self.retry.send(());
    }

    /// Asks the daemon for something. The answer arrives as [`Update::Reply`].
    pub fn ask(
        &self,
        task: Task,
        request: impl FnOnce(&Client) -> Result<Reply, ClientError> + Send + 'static,
    ) {
        self.reply_with(task, move |service| {
            request(&*service.client()?).map_err(explain)
        });
    }

    /// Writes the configuration without passwords to `path`. The dialog has already asked whether to
    /// replace a file that is there.
    pub fn export(&self, path: PathBuf) {
        self.reply_with(Task::Export, move |service| {
            let document = service.client()?.export_config(false).map_err(explain)?;
            write_private_file(&path, &document.to_json(), true)
                .map_err(|error| sentence(&error.to_string()))?;
            Ok(Reply::Exported(path))
        });
    }

    /// Reads and checks a configuration file. The daemon learns nothing of it yet.
    pub fn read_config(&self, path: PathBuf) {
        self.reply_with(Task::ReadConfig, move |_| {
            let text = fs::read_to_string(&path).map_err(|error| sentence(&error.to_string()))?;
            ConfigExport::from_json(&text)
                .map(|document| Reply::ConfigRead(Box::new(document)))
                .map_err(|error| sentence(&error.to_string()))
        });
    }

    /// Runs `ekorre-nmh install` or `ekorre-nmh status`, which work for the current user.
    pub fn browser_link(&self, command: BrowserCommand) {
        self.reply_with(Task::BrowserLink, move |_| {
            // Only the copy that was installed beside this program, never one from `PATH`.
            let program = std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(Path::parent)
                .map(|folder| folder.join(format!("ekorre-nmh{}", std::env::consts::EXE_SUFFIX)))
                .filter(|program| program.is_file())
                .ok_or("The native host binary (ekorre-nmh) is missing. Reinstall Ekorre.")?;
            let output = Command::new(program)
                .arg(command.argument())
                .output()
                .map_err(|error| sentence(&error.to_string()))?;
            report_of(&output).map(Reply::BrowserLink)
        });
    }

    /// Adds, updates or removes the service itself. It works without one, and waits until the user
    /// has answered the password prompt.
    pub fn set_up(&self, change: Change) {
        self.reply_with(Task::Setup(change), move |_| {
            setup::run(change).map(Reply::Setup)
        });
    }

    /// Fetches the newest release and starts its installer. When that works the link ends, and the
    /// next daemon is the new one.
    pub fn install_update(&self) {
        self.reply_with(Task::InstallUpdate, |service| {
            let client = service.client()?;
            let (version, app) = client.prepare_update().map_err(explain)?;
            if let Some(app) = app {
                setup::replace_app(&app)?;
            }
            client.install_update(version).map_err(explain)?;
            Ok(Reply::Done)
        });
    }

    /// Puts the old app back after an update that failed, because its service is the old one too.
    pub fn undo_update(&self) {
        spawn("ekorre-undo", setup::restore_app);
    }

    /// The service and this app belong together, so nobody needs the app from before an update.
    pub fn finish_update(&self) {
        spawn("ekorre-tidy", setup::forget_old_app);
    }

    pub fn pick_window(&self, owner: std::sync::Weak<()>) {
        self.reply_with(Task::PickWindow, move |_| {
            crate::window_picker::pick(owner)
                .map(Reply::PickedWindow)
                .map_err(|error| sentence(&error.to_string()))
        });
    }

    pub fn launch(&self, country: ekorre_core::CountryCode, target: crate::launch::Target) {
        let service = self.clone();
        spawn("ekorre-launch", move || {
            let start = || {
                let client = service.client()?;
                let lease = client.open_lease(country).map_err(explain)?;
                let name = match &target {
                    crate::launch::Target::Browser(kind) => kind.name().to_owned(),
                    crate::launch::Target::App(path) => path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                };
                match crate::launch::Launch::start(target, &lease) {
                    Ok(process) => Ok((client, lease, process, name)),
                    Err(error) => {
                        let _ = client.close_lease(lease.id);
                        Err(sentence(&error.to_string()))
                    }
                }
            };
            match start() {
                Err(error) => (service.sink)(Update::Reply(Task::Launch, Err(error))),
                Ok((client, lease, process, name)) => {
                    let id = lease.id;
                    let handle = process.handle();
                    service
                        .launches
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push((id, handle));
                    (service.sink)(Update::Reply(
                        Task::Launch,
                        Ok(Reply::Launched(id, country, name)),
                    ));
                    if let Err(error) = process.wait(lease) {
                        (service.sink)(Update::LaunchFailed(sentence(&error.to_string())));
                    }
                    service
                        .launches
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .retain(|(entry, _)| *entry != id);
                    let _ = client.close_lease(id);
                }
            }
        });
    }

    fn reply_with(
        &self,
        task: Task,
        work: impl FnOnce(&Self) -> Result<Reply, String> + Send + 'static,
    ) {
        let service = self.clone();
        spawn("ekorre-request", move || {
            let reply = work(&service);
            (service.sink)(Update::Reply(task, reply));
        });
    }

    fn client(&self) -> Result<Arc<Client>, String> {
        let client = self.client.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(client.clone().ok_or("The Ekorre service is not running.")?)
    }

    fn set_client(&self, client: Option<Arc<Client>>) {
        *self.client.lock().unwrap_or_else(PoisonError::into_inner) = client;
    }

    /// Returns when the connection ends, or when there never was one.
    fn stay_connected(&self, address: &IpcAddress) -> Problem {
        let (client, events) = match Client::connect(address) {
            Ok(connection) => connection,
            Err(error) => return error.into(),
        };
        let client = Arc::new(client);
        let snapshot = match first_snapshot(&client) {
            Ok(snapshot) => snapshot,
            Err(error) => return error.into(),
        };
        // Before the window hears of the daemon, or its first request would find no client.
        self.set_client(Some(Arc::clone(&client)));
        (self.sink)(Update::Online(Box::new(snapshot)));
        for event in events {
            if event == Event::InventoryChanged {
                match inventory(&client) {
                    Ok(inventory) => (self.sink)(Update::Inventory(inventory)),
                    Err(error) => return error.into(),
                }
            } else {
                (self.sink)(Update::Event(event));
            }
        }
        ClientError::Disconnected.into()
    }
}

/// Why a request failed, in a whole sentence.
fn explain(error: ClientError) -> String {
    match error {
        ClientError::TooLong => "The list is too long. Add it in smaller parts.".to_owned(),
        ClientError::Disconnected => {
            "The Ekorre service closed the connection unexpectedly.".to_owned()
        }
        ClientError::UnexpectedReply => {
            "The Ekorre service sent an unexpected reply. Reinstall Ekorre.".to_owned()
        }
        ClientError::Unreachable(_) | ClientError::Refused(_) => sentence(&error.to_string()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserCommand {
    Install,
    Status,
}

impl BrowserCommand {
    fn argument(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Status => "status",
        }
    }
}

/// `ekorre-nmh` explains each browser on stdout. It also does that when one of them is not ready, and
/// then it ends with a failure that is no error. Without a report, stderr says what went wrong.
fn report_of(output: &Output) -> Result<String, String> {
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).trim().to_owned();
    let report = text(&output.stdout);
    if report.is_empty() {
        Err(sentence(&text(&output.stderr)))
    } else {
        Ok(report)
    }
}

/// Subscribes before it reads, so no change falls between the two. An event from before the reads
/// can then arrive after them, but the event for the newer state follows it at once.
fn first_snapshot(client: &Client) -> Result<Snapshot, ClientError> {
    client.subscribe()?;
    Ok(Snapshot {
        status: client.status()?,
        daemon_version: client.daemon_version().to_owned(),
        installs_updates: client.installs_updates(),
        settings: optional(client.get_settings())?,
        usage: optional(client.get_usage())?,
        inventory: inventory(client)?,
        refused_ports: Vec::new(),
        other_vpn: None,
    })
}

/// A refusal is not the end of the connection. The rest of the window still works, and the lists
/// show the daemon's own words.
fn inventory(client: &Client) -> Result<Result<Inventory, String>, ClientError> {
    let read = || {
        Ok(Inventory {
            countries: client.list_countries()?,
            sources: client.list_sources()?,
        })
    };
    match read() {
        Err(ClientError::Refused(error)) => Ok(Err(error.message)),
        result => result.map(Ok),
    }
}

/// A daemon that cannot read its configuration refuses some requests. Its status is still worth
/// showing, so a refusal is not the end of the connection.
fn optional<T>(result: Result<T, ClientError>) -> Result<Option<T>, ClientError> {
    match result {
        Err(ClientError::Refused(_)) => Ok(None),
        result => result.map(Some),
    }
}

/// Runs `work` on one of Rune's task threads. Rune starts another one when all of them are busy, so
/// work that waits holds up nothing.
pub fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    rune::task::spawn(name, work).expect("the system can start a thread");
}

/// A real socket and a small daemon behind it, as in the client tests of `ekorre-core`.
#[cfg(all(test, unix))]
mod tests {
    use std::{
        io::{BufReader, Write},
        os::unix::{
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
        sync::atomic::{AtomicU32, Ordering},
        thread,
    };

    use ekorre_core::{
        ByteCount, Config, Protection, Scheme, Secret, TunnelState,
        ipc::{
            self, ClientMessage, ErrorCode, IpcError, Outcome, PROTOCOL_VERSION, Request, Response,
            ServerMessage,
        },
    };

    use super::*;
    use crate::import::ImportForm;

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "ekorre-ui-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn socket(&self) -> PathBuf {
            self.0.join("ekorred.sock")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Peer(BufReader<UnixStream>);

    impl Peer {
        fn accept(listener: &UnixListener) -> Self {
            Self(BufReader::new(listener.accept().unwrap().0))
        }

        fn send(&mut self, message: &ServerMessage) {
            // The other side may already have gone, which is what some tests are about.
            let _ = self
                .0
                .get_mut()
                .write_all(&ipc::encode_line(message).unwrap());
        }

        /// Answers with `answer` until the client goes away or `answer` returns `None`.
        fn serve(&mut self, mut answer: impl FnMut(&Request) -> Option<Outcome>) {
            while let Ok(Some(ClientMessage { id, request })) = ipc::read_line(&mut self.0) {
                let Some(outcome) = answer(&request) else {
                    return;
                };
                self.send(&ServerMessage::Response { id, outcome });
            }
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn idle() -> Status {
        Status::new(TunnelState::Disconnected {
            blocking: false,
            resume: None,
        })
    }

    fn ok(response: Response) -> Option<Outcome> {
        Some(Outcome::Ok(response))
    }

    /// What a healthy daemon with nothing set up says.
    fn healthy(request: &Request) -> Option<Outcome> {
        ok(match request {
            Request::Hello { .. } => Response::Welcome {
                protocol: PROTOCOL_VERSION,
                daemon_version: "0.1.0".into(),
                installs_updates: false,
            },
            Request::GetStatus => Response::Status { status: idle() },
            Request::GetSettings => Response::Settings {
                settings: Settings::default(),
            },
            Request::GetUsage => Response::Usage {
                usage: Usage {
                    session: ByteCount::default(),
                    month: ByteCount::default(),
                    monthly_cap_bytes: None,
                },
            },
            Request::ListCountries => Response::Countries { countries: vec![] },
            Request::ListSources => Response::Sources { sources: vec![] },
            Request::ExportConfig { .. } => Response::Config {
                document: ConfigExport {
                    config: Config::default(),
                    secrets: None,
                },
            },
            _ => Response::Done,
        })
    }

    fn start(folder: &Folder) -> (Service, mpsc::Receiver<Update>) {
        let (sender, updates) = mpsc::channel();
        let sink: Sink = Arc::new(move |update| drop(sender.send(update)));
        (
            Service::start(IpcAddress::new(folder.socket()), sink),
            updates,
        )
    }

    fn disconnect(service: &Service) {
        service.ask(Task::Disconnect, |client| {
            client.disconnect().map(|()| Reply::Done)
        });
    }

    fn next(updates: &mpsc::Receiver<Update>) -> Update {
        updates.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn a_missing_daemon_is_reported_and_found_after_a_retry() {
        let folder = Folder::new();
        let (service, updates) = start(&folder);
        assert!(matches!(
            next(&updates),
            Update::Offline(Problem::NotRunning)
        ));

        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || Peer::accept(&listener).serve(healthy));
        service.retry();
        let Update::Online(snapshot) = next(&updates) else {
            panic!("not online")
        };
        assert_eq!(snapshot.status, idle());
        assert_eq!(snapshot.settings, Some(Settings::default()));
    }

    #[test]
    fn events_arrive_and_the_end_of_the_daemon_ends_the_snapshot() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || {
            let mut peer = Peer::accept(&listener);
            let mut has_snapshot = false;
            // The sources are the last request of the snapshot.
            peer.serve(|request| {
                if has_snapshot {
                    return None;
                }
                has_snapshot = *request == Request::ListSources;
                healthy(request)
            });
        });
        let (service, updates) = start(&folder);
        assert!(matches!(next(&updates), Update::Online(_)));

        // The daemon hangs up on this one.
        disconnect(&service);
        let ends = [next(&updates), next(&updates)];
        assert!(ends.iter().any(|update| matches!(
            update,
            Update::Reply(Task::Disconnect, Err(message)) if message.contains("closed the connection")
        )));
        assert!(
            ends.iter()
                .any(|update| matches!(update, Update::Offline(Problem::Closed)))
        );
    }

    #[test]
    fn a_change_of_the_inventory_reads_it_again() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || {
            let mut peer = Peer::accept(&listener);
            let mut lists = 0;
            while let Ok(Some(ClientMessage { id, request })) = ipc::read_line(&mut peer.0) {
                let is_list = request == Request::ListCountries;
                lists += u32::from(is_list);
                let outcome = if is_list && lists > 1 {
                    Outcome::Ok(Response::Countries {
                        countries: vec![CountryEntry {
                            country: Some("SE".parse().unwrap()),
                            sources: 1,
                            disputed: false,
                            on_request: false,
                        }],
                    })
                } else {
                    healthy(&request).unwrap()
                };
                peer.send(&ServerMessage::Response { id, outcome });
                if request == Request::Disconnect {
                    peer.send(&ServerMessage::Event {
                        event: Event::InventoryChanged,
                    });
                }
            }
        });
        let (service, updates) = start(&folder);
        assert!(matches!(next(&updates), Update::Online(_)));
        disconnect(&service);
        let changed = [next(&updates), next(&updates)]
            .into_iter()
            .find_map(|update| match update {
                Update::Inventory(inventory) => Some(inventory.unwrap()),
                _ => None,
            })
            .unwrap();
        assert_eq!(changed.countries.len(), 1);
    }

    /// A slow answer must not hold back the next request.
    #[test]
    fn a_slow_check_does_not_delay_a_disconnect() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || {
            let mut peer = Peer::accept(&listener);
            while let Ok(Some(ClientMessage { id, request })) = ipc::read_line(&mut peer.0) {
                // Never answers a check.
                if !matches!(request, Request::Probe { .. }) {
                    let outcome = healthy(&request).unwrap();
                    peer.send(&ServerMessage::Response { id, outcome });
                }
            }
        });
        let (service, updates) = start(&folder);
        assert!(matches!(next(&updates), Update::Online(_)));
        let source = SourceId::random();
        service.ask(Task::Probe(source), move |client| {
            client.probe(source, None).map(Reply::Checked)
        });
        disconnect(&service);
        assert!(matches!(
            next(&updates),
            Update::Reply(Task::Disconnect, Ok(Reply::Done))
        ));
    }

    /// The first thing that a window hears from a daemon that answers `hello` with this.
    fn problem_after(hello: Option<Outcome>) -> Problem {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || {
            let mut peer = Peer::accept(&listener);
            if let Some(outcome) = hello {
                peer.send(&ServerMessage::Response { id: 0, outcome });
            }
        });
        let (_service, updates) = start(&folder);
        match next(&updates) {
            Update::Offline(problem) => problem,
            other => panic!("not offline: {other:?}"),
        }
    }

    #[test]
    fn a_refusal_a_hang_up_and_a_broken_install_are_three_problems() {
        let refusal = |code| {
            Some(Outcome::Error(IpcError {
                code,
                message: "No.".into(),
            }))
        };
        assert_eq!(
            problem_after(refusal(ErrorCode::Forbidden)),
            Problem::NotAllowed
        );
        assert_eq!(
            problem_after(refusal(ErrorCode::ProtocolMismatch)),
            Problem::Refused("No.".to_owned())
        );
        assert_eq!(problem_after(None), Problem::Closed);
        assert_eq!(problem_after(ok(Response::Done)), Problem::UnexpectedReply);
    }

    #[test]
    fn a_pasted_list_is_saved_whole_and_for_the_chosen_country() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        let (sender, imports) = mpsc::channel();
        thread::spawn(move || {
            Peer::accept(&listener).serve(|request| {
                if matches!(request, Request::Import { .. }) {
                    sender.send(request.clone()).unwrap();
                    return ok(Response::ImportReport { rows: vec![] });
                }
                healthy(request)
            });
        });
        let (service, updates) = start(&folder);
        assert!(matches!(next(&updates), Update::Online(_)));

        let list = "# mine\n203.0.113.7:8080:alice:s3cret";
        let mut form = ImportForm::default();
        form.text.replace_text(list.to_owned());
        form.scheme = Scheme::Socks5;
        form.country = Some("SE".parse().unwrap());
        let request = form.request();
        service.ask(Task::Import, |client| request(client).map(Reply::Imported));
        assert!(matches!(
            next(&updates),
            Update::Reply(Task::Import, Ok(Reply::Imported(_)))
        ));
        assert_eq!(
            imports.recv().unwrap(),
            Request::Import {
                text: Secret::new(list),
                default_scheme: Scheme::Socks5,
                country: form.country,
                dry_run: false,
            }
        );
    }

    #[test]
    fn a_reply_of_another_kind_says_to_reinstall() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || {
            Peer::accept(&listener).serve(|request| match request {
                Request::Disconnect => ok(Response::Countries { countries: vec![] }),
                _ => healthy(request),
            });
        });
        let (service, updates) = start(&folder);
        assert!(matches!(next(&updates), Update::Online(_)));
        disconnect(&service);
        let Update::Reply(Task::Disconnect, Err(message)) = next(&updates) else {
            panic!("not refused")
        };
        assert_eq!(
            message,
            "The Ekorre service sent an unexpected reply. Reinstall Ekorre."
        );
    }

    #[test]
    fn a_daemon_without_a_readable_configuration_still_has_a_status() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || {
            Peer::accept(&listener).serve(|request| match request {
                Request::Hello { .. } | Request::Subscribe | Request::GetStatus => healthy(request),
                _ => Some(Outcome::Error(IpcError {
                    code: ErrorCode::InvalidConfig,
                    message: "The configuration cannot be read.".into(),
                })),
            });
        });
        let (_service, updates) = start(&folder);
        let Update::Online(snapshot) = next(&updates) else {
            panic!("not online")
        };
        assert_eq!(snapshot.status.protection, Protection::None);
        assert_eq!(snapshot.settings, None);
        assert_eq!(
            snapshot.inventory,
            Err("The configuration cannot be read.".to_owned())
        );
    }

    /// An empty list would tell the user that their proxies are gone.
    #[test]
    fn a_refused_list_is_an_error_and_not_an_empty_list() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || {
            Peer::accept(&listener).serve(|request| match request {
                Request::ListSources => Some(Outcome::Error(IpcError {
                    code: ErrorCode::Internal,
                    message: "The answer is too long to send.".into(),
                })),
                _ => healthy(request),
            });
        });
        let (_service, updates) = start(&folder);
        let Update::Online(snapshot) = next(&updates) else {
            panic!("not online")
        };
        assert_eq!(
            snapshot.inventory,
            Err("The answer is too long to send.".to_owned())
        );
        // The rest of the window does not depend on it.
        assert_eq!(snapshot.settings, Some(Settings::default()));
    }

    #[test]
    fn an_exported_file_reads_back_and_holds_no_password() {
        let folder = Folder::new();
        let listener = UnixListener::bind(folder.socket()).unwrap();
        thread::spawn(move || {
            Peer::accept(&listener).serve(|request| {
                if let Request::ExportConfig { include_secrets } = request {
                    assert!(!include_secrets);
                }
                healthy(request)
            });
        });
        let (service, updates) = start(&folder);
        assert!(matches!(next(&updates), Update::Online(_)));

        let path = folder.0.join("ekorre.json");
        service.export(path.clone());
        let Update::Reply(Task::Export, Ok(Reply::Exported(written))) = next(&updates) else {
            panic!("not exported")
        };
        assert_eq!(written, path);
        assert!(!fs::read_to_string(&path).unwrap().contains("secrets"));
        assert_eq!(mode(&path), 0o600);

        // A file from before keeps its place and loses its readers.
        fs::set_permissions(&path, PermissionsExt::from_mode(0o644)).unwrap();
        service.export(path.clone());
        assert!(matches!(
            next(&updates),
            Update::Reply(Task::Export, Ok(Reply::Exported(_)))
        ));
        assert_eq!(mode(&path), 0o600);

        service.read_config(path);
        let Update::Reply(Task::ReadConfig, Ok(Reply::ConfigRead(document))) = next(&updates)
        else {
            panic!("not read")
        };
        assert_eq!(document.config, Config::default());
    }

    #[test]
    fn a_browser_that_is_not_ready_is_a_report_and_no_error() {
        let run = |script: &str| {
            let output = Command::new("sh").args(["-c", script]).output().unwrap();
            report_of(&output)
        };
        let state = "Firefox: not installed. Run ekorre-nmh install";
        assert_eq!(
            run(&format!("echo '{state}'; exit 1")),
            Ok(state.to_owned())
        );
        assert_eq!(
            run("echo 'the home folder is unknown' >&2; exit 1"),
            Err("The home folder is unknown.".to_owned())
        );
    }

    #[test]
    fn a_broken_file_says_where_it_broke() {
        let folder = Folder::new();
        let path = folder.0.join("broken.json");
        fs::write(&path, "{\"config\":{\"version\":7}}").unwrap();
        let (service, updates) = start(&folder);
        assert!(matches!(next(&updates), Update::Offline(_)));
        service.read_config(path);
        let message = loop {
            if let Update::Reply(Task::ReadConfig, Err(message)) = next(&updates) {
                break message;
            }
        };
        assert_eq!(
            message,
            "Configuration version 7 is not supported; this version of Ekorre reads version 1."
        );
    }
}
