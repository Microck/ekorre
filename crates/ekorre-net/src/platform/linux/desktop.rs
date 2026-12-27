//! Sets the proxy of a desktop session, as the user of that session.

use std::{
    fs, io,
    net::SocketAddr,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
};

use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::platform::{
    PlatformError, SessionUser, UserId,
    common::{output_of, save_settings, saved_settings},
};

pub(super) struct DesktopProxy {
    /// The values from before Ekorre changed them.
    saved: PathBuf,
    /// Holds a folder for each user with a session.
    sessions: PathBuf,
}

/// What the settings were before Ekorre changed them.
#[derive(Serialize, Deserialize)]
struct Saved {
    user: UserId,
    settings: Vec<OldSetting>,
}

#[derive(Serialize, Deserialize)]
struct OldSetting {
    store: Store,
    name: String,
    /// `None` was not set.
    value: Option<String>,
}

/// Where desktops and programs look for a proxy.
#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Store {
    /// A key of `gsettings`, for GNOME and the desktops that follow it.
    Gnome,
    /// A key of `kioslaverc`.
    Kde,
    /// A variable for programs that the user's systemd starts from now on.
    Environment,
}

const STORES: [Store; 3] = [Store::Gnome, Store::Kde, Store::Environment];

impl DesktopProxy {
    pub(super) fn new(state_dir: &Path) -> Self {
        Self {
            saved: state_dir.join("system-proxy.json"),
            sessions: "/run/user".into(),
        }
    }

    pub(super) async fn set(
        &self,
        user: &SessionUser,
        proxy: SocketAddr,
    ) -> Result<(), PlatformError> {
        // A second call must not save the values of the first.
        self.restore().await?;
        let session = self.session(user.0).map_err(failed)?;
        let mut saved = Saved {
            user: user.0,
            settings: Vec::new(),
        };
        let mut changes = Vec::new();
        for store in STORES {
            for (name, value) in settings(store, proxy) {
                // A desktop that is not installed fails on its first key.
                let Ok(old) = session.read(store, &name).await else {
                    break;
                };
                saved.settings.push(OldSetting {
                    store,
                    name: name.clone(),
                    value: old,
                });
                changes.push((store, name, value));
            }
        }
        if changes.is_empty() {
            return Err(PlatformError::Unsupported);
        }
        save_settings(&self.saved, &saved).map_err(failed)?;
        for (store, name, value) in changes {
            session
                .write(store, &name, Some(&value))
                .await
                .map_err(failed)?;
        }
        session.announce().await;
        Ok(())
    }

    pub(super) async fn restore(&self) -> Result<(), PlatformError> {
        let Some(saved) = saved_settings::<Saved>(&self.saved).map_err(failed)? else {
            return Ok(());
        };
        let session = self.session(saved.user).map_err(failed)?;
        // Without a bus `gsettings` reports success and saves nothing, and then the file below
        // would go. A session starts a moment before its bus.
        fs::metadata(session.runtime_dir.join("bus")).map_err(failed)?;
        // Backwards, so that the switch goes off before the addresses change.
        for old in saved.settings.iter().rev() {
            session
                .write(old.store, &old.name, old.value.as_deref())
                .await
                .map_err(failed)?;
        }
        session.announce().await;
        fs::remove_file(&self.saved).map_err(failed)
    }

    /// Fails while the user is not logged in.
    fn session(&self, uid: u32) -> io::Result<Session> {
        let runtime_dir = self.sessions.join(uid.to_string());
        let gid = fs::metadata(&runtime_dir)?.gid();
        // `getent` also knows users from outside `/etc/passwd`.
        let entry = std::process::Command::new("getent")
            .args(["passwd", &uid.to_string()])
            .output()?;
        let entry = String::from_utf8_lossy(&entry.stdout).into_owned();
        let home = entry.split(':').nth(5).ok_or(io::ErrorKind::NotFound)?;
        Ok(Session {
            uid,
            gid,
            runtime_dir,
            home: home.to_owned(),
        })
    }
}

fn failed(error: io::Error) -> PlatformError {
    PlatformError::during("change the desktop proxy")(&error)
}

