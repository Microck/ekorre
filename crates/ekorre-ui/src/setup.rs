//! Adds, updates and removes the service from inside the macOS app, behind the system's own password
//! prompt. On Linux and Windows the package or the installer does that, so there the window only
//! talks to the service.
//!
//! The app is a folder that its user can change, and what starts here runs as root. So root takes
//! nothing from that folder on trust: `packaging/macos/service.sh` is part of this program and goes to
//! macOS as text, and it accepts only the app that [`running_hash`] names.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

const PLIST: &str = "/Library/LaunchDaemons/com.ekorre.daemon.plist";

/// Whether this program can set up the service itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setup {
    /// Linux, Windows, and a program that is not inside Ekorre.app.
    Elsewhere,
    /// The app still runs from the disk image, or from the hidden copy that macOS makes of a download.
    /// Both are gone soon, and the menu bar icon with them.
    MoveFirst,
    Ready {
        /// Whether macOS has been told to run the service. It may still have stopped.
        is_installed: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Also updates and repairs. Everything is done again each time.
    Install,
    /// Lets the current user control a service that is there.
    Authorize,
    Remove,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(
    not(target_os = "macos"),
    allow(dead_code, reason = "only macOS has the prompt")
)]
pub enum Outcome {
    Done,
    /// The user closed the password prompt.
    Cancelled,
}

impl Setup {
    pub fn of_this_program() -> Self {
        match app() {
            Some(app) if cfg!(target_os = "macos") => Self::of(&app),
            _ => Self::Elsewhere,
        }
    }

    fn of(app: &Path) -> Self {
        let is_borrowed = app.starts_with("/Volumes")
            || app
                .components()
                .any(|part| part.as_os_str() == "AppTranslocation");
        if is_borrowed {
            Self::MoveFirst
        } else {
            Self::Ready {
                is_installed: Path::new(PLIST).exists(),
            }
        }
    }

    /// Looks again whether the service is there.
    pub fn refresh(&mut self) {
        if let Self::Ready { is_installed } = self {
            *is_installed = Path::new(PLIST).exists();
        }
    }
}

impl Change {
    fn argument(self) -> &'static str {
        match self {
            Self::Install => "install",
            Self::Authorize => "authorize",
            Self::Remove => "remove",
        }
    }

    /// Newer versions of macOS replace this with words of their own.
    #[cfg(target_os = "macos")]
    fn prompt(self) -> &'static str {
        match self {
            Self::Install => "Ekorre wants to set up its background service.",
            Self::Authorize => "Ekorre wants to let this account control it.",
            Self::Remove => "Ekorre wants to remove its background service.",
        }
    }
}

/// Asks for the password and makes the change. It waits for the user, so it must not run on the UI
/// thread. The error is a whole sentence.
pub fn run(change: Change) -> Result<Outcome, String> {
    let app = app().ok_or("This program is not inside Ekorre.app.")?;
    let hash = running_hash(&app)
        .ok_or("Ekorre changed after you opened it. Quit Ekorre, then open it again.")?;
    as_root(change, &app, &hash)
}

const NEW_APP: &str = ".Ekorre-new.app";
const OLD_APP: &str = ".Ekorre-old.app";

/// Puts a newer app in the place of this one, which goes on running until it starts again. The app
/// belongs to the user, so the service, which has every right, stays out of the user's folders.
pub fn replace_app(new: &Path) -> Result<(), String> {
    let app = app().ok_or("This program is not inside Ekorre.app.")?;
    swap(new, &app).map_err(|error| {
        let folder = app.parent().unwrap_or(&app).display();
        format!(
            "Ekorre could not be replaced in {folder}: {error}. Try again from an account that can \
             change that folder."
        )
    })
}

/// Takes [`replace_app`] back. Does nothing when there is no app from before.
pub fn restore_app() {
    if let Some(app) = app() {
        // Without the old app the new one stays, and it can update the service by itself.
        let _ = put_back(&app);
    }
}

/// Deletes the app from before an update. Call it only when the service is as new as this app.
pub fn forget_old_app() {
    if let Some(app) = app() {
        let _ = fs::remove_dir_all(app.with_file_name(OLD_APP));
    }
}

fn put_back(app: &Path) -> io::Result<()> {
    let old = app.with_file_name(OLD_APP);
    if !old.exists() {
        return Ok(());
    }
    let new = app.with_file_name(NEW_APP);
    fs::rename(app, &new)?;
    fs::rename(&old, app)?;
    fs::remove_dir_all(&new)
}

