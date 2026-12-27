use std::{
    collections::HashMap,
    io::{self, BufReader, Cursor, Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

use interprocess::local_socket::{GenericFilePath, Stream, ToFsName, traits::Stream as _};
use uuid::Uuid;

use super::{
    ClientMessage, Event, IpcAddress, IpcError, Lease, NewAccount, Outcome, PROTOCOL_VERSION,
    Request, Response, ServerMessage, Status, encode_line, read_line,
};
use crate::{
    config::{ConfigExport, Settings},
    country::CountryCode,
    frame::FrameError,
    import::ImportRow,
    inventory::{CountryEntry, SourceView},
    observe::ProbeReport,
    usage::Usage,
    value::{Scheme, Secret, SourceId},
};

/// A connection to the daemon. It blocks, and any number of threads can share it.
///
/// Dropping it closes the connection, which ends its leases and its [`Events`].
pub struct Client {
    connection: Arc<Connection>,
    daemon_version: String,
    installs_updates: bool,
}

/// Events in the order the daemon sent them. Ends when the connection does. Nothing arrives before
/// [`Client::subscribe`].
pub struct Events {
    receiver: mpsc::Receiver<(u64, Event)>,
    min_seq: u64,
}

impl Events {
    fn discard_through(&mut self, seq: u64) {
        self.min_seq = self.min_seq.max(seq);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("the Ekorre service cannot be reached: {0}")]
    Unreachable(io::Error),
    #[error("the connection to the Ekorre service ended")]
    Disconnected,
    #[error("the request is too long")]
    TooLong,
    /// The reply belongs to another kind of request. All programs ship together, so this means a
    /// broken install and not a lost connection.
    #[error("the Ekorre service sent an unexpected reply")]
    UnexpectedReply,
    #[error(transparent)]
    Refused(IpcError),
}

const HELLO_ID: u64 = 1;

/// Runs before the reader thread starts, so nothing here has to wait its turn. Any bytes buffered
/// past the welcome line are returned so the reader thread does not lose pipelined messages.
/// Returns the version of the daemon, whether it installs updates, and any leftover bytes.
fn say_hello(mut stream: &Stream) -> Result<(String, bool, Vec<u8>), ClientError> {
    let hello = encode_line(&ClientMessage {
        id: HELLO_ID,
        request: Request::Hello {
            protocol: PROTOCOL_VERSION,
        },
    })
    .map_err(|_| ClientError::TooLong)?;
    // The daemon answers an unauthorized user with `forbidden` and hangs up. If it closes before
    // this write finishes, the reply is still there to read.
    let _ = stream.write_all(&hello);
    let mut reader = BufReader::new(stream);
    match read_line(&mut reader) {
        Ok(Some(ServerMessage::Response { id, outcome })) => match outcome {
            Outcome::Ok(Response::Welcome {
                protocol,
                daemon_version,
                installs_updates,
            }) if id == HELLO_ID && protocol == PROTOCOL_VERSION => {
                Ok((daemon_version, installs_updates, reader.buffer().to_vec()))
            }
            Outcome::Error(error) if id == HELLO_ID || id == 0 => Err(ClientError::Refused(error)),
            _ => Err(ClientError::UnexpectedReply),
        },
        Ok(Some(ServerMessage::Event { .. })) => Err(ClientError::UnexpectedReply),
        _ => Err(ClientError::Disconnected),
    }
}

type ReplySender = mpsc::Sender<(u64, Outcome)>;

struct Connection {
    stream: Stream,
    /// The last request ID. Held while writing, so that two messages never mix.
    last_id: Mutex<u64>,
    /// Who waits for which reply, paired with the event sequence number observed on the wire
    /// when that reply arrived. `None` once the connection has ended.
    waiting: Mutex<Option<HashMap<u64, ReplySender>>>,
    client_dropped: AtomicBool,
}

impl Client {
    /// Connects and sends `hello`.
    pub fn connect(address: &IpcAddress) -> Result<(Self, Events), ClientError> {
        let stream = address
            .path()
            .to_fs_name::<GenericFilePath>()
            .and_then(Stream::connect)
            .map_err(ClientError::Unreachable)?;
        let (daemon_version, installs_updates, leftover) = say_hello(&stream)?;
        let connection = Arc::new(Connection {
            stream,
            last_id: Mutex::new(HELLO_ID),
            waiting: Mutex::new(Some(HashMap::new())),
            client_dropped: AtomicBool::new(false),
        });
        let (event_sender, events) = mpsc::channel();
        let reader = Arc::clone(&connection);
        thread::Builder::new()
            .name("ekorre-ipc".to_owned())
            .spawn(move || {
                reader.read(leftover, &event_sender);
                // Every caller that still waits sees its sender go away.
                lock(&reader.waiting).take();
            })
            .map_err(ClientError::Unreachable)?;
        let client = Self {
            connection,
            daemon_version,
            installs_updates,
        };
        Ok((
            client,
            Events {
                receiver: events,
                min_seq: 0,
            },
        ))
    }

    /// The release that the daemon belongs to, such as "0.1.0". An update of the app can leave an
    /// older one running.
    pub fn daemon_version(&self) -> &str {
        &self.daemon_version
    }

    /// Whether [`Client::prepare_update`] works for this copy of Ekorre.
    pub fn installs_updates(&self) -> bool {
        self.installs_updates
    }

    /// Sends a request and waits for its reply.
    pub fn call(&self, request: Request) -> Result<Response, ClientError> {
        self.call_with_seq(request).map(|(response, _)| response)
    }

    fn call_with_seq(&self, request: Request) -> Result<(Response, u64), ClientError> {
        let (sender, reply) = mpsc::channel();
        self.connection.send(request, sender)?;
        match reply.recv() {
            Ok((seq, Outcome::Ok(response))) => Ok((response, seq)),
            Ok((_, Outcome::Error(error))) => Err(ClientError::Refused(error)),
            Err(mpsc::RecvError) => Err(ClientError::Disconnected),
        }
    }
}

/// Sends `$request` and takes `$value` out of the one response that answers it.
macro_rules! ask {
    ($client:expr, $request:expr, $response:pat => $value:expr) => {
        match $client.call($request)? {
            $response => Ok($value),
            _ => Err(ClientError::UnexpectedReply),
        }
    };
}

/// Requests with the type of their reply.
impl Client {
    /// Starts the [`Events`] of this connection.
    pub fn subscribe(&self) -> Result<(), ClientError> {
        ask!(self, Request::Subscribe, Response::Done => ())
    }

    pub fn status(&self) -> Result<Status, ClientError> {
        ask!(self, Request::GetStatus, Response::Status { status } => status)
    }

    /// Reads the current status and discards any events received on the wire before that reply,
    /// without dropping events that arrive after the reply.
    pub fn status_synced(&self, events: &mut Events) -> Result<Status, ClientError> {
        let (response, seq) = self.call_with_seq(Request::GetStatus)?;
        match response {
            Response::Status { status } => {
                events.discard_through(seq);
                Ok(status)
            }
            _ => Err(ClientError::UnexpectedReply),
        }
    }

    /// Returns when the attempt has begun, not when it has succeeded.
    pub fn connect_to(&self, country: CountryCode) -> Result<(), ClientError> {
        ask!(self, Request::Connect { country }, Response::Done => ())
    }

    pub fn change_session(
        &self,
        source: SourceId,
        country: CountryCode,
        mode: crate::SessionMode,
        minutes: Option<u16>,
    ) -> Result<(), ClientError> {
        ask!(self, Request::ChangeSession {source,country,mode,minutes}, Response::Done => ())
    }

    pub fn disconnect(&self) -> Result<(), ClientError> {
        ask!(self, Request::Disconnect, Response::Done => ())
    }

    pub fn sign_in_to_network(&self, minutes: u8) -> Result<(), ClientError> {
        ask!(self, Request::SignInToNetwork { minutes }, Response::Done => ())
    }

    pub fn list_countries(&self) -> Result<Vec<CountryEntry>, ClientError> {
        ask!(self, Request::ListCountries, Response::Countries { countries } => countries)
    }

    pub fn list_sources(&self) -> Result<Vec<SourceView>, ClientError> {
        ask!(self, Request::ListSources, Response::Sources { sources } => sources)
    }

    pub fn import(
        &self,
        text: Secret,
        default_scheme: Scheme,
        country: Option<CountryCode>,
        dry_run: bool,
    ) -> Result<Vec<ImportRow>, ClientError> {
        let request = Request::Import {
            text,
            default_scheme,
            country,
            dry_run,
        };
        ask!(self, request, Response::ImportReport { rows } => rows)
    }

    pub fn add_account(&self, account: NewAccount) -> Result<SourceId, ClientError> {
        ask!(self, Request::AddAccount { account }, Response::SourceAdded { source } => source)
    }

    pub fn remove_source(&self, source: SourceId) -> Result<(), ClientError> {
        ask!(self, Request::RemoveSource { source }, Response::Done => ())
    }

    pub fn set_source_country(
        &self,
        source: SourceId,
        country: Option<CountryCode>,
    ) -> Result<(), ClientError> {
        ask!(self, Request::SetCountry { source, country }, Response::Done => ())
    }

    pub fn probe(
        &self,
        source: SourceId,
        country: Option<CountryCode>,
    ) -> Result<ProbeReport, ClientError> {
        ask!(self, Request::Probe { source, country }, Response::ProbeReport { report } => report)
    }

    pub fn get_usage(&self) -> Result<Usage, ClientError> {
        ask!(self, Request::GetUsage, Response::Usage { usage } => usage)
    }

    pub fn get_settings(&self) -> Result<Settings, ClientError> {
        ask!(self, Request::GetSettings, Response::Settings { settings } => settings)
    }

    pub fn set_settings(&self, settings: Settings) -> Result<(), ClientError> {
        ask!(self, Request::SetSettings { settings }, Response::Done => ())
    }

    pub fn export_config(&self, include_secrets: bool) -> Result<ConfigExport, ClientError> {
        let request = Request::ExportConfig { include_secrets };
        ask!(self, request, Response::Config { document } => document)
    }

    /// Replaces the whole configuration.
    pub fn import_config(&self, document: ConfigExport) -> Result<(), ClientError> {
        ask!(self, Request::ImportConfig { document }, Response::Done => ())
    }

    pub fn open_lease(&self, country: CountryCode) -> Result<Lease, ClientError> {
        ask!(self, Request::OpenLease { country }, Response::Lease { lease } => lease)
    }

    /// The version of the newest release.
    pub fn check_for_update(&self) -> Result<String, ClientError> {
        ask!(self, Request::CheckForUpdate, Response::LatestRelease { version } => version)
    }

    /// Fetches and checks the newest release. Returns its version for [`Client::install_update`], and
    /// the new desktop app, which has to be in place before that. Only macOS has one.
    pub fn prepare_update(&self) -> Result<(String, Option<PathBuf>), ClientError> {
        ask!(self, Request::PrepareUpdate, Response::UpdateReady { version, app } => (version, app))
    }

    /// Returns when the installer starts. When it works, the connection ends soon after.
    pub fn install_update(&self, version: String) -> Result<(), ClientError> {
        ask!(self, Request::InstallUpdate { version }, Response::Done => ())
    }

    pub fn close_lease(&self, lease: Uuid) -> Result<(), ClientError> {
        ask!(self, Request::CloseLease { lease }, Response::Done => ())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // The reader thread waits inside a read, which keeps the stream open, and `interprocess`
        // has no portable way to interrupt it. Any reply wakes it, and then it stops.
        self.connection
            .client_dropped
            .store(true, Ordering::Release);
        let _ = self.connection.send(Request::GetStatus, mpsc::channel().0);
    }
}

impl Iterator for Events {
    type Item = Event;

    fn next(&mut self) -> Option<Event> {
        loop {
            let (seq, event) = self.receiver.recv().ok()?;
            if seq > self.min_seq {
                return Some(event);
            }
        }
    }
}

impl Connection {
    fn send(&self, request: Request, reply: ReplySender) -> Result<(), ClientError> {
        let mut last_id = lock(&self.last_id);
        *last_id += 1;
        let id = *last_id;
        let line = encode_line(&ClientMessage { id, request }).map_err(|_| ClientError::TooLong)?;
        // Before the write, because the reply can arrive before the write returns.
        lock(&self.waiting)
            .as_mut()
            .ok_or(ClientError::Disconnected)?
            .insert(id, reply);
        (&self.stream)
            .write_all(&line)
            .map_err(|_| ClientError::Disconnected)
    }

    /// Hands out messages until the connection ends, breaks the protocol, or loses its client.
    fn read(&self, leftover: Vec<u8>, events: &mpsc::Sender<(u64, Event)>) {
        let mut reader = BufReader::new(Cursor::new(leftover).chain(&self.stream));
        let mut event_seq = 0_u64;
        while let Ok::<_, FrameError>(Some(message)) = read_line(&mut reader) {
            if self.client_dropped.load(Ordering::Acquire) {
                return;
            }
            match message {
                ServerMessage::Response { id, outcome } => {
                    let caller = lock(&self.waiting)
                        .as_mut()
                        .and_then(|calls| calls.remove(&id));
                    if let Some(caller) = caller {
                        // The caller always waits, except for the last request of a dropped client.
                        let _ = caller.send((event_seq, outcome));
                    }
                }
                // The user of this client may not want events.
                ServerMessage::Event { event } => {
                    event_seq += 1;
                    drop(events.send((event_seq, event)));
                }
            }
        }
    }
}

/// No code panics while it holds these locks, so a poisoned one still guards sound data.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
