//! Per-launch proxy settings. Only the desktop user starts programs.
use ekorre_core::ipc::Lease;
use std::{
    env, fs, io,
    net::{Ipv4Addr, TcpListener},
    path::PathBuf,
    process::{Child, Command},
    sync::Arc,
    time::Duration,
};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::TcpStream,
    time::timeout,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browser {
    Chrome,
    Edge,
    Chromium,
    Firefox,
}

impl Browser {
    pub fn name(self) -> &'static str {
        match self {
            Self::Chrome => "Google Chrome",
            Self::Edge => "Microsoft Edge",
            Self::Chromium => "Chromium",
            Self::Firefox => "Firefox",
        }
    }
    pub const ALL: [Self; 4] = [Self::Chrome, Self::Edge, Self::Chromium, Self::Firefox];

    pub fn art(self) -> &'static [u8] {
        match self {
            Self::Chrome => include_bytes!("../../../assets/icons/ui/chrome.svg"),
            Self::Chromium => include_bytes!("../../../assets/icons/ui/chromium.svg"),
            Self::Edge => include_bytes!("../../../assets/icons/ui/edge.svg"),
            Self::Firefox => include_bytes!("../../../assets/icons/ui/firefox.svg"),
        }
    }

    pub fn installed() -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|kind| kind.executable().is_ok())
            .collect()
    }

    fn executable(self) -> io::Result<PathBuf> {
        #[cfg(windows)]
        let mut paths = {
            let suffix = match self {
                Self::Chrome => r"Google\Chrome\Application\chrome.exe",
                Self::Edge => r"Microsoft\Edge\Application\msedge.exe",
                Self::Chromium => r"Chromium\Application\chrome.exe",
                Self::Firefox => r"Mozilla Firefox\firefox.exe",
            };
            ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
                .into_iter()
                .filter_map(env::var_os)
                .map(move |dir| PathBuf::from(dir).join(suffix))
        };
        #[cfg(target_os = "macos")]
        let mut paths = {
            let name = self.name();
            let binary = if self == Self::Firefox {
                "firefox"
            } else {
                name
            };
            [
                Some(PathBuf::from("/Applications")),
                env::var_os("HOME").map(|p| PathBuf::from(p).join("Applications")),
            ]
            .into_iter()
            .flatten()
            .map(move |dir| dir.join(format!("{name}.app/Contents/MacOS/{binary}")))
        };
        #[cfg(not(any(windows, target_os = "macos")))]
        let path = env::var_os("PATH").unwrap_or_default();
        #[cfg(not(any(windows, target_os = "macos")))]
        let mut paths = env::split_paths(&path).flat_map(|dir| {
            let names: &[&str] = match self {
                Self::Chrome => &["google-chrome", "google-chrome-stable"],
                Self::Edge => &["microsoft-edge", "microsoft-edge-stable"],
                Self::Chromium => &["chromium", "chromium-browser"],
                Self::Firefox => &["firefox", "firefox-esr"],
            };
            names.iter().map(move |name| dir.join(name))
        });
        paths
            .find(|p| p.is_absolute() && p.is_file())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("{} was not found.", self.name()),
                )
            })
    }

    fn command(self, executable: PathBuf, profile: &TempDir, port: u16) -> io::Result<Command> {
        let mut command = Command::new(executable);
        if self == Self::Firefox {
            fs::write(
                profile.path().join("user.js"),
                format!(
                    r#"user_pref("network.proxy.type", 1);
user_pref("network.proxy.socks", "127.0.0.1");
user_pref("network.proxy.socks_port", {port});
user_pref("network.proxy.socks_version", 5);
user_pref("network.proxy.socks_remote_dns", true);
user_pref("network.proxy.failover_direct", false);
user_pref("network.dns.disablePrefetch", true);
user_pref("network.trr.mode", 5);
user_pref("media.peerconnection.enabled", false);
"#
                ),
            )?;
            command
                .args(["--no-remote", "--profile"])
                .arg(profile.path());
        } else {
            let mut dir = std::ffi::OsString::from("--user-data-dir=");
            dir.push(profile.path());
            command
                .arg(dir)
                .arg(format!("--proxy-server=socks5://127.0.0.1:{port}"))
                .args([
                    "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
                    "--disable-quic",
                    "--webrtc-ip-handling-policy=disable_non_proxied_udp",
                    "--disable-background-mode",
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--new-window",
                ]);
        }
        command.arg("about:blank");
        Ok(command)
    }
}

