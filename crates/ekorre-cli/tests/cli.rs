//! The real `ekorre` binary against a small daemon on a real socket.
#![cfg(unix)]

use std::{
    fs,
    io::{BufReader, Write},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use ekorre_core::{
    BlockReason, Check, Config, ConfigExport, ConnectStage, CountryCode, CountryEntry, ErrorReason,
    ImportRow, Mode, ProbeReport, Scheme, Secret, SessionMode, Settings, SourceId, SourceView,
    TunnelState, UnixMillis, UpstreamFailure,
    ipc::{
        self, ClientMessage, ErrorCode, Event, IpcError, Outcome, Request, Response, ServerMessage,
        Status,
    },
    parse_list, provider_presets,
};
use tempfile::TempDir;

const SOURCE: &str = "6f0c9a52-3c1e-4a4e-9a53-0d2a5f1c7b10";

/// What the daemon does with one request: a reply, then these states as events.
struct Reaction(Outcome, Vec<TunnelState>);

impl From<Response> for Reaction {
    fn from(response: Response) -> Self {
        Self(Outcome::Ok(response), vec![])
    }
}

struct Daemon {
    folder: TempDir,
    seen: mpsc::Receiver<Request>,
}

impl Daemon {
    /// `react` handles everything after `hello` and `subscribe`.
    fn start(react: impl Fn(&Request) -> Reaction + Send + 'static) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let listener = UnixListener::bind(folder.path().join("ekorred.sock")).unwrap();
        let (sender, seen) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                let mut reader = BufReader::new(&stream);
                while let Ok(Some(ClientMessage { id, request })) = ipc::read_line(&mut reader) {
                    let Reaction(outcome, states) = match &request {
                        Request::Hello { protocol } => Response::Welcome {
                            protocol: *protocol,
                            daemon_version: "0.1.0".into(),
                            installs_updates: false,
                        }
                        .into(),
                        Request::Subscribe => Response::Done.into(),
                        other => react(other),
                    };
                    let _ = sender.send(request);
                    let events = states.into_iter().map(|state| ServerMessage::Event {
                        event: Event::StatusChanged {
                            status: Status::new(state),
                        },
                    });
                    let reply = ServerMessage::Response { id, outcome };
                    for message in std::iter::once(reply).chain(events) {
                        // The command may have what it needs and be gone.
                        let _ = (&stream).write_all(&ipc::encode_line(&message).unwrap());
                    }
                }
            }
        });
        Self { folder, seen }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    fn run(&self, arguments: &[&str], stdin: &str) -> Ran {
        run(&self.path("ekorred.sock"), arguments, stdin)
    }

    /// The first request that is not part of every connection.
    fn request(&self) -> Request {
        self.seen
            .try_iter()
            .find(|request| !matches!(request, Request::Hello { .. } | Request::Subscribe))
            .unwrap()
    }
}

#[derive(Debug)]
struct Ran {
    code: i32,
    out: String,
    err: String,
}

fn run(socket: &Path, arguments: &[&str], stdin: &str) -> Ran {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ekorre"))
        .args(arguments)
        .env("EKORRE_SOCKET", socket)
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

fn code(text: &str) -> CountryCode {
    text.parse().unwrap()
}

fn connecting(country: &str) -> TunnelState {
    TunnelState::Connecting {
        country: code(country),
        mode: Mode::Tunnel,
        stage: ConnectStage::Blocking,
    }
}

fn connected(country: &str) -> TunnelState {
    TunnelState::Connected {
        country: code(country),
        mode: Mode::Tunnel,
        source: SourceId(SOURCE.parse().unwrap()),
        exit: None,
        since: UnixMillis(0),
    }
}

fn status(state: TunnelState) -> Response {
    Response::Status {
        status: Status::new(state),
    }
}

/// A daemon that is connecting to Sweden, and then goes through `states`.
fn connecting_daemon(states: Vec<TunnelState>) -> Daemon {
    Daemon::start(move |request| match request {
        Request::GetStatus => Reaction(Outcome::Ok(status(connecting("SE"))), states.clone()),
        _ => Response::Done.into(),
    })
}

#[test]
fn connect_waits_until_traffic_flows() {
    let daemon = connecting_daemon(vec![connecting("SE"), connected("SE")]);
    let ran = daemon.run(&["connect", "se"], "");
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.starts_with("Connected to Sweden\n"), "{ran:?}");
    assert_eq!(
        daemon.request(),
        Request::Connect {
            country: code("SE")
        }
    );
}

