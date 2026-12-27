//! Fetches a newer release, checks who signed it and installs it with the installer of the system.
//!
//! What starts here runs with every right on this machine. So the client says only "now": the daemon
//! itself finds the version, takes nothing that the key in this program did not sign, and keeps the
//! file where only administrators can write.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use ekorre_core::ipc::IpcError;
use ekorre_net::{Connector, Road, SessionUser};
use minisign_verify::{PublicKey, Signature};
use ring::digest::{Context, SHA256};
use tokio::{io::AsyncWrite, process::Command};
use tracing::{info, warn};
use uuid::Uuid;

use crate::store::{failed, invalid};

/// The public half of the key that signs the checksums of every release.
const RELEASE_KEY: &str = include_str!("../../../packaging/update.pub");
const SUMS: &str = "SHA256SUMS.txt";
const SIGNATURE: &str = "SHA256SUMS.txt.minisig";
const MAX_TEXT_BYTES: u64 = 64 * 1024;
/// Several times the size of any package today.
const MAX_PACKAGE_BYTES: u64 = 256 * 1024 * 1024;
/// A daemon that is about to stop does so well within this.
const STOP_LIMIT: Duration = Duration::from_secs(3);
/// What the installer said, for the reason when it fails.
const LOG: &str = "update.log";
/// The start of the names of packages that are not checked yet.
const PART: &str = "update-part-";

/// Whose releases count, and how this copy of Ekorre takes them.
pub struct Updates {
    /// A minisign public key, with its comment.
    pub key: String,
    /// `None` when something else put Ekorre here and has to update it, such as Scoop.
    pub installer: Option<Installer>,
}

impl Updates {
    pub fn of_this_service() -> Self {
        Self {
            key: RELEASE_KEY.to_owned(),
            installer: Installer::of_this_service(),
        }
    }
}

/// One way to install a release.
#[derive(Clone, Copy)]
pub struct Installer {
    /// The name of the package among the files of a release.
    pub package: fn(version: &str) -> String,
    /// The name of the package while it waits in the folder of the daemon.
    pub saved_as: &'static str,
    /// Gives the desktop app that the user's window must put in place itself. Only macOS has one.
    pub unpack: fn(package: &Path) -> io::Result<Option<PathBuf>>,
    /// Replaces the service. It must outlive the daemon, which it stops.
    pub command: fn(ready: &Ready, user: &SessionUser) -> io::Result<Command>,
}

/// A package that was checked.
pub struct Package {
    pub version: String,
    pub path: PathBuf,
}

/// A release that waits for its installation.
pub struct Ready {
    pub version: String,
    pub package: PathBuf,
    pub app: Option<PathBuf>,
}

/// Fetches the newest release and checks it.
pub async fn download(
    connector: &Connector,
    road: &Road,
    key: &str,
    installer: Installer,
    folder: &Path,
) -> Result<Package, IpcError> {
    let unanswered = |error: io::Error| {
        warn!(kind = %error.kind(), "the download of an update failed");
        no_answer(road)
    };
    let latest = connector.latest_release(road).await;
    let version = latest.map_err(unanswered)?;
    if !is_newer(&version) {
        return Err(invalid("Ekorre is already up to date."));
    }
    let text = async |name| {
        let mut text = Vec::new();
        let file = connector.release_file(road, &version, name, MAX_TEXT_BYTES, &mut text);
        file.await.map(|()| text)
    };
    let sums = text(SUMS).await.map_err(unanswered)?;
    let signature = text(SIGNATURE).await.map_err(unanswered)?;
    let name = (installer.package)(&version);
    let expected = signed_sum(key, &version, &sums, &signature, &name).ok_or_else(|| {
        warn!("the signature of an update is wrong");
        failed("The update is not signed by Ekorre, so it was not installed.")
    })?;

    // A try that was cancelled can still write for a moment, so no two tries share a file. Only a
    // package that was checked gets the name that is installed.
    let part = Part(folder.join(format!("{PART}{}", Uuid::new_v4())));
    let unsaved = |error: io::Error| {
        warn!(kind = %error.kind(), "an update could not be saved");
        failed("The update could not be saved. Check that there is enough free disk space.")
    };
    let file = tokio::fs::File::create(&part.0).await.map_err(unsaved)?;
    let mut file = Hashed {
        file,
        hash: Context::new(&SHA256),
    };
    connector
        .release_file(road, &version, &name, MAX_PACKAGE_BYTES, &mut file)
        .await
        .map_err(unanswered)?;
    // Before anything starts it. Windows runs no program that is open for writing.
    file.file.sync_all().await.map_err(unsaved)?;
    drop(file.file);
    if hex(file.hash.finish().as_ref()) != expected {
        warn!("the checksum of an update is wrong");
        return Err(failed("The download was damaged. Try again."));
    }
    let path = folder.join(installer.saved_as);
    fs::rename(&part.0, &path).map_err(unsaved)?;
    Ok(Package { version, path })
}