fn swap(new: &Path, app: &Path) -> io::Result<()> {
    // Beside the app, because only a move within one disk happens in one step. The dot hides them.
    let copy = app.with_file_name(NEW_APP);
    let old = app.with_file_name(OLD_APP);
    for left_over in [&copy, &old] {
        if left_over.exists() {
            fs::remove_dir_all(left_over)?;
        }
    }
    let copied = Command::new("/bin/cp")
        .arg("-R")
        .args([new, &copy])
        .output()?;
    if !copied.status.success() {
        let _ = fs::remove_dir_all(&copy);
        let reason = String::from_utf8_lossy(&copied.stderr);
        return Err(io::Error::other(reason.trim().to_owned()));
    }
    fs::rename(app, &old)?;
    if let Err(error) = fs::rename(&copy, app) {
        fs::rename(&old, app)?;
        return Err(error);
    }
    Ok(())
}

/// Runs the script behind the password prompt.
///
/// `AuthorizationExecuteWithPrivileges` is old and still the only way on macOS 12. AppleScript has one
/// too, but its prompt warns of an unknown script and does not name Ekorre alone.
#[cfg(target_os = "macos")]
fn as_root(change: Change, app: &Path, hash: &str) -> Result<Outcome, String> {
    use std::{ffi::OsStr, io::Read};

    use security_framework::authorization::{Authorization, AuthorizationItemSetBuilder, Flags};

    /// All that ever runs as root before a signature has been checked.
    const SCRIPT: &str = include_str!("../../../packaging/macos/service.sh");
    /// The program starts with the rights of root but still belongs to the user, and `launchctl`
    /// and `sh` do not accept that. zsh can change it. It also tells the script who clicked, which
    /// is not always the administrator who types the password. The arguments stay apart from the
    /// code, so a path can hold quotes or code and stays a path.
    const BECOME_ROOT: &str = r#"user=$UID; UID=0; GID=0; exec /usr/bin/env -i /bin/sh -c "$1" sh "$2" "$3" "$user" "$4""#;
    /// `errAuthorizationCanceled`
    const CANCELLED: i32 = -60006;

    let ask = || {
        let rights = AuthorizationItemSetBuilder::new()
            .add_right("system.privilege.admin")?
            .build();
        let words = AuthorizationItemSetBuilder::new()
            .add_string("prompt", change.prompt())?
            .build();
        let flags = Flags::INTERACTION_ALLOWED | Flags::EXTEND_RIGHTS | Flags::PREAUTHORIZE;
        Authorization::new(Some(rights), Some(words), flags)
    };
    let failed = |error: security_framework::base::Error| {
        format!("macOS did not give Ekorre permission: {error}.")
    };
    let permission = match ask() {
        Ok(permission) => permission,
        Err(error) if error.code() == CANCELLED => return Ok(Outcome::Cancelled),
        Err(error) => return Err(failed(error)),
    };
    let arguments = [
        OsStr::new("-f"),
        "-p".as_ref(),
        "-c".as_ref(),
        BECOME_ROOT.as_ref(),
        "zsh".as_ref(),
        SCRIPT.as_ref(),
        change.argument().as_ref(),
        app.as_os_str(),
        hash.as_ref(),
    ];
    let output = permission.execute_with_privileges_piped("/bin/zsh", arguments, Flags::DEFAULTS);
    // One password is for one change.
    permission.destroy_rights();
    let mut answer = Vec::new();
    // It ends when the script does.
    output
        .map_err(failed)?
        .read_to_end(&mut answer)
        .map_err(|error| format!("Ekorre lost track of the setup: {error}."))?;
    outcome(&String::from_utf8_lossy(&answer))
}

#[cfg(not(target_os = "macos"))]
fn as_root(change: Change, _: &Path, _: &str) -> Result<Outcome, String> {
    Err(format!(
        "Only the macOS app can {} the service.",
        change.argument()
    ))
}

/// Reads what the script prints. There is no exit code to go by.
#[cfg(any(test, target_os = "macos"))]
fn outcome(answer: &str) -> Result<Outcome, String> {
    let answer = answer.trim();
    if answer == "done" {
        return Ok(Outcome::Done);
    }
    let reason = answer.strip_prefix("failed ");
    Err(reason
        .unwrap_or("The setup stopped halfway. Try again.")
        .to_owned())
}

/// `/Applications/Ekorre.app`, when this program runs from inside one.
fn app() -> Option<PathBuf> {
    app_of(&std::env::current_exe().ok()?.canonicalize().ok()?)
}

fn app_of(program: &Path) -> Option<PathBuf> {
    let folder = program.parent()?;
    let app = folder.parent()?.parent()?;
    (folder.ends_with("Contents/MacOS") && app.extension()? == "app").then(|| app.to_owned())
}