#[test]
fn connect_ends_with_code_4_when_traffic_is_blocked() {
    let blocked = TunnelState::Blocked {
        country: code("SE"),
        mode: Mode::Tunnel,
        reason: BlockReason::UpstreamFailed {
            failure: UpstreamFailure::AuthRejected,
        },
        retry_at: None,
    };
    let daemon = connecting_daemon(vec![blocked.clone()]);
    let ran = daemon.run(&["connect", "SE"], "");
    assert_eq!(ran.code, 4);
    assert!(ran.out.contains("rejected the username or password"));

    let ran = daemon.run(&["connect", "SE", "--json"], "");
    assert_eq!(ran.code, 4);
    let reply: Response = serde_json::from_str(&ran.out).unwrap();
    assert_eq!(reply, status(blocked));
}

#[test]
fn connect_does_not_wait_forever() {
    for (state, text) in [
        (connecting("DE"), "stopped the connection to Sweden"),
        (
            TunnelState::Error {
                reason: ErrorReason::FirewallFailed {
                    detail: "nft is missing".into(),
                },
            },
            "the firewall could not be changed: nft is missing",
        ),
    ] {
        let ran = connecting_daemon(vec![state]).run(&["connect", "SE"], "");
        assert_eq!(ran.code, 1);
        assert!(ran.err.contains(text), "{ran:?}");
    }
}

#[test]
fn disconnect_waits_for_the_end() {
    let daemon = Daemon::start(|request| match request {
        Request::GetStatus => Reaction(
            Outcome::Ok(status(TunnelState::Disconnecting)),
            vec![TunnelState::Disconnected {
                blocking: false,
                resume: None,
            }],
        ),
        _ => Response::Done.into(),
    });
    let ran = daemon.run(&["disconnect"], "");
    assert_eq!((ran.code, ran.err.as_str()), (0, ""));
    assert_eq!(ran.out, "Disconnected\nProtection  none\n");
    assert_eq!(daemon.request(), Request::Disconnect);

    // If another client starts connecting while disconnecting, exit with an error instead of hanging.
    let hijacked = Daemon::start(|request| match request {
        Request::GetStatus => Reaction(
            Outcome::Ok(status(TunnelState::Disconnecting)),
            vec![connecting("DE")],
        ),
        _ => Response::Done.into(),
    });
    let ran = hijacked.run(&["disconnect"], "");
    assert_eq!(ran.code, 1, "{ran:?}");
    assert!(ran.err.contains("started a new connection"), "{ran:?}");
}

#[test]
fn connect_ignores_stale_events_sent_before_status_snapshot() {
    let blocked = TunnelState::Blocked {
        country: code("SE"),
        mode: Mode::Tunnel,
        reason: BlockReason::UpstreamFailed {
            failure: UpstreamFailure::AuthRejected,
        },
        retry_at: None,
    };
    let folder = tempfile::tempdir().unwrap();
    let socket = folder.path().join("ekorred.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&stream);
        let send = |message: ServerMessage| {
            let _ = (&stream).write_all(&ipc::encode_line(&message).unwrap());
        };
        while let Ok(Some(ClientMessage { id, request })) = ipc::read_line(&mut reader) {
            match request {
                Request::Hello { protocol } => send(ServerMessage::Response {
                    id,
                    outcome: Outcome::Ok(Response::Welcome {
                        protocol,
                        daemon_version: "0.1.0".into(),
                        installs_updates: false,
                    }),
                }),
                Request::Subscribe => {
                    send(ServerMessage::Response {
                        id,
                        outcome: Outcome::Ok(Response::Done),
                    });
                    // Stale Blocked event from an earlier attempt arrives before Connect/GetStatus.
                    send(ServerMessage::Event {
                        event: Event::StatusChanged {
                            status: Status::new(blocked.clone()),
                        },
                    });
                }
                Request::Connect { .. } => send(ServerMessage::Response {
                    id,
                    outcome: Outcome::Ok(Response::Done),
                }),
                Request::GetStatus => {
                    send(ServerMessage::Response {
                        id,
                        outcome: Outcome::Ok(status(connecting("SE"))),
                    });
                    send(ServerMessage::Event {
                        event: Event::StatusChanged {
                            status: Status::new(connected("SE")),
                        },
                    });
                }
                _ => send(ServerMessage::Response {
                    id,
                    outcome: Outcome::Ok(Response::Done),
                }),
            }
        }
    });
    let ran = run(&socket, &["connect", "SE"], "");
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.starts_with("Connected to Sweden\n"), "{ran:?}");
}

