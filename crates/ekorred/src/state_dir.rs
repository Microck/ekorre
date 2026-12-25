//! The files of the daemon. Each is replaced in one step, so a crash leaves the old one whole.

use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

use ekorre_core::{
    Config, ConfigError, CountryCode, JsonError, MonthlyUsage, ProbeReport, SourceId,
};
use ekorre_net::{UserId, write_private_file};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tracing::warn;

#[derive(Clone)]
pub struct StateDir(PathBuf);

/// Who may talk to the daemon, besides root and the daemon's own user. `ekorred authorize` writes
/// it, and no request can.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Access {
    pub users: Vec<UserId>,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigFileError {
    #[error("the file cannot be opened: {0}")]
    Io(io::ErrorKind),
    #[error(transparent)]
    Config(#[from] ConfigError),
}

impl StateDir {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut folder = fs::DirBuilder::new();
        folder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder.create(path)?;
        Ok(Self(path.to_owned()))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The default configuration when there is no file yet.
    pub fn config(&self) -> Result<Config, ConfigFileError> {
        match fs::read_to_string(self.0.join("config.json")) {
            Ok(text) => Ok(Config::from_json(&text)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Config::default()),
            Err(error) => Err(ConfigFileError::Io(error.kind())),
        }
    }

    pub fn save_config(&self, config: &Config) -> io::Result<()> {
        write_private_file(&self.0.join("config.json"), config.to_json().as_bytes())
    }

    pub fn usage(&self) -> Option<MonthlyUsage> {
        self.read("usage.json")
    }

    pub fn save_usage(&self, usage: &MonthlyUsage) -> io::Result<()> {
        self.write("usage.json", usage)
    }

    /// The last probe of each proxy. The country of many proxies is known only from there.
    pub fn probes(&self) -> HashMap<SourceId, ProbeReport> {
        self.read("probes.json").unwrap_or_default()
    }

    pub fn save_probes(&self, probes: &HashMap<SourceId, ProbeReport>) -> io::Result<()> {
        self.write("probes.json", probes)
    }

    /// The country that the user is connected to. A daemon that starts and finds its firewall still
    /// loaded goes on with this country, because the alternatives are a silent leak and a machine
    /// that stays offline for no visible reason.
    pub fn connection(&self) -> Option<CountryCode> {
        self.read("connection.json")
    }

    pub fn save_connection(&self, country: Option<CountryCode>) -> io::Result<()> {
        match country {
            Some(country) => self.write("connection.json", &country),
            None => match fs::remove_file(self.0.join("connection.json")) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            },
        }
    }

    pub fn access(&self) -> Access {
        self.read("access.json").unwrap_or_default()
    }

    pub fn save_access(&self, access: &Access) -> io::Result<()> {
        self.write("access.json", access)
    }

    /// `None` when the file is missing. A damaged one counts as missing, because none of these
    /// files is worth refusing to start.
    fn read<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        let text = match fs::read(self.0.join(name)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
            Err(error) => {
                warn!(file = name, kind = %error.kind(), "cannot read a state file");
                return None;
            }
        };
        serde_json::from_slice(&text)
            .map_err(
                |error| warn!(file = name, at = %JsonError::from(error), "a state file is damaged"),
            )
            .ok()
    }

    fn write(&self, name: &str, value: &impl Serialize) -> io::Result<()> {
        let text = serde_json::to_vec(value).map_err(io::Error::other)?;
        write_private_file(&self.0.join(name), &text)
    }
}
