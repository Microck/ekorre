//! The local socket. It checks who connects, reads requests and writes replies and events.

use std::{io, path::PathBuf, sync::Arc, time::Duration};

use ekorre_core::{
    FrameError,
    ipc::{
        ClientMessage, ErrorCode, Event, IpcAddress, IpcError, MAX_MESSAGE_BYTES, Outcome,
        PROTOCOL_VERSION, Request, Response, ServerMessage, decode_line, encode_line,
    },
};
use ekorre_net::SessionUser;
#[cfg(unix)]
use ekorre_net::UserId;
use interprocess::local_socket::{
    GenericFilePath, ListenerOptions, ToFsName,
    tokio::{Listener, Stream},
    traits::{StreamCommon as _, tokio::Listener as _},
};
use serde::Deserialize;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    sync::{OwnedSemaphorePermit, Semaphore, broadcast, mpsc, oneshot},
    task::{JoinHandle, JoinSet},
    time::timeout,
};
use tracing::{info, warn};
use uuid::Uuid;

use crate::{daemon::Message, state_dir::StateDir};

/// Requests of one connection that wait for an answer. Further ones wait in the socket.
const MAX_PENDING: usize = 64;
/// Lines that a client has not read yet. A client that stops reading loses its connection.
const MAX_UNREAD: usize = 512;
const HELLO_LIMIT: Duration = Duration::from_secs(10);
/// Connections that have not said `hello` yet. A program says it at once, so only one that means
/// harm or hangs can fill this.
const MAX_SILENT: usize = 32;
/// The same for users who may not connect. They have places of their own, or anyone on this machine
/// could take all of the others and lock the real user out.
const MAX_STRANGERS: usize = 32;
/// For the first line of such a user, which only says which request to refuse.
const STRANGER_LIMIT: Duration = Duration::from_secs(2);
const MAX_STRANGER_LINE: u64 = 4096;
/// For the last line to a client that is on its way out.
const FAREWELL_LIMIT: Duration = Duration::from_secs(1);

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("another Ekorre service already uses this socket")]
    AlreadyRunning,
    #[error("the socket cannot be opened: {}", .0.kind())]
    Io(#[from] io::Error),
}

/// Accepts clients until it is dropped.
pub struct Server(JoinHandle<()>);

impl Server {
    /// Returns when the socket is closed, so that the next daemon can open it.
    pub async fn stop(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Context {
    messages: mpsc::UnboundedSender<Message>,
    events: broadcast::Sender<Event>,
    installs_updates: bool,
    /// Holds the list of users. On Windows the pipe has it.
    #[cfg(unix)]
    state_dir: PathBuf,
    /// The user of this process, who may always connect.
    #[cfg(unix)]
    own_user: UserId,
    /// Places for users who may not connect.
    strangers: Semaphore,
}

pub fn start(
    address: &IpcAddress,
    state_dir: PathBuf,
    messages: mpsc::UnboundedSender<Message>,
    events: broadcast::Sender<Event>,
    installs_updates: bool,
) -> Result<Server, ServerError> {
    let listener = listen(address, &state_dir)?;
    let context = Arc::new(Context {
        messages,
        events,
        installs_updates,
        #[cfg(unix)]
        state_dir,
        #[cfg(unix)]
        own_user: std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(address.path())?),
        strangers: Semaphore::new(MAX_STRANGERS),
    });
    Ok(Server(tokio::spawn(accept_all(listener, context))))
}

#[cfg(unix)]
fn listen(address: &IpcAddress, _: &std::path::Path) -> Result<Listener, ServerError> {
    use std::{
        fs::{self, Permissions},
        os::unix::{fs::PermissionsExt, net::UnixStream},
    };

    let path = address.path();
    // A socket file outlives a daemon that crashed. Only a live one answers.
    if UnixStream::connect(path).is_ok() {
        return Err(ServerError::AlreadyRunning);
    }
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let listener = ListenerOptions::new()
        .name(path.to_fs_name::<GenericFilePath>()?)
        .try_overwrite(true)
        .create_tokio()?;
    // Everyone may knock. `Context::admits` decides who gets in.
    fs::set_permissions(path, Permissions::from_mode(0o666))?;
    Ok(listener)
}

/// The access list of the pipe is the whole check, and Windows makes it.
#[cfg(windows)]
fn listen(address: &IpcAddress, state_dir: &std::path::Path) -> Result<Listener, ServerError> {
    use interprocess::os::windows::local_socket::ListenerOptionsExt;

    let users = StateDir::open(state_dir)?.access().users;
    let listener = ListenerOptions::new()
        .name(address.path().to_fs_name::<GenericFilePath>()?)
        .security_descriptor(crate::windows::pipe_access(&users)?)
        .create_tokio();
    match listener {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            Err(ServerError::AlreadyRunning)
        }
        listener => Ok(listener?),
    }
}

