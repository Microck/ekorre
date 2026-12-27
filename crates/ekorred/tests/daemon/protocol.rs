use std::{
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::net::UnixStream,
    time::Duration,
};

use ekorre_core::{
    Protection, Scheme, Secret,
    ipc::{
        ErrorCode, Event, IpcError, MAX_MESSAGE_BYTES, Outcome, Request, Response, ServerMessage,
        decode_line,
    },
};

use super::{Daemon, code};

/// A client that can also say the wrong thing.
struct Raw(BufReader<UnixStream>);

impl Raw {
    fn connect(daemon: &Daemon) -> Self {
        let socket = UnixStream::connect(daemon.folder.path().join("ekorred.sock")).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        Self(BufReader::new(socket))
    }

    fn send(&mut self, line: &str) {
        self.0.get_mut().write_all(line.as_bytes()).unwrap();
        self.0.get_mut().write_all(b"\n").unwrap();
    }

    /// `None` when the daemon hung up.
    fn read(&mut self) -> Option<ServerMessage> {
        let mut line = Vec::new();
        let length = self.0.read_until(b'\n', &mut line).unwrap_or_else(|error| {
            // A reset is another way to hang up. Silence is not.
            assert_eq!(error.kind(), ErrorKind::ConnectionReset, "no answer");
            0
        });
        (length > 0).then(|| decode_line(&line).unwrap())
    }

    fn refusal(&mut self) -> (u64, IpcError) {
        match self.read() {
            Some(ServerMessage::Response {
                id,
                outcome: Outcome::Error(error),
            }) => (id, error),
            other => panic!("{other:?}"),
        }
    }
}

