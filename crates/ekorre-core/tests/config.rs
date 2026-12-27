//! The configuration file, its export and what validation refuses.

use std::{fs, io};

use ekorre_core::{
    Check, CheckUrl, CheckUrlError, Config, ConfigError, ConfigExport, CountryVerdict,
    ExitObservation, MAX_SOURCES, Mode, PortCheck, ProbeReport, ProxySource, Scheme, Secret,
    Settings, SourceId, StaticProxy, UnixMillis, UpstreamFailure,
    ipc::{self, Outcome, Response, ServerMessage, encode_line},
    provider_presets, write_private_file,
};
use serde_json::{Value, json};

const ID: &str = "6f0c9a52-3c1e-4a4e-9a53-0d2a5f1c7b10";

fn id() -> SourceId {
    SourceId(ID.parse().unwrap())
}

fn document() -> Value {
    json!({
        "version": 1,
        "sources": [
            {
                "kind": "static", "id": ID, "scheme": "socks5", "host": "203.0.113.7", "port": 1080,
                "username": "alice", "country": null
            },
            {
                "kind": "account", "id": "0d6e4d7c-52f0-4a0c-8f0e-7c1b9d3e2a44",
                "template": provider_presets()[0], "scheme": "http", "username": "bob",
                "port": null, "countries": ["DE", "SE"], "session": "sticky"
            }
        ],
        "settings": {
            "mode": "tunnel", "block_when_disconnected": false, "auto_connect": null,
            "allow_lan": true, "failover": true, "monthly_cap_bytes": null,
            "exit_check_url": "https://www.cloudflare.com/cdn-cgi/trace"
        }
    })
}

/// The document with the value at `pointer` replaced.
fn with(pointer: &str, value: Value) -> String {
    let mut document = document();
    *document.pointer_mut(pointer).unwrap() = value;
    document.to_string()
}

#[test]
fn a_configuration_survives_a_round_trip() {
    let config = Config::from_json(&document().to_string()).unwrap();
    assert_eq!(serde_json::to_value(&config).unwrap(), document());
    assert_eq!(Config::from_json(&config.to_json()).unwrap(), config);
}

#[test]
fn a_new_configuration_has_the_documented_defaults() {
    let config = Config::default();
    assert_eq!(Config::from_json(&config.to_json()).unwrap(), config);
    let Settings {
        mode,
        block_when_disconnected,
        auto_connect,
        allow_lan,
        failover,
        monthly_cap_bytes,
        exit_check_url,
    } = config.settings;
    assert_eq!(mode, Mode::Tunnel);
    assert!(!block_when_disconnected);
    assert_eq!(auto_connect, None);
    assert!(allow_lan);
    assert!(failover);
    assert_eq!(monthly_cap_bytes, None);
    assert_eq!(exit_check_url, "https://www.cloudflare.com/cdn-cgi/trace");
}

#[test]
fn another_version_is_named_even_when_its_fields_differ() {
    let other = json!({ "version": 2, "proxies": [] });
    let error = Config::from_json(&other.to_string()).unwrap_err();
    assert_eq!(error, ConfigError::Version { found: 2 });
    assert_eq!(
        error.to_string(),
        "configuration version 2 is not supported; this version of Ekorre reads version 1"
    );
    assert_eq!(
        ConfigExport::from_json(&json!({ "config": other }).to_string()),
        Err(ConfigError::Version { found: 2 })
    );
}

#[test]
fn unknown_fields_are_refused_at_every_level() {
    for pointer in [
        "",
        "/sources/0",
        "/sources/1",
        "/sources/1/template",
        "/settings",
    ] {
        let mut document = document();
        document.pointer_mut(pointer).unwrap()["password"] = json!("s3cret");
        let error = Config::from_json(&document.to_string()).unwrap_err();
        assert!(
            matches!(error, ConfigError::Malformed(_)),
            "{pointer}: {error:?}"
        );
        assert!(
            !format!("{error} {error:?}").contains("s3cret"),
            "{pointer}"
        );
    }
}