/// Must run to its end, because a second one would use the same folder.
pub async fn unpack(installer: Installer, package: Package) -> Result<Ready, IpcError> {
    let Package { version, path } = package;
    let from = path.clone();
    let unpacked = tokio::task::spawn_blocking(move || (installer.unpack)(&from)).await;
    let app = unpacked
        .map_err(io::Error::other)
        .flatten()
        .map_err(|error| {
            warn!(%error, "an update could not be unpacked");
            failed("The update could not be unpacked. Try again.")
        })?;
    info!(version, "an update is ready");
    Ok(Ready {
        version,
        package: path,
        app,
    })
}

/// Runs the installer. When it works it ends this program, so only the reason for a failure returns.
pub async fn install(
    installer: Installer,
    ready: Ready,
    user: SessionUser,
    folder: PathBuf,
) -> String {
    info!(version = ready.version, "installing an update");
    let log = folder.join(LOG);
    let run = async {
        // A pipe would break when the daemon stops, and take the installer with it.
        let output = fs::File::create(&log)?;
        let mut command = (installer.command)(&ready, &user)?;
        command
            .stdin(Stdio::null())
            .stdout(output.try_clone()?)
            .stderr(output);
        command.status().await
    };
    let ended = run.await;
    // systemd ends the daemon and `systemd-run` at the same moment, and that is no failure.
    tokio::time::sleep(STOP_LIMIT).await;
    match ended {
        Ok(status) => warn!(%status, "the installer of an update ended too early"),
        Err(error) => warn!(kind = %error.kind(), "the installer of an update did not start"),
    }
    let said = fs::read(&log).unwrap_or_default();
    let said = String::from_utf8_lossy(&said);
    let last = said.lines().rev().find(|line| !line.trim().is_empty());
    match last {
        // `service.sh` puts this before its reasons.
        Some(line) => format!(
            "The installer said: {}",
            line.strip_prefix("failed ").unwrap_or(line).trim()
        ),
        None => "The installer stopped before it was done.".to_owned(),
    }
}

