//! The blocking client against a small daemon on a real socket.

use std::{
    io::{BufRead, BufReader, Read, Write},
    thread::{self, JoinHandle},
};

use ekorre_core::ipc::{
    self, Client, ClientError, ClientMessage, ErrorCode, Event, IpcAddress, IpcError, Outcome,
    PROTOCOL_VERSION, Request, Response, ServerMessage,
};
use interprocess::local_socket::{
    GenericFilePath, ListenerOptions, Stream, ToFsName, traits::ListenerExt,
};
use tempfile::TempDir;

/// One accepted connection, seen from the daemon.
struct Peer(BufReader<Stream>);

impl Peer {
    fn receive(&mut self) -> Option<ClientMessage> {
        ipc::read_line(&mut self.0).unwrap()
    }

    fn send(&mut self, message: &ServerMessage) {
        self.0
            .get_mut()
            .write_all(&ipc::encode_line(message).unwrap())
            .unwrap();
    }

    fn reply(&mut self, id: u64, response: Response) {
        self.send(&ServerMessage::Response {
            id,
            outcome: Outcome::Ok(response),
        });
    }

    fn welcome(&mut self) {
        let hello = self.receive().unwrap();
        assert_eq!(
            hello.request,
            Request::Hello {
                protocol: PROTOCOL_VERSION
            }
        );
        let daemon_version = "0.1.0".to_owned();
        self.reply(
            hello.id,
            Response::Welcome {
                protocol: PROTOCOL_VERSION,
                daemon_version,
                installs_updates: true,
            },
        );
    }
}

/// Accepts one connection in a temporary folder and hands it to `serve`.
fn daemon<T: Send + 'static>(
    serve: impl FnOnce(Peer) -> T + Send + 'static,
) -> (IpcAddress, JoinHandle<T>, TempDir) {
    let folder = tempfile::tempdir().unwrap();
    let path = if cfg!(windows) {
        format!(r"\\.\pipe\ekorre-test-{}", uuid::Uuid::new_v4()).into()
    } else {
        folder.path().join("ekorred.sock")
    };
    let name = path.as_path().to_fs_name::<GenericFilePath>().unwrap();
    let listener = ListenerOptions::new().name(name).create_sync().unwrap();
    let thread = thread::spawn(move || {
        let stream = listener.incoming().next().unwrap().unwrap();
        serve(Peer(BufReader::new(stream)))
    });
    (IpcAddress::new(path), thread, folder)
}

#[test]
fn replies_reach_their_callers_in_any_order() {
    let (address, daemon, _folder) = daemon(|mut peer| {
        peer.welcome();
        let requests = [peer.receive().unwrap(), peer.receive().unwrap()];
        for message in requests.iter().rev() {
            let response = match message.request {
                Request::Subscribe => Response::Done,
                Request::ListTemplates => Response::Templates { templates: vec![] },
                _ => panic!("unexpected request"),
            };
            peer.reply(message.id, response);
        }
        peer
    });
    let (client, _events) = Client::connect(&address).unwrap();
    thread::scope(|scope| {
        let first = scope.spawn(|| client.call(Request::Subscribe).unwrap());
        let second = scope.spawn(|| client.call(Request::ListTemplates).unwrap());
        assert_eq!(first.join().unwrap(), Response::Done);
        assert_eq!(
            second.join().unwrap(),
            Response::Templates { templates: vec![] }
        );
    });
    daemon.join().unwrap();
}

#[test]
fn events_arrive_in_order_and_end_with_the_daemon() {
    let (address, daemon, _folder) = daemon(|mut peer| {
        peer.welcome();
        let subscribe = peer.receive().unwrap();
        peer.reply(subscribe.id, Response::Done);
        for port in [25, 993] {
            peer.send(&ServerMessage::Event {
                event: Event::PortRefused { port },
            });
        }
    });
    let (client, events) = Client::connect(&address).unwrap();
    assert_eq!(client.call(Request::Subscribe).unwrap(), Response::Done);
    daemon.join().unwrap();
    let received: Vec<Event> = events.collect();
    assert_eq!(
        received,
        [
            Event::PortRefused { port: 25 },
            Event::PortRefused { port: 993 }
        ]
    );
    assert!(matches!(
        client.call(Request::GetStatus),
        Err(ClientError::Disconnected)
    ));
}

#[test]
fn a_call_ends_when_the_daemon_goes_away_without_an_answer() {
    let (address, daemon, _folder) = daemon(|mut peer| {
        peer.welcome();
        peer.receive().unwrap();
    });
    let (client, _events) = Client::connect(&address).unwrap();
    assert!(matches!(
        client.call(Request::GetUsage),
        Err(ClientError::Disconnected)
    ));
    daemon.join().unwrap();
}

