//! Where each browser looks for native messaging manifests.
//!
//! Every path here comes from the browser's own source or documentation. A browser without a
//! verified path is refused with a reason, because a manifest in the wrong place fails silently.

use std::{env, io, path::PathBuf};

use clap::ValueEnum;

pub const HOST_NAME: &str = "dev.micr.ekorre";

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Browser {
    Chrome,
    Brave,
    Edge,
    Firefox,
    Librewolf,
    #[value(name = "mullvad-browser")]
    Mullvad,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Linux,
    Mac,
    Windows,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    User,
    System,
}

/// The two manifest formats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    Chromium,
    Firefox,
}

/// One place that a browser reads. Several browsers can share it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub manifest: PathBuf,
    /// Windows finds the manifest through the default value of this key, under `HKEY_CURRENT_USER`
    /// or `HKEY_LOCAL_MACHINE` depending on the scope.
    pub registry_key: Option<String>,
}

/// The folders that every path starts from.
#[derive(Clone, Debug)]
pub struct Folders {
    /// `/`, or a temporary folder in tests.
    pub root: PathBuf,
    pub home: PathBuf,
    /// `$XDG_CONFIG_HOME`. Used on Linux only.
    pub config: PathBuf,
    /// `%LOCALAPPDATA%`, `%APPDATA%` and `%ProgramData%`. Used on Windows only.
    pub local_app_data: PathBuf,
    pub roaming_app_data: PathBuf,
    pub program_data: PathBuf,
}

impl Os {
    pub const CURRENT: Self = if cfg!(windows) {
        Self::Windows
    } else if cfg!(target_os = "macos") {
        Self::Mac
    } else {
        Self::Linux
    };
}

impl Folders {
    pub fn from_environment() -> io::Result<Self> {
        let home = env::home_dir()
            .filter(|home| home.is_absolute())
            .ok_or_else(|| {
                io::Error::other("the home folder is unknown. Set HOME and try again")
            })?;
        // The XDG specification says to ignore a relative path.
        let absolute = |variable: &str, default: PathBuf| {
            env::var_os(variable)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .unwrap_or(default)
        };
        Ok(Self {
            root: PathBuf::from("/"),
            config: absolute("XDG_CONFIG_HOME", home.join(".config")),
            local_app_data: absolute("LOCALAPPDATA", home.join("AppData").join("Local")),
            roaming_app_data: absolute("APPDATA", home.join("AppData").join("Roaming")),
            program_data: absolute("ProgramData", PathBuf::from(r"C:\ProgramData")),
            home,
        })
    }

    fn at(&self, (base, path): Place) -> PathBuf {
        match base {
            Base::Root => &self.root,
            Base::Home => &self.home,
            Base::MacSupport => return self.home.join("Library/Application Support").join(path),
            Base::Config => &self.config,
            Base::LocalAppData => &self.local_app_data,
            Base::RoamingAppData => &self.roaming_app_data,
        }
        .join(path)
    }
}

#[derive(Clone, Copy)]
enum Base {
    Root,
    Home,
    MacSupport,
    Config,
    LocalAppData,
    RoamingAppData,
}

