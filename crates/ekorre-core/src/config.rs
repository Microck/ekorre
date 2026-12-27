//! The configuration file and its export. The daemon reads and writes its own files. Clients write
//! an export with [`write_private_file`].

use std::{
    collections::{BTreeMap, HashSet},
    fs::OpenOptions,
    io::{self, Write},
    path::Path,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    check_url::{CheckUrl, CheckUrlError},
    country::CountryCode,
    frame::{self, JsonError},
    import::is_host,
    ipc::MAX_MESSAGE_BYTES,
    template::{ProviderLine, ProviderTemplate, TemplateError, leaves_country_open},
    value::{Credentials, Scheme, Secret, SourceId, UpstreamProxy},
};

pub const CONFIG_VERSION: u32 = 1;

/// The most proxies and accounts in a configuration.
pub const MAX_SOURCES: usize = 1_000;
/// The most that the list of sources adds to each one in the configuration: its last probe, and the
/// country that the user set.
const VIEW_BYTES: usize = 860;
/// The most that a reply adds around the sources.
const ENVELOPE_BYTES: usize = 256;

/// Written to disk. Holds no secrets; those live in the secret store under the same `SourceId`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub version: u32,
    pub sources: Vec<ProxySource>,
    pub settings: Settings,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[expect(
    clippy::large_enum_variant,
    reason = "a user has tens of sources, not millions"
)]
pub enum ProxySource {
    Static(StaticProxy),
    Account(ProviderAccount),
}

/// One proxy with one exit.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StaticProxy {
    pub id: SourceId,
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    pub username: Option<String>,
    /// Set by the user. Wins over the observed country. If [`Self::asks_for_country`], it is only
    /// the one to offer first.
    pub country: Option<CountryCode>,
}

/// One login that reaches many countries.
///
/// serde does not promise that `deny_unknown_fields` works beside `flatten`, but it does while only
/// the outer type asks for it. Tests hold this type and `NewAccount` to that, because a password in
/// the wrong place must be refused.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderAccount {
    pub id: SourceId,
    #[serde(flatten)]
    pub spec: AccountSpec,
}

/// All of an account but its ID and password, so that clients can check one before it is saved.
///
/// The template is stored whole, so a later change to a preset cannot change a working account, and
/// an exported file stands alone.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountSpec {
    pub template: ProviderTemplate,
    pub scheme: Scheme,
    pub username: String,
    /// Fills `{port}`. Required when the template uses it.
    pub port: Option<u16>,
    pub countries: Vec<CountryCode>,
    pub session: SessionMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionMode {
    Sticky,
    Rotating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Tunnel,
    SystemProxy,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub mode: Mode,
    pub block_when_disconnected: bool,
    pub auto_connect: Option<CountryCode>,
    pub allow_lan: bool,
    /// Same country only. Never applies to a sticky account.
    pub failover: bool,
    pub monthly_cap_bytes: Option<u64>,
    pub exit_check_url: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: Mode::Tunnel,
            block_when_disconnected: false,
            auto_connect: None,
            allow_lan: true,
            failover: true,
            monthly_cap_bytes: None,
            exit_check_url: "https://www.cloudflare.com/cdn-cgi/trace".to_owned(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            sources: Vec::new(),
            settings: Settings::default(),
        }
    }
}

/// The export file is this value as JSON. `secrets` is absent unless the user asked for it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigExport {
    pub config: Config,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secrets: Option<BTreeMap<SourceId, Secret>>,
}

/// Names a source by the start of its ID, never by its host or login, so the text may be logged.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    #[error(
        "configuration version {found} is not supported; this version of Ekorre reads version {CONFIG_VERSION}"
    )]
    Version { found: u32 },
    #[error("the configuration is not valid at {0}")]
    Malformed(#[from] JsonError),
    #[error("there are {found} proxies and accounts, and Ekorre takes at most {MAX_SOURCES}")]
    TooManySources { found: usize },
    #[error("the names and logins of all proxies are too long together")]
    TooLong,
    #[error("two proxies have the ID {0}")]
    DuplicateSource(String),
    #[error("proxy {0} has a bad host or port")]
    BadEndpoint(String),
    #[error("proxy {0} has an invalid username")]
    BadUsername(String),
    #[error("account {id}: {error}")]
    BadAccount { id: String, error: TemplateError },
    #[error(transparent)]
    BadExitCheckUrl(#[from] CheckUrlError),
    #[error("a password belongs to {0}, which is not in the configuration")]
    OrphanSecret(String),
}

impl Config {
    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        let Versioned { version } = parse(text)?;
        check_version(version)?;
        let config: Self = parse(text)?;
        config.validate()?;
        Ok(config)
    }

    pub fn to_json(&self) -> String {
        to_json(self)
    }

    /// Checks what the types cannot. Call it on every configuration that comes from outside.
    pub fn validate(&self) -> Result<(), ConfigError> {
        check_version(self.version)?;
        self.check_size()?;
        let mut ids = HashSet::new();
        for source in &self.sources {
            let id = source.id();
            if !ids.insert(id) {
                return Err(ConfigError::DuplicateSource(id.short()));
            }
            match source {
                ProxySource::Static(proxy) if !is_host(&proxy.host) || proxy.port == 0 => {
                    return Err(ConfigError::BadEndpoint(id.short()));
                }
                ProxySource::Static(proxy)
                    if proxy
                        .username
                        .as_deref()
                        .is_some_and(|u| u.contains(|c: char| c.is_ascii_control())) =>
                {
                    return Err(ConfigError::BadUsername(id.short()));
                }
                ProxySource::Static(_) => {}
                ProxySource::Account(account) => {
                    account
                        .spec
                        .validate()
                        .map_err(|error| ConfigError::BadAccount {
                            id: id.short(),
                            error,
                        })?
                }
            }
        }
        self.settings.validate()
    }

    /// Whether clients can read all of it. The daemon sends each list as one message, and a list
    /// that is too long would lock the user out of their own proxies. So the daemon asks this
    /// before it saves anything. A number alone does not settle it, because logins can be long.
    pub fn check_size(&self) -> Result<(), ConfigError> {
        const PROBE_BYTES: usize = 780;
        let found = self.sources.len();
        if found > MAX_SOURCES {
            return Err(ConfigError::TooManySources { found });
        }
        let views: Vec<_> = self
            .sources
            .iter()
            .map(|source| source.view(None))
            .collect();
        let config_bound = frame::encode(self).len() + found * VIEW_BYTES + ENVELOPE_BYTES;
        let sources_bound = frame::encode(&views).len() + found * PROBE_BYTES + ENVELOPE_BYTES;
        if config_bound.max(sources_bound) > MAX_MESSAGE_BYTES {
            return Err(ConfigError::TooLong);
        }
        Ok(())
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), ConfigError> {
        CheckUrl::parse(&self.exit_check_url)?;
        Ok(())
    }

    /// Whether `block_when_disconnected` has any effect. System-proxy mode has no firewall, so
    /// nothing can block there.
    pub fn can_block_while_idle(&self) -> bool {
        self.mode == Mode::Tunnel
    }
}

