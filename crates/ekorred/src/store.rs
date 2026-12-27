//! What the user set up: the configuration, its passwords and what probes found out about it.

use std::{
    collections::{HashMap, HashSet},
    io,
};

use ekorre_core::{
    CheckUrl, Config, ConfigError, ConfigExport, CountryCode, CountryEntry, ErrorReason,
    ImportError, ImportOutcome, ImportRow, MAX_SOURCES, ParsedOutcome, ProbeReport,
    ProviderAccount, ProxySource, Scheme, Secret, SessionToken, Settings, SourceId, SourceView,
    StaticProxy, UpstreamProxy, group_by_country,
    ipc::{ErrorCode, IpcError, NewAccount},
    parse_list, sentence,
};
use tracing::warn;

use crate::{
    secrets::{SecretStore, Secrets},
    state_dir::StateDir,
};

/// Exists only when the configuration and the passwords could be read. So nobody can take damaged
/// files for an empty configuration, and nothing gets saved over them.
pub struct Store {
    config: Config,
    secrets: SecretStore,
    probes: HashMap<SourceId, ProbeReport>,
    state_dir: StateDir,
}

impl Store {
    pub fn open(state_dir: &StateDir) -> Result<Self, ErrorReason> {
        let config = state_dir
            .config()
            .map_err(|error| ErrorReason::ConfigUnreadable {
                detail: error.to_string(),
            })?;
        let secrets = SecretStore::open(state_dir.path()).map_err(|error| {
            ErrorReason::SecretStoreFailed {
                detail: error.kind().to_string(),
            }
        })?;
        Ok(Self {
            config,
            secrets,
            probes: state_dir.probes(),
            state_dir: state_dir.clone(),
        })
    }

    pub fn settings(&self) -> &Settings {
        &self.config.settings
    }

    pub fn exit_check(&self) -> CheckUrl {
        let url = &self.config.settings.exit_check_url;
        CheckUrl::parse(url).expect("a configuration is checked before it is used")
    }

    pub fn sources(&self) -> &[ProxySource] {
        &self.config.sources
    }

    pub fn source(&self, id: SourceId) -> Option<&ProxySource> {
        self.sources().iter().find(|source| source.id() == id)
    }

    pub fn probes(&self) -> &HashMap<SourceId, ProbeReport> {
        &self.probes
    }

    /// Whether a source leads to `country` now. False for one that is gone.
    pub fn serves(&self, id: SourceId, country: CountryCode) -> bool {
        self.source(id)
            .is_some_and(|source| source.serves(country, self.probes.get(&id)))
    }

    /// The countries that a source is listed under. Empty for one that is gone or still unknown.
    pub fn countries_of(&self, id: SourceId) -> Vec<CountryCode> {
        self.source(id)
            .map(|source| source.countries(self.probes.get(&id)))
            .unwrap_or_default()
    }

    pub fn views(&self) -> Vec<SourceView> {
        self.sources()
            .iter()
            .map(|source| source.view(self.probes.get(&source.id()).cloned()))
            .collect()
    }

    pub fn countries(&self) -> Vec<CountryEntry> {
        group_by_country(self.sources(), |id| self.probes.get(&id))
    }

    fn secret(&self, id: SourceId) -> Result<Option<Secret>, IpcError> {
        self.secrets.get(id).map_err(|error| IpcError {
            code: ErrorCode::SecretStoreFailed,
            message: format!("The password could not be read: {}.", error.kind()),
        })
    }

    /// The form that the connector dials.
    pub fn resolve(
        &self,
        source: &ProxySource,
        country: CountryCode,
        token: &SessionToken,
    ) -> Result<UpstreamProxy, IpcError> {
        let secret = self.secret(source.id())?;
        match source {
            ProxySource::Static(proxy) => Ok(proxy.resolve(secret.as_ref(), Some(country))),
            ProxySource::Account(account) => {
                let password = secret.unwrap_or_else(|| Secret::new(""));
                account
                    .spec
                    .resolve(country, token, &password)
                    .map_err(|error| IpcError {
                        code: ErrorCode::InvalidTemplate,
                        message: sentence(&error.to_string()),
                    })
            }
        }
    }

