//! The real binary over pipes, as a browser runs it, against a small daemon on a real socket.
#![cfg(unix)]

use std::{
    io::{BufReader, Read, Write},
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
};

use ekorre_core::{
    CountryEntry, CountryVerdict, ExitObservation, Mode, Protection, SourceId, TunnelState,
    UnixMillis,
    ipc::{self, ClientMessage, Event, Lease, Outcome, Request, Response, ServerMessage, Status},
};
use serde_json::{Value, json};
use tempfile::TempDir;

const ORIGIN: &str = "chrome-extension://leeikoohafhcndfghgilapfkkdagofgi/";
const HELLO: &str = r#"{"id":1,"request":{"type":"hello","protocol":1}}"#;
const LEASE_ID: &str = "0b7f3d0e-6c55-4a0b-8a53-3f5a3a1f2c11";

/// Answers one client the way `ekorred` does. `seen` gets every request.
struct Daemon {
    seen: mpsc::Receiver<Request>,
    connections: mpsc::Receiver<UnixStream>,
    socket: PathBuf,
    _folder: TempDir,
}

impl Daemon {
    fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let socket = folder.path().join("ekorred.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        let (sender, seen) = mpsc::channel();
        let (connection_sender, connections) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                connection_sender.send(stream.try_clone().unwrap()).unwrap();
                let sender = sender.clone();
                thread::spawn(move || answer(&stream, &sender));
            }
        });
        Self {
            seen,
            connections,
            socket,
            _folder: folder,
        }
    }

    fn requests(&self) -> Vec<Request> {
        self.seen.try_iter().collect()
    }
}

fn answer(stream: &UnixStream, seen: &mpsc::Sender<Request>) {
    let mut reader = BufReader::new(stream);
    while let Ok(Some(ClientMessage { id, request })) = ipc::read_line(&mut reader) {
        let _ = seen.send(request.clone());
        let response = match request {
            Request::Hello { protocol } => Response::Welcome {
                protocol,
                daemon_version: "0.1.0".into(),
                installs_updates: false,
            },
            Request::GetStatus => Response::Status {
                status: Status::new(connected("SE")),
            },
            Request::ListCountries => Response::Countries {
                countries: vec![
                    CountryEntry {
                        on_request: true,
                        ..entry(Some("AL"))
                    },
                    entry(Some("DE")),
                    entry(Some("SE")),
                    entry(None),
                ],
            },
            Request::OpenLease { country } if country.as_str() == "DE" => Response::Lease {
                lease: Lease {
                    id: LEASE_ID.parse().unwrap(),
                    country,
                    host: [127, 0, 0, 1].into(),
                    port: 49731,
                    username: "k3v9".into(),
                    password: ekorre_core::Secret::new("b1946ac92492d234"),
                },
            },
            Request::OpenLease { .. } => {
                let error = ipc::IpcError {
                    code: ipc::ErrorCode::NoProxyForCountry,
                    message: "No proxy is set up for France.".into(),
                };
                let outcome = Outcome::Error(error);
                send(stream, &ServerMessage::Response { id, outcome });
                continue;
            }
            _ => Response::Done,
        };
        let outcome = Outcome::Ok(response);
        send(stream, &ServerMessage::Response { id, outcome });
    }
}

fn send(mut stream: &UnixStream, message: &ServerMessage) {
    let _ = stream.write_all(&ipc::encode_line(message).unwrap());
}

fn entry(country: Option<&str>) -> CountryEntry {
    CountryEntry {
        country: country.map(|code| code.parse().unwrap()),
        sources: 1,
        disputed: false,
        on_request: false,
    }
}

fn connected(country: &str) -> TunnelState {
    TunnelState::Connected {
        country: country.parse().unwrap(),
        mode: Mode::Tunnel,
        source: SourceId(uuid::Uuid::nil()),
        exit: None,
        since: UnixMillis(0),
    }
}

/// The host as a browser sees it.
struct Host(Child);

