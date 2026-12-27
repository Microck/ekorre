//! Section 4.2 of the contract, through the fixtures that the extension also runs.

use ekorre_core::{
    Credentials, ImportOutcome, ImportRow, ParsedOutcome, ParsedRow, Scheme, Secret, UpstreamProxy,
    format_endpoint, parse_list,
};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    input: String,
    default_scheme: Scheme,
    expected: Vec<Value>,
}

/// Rows in the fixture shape, which shows the password so that a test can check it.
fn fixture_shape(row: &ParsedRow) -> Value {
    let outcome = match &row.outcome {
        ParsedOutcome::Parsed(proxy) => json!({
            "type": "parsed",
            "scheme": proxy.scheme,
            "host": proxy.host,
            "port": proxy.port,
            "credentials": proxy.credentials.as_ref().map(|login| json!({
                "username": login.username,
                "password": login.password.expose(),
            })),
        }),
        ParsedOutcome::Ambiguous { readings } => {
            let readings: Vec<String> = readings
                .iter()
                .map(|proxy| format_endpoint(&proxy.host, proxy.port))
                .collect();
            json!({ "type": "ambiguous", "readings": readings })
        }
        ParsedOutcome::Invalid { reason } => json!({ "type": "invalid", "reason": reason }),
    };
    json!({ "line": row.line, "outcome": outcome })
}

#[test]
fn every_fixture_gives_the_expected_rows() {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../../../fixtures/import-cases.json")).unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let rows: Vec<Value> = parse_list(&case.input, case.default_scheme)
            .iter()
            .map(fixture_shape)
            .collect();
        assert_eq!(rows, case.expected, "input: {:?}", case.input);
    }
}

#[test]
fn an_import_row_says_whether_there_is_a_password_but_never_shows_it() {
    let rows = parse_list(
        "203.0.113.7:8080:alice:s3cret\nbob@203.0.113.7:8080",
        Scheme::Http,
    );
    let rows: Vec<ImportRow> = rows.iter().map(ImportRow::from).collect();
    let parsed = |username: &str, has_password| ImportOutcome::Parsed {
        scheme: Scheme::Http,
        host: "203.0.113.7".into(),
        port: 8080,
        username: Some(username.into()),
        has_password,
    };
    assert_eq!(
        rows[0],
        ImportRow {
            line: 1,
            outcome: parsed("alice", true)
        }
    );
    assert_eq!(
        rows[1],
        ImportRow {
            line: 2,
            outcome: parsed("bob", false)
        }
    );
    assert!(!serde_json::to_string(&rows).unwrap().contains("s3cret"));
}

fn proxy(host: &str, port: u16, login: Option<(&str, &str)>) -> UpstreamProxy {
    UpstreamProxy {
        scheme: Scheme::Http,
        host: host.into(),
        port,
        credentials: login.map(|(username, password)| Credentials {
            username: username.into(),
            password: Secret::new(password),
        }),
    }
}

/// What a client does when the user picks one reading: it puts the URI in place of the line.
#[test]
fn each_reading_of_an_ambiguous_line_has_its_login_and_a_clear_uri() {
    for (line, expected) in [
        (
            "203.0.113.7:8080:198.51.100.9:3128",
            [
                proxy("203.0.113.7", 8080, Some(("198.51.100.9", "3128"))),
                proxy("198.51.100.9", 3128, Some(("203.0.113.7", "8080"))),
            ],
        ),
        (
            "alice:8080:[2001:db8::7]:1080",
            [
                proxy("alice", 8080, Some(("[2001", "db8::7]:1080"))),
                proxy("2001:db8::7", 1080, Some(("alice", "8080"))),
            ],
        ),
        (
            "proxy.example.com:8080:alice:p@203.0.113.7:3128",
            [
                proxy(
                    "proxy.example.com",
                    8080,
                    Some(("alice", "p@203.0.113.7:3128")),
                ),
                proxy(
                    "203.0.113.7",
                    3128,
                    Some(("proxy.example.com", "8080:alice:p")),
                ),
            ],
        ),
    ] {
        let rows = parse_list(line, Scheme::Http);
        let ParsedOutcome::Ambiguous { readings } = &rows[0].outcome else {
            panic!("{line} reads in one way");
        };
        assert!(readings == &expected, "{line}");
        // Clients get the endpoints alone.
        let row = serde_json::to_value(ImportRow::from(&rows[0])).unwrap();
        let endpoints = expected
            .each_ref()
            .map(|proxy| format_endpoint(&proxy.host, proxy.port));
        assert_eq!(
            row["outcome"],
            json!({ "type": "ambiguous", "readings": endpoints })
        );
        for reading in readings {
            assert_reads_back(reading);
        }
    }
}