    /// Reports on every line, and saves the good ones unless this is a `dry_run`.
    pub fn import(
        &mut self,
        text: &Secret,
        default_scheme: Scheme,
        country: Option<CountryCode>,
        dry_run: bool,
    ) -> Result<Vec<ImportRow>, IpcError> {
        let list = parse_list(text.expose(), default_scheme);
        // The report has a row for each line, and it must fit into one message as well.
        if list.len() > MAX_SOURCES {
            return Err(invalid_config(ConfigError::TooManySources {
                found: list.len(),
            }));
        }
        let mut known = self.static_proxies()?;
        let mut rows = Vec::new();
        let (mut config, mut secrets) = (self.config.clone(), Secrets::new());
        for parsed in list {
            let mut row = ImportRow::from(&parsed);
            if let ParsedOutcome::Parsed(proxy) = parsed.outcome {
                if known.contains(&proxy) {
                    let reason = ImportError::Duplicate;
                    row.outcome = ImportOutcome::Invalid { reason };
                } else {
                    known.insert(proxy.clone());
                    let id = SourceId::random();
                    let (username, password) = proxy
                        .credentials
                        .map(|login| (login.username, login.password))
                        .unzip();
                    secrets.extend(password.map(|password| (id, password)));
                    config.sources.push(ProxySource::Static(StaticProxy {
                        id,
                        scheme: proxy.scheme,
                        host: proxy.host,
                        port: proxy.port,
                        username,
                        country,
                    }));
                }
            }
            rows.push(row);
        }
        // A preview must not promise what the import then refuses.
        config.check_size().map_err(invalid_config)?;
        if !dry_run && config != self.config {
            self.save(config, secrets)?;
        }
        Ok(rows)
    }

    /// The single proxies with their passwords, to find the ones that a list repeats.
    fn static_proxies(&self) -> Result<HashSet<UpstreamProxy>, IpcError> {
        self.sources()
            .iter()
            .filter_map(|source| match source {
                ProxySource::Static(proxy) => Some(proxy),
                ProxySource::Account(_) => None,
            })
            .map(|proxy| Ok(proxy.resolve(self.secret(proxy.id)?.as_ref(), None)))
            .collect()
    }

    pub fn add_account(&mut self, account: NewAccount) -> Result<SourceId, IpcError> {
        let NewAccount { spec, password } = account;
        spec.validate().map_err(|error| IpcError {
            code: ErrorCode::InvalidTemplate,
            message: sentence(&error.to_string()),
        })?;
        let id = SourceId::random();
        let mut config = self.config.clone();
        let account = ProviderAccount { id, spec };
        config.sources.push(ProxySource::Account(account));
        self.save(config, Secrets::from([(id, password)]))?;
        Ok(id)
    }

    pub fn remove(&mut self, id: SourceId) -> Result<(), IpcError> {
        if self.source(id).is_none() {
            return Err(no_source());
        }
        let mut config = self.config.clone();
        config.sources.retain(|known| known.id() != id);
        self.save(config, Secrets::new())?;
        self.forget(&[id]);
        Ok(())
    }

    /// Deletes what the state directory holds about proxies that are gone. A failure is not the
    /// user's problem, because nothing refers to the rest any more.
    fn forget(&mut self, removed: &[SourceId]) {
        if let Err(error) = self.secrets.delete(removed) {
            warn!(kind = %error.kind(), "could not delete a password");
        }
        self.probes.retain(|source, _| !removed.contains(source));
        self.save_probes();
    }

    pub fn set_country(
        &mut self,
        id: SourceId,
        country: Option<CountryCode>,
    ) -> Result<(), IpcError> {
        let mut config = self.config.clone();
        match config.sources.iter_mut().find(|known| known.id() == id) {
            Some(ProxySource::Static(proxy)) => proxy.country = country,
            Some(ProxySource::Account(_)) => {
                return Err(invalid(
                    "An account serves the countries that it was added with.",
                ));
            }
            None => return Err(no_source()),
        }
        self.save(config, Secrets::new())
    }

    pub fn set_settings(&mut self, settings: Settings) -> Result<(), IpcError> {
        settings.validate().map_err(invalid_config)?;
        let config = Config {
            settings,
            ..self.config.clone()
        };
        self.save(config, Secrets::new())
    }

    pub fn record_probe(&mut self, mut report: ProbeReport) {
        if self.source(report.source).is_none() {
            return;
        }
        // A transient exit-check failure must not wipe a previously observed exit country.
        if report.exit.is_none()
            && let Some(previous) = self.probes.get(&report.source)
            && previous.country == report.country
        {
            report.exit = previous.exit.clone();
        }
        self.probes.insert(report.source, report);
        self.save_probes();
    }

    fn save_probes(&self) {
        if let Err(error) = self.state_dir.save_probes(&self.probes) {
            warn!(kind = %error.kind(), "could not save the probes");
        }
    }

    pub fn export(&self, include_secrets: bool) -> Result<ConfigExport, IpcError> {
        let mut secrets = include_secrets.then(Secrets::new);
        if let Some(secrets) = &mut secrets {
            for source in self.sources() {
                let id = source.id();
                secrets.extend(self.secret(id)?.map(|secret| (id, secret)));
            }
        }
        Ok(ConfigExport {
            config: self.config.clone(),
            secrets,
        })
    }

