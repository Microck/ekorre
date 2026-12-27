//! Countries, exit observations, grouping, what stays out of logs, and text for people.

use std::collections::HashMap;

use ekorre_core::{
    AccountSpec, Check, CountryCode, CountryEntry, CountryVerdict, Credentials, ExitObservation,
    ProbeReport, ProviderAccount, ProxySource, Scheme, Secret, SessionMode, SourceId, StaticProxy,
    UnixMillis, UpstreamProxy, group_by_country, parse_exit_ip, provider_presets, sentence,
};

fn country(code: &str) -> CountryCode {
    code.parse().unwrap()
}

fn static_proxy(set_by_user: Option<&str>) -> ProxySource {
    ProxySource::Static(StaticProxy {
        id: SourceId::random(),
        scheme: Scheme::Http,
        host: "2001:db8::7".into(),
        port: 8080,
        username: Some("alice".into()),
        country: set_by_user.map(country),
    })
}

fn account(countries: &[&str]) -> ProxySource {
    ProxySource::Account(ProviderAccount {
        id: SourceId::random(),
        spec: AccountSpec {
            template: provider_presets().remove(0),
            scheme: Scheme::Http,
            username: "bob".into(),
            port: None,
            countries: countries.iter().map(|code| country(code)).collect(),
            session: SessionMode::Rotating,
        },
    })
}

fn probe(source: &ProxySource, asked: Option<&str>, observed: Option<&str>) -> ProbeReport {
    let observed = observed.map(country);
    ProbeReport {
        source: source.id(),
        country: asked.map(country),
        tcp: Check::Works,
        remote_dns: Check::Works,
        udp: Check::NotTested,
        ports: vec![],
        exit: Some(ExitObservation {
            ip: "198.51.100.24".parse().unwrap(),
            country: observed,
            verdict: CountryVerdict::new(asked.map(country), observed),
            observed_at: UnixMillis(1),
        }),
        checked_at: UnixMillis(1),
    }
}

fn group(sources: &[(ProxySource, Option<ProbeReport>)]) -> Vec<(Option<&'static str>, u32, bool)> {
    let probes: HashMap<SourceId, &ProbeReport> = sources
        .iter()
        .filter_map(|(source, probe)| Some((source.id(), probe.as_ref()?)))
        .collect();
    let sources: Vec<ProxySource> = sources.iter().map(|(source, _)| source.clone()).collect();
    group_by_country(&sources, |id| probes.get(&id).copied())
        .into_iter()
        .map(
            |CountryEntry {
                 country,
                 sources,
                 disputed,
                 ..
             }| { (country.map(CountryCode::name), sources, disputed) },
        )
        .collect()
}

#[test]
fn country_codes_are_upper_case_on_the_wire_and_free_when_typed() {
    let sweden: CountryCode = serde_json::from_str("\"SE\"").unwrap();
    assert_eq!(sweden, country("se"));
    assert_eq!(sweden.name(), "Sweden");
    assert_eq!(sweden.to_string(), "SE");
    assert_eq!(serde_json::to_string(&sweden).unwrap(), "\"SE\"");
    for bad in ["\"se\"", "\"QQ\"", "\"SWE\"", "\"\"", "\"\u{e5}\""] {
        assert!(serde_json::from_str::<CountryCode>(bad).is_err(), "{bad}");
    }
}

#[test]
fn every_code_of_iso_3166_has_a_name() {
    // The binary search in `name` would miss a code that is out of order.
    let codes = ('A'..='Z').flat_map(|a| ('A'..='Z').map(move |b| format!("{a}{b}")));
    let known: Vec<CountryCode> = codes.filter_map(|code| code.parse().ok()).collect();
    assert_eq!(known.len(), 250);
    let mut by_name = known.clone();
    by_name.sort_by_key(|country| country.name());
    assert_eq!(CountryCode::all(), by_name);
    assert!(known.iter().all(|country| !country.name().is_empty()));
    assert_eq!(country("GB").name(), "United Kingdom");
    assert_eq!(country("AD").name(), "Andorra");
    assert_eq!(country("ZW").name(), "Zimbabwe");
}

