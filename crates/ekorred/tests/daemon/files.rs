use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command, sync::Arc};

use ekorre_core::{
    AccountSpec, Check, Config, ConfigExport, ErrorReason, ImportOutcome, Scheme, Secret,
    SessionMode, Settings, SourceId, SourceView, TunnelState,
    ipc::{ErrorCode, NewAccount, Request, Response},
    provider_presets,
};
use ekorre_net::{
    FirewallPolicy, PlatformEvent,
    testing::{ProxyKind, TestPlatform, udp_responder},
};

use super::{Daemon, code, ip, proxy, read, within};

fn account() -> NewAccount {
    NewAccount {
        spec: AccountSpec {
            template: provider_presets().remove(0),
            scheme: Scheme::Http,
            username: "alice".into(),
            port: None,
            countries: vec![code("SE")],
            session: SessionMode::Rotating,
        },
        password: Secret::new("pw"),
    }
}

fn mode(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test(flavor = "multi_thread")]
async fn passwords_stay_in_a_file_that_only_the_owner_reads() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    let source = session.add(&proxy, "SE");
    let secrets = daemon.state_file("secrets.json");
    assert_eq!(mode(&secrets), 0o600);
    assert_eq!(mode(secrets.parent().unwrap()), 0o700);
    assert_eq!(read(&secrets), format!(r#"{{"{}":"s3cret-pw"}}"#, source.0));
    assert_eq!(mode(&daemon.state_file("config.json")), 0o600);
    assert!(!read(&daemon.state_file("config.json")).contains("s3cret-pw"));
    assert!(!format!("{:?}", session.ask(Request::ListSources)).contains("s3cret-pw"));

    session.ask(Request::RemoveSource { source });
    assert_eq!(read(&secrets), "{}");
    let error = session.refusal(Request::RemoveSource { source });
    assert_eq!(error.code, ErrorCode::NotFound);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_export_rebuilds_the_configuration_elsewhere() {
    let first = Daemon::start().await;
    let session = first.connect();
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    let source = session.add(&proxy, "SE");
    let export = |include_secrets| match session.ask(Request::ExportConfig { include_secrets }) {
        Response::Config { document } => document,
        other => panic!("{other:?}"),
    };
    assert_eq!(export(false).secrets, None);
    let document = export(true);
    let secrets = document.secrets.as_ref().unwrap();
    assert_eq!(secrets[&source], Secret::new("s3cret-pw"));

    let second = Daemon::start().await;
    let mut session = second.connect();
    session.ask(Request::ImportConfig {
        document: document.clone(),
    });
    assert_eq!(session.sources(), [source]);
    session.ask(Request::Connect {
        country: code("SE"),
    });
    // The password came along, or the proxy would refuse.
    session.connected().await;

    let mut broken = document;
    broken.config.sources.clear();
    let error = session.refusal(Request::ImportConfig { document: broken });
    assert_eq!(
        error.code,
        ErrorCode::InvalidConfig,
        "a password without a proxy"
    );
    // Replacing everything also ends what used the old proxies.
    session.ask(Request::ImportConfig {
        document: ConfigExport {
            config: Config::default(),
            secrets: None,
        },
    });
    let status = session.blocked().await;
    assert!(
        matches!(
            status.state,
            TunnelState::Blocked {
                reason: ekorre_core::BlockReason::NoProxyForCountry,
                ..
            }
        ),
        "{status:?}"
    );
}

/// The user who replaces everything expects the old logins to be gone from the disk.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_configuration_takes_the_old_passwords_with_it() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let (first, second) = (
        proxy(ProxyKind::Http, "192.0.2.24").await,
        proxy(ProxyKind::Http, "192.0.2.25").await,
    );
    let (kept, dropped) = (session.add(&first, "SE"), session.add(&second, "SE"));
    for source in [kept, dropped] {
        session.ask(Request::Probe {
            source,
            country: None,
        });
    }
    let secrets = daemon.state_file("secrets.json");
    let probes = daemon.state_file("probes.json");
    for file in [&secrets, &probes] {
        assert!(read(file).contains(&dropped.0.to_string()));
    }

    let export = Request::ExportConfig {
        include_secrets: false,
    };
    let Response::Config { mut document } = session.ask(export) else {
        panic!("no configuration");
    };
    document.config.sources.retain(|source| source.id() == kept);
    let mut edited = document.clone();
    session.ask(Request::ImportConfig { document });
    assert_eq!(session.sources(), [kept]);
    // The file names no passwords, so a proxy that stays keeps the one it has.
    assert_eq!(read(&secrets), format!(r#"{{"{}":"s3cret-pw"}}"#, kept.0));
    assert!(!read(&probes).contains(&dropped.0.to_string()));

    // Replacing with an explicit Some(empty) secrets map deletes secrets omitted from the map,
    // and changing a source's endpoint clears its stale probe report.
    if let ekorre_core::ProxySource::Static(static_proxy) = &mut edited.config.sources[0] {
        static_proxy.port += 1;
    }
    edited.secrets = Some(Default::default());
    session.ask(Request::ImportConfig { document: edited });
    assert_eq!(read(&secrets), "{}");
    assert!(!read(&probes).contains(&kept.0.to_string()));

    session.ask(Request::ImportConfig {
        document: ConfigExport {
            config: Config::default(),
            secrets: None,
        },
    });
    assert_eq!(read(&secrets), "{}");
}

#[tokio::test(flavor = "multi_thread")]
async fn batch_import_deduplicates_repeated_lines_within_one_request() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let Response::ImportReport { rows } = session.ask(Request::Import {
        text: Secret::new("192.0.2.1:8080:alice:pw\n192.0.2.1:8080:alice:pw\n"),
        default_scheme: Scheme::Http,
        country: Some(code("SE")),
        dry_run: false,
    }) else {
        panic!("expected ImportReport");
    };
    assert!(matches!(rows[0].outcome, ImportOutcome::Parsed { .. }));
    assert!(matches!(
        rows[1].outcome,
        ImportOutcome::Invalid {
            reason: ekorre_core::ImportError::Duplicate
        }
    ));
    assert_eq!(session.sources().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_reports_every_row_and_saves_the_good_ones() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let import = |dry_run| {
        let response = session.ask(Request::Import {
            text: Secret::new("192.0.2.1:8080:alice:pw\nnot a proxy\n192.0.2.2:1080\n"),
            default_scheme: Scheme::Socks5,
            country: None,
            dry_run,
        });
        let Response::ImportReport { rows } = response else {
            panic!("{response:?}");
        };
        let is_parsed = |outcome: &ImportOutcome| matches!(outcome, ImportOutcome::Parsed { .. });
        rows.iter()
            .map(|row| is_parsed(&row.outcome))
            .collect::<Vec<_>>()
    };
    assert_eq!(import(true), [true, false, true]);
    assert_eq!(session.sources().len(), 0);
    assert_eq!(import(false), [true, false, true]);
    assert_eq!(session.sources().len(), 2);
    assert_eq!(
        import(false),
        [false, false, false],
        "they are in the list now"
    );
    assert_eq!(session.sources().len(), 2);
}

/// A list that no client can read would leave the user with proxies that they can neither see nor
/// remove.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_list_takes_no_more_and_stays_readable() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let import = |numbers: std::ops::Range<u32>, dry_run| {
        let list: Vec<String> = numbers
            .map(|number| {
                format!(
                    "10.0.{}.{}:8080:alice{number}:s3cret",
                    number >> 8,
                    number & 255
                )
            })
            .collect();
        Request::Import {
            text: Secret::new(list.join("\n")),
            default_scheme: Scheme::Http,
            country: Some(code("SE")),
            dry_run,
        }
    };
    let message = "There are 1001 proxies and accounts, and Ekorre takes at most 1000.";
    for dry_run in [true, false] {
        let error = session.refusal(import(0..1001, dry_run));
        assert_eq!(
            (error.code, &*error.message),
            (ErrorCode::InvalidConfig, message)
        );
    }
    assert_eq!(
        session.sources().len(),
        0,
        "nothing of a list that is too long"
    );

    session.ask(import(0..1000, false));
    assert_eq!(session.sources().len(), 1000);
    // All of these are known, so they add nothing and the import goes through.
    session.ask(import(0..1000, false));
    assert_eq!(session.sources().len(), 1000);

    for dry_run in [true, false] {
        let error = session.refusal(import(1000..1001, dry_run));
        assert_eq!(
            (error.code, &*error.message),
            (ErrorCode::InvalidConfig, message)
        );
    }
    let account = account();
    let error = session.refusal(Request::AddAccount { account });
    assert_eq!(error.message, message);
    assert_eq!(session.sources().len(), 1000);

    // What is saved can be read at the next start.
    drop(session);
    let daemon = Daemon::start_in(daemon.stop().await, TestPlatform::default()).await;
    assert_eq!(daemon.connect().sources().len(), 1000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_probe_finds_the_country_and_survives_a_restart() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let proxy = proxy(ProxyKind::Socks5, "198.51.100.24").await;
    proxy.route("9.9.9.9:53", udp_responder().await);
    let source = session.add(&proxy, "SE");
    session.ask(Request::SetCountry {
        source,
        country: None,
    });
    let error = session.refusal(Request::Connect {
        country: code("DE"),
    });
    assert_eq!(error.code, ErrorCode::NoProxyForCountry);

    let response = session.ask(Request::Probe {
        source,
        country: None,
    });
    let Response::ProbeReport { report } = response else {
        panic!("{response:?}");
    };
    assert_eq!((&report.tcp, &report.udp), (&Check::Works, &Check::Works));
    let exit = report.exit.unwrap();
    assert_eq!(
        (exit.ip, exit.country),
        (ip("198.51.100.24"), Some(code("DE")))
    );

    drop(session);
    let daemon = Daemon::start_in(daemon.stop().await, TestPlatform::default()).await;
    let mut session = daemon.connect();
    session.ask(Request::Connect {
        country: code("DE"),
    });
    session.connected().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clients_can_tell_an_account_and_a_chosen_country() {
    let daemon = Daemon::start().await;
    let session = daemon.connect();
    let proxy = proxy(ProxyKind::Http, "192.0.2.24").await;
    let source = session.add(&proxy, "SE");
    session.ask(Request::AddAccount { account: account() });
    let views = || -> Vec<SourceView> {
        match session.ask(Request::ListSources) {
            Response::Sources { sources } => sources,
            other => panic!("{other:?}"),
        }
    };
    let chosen = |view: &SourceView| (view.is_account, view.country_override);
    assert_eq!(
        views().iter().map(chosen).collect::<Vec<_>>(),
        [(false, Some(code("SE"))), (true, None)]
    );
    // The probe finds the same country, and nobody chose it.
    session.ask(Request::SetCountry {
        source,
        country: None,
    });
    session.ask(Request::Probe {
        source,
        country: None,
    });
    let view = views().remove(0);
    assert_eq!(chosen(&view), (false, None));
    assert_eq!(view.countries, [code("SE")]);
}

/// An empty list would look like lost proxies, and an empty export would make a backup of nothing.
#[tokio::test(flavor = "multi_thread")]
async fn damaged_files_are_never_shown_as_an_empty_configuration() {
    for (file, code_of_refusal) in [
        ("config.json", ErrorCode::InvalidConfig),
        ("secrets.json", ErrorCode::SecretStoreFailed),
    ] {
        let folder = Arc::new(tempfile::tempdir().unwrap());
        let state = folder.path().join("state");
        fs::create_dir(&state).unwrap();
        fs::write(state.join(file), "{ s3cret-pw").unwrap();
        fs::write(state.join("connection.json"), r#""SE""#).unwrap();
        let daemon = Daemon::start_in(folder, TestPlatform::with_firewall_loaded()).await;
        let session = daemon.connect();
        let reason = session.status().state;
        assert!(
            matches!(
                reason,
                TunnelState::Error {
                    reason: ErrorReason::ConfigUnreadable { .. }
                        | ErrorReason::SecretStoreFailed { .. }
                }
            ),
            "{reason:?}"
        );

        let source = SourceId::random();
        let country = code("SE");
        let import = |dry_run| Request::Import {
            text: Secret::new("192.0.2.1:8080"),
            default_scheme: Scheme::Http,
            country: None,
            dry_run,
        };
        let export = |include_secrets| Request::ExportConfig { include_secrets };
        let requests = || {
            [
                Request::ListSources,
                Request::ListCountries,
                Request::GetSettings,
                export(false),
                export(true),
                import(false),
                import(true),
                Request::SetSettings {
                    settings: Settings::default(),
                },
                Request::AddAccount { account: account() },
                Request::RemoveSource { source },
                Request::SetCountry {
                    source,
                    country: Some(country),
                },
                Request::Probe {
                    source,
                    country: None,
                },
                Request::ImportConfig {
                    document: ConfigExport {
                        config: Config::default(),
                        secrets: None,
                    },
                },
                Request::Connect { country },
                Request::OpenLease { country },
                Request::SignInToNetwork { minutes: 5 },
            ]
        };
        let refuses_everything = || {
            for request in requests() {
                let error = session.refusal(request.clone());
                assert_eq!(error.code, code_of_refusal, "{request:?}: {error}");
                assert!(!error.message.contains("s3cret"), "{error}");
            }
        };
        refuses_everything();
        let block = Some(FirewallPolicy::block(false));
        assert_eq!(daemon.platform.firewall(), block, "nothing lifts the block");

        // The user gets back to the internet, and the reason stays.
        session.ask(Request::Disconnect);
        within(async {
            while daemon.platform.firewall() != Some(FirewallPolicy::Open) {
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert_eq!(session.status().state, reason);
        daemon.platform.emit(PlatformEvent::Woke);
        refuses_everything();
        assert_eq!(session.status().state, reason);
        assert_eq!(read(&state.join(file)), "{ s3cret-pw", "the file is lost");
        assert!(!state.join("connection.json").exists());
    }
}

/// The program itself, without starting the service, because that would touch this machine.
#[test]
fn the_program_keeps_test_and_real_files_apart() {
    let folder = tempfile::tempdir().unwrap();
    let state = folder.path().join("state");
    let ekorred = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_ekorred"))
            .args(arguments)
            .output()
            .unwrap()
    };
    let state_dir = ["--state-dir", state.to_str().unwrap()];
    let output = ekorred(&state_dir);
    assert_eq!(output.status.code(), Some(2), "--socket is missing");
    assert!(!state.exists());

    let with_socket = [&state_dir[..], &["--socket", "unused", "authorize"]].concat();
    let output = ekorred(&[&with_socket[..], &["root"]].concat());
    assert!(output.status.success(), "{output:?}");
    assert_eq!(read(&state.join("access.json")), r#"{"users":[0]}"#);
    let output = ekorred(&[&with_socket[..], &["no-such-user-here"]].concat());
    assert_eq!(output.status.code(), Some(1));
}