pub enum Target {
    Browser(Browser),
    App(PathBuf),
}

fn app_command(path: PathBuf, lease: &Lease) -> io::Result<Command> {
    if !path.is_absolute()
        || !path.is_file()
        || (cfg!(windows)
            && !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))
    {
        return Err(io::Error::other("Choose an executable app file."));
    }
    let mut command = Command::new(path);
    let server = format!(
        "{}:{}@{}:{}",
        lease.username,
        lease.password.expose(),
        lease.host,
        lease.port
    );
    for key in ["http_proxy", "https_proxy", "HTTP_PROXY", "HTTPS_PROXY"] {
        command.env(key, format!("http://{server}"));
    }
    for key in ["all_proxy", "ALL_PROXY"] {
        command.env(key, format!("socks5h://{server}"));
    }
    command.env_remove("no_proxy").env_remove("NO_PROXY");
    Ok(command)
}

pub struct Launch {
    child: Child,
    browser: Option<(TempDir, TcpListener, tokio::runtime::Runtime)>,
}

impl Launch {
    pub fn start(target: Target, lease: &Lease) -> io::Result<Self> {
        let (mut command, browser) = match target {
            Target::App(path) => (app_command(path, lease)?, None),
            Target::Browser(kind) => {
                let profile = tempfile::Builder::new().prefix("ekorre-").tempdir()?;
                let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
                socket.set_nonblocking(true)?;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                (
                    kind.command(kind.executable()?, &profile, socket.local_addr()?.port())?,
                    Some((profile, socket, runtime)),
                )
            }
        };
        let child = command.spawn()?;
        Ok(Self { child, browser })
    }

