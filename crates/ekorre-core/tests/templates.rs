//! Section 4.3 of the contract, through the fixtures that the extension also runs.

use std::collections::BTreeMap;

use ekorre_core::{
    AccountSpec, CountryCode, EndpointTemplate, ParsedOutcome, ProviderTemplate, Scheme, Secret,
    SessionMode, SessionToken, SourceId, StaticProxy, TemplateError, UpstreamProxy,
    documented_ports_notice, parse_list, provider_presets,
};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixtures {
    presets: Vec<PresetCase>,
    custom: Vec<CustomCase>,
    unresolvable: Vec<ErrorCase>,
    invalid: Vec<InvalidCase>,
}

#[derive(Deserialize)]
struct PresetCase {
    preset: String,
    #[serde(flatten)]
    account: Account,
    expected: Expected,
}

#[derive(Deserialize)]
struct CustomCase {
    template: ProviderTemplate,
    #[serde(flatten)]
    account: Account,
    expected: Expected,
}

#[derive(Deserialize)]
struct ErrorCase {
    template: ProviderTemplate,
    #[serde(flatten)]
    account: Account,
    error: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InvalidCase {
    template: ProviderTemplate,
    error: String,
}

#[derive(Deserialize)]
struct Account {
    session: SessionMode,
    scheme: Scheme,
    username: String,
    password: Secret,
    port: Option<u16>,
    country: CountryCode,
    token: String,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    host: String,
    port: u16,
    credentials: Option<Login>,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    username: String,
    password: String,
}

fn fixtures() -> Fixtures {
    serde_json::from_str(include_str!("../../../fixtures/template-cases.json")).unwrap()
}

fn spec(template: ProviderTemplate, account: &Account) -> AccountSpec {
    AccountSpec {
        template,
        scheme: account.scheme,
        username: account.username.clone(),
        port: account.port,
        countries: vec![account.country],
        session: account.session,
    }
}

fn check_expansion(template: ProviderTemplate, account: &Account, expected: &Expected) {
    let name = template.id.clone();
    let source = spec(template, account);
    assert_eq!(source.validate(), Ok(()), "{name}");
    let token: SessionToken = account.token.parse().unwrap();
    let proxy = source
        .resolve(account.country, &token, &account.password)
        .unwrap();
    assert_eq!(proxy.scheme, account.scheme);
    let actual = Expected {
        host: proxy.host,
        port: proxy.port,
        credentials: proxy.credentials.map(|login| Login {
            username: login.username,
            password: login.password.expose().to_owned(),
        }),
    };
    assert_eq!(&actual, expected, "{name}");
}

/// The names that `template-cases.json` uses.
fn code(error: &TemplateError) -> &'static str {
    match error {
        TemplateError::UnknownPlaceholder(_) => "unknown_placeholder",
        TemplateError::StrayBrace => "stray_brace",
        TemplateError::NoCountry => "no_country",
        TemplateError::SessionInRotating => "session_in_rotating",
        TemplateError::NoSessionInSticky => "no_session_in_sticky",
        TemplateError::NoScheme => "no_scheme",
        TemplateError::BadEndpoint => "bad_endpoint",
        TemplateError::SchemeEndpointNotOffered(_) => "scheme_endpoint_not_offered",
        TemplateError::SchemeNotOffered => "scheme_not_offered",
        TemplateError::PortMissing => "port_missing",
        TemplateError::StickyUnsupported => "sticky_unsupported",
        TemplateError::NoCountries => "no_countries",
        TemplateError::EmptyId => "empty_id",
        TemplateError::EmptyName => "empty_name",
        TemplateError::BadDocumentedPort => "bad_documented_port",
        TemplateError::ControlCharacter => "control_character",
        TemplateError::UsernameMissing => "username_missing",
        TemplateError::DuplicateCountry => "duplicate_country",
    }
}

#[test]
fn every_preset_expands_to_the_login_its_provider_documents() {
    let presets = provider_presets();
    for case in fixtures().presets {
        let preset = presets
            .iter()
            .find(|preset| preset.id == case.preset)
            .unwrap();
        check_expansion(preset.clone(), &case.account, &case.expected);
    }
}

#[test]
fn every_preset_has_a_fixture_for_each_form() {
    let cases = fixtures().presets;
    for preset in provider_presets() {
        assert_eq!(preset.validate(), Ok(()), "{}", preset.id);
        for session in [SessionMode::Rotating, SessionMode::Sticky] {
            assert!(
                cases
                    .iter()
                    .any(|case| case.preset == preset.id && case.account.session == session),
                "{} {session:?}",
                preset.id
            );
        }
    }
}

#[test]
fn a_custom_template_may_use_placeholders_in_any_field() {
    for case in fixtures().custom {
        check_expansion(case.template, &case.account, &case.expected);
    }
}