/// Deletes what an earlier update left behind.
pub fn clean_up(updates: &Updates, folder: &Path) {
    if let Some(installer) = updates.installer {
        // Windows still runs the installer that started this daemon. The next start deletes it.
        let _ = fs::remove_file(folder.join(installer.saved_as));
    }
    for file in fs::read_dir(folder).into_iter().flatten().flatten() {
        if file.file_name().to_string_lossy().starts_with(PART) {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// The checksum of `name`, if `key` signed the list for exactly this version. Otherwise someone could
/// offer an old release, with its real signature, as a new one.
fn signed_sum(
    key: &str,
    version: &str,
    sums: &[u8],
    signature: &[u8],
    name: &str,
) -> Option<String> {
    let key = PublicKey::decode(key).ok()?;
    let signature = Signature::decode(std::str::from_utf8(signature).ok()?).ok()?;
    key.verify(sums, &signature, false).ok()?;
    if signature.trusted_comment() != format!("ekorre-release:v{version}") {
        return None;
    }
    std::str::from_utf8(sums).ok()?.lines().find_map(|line| {
        let (sum, file) = line.split_once("  ")?;
        (file == name).then(|| sum.to_owned())
    })
}

/// Why GitHub could not be asked, for the person who wanted it.
pub fn no_answer(road: &Road) -> IpcError {
    failed(match road {
        Road::Proxy(_) => "GitHub gave no answer through your proxy.",
        Road::Direct => "GitHub gave no answer. Check your internet connection.",
    })
}

fn is_newer(release: &str) -> bool {
    let numbers = |version: &str| -> Vec<u32> {
        let numbers: Result<_, _> = version.split('.').map(str::parse).collect();
        numbers.unwrap_or_default()
    };
    numbers(release) > numbers(env!("CARGO_PKG_VERSION"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A package that is not checked yet. It goes when nobody needs it any more, also when a change of the
/// connection ends the download. After the check it has another name, and then this does nothing.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Hashes what goes into the file on its way there.
struct Hashed {
    file: tokio::fs::File,
    hash: Context,
}

impl AsyncWrite for Hashed {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        bytes: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        let written = std::pin::Pin::new(&mut self.file).poll_write(cx, bytes);
        if let std::task::Poll::Ready(Ok(length)) = &written {
            self.hash.update(&bytes[..*length]);
        }
        written
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.file).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.file).poll_shutdown(cx)
    }
}

#[cfg(target_os = "linux")]
impl Installer {
    /// Only the .deb. Someone who unpacked the archive, or another package manager, chose where the
    /// files are.
    fn of_this_service() -> Option<Self> {
        let is_ours = std::env::current_exe()
            .is_ok_and(|path| path == Path::new("/usr/bin/ekorred"))
            && Path::new("/var/lib/dpkg/info/ekorre.list").exists()
            && Path::new("/run/systemd/system").exists();
        is_ours.then_some(Self {
            package: |version| {
                let arch = if cfg!(target_arch = "aarch64") {
                    "arm64"
                } else {
                    "amd64"
                };
                format!("ekorre-{version}-linux-{arch}.deb")
            },
            saved_as: "update.deb",
            unpack: |_| Ok(None),
            command: |ready, _| {
                // A unit of its own, because the daemon may change little on this system and because
                // systemd ends everything that belongs to a service together with it.
                let mut command = Command::new("systemd-run");
                command
                    .args(["--quiet", "--collect", "--wait", "--pipe"])
                    .args(["--unit=ekorre-update", "/bin/sh", "-c"])
                    .arg(r#"dpkg --install "$1" && systemctl restart ekorred"#)
                    .arg("sh")
                    .arg(&ready.package);
                Ok(command)
            },
        })
    }
}

#[cfg(windows)]
impl Installer {
    /// Only what `Setup.exe` installed. The portable files and Scoop have no `Uninstall.exe`.
    fn of_this_service() -> Option<Self> {
        let folder = install_folder().ok()?;
        folder.join("Uninstall.exe").is_file().then_some(Self {
            package: |version| {
                let arch = if cfg!(target_arch = "aarch64") {
                    "arm64"
                } else {
                    "x64"
                };
                format!("ekorre-{version}-windows-{arch}-Setup.exe")
            },
            saved_as: "update.exe",
            unpack: |_| Ok(None),
            command: |ready, _| {
                let mut command = Command::new(&ready.package);
                command.args(["/S", "/UPDATE"]);
                // NSIS wants this one last and without quotes, also around spaces.
                let mut folder = std::ffi::OsString::from("/D=");
                folder.push(install_folder()?);
                command.raw_arg(folder);
                Ok(command)
            },
        })
    }
}

#[cfg(windows)]
fn install_folder() -> io::Result<PathBuf> {
    let program = std::env::current_exe()?;
    let folder = program.parent().ok_or(io::ErrorKind::NotFound)?;
    Ok(folder.to_owned())
}

#[cfg(target_os = "macos")]
impl Installer {
    fn of_this_service() -> Option<Self> {
        const SERVICE: &str = "/Library/Application Support/Ekorre/bin/ekorred";
        /// The window runs this one too, behind the password prompt.
        const SCRIPT: &str = include_str!("../../../packaging/macos/service.sh");
        let is_ours = std::env::current_exe().is_ok_and(|path| path == Path::new(SERVICE));
        is_ours.then_some(Self {
            package: |version| {
                let arch = if cfg!(target_arch = "aarch64") {
                    "arm64"
                } else {
                    "x64"
                };
                format!("ekorre-{version}-macos-{arch}.dmg")
            },
            saved_as: "update.dmg",
            unpack: |package| take_app(package).map(Some),
            command: |ready, user| {
                let app = ready.app.as_ref().ok_or(io::ErrorKind::NotFound)?;
                let mut command = Command::new("/bin/sh");
                command
                    .arg("-c")
                    // The script wants the hash of the app that it may take. Only root can change
                    // this copy, and it came out of the signed image.
                    .arg(
                        r#"hash=$(codesign --display --verbose=3 "$2" 2>&1 | sed -n 's/^CDHash=//p')
                        exec /bin/sh -c "$1" sh install "$2" "$3" "$hash""#,
                    )
                    .arg("sh")
                    .arg(SCRIPT)
                    .arg(app)
                    .arg(user.0.to_string())
                    // launchd ends the whole group of a service that stops.
                    .process_group(0);
                Ok(command)
            },
        })
    }
}

/// Copies the app out of the image to where every user can read it and only root can write.
#[cfg(target_os = "macos")]
fn take_app(package: &Path) -> io::Result<PathBuf> {
    fn run(program: &str, arguments: &[&std::ffi::OsStr]) -> io::Result<()> {
        let output = std::process::Command::new(program)
            .args(arguments)
            .stdin(Stdio::null())
            .output()?;
        if output.status.success() {
            return Ok(());
        }
        let reason = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        Err(io::Error::other(format!("{program}: {reason}")))
    }

    // Beside the socket. macOS empties it at every start.
    let folder = Path::new("/var/run/ekorre/update");
    if folder.exists() {
        fs::remove_dir_all(folder)?;
    }
    fs::create_dir_all(folder)?;
    let mount = package.with_extension("mount");
    fs::create_dir_all(&mount)?;
    let app = folder.join("Ekorre.app");
    run(
        "/usr/bin/hdiutil",
        &[
            "attach".as_ref(),
            "-nobrowse".as_ref(),
            "-readonly".as_ref(),
            "-noautoopen".as_ref(),
            "-mountpoint".as_ref(),
            mount.as_ref(),
            package.as_ref(),
        ],
    )?;
    let copied = run(
        "/bin/cp",
        &[
            "-RX".as_ref(),
            mount.join("Ekorre.app").as_ref(),
            app.as_ref(),
        ],
    );
    run(
        "/usr/bin/hdiutil",
        &["detach".as_ref(), "-force".as_ref(), mount.as_ref()],
    )?;
    let _ = fs::remove_dir(&mount);
    copied.map(|()| app)
}

#[cfg(test)]
mod tests {
    use super::*;

    // `minisign -G -W`, then `minisign -S -t "ekorre-release:v9.10.2"` over `SUMS_TEXT`.
    const KEY: &str = include_str!("../tests/daemon/update/test.pub");
    const SUMS_TEXT: &[u8] = include_bytes!("../tests/daemon/update/SHA256SUMS.txt");
    const SIGNED: &[u8] = include_bytes!("../tests/daemon/update/SHA256SUMS.txt.minisig");

    fn sum(key: &str, version: &str, sums: &[u8], name: &str) -> Option<String> {
        signed_sum(key, version, sums, SIGNED, name)
    }

    #[test]
    fn only_a_list_that_the_key_signed_for_this_version_counts() {
        const NAME: &str = "ekorre-9.10.2-test.sh";
        let found = sum(KEY, "9.10.2", SUMS_TEXT, NAME).unwrap();
        assert_eq!(found.len(), 64);

        // The real key did not sign this one.
        assert_eq!(sum(RELEASE_KEY, "9.10.2", SUMS_TEXT, NAME), None);
        // An old release that calls itself a new one.
        assert_eq!(sum(KEY, "9.10.3", SUMS_TEXT, NAME), None);
        let changed = [SUMS_TEXT, b"\n"].concat();
        assert_eq!(sum(KEY, "9.10.2", &changed, NAME), None);
        assert_eq!(sum(KEY, "9.10.2", SUMS_TEXT, "test.sh"), None);
    }

    #[test]
    fn the_key_of_the_releases_is_a_key() {
        assert!(PublicKey::decode(RELEASE_KEY).is_ok());
    }

    #[test]
    fn only_a_higher_version_is_newer() {
        assert!(is_newer("999.0.0"));
        assert!(!is_newer(env!("CARGO_PKG_VERSION")));
        assert!(!is_newer("0.0.99"));
    }
}
