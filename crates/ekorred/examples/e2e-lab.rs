//! The desktop half of `scripts/test-e2e.sh`. It runs the compiled `ekorred-dev`, `ekorre`,
//! `ekorre-ui` and `ekorre-nmh` together, and looks at them only from the outside: exit codes, JSON,
//! files, and what the window shows.
//!
//! This program holds what is outside the machine: one proxy server of each kind, and the web
//! service that tells a proxy its exit address. A check that fails panics, and that ends every
//! program that the lab started.

#[cfg(not(unix))]
fn main() {
    eprintln!("e2e-lab runs on Unix only");
}

#[cfg(unix)]
fn main() {
    unix::main();
}

#[cfg(unix)]
mod unix {
    use std::{
        fs::{self, File},
        io::{BufRead, BufReader, Write},
        net::SocketAddr,
        os::unix::{fs::PermissionsExt, net::UnixStream},
        path::{Path, PathBuf},
        process::{Child, Command, Stdio},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        thread::sleep,
        time::{Duration, Instant},
    };

    use ekorre_core::{
        BlockReason, Check, CountryVerdict, Mode, PortCheck, ProbeReport, Protection, Settings,
        TunnelState, UpstreamFailure,
        ipc::{Response, Status},
    };
    use ekorre_net::testing::{
        ProxyKind, TestProxy, exit_service, fixture, release_service, udp_responder,
    };
    use serde_json::{Value, json};
    use tokio::{
        io::copy_bidirectional,
        net::{TcpListener, TcpStream},
    };

    const PASSWORD: &str = "s3cret-pw";
    /// Where the check for an update goes.
    const RELEASES: &str = "github.com:443";
    /// The window looks for a daemon every three seconds, and a connection takes far less.
    const PATIENCE: Duration = Duration::from_secs(10);

    /// The test database puts 192.0.2.0/24 and 2001:db8::/32 in Sweden, 198.51.100.0/24 in Germany, and
    /// knows no other address.
    struct World {
        /// SOCKS5 with UDP. Imported without a country, so a probe has to find it.
        swedish: TestProxy,
        german: TestProxy,
        /// TLS to the proxy itself. Its exit is in no database.
        french: TestProxy,
        /// SOCKS4a, which has no password. Its exit is really in Sweden.
        dutch: TestProxy,
        /// The gateway of an account. The country is part of the username.
        norwegian: TestProxy,
        /// Stands in for GitHub, with and without a proxy.
        github: SocketAddr,
        /// How often someone reached it, whichever way.
        github_visits: Arc<AtomicUsize>,
    }

    impl World {
        async fn start() -> Self {
            let any: SocketAddr = "127.0.0.1:0".parse().unwrap();
            let start = async |kind, username, exit: &str| {
                let proxy = TestProxy::start(kind, Some((username, PASSWORD))).await;
                proxy
                    .route(
                        "exit.test:443",
                        exit_service(any, exit.parse().unwrap()).await,
                    )
                    .route("9.9.9.9:53", udp_responder().await);
                proxy
            };
            let (github, github_visits) = counted(release_service("9.10.2").await).await;
            let world = Self {
                github,
                github_visits,
                swedish: start(ProxyKind::Socks5, "alice", "192.0.2.24").await,
                german: start(ProxyKind::Http, "bob", "198.51.100.24").await,
                french: start(ProxyKind::Https, "claire", "203.0.113.24").await,
                dutch: start(ProxyKind::Socks4, "dirk", "2001:db8::24").await,
                norwegian: start(ProxyKind::Http, "erik-no", "203.0.113.25").await,
            };
            world.german.refuse_port(993);
            world.swedish.route(RELEASES, github);
            world
        }
    }