#[test]
fn an_account_that_does_not_fill_its_template_is_rejected() {
    for case in fixtures().unresolvable {
        let error = spec(case.template, &case.account).validate().unwrap_err();
        assert_eq!(code(&error), case.error);
    }
}

#[test]
fn an_invalid_template_is_rejected_with_its_reason() {
    for case in fixtures().invalid {
        let error = case.template.validate().unwrap_err();
        assert_eq!(code(&error), case.error, "{:?}", case.template);
    }
}

#[test]
fn an_account_needs_a_country() {
    let mut account = spec(provider_presets().remove(0), &fixtures().presets[0].account);
    account.countries.clear();
    assert_eq!(account.validate(), Err(TemplateError::NoCountries));
}

#[test]
fn the_error_names_the_unknown_placeholder() {
    let mut template = provider_presets().remove(0);
    template.rotating = EndpointTemplate {
        endpoint: "gate.example.com:80".into(),
        scheme_endpoints: BTreeMap::new(),
        username: "{username}-{region}-{country}".into(),
        password: "{password}".into(),
    };
    assert_eq!(
        template.validate().unwrap_err().to_string(),
        "the template uses {region}, which is not a placeholder"
    );
}

#[test]
fn session_tokens_are_eight_digits_and_differ() {
    let tokens: Vec<SessionToken> = (0..50).map(|_| SessionToken::random()).collect();
    for token in &tokens {
        assert_eq!(token.as_str().parse(), Ok(token.clone()));
    }
    assert!(tokens.iter().any(|token| token != &tokens[0]));
    for bad in ["", "1234567", "123456789", "1234567a"] {
        assert!(bad.parse::<SessionToken>().is_err(), "{bad}");
    }
}

#[test]
fn a_template_says_which_fields_an_account_must_fill() {
    let uses = |template: &ProviderTemplate| {
        (
            template.uses_username(),
            template.uses_password(),
            template.uses_port(),
        )
    };
    let mut template = provider_presets().remove(0);
    assert_eq!(uses(&template), (true, true, false));

    // One use anywhere is enough: in either form, and in the endpoint of a single scheme.
    template.rotating = EndpointTemplate {
        endpoint: "{country}.gate.example.com:8000".into(),
        scheme_endpoints: BTreeMap::new(),
        username: String::new(),
        password: String::new(),
    };
    assert_eq!(uses(&template), (true, true, false));
    template.sticky = None;
    assert_eq!(uses(&template), (false, false, false));
    template
        .rotating
        .scheme_endpoints
        .insert(Scheme::Socks5, "{country}.gate.example.com:{port}".into());
    assert_eq!(uses(&template), (false, false, true));
}

#[test]
fn a_port_notice_appears_only_when_the_provider_lists_ports() {
    assert_eq!(documented_ports_notice("Webshare", &[]), None);
    assert_eq!(
        documented_ports_notice("Decodo", &[443]).unwrap(),
        "Decodo opens only port 443 by default. Mail and some apps may not work."
    );
    assert_eq!(
        documented_ports_notice("Decodo", &[53, 80, 443]).unwrap(),
        "Decodo opens only ports 53, 80 and 443 by default. Mail and some apps may not work."
    );
}

fn proxy(line: &str) -> UpstreamProxy {
    match parse_list(line, Scheme::Http).remove(0).outcome {
        ParsedOutcome::Parsed(proxy) => proxy,
        other => panic!("{line}: {other:?}"),
    }
}

fn preset(id: &str) -> ProviderTemplate {
    let mut presets = provider_presets().into_iter();
    presets.find(|preset| preset.id == id).unwrap()
}

/// Whether the provider picks the country, for the preset whose gateway the line goes to.
fn is_random(line: &str) -> bool {
    let proxy = proxy(line);
    provider_presets()
        .iter()
        .any(|preset| preset.picks_country_for(&proxy))
}

#[test]
fn a_login_without_a_country_leaves_it_to_the_provider() {
    for line in [
        "GATE.decodo.com:9999:alice:s3cret",
        // Without a login there is nothing to ask with.
        "gate.decodo.com:10001",
        "pr.oxylabs.io:7777:customer-alice:s3cret",
        "geo.iproyal.com:12321:alice:s3cret",
        "p.webshare.io:80:alice-rotate:s3cret",
        "socks5://alice:s3cret@brd.superproxy.io:22228",
    ] {
        assert!(is_random(line), "{line}");
    }
    for line in [
        // Ekorre asks for the country itself.
        "gate.decodo.com:10001:alice:s3cret",
        "gate.decodo.com:7000:user-alice-country-il:s3cret",
        "gate.decodo.com:7000:user-alice-session-1-country-IL-sessionduration-30:s3cret",
        "pr.oxylabs.io:7777:customer-alice-cc-IL:s3cret",
        // This one has it in the password.
        "geo.iproyal.com:12321:alice:s3cret_country-il_session-1",
        "p.webshare.io:80:alice-il-rotate:s3cret",
        // Not a gateway of a preset.
        "il.decodo.com:30001:alice:s3cret",
        "203.0.113.7:8080:alice:s3cret",
    ] {
        assert!(!is_random(line), "{line}");
    }
}