#[test]
fn an_error_from_the_daemon_keeps_its_code() {
    let error = IpcError {
        code: ErrorCode::ProtocolMismatch,
        message: "Install Ekorre again. Its parts have different versions.".into(),
    };
    let sent = error.clone();
    let (address, daemon, _folder) = daemon(move |mut peer| {
        let hello = peer.receive().unwrap();
        peer.send(&ServerMessage::Response {
            id: hello.id,
            outcome: Outcome::Error(sent),
        });
    });
    match Client::connect(&address) {
        Err(ClientError::Refused(received)) => assert_eq!(received, error),
        other => panic!("{:?}", other.map(|_| ())),
    }
    daemon.join().unwrap();
}

/// Each method against the reply that the shared fixtures hold for its request, and against another
/// one.
#[test]
fn each_method_takes_only_the_reply_to_its_own_request() {
    let fixtures: serde_json::Value =
        serde_json::from_str(include_str!("../../../fixtures/ipc-messages.json")).unwrap();
    let mut requests: Vec<ClientMessage> =
        serde_json::from_value(fixtures["client"].clone()).unwrap();
    // `connect` sends the first, and no client needs the second, because core has the presets.
    requests.retain(|message| {
        !matches!(
            message.request,
            Request::Hello { .. } | Request::ListTemplates
        )
    });
    let messages: Vec<ServerMessage> = serde_json::from_value(fixtures["server"].clone()).unwrap();
    let replies: Vec<Response> = messages
        .into_iter()
        .filter_map(|message| match message {
            ServerMessage::Response {
                outcome: Outcome::Ok(response),
                ..
            } => Some(response),
            _ => None,
        })
        .collect();
    let reply_to = move |request: &Request| {
        let is_answer = |response: &&Response| match request {
            Request::GetStatus => matches!(response, Response::Status { .. }),
            Request::ListCountries => matches!(response, Response::Countries { .. }),
            Request::ListSources => matches!(response, Response::Sources { .. }),
            Request::Import { .. } => matches!(response, Response::ImportReport { .. }),
            Request::AddAccount { .. } => matches!(response, Response::SourceAdded { .. }),
            Request::Probe { .. } => matches!(response, Response::ProbeReport { .. }),
            Request::GetUsage => matches!(response, Response::Usage { .. }),
            Request::GetSettings => matches!(response, Response::Settings { .. }),
            Request::ExportConfig { .. } => matches!(response, Response::Config { .. }),
            Request::OpenLease { .. } => matches!(response, Response::Lease { .. }),
            Request::CheckForUpdate => matches!(response, Response::LatestRelease { .. }),
            Request::PrepareUpdate => matches!(response, Response::UpdateReady { .. }),
            _ => matches!(response, Response::Done),
        };
        replies.iter().find(is_answer).unwrap().clone()
    };
    let (address, daemon, _folder) = daemon(move |mut peer| {
        peer.welcome();
        let mut seen = Vec::new();
        // Each request comes twice: first with its own reply, then with one that no method takes.
        while let Some(first) = peer.receive() {
            peer.reply(first.id, reply_to(&first.request));
            let Some(second) = peer.receive() else { break };
            assert_eq!(second.request, first.request);
            peer.reply(second.id, Response::Templates { templates: vec![] });
            seen.push(first.request);
        }
        seen
    });
    let (client, _events) = Client::connect(&address).unwrap();

    let mut sent = Vec::new();
    for ClientMessage { request, .. } in requests {
        let send = || -> Result<(), ClientError> {
            match request.clone() {
                Request::Hello { .. } | Request::ListTemplates => unreachable!("removed above"),
                Request::Subscribe => client.subscribe(),
                Request::GetStatus => client.status().map(drop),
                Request::Connect { country } => client.connect_to(country),
                Request::ChangeSession {
                    source,
                    country,
                    mode,
                    minutes,
                } => client.change_session(source, country, mode, minutes),
                Request::Disconnect => client.disconnect(),
                Request::SignInToNetwork { minutes } => client.sign_in_to_network(minutes),
                Request::ListCountries => client.list_countries().map(drop),
                Request::ListSources => client.list_sources().map(drop),
                Request::Import {
                    text,
                    default_scheme,
                    country,
                    dry_run,
                } => client
                    .import(text, default_scheme, country, dry_run)
                    .map(drop),
                Request::AddAccount { account } => client.add_account(account).map(drop),
                Request::RemoveSource { source } => client.remove_source(source),
                Request::SetCountry { source, country } => {
                    client.set_source_country(source, country)
                }
                Request::Probe { source, country } => client.probe(source, country).map(drop),
                Request::GetUsage => client.get_usage().map(drop),
                Request::GetSettings => client.get_settings().map(drop),
                Request::SetSettings { settings } => client.set_settings(settings),
                Request::ExportConfig { include_secrets } => {
                    client.export_config(include_secrets).map(drop)
                }
                Request::ImportConfig { document } => client.import_config(document),
                Request::OpenLease { country } => client.open_lease(country).map(drop),
                Request::CloseLease { lease } => client.close_lease(lease),
                Request::CheckForUpdate => client.check_for_update().map(drop),
                Request::PrepareUpdate => client.prepare_update().map(drop),
                Request::InstallUpdate { version } => client.install_update(version),
            }
        };
        send().unwrap();
        assert!(matches!(send(), Err(ClientError::UnexpectedReply)));
        sent.push(request);
    }
    drop(client);
    assert_eq!(daemon.join().unwrap(), sent);
}