/// A path below one of the [`Folders`].
type Place = (Base, &'static str);

/// Where a browser reads its manifests.
#[derive(Clone, Copy)]
enum Reads {
    In(Base, &'static str),
    /// The path below this place where the place is a folder, and otherwise the last one.
    IfFound(Place, &'static str, &'static Reads),
    /// Why Ekorre writes none.
    Nowhere(&'static str),
}

impl Reads {
    fn folder(&self, folders: &Folders) -> Result<PathBuf, &'static str> {
        match self {
            Self::In(base, path) => Ok(folders.at((*base, path))),
            Self::IfFound(place, path, otherwise) => {
                let found = folders.at(*place);
                if found.is_dir() {
                    Ok(found.join(path))
                } else {
                    otherwise.folder(folders)
                }
            }
            Self::Nowhere(reason) => Err(reason),
        }
    }
}

/// All that Ekorre knows about one browser. `traces` are places that exist once the browser has run
/// for this user.
struct Facts {
    name: &'static str,
    family: Family,
    linux: OnUnix,
    mac: OnUnix,
    windows: OnWindows,
    /// The same for every user of the computer. Their profiles are out of sight, so this is the root
    /// for a browser whose folders are safe to create.
    system_traces: &'static [Place],
}

struct OnUnix {
    user: Reads,
    system: Reads,
    traces: &'static [Place],
}

struct OnWindows {
    /// The vendor in the registry key, and the file that the key points at. There is one file for
    /// each key, so that removing one leaves the others working.
    key: Result<(&'static str, &'static str), &'static str>,
    traces: &'static [Place],
}

const ALWAYS: &[Place] = &[(Base::Root, "")];

const MULLVAD_DATA: Place = (Base::Home, ".local/share/mullvad-browser/Data");

const CHROME: Facts = Facts {
    name: "Chrome",
    family: Family::Chromium,
    linux: OnUnix {
        user: Reads::In(Base::Config, "google-chrome/NativeMessagingHosts"),
        system: Reads::In(Base::Root, "etc/opt/chrome/native-messaging-hosts"),
        traces: &[(Base::Config, "google-chrome")],
    },
    mac: OnUnix {
        user: Reads::In(Base::MacSupport, "Google/Chrome/NativeMessagingHosts"),
        system: Reads::In(Base::Root, "Library/Google/Chrome/NativeMessagingHosts"),
        traces: &[(Base::MacSupport, "Google/Chrome")],
    },
    windows: OnWindows {
        key: Ok((r"Google\Chrome", "google-chrome.json")),
        traces: &[(Base::LocalAppData, "Google/Chrome")],
    },
    system_traces: ALWAYS,
};

/// Brave reads Chrome's places on purpose, all but the user's folder on Linux.
const BRAVE: Facts = Facts {
    name: "Brave",
    family: Family::Chromium,
    linux: OnUnix {
        user: Reads::In(
            Base::Config,
            "BraveSoftware/Brave-Browser/NativeMessagingHosts",
        ),
        system: CHROME.linux.system,
        traces: &[(Base::Config, "BraveSoftware/Brave-Browser")],
    },
    mac: OnUnix {
        user: CHROME.mac.user,
        system: CHROME.mac.system,
        traces: &[(Base::MacSupport, "BraveSoftware/Brave-Browser")],
    },
    windows: OnWindows {
        key: CHROME.windows.key,
        traces: &[(Base::LocalAppData, "BraveSoftware/Brave-Browser")],
    },
    system_traces: ALWAYS,
};

const EDGE: Facts = Facts {
    name: "Edge",
    family: Family::Chromium,
    linux: OnUnix {
        user: Reads::In(Base::Config, "microsoft-edge/NativeMessagingHosts"),
        system: Reads::In(Base::Root, "etc/opt/edge/native-messaging-hosts"),
        traces: &[(Base::Config, "microsoft-edge")],
    },
    mac: OnUnix {
        user: Reads::In(Base::MacSupport, "Microsoft Edge/NativeMessagingHosts"),
        system: Reads::In(Base::Root, "Library/Microsoft/Edge/NativeMessagingHosts"),
        traces: &[(Base::MacSupport, "Microsoft Edge")],
    },
    windows: OnWindows {
        key: Ok((r"Microsoft\Edge", "microsoft-edge.json")),
        traces: &[(Base::LocalAppData, "Microsoft/Edge")],
    },
    system_traces: ALWAYS,
};

const FIREFOX: Facts = Facts {
    name: "Firefox",
    family: Family::Firefox,
    linux: OnUnix {
        // Newer versions read `~/.config/mozilla` first. All of them read this folder.
        user: Reads::In(Base::Home, ".mozilla/native-messaging-hosts"),
        // Fedora and its relatives keep 64-bit Firefox in `lib64`.
        system: Reads::IfFound(
            (Base::Root, "usr/lib64/mozilla"),
            "native-messaging-hosts",
            &Reads::In(Base::Root, "usr/lib/mozilla/native-messaging-hosts"),
        ),
        // `Browser::is_found` also looks for a sandboxed one.
        traces: &[
            (Base::Home, ".mozilla/firefox"),
            (Base::Config, "mozilla/firefox"),
        ],
    },
    mac: OnUnix {
        user: Reads::In(Base::MacSupport, "Mozilla/NativeMessagingHosts"),
        system: Reads::In(
            Base::Root,
            "Library/Application Support/Mozilla/NativeMessagingHosts",
        ),
        traces: &[(Base::MacSupport, "Firefox")],
    },
    windows: OnWindows {
        key: Ok(("Mozilla", "mozilla.json")),
        traces: &[(Base::RoamingAppData, "Mozilla/Firefox")],
    },
    system_traces: ALWAYS,
};

const LIBREWOLF: Facts = Facts {
    name: "LibreWolf",
    family: Family::Firefox,
    linux: OnUnix {
        user: Reads::Nowhere("on Linux it reads only a system folder. Use --system"),
        system: Reads::In(Base::Root, "usr/lib/librewolf/native-messaging-hosts"),
        traces: &[
            (Base::Home, ".librewolf"),
            (Base::Root, "usr/lib/librewolf"),
        ],
    },
    mac: OnUnix {
        user: Reads::In(Base::MacSupport, "LibreWolf/NativeMessagingHosts"),
        system: Reads::Nowhere(
            "its system folder on macOS is not verified yet. Install without --system",
        ),
        traces: &[(Base::MacSupport, "librewolf")],
    },
    windows: OnWindows {
        key: Err("its registry key on Windows is not verified yet"),
        traces: &[],
    },
    system_traces: &[(Base::Root, "usr/lib/librewolf")],
};

const MULLVAD: Facts = Facts {
    name: "Mullvad Browser",
    family: Family::Firefox,
    linux: OnUnix {
        user: Reads::IfFound(
            MULLVAD_DATA,
            ".mozilla/native-messaging-hosts",
            &Reads::Nowhere(
                "no portable copy is in ~/.local/share/mullvad-browser. For an installed one use --system",
            ),
        ),
        system: FIREFOX.linux.system,
        traces: &[MULLVAD_DATA],
    },
    mac: OnUnix {
        user: Reads::Nowhere("its folder on macOS is not verified yet"),
        system: Reads::Nowhere("its folder on macOS is not verified yet"),
        traces: &[],
    },
    windows: OnWindows {
        // One user reports that it reads Firefox's key.
        key: FIREFOX.windows.key,
        traces: &[],
    },
    system_traces: &[],
};

impl Browser {
    fn facts(self) -> &'static Facts {
        match self {
            Self::Chrome => &CHROME,
            Self::Brave => &BRAVE,
            Self::Edge => &EDGE,
            Self::Firefox => &FIREFOX,
            Self::Librewolf => &LIBREWOLF,
            Self::Mullvad => &MULLVAD,
        }
    }

    pub fn name(self) -> &'static str {
        self.facts().name
    }

    pub fn family(self) -> Family {
        self.facts().family
    }

    /// Where this browser reads the manifest of Ekorre, or why that is not known.
    pub fn location(
        self,
        os: Os,
        scope: Scope,
        folders: &Folders,
    ) -> Result<Location, &'static str> {
        let places = match os {
            Os::Linux => &self.facts().linux,
            Os::Mac => &self.facts().mac,
            Os::Windows => return self.windows_location(scope, folders),
        };
        let reads = match scope {
            Scope::User => &places.user,
            Scope::System => &places.system,
        };
        Ok(Location {
            manifest: reads.folder(folders)?.join(format!("{HOST_NAME}.json")),
            registry_key: None,
        })
    }

    fn windows_location(self, scope: Scope, folders: &Folders) -> Result<Location, &'static str> {
        let (vendor, file) = self.facts().windows.key?;
        let base = match scope {
            Scope::User => &folders.local_app_data,
            Scope::System => &folders.program_data,
        };
        Ok(Location {
            manifest: base.join("Ekorre").join("native-messaging").join(file),
            registry_key: Some(format!(
                r"Software\{vendor}\NativeMessagingHosts\{HOST_NAME}"
            )),
        })
    }

    /// Whether this browser seems to be in use. A browser that has never run has no profile yet, and
    /// then the person has to name it.
    pub fn is_found(self, os: Os, scope: Scope, folders: &Folders) -> bool {
        let facts = self.facts();
        let traces = match (scope, os) {
            (Scope::System, _) => facts.system_traces,
            (Scope::User, Os::Linux) => facts.linux.traces,
            (Scope::User, Os::Mac) => facts.mac.traces,
            (Scope::User, Os::Windows) => facts.windows.traces,
        };
        // A sandboxed Firefox finds the host through a bridge that reads the same folder.
        let has_sandbox =
            (self, os, scope) == (Self::Firefox, Os::Linux, Scope::User) && is_sandboxed(folders);
        has_sandbox || traces.iter().any(|place| folders.at(*place).exists())
    }
}