#[test]
fn a_parse_error_does_not_quote_the_file() {
    // serde_json's own message would be: invalid type: string "s3cret", expected u16.
    let error = Config::from_json(&with("/sources/0/port", json!("s3cret"))).unwrap_err();
    assert!(!format!("{error} {error:?}").contains("s3cret"), "{error}");
}

#[test]
fn validation_names_the_source_by_the_start_of_its_id() {
    let refused = |text: String| Config::from_json(&text).unwrap_err().to_string();
    for host in ["", "bad host", "[2001:db8::7]", "1.2.3"] {
        assert_eq!(
            refused(with("/sources/0/host", json!(host))),
            "proxy 6f0c9a52 has a bad host or port"
        );
    }
    assert_eq!(
        refused(with("/sources/0/port", json!(0))),
        "proxy 6f0c9a52 has a bad host or port"
    );
    assert_eq!(
        refused(with("/sources/1/id", json!(ID))),
        "two proxies have the ID 6f0c9a52"
    );
    assert_eq!(
        refused(with("/sources/1/countries", json!([]))),
        "account 0d6e4d7c: choose at least one country"
    );
    assert_eq!(
        refused(with(
            "/settings/exit_check_url",
            json!("http://example.com")
        )),
        "the exit check address must start with https://"
    );
    let error = Config::from_json(&with(
        "/settings/exit_check_url",
        json!("https://alice:s3cret@example.com/"),
    ))
    .unwrap_err();
    assert_eq!(error, ConfigError::BadExitCheckUrl(CheckUrlError::HasLogin));
    assert!(!format!("{error} {error:?}").contains("s3cret"));
}

#[test]
fn an_exit_check_address_splits_into_the_parts_of_a_request() {
    for (text, host, port, path_and_query, authority) in [
        (
            "https://www.cloudflare.com/cdn-cgi/trace",
            "www.cloudflare.com",
            443,
            "/cdn-cgi/trace",
            "www.cloudflare.com:443",
        ),
        ("https://Exit.test", "exit.test", 443, "/", "exit.test:443"),
        (
            "https://exit.test:8443?format=text",
            "exit.test",
            8443,
            "/?format=text",
            "exit.test:8443",
        ),
        (
            "https://exit.test/a:b@c?d=/",
            "exit.test",
            443,
            "/a:b@c?d=/",
            "exit.test:443",
        ),
        (
            "https://[2001:db8::1]:444/ip",
            "2001:db8::1",
            444,
            "/ip",
            "[2001:db8::1]:444",
        ),
        (
            "https://203.0.113.7",
            "203.0.113.7",
            443,
            "/",
            "203.0.113.7:443",
        ),
    ] {
        let url = CheckUrl::parse(text).unwrap();
        assert_eq!(url.as_str(), text);
        assert_eq!((url.host(), url.port()), (host, port), "{text}");
        assert_eq!(url.path_and_query(), path_and_query, "{text}");
        assert_eq!(url.authority(), authority, "{text}");
    }
}

#[test]
fn an_exit_check_address_cannot_change_the_request_or_the_destination() {
    for (text, error) in [
        ("http://exit.test/", CheckUrlError::NotHttps),
        ("", CheckUrlError::NotHttps),
        (" https://exit.test/", CheckUrlError::NotHttps),
        ("https://", CheckUrlError::BadHost),
        ("https:///ip", CheckUrlError::BadHost),
        ("https://exit test/", CheckUrlError::BadHost),
        ("https://exit.test\\@other.test/", CheckUrlError::HasLogin),
        ("https://exit.test\r\nHost: a/", CheckUrlError::BadHost),
        ("https://2001:db8::1/", CheckUrlError::BadHost),
        ("https://user:pass@exit.test/", CheckUrlError::HasLogin),
        ("https://user@exit.test", CheckUrlError::HasLogin),
        ("https://exit.test:/", CheckUrlError::BadPort),
        ("https://exit.test:0/", CheckUrlError::BadPort),
        ("https://exit.test:+80/", CheckUrlError::BadPort),
        ("https://exit.test:65536/", CheckUrlError::BadPort),
        ("https://exit.test:port/", CheckUrlError::BadPort),
        ("https://exit.test/ip#top", CheckUrlError::HasFragment),
        ("https://exit.test#top", CheckUrlError::HasFragment),
        ("https://exit.test/a b", CheckUrlError::BadPath),
        ("https://exit.test/\r\nCookie: a", CheckUrlError::BadPath),
        ("https://exit.test/?q=ä", CheckUrlError::BadPath),
    ] {
        assert_eq!(CheckUrl::parse(text), Err(error), "{text:?}");
    }
}

