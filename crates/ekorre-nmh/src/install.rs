//! Writes, removes and checks the manifests that let a browser start this program.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::browsers::{Browser, Family, Folders, HOST_NAME, Location, Os, Scope};

/// Follows from the `key` in `extension/manifest.ts`. A test there compares the two.
pub const CHROMIUM_EXTENSION_ID: &str = "leeikoohafhcndfghgilapfkkdagofgi";
pub const FIREFOX_EXTENSION_ID: &str = "ekorre@micr.dev";

/// The extensions that may start the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtensionIds {
    pub chromium: Vec<String>,
    pub firefox: Vec<String>,
}

impl ExtensionIds {
    /// The published extension and any others.
    pub fn with(chromium: Vec<String>, firefox: Vec<String>) -> Self {
        let join = |own: &str, others: Vec<String>| {
            let mut ids = vec![own.to_owned()];
            for id in others {
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
            ids
        };
        Self {
            chromium: join(CHROMIUM_EXTENSION_ID, chromium),
            firefox: join(FIREFOX_EXTENSION_ID, firefox),
        }
    }
}

/// The published extension, and those that the installed manifests list.
pub fn allowed_ids() -> ExtensionIds {
    let (mut chromium, mut firefox) = (Vec::new(), Vec::new());
    if let Ok(folders) = Folders::from_environment() {
        for browser in Browser::value_variants() {
            for scope in [Scope::User, Scope::System] {
                let manifest = browser
                    .location(Os::CURRENT, scope, &folders)
                    .ok()
                    .and_then(|location| Manifest::read(&location.manifest));
                match manifest.map(|manifest| manifest.allowed) {
                    Some(Allowed::Origins(origins)) => {
                        chromium.extend(origins.iter().map(|origin| {
                            origin
                                .trim_start_matches("chrome-extension://")
                                .trim_end_matches('/')
                                .to_owned()
                        }))
                    }
                    Some(Allowed::Extensions(ids)) => firefox.extend(ids),
                    None => {}
                }
            }
        }
    }
    ExtensionIds::with(chromium, firefox)
}

/// A Chromium extension ID is 32 letters from `a` to `p`.
pub fn parse_chromium_id(text: &str) -> Result<String, &'static str> {
    if text.len() == 32 && text.bytes().all(|b| (b'a'..=b'p').contains(&b)) {
        Ok(text.to_owned())
    } else {
        Err("a Chromium extension ID is 32 letters from a to p. Copy it from chrome://extensions")
    }
}

/// A Firefox add-on ID looks like an email address, or is a UUID in braces.
pub fn parse_firefox_id(text: &str) -> Result<String, &'static str> {
    let is_word = |part: &str| {
        part.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
    };
    let is_email = text
        .split_once('@')
        .is_some_and(|(name, domain)| is_word(name) && !domain.is_empty() && is_word(domain));
    let is_uuid = text
        .strip_prefix('{')
        .and_then(|inner| inner.strip_suffix('}'))
        .is_some_and(|inner| {
            inner.len() == 36 && inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
        });
    if is_email || is_uuid {
        Ok(text.to_owned())
    } else {
        Err("a Firefox add-on ID looks like name@example.com. Copy it from about:debugging")
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Manifest {
    name: String,
    description: String,
    path: PathBuf,
    #[serde(rename = "type")]
    kind: String,
    #[serde(flatten)]
    allowed: Allowed,
}

/// Each browser family refuses the other one's key.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Allowed {
    #[serde(rename = "allowed_origins")]
    Origins(Vec<String>),
    #[serde(rename = "allowed_extensions")]
    Extensions(Vec<String>),
}

impl Manifest {
    fn new(family: Family, program: &Path, ids: &ExtensionIds) -> Self {
        Self {
            name: HOST_NAME.to_owned(),
            description: "Connects the Ekorre extension to the Ekorre desktop app".to_owned(),
            path: program.to_owned(),
            kind: "stdio".to_owned(),
            allowed: match family {
                Family::Chromium => Allowed::Origins(
                    ids.chromium
                        .iter()
                        .map(|id| format!("chrome-extension://{id}/"))
                        .collect(),
                ),
                Family::Firefox => Allowed::Extensions(ids.firefox.clone()),
            },
        }
    }