    /// Replaces the whole configuration. When `document.secrets` is `None`, surviving sources keep
    /// their stored passwords; when `Some(secrets)`, omitted sources have their stored secrets
    /// removed. Stale probe reports are cleared for removed sources and sources whose endpoint or
    /// credentials changed.
    pub fn replace(&mut self, document: ConfigExport) -> Result<(), IpcError> {
        document.validate().map_err(invalid_config)?;
        let previous: HashMap<SourceId, ProxySource> = self
            .sources()
            .iter()
            .map(|source| (source.id(), source.clone()))
            .collect();
        let explicit_secrets: Option<HashSet<SourceId>> = document
            .secrets
            .as_ref()
            .map(|map| map.keys().copied().collect());
        let new_secrets = document.secrets.unwrap_or_default();
        self.save(document.config, new_secrets)?;

        let mut stale_secrets = Vec::new();
        let mut stale_probes = Vec::new();
        for (id, old) in &previous {
            match self.source(*id) {
                None => {
                    stale_secrets.push(*id);
                    stale_probes.push(*id);
                }
                Some(current) => {
                    if let Some(explicit) = &explicit_secrets
                        && !explicit.contains(id)
                    {
                        stale_secrets.push(*id);
                        stale_probes.push(*id);
                    } else if endpoint_changed(old, current) {
                        stale_probes.push(*id);
                    }
                }
            }
        }
        if !stale_secrets.is_empty()
            && let Err(error) = self.secrets.delete(&stale_secrets)
        {
            warn!(kind = %error.kind(), "could not delete a password");
        }
        if !stale_probes.is_empty() {
            self.probes
                .retain(|source, _| !stale_probes.contains(source));
            self.save_probes();
        }
        Ok(())
    }

    /// Refuses what clients could not read again. Saves the passwords first, and rolls them back
    /// if writing `config.json` fails so the secret store and configuration stay consistent.
    fn save(&mut self, config: Config, secrets: Secrets) -> Result<(), IpcError> {
        let store_failed = |error: io::Error| IpcError {
            code: ErrorCode::SecretStoreFailed,
            message: format!("The password could not be saved: {}.", error.kind()),
        };
        config.check_size().map_err(invalid_config)?;
        let mut restore = Secrets::new();
        let mut inserted = Vec::new();
        if !secrets.is_empty() {
            for &id in secrets.keys() {
                match self.secrets.get(id).map_err(store_failed)? {
                    Some(previous) => {
                        restore.insert(id, previous);
                    }
                    None => inserted.push(id),
                }
            }
            self.secrets.put(secrets).map_err(store_failed)?;
        }
        if let Err(error) = self.state_dir.save_config(&config) {
            if !restore.is_empty() {
                let _ = self.secrets.put(restore);
            }
            if !inserted.is_empty() {
                let _ = self.secrets.delete(&inserted);
            }
            let kind = error.kind();
            return Err(internal(&format!(
                "The configuration could not be saved: {kind}."
            )));
        }
        self.config = config;
        Ok(())
    }
}

fn endpoint_changed(old: &ProxySource, current: &ProxySource) -> bool {
    match (old, current) {
        (ProxySource::Static(a), ProxySource::Static(b)) => {
            a.scheme != b.scheme || a.host != b.host || a.port != b.port || a.username != b.username
        }
        (ProxySource::Account(a), ProxySource::Account(b)) => a.spec != b.spec,
        _ => true,
    }
}

/// The answer to every request that needs a [`Store`] when there is none.
pub fn unreadable(reason: &ErrorReason) -> IpcError {
    IpcError {
        code: match reason {
            ErrorReason::SecretStoreFailed { .. } => ErrorCode::SecretStoreFailed,
            _ => ErrorCode::InvalidConfig,
        },
        message: sentence(&reason.to_string()),
    }
}

pub fn invalid(message: &str) -> IpcError {
    IpcError {
        code: ErrorCode::InvalidRequest,
        message: message.to_owned(),
    }
}

pub fn failed(message: &str) -> IpcError {
    IpcError {
        code: ErrorCode::Internal,
        message: message.to_owned(),
    }
}

fn invalid_config(error: ConfigError) -> IpcError {
    IpcError {
        code: ErrorCode::InvalidConfig,
        message: sentence(&error.to_string()),
    }
}

pub fn not_found(message: &str) -> IpcError {
    IpcError {
        code: ErrorCode::NotFound,
        message: message.to_owned(),
    }
}

pub fn no_source() -> IpcError {
    not_found("This proxy does not exist.")
}

pub fn internal(message: &str) -> IpcError {
    IpcError {
        code: ErrorCode::Internal,
        message: message.to_owned(),
    }
}

pub fn no_proxy(country: CountryCode) -> IpcError {
    IpcError {
        code: ErrorCode::NoProxyForCountry,
        message: format!("No proxy is set up for {}.", country.name()),
    }
}