/// The hash of the code signature that this process runs under. It covers this program and the seal
/// over the rest of the app.
///
/// The first command reads the file, which may be another one by now. The second asks macOS about
/// the process, and fails unless both are the same. With `+` before the number it would look at the
/// process alone, but then `codesign` takes no requirement.
fn running_hash(app: &Path) -> Option<String> {
    const CODESIGN: &str = "/usr/bin/codesign";
    let shown = Command::new(CODESIGN)
        .args(["--display", "--verbose=3"])
        .arg(app)
        .output()
        .ok()?;
    let hash = hash_in(&String::from_utf8_lossy(&shown.stderr))?;
    let is_running = Command::new(CODESIGN)
        .args(["--verify", "-R", &format!("=cdhash H\"{hash}\"")])
        .arg(std::process::id().to_string())
        .output()
        .ok()?
        .status
        .success();
    is_running.then_some(hash)
}

fn hash_in(description: &str) -> Option<String> {
    let hash = description
        .lines()
        .find_map(|line| line.strip_prefix("CDHash="))?;
    let is_hash = hash.len() == 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_hash.then(|| hash.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_program_inside_an_app_can_set_up_the_service() {
        let app = |path: &str| app_of(Path::new(path));
        assert_eq!(
            app("/Applications/It's \"mine\".app/Contents/MacOS/ekorre-ui"),
            Some("/Applications/It's \"mine\".app".into())
        );
        assert_eq!(app("/usr/local/bin/ekorre-ui"), None);
        assert_eq!(app("/src/target/debug/ekorre-ui"), None);
        assert_eq!(app("/tmp/Contents/MacOS/ekorre-ui"), None);
    }

    #[test]
    fn an_app_that_is_soon_gone_has_to_move_first() {
        for borrowed in [
            "/Volumes/Ekorre/Ekorre.app",
            "/private/var/folders/x1/y2/T/AppTranslocation/4C6E-11/d/Ekorre.app",
        ] {
            assert_eq!(Setup::of(Path::new(borrowed)), Setup::MoveFirst);
        }
        assert!(matches!(
            Setup::of(Path::new("/Applications/Ekorre.app")),
            Setup::Ready { .. }
        ));
    }

    #[test]
    fn a_setup_that_stops_halfway_is_not_a_success() {
        assert_eq!(outcome("done\n"), Ok(Outcome::Done));
        assert_eq!(
            outcome("failed It did not start. Try again.\n"),
            Err("It did not start. Try again.".to_owned())
        );
        for broken in ["", "sh: killed\n"] {
            assert!(outcome(broken).unwrap_err().contains("stopped halfway"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_newer_app_takes_the_place_of_the_old_one() {
        let folder = tempfile::tempdir().unwrap();
        let make = |path: &str, version: &str| {
            let app = folder.path().join(path);
            fs::create_dir_all(app.join("Contents")).unwrap();
            fs::write(app.join("Contents/version"), version).unwrap();
            app
        };
        let app = make("Applications/Ekorre.app", "old");
        let new = make("update/Ekorre.app", "new");
        // What an update left that was cut short.
        make("Applications/.Ekorre-new.app", "half");
        make("Applications/.Ekorre-old.app", "older");
        fs::write(app.join("Contents/gone-in-the-new-one"), "").unwrap();

        swap(&new, &app).unwrap();
        assert_eq!(fs::read(app.join("Contents/version")).unwrap(), b"new");
        assert!(!app.join("Contents/gone-in-the-new-one").exists());
        // The update of the service can still fail.
        put_back(&app).unwrap();
        assert_eq!(fs::read(app.join("Contents/version")).unwrap(), b"old");
        assert!(app.join("Contents/gone-in-the-new-one").exists());
        let left = fs::read_dir(folder.path().join("Applications")).unwrap();
        assert_eq!(left.count(), 1);
        put_back(&app).unwrap();
        assert_eq!(fs::read(app.join("Contents/version")).unwrap(), b"old");

        assert!(swap(&folder.path().join("missing"), &app).is_err());
        assert_eq!(fs::read(app.join("Contents/version")).unwrap(), b"old");
    }

    #[test]
    fn only_a_real_hash_gets_into_the_requirement() {
        let hash = "0123456789abcdef0123456789abcdef01234567";
        let described = format!("Identifier=dev.micr.ekorre\nCDHash={hash}\nSignature=adhoc\n");
        assert_eq!(hash_in(&described), Some(hash.to_owned()));
        assert_eq!(hash_in("CDHash=\" or true"), None);
        assert_eq!(hash_in("code object is not signed at all"), None);
    }
}