/// The login that a preset makes must lead back to the account, or adding it would decorate twice.
#[test]
fn every_preset_can_undo_its_own_login() {
    let password = Secret::new("s3-cret");
    for template in provider_presets() {
        for session in [SessionMode::Rotating, SessionMode::Sticky] {
            let account = AccountSpec {
                scheme: template.schemes[0],
                template: template.clone(),
                username: "my-name_1".into(),
                port: None,
                countries: vec!["IL".parse().unwrap()],
                session,
            };
            let proxy = account
                .resolve(account.countries[0], &SessionToken::random(), &password)
                .unwrap();
            assert!(!template.picks_country_for(&proxy), "{}", template.id);
            let login = proxy.credentials.unwrap();
            assert_eq!(template.plain_username(&login.username), "my-name_1");
            assert_eq!(template.plain_password(login.password.expose()), "s3-cret");
        }
    }
}

#[test]
fn only_what_the_template_adds_is_taken_from_a_username() {
    let decodo = preset("decodo-residential");
    for (pasted, plain) in [
        ("alice", "alice"),
        ("alice-smith", "alice-smith"),
        ("user-alice", "alice"),
        ("user-alice-session-abc-sessionduration-30", "alice"),
        ("user-alice-country-il", "alice"),
        ("alice-user-1", "alice-user-1"),
        ("", ""),
    ] {
        assert_eq!(decodo.plain_username(pasted), plain, "{pasted}");
    }
    let webshare = preset("webshare-residential");
    for (pasted, plain) in [
        ("alice-rotate", "alice"),
        ("alice-smith-se-rotate", "alice-smith"),
        ("alice-smith-1", "alice-smith-1"),
    ] {
        assert_eq!(webshare.plain_username(pasted), plain, "{pasted}");
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LineCase {
    scheme: Scheme,
    host: String,
    port: u16,
    username: Option<String>,
    /// The country in the login as it was pasted.
    named: Option<CountryCode>,
    country: CountryCode,
    expected: Option<String>,
}

#[test]
fn a_pasted_login_asks_for_the_country_or_stays_as_it_is() {
    let cases: Vec<LineCase> =
        serde_json::from_str(include_str!("../../../fixtures/line-cases.json")).unwrap();
    for case in cases {
        let proxy = StaticProxy {
            id: SourceId::random(),
            scheme: case.scheme,
            host: case.host.clone(),
            port: case.port,
            username: case.username.clone(),
            country: None,
        };
        let name = format!("{:?} at {}:{}", case.username, case.host, case.port);
        assert_eq!(proxy.asks_for_country(), case.expected.is_some(), "{name}");
        assert_eq!(proxy.own_country(), case.named, "{name}");
        let password = Secret::new("s3cret");
        let pasted = proxy.resolve(Some(&password), None);
        let asking = proxy.resolve(Some(&password), Some(case.country));
        let wanted = case.expected.or(case.username.clone()).unwrap_or_default();
        assert_eq!(asking.credentials.as_ref().unwrap().username, wanted);
        // Nothing else changes, and without a country not even that.
        assert_eq!((&asking.host, asking.port), (&proxy.host, proxy.port));
        let secret = &asking.credentials.as_ref().unwrap().password;
        assert_eq!(secret.expose(), "s3cret");
        let login = pasted.credentials.unwrap().username;
        assert_eq!(login, case.username.unwrap_or_default(), "{name}");
    }
}

#[test]
fn explicit_session_choices_use_the_gateway_without_rewriting_pasted_lines() {
    use ekorre_core::ProxySource;
    let country = "IL".parse().unwrap();
    for port in 10001..=10010 {
        let proxy = ProxySource::Static(StaticProxy {
            id: SourceId::random(),
            scheme: Scheme::Http,
            host: "gate.decodo.com".into(),
            port,
            username: Some("alice".into()),
            country: Some(country),
        });
        assert_eq!(proxy.session_account(country).unwrap().1.minutes, Some(10));
        for n in [0, 1441] {
            assert!(
                proxy
                    .with_session(country, SessionMode::Sticky, Some(n))
                    .is_none()
            );
        }
        for minutes in [None, Some(1), Some(17), Some(1440)] {
            let mode = if minutes.is_some() {
                SessionMode::Sticky
            } else {
                SessionMode::Rotating
            };
            let Some(ProxySource::Account(a)) = proxy.with_session(country, mode, minutes) else {
                panic!()
            };
            let resolved = a
                .spec
                .resolve(country, &"12345678".parse().unwrap(), &Secret::new("pw"))
                .unwrap();
            assert_eq!(resolved.port, 7000);
            let login = resolved.credentials.unwrap();
            let suffix = minutes
                .map(|n| format!("-session-12345678-sessionduration-{n}"))
                .unwrap_or_default();
            assert_eq!(login.username, format!("user-alice-country-il{suffix}"));
            assert_eq!(login.password.expose(), "pw");
        }
    }
}

#[test]
fn webshare_plain_username_keeps_hyphenated_country_like_usernames() {
    let webshare = preset("webshare-residential");
    for bare in ["alice-de", "team-us", "user-in", "alice-de-1"] {
        assert_eq!(webshare.plain_username(bare), bare, "{bare}");
    }
    assert_eq!(webshare.plain_username("alice-de-se-rotate"), "alice-de");
    assert_eq!(webshare.plain_username("alice-de-SE-12345678"), "alice-de");
}

#[test]
fn with_session_is_reentrant_across_duration_changes() {
    use ekorre_core::ProxySource;
    let se = "SE".parse().unwrap();
    for (id, first, second) in [
        ("decodo-residential", 15, 30),
        ("oxylabs-residential", 20, 45),
        ("iproyal-residential", 15, 60),
    ] {
        let base = ProxySource::Account(ekorre_core::ProviderAccount {
            id: SourceId::random(),
            spec: AccountSpec {
                template: preset(id),
                scheme: Scheme::Http,
                username: "alice".into(),
                port: None,
                countries: vec![se],
                session: SessionMode::Sticky,
            },
        });
        let once = base
            .with_session(se, SessionMode::Sticky, Some(first))
            .unwrap();
        let (_, opts1) = once.session_account(se).unwrap();
        assert_eq!(opts1.minutes, Some(first), "{id}");
        assert!(opts1.limits.is_some(), "{id}");

        let twice = once
            .with_session(se, SessionMode::Sticky, Some(second))
            .unwrap();
        let (_, opts2) = twice.session_account(se).unwrap();
        assert_eq!(opts2.minutes, Some(second), "{id}");
    }
}

#[test]
fn picks_country_for_uses_self_and_validation_rejects_bad_templates_and_accounts() {
    let custom = ProviderTemplate {
        id: "custom-gw".into(),
        name: "Custom GW".into(),
        schemes: vec![Scheme::Http],
        rotating: EndpointTemplate {
            endpoint: "gw.custom.example:8080".into(),
            scheme_endpoints: BTreeMap::new(),
            username: "{username}-country-{country}".into(),
            password: "{password}".into(),
        },
        sticky: None,
        documented_ports: vec![80, 443],
        docs_url: None,
    };
    assert!(custom.picks_country_for(&proxy("gw.custom.example:8080:alice:pw")));
    assert!(!custom.picks_country_for(&proxy("gw.custom.example:8080:alice-country-se:pw")));

    let mut bad = custom.clone();
    bad.id = "  ".into();
    assert_eq!(bad.validate(), Err(TemplateError::EmptyId));

    let mut bad = custom.clone();
    bad.name = String::new();
    assert_eq!(bad.validate(), Err(TemplateError::EmptyName));

    let mut bad = custom.clone();
    bad.documented_ports = vec![0];
    assert_eq!(bad.validate(), Err(TemplateError::BadDocumentedPort));

    let mut ipv6_same = custom.clone();
    ipv6_same.rotating.endpoint = "[::1]:8080".into();
    ipv6_same.sticky = Some(EndpointTemplate {
        endpoint: "[0:0::1]:8080".into(),
        scheme_endpoints: BTreeMap::new(),
        username: "{username}-country-{country}".into(),
        password: "{password}".into(),
    });
    assert_eq!(ipv6_same.validate(), Err(TemplateError::NoSessionInSticky));

    let se = "SE".parse().unwrap();
    let dup_countries = AccountSpec {
        template: custom.clone(),
        scheme: Scheme::Http,
        username: "alice".into(),
        port: None,
        countries: vec![se, se],
        session: SessionMode::Rotating,
    };
    assert_eq!(
        dup_countries.validate(),
        Err(TemplateError::DuplicateCountry)
    );

    let empty_user = AccountSpec {
        username: String::new(),
        countries: vec![se],
        ..dup_countries.clone()
    };
    assert_eq!(empty_user.validate(), Err(TemplateError::UsernameMissing));

    let ctrl_user = AccountSpec {
        username: "alice\n".into(),
        countries: vec![se],
        ..dup_countries
    };
    assert_eq!(ctrl_user.validate(), Err(TemplateError::ControlCharacter));
}