async fn accept_all(listener: Listener, context: Arc<Context>) {
    let silent = Arc::new(Semaphore::new(MAX_SILENT));
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                // Without a place the connection closes here. Waiting for one would keep the next
                // client out as well.
                Ok(stream) => if let Ok(place) = Arc::clone(&silent).try_acquire_owned() {
                    connections.spawn(serve(stream, Arc::clone(&context), place));
                }
                Err(error) => {
                    // Usually the limit on open files. Give other clients time to leave.
                    warn!(kind = %error.kind(), "a client could not connect");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
            Some(_) = connections.join_next() => {}
        }
    }
}

impl Context {
    /// The user behind a connection. `None` when the user may not talk to the daemon.
    #[cfg(unix)]
    fn admits(&self, stream: &Stream) -> Option<SessionUser> {
        let user = stream.peer_creds().ok()?.euid()?;
        // The file can change while the daemon runs, so that an installer can add a user.
        let access = StateDir::open(&self.state_dir).ok()?.access();
        is_allowed(user, self.own_user, &access.users).then_some(SessionUser(user))
    }

    #[cfg(windows)]
    fn admits(&self, stream: &Stream) -> Option<SessionUser> {
        let process = stream.peer_creds().ok()?.pid()?;
        crate::windows::user_of(process).ok().map(SessionUser)
    }
}

#[cfg(unix)]
fn is_allowed(user: UserId, own_user: UserId, listed: &[UserId]) -> bool {
    const ROOT: UserId = 0;
    user == ROOT || user == own_user || listed.contains(&user)
}

/// `place` is one of the few for connections that have not said `hello`.
async fn serve(stream: Stream, context: Arc<Context>, place: OwnedSemaphorePermit) {
    // Before anything is read. Nobody else gets a request to the daemon or keeps this place.
    let Some(user) = context.admits(&stream) else {
        drop(place);
        // Without a place among the strangers the connection closes here.
        if let Ok(_place) = context.strangers.try_acquire() {
            turn_away(&stream).await;
        }
        return;
    };
    let connection = Uuid::new_v4();
    let (lines, mut unsent) = mpsc::channel::<Vec<u8>>(MAX_UNREAD);
    let mut client = Client {
        reader: BufReader::new(&stream),
        lines,
        pending: JoinSet::new(),
        connection,
        user,
        context: &context,
    };
    const WRITE_LIMIT: Duration = Duration::from_secs(10);
    let write = async {
        let mut writer = &stream;
        while let Some(line) = unsent.recv().await {
            if !matches!(
                timeout(WRITE_LIMIT, writer.write_all(&line)).await,
                Ok(Ok(()))
            ) {
                return;
            }
        }
    };
    // Both sides end together. The writer first sends what is left, such as a last error.
    let read = async {
        client.converse(place).await;
        drop(client);
    };
    tokio::pin!(write);
    tokio::select! {
        () = &mut write => {}
        () = read => {
            let _ = timeout(FAREWELL_LIMIT, write).await;
        }
    }
    let _ = context
        .messages
        .send(Message::ConnectionClosed { connection });
}

/// Enough to answer a message whose request does not count or makes no sense.
#[derive(Deserialize)]
struct Numbered {
    id: u64,
}

/// Refuses the first request of a user who may not connect, whatever it is. A program that says
/// nothing in time gets the same answer with the ID 0, which no request has.
async fn turn_away(mut stream: &Stream) {
    warn!("refused a user who is not on the list");
    let first_line = async {
        let mut line = Vec::new();
        let mut reader = BufReader::new(stream.take(MAX_STRANGER_LINE));
        reader.read_until(b'\n', &mut line).await.ok()?;
        decode_line::<Numbered>(&line).ok()
    };
    let first = timeout(STRANGER_LIMIT, first_line).await.ok().flatten();
    let error = IpcError {
        code: ErrorCode::Forbidden,
        message: "This account is not authorized to control Ekorre. An administrator can \
                  authorize it with: ekorred authorize <user>"
            .to_owned(),
    };
    let refusal = ServerMessage::Response {
        id: first.map_or(0, |message| message.id),
        outcome: Outcome::Error(error),
    };
    if let Ok(line) = encode_line(&refusal) {
        let _ = timeout(FAREWELL_LIMIT, stream.write_all(&line)).await;
    }
}

struct Client<'a> {
    reader: BufReader<&'a Stream>,
    lines: mpsc::Sender<Vec<u8>>,
    pending: JoinSet<()>,
    connection: Uuid,
    user: SessionUser,
    context: &'a Context,
}