    pub fn wait(mut self, lease: Lease) -> io::Result<()> {
        if let Some((_profile, socket, runtime)) = self.browser {
            runtime.block_on(async {
                let listener = tokio::net::TcpListener::from_std(socket)?;
                let login = Arc::new(lease);
                let mut tasks = tokio::task::JoinSet::new();
                loop {
                    if let Some(status) = self.child.try_wait()? {
                        return if status.success() {
                            Ok(())
                        } else {
                            Err(io::Error::other("The browser exited with an error."))
                        };
                    }
                    while tasks.try_join_next().is_some() {}
                    if tasks.len() >= 256 {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                    if let Ok(incoming) =
                        timeout(Duration::from_millis(250), listener.accept()).await
                    {
                        let (socket, _) = incoming?;
                        tasks.spawn(relay(socket, login.clone()));
                    }
                }
            })
        } else {
            self.child.wait().map(|_| ())
        }
    }
}

// Chromium cannot authenticate SOCKS5. Translate just the greeting, then let
// the daemon parse the target and carry the connection. Never offer UDP.
async fn relay(mut browser: TcpStream, lease: Arc<Lease>) -> io::Result<()> {
    let mut proxy = timeout(Duration::from_secs(10), async {
        let reject = || io::Error::other("SOCKS negotiation failed");
        if browser.read_u8().await? != 5 {
            return Err(reject());
        }
        let mut methods = vec![0; browser.read_u8().await? as usize];
        browser.read_exact(&mut methods).await?;
        if !methods.contains(&0) {
            return Err(reject());
        }
        browser.write_all(&[5, 0]).await?;
        let mut request = [0; 3];
        browser.read_exact(&mut request).await?;
        if request != [5, 1, 0] {
            return Err(reject());
        }
        let mut proxy = TcpStream::connect((lease.host, lease.port)).await?;
        proxy.write_all(&[5, 1, 2]).await?;
        if proxy.read_u16().await? != 0x0502 {
            return Err(reject());
        }
        proxy.write_u8(1).await?;
        for field in [lease.username.as_str(), lease.password.expose()] {
            proxy
                .write_u8(field.len().try_into().map_err(|_| reject())?)
                .await?;
            proxy.write_all(field.as_bytes()).await?;
        }
        if proxy.read_u16().await? != 0x0100 {
            return Err(reject());
        }
        proxy.write_all(&request).await?;
        Ok(proxy)
    })
    .await??;
    copy_bidirectional(&mut browser, &mut proxy).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ekorre_core::Secret;

    fn lease(port: u16) -> Lease {
        Lease {
            id: uuid::Uuid::new_v4(),
            country: "SE".parse().unwrap(),
            host: Ipv4Addr::LOCALHOST.into(),
            port,
            username: "ekorre".into(),
            password: Secret::new("test"),
        }
    }

    #[test]
    fn chromium_profiles_block_non_proxied_webrtc_udp() {
        // The similarly named force-webrtc switch left STUN enabled in Chromium 159.
        let policy = "--webrtc-ip-handling-policy=disable_non_proxied_udp";
        for browser in [Browser::Chrome, Browser::Edge, Browser::Chromium] {
            let profile = tempfile::tempdir().unwrap();
            let command = browser
                .command(browser.name().into(), &profile, 1080)
                .unwrap();
            assert!(command.get_args().any(|arg| arg == policy));
        }
    }

    #[test]
    fn firefox_disables_webrtc_in_the_temporary_profile() {
        let profile = tempfile::tempdir().unwrap();
        Browser::Firefox
            .command("firefox".into(), &profile, 1080)
            .unwrap();
        let prefs = fs::read_to_string(profile.path().join("user.js")).unwrap();
        assert!(prefs.contains(r#"user_pref("media.peerconnection.enabled", false);"#));
    }

    #[test]
    fn only_the_child_gets_the_local_lease() {
        let command = app_command(env::current_exe().unwrap(), &lease(1080)).unwrap();
        let vars: std::collections::BTreeMap<_, _> = command
            .get_envs()
            .map(|(key, value)| {
                (
                    key.to_string_lossy().to_lowercase(),
                    value.and_then(|v| v.to_str()),
                )
            })
            .collect();
        assert_eq!(
            vars["https_proxy"],
            Some("http://ekorre:test@127.0.0.1:1080")
        );
        assert_eq!(
            vars["all_proxy"],
            Some("socks5h://ekorre:test@127.0.0.1:1080")
        );
        assert_eq!(vars["no_proxy"], None);
        assert!(command.get_args().next().is_none());
    }

    #[test]
    fn the_browser_supplies_a_hostname_and_only_the_daemon_gets_credentials() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            timeout(Duration::from_secs(3), async {
                let daemon = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let local = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let login = lease(daemon.local_addr().unwrap().port());
                let mut client = TcpStream::connect(local.local_addr().unwrap())
                    .await
                    .unwrap();
                let task = tokio::spawn(relay(local.accept().await.unwrap().0, Arc::new(login)));
                client.write_all(&[5, 1, 0]).await.unwrap();
                assert_eq!(client.read_u16().await.unwrap(), 0x0500);
                let connect = b"\x05\x01\x00\x03\x09site.test\x01\xbb";
                client.write_all(connect).await.unwrap();
                let (mut peer, _) = daemon.accept().await.unwrap();
                let mut greeting = [0; 3];
                peer.read_exact(&mut greeting).await.unwrap();
                assert_eq!(greeting, [5, 1, 2]);
                peer.write_all(&[5, 2]).await.unwrap();
                let mut login = [0; 13];
                peer.read_exact(&mut login).await.unwrap();
                assert_eq!(&login, b"\x01\x06ekorre\x04test");
                peer.write_all(&[1, 0]).await.unwrap();
                let mut request = [0; 16];
                peer.read_exact(&mut request).await.unwrap();
                assert_eq!(&request, connect);
                peer.write_all(b"response").await.unwrap();
                drop(peer);
                let mut response = Vec::new();
                client.read_to_end(&mut response).await.unwrap();
                assert_eq!(response, b"response");
                drop(client);
                task.await.unwrap().unwrap();
            })
            .await
            .unwrap()
        });
    }
}