    fn read(path: &Path) -> Option<Self> {
        serde_json::from_slice(&fs::read(path).ok()?).ok()
    }

    fn to_json(&self) -> String {
        let mut json = serde_json::to_string_pretty(self).expect("a manifest always serializes");
        json.push('\n');
        json
    }
}

pub struct Installer {
    pub os: Os,
    pub scope: Scope,
    pub folders: Folders,
    /// Empty means every browser found.
    pub browsers: Vec<Browser>,
    pub dry_run: bool,
}

/// One location and every chosen browser that reads it.
struct Target {
    names: String,
    family: Family,
    location: Location,
}

impl Installer {
    /// The locations of the chosen browsers, each once. Prints the browsers that have none, and
    /// returns `false` with them if the person asked for one of those by name.
    fn targets(&self, out: &mut impl Write) -> io::Result<(Vec<Target>, bool)> {
        let named = !self.browsers.is_empty();
        let mut targets: Vec<Target> = Vec::new();
        let mut complete = true;
        for browser in Browser::value_variants() {
            let chosen = if named {
                self.browsers.contains(browser)
            } else {
                browser.is_found(self.os, self.scope, &self.folders)
            };
            if !chosen {
                continue;
            }
            match browser.location(self.os, self.scope, &self.folders) {
                Ok(location) => {
                    if let Some(target) = targets.iter_mut().find(|t| t.location == location) {
                        target.names = format!("{}, {}", target.names, browser.name());
                    } else {
                        targets.push(Target {
                            names: browser.name().to_owned(),
                            family: browser.family(),
                            location,
                        });
                    }
                }
                Err(reason) => {
                    writeln!(out, "{}: not supported ({reason}).", browser.name())?;
                    complete &= !named;
                }
            }
        }
        if targets.is_empty() && !named {
            writeln!(
                out,
                "No supported browsers found. Pass one explicitly, e.g. --browser firefox."
            )?;
            complete = false;
        }
        Ok((targets, complete))
    }

    /// Returns whether every chosen browser can now start `program`.
    pub fn install(
        &self,
        program: &Path,
        ids: &ExtensionIds,
        out: &mut impl Write,
    ) -> io::Result<bool> {
        let (targets, mut complete) = self.targets(out)?;
        for Target {
            names,
            family,
            location,
        } in targets
        {
            let json = Manifest::new(family, program, ids).to_json();
            let path = location.manifest.display();
            if self.dry_run {
                writeln!(out, "{names}: would write {path}")?;
                if let Some(key) = &location.registry_key {
                    writeln!(out, "  and point {}\\{key} at it", self.hive_name())?;
                }
                for line in json.lines() {
                    writeln!(out, "  {line}")?;
                }
                continue;
            }
            match self.write(&location, &json) {
                Ok(()) => writeln!(out, "{names}: ready to pair, through {path}")?,
                Err(error) => {
                    complete = false;
                    writeln!(out, "{names}: could not write {path}: {error}.")?;
                    self.explain(&error, out)?;
                }
            }
        }
        Ok(complete)
    }

    /// Returns whether nothing is left for the chosen browsers.
    pub fn uninstall(&self, out: &mut impl Write) -> io::Result<bool> {
        let (targets, mut complete) = self.targets(out)?;
        for Target {
            names, location, ..
        } in targets
        {
            let path = location.manifest.display();
            if !self.is_installed(&location) {
                writeln!(out, "{names}: nothing to remove")?;
            } else if self.dry_run {
                writeln!(out, "{names}: would remove {path}")?;
            } else {
                match self.remove(&location) {
                    Ok(()) => writeln!(out, "{names}: removed {path}")?,
                    Err(error) => {
                        complete = false;
                        writeln!(out, "{names}: could not remove {path}: {error}.")?;
                        self.explain(&error, out)?;
                    }
                }
            }
        }
        Ok(complete)
    }