#[test]
fn a_missing_service_is_explained_with_code_3() {
    let folder = tempfile::tempdir().unwrap();
    for arguments in [
        &["status"][..],
        &["status", "--watch"],
        &["countries", "--json"],
        &["connect", "SE"],
        &["mode", "tunnel"],
    ] {
        let ran = run(&folder.path().join("ekorred.sock"), arguments, "");
        assert_eq!((ran.code, ran.out.as_str()), (3, ""), "{arguments:?}");
        assert!(
            ran.err
                .starts_with("error: the Ekorre service is not running. Start")
        );
    }
}

/// Answers `hello` with this message, if any, and hangs up.
fn greeting_daemon(folder: &TempDir, greeting: Option<ServerMessage>) -> PathBuf {
    let socket = folder.path().join("ekorred.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            if let Some(greeting) = &greeting {
                let _ = stream.write_all(&ipc::encode_line(greeting).unwrap());
            }
        }
    });
    socket
}

#[test]
fn a_user_whom_the_service_turns_away_learns_how_to_get_in() {
    let folder = tempfile::tempdir().unwrap();
    let refusal = ServerMessage::Response {
        id: 0,
        outcome: Outcome::Error(IpcError {
            code: ErrorCode::Forbidden,
            message: "This user may not control Ekorre.".into(),
        }),
    };
    let ran = run(&greeting_daemon(&folder, Some(refusal)), &["status"], "");
    assert_eq!(ran.code, 3);
    assert!(ran.err.contains("sudo ekorred authorize"), "{ran:?}");
}

/// "Not authorized" would send the user after the wrong cause.
#[test]
fn a_lost_connection_and_a_broken_install_are_not_a_refusal() {
    let folder = tempfile::tempdir().unwrap();
    let ran = run(&greeting_daemon(&folder, None), &["status"], "");
    assert_eq!(ran.code, 3);
    assert!(
        ran.err.contains("closed the connection unexpectedly"),
        "{ran:?}"
    );
    assert!(!ran.err.contains("authorize"), "{ran:?}");

    // Another reply than the command asked for, during `hello` and after it.
    let folder = tempfile::tempdir().unwrap();
    let odd = ServerMessage::Response {
        id: 1,
        outcome: Outcome::Ok(Response::Done),
    };
    let greeting = run(&greeting_daemon(&folder, Some(odd)), &["status"], "");
    let daemon = Daemon::start(|_| Response::Done.into());
    for ran in [greeting, daemon.run(&["sources", "--json"], "")] {
        assert_eq!((ran.code, ran.out.as_str()), (1, ""), "{ran:?}");
        assert_eq!(
            ran.err,
            "error: the Ekorre service sent an unexpected reply. Reinstall Ekorre\n"
        );
    }
}

#[test]
fn a_refusal_keeps_the_services_words() {
    let daemon = Daemon::start(|_| {
        let message = "No proxy is set up for Sweden.".to_owned();
        let code = ErrorCode::NoProxyForCountry;
        Reaction(Outcome::Error(IpcError { code, message }), vec![])
    });
    let ran = daemon.run(&["connect", "SE"], "");
    assert_eq!(ran.code, 1);
    assert_eq!(
        ran.err,
        "error: No proxy is set up for Sweden. See what you have with ekorre countries.\n"
    );
}