    /// Passes connections on to `server` and counts them.
    async fn counted(server: SocketAddr) -> (SocketAddr, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let visits = Arc::new(AtomicUsize::new(0));
        let count = Arc::clone(&visits);
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut server = TcpStream::connect(server).await?;
                    copy_bidirectional(&mut client, &mut server).await
                });
            }
        });
        (address, visits)
    }

    pub(super) fn main() {
        let mut arguments = std::env::args_os().skip(1).map(PathBuf::from);
        let (Some(programs), Some(folder)) = (arguments.next(), arguments.next()) else {
            panic!("run scripts/test-e2e.sh");
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let world = runtime.block_on(World::start());
        let mut lab = Lab::new(programs, folder);

        let mut window = lab.open_window();
        window.shows("The Ekorre service is not running");
        let ran = lab.run(&["status"], "");
        assert_eq!(ran.code, 3, "{ran:?}");
        passed("without a daemon the CLI ends with 3 and the window says so");

        lab.start_daemon(world.github);
        window.shows("Disconnected");
        window.shows("Add a proxy to pick a country.");
        passed("the window finds the daemon by itself");

        lab.fills_the_inventory(&world);
        lab.probes_every_proxy(&world, &mut window);
        lab.finds_an_update_once_a_day(&world, &mut window);
        lab.connects_through_every_kind(&world, &mut window);
        lab.changes_the_mode(&mut window);
        lab.signs_in_to_a_network(&world, &mut window);
        lab.moves_the_configuration();
        window.changes_settings(&lab);
        window.links_the_browser(&lab);
        window.connects_and_disconnects(&lab);
        lab.survives_a_crash(&world, &mut window);
        window.quit();
    }

    fn passed(what: &str) {
        println!("ok: {what}");
    }

    fn wait<T>(what: &str, mut attempt: impl FnMut() -> Option<T>) -> T {
        let start = Instant::now();
        while start.elapsed() < PATIENCE {
            if let Some(found) = attempt() {
                return found;
            }
            sleep(Duration::from_millis(20));
        }
        panic!("waited {PATIENCE:?} until {what}");
    }

    /// A program that ends with the lab.
    struct Program(Child);

    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[derive(Debug)]
    struct Ran {
        code: i32,
        out: String,
        err: String,
    }

    struct Lab {
        /// Where Cargo put the programs.
        programs: PathBuf,
        folder: PathBuf,
        daemon: Option<Program>,
    }

    impl Lab {
        fn new(programs: PathBuf, folder: PathBuf) -> Self {
            // A Firefox that has run once, so that `ekorre-nmh` finds it.
            fs::create_dir_all(folder.join("home/.mozilla/firefox")).unwrap();
            fs::create_dir(folder.join("run")).unwrap();
            // The browser of the desktop. It only writes down what it should open.
            fs::create_dir(folder.join("bin")).unwrap();
            let browser = folder.join("bin/xdg-open");
            let opened = folder.join("opened");
            fs::write(
                &browser,
                format!("#!/bin/sh\necho \"$1\" >>'{}'\n", opened.display()),
            )
            .unwrap();
            fs::set_permissions(&browser, fs::Permissions::from_mode(0o755)).unwrap();
            fs::set_permissions(folder.join("run"), fs::Permissions::from_mode(0o700)).unwrap();
            Self {
                programs,
                folder,
                daemon: None,
            }
        }

        fn path(&self, name: &str) -> PathBuf {
            self.folder.join(name)
        }

        /// A program with a home of its own. It cannot reach the daemon, the browsers, the preferences
        /// or the session bus of the person who runs this test.
        fn command(&self, program: &str) -> Command {
            let mut command = Command::new(self.programs.join(program));
            let path = std::env::var("PATH").unwrap();
            command
                .env("PATH", format!("{}:{path}", self.path("bin").display()))
                .env("EKORRE_SOCKET", self.path("ekorred.sock"))
                .env("HOME", self.path("home"))
                .env("XDG_RUNTIME_DIR", self.path("run"))
                .env_remove("XDG_CONFIG_HOME")
                .env_remove("DBUS_SESSION_BUS_ADDRESS")
                .env_remove("WAYLAND_DISPLAY");
            command
        }

        fn start_daemon(&mut self, github: SocketAddr) {
            let daemon = self
                .command("examples/ekorred-dev")
                .arg(&self.folder)
                .arg(fixture("test-countries.mmdb"))
                // The proxy with TLS and the exit check get the usual verification, against the
                // authority of the tests.
                .env("SSL_CERT_FILE", fixture("test-ca.crt"))
                .env("EKORRE_TEST_GITHUB", github.to_string())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            self.daemon = Some(Program(daemon));
            wait("the daemon answers", || {
                (self.run(&["status"], "").code == 0).then_some(())
            });
        }

        fn run(&self, arguments: &[&str], stdin: &str) -> Ran {
            let mut child = self
                .command("ekorre")
                .args(arguments)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            // A command that needs no input may end before this arrives.
            let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
            let output = child.wait_with_output().unwrap();
            Ran {
                code: output.status.code().unwrap(),
                out: String::from_utf8(output.stdout).unwrap(),
                err: String::from_utf8(output.stderr).unwrap(),
            }
        }

        /// The text of a command that must work.
        fn text(&self, arguments: &[&str], stdin: &str) -> String {
            let ran = self.run(arguments, stdin);
            assert_eq!(ran.code, 0, "ekorre {arguments:?}: {ran:?}");
            ran.out
        }

        /// The replies that a command prints with `--json`, one on each line.
        fn replies(&self, arguments: &[&str]) -> Vec<Response> {
            let text = self.text(&[arguments, &["--json"]].concat(), "");
            let lines = text.lines().map(serde_json::from_str);
            lines.collect::<Result<_, _>>().unwrap()
        }

        fn reply(&self, arguments: &[&str]) -> Response {
            let mut replies = self.replies(arguments);
            assert_eq!(replies.len(), 1, "{replies:?}");
            replies.remove(0)
        }

        fn status(&self) -> Status {
            match self.reply(&["status"]) {
                Response::Status { status } => status,
                other => panic!("{other:?}"),
            }
        }

        fn settings(&self) -> Settings {
            match self.reply(&["settings"]) {
                Response::Settings { settings } => settings,
                other => panic!("{other:?}"),
            }
        }

        /// Each country with its number of proxies. `-` stands for proxies without a country.
        fn countries(&self) -> String {
            let Response::Countries { countries } = self.reply(&["countries"]) else {
                panic!("no countries");
            };
            let entries = countries.iter().map(|entry| {
                let code = entry
                    .country
                    .map_or("-".to_owned(), |code| code.to_string());
                let mark = if entry.disputed { "!" } else { "" };
                format!("{code}{mark}:{}", entry.sources)
            });
            entries.collect::<Vec<_>>().join(" ")
        }

        fn is_connected_to(&self, country: &str) -> bool {
            matches!(self.status().state, TunnelState::Connected { country: on, .. } if on.as_str() == country)
        }

        fn fills_the_inventory(&self, world: &World) {
            let address = "https://exit.test/cdn-cgi/trace";
            self.text(&["settings", "--exit-check-url", address], "");
            assert_eq!(self.settings().exit_check_url, address);

            let templates = self.text(&["templates"], "");
            assert!(templates.contains("decodo-residential"), "{templates}");

            let port = |proxy: &TestProxy| proxy.address().port();
            let swedish = format!("127.0.0.1:{}:alice:{PASSWORD}", port(&world.swedish));
            let import = ["import", "--scheme", "socks5"];
            let preview = self.text(&[&import[..], &["--dry-run"]].concat(), &swedish);
            assert!(preview.contains("Would save 1 of 1."), "{preview}");
            assert!(!preview.contains(PASSWORD), "{preview}");
            assert_eq!(self.countries(), "", "a dry run saved something");

            self.text(&import, &swedish);
            let lists = [
                ("DE", format!("http://bob:{PASSWORD}@"), &world.german),
                ("FR", format!("https://claire:{PASSWORD}@"), &world.french),
                ("NL", "socks4://dirk@".to_owned(), &world.dutch),
            ];
            for (country, start, proxy) in lists {
                let line = format!("{start}127.0.0.1:{}", port(proxy));
                self.text(&["import", "-", "--country", country], &line);
            }
            let again = self.run(&import, &swedish);
            assert_eq!(again.code, 1, "{again:?}");
            assert!(again.out.contains("already"), "{again:?}");

            let form = json!({
                "endpoint": "127.0.0.1:{port}",
                "username": "{username}-{country}",
                "password": "{password}",
            });
            let template = json!({
                "id": "gate", "name": "Gate", "schemes": ["http"], "rotating": form, "sticky": null,
                "documented_ports": [80, 443], "docs_url": null,
            });
            let file = self.path("template.json");
            fs::write(&file, template.to_string()).unwrap();
            let gateway_port = port(&world.norwegian).to_string();
            let account = [
                "account",
                "add",
                "--template-file",
                file.to_str().unwrap(),
                "--username",
                "erik",
                "--country",
                "no",
                "--port",
                &gateway_port,
            ];
            let added = self.run(&account, &format!("{PASSWORD}\n"));
            assert_eq!(added.code, 0, "{added:?}");
            assert!(added.err.contains("80 and 443"), "{added:?}");

            assert_eq!(self.countries(), "FR:1 DE:1 NL:1 NO:1 -:1");
            let sources = self.text(&["sources"], "");
            for expected in ["socks5", "https", "socks4", "Gate", "claire"] {
                assert!(sources.contains(expected), "no {expected} in\n{sources}");
            }
            assert!(!sources.contains(PASSWORD), "{sources}");
            passed("import, templates, account add, sources and countries share one inventory");
        }

        fn probes_every_proxy(&self, world: &World, window: &mut Window) {
            let mut replies = self
                .replies(&["probe"])
                .into_iter()
                .map(|reply| match reply {
                    Response::ProbeReport { report } => report,
                    other => panic!("{other:?}"),
                });
            let mut next = || -> ProbeReport {
                let report = replies.next().unwrap();
                assert_eq!(report.tcp, Check::Works);
                assert_eq!(report.remote_dns, Check::Works);
                report
            };
            let swedish = next();
            assert_eq!(swedish.udp, Check::Works);
            assert_eq!(swedish.exit.unwrap().country.unwrap().as_str(), "SE");
            let german = next();
            let failure = UpstreamFailure::UdpUnsupported;
            assert_eq!(german.udp, Check::Failed { failure });
            let failure = UpstreamFailure::PortRefused { port: 993 };
            let check = Check::Failed { failure };
            assert!(german.ports.contains(&PortCheck { port: 993, check }));
            assert_eq!(german.exit.unwrap().verdict, CountryVerdict::Match);
            assert_eq!(next().exit.unwrap().verdict, CountryVerdict::Unknown);
            assert_eq!(next().exit.unwrap().verdict, CountryVerdict::Disputed);
            assert_eq!(next().country.unwrap().as_str(), "NO");

            // Every kind of proxy got the name, and nobody looked it up here.
            for proxy in [&world.swedish, &world.german, &world.french, &world.dutch] {
                let requests = proxy.requests();
                assert!(
                    requests.contains(&"exit.test:443".to_owned()),
                    "{requests:?}"
                );
            }
            let requests = world.swedish.requests();
            assert!(requests.contains(&"udp 9.9.9.9:53".to_owned()));
            assert_eq!(self.countries(), "FR:1 DE:1 NL!:1 NO:1 SE:1");

            window.press("open-countries");
            for expected in ["Sweden", "Netherlands", "Norway"] {
                window.shows(expected);
            }
            window.press("country-SE-proxies");
            window.shows("SOCKS5, checked");
            window.press("country-NL-proxies");
            window.shows("SOCKS4, check saw Sweden");
            window.is_accessible("countries");
            window.press("back");
            passed("a probe finds the country of a proxy, and the window lists it");
        }

        fn finds_an_update_once_a_day(&self, world: &World, window: &mut Window) {
            let checks = || {
                let requests = world.swedish.requests();
                requests.iter().filter(|to| *to == RELEASES).count()
            };
            window.press("open-settings");
            window.press("open-about");
            window.shows("Ekorre 9.10.2 is available.");
            window.is_accessible("about");
            window.press("check-updates");
            window.photo("update");
            window.press("check-updates");
            window.press("download-update");
            let page = wait("the browser gets the page of the release", || {
                fs::read_to_string(self.path("opened")).ok()
            });
            assert_eq!(
                page,
                "https://github.com/Microck/ekorre/releases/tag/v9.10.2\n"
            );
            window.press("back");
            window.shows("9.10.2 available");
            window.press("back");
            self.text(&["connect", "SE"], "");
            window.shows("192.0.2.24");
            self.disconnects(window);
            assert_eq!(checks(), 0, "a check through the proxy");
            let visits = world.github_visits.load(Ordering::SeqCst);
            assert_eq!(visits, 1, "one check a day");
            passed("the window finds a newer release without a proxy, once a day");
        }

        fn connects_through_every_kind(&self, world: &World, window: &mut Window) {
            for (country, name, headline, exit) in [
                ("SE", "Sweden", "Connected to Sweden", "192.0.2.24"),
                ("DE", "Germany", "Connected to Germany", "198.51.100.24"),
                ("FR", "France", "Connected to France", "203.0.113.24"),
                // The database puts this exit in Sweden.
                (
                    "NL",
                    "Netherlands",
                    "Connected, but websites see Sweden, not Netherlands",
                    "2001:db8::24",
                ),
                ("NO", "Norway", "Connected to Norway", "203.0.113.25"),
            ] {
                let text = self.text(&["connect", country], "");
                assert!(text.starts_with(&format!("{headline}\n")), "{text}");
                assert!(text.contains(exit), "{text}");
                let status = self.status();
                assert!(self.is_connected_to(country), "{status:?}");
                assert_eq!(status.protection, Protection::FullDevice);
                window.shows("Connected");
                window.shows(exit);
                window.shows(name);
            }
            window.is_accessible("connected");
            window.photo("connected");
            assert!(
                world
                    .norwegian
                    .requests()
                    .contains(&"exit.test:443".to_owned())
            );

            let Response::Usage { usage } = self.reply(&["usage"]) else {
                panic!("no usage");
            };
            assert!(
                usage.session.up > 0 && usage.session.down > 0,
                "{:?}",
                usage.session
            );
            assert!(usage.month.down >= usage.session.down);

            let refused = self.run(&["connect", "FI"], "");
            assert_eq!(refused.code, 1, "{refused:?}");
            assert!(refused.err.contains("No proxy is set up for Finland."));
            assert!(self.is_connected_to("NO"), "a refusal ended the connection");
            passed(
                "connect works through HTTP, TLS, SOCKS4a, SOCKS5 and an account, and counts data",
            );
        }

        fn changes_the_mode(&self, window: &mut Window) {
            assert_eq!(self.text(&["mode"], ""), "tunnel\n");
            self.text(&["mode", "system-proxy"], "");
            window.shows("Apps that ignore the system proxy connect directly. No kill switch.");
            window.shows("Partly connected");
            let status = self.status();
            assert_eq!(status.protection, Protection::ProxyAwareAppsOnly);
            assert!(
                matches!(status.state, TunnelState::Connected { mode, .. } if mode == Mode::SystemProxy)
            );
            self.text(&["mode", "tunnel"], "");
            window.shows("Connected");
            assert_eq!(self.status().protection, Protection::FullDevice);
            passed(
                "the mode changes under a live connection, and the window claims no more than is true",
            );
        }

        fn signs_in_to_a_network(&self, world: &World, window: &mut Window) {
            let early = self.run(&["wifi-signin"], "");
            assert_eq!(early.code, 1, "it must need a block: {early:?}");

            world.norwegian.reject_logins();
            let blocked = self.run(&["connect", "NO"], "");
            assert_eq!(blocked.code, 4, "{blocked:?}");
            let status = self.status();
            assert_eq!(status.protection, Protection::Blocking);
            let failure = UpstreamFailure::AuthRejected;
            assert!(
                matches!(&status.state, TunnelState::Blocked { reason, retry_at: None, .. }
                if *reason == BlockReason::UpstreamFailed { failure }),
                "{status:?}"
            );
            window.shows("Blocked connection");
            window.shows(
                "The internet is blocked on this device until Ekorre reconnects or you disconnect.",
            );
            window.is_accessible("blocked");

            self.text(&["wifi-signin", "--minutes", "1"], "");
            window.shows("Web traffic and DNS bypass your proxy for");
            let status = self.status();
            assert!(
                matches!(&status.state, TunnelState::Disconnected { resume: Some(resume), .. }
                if resume.country.as_str() == "NO"),
                "{status:?}"
            );
            self.disconnects(window);
            passed(
                "a wrong login blocks with exit code 4, and wifi-signin opens the network for a while",
            );
        }

        fn disconnects(&self, window: &mut Window) {
            let text = self.text(&["disconnect"], "");
            assert!(text.starts_with("Disconnected\n"), "{text}");
            let status = self.status();
            assert_eq!(status.protection, Protection::None);
            assert!(
                matches!(status.state, TunnelState::Disconnected { resume: None, .. }),
                "{status:?}"
            );
            window.shows("Disconnected");
        }

        fn moves_the_configuration(&self) {
            let plain = self.text(&["config", "export"], "");
            assert!(plain.contains("claire") && !plain.contains(PASSWORD));

            let file = self.path("backup.json");
            let name = file.to_str().unwrap();
            self.text(&["config", "export", "--include-secrets", name], "");
            assert!(fs::read_to_string(&file).unwrap().contains(PASSWORD));
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "others can read the passwords");

            self.text(&["settings", "--failover", "off", "--cap", "5GB"], "");
            let restored = self.text(&["config", "import", "--yes", name], "");
            assert!(restored.contains("Restored 5 sources"), "{restored}");
            let settings = self.settings();
            assert!(settings.failover && settings.monthly_cap_bytes.is_none());
            self.text(&["connect", "SE"], "");
            passed("config export and import carry proxies, passwords and settings");
        }

        fn survives_a_crash(&mut self, world: &World, window: &mut Window) {
            self.text(&["settings", "--auto-connect", "de"], "");
            self.text(&["connect", "SE"], "");
            window.shows("192.0.2.24");
            // SIGKILL, so nothing gets a chance to say goodbye.
            self.daemon = None;
            window.shows("so protection status is unknown.");
            window.hides("192.0.2.24");
            assert_eq!(self.run(&["status"], "").code, 3);

            self.start_daemon(world.github);
            wait("the daemon connects by itself", || {
                self.is_connected_to("DE").then_some(())
            });
            window.shows("198.51.100.24");
            passed(
                "a killed daemon leaves no old state on screen, and a new one connects by itself",
            );
            self.disconnects(window);
        }

        fn open_window(&self) -> Window {
            let socket = self.path("window.sock");
            let log = self.path("window.log");
            let program = self
                .command("ekorre-ui")
                .arg("--inspect-socket")
                .arg(&socket)
                .stderr(File::create(&log).unwrap())
                .spawn()
                .unwrap();
            let mut window = Window {
                program: Program(program),
                connection: None,
                log,
            };
            window.connection = Some(BufReader::new(wait("the window opens", || {
                window.assert_alive();
                UnixStream::connect(&socket).ok()
            })));
            window
        }
    }

    /// The running window, over the inspection socket that Rune opens in debug builds. It speaks
    /// JSON-RPC, one message on each line.
    struct Window {
        program: Program,
        connection: Option<BufReader<UnixStream>>,
        log: PathBuf,
    }

    impl Window {
        fn log(&self) -> String {
            fs::read_to_string(&self.log).unwrap()
        }

        fn assert_alive(&mut self) {
            let end = self.program.0.try_wait().unwrap();
            assert!(end.is_none(), "the window ended: {end:?}\n{}", self.log());
            assert!(!self.log().contains("panicked"), "{}", self.log());
        }

        fn call(&mut self, method: &str, parameters: &Value) -> Result<Value, Value> {
            self.assert_alive();
            let connection = self.connection.as_mut().unwrap();
            let request =
                json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": parameters});
            writeln!(connection.get_mut(), "{request}").unwrap();
            let mut line = String::new();
            connection.read_line(&mut line).unwrap();
            let mut reply: Value = serde_json::from_str(&line)
                .unwrap_or_else(|error| panic!("{method}: {error}\n{}", self.log()));
            match reply.get_mut("error") {
                Some(error) => Err(error.take()),
                None => Ok(reply["result"].take()),
            }
        }

        fn shows(&mut self, text: &str) {
            let wanted = json!({"text": text, "timeout": PATIENCE.as_secs()});
            if self.call("wait", &wanted).is_err() {
                self.photo("failed");
                let tree = self.call("tree", &json!({})).unwrap();
                let mut words = Vec::new();
                collect_text(&tree, &mut words);
                panic!(
                    "the window does not show {text:?}, but\n{}",
                    words.join("\n")
                );
            }
        }

        fn hides(&mut self, text: &str) {
            wait(&format!("the window hides {text:?}"), || {
                let found = self.call("find", &json!({"text": text})).unwrap();
                (found["total"] == 0).then_some(())
            });
        }

        /// Presses the control with this key, as an assistive program would.
        fn press(&mut self, key: &str) {
            for action in ["scrollIntoView", "click"] {
                wait(&format!("the window lets {key} be pressed"), || {
                    // The action names the frame that it was decided on, and a newer one refuses it.
                    let revision =
                        self.call("find", &json!({"key": key})).unwrap()["revision"].take();
                    let target = json!({"key": key, "revision": revision, "action": action});
                    self.call("action", &target).ok()
                });
            }
        }

        fn is_accessible(&mut self, view: &str) {
            let audit = self.call("a11y.audit", &json!({})).unwrap();
            assert_eq!(audit["count"], 0, "{view}: {audit}");
        }

        /// Kept only when the caller asked for pictures.
        fn photo(&mut self, name: &str) {
            if let Some(folder) = std::env::var_os("SHOTS") {
                let path = Path::new(&folder).join(format!("window-{name}.png"));
                // Rune does not replace a picture of an earlier run.
                let _ = fs::remove_file(&path);
                self.call("snap", &json!({"path": path})).unwrap();
            }
        }

        fn changes_settings(&mut self, lab: &Lab) {
            self.press("open-settings");
            self.press("failover");
            wait("the daemon turns failover off", || {
                (!lab.settings().failover).then_some(())
            });
            self.press("auto-connect");
            let country = wait("the daemon gets a country for the start", || {
                lab.settings().auto_connect
            });
            assert_eq!(country.as_str(), "SE", "the country on screen");
            self.shows("Startup country");
            self.press("open-pick");
            self.is_accessible("pick");
            self.press("pick-FR");
            wait("the daemon gets another country", || {
                (lab.settings().auto_connect?.as_str() == "FR").then_some(())
            });
            self.shows("Startup country: France");
            self.photo("settings");
            self.press("auto-connect");
            self.press("failover");
            wait("the daemon takes both back", || {
                let settings = lab.settings();
                (settings.failover && settings.auto_connect.is_none()).then_some(())
            });
            self.is_accessible("settings");
            // A change on the other side moves the switch as well.
            lab.text(&["settings", "--auto-connect", "NL"], "");
            self.shows("Startup country: Netherlands");
            lab.text(&["settings", "--auto-connect", "off"], "");
            self.hides("Startup country");
            passed("the switches of the window and the settings of the CLI are the same thing");
        }

        fn links_the_browser(&mut self, lab: &Lab) {
            self.press("open-browser");
            self.press("link-status");
            self.shows("Firefox: not installed. Run ekorre-nmh install");
            self.press("link-install");
            self.shows("Firefox: ready to pair, through");
            let manifest = lab.path("home/.mozilla/native-messaging-hosts/dev.micr.ekorre.json");
            let manifest: Value = serde_json::from_slice(&fs::read(manifest).unwrap()).unwrap();
            let program = fs::canonicalize(lab.programs.join("ekorre-nmh")).unwrap();
            assert_eq!(manifest["path"], program.to_str().unwrap());
            self.press("link-status");
            self.hides("ready to pair, through");
            self.shows("Firefox: ready to pair");
            self.photo("browser-link");
            // Once to the settings, and once more to the main screen.
            self.press("back");
            self.press("back");
            passed("the window runs the real ekorre-nmh and shows what it says");
        }

        fn connects_and_disconnects(&mut self, lab: &Lab) {
            lab.disconnects(self);
            self.press("main-action");
            wait("the CLI sees the connection of the window", || {
                lab.is_connected_to("SE").then_some(())
            });
            self.shows("192.0.2.24");
            self.press("main-action");
            wait("the CLI sees the end of it", || {
                (lab.status().protection == Protection::None).then_some(())
            });
            self.shows("Disconnected");
            passed("the window connects and disconnects");
        }

        fn quit(mut self) {
            self.call("quit", &json!({"confirm": true})).unwrap();
            let end = wait("the window ends", || self.program.0.try_wait().unwrap());
            assert!(end.success(), "{end:?}\n{}", self.log());
            assert!(!self.log().contains("panicked"), "{}", self.log());
            passed("the window ran through all of this without a panic");
        }
    }

    /// Every text in a tree, in order.
    fn collect_text(tree: &Value, words: &mut Vec<String>) {
        match tree {
            Value::Object(fields) => {
                for (name, value) in fields {
                    match value {
                        Value::String(text) if name == "text" => words.push(text.clone()),
                        value => collect_text(value, words),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|item| collect_text(item, words)),
            _ => {}
        }
    }
}
