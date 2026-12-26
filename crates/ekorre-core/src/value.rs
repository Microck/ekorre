use std::{
    fmt,
    hash::{Hash, Hasher},
    time::{SystemTime, UNIX_EPOCH},
};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{import::format_endpoint, template::ProviderLine};

/// What a login in a URI may hold as it is: the unreserved characters of RFC 3986.
const ENCODED_IN_LOGIN: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SourceId(pub Uuid);

impl SourceId {
    pub fn random() -> Self {
        Self(Uuid::new_v4())
    }

    /// The first eight characters. Logs name a source this way and in no other.
    pub fn short(self) -> String {
        let mut id = self.0.simple().to_string();
        id.truncate(8);
        id
    }
}

/// Milliseconds since the Unix epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct UnixMillis(pub u64);

/// A clock set before 1970 reads as 0.
impl From<SystemTime> for UnixMillis {
    fn from(time: SystemTime) -> Self {
        let elapsed = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        Self(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
    }
}

/// Wiped on drop. `Debug` prints `***`. There is no `Display`; call `expose()`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(Zeroizing::new(text.into()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

/// `Zeroizing` has none of its own. It lets a set find the proxies that are already known.
impl Hash for Secret {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.expose().hash(state);
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("***")
    }
}

/// `Https` means TLS to the proxy itself. `Socks4` sends names as SOCKS4a.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    Http,
    Https,
    Socks4,
    Socks5,
}

impl Scheme {
    /// The name on the wire, in a URI and on the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Https => "https",
            Self::Socks4 => "socks4",
            Self::Socks5 => "socks5",
        }
    }
}

impl fmt::Display for Scheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A login. An empty password means that the user gave none.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Credentials {
    pub username: String,
    pub password: Secret,
}

impl Credentials {
    /// `None` when both parts are empty, because then there is no login to send.
    pub(crate) fn unless_empty(username: String, password: Secret) -> Option<Self> {
        (!username.is_empty() || !password.expose().is_empty())
            .then_some(Self { username, password })
    }
}

/// Provider usernames carry account names and session tokens, so both fields stay hidden.
impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials(***)")
    }
}

/// The resolved form that `ekorre-net` dials. An IPv6 `host` has no brackets.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct UpstreamProxy {
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    pub credentials: Option<Credentials>,
}

impl UpstreamProxy {
    /// Whether Ekorre can ask the provider for any country through this proxy.
    pub fn asks_for_country(&self) -> bool {
        let username = self
            .credentials
            .as_ref()
            .map(|login| login.username.as_str());
        ProviderLine::read(self.scheme, &self.host, self.port, username).is_some()
    }

    /// `scheme://user:pass@host:port`, which [`parse_list`](crate::parse_list) reads in one way
    /// only. It holds the password in plain text, so never log it.
    pub fn to_uri(&self) -> String {
        let endpoint = format_endpoint(&self.host, self.port);
        let Some(Credentials { username, password }) = &self.credentials else {
            return format!("{}://{endpoint}", self.scheme);
        };
        let username = utf8_percent_encode(username, ENCODED_IN_LOGIN);
        let password = match password.expose() {
            "" => String::new(),
            password => format!(":{}", utf8_percent_encode(password, ENCODED_IN_LOGIN)),
        };
        format!("{}://{username}{password}@{endpoint}", self.scheme)
    }
}

impl fmt::Debug for UpstreamProxy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpstreamProxy")
            .field("scheme", &self.scheme)
            .field("host", &format_args!("***"))
            .field("port", &self.port)
            .field("credentials", &self.credentials)
            .finish()
    }
}

/// Core writes its messages in lower case without a full stop, so that they fit inside others.
/// This makes one stand alone.
pub fn sentence(message: &str) -> String {
    let mut letters = message.trim().chars();
    let Some(first) = letters.next() else {
        return String::new();
    };
    let mut text: String = first.to_uppercase().chain(letters).collect();
    if !text.ends_with(['.', '!', '?']) {
        text.push('.');
    }
    text
}