const HELLO: &str = r#"{"id":1,"request":{"type":"hello","protocol":1}}"#;

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_starts_with_hello_in_the_same_version() {
    let daemon = Daemon::start().await;
    tokio::task::block_in_place(|| {
        let mut client = Raw::connect(&daemon);
        client.send(r#"{"id":7,"request":{"type":"get_status"}}"#);
        let (id, error) = client.refusal();
        assert_eq!((id, error.code), (7, ErrorCode::InvalidRequest));
        assert_eq!(client.read(), None);

        let mut client = Raw::connect(&daemon);
        client.send(r#"{"id":1,"request":{"type":"hello","protocol":2}}"#);
        let (_, error) = client.refusal();
        assert_eq!(error.code, ErrorCode::ProtocolMismatch);
        assert_eq!(client.read(), None);

        let mut client = Raw::connect(&daemon);
        client.send(HELLO);
        assert_eq!(
            client.read(),
            Some(ServerMessage::Response {
                id: 1,
                outcome: Outcome::Ok(Response::Welcome {
                    protocol: 1,
                    daemon_version: env!("CARGO_PKG_VERSION").into(),
                    installs_updates: false,
                }),
            })
        );
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn nonsense_gets_an_answer_or_ends_the_connection() {
    let daemon = Daemon::start().await;
    tokio::task::block_in_place(|| {
        let mut client = Raw::connect(&daemon);
        client.send(HELLO);
        client.read();
        client.send(r#"{"id":5,"request":{"type":"run_program","path":"/bin/sh"}}"#);
        let (id, error) = client.refusal();
        assert_eq!((id, error.code), (5, ErrorCode::InvalidRequest));
        // The connection is still good.
        client.send(r#"{"id":6,"request":{"type":"get_usage"}}"#);
        assert!(matches!(
            client.read(),
            Some(ServerMessage::Response { id: 6, .. })
        ));
        client.send("no json at all");
        assert_eq!(client.read(), None);

        let mut client = Raw::connect(&daemon);
        client.send(HELLO);
        client.read();
        // The daemon may hang up before all of it is written.
        let _ = client
            .0
            .get_mut()
            .write_all(&vec![b' '; MAX_MESSAGE_BYTES + 1]);
        assert_eq!(client.read(), None);
    });
}

/// Each connection costs the daemon a file, and it needs those for the tunnel.
#[tokio::test(flavor = "multi_thread")]
async fn silent_connections_cannot_pile_up() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    tokio::task::block_in_place(|| {
        let mut silent: Vec<Raw> = (0..100).map(|_| Raw::connect(&daemon)).collect();
        // Long before the time limit for `hello`, which would close them all.
        assert_eq!(silent.last_mut().unwrap().read(), None);
    });
    // Whoever said hello before is not affected, and there is room again once they are gone.
    assert_eq!(session.status().protection, Protection::None);
    super::within(async {
        loop {
            let address = super::address(&daemon.folder);
            let connect = || ekorre_core::ipc::Client::connect(&address).is_ok();
            if tokio::task::block_in_place(connect) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn events_go_to_every_subscriber_and_to_no_one_else() {
    let daemon = Daemon::start().await;
    let (mut first, mut second) = (daemon.connect(), daemon.connect());
    let mut silent = tokio::task::block_in_place(|| {
        let mut client = Raw::connect(&daemon);
        client.send(HELLO);
        client.read();
        client
    });
    first.change_settings(|settings| settings.failover = false);
    for session in [&mut first, &mut second] {
        let settings = session
            .event(|event| match event {
                Event::SettingsChanged { settings } => Some(settings),
                _ => None,
            })
            .await;
        assert!(!settings.failover);
    }
    tokio::task::block_in_place(|| {
        silent.send(r#"{"id":2,"request":{"type":"get_status"}}"#);
        assert!(matches!(
            silent.read(),
            Some(ServerMessage::Response { id: 2, .. })
        ));
    });
}

/// Requests that need no proxy. The other tests cover the rest.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_daemon_answers_every_question() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    assert_eq!(session.status().protection, Protection::None);
    assert_eq!(
        session.ask(Request::ListCountries),
        Response::Countries { countries: vec![] }
    );
    let Response::Templates { templates } = session.ask(Request::ListTemplates) else {
        panic!("no templates");
    };
    assert!(
        templates
            .iter()
            .any(|template| template.id == "decodo-residential")
    );
    let Response::Usage { usage } = session.ask(Request::GetUsage) else {
        panic!("no usage");
    };
    assert_eq!(usage.month.billing_estimate(), 0);
    assert_eq!(session.ask(Request::Disconnect), Response::Done);
    let error = session.refusal(Request::Connect {
        country: code("SE"),
    });
    assert_eq!(error.code, ErrorCode::NoProxyForCountry);
    assert_eq!(error.message, "No proxy is set up for Sweden.");
    let error = session.refusal(Request::SetSettings {
        settings: ekorre_core::Settings {
            exit_check_url: "http://insecure.test/".into(),
            ..session.settings()
        },
    });
    assert_eq!(error.code, ErrorCode::InvalidConfig);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_daemon_does_not_take_over_the_socket() {
    let daemon = Daemon::start().await;
    let options = ekorred::Options {
        address: super::address(&daemon.folder),
        state_dir: daemon.folder.path().join("other"),
        countries: "missing".into(),
        updates: super::no_updates(),
    };
    let platform = std::sync::Arc::new(ekorre_net::testing::TestPlatform::default());
    let tls = ekorre_net::testing::client_tls();
    let result = ekorred::run(options, platform, tls, || {}, std::future::pending()).await;
    let error = result.unwrap_err().to_string();
    assert_eq!(error, "another Ekorre service already uses this socket");
    assert_eq!(daemon.connect().status().protection, Protection::None);
}

/// Lines that were saved before Ekorre could ask for a country work the same way, because the
/// configuration did not change.
#[tokio::test(flavor = "multi_thread")]
async fn a_saved_line_of_a_known_provider_leads_to_every_country() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let import = |text: &str| Request::Import {
        text: Secret::new(text),
        default_scheme: Scheme::Http,
        country: Some(code("IL")),
        dry_run: false,
    };
    session.ask(import("203.0.113.7:8080"));
    let refused = Request::Connect {
        country: code("DE"),
    };
    assert_eq!(session.refusal(refused).code, ErrorCode::NoProxyForCountry);
    session.ask(import("gate.decodo.com:10001:alice:s3cret"));
    let Response::Countries { countries } = session.ask(Request::ListCountries) else {
        panic!("no countries");
    };
    let facts = |wanted: &str| {
        let mut entries = countries.iter();
        let entry = entries.find(|entry| entry.country == Some(code(wanted)));
        entry.map(|entry| (entry.sources, entry.on_request))
    };
    assert_eq!(facts("IL"), Some((2, false)));
    assert_eq!(facts("DE"), Some((1, true)));
    // The file keeps what the user pasted.
    let Response::Config { document } = session.ask(Request::ExportConfig {
        include_secrets: false,
    }) else {
        panic!("no configuration");
    };
    assert!(document.to_json().contains("\"username\": \"alice\""));
}
