//! The typed protocol between the daemon and its clients: one line of JSON for each message.

use std::{
    env,
    io::{BufRead, Read},
    net::IpAddr,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use uuid::Uuid;

use crate::{
    config::{AccountSpec, ConfigExport, Settings},
    country::CountryCode,
    frame::{self, FrameError, JsonError},
    import::ImportRow,
    inventory::{CountryEntry, SourceView},
    machine::{Protection, TunnelState, protection},
    observe::ProbeReport,
    template::ProviderTemplate,
    usage::Usage,
    value::{Scheme, Secret, SourceId},
};

mod client;
pub use client::{Client, ClientError, Events};

pub const PROTOCOL_VERSION: u32 = 1;

/// The longest line, with its newline.
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientMessage {
    pub id: u64,
    pub request: Request,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ServerMessage {
    Response { id: u64, outcome: Outcome },
    Event { event: Event },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok(Response),
    Error(IpcError),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", from = "WireRequest")]
#[expect(
    clippy::large_enum_variant,
    reason = "requests are handled one at a time"
)]
pub enum Request {
    Hello {
        protocol: u32,
    },
    Subscribe,
    GetStatus,
    Connect {
        country: CountryCode,
    },
    Disconnect,
    /// Allows direct DNS and web traffic for 1 to 10 minutes, then reconnects.
    SignInToNetwork {
        minutes: u8,
    },
    ListCountries,
    ListSources,
    ListTemplates,
    /// With `dry_run` nothing is saved. Otherwise every `parsed` row is saved.
    Import {
        text: Secret,
        default_scheme: Scheme,
        country: Option<CountryCode>,
        dry_run: bool,
    },
    AddAccount {
        account: NewAccount,
    },
    RemoveSource {
        source: SourceId,
    },
    SetCountry {
        source: SourceId,
        country: Option<CountryCode>,
    },
    Probe {
        source: SourceId,
        country: Option<CountryCode>,
    },
    GetUsage,
    GetSettings,
    SetSettings {
        settings: Settings,
    },
    ExportConfig {
        include_secrets: bool,
    },
    /// Replaces the whole configuration.
    ImportConfig {
        document: ConfigExport,
    },
    /// The lease ends with `CloseLease` or when this connection closes.
    OpenLease {
        country: CountryCode,
    },
    CloseLease {
        lease: Uuid,
    },
    /// Asks GitHub for the newest release: through the proxy of the tunnel while connected, and
    /// directly while disconnected. Refused while Ekorre blocks traffic.
    CheckForUpdate,
    /// Fetches and checks the newest release, the same way.
    PrepareUpdate,
    /// Starts to install the version that `PrepareUpdate` got for this client. When it works, the
    /// daemon stops and a newer one takes its place. Otherwise `UpdateFailed` follows.
    InstallUpdate {
        version: String,
    },
    ChangeSession {
        source: SourceId,
        country: CountryCode,
        mode: crate::SessionMode,
        minutes: Option<u16>,
    },
}

/// Mirror of [`Request`] whose empty variants carry `{}` so serde honours `deny_unknown_fields`
/// (serde ignores `deny_unknown_fields` on unit enum variants).
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[expect(
    clippy::large_enum_variant,
    reason = "mirrors Request for strict deserialization"
)]
enum WireRequest {
    Hello {
        protocol: u32,
    },
    Subscribe {},
    GetStatus {},
    Connect {
        country: CountryCode,
    },
    Disconnect {},
    SignInToNetwork {
        minutes: u8,
    },
    ListCountries {},
    ListSources {},
    ListTemplates {},
    Import {
        text: Secret,
        default_scheme: Scheme,
        country: Option<CountryCode>,
        dry_run: bool,
    },
    AddAccount {
        account: NewAccount,
    },
    RemoveSource {
        source: SourceId,
    },
    SetCountry {
        source: SourceId,
        country: Option<CountryCode>,
    },
    Probe {
        source: SourceId,
        country: Option<CountryCode>,
    },
    GetUsage {},
    GetSettings {},
    SetSettings {
        settings: Settings,
    },
    ExportConfig {
        include_secrets: bool,
    },
    ImportConfig {
        document: ConfigExport,
    },
    OpenLease {
        country: CountryCode,
    },
    CloseLease {
        lease: Uuid,
    },
    CheckForUpdate {},
    PrepareUpdate {},
    InstallUpdate {
        version: String,
    },
    ChangeSession {
        source: SourceId,
        country: CountryCode,
        mode: crate::SessionMode,
        minutes: Option<u16>,
    },
}

impl From<WireRequest> for Request {
    fn from(wire: WireRequest) -> Self {
        match wire {
            WireRequest::Hello { protocol } => Self::Hello { protocol },
            WireRequest::Subscribe {} => Self::Subscribe,
            WireRequest::GetStatus {} => Self::GetStatus,
            WireRequest::Connect { country } => Self::Connect { country },
            WireRequest::Disconnect {} => Self::Disconnect,
            WireRequest::SignInToNetwork { minutes } => Self::SignInToNetwork { minutes },
            WireRequest::ListCountries {} => Self::ListCountries,
            WireRequest::ListSources {} => Self::ListSources,
            WireRequest::ListTemplates {} => Self::ListTemplates,
            WireRequest::Import {
                text,
                default_scheme,
                country,
                dry_run,
            } => Self::Import {
                text,
                default_scheme,
                country,
                dry_run,
            },
            WireRequest::AddAccount { account } => Self::AddAccount { account },
            WireRequest::RemoveSource { source } => Self::RemoveSource { source },
            WireRequest::SetCountry { source, country } => Self::SetCountry { source, country },
            WireRequest::Probe { source, country } => Self::Probe { source, country },
            WireRequest::GetUsage {} => Self::GetUsage,
            WireRequest::GetSettings {} => Self::GetSettings,
            WireRequest::SetSettings { settings } => Self::SetSettings { settings },
            WireRequest::ExportConfig { include_secrets } => Self::ExportConfig { include_secrets },
            WireRequest::ImportConfig { document } => Self::ImportConfig { document },
            WireRequest::OpenLease { country } => Self::OpenLease { country },
            WireRequest::CloseLease { lease } => Self::CloseLease { lease },
            WireRequest::CheckForUpdate {} => Self::CheckForUpdate,
            WireRequest::PrepareUpdate {} => Self::PrepareUpdate,
            WireRequest::InstallUpdate { version } => Self::InstallUpdate { version },
            WireRequest::ChangeSession {
                source,
                country,
                mode,
                minutes,
            } => Self::ChangeSession {
                source,
                country,
                mode,
                minutes,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Welcome {
        protocol: u32,
        daemon_version: String,
        /// Whether `PrepareUpdate` and `InstallUpdate` work for this copy of Ekorre.
        #[serde(default)]
        installs_updates: bool,
    },
    Done,
    Status {
        status: Status,
    },
    Countries {
        countries: Vec<CountryEntry>,
    },
    Sources {
        sources: Vec<SourceView>,
    },
    Templates {
        templates: Vec<ProviderTemplate>,
    },
    ImportReport {
        rows: Vec<ImportRow>,
    },
    SourceAdded {
        source: SourceId,
    },
    ProbeReport {
        report: ProbeReport,
    },
    Usage {
        usage: Usage,
    },
    Settings {
        settings: Settings,
    },
    Config {
        document: ConfigExport,
    },
    Lease {
        lease: Lease,
    },
    /// Three numbers, such as "0.1.2". It can be the version that is installed.
    LatestRelease {
        version: String,
    },
    UpdateReady {
        version: String,
        /// The new desktop app, which the client puts in place before `InstallUpdate`. Only macOS
        /// has one: there the app belongs to the user, and elsewhere to the installer.
        app: Option<PathBuf>,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    StatusChanged {
        status: Status,
    },
    UsageChanged {
        usage: Usage,
    },
    InventoryChanged,
    SettingsChanged {
        settings: Settings,
    },
    /// At most once per port in each connection.
    PortRefused {
        port: u16,
    },
    /// Another VPN is active, for example "Tailscale".
    VpnConflict {
        name: String,
    },
    /// The daemon closed this lease and its port, for example because its proxy was removed or got
    /// another country. Every subscriber hears it, so a client ignores a lease that is not its own.
    LeaseEnded {
        lease: Uuid,
    },
    /// The installer of an update ended, and this daemon still runs. `reason` is a whole sentence.
    UpdateFailed {
        reason: String,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub state: TunnelState,
    pub protection: Protection,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<crate::IpSession>,
}

impl Status {
    /// The only way the daemon makes a status, so `protection` always follows from `state`.
    pub fn new(state: TunnelState) -> Self {
        Self {
            protection: protection(&state),
            session: None,
            state,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewAccount {
    #[serde(flatten)]
    pub spec: AccountSpec,
    /// Empty when the template uses none.
    pub password: Secret,
}

/// One loopback port. It speaks SOCKS5 and HTTP and always requires this login.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Lease {
    pub id: Uuid,
    pub country: CountryCode,
    pub host: IpAddr,
    pub port: u16,
    pub username: String,
    pub password: Secret,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[error("{message}")]
pub struct IpcError {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Forbidden,
    ProtocolMismatch,
    InvalidRequest,
    NotFound,
    NoProxyForCountry,
    InvalidTemplate,
    InvalidConfig,
    SecretStoreFailed,
    Internal,
}

/// Where the daemon listens: a socket path, or a pipe path on Windows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IpcAddress(PathBuf);

impl IpcAddress {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    /// The address of the installed daemon. In debug builds `EKORRE_SOCKET` overrides it. A release
    /// build must not follow a variable that another program may have set.
    pub fn system() -> Self {
        let default = if cfg!(windows) {
            r"\\.\pipe\dev.micr.ekorre"
        } else if cfg!(target_os = "macos") {
            "/var/run/ekorre/ekorred.sock"
        } else {
            "/run/ekorre/ekorred.sock"
        };
        let chosen = if cfg!(debug_assertions) {
            env::var_os("EKORRE_SOCKET")
        } else {
            None
        };
        Self(chosen.map_or_else(|| default.into(), PathBuf::from))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

/// One message with its newline. The daemon uses this and [`decode_line`] on its async streams.
pub fn encode_line(message: &impl Serialize) -> Result<Vec<u8>, FrameError> {
    // JSON escapes newlines inside strings, so the only one is the one added here.
    let mut line = frame::encode(message);
    line.push(b'\n');
    if line.len() > MAX_MESSAGE_BYTES {
        Err(FrameError::TooLong)
    } else {
        Ok(line)
    }
}

/// Reads one line, with or without its newline.
pub fn decode_line<T: DeserializeOwned>(line: &[u8]) -> Result<T, FrameError> {
    if line.len() > MAX_MESSAGE_BYTES {
        return Err(FrameError::TooLong);
    }
    Ok(serde_json::from_slice(line).map_err(JsonError::from)?)
}

/// Waits for the next message. `None` when the other side closed the connection between messages.
pub fn read_line<T: DeserializeOwned>(reader: &mut impl BufRead) -> Result<Option<T>, FrameError> {
    let mut line = Vec::new();
    reader
        .take(MAX_MESSAGE_BYTES as u64)
        .read_until(b'\n', &mut line)?;
    if line.is_empty() {
        Ok(None)
    } else if line.ends_with(b"\n") {
        decode_line(&line).map(Some)
    } else if line.len() == MAX_MESSAGE_BYTES {
        Err(FrameError::TooLong)
    } else {
        Err(FrameError::Truncated)
    }
}