#[test]
fn watch_prints_one_line_for_each_change() {
    let states = vec![connected("SE"), TunnelState::Disconnecting];
    // The daemon ends the connection after the events, as a restart would.
    let folder = tempfile::tempdir().unwrap();
    let socket = folder.path().join("ekorred.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&stream);
        let send = |message: ServerMessage| {
            (&stream)
                .write_all(&ipc::encode_line(&message).unwrap())
                .unwrap();
        };
        for _ in 0..3 {
            let message: ClientMessage = ipc::read_line(&mut reader).unwrap().unwrap();
            let outcome = Outcome::Ok(match message.request {
                Request::Hello { protocol } => Response::Welcome {
                    protocol,
                    daemon_version: "0.1.0".into(),
                    installs_updates: false,
                },
                Request::Subscribe => Response::Done,
                _ => status(connecting("SE")),
            });
            send(ServerMessage::Response {
                id: message.id,
                outcome,
            });
        }
        for state in states {
            let status = Status::new(state);
            send(ServerMessage::Event {
                event: Event::StatusChanged { status },
            });
        }
    });
    let ran = run(&socket, &["status", "--watch"], "");
    assert_eq!(
        ran.out,
        "Connecting to Sweden: blocking other traffic\nConnected to Sweden\nDisconnecting\n"
    );
    assert_eq!(ran.code, 3);
}

/// Reads the list with the real parser, as the real daemon does.
fn importing_daemon() -> Daemon {
    Daemon::start(|request| match request {
        Request::Import {
            text,
            default_scheme,
            ..
        } => Response::ImportReport {
            rows: parse_list(text.expose(), *default_scheme)
                .iter()
                .map(ImportRow::from)
                .collect(),
        }
        .into(),
        // The client says goodbye with a last request.
        _ => Response::Done.into(),
    })
}

#[test]
fn import_reads_stdin_and_never_prints_a_password() {
    let daemon = importing_daemon();
    let list = "203.0.113.7:8080:alice:s3cret\n\nnonsense\n203.0.113.7:8080:198.51.100.9:3128\n";
    let ran = daemon.run(&["import", "-", "--country", "SE"], list);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert_eq!(
        ran.out,
        "\
LINE  PROXY
1     http://203.0.113.7:8080  login alice, with password
3     skipped                  the port is missing
4     skipped                  this could be 203.0.113.7:8080 or 198.51.100.9:3128. Write it as scheme://user:password@host:port

Saved 1 of 3. Skipped 2 lines. Lines without a scheme used http.
"
    );
    assert_eq!(
        daemon.request(),
        Request::Import {
            text: Secret::new(list),
            default_scheme: Scheme::Http,
            country: Some(code("SE")),
            dry_run: false,
        }
    );
}

#[test]
fn import_says_when_a_country_cannot_be_chosen_that_way() {
    let daemon = importing_daemon();
    let list = "203.0.113.7:8080\npr.oxylabs.io:7777:customer-alice:s3cret\n";
    let ran = daemon.run(&["import", "--country", "IL"], list);
    assert_eq!(ran.code, 0, "{ran:?}");
    assert_eq!(
        ran.err,
        "Oxylabs residential picks a random country for these lines. --country only labels them. \
         Add your account to choose countries: ekorre account add --template oxylabs-residential \
         --username NAME --country IL\n"
    );
    // Without a wish, or with one that the login asks for, there is nothing to say.
    let asks =
        "pr.oxylabs.io:7777:customer-alice-cc-IL:s3cret\ngate.decodo.com:10001:alice:s3cret\n";
    for (arguments, list) in [
        (&["import"][..], list),
        (&["import", "--country", "IL"], asks),
    ] {
        assert_eq!(daemon.run(arguments, list).err, "", "{arguments:?}");
    }
}