#[test]
fn only_tunnel_mode_can_block_while_idle() {
    let mut settings = Settings::default();
    assert!(settings.can_block_while_idle());
    settings.mode = Mode::SystemProxy;
    assert!(!settings.can_block_while_idle());
}

#[test]
fn an_exported_file_is_private_and_replaced_only_when_asked() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("ekorre.json");
    let assert_holds = |text: &str| {
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    };
    write_private_file(&path, "the first text", false).unwrap();
    assert_holds("the first text");

    let error = write_private_file(&path, "second", false).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_holds("the first text");

    // A file from before loses its readers.
    #[cfg(unix)]
    fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
    write_private_file(&path, "second", true).unwrap();
    assert_holds("second");
}

#[test]
fn an_export_holds_secrets_only_when_asked() {
    let config = Config::from_json(&document().to_string()).unwrap();
    let plain = ConfigExport {
        config: config.clone(),
        secrets: None,
    };
    assert!(!plain.to_json().contains("secrets"));
    assert_eq!(ConfigExport::from_json(&plain.to_json()), Ok(plain));

    let full = ConfigExport {
        config,
        secrets: Some([(id(), Secret::new("s3cret"))].into()),
    };
    assert!(full.to_json().contains("s3cret"));
    assert!(!format!("{full:?}").contains("s3cret"));
    assert_eq!(ConfigExport::from_json(&full.to_json()), Ok(full));
}

#[test]
fn a_secret_must_belong_to_a_source() {
    let export = ConfigExport {
        config: Config::default(),
        secrets: Some([(id(), Secret::new("s3cret"))].into()),
    };
    assert_eq!(
        export.validate(),
        Err(ConfigError::OrphanSecret("6f0c9a52".into()))
    );
}

#[test]
fn a_static_proxy_resolves_with_the_password_from_the_secret_store() {
    let mut proxy = StaticProxy {
        id: id(),
        scheme: Scheme::Socks5,
        host: "2001:db8::7".into(),
        port: 1080,
        username: Some("alice".into()),
        country: None,
    };
    assert_eq!(ProxySource::Static(proxy.clone()).id(), id());

    let login = proxy
        .resolve(Some(&Secret::new("s3cret")), None)
        .credentials
        .unwrap();
    assert_eq!(
        (login.username.as_str(), login.password.expose()),
        ("alice", "s3cret")
    );
    let login = proxy.resolve(None, None).credentials.unwrap();
    assert_eq!(
        (login.username.as_str(), login.password.expose()),
        ("alice", "")
    );
    proxy.username = None;
    let upstream = proxy.resolve(None, None);
    assert_eq!(upstream.credentials, None);
    assert_eq!(
        (upstream.host.as_str(), upstream.port),
        ("2001:db8::7", 1080)
    );
}

const IPV4: &str = "203.0.113.107";
/// The list shows it in brackets, so it grows by two more characters there.
const IPV6: &str = "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff";

/// Single proxies whose logins have `length` characters.
fn proxies(host: &str, count: usize, length: usize) -> Config {
    let proxy = |_| {
        ProxySource::Static(StaticProxy {
            id: SourceId::random(),
            scheme: Scheme::Socks5,
            host: host.into(),
            port: 65535,
            username: Some("u".repeat(length)),
            country: Some("SE".parse().unwrap()),
        })
    };
    Config {
        sources: (0..count).map(proxy).collect(),
        ..Config::default()
    }
}