/// The switch comes last, so that no program meets half a setting.
fn settings(store: Store, proxy: SocketAddr) -> Vec<(String, String)> {
    let (host, port) = (proxy.ip().to_string(), proxy.port().to_string());
    let pairs: Vec<(&str, String)> = match store {
        Store::Gnome => ["http", "https", "socks"]
            .into_iter()
            .flat_map(|kind| {
                let (host_key, port_key) = match kind {
                    "http" => (
                        "org.gnome.system.proxy.http host",
                        "org.gnome.system.proxy.http port",
                    ),
                    "https" => (
                        "org.gnome.system.proxy.https host",
                        "org.gnome.system.proxy.https port",
                    ),
                    _ => (
                        "org.gnome.system.proxy.socks host",
                        "org.gnome.system.proxy.socks port",
                    ),
                };
                [(host_key, format!("'{host}'")), (port_key, port.clone())]
            })
            .chain([("org.gnome.system.proxy mode", "'manual'".to_owned())])
            .collect(),
        Store::Kde => vec![
            ("httpProxy", format!("http://{host} {port}")),
            ("httpsProxy", format!("http://{host} {port}")),
            ("socksProxy", format!("socks://{host} {port}")),
            ("ProxyType", "1".to_owned()),
        ],
        Store::Environment => vec![
            ("http_proxy", format!("http://{proxy}")),
            ("https_proxy", format!("http://{proxy}")),
            ("all_proxy", format!("socks5h://{proxy}")),
        ],
    };
    pairs
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// Runs fixed programs as one user, on that user's session bus.
struct Session {
    uid: u32,
    gid: u32,
    runtime_dir: PathBuf,
    home: String,
}

impl Session {
    async fn read(&self, store: Store, name: &str) -> io::Result<Option<String>> {
        match store {
            Store::Gnome => {
                let (schema, key) = name.split_once(' ').ok_or(io::ErrorKind::InvalidInput)?;
                self.run("gsettings", &["get", schema, key]).await.map(Some)
            }
            Store::Kde => {
                let file = [
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    name,
                ];
                let value = self.run("kreadconfig6", &file).await?;
                Ok(Some(value).filter(|value| !value.is_empty()))
            }
            Store::Environment => {
                let all = self
                    .run("systemctl", &["--user", "show-environment"])
                    .await?;
                let value = all
                    .lines()
                    .filter_map(|line| line.split_once('='))
                    .find(|(key, _)| *key == name);
                Ok(value.map(|(_, value)| value.to_owned()))
            }
        }
    }

    async fn write(&self, store: Store, name: &str, value: Option<&str>) -> io::Result<()> {
        match (store, value) {
            (Store::Gnome, value) => {
                let (schema, key) = name.split_once(' ').ok_or(io::ErrorKind::InvalidInput)?;
                match value {
                    Some(value) => self.run("gsettings", &["set", schema, key, value]).await,
                    None => self.run("gsettings", &["reset", schema, key]).await,
                }
            }
            (Store::Kde, value) => {
                let mut arguments = vec![
                    "--file",
                    "kioslaverc",
                    "--group",
                    "Proxy Settings",
                    "--key",
                    name,
                ];
                arguments.push(value.unwrap_or("--delete"));
                self.run("kwriteconfig6", &arguments).await
            }
            (Store::Environment, Some(value)) => {
                let variable = format!("{name}={value}");
                self.run("systemctl", &["--user", "set-environment", &variable])
                    .await
            }
            (Store::Environment, None) => {
                self.run("systemctl", &["--user", "unset-environment", name])
                    .await
            }
        }
        .map(drop)
    }

    /// Running KDE programs reread their proxy after this signal. Others have no use for it.
    async fn announce(&self) {
        let signal = [
            "--session",
            "--type=signal",
            "/KIO/Scheduler",
            "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
            "string:",
        ];
        let _ = self.run("dbus-send", &signal).await;
    }

    async fn run(&self, program: &str, arguments: &[&str]) -> io::Result<String> {
        let mut command = Command::new(program);
        command
            .args(arguments)
            .env("HOME", &self.home)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}/bus", self.runtime_dir.display()),
            )
            .env_remove("XDG_CONFIG_HOME")
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        let (uid, gid) = (self.uid, self.gid);
        // SAFETY: `geteuid`, `setgroups`, `setgid`, and `setuid` are async-signal-safe and run
        // in the child right after `fork` so root's supplementary groups are cleared before
        // `setuid` drops `CAP_SETGID`.
        #[allow(unsafe_code)]
        unsafe {
            command.pre_exec(move || {
                unsafe extern "C" {
                    fn geteuid() -> u32;
                    fn setgroups(size: usize, list: *const u32) -> i32;
                    fn setgid(gid: u32) -> i32;
                    fn setuid(uid: u32) -> i32;
                }
                if geteuid() == 0 && (uid != 0 || gid != 0) && setgroups(0, std::ptr::null()) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if setgid(gid) != 0 {
                    return Err(io::Error::last_os_error());
                }
                if setuid(uid) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        output_of(&mut command).await
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::MetadataExt};

    use super::DesktopProxy;

    /// `systemd` makes the folder of a user at login, and the bus appears in it a moment later. In
    /// between `gsettings` claims to save and does not, so the old values must stay on disk.
    #[tokio::test]
    async fn the_old_settings_stay_saved_until_the_session_is_there() {
        let folder = tempfile::tempdir().unwrap();
        let uid = folder.path().metadata().unwrap().uid();
        let saved = folder.path().join("system-proxy.json");
        fs::write(&saved, format!(r#"{{"user":{uid},"settings":[]}}"#)).unwrap();
        let desktop = DesktopProxy {
            saved: saved.clone(),
            sessions: folder.path().join("run-user"),
        };

        assert!(desktop.restore().await.is_err(), "nobody has logged in");
        let session = folder.path().join("run-user").join(uid.to_string());
        fs::create_dir_all(&session).unwrap();
        assert!(desktop.restore().await.is_err(), "the bus is not up yet");
        assert!(saved.exists());

        fs::write(session.join("bus"), "").unwrap();
        desktop.restore().await.unwrap();
        assert!(!saved.exists());
        desktop.restore().await.unwrap();
    }
}