impl Client<'_> {
    /// Returns when the client leaves or breaks the protocol.
    async fn converse(&mut self, place: OwnedSemaphorePermit) {
        let Ok(Some(hello)) = timeout(HELLO_LIMIT, self.next()).await else {
            return;
        };
        let welcome = greet(&hello.request, self.context.installs_updates);
        let is_welcome = matches!(welcome, Outcome::Ok(_));
        self.lines.respond(hello.id, welcome).await;
        if !is_welcome {
            return;
        }
        drop(place);
        let _ = self.context.messages.send(Message::ClientConnected);
        let mut subscription = JoinSet::new();
        loop {
            let message = tokio::select! {
                message = self.next() => message,
                // The client fell behind.
                Some(_) = subscription.join_next() => return,
            };
            let Some(message) = message else {
                return;
            };
            if message.request != Request::Subscribe {
                self.ask(message).await;
                continue;
            }
            // Before the reply, so that nothing is lost in between.
            let events = self.context.events.subscribe();
            self.lines
                .respond(message.id, Outcome::Ok(Response::Done))
                .await;
            if subscription.is_empty() {
                subscription.spawn(forward(events, self.lines.clone()));
            }
        }
    }

    /// Passes a request to the daemon. The reply can come after the replies to later requests.
    async fn ask(&mut self, message: ClientMessage) {
        while self.pending.len() >= MAX_PENDING {
            self.pending.join_next().await;
        }
        let (reply, answer) = oneshot::channel();
        let _ = self.context.messages.send(Message::Request {
            connection: self.connection,
            user: self.user.clone(),
            request: message.request,
            reply,
        });
        let lines = self.lines.clone();
        self.pending.spawn(async move {
            // The client waits for every reply, so an error in the daemon must not swallow one.
            let outcome = answer.await.unwrap_or_else(|_| {
                Outcome::Error(IpcError {
                    code: ErrorCode::Internal,
                    message: "The Ekorre service could not answer.".to_owned(),
                })
            });
            lines.respond(message.id, outcome).await;
        });
    }

    /// The next message that makes sense. `None` when the connection is over.
    async fn next(&mut self) -> Option<ClientMessage> {
        loop {
            let mut line = Vec::new();
            let limit = MAX_MESSAGE_BYTES as u64;
            let mut limited = (&mut self.reader).take(limit);
            let read = limited.read_until(b'\n', &mut line).await;
            if read.is_err() || !line.ends_with(b"\n") {
                return None;
            }
            match decode_line::<ClientMessage>(&line) {
                Ok(message) => return Some(message),
                Err(error) => {
                    let Numbered { id } = decode_line(&line).ok()?;
                    let error = IpcError {
                        code: ErrorCode::InvalidRequest,
                        message: format!("The Ekorre service does not understand this: {error}."),
                    };
                    self.lines.respond(id, Outcome::Error(error)).await;
                }
            }
        }
    }
}

/// The answer to the first request.
fn greet(request: &Request, installs_updates: bool) -> Outcome {
    let refuse = |code, message: String| Outcome::Error(IpcError { code, message });
    match request {
        Request::Hello { protocol } if *protocol == PROTOCOL_VERSION => {
            Outcome::Ok(Response::Welcome {
                protocol: PROTOCOL_VERSION,
                daemon_version: env!("CARGO_PKG_VERSION").to_owned(),
                installs_updates,
            })
        }
        Request::Hello { protocol } => refuse(
            ErrorCode::ProtocolMismatch,
            format!(
                "Client protocol version {protocol} does not match the Ekorre service \
                 ({PROTOCOL_VERSION}). Reinstall Ekorre."
            ),
        ),
        _ => refuse(
            ErrorCode::InvalidRequest,
            "The first request must be `hello`.".to_owned(),
        ),
    }
}

/// Sends events until the client leaves or falls too far behind. It would then show an old state as
/// the current one, so it loses the connection and has to start over.
async fn forward(mut events: broadcast::Receiver<Event>, lines: mpsc::Sender<Vec<u8>>) {
    while let Ok(event) = events.recv().await {
        let Ok(line) = encode_line(&ServerMessage::Event { event }) else {
            continue;
        };
        if lines.try_send(line).is_err() {
            info!("a client does not read its events");
            return;
        }
    }
}

trait Respond {
    async fn respond(&self, id: u64, outcome: Outcome);
}