#[test]
fn an_import_that_saves_nothing_fails() {
    let daemon = importing_daemon();
    let file = daemon.path("proxies.txt");
    fs::write(&file, "nonsense\n").unwrap();
    let file = file.to_str().unwrap();
    let ran = daemon.run(&["import", file, "--dry-run", "--json"], "");
    assert_eq!(ran.code, 1);
    assert!(serde_json::from_str::<Response>(&ran.out).is_ok());
    assert!(ran.err.contains("nothing was saved"));
    assert!(
        daemon
            .run(&["import"], "# only a note\n")
            .err
            .contains("no proxies")
    );
    let ran = daemon.run(&["import", "/nowhere/list.txt"], "");
    assert_eq!(ran.code, 1);
    assert!(ran.err.contains("/nowhere/list.txt"));
}

#[test]
fn templates_work_without_the_service() {
    let folder = tempfile::tempdir().unwrap();
    let ran = run(folder.path(), &["templates"], "");
    assert_eq!(ran.code, 0);
    assert!(ran.out.contains("decodo-residential"), "{ran:?}");
}

#[test]
fn an_account_is_sent_whole_and_its_password_comes_from_stdin() {
    let daemon = Daemon::start(|_| {
        Response::SourceAdded {
            source: SourceId(SOURCE.parse().unwrap()),
        }
        .into()
    });
    let add = [
        "account",
        "add",
        "--username",
        "alice",
        "--country",
        "SE,DE",
    ];
    let ran = daemon.run(
        &[&add[..], &["--template", "decodo-residential"]].concat(),
        "s3cret\n",
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    assert_eq!(ran.out, "Added Decodo residential (6f0c9a52)\n");
    assert!(ran.err.contains("opens only ports 80 and 443 by default"));
    let Request::AddAccount { account } = daemon.request() else {
        panic!("the account must arrive");
    };
    assert_eq!(account.password.expose(), "s3cret");
    assert_eq!(account.spec.countries, [code("SE"), code("DE")]);
    assert_eq!(
        (account.spec.scheme, account.spec.session),
        (Scheme::Http, SessionMode::Sticky)
    );

    let ran = daemon.run(
        &[
            "account",
            "add",
            "--template",
            "decodo-residential",
            "--country",
            "SE",
        ],
        "s3cret\n",
    );
    assert_eq!(ran.code, 1);
    assert_eq!(
        ran.err,
        "error: Decodo residential needs a username. Pass it with --username\n"
    );

    for (arguments, stdin, text) in [
        (["--template", "nope"], "x", "no template \"nope\""),
        (
            ["--template", "webshare-residential"],
            "\n",
            "password is empty",
        ),
    ] {
        let ran = daemon.run(&[&add[..], &arguments].concat(), stdin);
        assert_eq!(ran.code, 1);
        assert!(ran.err.contains(text), "{ran:?}");
    }
}

/// Some providers know their users by their address, or put the country in a port.
#[test]
fn an_account_without_a_login_asks_for_none_and_does_not_wait_for_stdin() {
    let daemon = Daemon::start(|_| {
        Response::SourceAdded {
            source: SourceId(SOURCE.parse().unwrap()),
        }
        .into()
    });
    let mut template = provider_presets().remove(0);
    template.name = "Open".into();
    template.sticky = None;
    template.documented_ports.clear();
    template.rotating.endpoint = "{country}.gate.example.com:{port}".into();
    template.rotating.username.clear();
    template.rotating.password.clear();
    let file = daemon.path("open.json");
    fs::write(&file, serde_json::to_string(&template).unwrap()).unwrap();
    let add = [
        "account",
        "add",
        "--country",
        "SE",
        "--template-file",
        file.to_str().unwrap(),
    ];

    let ran = daemon.run(&add, "");
    assert_eq!(ran.code, 1);
    assert_eq!(ran.err, "error: Open needs a port. Pass it with --port\n");

    let mut child = Command::new(env!("CARGO_BIN_EXE_ekorre"))
        .args(add)
        .args(["--port", "7000"])
        .env("EKORRE_SOCKET", daemon.path("ekorred.sock"))
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // Open until the command has ended, as a terminal would be.
    let stdin = child.stdin.take();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("the command waits for a password that nobody needs");
        }
        thread::sleep(Duration::from_millis(10));
    };
    drop(stdin);
    assert!(status.success());
    let Request::AddAccount { account } = daemon.request() else {
        panic!("the account must arrive");
    };
    assert_eq!(account.spec.username, "");
    assert_eq!(account.spec.port, Some(7000));
    assert_eq!(account.password.expose(), "");
}