#[test]
fn a_request_that_is_too_long_fails_alone() {
    let (address, daemon, _folder) = daemon(|mut peer| {
        peer.welcome();
        let next = peer.receive().unwrap();
        peer.reply(next.id, Response::Done);
    });
    let (client, _events) = Client::connect(&address).unwrap();
    let import = Request::Import {
        text: ekorre_core::Secret::new("x".repeat(ipc::MAX_MESSAGE_BYTES)),
        default_scheme: ekorre_core::Scheme::Http,
        country: None,
        dry_run: true,
    };
    assert!(matches!(client.call(import), Err(ClientError::TooLong)));
    assert_eq!(client.call(Request::Disconnect).unwrap(), Response::Done);
    daemon.join().unwrap();
}

/// Leases end when the connection closes, so a dropped client must not leave it open.
#[test]
fn dropping_the_client_closes_the_connection() {
    let (address, daemon, _folder) = daemon(|mut peer| {
        peer.welcome();
        // Answer whatever comes, as the real daemon does, until the client is gone.
        while let Some(message) = peer.receive() {
            peer.reply(message.id, Response::Done);
        }
    });
    let (client, events) = Client::connect(&address).unwrap();
    drop(client);
    assert_eq!(events.count(), 0);
    daemon.join().unwrap();
}

#[test]
fn a_daemon_that_is_not_running_is_unreachable() {
    let folder = tempfile::tempdir().unwrap();
    let address = IpcAddress::new(folder.path().join("ekorred.sock"));
    assert!(matches!(
        Client::connect(&address),
        Err(ClientError::Unreachable(_))
    ));
}

#[test]
fn a_peer_that_speaks_another_protocol_is_disconnected() {
    let (address, daemon, _folder) = daemon(|mut peer| {
        let mut line = String::new();
        peer.0.read_line(&mut line).unwrap();
        peer.0
            .get_mut()
            .write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
            .unwrap();
        // The client closes its end. A reset instead of an end of file is fine too.
        let _ = peer.0.read_to_end(&mut Vec::new());
    });
    assert!(matches!(
        Client::connect(&address),
        Err(ClientError::Disconnected)
    ));
    daemon.join().unwrap();
}

#[test]
fn welcome_rejects_protocol_or_id_mismatch() {
    for (reply_id, protocol) in [(999, PROTOCOL_VERSION), (1, PROTOCOL_VERSION + 1)] {
        let (address, daemon, _folder) = daemon(move |mut peer| {
            let _hello = peer.receive().unwrap();
            peer.reply(
                reply_id,
                Response::Welcome {
                    protocol,
                    daemon_version: "0.4.0".into(),
                    installs_updates: false,
                },
            );
        });
        assert!(matches!(
            Client::connect(&address),
            Err(ClientError::UnexpectedReply)
        ));
        daemon.join().unwrap();
    }
}

#[test]
fn events_pipelined_with_welcome_are_not_dropped() {
    let (address, daemon, _folder) = daemon(|mut peer| {
        let hello = peer.receive().unwrap();
        let welcome = ipc::encode_line(&ServerMessage::Response {
            id: hello.id,
            outcome: Outcome::Ok(Response::Welcome {
                protocol: PROTOCOL_VERSION,
                daemon_version: "0.4.0".into(),
                installs_updates: false,
            }),
        })
        .unwrap();
        let event = ipc::encode_line(&ServerMessage::Event {
            event: Event::PortRefused { port: 25 },
        })
        .unwrap();
        let mut combined = welcome;
        combined.extend_from_slice(&event);
        peer.0.get_mut().write_all(&combined).unwrap();
    });
    let (_client, events) = Client::connect(&address).unwrap();
    daemon.join().unwrap();
    let received: Vec<Event> = events.collect();
    assert_eq!(received, [Event::PortRefused { port: 25 }]);
}