/// Everything failed that can fail while there is still something to report about the rest.
fn longest_probe(source: SourceId) -> ProbeReport {
    let failed = |failure| Check::Failed { failure };
    ProbeReport {
        source,
        country: Some("SE".parse().unwrap()),
        tcp: Check::Works,
        remote_dns: Check::Works,
        udp: failed(UpstreamFailure::Protocol {
            detail: "the connection broke (unexpected end of file)".into(),
        }),
        ports: [22, 80, 443, 587, 993]
            .map(|port| PortCheck {
                port,
                check: failed(UpstreamFailure::PortRefused { port }),
            })
            .into(),
        exit: Some(ExitObservation {
            ip: "2001:db8:ffff:ffff:ffff:ffff:ffff:ffff".parse().unwrap(),
            country: Some("DE".parse().unwrap()),
            verdict: CountryVerdict::Disputed,
            observed_at: UnixMillis(1_798_118_830_000),
        }),
        checked_at: UnixMillis(1_798_118_831_000),
    }
}

#[test]
fn a_configuration_holds_at_most_a_thousand_sources() {
    assert_eq!(MAX_SOURCES, 1000);
    assert_eq!(proxies(IPV4, 1000, 9).validate(), Ok(()));
    let error = proxies(IPV4, 1001, 9).validate().unwrap_err();
    assert_eq!(error, ConfigError::TooManySources { found: 1001 });
    assert_eq!(
        error.to_string(),
        "there are 1001 proxies and accounts, and Ekorre takes at most 1000"
    );
}

/// The window reads these two lists whenever something changes. Without them the user could not
/// even remove a proxy.
#[test]
fn every_valid_configuration_fits_the_replies_about_it() {
    for (host, count, ordinary) in [
        (IPV4, 1, 40),
        (IPV4, 500, 40),
        (IPV4, 1000, 40),
        (IPV6, 1000, 15),
    ] {
        // The first length that no longer passes. Longer ones cannot fit into a message at all.
        let lengths: Vec<usize> = (0..=ipc::MAX_MESSAGE_BYTES / count).collect();
        let at = lengths.partition_point(|length| proxies(host, count, *length).validate().is_ok());
        assert!(
            at > ordinary,
            "{count} proxies leave no room for ordinary logins"
        );
        let config = proxies(host, count, at - 1);
        assert_eq!(
            proxies(host, count, at).validate(),
            Err(ConfigError::TooLong)
        );

        let sources = config
            .sources
            .iter()
            .map(|source| source.view(Some(longest_probe(source.id()))))
            .collect();
        let document = ConfigExport {
            config,
            secrets: None,
        };
        for response in [Response::Sources { sources }, Response::Config { document }] {
            let reply = ServerMessage::Response {
                id: u64::MAX,
                outcome: Outcome::Ok(response),
            };
            assert!(encode_line(&reply).is_ok(), "{count} proxies");
        }
    }
}

#[test]
fn static_proxy_empty_username_roundtrips_and_control_chars_are_rejected() {
    let empty_user = StaticProxy {
        id: id(),
        scheme: Scheme::Http,
        host: "203.0.113.7".into(),
        port: 8080,
        username: Some(String::new()),
        country: None,
    };
    let resolved = empty_user.resolve(None, None);
    assert_eq!(resolved.credentials, None);
    let uri = resolved.to_uri();
    assert_eq!(uri, "http://203.0.113.7:8080");

    let bad = Config {
        sources: vec![ProxySource::Static(StaticProxy {
            username: Some("alice\r\n".into()),
            ..empty_user
        })],
        ..Config::default()
    };
    assert!(matches!(bad.validate(), Err(ConfigError::BadUsername(_))));

    let url = CheckUrl::parse("https://[0:0::1]:8443/ip").unwrap();
    assert_eq!(url.host(), "::1");
    assert_eq!(url.authority(), "[::1]:8443");

    let export = ConfigExport {
        config: Config {
            sources: vec![ProxySource::Static(StaticProxy {
                id: id(),
                scheme: Scheme::Http,
                host: "203.0.113.7".into(),
                port: 8080,
                username: Some("alice".into()),
                country: None,
            })],
            ..Config::default()
        },
        secrets: Some([(id(), Secret::new("x".repeat(ipc::MAX_MESSAGE_BYTES)))].into()),
    };
    assert_eq!(export.validate(), Err(ConfigError::TooLong));
}