fn is_sandboxed(folders: &Folders) -> bool {
    crate::sandbox::firefox_folders(folders).any(|(_, path)| path.exists())
}

#[cfg(test)]
pub mod tests {
    use std::path::Path;

    use super::*;

    pub fn folders(root: &Path) -> Folders {
        let home = root.join("home/ada");
        Folders {
            root: root.to_owned(),
            config: home.join(".config"),
            local_app_data: home.join("AppData/Local"),
            roaming_app_data: home.join("AppData/Roaming"),
            program_data: root.join("ProgramData"),
            home,
        }
    }

    /// The manifest path of each browser below `root`, or `-` when it is refused.
    fn paths(os: Os, scope: Scope, root: &Path) -> Vec<String> {
        Browser::value_variants()
            .iter()
            .map(
                |browser| match browser.location(os, scope, &folders(root)) {
                    Ok(location) => location
                        .manifest
                        .strip_prefix(root)
                        .unwrap()
                        .to_str()
                        .unwrap()
                        .replace('\\', "/"),
                    Err(_) => "-".to_owned(),
                },
            )
            .collect()
    }

    #[test]
    fn linux_paths_are_the_ones_the_browsers_document() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(
            paths(Os::Linux, Scope::User, root.path()),
            [
                "home/ada/.config/google-chrome/NativeMessagingHosts/dev.micr.ekorre.json",
                "home/ada/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts/dev.micr.ekorre.json",
                "home/ada/.config/microsoft-edge/NativeMessagingHosts/dev.micr.ekorre.json",
                "home/ada/.mozilla/native-messaging-hosts/dev.micr.ekorre.json",
                "-",
                "-",
            ]
        );
        assert_eq!(
            paths(Os::Linux, Scope::System, root.path()),
            [
                "etc/opt/chrome/native-messaging-hosts/dev.micr.ekorre.json",
                "etc/opt/chrome/native-messaging-hosts/dev.micr.ekorre.json",
                "etc/opt/edge/native-messaging-hosts/dev.micr.ekorre.json",
                "usr/lib/mozilla/native-messaging-hosts/dev.micr.ekorre.json",
                "usr/lib/librewolf/native-messaging-hosts/dev.micr.ekorre.json",
                "usr/lib/mozilla/native-messaging-hosts/dev.micr.ekorre.json",
            ]
        );
    }

    #[test]
    fn linux_follows_lib64_and_a_portable_mullvad_browser_where_they_exist() {
        let root = tempfile::tempdir().unwrap();
        let data = "home/ada/.local/share/mullvad-browser/Data";
        for folder in ["usr/lib64/mozilla", data] {
            std::fs::create_dir_all(root.path().join(folder)).unwrap();
        }
        assert_eq!(
            paths(Os::Linux, Scope::System, root.path())[3],
            "usr/lib64/mozilla/native-messaging-hosts/dev.micr.ekorre.json"
        );
        assert_eq!(
            paths(Os::Linux, Scope::User, root.path())[5],
            format!("{data}/.mozilla/native-messaging-hosts/dev.micr.ekorre.json")
        );
    }

    #[test]
    fn mac_paths_put_brave_in_chromes_folder() {
        let support = "home/ada/Library/Application Support";
        let root = Path::new("/r");
        assert_eq!(
            paths(Os::Mac, Scope::User, root),
            [
                format!("{support}/Google/Chrome/NativeMessagingHosts/dev.micr.ekorre.json"),
                format!("{support}/Google/Chrome/NativeMessagingHosts/dev.micr.ekorre.json"),
                format!("{support}/Microsoft Edge/NativeMessagingHosts/dev.micr.ekorre.json"),
                format!("{support}/Mozilla/NativeMessagingHosts/dev.micr.ekorre.json"),
                format!("{support}/LibreWolf/NativeMessagingHosts/dev.micr.ekorre.json"),
                "-".to_owned(),
            ]
        );
        assert_eq!(
            paths(Os::Mac, Scope::System, root),
            [
                "Library/Google/Chrome/NativeMessagingHosts/dev.micr.ekorre.json",
                "Library/Google/Chrome/NativeMessagingHosts/dev.micr.ekorre.json",
                "Library/Microsoft/Edge/NativeMessagingHosts/dev.micr.ekorre.json",
                "Library/Application Support/Mozilla/NativeMessagingHosts/dev.micr.ekorre.json",
                "-",
                "-",
            ]
        );
    }

    #[test]
    fn windows_uses_the_registry_and_brave_reads_chromes_key() {
        let keys = Browser::value_variants().iter().map(|browser| {
            browser
                .location(Os::Windows, Scope::User, &folders(Path::new("/r")))
                .ok()
                .and_then(|location| location.registry_key)
        });
        let chrome = r"Software\Google\Chrome\NativeMessagingHosts\dev.micr.ekorre";
        let mozilla = r"Software\Mozilla\NativeMessagingHosts\dev.micr.ekorre";
        assert_eq!(
            keys.collect::<Vec<_>>(),
            [
                Some(chrome.to_owned()),
                Some(chrome.to_owned()),
                Some(r"Software\Microsoft\Edge\NativeMessagingHosts\dev.micr.ekorre".to_owned()),
                Some(mozilla.to_owned()),
                None,
                Some(mozilla.to_owned()),
            ]
        );
        assert_eq!(
            paths(Os::Windows, Scope::System, Path::new("/r"))[2],
            "ProgramData/Ekorre/native-messaging/microsoft-edge.json"
        );
    }
}