    /// Returns whether every chosen browser can start `program`.
    pub fn status(&self, program: &Path, out: &mut impl Write) -> io::Result<bool> {
        let (targets, mut complete) = self.targets(out)?;
        for Target {
            names, location, ..
        } in targets
        {
            let state = match Manifest::read(&location.manifest) {
                _ if !self.is_installed(&location) => "not installed. Run ekorre-nmh install",
                Some(manifest) if manifest.path == program => {
                    writeln!(out, "{names}: ready to pair")?;
                    continue;
                }
                Some(_) => "set up for another copy of ekorre-nmh. Run ekorre-nmh install",
                None => "its manifest cannot be read. Run ekorre-nmh install",
            };
            complete = false;
            writeln!(out, "{names}: {state}")?;
        }
        Ok(complete)
    }

    fn explain(&self, error: &io::Error, out: &mut impl Write) -> io::Result<()> {
        if error.kind() == io::ErrorKind::PermissionDenied && self.scope == Scope::System {
            writeln!(
                out,
                "  Run this as an administrator, or without --system for this user only."
            )?;
        }
        Ok(())
    }

    fn write(&self, location: &Location, json: &str) -> io::Result<()> {
        let path = &location.manifest;
        let folder = path.parent().expect("a manifest is always in a folder");
        fs::create_dir_all(folder)?;
        // A browser may read at any time, so it must never see half a file.
        let temporary = path.with_extension("json.new");
        fs::write(&temporary, json)?;
        fs::rename(&temporary, path)?;
        #[cfg(windows)]
        if let Some(key) = &location.registry_key {
            crate::registry::set_default(self.scope, key, path)?;
        }
        Ok(())
    }