#[test]
fn a_country_is_disputed_only_when_both_sides_are_known_and_differ() {
    let (se, de) = (Some(country("SE")), Some(country("DE")));
    assert_eq!(CountryVerdict::new(se, se), CountryVerdict::Match);
    assert_eq!(CountryVerdict::new(se, de), CountryVerdict::Disputed);
    assert_eq!(CountryVerdict::new(se, None), CountryVerdict::Unknown);
    assert_eq!(CountryVerdict::new(None, se), CountryVerdict::Unknown);
}

#[test]
fn sources_group_by_country_name_with_the_unknown_ones_last() {
    let unknown = (static_proxy(None), None);
    let observed = static_proxy(None);
    let observed_probe = probe(&observed, None, Some("SE"));
    let sources = [
        unknown,
        (observed, Some(observed_probe)),
        (account(&["SE", "DE", "AE"]), None),
    ];
    assert_eq!(
        group(&sources),
        [
            (Some("Germany"), 1, false),
            (Some("Sweden"), 2, false),
            (Some("United Arab Emirates"), 1, false),
            (None, 1, false),
        ]
    );
}

#[test]
fn a_country_set_by_the_user_wins_over_the_observed_one_and_shows_the_dispute() {
    let proxy = static_proxy(Some("SE"));
    let report = probe(&proxy, None, Some("DE"));
    assert_eq!(group(&[(proxy, Some(report))]), [(Some("Sweden"), 1, true)]);
}

#[test]
fn setting_the_observed_country_ends_the_dispute_without_a_new_probe() {
    let proxy = static_proxy(Some("DE"));
    let mut report = probe(&proxy, None, Some("DE"));
    report.exit.as_mut().unwrap().verdict = CountryVerdict::Disputed;
    assert_eq!(
        group(&[(proxy, Some(report))]),
        [(Some("Germany"), 1, false)]
    );
}

#[test]
fn a_disputed_probe_of_an_account_marks_only_the_country_it_asked_for() {
    let account = account(&["SE", "DE"]);
    let report = probe(&account, Some("SE"), Some("NO"));
    assert_eq!(
        group(&[(account, Some(report))]),
        [(Some("Germany"), 1, false), (Some("Sweden"), 1, true)]
    );
}

#[test]
fn a_view_labels_a_proxy_by_address_and_an_account_by_template() {
    let proxy = static_proxy(None);
    let report = probe(&proxy, None, Some("SE"));
    let view = proxy.view(Some(report.clone()));
    assert_eq!(view.label, "[2001:db8::7]:8080");
    assert_eq!(view.username.as_deref(), Some("alice"));
    assert_eq!(view.countries, [country("SE")]);
    assert_eq!(view.last_probe, Some(report));
    assert!(!view.is_account);
    assert_eq!(view.country_override, None);
    let view = static_proxy(Some("DE")).view(None);
    assert_eq!(view.country_override, Some(country("DE")));

    let view = account(&["SE", "DE"]).view(None);
    assert_eq!(view.label, "Decodo residential");
    assert_eq!(view.countries, [country("SE"), country("DE")]);
    assert_eq!(view.documented_ports, [80, 443]);
    assert!(view.is_account);
    assert_eq!(view.country_override, None);
}

#[test]
fn the_exit_address_comes_from_the_ip_line_or_a_bare_body() {
    let trace = "fl=1\nh=www.cloudflare.com\nip=2001:db8::24\nts=1\nloc=DE\n";
    assert_eq!(parse_exit_ip(trace), Some("2001:db8::24".parse().unwrap()));
    assert_eq!(
        parse_exit_ip("198.51.100.24\n"),
        Some("198.51.100.24".parse().unwrap())
    );
    assert_eq!(
        parse_exit_ip("<html>Log in to the hotel network</html>"),
        None
    );
    assert_eq!(parse_exit_ip("ip=\n"), None);
}