#[test]
fn rotating_account_skips_sticky_only_port_and_deduplicates_countries() {
    let daemon = Daemon::start(|_| {
        Response::SourceAdded {
            source: SourceId(SOURCE.parse().unwrap()),
        }
        .into()
    });
    let mut template = provider_presets().remove(0);
    template.name = "SplitPort".into();
    template.documented_ports.clear();
    template.rotating.endpoint = "gate.example.com:8080".into();
    template.rotating.username = "{username}-cc-{country}".into();
    template.rotating.password = "{password}".into();
    let mut sticky = template.rotating.clone();
    sticky.endpoint = "gate.example.com:{port}".into();
    sticky.username = "{username}-cc-{country}-sess-{session}".into();
    template.sticky = Some(sticky);

    let file = daemon.path("split-port.json");
    fs::write(&file, serde_json::to_string(&template).unwrap()).unwrap();
    let ran = daemon.run(
        &[
            "account",
            "add",
            "--template-file",
            file.to_str().unwrap(),
            "--username",
            "alice",
            "--session",
            "rotating",
            "--country",
            "SE,DE,SE",
        ],
        "s3cret
",
    );
    assert_eq!(ran.code, 0, "{ran:?}");
    let Request::AddAccount { account } = daemon.request() else {
        panic!("the account must arrive");
    };
    assert_eq!(account.spec.session, SessionMode::Rotating);
    assert_eq!(account.spec.port, None);
    assert_eq!(account.spec.countries, [code("SE"), code("DE")]);
}

#[test]
fn a_bad_template_file_is_named_without_quoting_it() {
    let daemon = Daemon::start(|_| panic!("nothing may be sent"));
    let file = daemon.path("mine.json");
    fs::write(&file, "{\"id\": 1, \"password\": \"s3cret\"}").unwrap();
    let ran = daemon.run(
        &[
            "account",
            "add",
            "--username",
            "a",
            "--country",
            "SE",
            "--template-file",
            file.to_str().unwrap(),
        ],
        "",
    );
    assert_eq!(ran.code, 1);
    assert!(
        ran.err.contains("line 1") && !ran.err.contains("s3cret"),
        "{ran:?}"
    );
}

fn source(id: &str, label: &str) -> SourceView {
    SourceView {
        id: SourceId(id.parse().unwrap()),
        label: label.into(),
        scheme: Scheme::Http,
        username: None,
        countries: vec![],
        documented_ports: vec![],
        last_probe: None,
        is_account: false,
        country_override: None,
    }
}

#[test]
fn probe_takes_the_start_of_an_id_or_tests_everything() {
    let daemon = Daemon::start(|request| match request {
        Request::ListSources => Response::Sources {
            sources: vec![
                source(SOURCE, "203.0.113.7:8080"),
                source("6f0c0000-3c1e-4a4e-9a53-0d2a5f1c7b10", "203.0.113.8:8080"),
            ],
        }
        .into(),
        Request::Probe { source, .. } => Response::ProbeReport {
            report: ProbeReport {
                source: *source,
                country: None,
                tcp: Check::Works,
                remote_dns: Check::NotTested,
                udp: Check::Failed {
                    failure: UpstreamFailure::UdpUnsupported,
                },
                ports: vec![],
                exit: None,
                checked_at: UnixMillis(0),
            },
        }
        .into(),
        // The client says goodbye with a last request.
        _ => Response::Done.into(),
    });
    let ran = daemon.run(&["probe", "6F0C9A52"], "");
    assert_eq!(
        ran.out,
        "\
203.0.113.7:8080 (6f0c9a52)
  TCP         works
  Remote DNS  not tested
  UDP         failed: the proxy does not carry UDP
  Exit        not checked
"
    );
    let ran = daemon.run(&["probe", "--json"], "");
    assert_eq!((ran.code, ran.out.lines().count()), (0, 2));
    assert!(
        daemon
            .run(&["probe", "6f0c"], "")
            .err
            .contains("more than one")
    );
    assert!(
        daemon
            .run(&["probe", "beef"], "")
            .err
            .contains("no proxy has the ID")
    );
}