impl Host {
    fn start(socket: &Path, arguments: &[&str]) -> Self {
        let home = socket.parent().unwrap();
        Self(
            Command::new(env!("CARGO_BIN_EXE_ekorre-nmh"))
                .args(arguments)
                .env("EKORRE_SOCKET", socket)
                .env("HOME", home)
                .env_remove("XDG_CONFIG_HOME")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }

    fn write(&mut self, bytes: &[u8]) {
        self.0.stdin.as_mut().unwrap().write_all(bytes).unwrap();
    }

    fn send(&mut self, body: &str) {
        self.write(&frame(body));
    }

    fn receive(&mut self) -> Value {
        let stdout = self.0.stdout.as_mut().unwrap();
        let mut length = [0; 4];
        stdout.read_exact(&mut length).unwrap();
        let mut body = vec![0; u32::from_le_bytes(length) as usize];
        stdout.read_exact(&mut body).unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    /// Closes stdin and gives the exit status, the rest of stdout, and stderr.
    fn finish(mut self) -> (bool, Vec<u8>, String) {
        drop(self.0.stdin.take());
        let output = self.0.wait_with_output().unwrap();
        (
            output.status.success(),
            output.stdout,
            String::from_utf8(output.stderr).unwrap(),
        )
    }
}

/// Every supported platform is little endian, and the test says so instead of asking the platform.
fn frame(body: &str) -> Vec<u8> {
    let mut frame = u32::try_from(body.len()).unwrap().to_le_bytes().to_vec();
    frame.extend(body.as_bytes());
    frame
}

fn ok(id: u64, response: &Value) -> Value {
    json!({"kind": "response", "id": id, "outcome": {"ok": response}})
}

#[test]
fn an_extension_pairs_lists_countries_and_opens_a_lease() {
    let daemon = Daemon::start();
    let mut host = Host::start(&daemon.socket, &[ORIGIN]);

    host.send(HELLO);
    let desktop = json!({"protection": "full_device", "country": "SE"});
    assert_eq!(
        host.receive(),
        ok(
            1,
            &json!({"type": "welcome", "protocol": 1, "desktop": desktop})
        )
    );
    host.send(r#"{"id":2,"request":{"type":"list_countries"}}"#);
    assert_eq!(
        host.receive(),
        ok(
            2,
            &json!({"type": "countries", "countries": ["DE", "SE", "AL"]})
        )
    );
    host.send(r#"{"id":3,"request":{"type":"open_lease","country":"DE"}}"#);
    let lease = json!({
        "id": LEASE_ID, "country": "DE", "host": "127.0.0.1", "port": 49731,
        "username": "k3v9", "password": "b1946ac92492d234",
    });
    assert_eq!(
        host.receive(),
        ok(3, &json!({"type": "lease", "lease": lease}))
    );
    host.send(r#"{"id":4,"request":{"type":"open_lease","country":"FR"}}"#);
    assert_eq!(
        host.receive()["outcome"]["error"]["code"],
        "no_proxy_for_country"
    );
    host.send(&format!(
        r#"{{"id":5,"request":{{"type":"close_lease","lease":"{LEASE_ID}"}}}}"#
    ));
    assert_eq!(host.receive(), ok(5, &json!({"type": "done"})));

    // The browser closes the pipe. That is a normal end, not a lost daemon.
    assert_eq!(host.finish(), (true, vec![], String::new()));
}

#[test]
fn events_are_passed_on_and_a_lost_daemon_can_come_back() {
    let daemon = Daemon::start();
    let mut host = Host::start(&daemon.socket, &[ORIGIN]);
    host.send(HELLO);
    host.receive();
    let connection = daemon.connections.recv().unwrap();

    let mut disputed = connected("DE");
    if let TunnelState::Connected { exit, .. } = &mut disputed {
        *exit = Some(ExitObservation {
            ip: "198.51.100.24".parse().unwrap(),
            country: Some("BE".parse().unwrap()),
            verdict: CountryVerdict::Disputed,
            observed_at: UnixMillis(0),
        });
    }
    let changes = [
        connected("SE"),
        TunnelState::Disconnecting,
        TunnelState::Disconnected {
            blocking: false,
            resume: None,
        },
        connected("DE"),
        // The exit check answers after the connection is up.
        disputed,
    ];
    for state in changes {
        let status = Status::new(state);
        send(
            &connection,
            &ServerMessage::Event {
                event: Event::StatusChanged { status },
            },
        );
    }
    // Only a change that the extension can see is sent on.
    let changed = |protection: Protection, country: Option<&str>| {
        json!({"kind": "event", "event": {
            "type": "desktop_changed",
            "desktop": {"protection": protection, "country": country},
        }})
    };
    assert_eq!(host.receive(), changed(Protection::None, None));
    assert_eq!(host.receive(), changed(Protection::FullDevice, Some("DE")));
    let mut other_country = changed(Protection::FullDevice, Some("DE"));
    other_country["event"]["desktop"]["seen"] = json!("BE");
    assert_eq!(host.receive(), other_country);

    let lease = LEASE_ID.parse().unwrap();
    send(
        &connection,
        &ServerMessage::Event {
            event: Event::LeaseEnded { lease },
        },
    );
    assert_eq!(
        host.receive(),
        json!({"kind": "event", "event": {"type": "lease_ended", "lease": LEASE_ID}})
    );

    connection.shutdown(std::net::Shutdown::Both).unwrap();
    assert_eq!(
        host.receive(),
        json!({"kind": "event", "event": {"type": "daemon_lost"}})
    );
    host.send(r#"{"id":2,"request":{"type":"open_lease","country":"DE"}}"#);
    assert_eq!(host.receive()["outcome"]["error"]["code"], "internal");
    host.send(r#"{"id":3,"request":{"type":"hello","protocol":1}}"#);
    assert_eq!(host.receive()["outcome"]["ok"]["type"], "welcome");
    // A bad-protocol Hello must fail without tearing down the active session.
    host.send(r#"{"id":4,"request":{"type":"hello","protocol":99}}"#);
    assert_eq!(
        host.receive()["outcome"]["error"]["code"],
        "protocol_mismatch"
    );
    host.send(r#"{"id":5,"request":{"type":"list_countries"}}"#);
    assert_eq!(host.receive()["outcome"]["ok"]["type"], "countries");
}

#[test]
fn pre_welcome_status_events_do_not_regress_welcome_snapshot() {
    let folder = tempfile::tempdir().unwrap();
    let socket = folder.path().join("ekorred.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut reader = BufReader::new(&stream);
        while let Ok(Some(ClientMessage { id, request })) = ipc::read_line(&mut reader) {
            match request {
                Request::Hello { protocol } => send(
                    &stream,
                    &ServerMessage::Response {
                        id,
                        outcome: Outcome::Ok(Response::Welcome {
                            protocol,
                            daemon_version: "0.1.0".into(),
                            installs_updates: false,
                        }),
                    },
                ),
                Request::Subscribe => {
                    send(
                        &stream,
                        &ServerMessage::Response {
                            id,
                            outcome: Outcome::Ok(Response::Done),
                        },
                    );
                    // Stale event sent before the GetStatus reply.
                    send(
                        &stream,
                        &ServerMessage::Event {
                            event: Event::StatusChanged {
                                status: Status::new(TunnelState::Disconnected {
                                    blocking: false,
                                    resume: None,
                                }),
                            },
                        },
                    );
                }
                Request::GetStatus => {
                    send(
                        &stream,
                        &ServerMessage::Response {
                            id,
                            outcome: Outcome::Ok(Response::Status {
                                status: Status::new(connected("SE")),
                            }),
                        },
                    );
                    // Fresh event sent after the GetStatus reply must still arrive.
                    send(
                        &stream,
                        &ServerMessage::Event {
                            event: Event::StatusChanged {
                                status: Status::new(connected("DE")),
                            },
                        },
                    );
                }
                _ => send(
                    &stream,
                    &ServerMessage::Response {
                        id,
                        outcome: Outcome::Ok(Response::Done),
                    },
                ),
            }
        }
    });

    let mut host = Host::start(&socket, &[ORIGIN]);
    host.send(HELLO);
    let welcome = host.receive();
    assert_eq!(welcome["outcome"]["ok"]["desktop"]["country"], "SE");
    let next = host.receive();
    assert_eq!(next["event"]["type"], "desktop_changed");
    assert_eq!(next["event"]["desktop"]["country"], "DE");
}

/// The rule that Mozilla's consent and the threat model rest on.
#[test]
fn a_message_with_a_password_ends_the_connection_and_never_reaches_the_daemon() {
    let fixtures: Value =
        serde_json::from_str(include_str!("../../../fixtures/native-messages.json")).unwrap();
    let refused = fixtures["refused_by_host"].as_array().unwrap();
    assert!(!refused.is_empty());
    for message in refused {
        let daemon = Daemon::start();
        let mut host = Host::start(&daemon.socket, &[ORIGIN]);
        host.send(HELLO);
        host.receive();
        daemon.requests();
        host.send(&message.to_string());
        let (succeeded, stdout, stderr) = host.finish();
        assert!(!succeeded, "{message}");
        assert_eq!(stdout, b"", "{message}");
        assert!(!stderr.contains("s3cret"), "{stderr}");
        // `Client` sends a last `get_status` to close the connection.
        let after = daemon.requests();
        assert!(
            after.iter().all(|request| *request == Request::GetStatus),
            "{after:?}"
        );
    }
}

#[test]
fn bad_frames_end_the_host() {
    let oversized = |length: u32| length.to_le_bytes().to_vec();
    let half_a_message = frame(HELLO)[..20].to_vec();
    for (bytes, reason) in [
        // Above Chrome's 1 MiB, and just above this host's own 64 KiB. Neither body is read.
        (oversized(1024 * 1024 + 1), "too long"),
        (oversized(64 * 1024 + 1), "too long"),
        (vec![1, 0], "ended inside a message"),
        (half_a_message, "ended inside a message"),
        (frame("{\"id\":1,"), "not valid at line 1"),
        (frame(""), "not valid at line 1"),
    ] {
        let daemon = Daemon::start();
        let mut host = Host::start(&daemon.socket, &[ORIGIN]);
        host.write(&bytes);
        let (succeeded, stdout, stderr) = host.finish();
        assert!(!succeeded);
        assert_eq!(stdout, b"");
        assert!(stderr.contains(reason), "{stderr}");
        assert_eq!(daemon.requests(), []);
    }
}

#[test]
fn a_message_of_exactly_the_limit_is_read() {
    let daemon = Daemon::start();
    let mut host = Host::start(&daemon.socket, &[ORIGIN]);
    let padding = " ".repeat(64 * 1024 - HELLO.len());
    host.send(&format!("{HELLO}{padding}"));
    assert_eq!(host.receive()["outcome"]["ok"]["type"], "welcome");
}

#[test]
fn the_extension_must_say_hello_with_the_same_version() {
    let daemon = Daemon::start();
    let mut host = Host::start(&daemon.socket, &[ORIGIN]);
    host.send(r#"{"id":1,"request":{"type":"list_countries"}}"#);
    assert_eq!(
        host.receive()["outcome"]["error"]["code"],
        "invalid_request"
    );
    host.send(r#"{"id":2,"request":{"type":"hello","protocol":2}}"#);
    assert_eq!(
        host.receive()["outcome"]["error"]["code"],
        "protocol_mismatch"
    );
    assert_eq!(daemon.requests(), []);
}

#[test]
fn a_service_that_is_not_running_is_an_answer_and_not_a_crash() {
    let folder = tempfile::tempdir().unwrap();
    let mut host = Host::start(&folder.path().join("ekorred.sock"), &[ORIGIN]);
    host.send(HELLO);
    assert_eq!(
        host.receive()["outcome"]["error"]["message"],
        "The Ekorre desktop service is not running."
    );
    assert!(host.finish().0);
}

#[test]
fn another_extension_is_turned_away_until_a_manifest_lists_it() {
    let daemon = Daemon::start();
    let id = "a".repeat(32);
    let origin = format!("chrome-extension://{id}/");
    let (succeeded, _, stderr) = Host::start(&daemon.socket, &[&origin]).finish();
    assert!(!succeeded);
    assert!(stderr.contains("not allowed to pair"), "{stderr}");

    let install = [
        "install",
        "--browser",
        "chrome",
        "--chrome-extension-id",
        &id,
    ];
    assert!(Host::start(&daemon.socket, &install).finish().0);
    let mut host = Host::start(&daemon.socket, &[&origin]);
    host.send(HELLO);
    assert_eq!(host.receive()["outcome"]["ok"]["type"], "welcome");
    assert!(host.finish().0);
}