#[test]
fn debug_output_hides_the_proxy() {
    let proxy = UpstreamProxy {
        scheme: Scheme::Https,
        host: "gate.example.com".into(),
        port: 7000,
        credentials: Some(Credentials {
            username: "alice".into(),
            password: Secret::new("alice-s3cret"),
        }),
    };
    assert_eq!(
        format!("{proxy:?}"),
        "UpstreamProxy { scheme: Https, host: ***, port: 7000, credentials: Some(Credentials(***)) }"
    );
}

#[test]
fn logs_name_a_source_by_its_first_eight_characters() {
    let id = SourceId("6f0c9a52-3c1e-4a4e-9a53-0d2a5f1c7b10".parse().unwrap());
    assert_eq!(id.short(), "6f0c9a52");
}

#[test]
fn a_message_becomes_a_sentence() {
    for (message, expected) in [
        (
            "the proxy cannot be reached",
            "The proxy cannot be reached.",
        ),
        ("  élan is missing \n", "Élan is missing."),
        ("Is it on?", "Is it on?"),
        ("stop!", "Stop!"),
        (" ", ""),
    ] {
        assert_eq!(sentence(message), expected);
    }
}

/// A line of a provider that takes the country in its login.
fn asking_line(set_by_user: Option<&str>) -> ProxySource {
    ProxySource::Static(StaticProxy {
        id: SourceId::random(),
        scheme: Scheme::Http,
        host: "gate.decodo.com".into(),
        port: 10001,
        username: Some("alice".into()),
        country: set_by_user.map(country),
    })
}

#[test]
fn a_line_that_asks_for_a_country_serves_all_of_them() {
    let sources = [asking_line(Some("IL")), static_proxy(Some("SE"))];
    let entries = group_by_country(&sources, |_| None);
    assert_eq!(entries.len(), CountryCode::all().len());
    let entry = |code| {
        let mut entries = entries.iter();
        entries.find(|e| e.country == Some(country(code))).unwrap()
    };
    let facts = |code| (entry(code).sources, entry(code).on_request);
    assert_eq!(facts("IL"), (1, false));
    assert_eq!(facts("SE"), (2, false));
    assert_eq!(facts("DE"), (1, true));
    let names: Vec<_> = entries.iter().map(|e| e.country.unwrap().name()).collect();
    assert!(names.is_sorted());

    let view = sources[0].view(None);
    assert!(view.asks_for_country());
    assert_eq!(view.countries, [country("IL")]);
    assert!(!sources[1].view(None).asks_for_country());
}

/// Before Ekorre asked for a country, a check of such a line saw whatever the provider picked.
#[test]
fn an_old_check_says_nothing_about_a_line_that_asks_for_a_country() {
    let line = asking_line(Some("IL"));
    let old = probe(&line, None, Some("IN"));
    assert!(!line.is_disputed(country("IL"), Some(&old)));
    let new = probe(&line, Some("IL"), Some("IN"));
    assert!(line.is_disputed(country("IL"), Some(&new)));
    assert!(!line.is_disputed(country("DE"), Some(&new)));
    assert_eq!(asking_line(None).countries(Some(&old)), []);
}

#[test]
fn source_view_host_strips_ipv6_brackets_and_group_by_country_deduplicates() {
    let ipv6 = ProxySource::Static(StaticProxy {
        id: SourceId::random(),
        scheme: Scheme::Socks5,
        host: "2001:db8::7".into(),
        port: 1080,
        username: None,
        country: Some(country("SE")),
    });
    let view = ipv6.view(None);
    assert_eq!(view.label, "[2001:db8::7]:1080");
    assert_eq!(view.host(), Some("2001:db8::7"));

    let mut template = ekorre_core::provider_presets().remove(0);
    template.rotating.endpoint = "custom.example.com:80".into();
    let dup = ProxySource::Account(ekorre_core::ProviderAccount {
        id: SourceId::random(),
        spec: ekorre_core::AccountSpec {
            template,
            scheme: Scheme::Http,
            username: "alice".into(),
            port: None,
            countries: vec![country("SE"), country("SE")],
            session: ekorre_core::SessionMode::Rotating,
        },
    });
    let entries = group_by_country(&[dup], |_| None);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].sources, 1);
}