#[test]
fn settings_change_only_what_was_named() {
    let daemon = Daemon::start(|request| match request {
        Request::GetSettings => Response::Settings {
            settings: Settings::default(),
        }
        .into(),
        _ => Response::Done.into(),
    });
    let ran = daemon.run(&["settings", "--lan", "off", "--cap", "50GB"], "");
    assert_eq!(ran.code, 0, "{ran:?}");
    assert!(ran.out.contains("lan                      off"), "{ran:?}");
    let written: Vec<Request> = daemon.seen.try_iter().collect();
    let expected = Settings {
        allow_lan: false,
        monthly_cap_bytes: Some(50_000_000_000),
        ..Settings::default()
    };
    assert!(written.contains(&Request::SetSettings { settings: expected }));

    // Without a change nothing is written, because writing settings can reconnect.
    for arguments in [&["settings"][..], &["mode"], &["mode", "tunnel"]] {
        assert_eq!(daemon.run(arguments, "").code, 0);
        let is_write = |request| matches!(request, Request::SetSettings { .. });
        assert!(!daemon.seen.try_iter().any(is_write), "{arguments:?}");
    }
    let ran = daemon.run(&["settings", "--exit-check-url", "http://x"], "");
    assert_eq!(ran.code, 1);
    assert!(ran.err.contains("https://"));
}

#[test]
fn a_config_travels_through_a_private_file_and_back() {
    let document = ConfigExport {
        config: Config::default(),
        secrets: None,
    };
    let exported = document.clone();
    let daemon = Daemon::start(move |request| match request {
        Request::ExportConfig { .. } => Response::Config {
            document: exported.clone(),
        }
        .into(),
        _ => Response::Done.into(),
    });
    let file = daemon.path("backup.json");
    let name = file.to_str().unwrap();
    assert_eq!(daemon.run(&["config", "export", name], "").code, 0);
    let mode = fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    // A text file ends with a newline.
    let written = fs::read_to_string(&file).unwrap();
    assert_eq!(written, format!("{}\n", document.to_json()));
    let ran = daemon.run(&["config", "export", name], "");
    assert!(ran.err.contains("exists") && ran.code == 1, "{ran:?}");
    assert_eq!(
        daemon.run(&["config", "export", name, "--force"], "").code,
        0
    );

    daemon.seen.try_iter().for_each(drop);
    let ran = daemon.run(&["config", "import", name], "");
    assert!(ran.err.contains("--yes") && ran.code == 1, "{ran:?}");
    // Dropping the previous export's Client sends a trailing GetStatus asynchronously; assert the
    // refused import never even connected or sent ImportConfig.
    assert!(!daemon.seen.try_iter().any(|request| matches!(
        request,
        Request::Hello { .. } | Request::ImportConfig { .. }
    )));
    assert_eq!(daemon.run(&["config", "import", name, "--yes"], "").code, 0);
    let expected = Request::ImportConfig { document };
    assert!(daemon.seen.try_iter().any(|request| request == expected));
}

#[test]
fn a_closed_pipe_is_not_an_error() {
    let countries = (0..5000).map(|_| CountryEntry {
        country: Some(code("SE")),
        sources: 1,
        disputed: false,
        on_request: false,
    });
    let countries: Vec<CountryEntry> = countries.collect();
    let daemon = Daemon::start(move |_| {
        Response::Countries {
            countries: countries.clone(),
        }
        .into()
    });
    let output = Command::new("sh")
        .args([
            "-c",
            "{ \"$0\" countries; echo \"code $?\" >&2; } | head -1",
        ])
        .arg(env!("CARGO_BIN_EXE_ekorre"))
        .env("EKORRE_SOCKET", daemon.path("ekorred.sock"))
        .output()
        .unwrap();
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "code 0\n");
}