    fn remove(&self, location: &Location) -> io::Result<()> {
        // The key goes first. A key that names a missing file is worse than a file without a key.
        #[cfg(windows)]
        if let Some(key) = &location.registry_key {
            crate::registry::delete(self.scope, key)?;
        }
        match fs::remove_file(&location.manifest) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn is_installed(&self, location: &Location) -> bool {
        #[cfg(windows)]
        if let Some(key) = &location.registry_key {
            return crate::registry::default_is(self.scope, key, &location.manifest);
        }
        location.manifest.exists()
    }

    fn hive_name(&self) -> &'static str {
        match self.scope {
            Scope::User => "HKEY_CURRENT_USER",
            Scope::System => "HKEY_LOCAL_MACHINE",
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::browsers::tests::folders;

    const PROGRAM: &str = "/opt/ekorre/ekorre-nmh";
    const CHROME: &str = "home/ada/.config/google-chrome/NativeMessagingHosts/dev.micr.ekorre.json";
    const FIREFOX: &str = "home/ada/.mozilla/native-messaging-hosts/dev.micr.ekorre.json";

    fn installer(root: &Path, browsers: &[Browser]) -> Installer {
        Installer {
            os: Os::Linux,
            scope: Scope::User,
            folders: folders(root),
            browsers: browsers.to_vec(),
            dry_run: false,
        }
    }

    fn install(installer: &Installer, ids: &ExtensionIds) -> (bool, String) {
        let mut out = Vec::new();
        let done = installer
            .install(Path::new(PROGRAM), ids, &mut out)
            .unwrap();
        (done, String::from_utf8(out).unwrap())
    }

    fn status(installer: &Installer, program: &str) -> (bool, String) {
        let mut out = Vec::new();
        let ready = installer.status(Path::new(program), &mut out).unwrap();
        (ready, String::from_utf8(out).unwrap())
    }

    fn read(path: &Path) -> Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    #[test]
    fn each_family_gets_its_own_manifest_format() {
        let root = tempfile::tempdir().unwrap();
        let chosen = installer(root.path(), &[Browser::Chrome, Browser::Firefox]);
        let extra = "a".repeat(32);
        let ids = ExtensionIds::with(vec![extra.clone()], vec![]);
        assert!(install(&chosen, &ids).0);
        assert_eq!(
            read(&root.path().join(CHROME)),
            json!({
                "name": "dev.micr.ekorre",
                "description": "Connects the Ekorre extension to the Ekorre desktop app",
                "path": PROGRAM,
                "type": "stdio",
                "allowed_origins": [
                    "chrome-extension://leeikoohafhcndfghgilapfkkdagofgi/",
                    format!("chrome-extension://{extra}/"),
                ],
            })
        );
        assert_eq!(
            read(&root.path().join(FIREFOX)),
            json!({
                "name": "dev.micr.ekorre",
                "description": "Connects the Ekorre extension to the Ekorre desktop app",
                "path": PROGRAM,
                "type": "stdio",
                "allowed_extensions": ["ekorre@micr.dev"],
            })
        );
    }

    #[test]
    fn only_browsers_in_use_are_set_up_unless_one_is_named() {
        let root = tempfile::tempdir().unwrap();
        let ids = ExtensionIds::with(vec![], vec![]);
        let every = installer(root.path(), &[]);
        let (done, text) = install(&every, &ids);
        assert!(!done);
        assert!(text.contains("No supported browsers found"), "{text}");

        fs::create_dir_all(root.path().join("home/ada/.config/google-chrome")).unwrap();
        assert!(install(&every, &ids).0);
        assert!(root.path().join(CHROME).exists());
        assert!(!root.path().join(FIREFOX).exists());
    }

    #[test]
    fn a_dry_run_shows_the_manifest_and_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let mut dry = installer(root.path(), &[Browser::Firefox]);
        dry.dry_run = true;
        let (done, text) = install(&dry, &ExtensionIds::with(vec![], vec![]));
        assert!(done);
        assert!(
            text.replace('\\', "/").contains(FIREFOX) && text.contains("allowed_extensions"),
            "{text}"
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_browser_without_a_verified_path_is_refused_with_a_reason() {
        let root = tempfile::tempdir().unwrap();
        let (done, text) = install(
            &installer(root.path(), &[Browser::Librewolf]),
            &ExtensionIds::with(vec![], vec![]),
        );
        assert!(!done);
        assert_eq!(
            text,
            "LibreWolf: not supported (on Linux it reads only a system folder. Use --system).\n"
        );
    }

    #[test]
    fn status_follows_install_and_uninstall() {
        let root = tempfile::tempdir().unwrap();
        let firefox = installer(root.path(), &[Browser::Firefox]);
        assert!(!status(&firefox, PROGRAM).0);

        install(&firefox, &ExtensionIds::with(vec![], vec![]));
        assert_eq!(
            status(&firefox, PROGRAM),
            (true, "Firefox: ready to pair\n".to_owned())
        );
        let (ready, text) = status(&firefox, "/elsewhere/ekorre-nmh");
        assert!(!ready);
        assert!(text.contains("another copy"), "{text}");

        let mut out = Vec::new();
        assert!(firefox.uninstall(&mut out).unwrap());
        assert!(!root.path().join(FIREFOX).exists());
        assert!(!status(&firefox, PROGRAM).0);
        assert!(firefox.uninstall(&mut out).unwrap());
        assert!(
            String::from_utf8(out)
                .unwrap()
                .ends_with("nothing to remove\n")
        );
    }

    #[test]
    fn browsers_that_share_a_location_are_reported_once() {
        let root = tempfile::tempdir().unwrap();
        let mut both = installer(root.path(), &[Browser::Brave, Browser::Chrome]);
        both.os = Os::Mac;
        let (_, text) = install(&both, &ExtensionIds::with(vec![], vec![]));
        assert!(text.starts_with("Chrome, Brave: ready to pair"), "{text}");
        assert_eq!(text.lines().count(), 1);
    }

    #[test]
    fn extension_ids_are_checked() {
        assert!(parse_chromium_id(CHROMIUM_EXTENSION_ID).is_ok());
        assert!(parse_chromium_id("leeikoohafhcndfghgilapfkkdagofgz").is_err());
        assert!(parse_chromium_id("chrome-extension://x").is_err());
        assert!(parse_firefox_id(FIREFOX_EXTENSION_ID).is_ok());
        assert!(parse_firefox_id("{0b7f3d0e-6c55-4a0b-8a53-3f5a3a1f2c11}").is_ok());
        for bad in ["ekorre", "a@", "a b@c", "{nope}"] {
            assert!(parse_firefox_id(bad).is_err(), "{bad}");
        }
    }
}