impl Respond for mpsc::Sender<Vec<u8>> {
    async fn respond(&self, id: u64, outcome: Outcome) {
        let line = encode_line(&ServerMessage::Response { id, outcome }).or_else(|error| {
            debug_assert!(matches!(error, FrameError::TooLong));
            let error = IpcError {
                code: ErrorCode::Internal,
                message: "The answer is too long to send.".to_owned(),
            };
            encode_line(&ServerMessage::Response {
                id,
                outcome: Outcome::Error(error),
            })
        });
        // Fails when the client is gone.
        if let Ok(line) = line {
            let _ = self.send(line).await;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use ekorre_core::ipc::{Client, ClientError};
    use tempfile::TempDir;
    use tokio::net::UnixStream;

    use super::*;
    use crate::state_dir::Access;

    /// A server that takes the user of this test for a stranger until its list names them. `None`
    /// for root, who may always connect.
    struct Gate {
        folder: TempDir,
        uid: UserId,
        inbox: mpsc::UnboundedReceiver<Message>,
        _server: Server,
    }

    impl Gate {
        fn open() -> Option<Self> {
            let folder = tempfile::tempdir().unwrap();
            let uid = folder.path().metadata().unwrap().uid();
            if uid == 0 {
                return None;
            }
            let address = IpcAddress::new(folder.path().join("ekorred.sock"));
            let listener = listen(&address, folder.path()).unwrap();
            let (messages, inbox) = mpsc::unbounded_channel();
            let context = Context {
                messages,
                events: broadcast::Sender::new(1),
                installs_updates: false,
                state_dir: folder.path().join("state"),
                own_user: uid + 1,
                strangers: Semaphore::new(MAX_STRANGERS),
            };
            Some(Self {
                folder,
                uid,
                inbox,
                _server: Server(tokio::spawn(accept_all(listener, Arc::new(context)))),
            })
        }

        async fn connect(&self) -> UnixStream {
            let path = self.folder.path().join("ekorred.sock");
            UnixStream::connect(path).await.unwrap()
        }

        /// What the real client makes of it.
        async fn say_hello(&self) -> Result<(), ClientError> {
            let address = IpcAddress::new(self.folder.path().join("ekorred.sock"));
            let connect = move || Client::connect(&address).map(drop);
            tokio::task::spawn_blocking(connect).await.unwrap()
        }
    }

    /// The ID and the code of a refusal, which must be the last thing that the daemon says.
    async fn refusal(mut stream: UnixStream) -> (u64, ErrorCode) {
        let mut answer = Vec::new();
        timeout(HELLO_LIMIT / 2, stream.read_to_end(&mut answer))
            .await
            .expect("the daemon keeps the connection of a stranger")
            .unwrap();
        match decode_line(&answer).unwrap() {
            ServerMessage::Response {
                id,
                outcome: Outcome::Error(error),
            } => (id, error.code),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_user_who_is_not_listed_gets_an_answer_to_the_first_request() {
        let Some(mut gate) = Gate::open() else { return };
        for (line, id) in [
            (r#"{"id":7,"request":{"type":"hello","protocol":1}}"#, 7),
            // Nothing about the request counts, not even whether this version knows it.
            (r#"{"id":8,"request":{"type":"disconnect"}}"#, 8),
            (r#"{"id":9,"request":{"type":"run_program"}}"#, 9),
            ("no json at all", 0),
        ] {
            let mut stranger = gate.connect().await;
            let line = format!("{line}\n");
            stranger.write_all(line.as_bytes()).await.unwrap();
            assert_eq!(refusal(stranger).await, (id, ErrorCode::Forbidden));
        }
        let refused = gate.say_hello().await;
        assert!(
            matches!(&refused, Err(ClientError::Refused(error)) if error.code == ErrorCode::Forbidden),
            "{refused:?}"
        );
        assert!(
            gate.inbox.try_recv().is_err(),
            "the daemon heard of the stranger"
        );
    }

    /// Also when they take every place that they have.
    #[tokio::test]
    async fn silent_strangers_are_sent_away_and_lock_nobody_out() {
        let Some(gate) = Gate::open() else { return };
        let mut silent = Vec::new();
        for _ in 0..MAX_SILENT + MAX_STRANGERS {
            silent.push(gate.connect().await);
        }
        // The last ones found no place, and their connection just ends.
        let mut last = silent.pop().unwrap();
        let read = timeout(STRANGER_LIMIT / 2, last.read_u8()).await;
        assert!(read.expect("one stranger too many waits").is_err());

        // The first ones are still there when the user of the machine comes.
        let users = vec![gate.uid];
        let state_dir = StateDir::open(&gate.folder.path().join("state")).unwrap();
        state_dir.save_access(&Access { users }).unwrap();
        gate.say_hello().await.unwrap();

        let first = silent.swap_remove(0);
        assert_eq!(refusal(first).await, (0, ErrorCode::Forbidden));
    }

    #[test]
    fn only_listed_users_get_in() {
        assert!(is_allowed(0, 990, &[]), "root");
        assert!(is_allowed(990, 990, &[]), "the user of the daemon");
        assert!(is_allowed(1000, 0, &[1000]));
        assert!(!is_allowed(1001, 0, &[1000]));
        assert!(!is_allowed(1000, 0, &[]));
    }
}