/// `==` and not `assert_eq!`, because the debug output hides what differs.
#[track_caller]
fn assert_reads_back(proxy: &UpstreamProxy) {
    let uri = proxy.to_uri();
    // Another default scheme, so that the one in the URI has to win.
    let rows = parse_list(&uri, Scheme::Socks4);
    let is_same = matches!(&rows[..], [row] if row.outcome == ParsedOutcome::Parsed(proxy.clone()));
    assert!(is_same, "{uri}");
}

#[test]
fn a_uri_reads_back_as_the_same_proxy() {
    let texts = [
        "alice",
        "p@ss",
        "a:b",
        ":",
        "@",
        "50%",
        "%41",
        "a/b?c#d",
        " spaced ",
        "påss-Ω-🐿",
        "[::1]:80",
        "http://x",
        "-._~",
        "+",
    ];
    for host in ["203.0.113.7", "proxy_1.example.com", "2001:db8::7"] {
        assert_reads_back(&proxy(host, 8080, None));
        for text in texts {
            for login in [
                (text, "s3cret"),
                ("alice", text),
                (text, text),
                (text, ""),
                ("", text),
            ] {
                assert_reads_back(&proxy(host, 8080, Some(login)));
            }
        }
    }
    for scheme in [Scheme::Http, Scheme::Https, Scheme::Socks5] {
        assert_reads_back(&UpstreamProxy {
            scheme,
            ..proxy("proxy.example.com", 1, Some(("alice", "s3cret")))
        });
    }
}

#[test]
fn a_uri_encodes_only_what_it_must() {
    let uri = |host, login| proxy(host, 8080, login).to_uri();
    assert_eq!(
        uri("proxy.example.com", None),
        "http://proxy.example.com:8080"
    );
    assert_eq!(
        uri("2001:db8::7", Some(("user-alice_1.x~", "p@s:s%/ä"))),
        "http://user-alice_1.x~:p%40s%3As%25%2F%C3%A4@[2001:db8::7]:8080"
    );
    assert_eq!(
        uri("203.0.113.7", Some(("alice", ""))),
        "http://alice@203.0.113.7:8080"
    );
    assert_eq!(
        uri("203.0.113.7", Some(("", "key"))),
        "http://:key@203.0.113.7:8080"
    );
}

#[test]
fn uri_path_at_sign_cannot_hijack_host_and_ipv6_canonicalizes() {
    for bad in [
        "http://203.0.113.7:8080/path@198.51.100.9:80",
        "http://203.0.113.7:8080?x=@198.51.100.9:80",
        "http://203.0.113.7:8080#x=@198.51.100.9:80",
    ] {
        let rows = parse_list(bad, Scheme::Http);
        assert!(
            matches!(rows[0].outcome, ParsedOutcome::Invalid { .. }),
            "{bad}: {:?}",
            rows[0].outcome
        );
    }

    let rows = parse_list(
        "http://[0:0::1]:8080\rhttp://[::1]:8080\r0.0.0.0:1:0.0.0.0:1",
        Scheme::Http,
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows[0].outcome,
        ParsedOutcome::Parsed(proxy("::1", 8080, None))
    );
    assert_eq!(
        rows[1].outcome,
        ParsedOutcome::Invalid {
            reason: ekorre_core::ImportError::Duplicate
        }
    );
    assert_eq!(
        rows[2].outcome,
        ParsedOutcome::Parsed(proxy("0.0.0.0", 1, Some(("0.0.0.0", "1"))))
    );
}