impl ConfigExport {
    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        #[derive(Deserialize)]
        struct Document {
            config: Versioned,
        }
        let document: Document = parse(text)?;
        check_version(document.config.version)?;
        let export: Self = parse(text)?;
        export.validate()?;
        Ok(export)
    }

    pub fn to_json(&self) -> String {
        to_json(self)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        self.config.validate()?;
        if frame::encode(self).len() + ENVELOPE_BYTES > MAX_MESSAGE_BYTES {
            return Err(ConfigError::TooLong);
        }
        let known: HashSet<SourceId> = self.config.sources.iter().map(ProxySource::id).collect();
        match self
            .secrets
            .iter()
            .flatten()
            .find(|(id, _)| !known.contains(id))
        {
            Some((id, _)) => Err(ConfigError::OrphanSecret(id.short())),
            None => Ok(()),
        }
    }
}

/// Read before the whole value. Another version may have other fields, and "unknown field" would
/// not tell the user what is wrong.
#[derive(Deserialize)]
struct Versioned {
    version: u32,
}

fn check_version(found: u32) -> Result<(), ConfigError> {
    if found == CONFIG_VERSION {
        Ok(())
    } else {
        Err(ConfigError::Version { found })
    }
}

fn parse<T: DeserializeOwned>(text: &str) -> Result<T, JsonError> {
    serde_json::from_str(text).map_err(JsonError::from)
}

fn to_json(value: &impl Serialize) -> String {
    serde_json::to_string_pretty(value).expect("configuration types always serialize")
}

impl ProxySource {
    pub fn id(&self) -> SourceId {
        match self {
            Self::Static(proxy) => proxy.id,
            Self::Account(account) => account.id,
        }
    }
}

impl StaticProxy {
    fn line(&self) -> Option<ProviderLine<'_>> {
        ProviderLine::read(self.scheme, &self.host, self.port, self.username.as_deref())
    }

    /// Whether [`Self::resolve`] can ask the provider for any country.
    pub fn asks_for_country(&self) -> bool {
        self.line().is_some()
    }

    /// The country that the user set, or else the one in a login that Ekorre understands.
    pub fn own_country(&self) -> Option<CountryCode> {
        self.country
            .or_else(|| self.line().and_then(|line| line.country))
    }

    /// Whether the provider picks the country, whatever the user set.
    pub fn leaves_country_open(&self) -> bool {
        leaves_country_open(
            self.scheme,
            &self.host,
            self.port,
            self.username.as_deref(),
            None,
        )
    }

    /// The form that `ekorre-net` dials. `password` comes from the secret store. The login asks for
    /// `country` where the provider is known to take that. Without a country, or for any other
    /// login, it is what the user pasted.
    pub fn resolve(
        &self,
        password: Option<&Secret>,
        country: Option<CountryCode>,
    ) -> UpstreamProxy {
        let asking = country.and_then(|country| Some(self.line()?.username_for(country)));
        let username = asking.or_else(|| self.username.clone());
        let password = password.cloned().unwrap_or_else(|| Secret::new(""));
        UpstreamProxy {
            scheme: self.scheme,
            host: self.host.clone(),
            port: self.port,
            credentials: Credentials::unless_empty(username.unwrap_or_default(), password),
        }
    }
}

/// Writes a file that only its owner may read, because an export names hosts and logins and may
/// hold passwords. Without `replace`, a file that is already there stays as it is and the error is
/// `AlreadyExists`. On Windows the access list of the folder applies instead of a file mode.
pub fn write_private_file(path: &Path, text: &str, replace: bool) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true);
    if replace {
        options.create(true).truncate(true);
    } else {
        options.create_new(true);
    }
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    // `mode` applies only to a new file. This comes before the text, so nobody else can open it.
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    file.write_all(text.as_bytes())
}
