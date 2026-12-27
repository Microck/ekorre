//! Provider templates and the session controls their gateways support.

use std::{collections::BTreeMap, iter, str::FromStr, sync::LazyLock};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    config::{AccountSpec, SessionMode},
    country::CountryCode,
    import::{split_endpoint, split_host},
    value::{Credentials, Scheme, Secret, UpstreamProxy},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderTemplate {
    pub id: String,
    pub name: String,
    pub schemes: Vec<Scheme>,
    pub rotating: EndpointTemplate,
    pub sticky: Option<EndpointTemplate>,
    /// Ports the provider documents as open by default. Empty means unknown.
    pub documented_ports: Vec<u16>,
    pub docs_url: Option<String>,
}

/// Which pasted lines of a preset can ask for a country, and what their username may hold beside the
/// one in the rotating form. Every such part has the form `-key-value`. A preset has one only where
/// the provider documents that this works, because any other login must stay as it is.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LineFormat {
    /// The ID of the preset.
    preset: String,
    /// The first and last port of each range where the gateway reads the country in a login.
    ports: Vec<(u16, u16)>,
    /// The key that keeps one address. The provider keeps it also when the country changes, so
    /// each country gets a session of its own.
    session: String,
    /// Keys that a country leaves alone.
    others: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndpointTemplate {
    /// `host:port` after expansion.
    pub endpoint: String,
    /// Replaces `endpoint` where the provider gives a scheme its own host or port.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scheme_endpoints: BTreeMap<Scheme, String>,
    /// Empty, like `password`, when the provider wants none. With both empty there is no login, as
    /// for a provider that knows its users by their address.
    pub username: String,
    pub password: String,
}

/// Why a template or an account that uses it cannot work. The text never quotes a login.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error("the template uses {{{0}}}, which is not a placeholder")]
    UnknownPlaceholder(String),
    #[error("the template has a {{ or }} that is not part of a placeholder")]
    StrayBrace,
    #[error("the template needs {{country}} or {{country_upper}} in each of its forms")]
    NoCountry,
    #[error("{{session}} belongs only in the sticky IP template")]
    SessionInRotating,
    #[error("the sticky IP template needs {{session}} or its own endpoint")]
    NoSessionInSticky,
    #[error("the template lists no protocol")]
    NoScheme,
    #[error("the endpoint must have the form host:port")]
    BadEndpoint,
    #[error("the template has an endpoint for {0}, which is not one of its protocols")]
    SchemeEndpointNotOffered(Scheme),
    #[error("the template does not support the chosen protocol")]
    SchemeNotOffered,
    #[error("the template needs a port")]
    PortMissing,
    #[error("the template does not support sticky IP")]
    StickyUnsupported,
    #[error("choose at least one country")]
    NoCountries,
    #[error("the template needs an ID")]
    EmptyId,
    #[error("the template needs a name")]
    EmptyName,
    #[error("documented ports must be between 1 and 65535")]
    BadDocumentedPort,
    #[error("a template or login may not contain control characters")]
    ControlCharacter,
    #[error("the template needs a username")]
    UsernameMissing,
    #[error("each country may appear only once")]
    DuplicateCountry,
}

/// The value of `{session}`: eight decimal digits. Webshare wants digits, and IPRoyal wants exactly
/// eight characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionToken(String);

impl SessionToken {
    pub fn random() -> Self {
        // The 122 random bits of a UUID make the bias of this remainder too small to matter.
        Self(format!("{:08}", Uuid::new_v4().as_u128() % 100_000_000))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a session token is eight digits")]
pub struct BadSessionToken;

impl FromStr for SessionToken {
    type Err = BadSessionToken;

    fn from_str(text: &str) -> Result<Self, BadSessionToken> {
        if text.len() == 8 && text.chars().all(|c| c.is_ascii_digit()) {
            Ok(Self(text.to_owned()))
        } else {
            Err(BadSessionToken)
        }
    }
}

static PRESETS: LazyLock<Vec<ProviderTemplate>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/provider-presets.json"))
        .expect("the embedded presets are valid, and a test checks them")
});

/// Apart from the presets, because an account keeps a copy of its template and has no use for this.
static LINES: LazyLock<Vec<LineFormat>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../data/provider-lines.json"))
        .expect("the embedded line formats are valid, and a test checks them")
});

/// The templates that ship with Ekorre. `extension/` reads the same file.
pub fn provider_presets() -> Vec<ProviderTemplate> {
    PRESETS.clone()
}

/// A pasted login that Ekorre understands in full, so that it can ask for another country without
/// touching anything else. `extension/` does the same, and `fixtures/line-cases.json` holds both to
/// it.
pub(crate) struct ProviderLine<'a> {
    template: &'static ProviderTemplate,
    format: &'static LineFormat,
    name: &'a str,
    /// The one that the login names now.
    pub country: Option<CountryCode>,
    /// The other keys with their values, in the order of the login.
    others: Vec<(&'a str, &'a str)>,
}

impl<'a> ProviderLine<'a> {
    /// `None` for every login with a part that the preset does not list, such as a city. A country
    /// beside it could contradict it.
    pub fn read(scheme: Scheme, host: &str, port: u16, username: Option<&'a str>) -> Option<Self> {
        let username = username?;
        LINES.iter().find_map(|format| {
            let template = PRESETS.iter().find(|preset| preset.id == format.preset)?;
            let is_open = |(first, last): &(u16, u16)| (*first..=*last).contains(&port);
            if !template.schemes.contains(&scheme)
                || !template.has_host(host)
                || !format.ports.iter().any(is_open)
            {
                return None;
            }
            let own_form = additions(&template.rotating.username);
            let [(before, _), (country_key, _), ..] = own_form[..] else {
                return None;
            };
            let after_prefix = username.strip_prefix(before);
            let mut parts = after_prefix.unwrap_or(username).split('-');
            let name = parts.next().filter(|name| !name.is_empty())?;
            let mut line = Self {
                template,
                format,
                name,
                country: None,
                others: Vec::new(),
            };
            while let Some(key) = parts.next() {
                // Without the prefix the provider reads the whole username as a name.
                after_prefix?;
                let value = parts.next().filter(|value| !value.is_empty())?;
                if key == country_key.trim_matches('-') && line.country.is_none() {
                    line.country = Some(value.parse().ok()?);
                } else if (key == format.session || format.others.iter().any(|known| known == key))
                    && line.others.iter().all(|(known, _)| *known != key)
                {
                    line.others.push((key, value));
                } else {
                    return None;
                }
            }
            Some(line)
        })
    }

    pub fn username_for(&self, country: CountryCode) -> String {
        let values = Values {
            username: self.name,
            password: "",
            country,
            session: "",
            port: None,
        };
        let mut username = values
            .expand(&self.template.rotating.username)
            .expect("the embedded presets are valid, and a test checks them");
        for (key, value) in &self.others {
            username.push_str(&format!("-{key}-{value}"));
            if *key == self.format.session {
                username.push_str(&country.as_str().to_ascii_lowercase());
            }
        }
        username
    }
}

/// Whether the provider picks the country for a single proxy, because it goes to the gateway of a
/// preset and neither its login nor Ekorre can ask for one. Without `password`, a provider that reads
/// the country there gets the benefit of the doubt.
pub(crate) fn leaves_country_open(
    scheme: Scheme,
    host: &str,
    port: u16,
    username: Option<&str>,
    password: Option<&Secret>,
) -> bool {
    ProviderLine::read(scheme, host, port, username).is_none()
        && PRESETS
            .iter()
            .any(|preset| preset.leaves_country_open_for(host, username, password))
}

fn has_control(text: &str) -> bool {
    text.contains(|c: char| c.is_ascii_control())
}

impl ProviderTemplate {
    pub fn validate(&self) -> Result<(), TemplateError> {
        if self.id.trim().is_empty() {
            return Err(TemplateError::EmptyId);
        }
        if self.name.trim().is_empty() {
            return Err(TemplateError::EmptyName);
        }
        if has_control(&self.id)
            || has_control(&self.name)
            || self.docs_url.as_deref().is_some_and(has_control)
        {
            return Err(TemplateError::ControlCharacter);
        }
        if self.documented_ports.contains(&0) {
            return Err(TemplateError::BadDocumentedPort);
        }
        if self.schemes.is_empty() {
            return Err(TemplateError::NoScheme);
        }
        self.check(&self.rotating)?;
        if self.rotating.uses(Placeholder::Session) {
            return Err(TemplateError::SessionInRotating);
        }
        if let Some(sticky) = &self.sticky {
            self.check(sticky)?;
            // Some providers sell sticky exits as separate ports, which need no token. Check every
            // listed scheme so one scheme cannot silently reuse the rotating endpoint, comparing
            // canonicalized endpoints (e.g. IPv6 forms) rather than raw strings.
            let is_told_apart = self.schemes.iter().all(|scheme| {
                let endpoint = sticky.endpoint_for(*scheme);
                let has_session = [endpoint, &sticky.username, &sticky.password]
                    .into_iter()
                    .any(|text| uses(text, Placeholder::Session));
                if has_session {
                    return true;
                }
                let rotating_endpoint = self.rotating.endpoint_for(*scheme);
                [1u16, 2u16].into_iter().any(|port| {
                    let values = Values {
                        username: "user",
                        password: "password",
                        country: CountryCode::from_str("SE").expect("Sweden is a country"),
                        session: "00000000",
                        port: Some(port),
                    };
                    values.expand_endpoint(endpoint) != values.expand_endpoint(rotating_endpoint)
                })
            });
            if !is_told_apart {
                return Err(TemplateError::NoSessionInSticky);
            }
        }
        Ok(())
    }

    /// Whether an account needs a username. The three `uses` methods look at both forms, and a
    /// template that is not valid counts only as far as it can be read.
    pub fn uses_username(&self) -> bool {
        self.uses(Placeholder::Username)
    }

    pub fn uses_password(&self) -> bool {
        self.uses(Placeholder::Password)
    }

    pub fn uses_port(&self) -> bool {
        self.uses(Placeholder::Port)
    }

    /// Whether the form for `session` and `scheme` uses `{port}`.
    pub fn uses_port_for(&self, session: SessionMode, scheme: Scheme) -> bool {
        let form = match session {
            SessionMode::Rotating => &self.rotating,
            SessionMode::Sticky => match self.sticky.as_ref() {
                Some(sticky) => sticky,
                None => return false,
            },
        };
        [form.endpoint_for(scheme), &form.username, &form.password]
            .into_iter()
            .any(|text| uses(text, Placeholder::Port))
    }

    fn uses(&self, placeholder: Placeholder) -> bool {
        self.rotating.uses(placeholder)
            || self
                .sticky
                .as_ref()
                .is_some_and(|sticky| sticky.uses(placeholder))
    }

    /// Whether `host` is the gateway of this provider. An endpoint with a placeholder in its host
    /// never is, because such a host already names the country.
    pub fn has_host(&self, host: &str) -> bool {
        let canonical = host
            .parse::<std::net::Ipv6Addr>()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|_| host.to_owned());
        self.forms()
            .flat_map(EndpointTemplate::endpoints)
            .filter_map(|endpoint| split_host(endpoint).ok())
            .any(|(gateway, _)| gateway.eq_ignore_ascii_case(&canonical))
    }

    fn leaves_country_open_for(
        &self,
        host: &str,
        username: Option<&str>,
        password: Option<&Secret>,
    ) -> bool {
        self.has_host(host)
            && !self.forms().any(|form| {
                asks_for_country(&form.username, username.unwrap_or_default())
                    || match password {
                        Some(password) => asks_for_country(&form.password, password.expose()),
                        None => {
                            uses(&form.password, Placeholder::Country)
                                || uses(&form.password, Placeholder::CountryUpper)
                        }
                    }
            })
    }

    /// Whether this provider will pick the country for `proxy`, because it is the provider's gateway,
    /// and neither the login nor Ekorre can ask for one there.
    pub fn picks_country_for(&self, proxy: &UpstreamProxy) -> bool {
        let login = proxy.credentials.as_ref();
        let username = login.map(|login| login.username.as_str());
        let no_password = Secret::new("");
        let password = login.map_or(&no_password, |login| &login.password);
        let handled_by_line = ProviderLine::read(proxy.scheme, &proxy.host, proxy.port, username)
            .is_some_and(|line| *line.template == *self);
        !handled_by_line && self.leaves_country_open_for(&proxy.host, username, Some(password))
    }

    /// The account's own username in one that was made for the gateway: "alice" in
    /// "user-alice-session-1". A name without anything from the template stays as it is.
    pub fn plain_username<'a>(&self, username: &'a str) -> &'a str {
        self.plain(username, Placeholder::Username, |form| &form.username)
    }

    /// The same for the password, where some providers put the country and the session.
    pub fn plain_password<'a>(&self, password: &'a str) -> &'a str {
        self.plain(password, Placeholder::Password, |form| &form.password)
    }

    /// The two forms add different things, so the shorter result is the one with nothing left.
    fn plain<'a>(
        &self,
        text: &'a str,
        own: Placeholder,
        template: impl Fn(&EndpointTemplate) -> &str,
    ) -> &'a str {
        self.forms()
            .map(|form| without_additions(template(form), own, text))
            .min_by_key(|plain| plain.len())
            .unwrap_or(text)
    }

    fn forms(&self) -> impl Iterator<Item = &EndpointTemplate> {
        iter::once(&self.rotating).chain(&self.sticky)
    }

    /// Checks everything that both forms share.
    fn check(&self, form: &EndpointTemplate) -> Result<(), TemplateError> {
        let mut own_endpoints = form.scheme_endpoints.keys();
        if let Some(scheme) = own_endpoints.find(|scheme| !self.schemes.contains(scheme)) {
            return Err(TemplateError::SchemeEndpointNotOffered(*scheme));
        }
        for text in form.texts() {
            if has_control(text) {
                return Err(TemplateError::ControlCharacter);
            }
            segments(text)?;
        }
        // One scheme at a time. An endpoint without the country would send that scheme's traffic
        // out anywhere, even if the endpoint that it replaces has one.
        let names_country =
            |text| uses(text, Placeholder::Country) || uses(text, Placeholder::CountryUpper);
        for scheme in &self.schemes {
            let sent = [form.endpoint_for(*scheme), &form.username, &form.password];
            if !sent.into_iter().any(names_country) {
                return Err(TemplateError::NoCountry);
            }
        }
        // Real values are not known yet, so try the endpoints with plain ones.
        let values = Values {
            username: "user",
            password: "password",
            country: CountryCode::from_str("SE").expect("Sweden is a country"),
            session: "00000000",
            port: Some(1),
        };
        for endpoint in form.endpoints() {
            values.expand_endpoint(endpoint)?;
        }
        Ok(())
    }
}

impl EndpointTemplate {
    fn endpoint_for(&self, scheme: Scheme) -> &str {
        self.scheme_endpoints.get(&scheme).unwrap_or(&self.endpoint)
    }

    fn endpoints(&self) -> impl Iterator<Item = &str> {
        iter::once(&self.endpoint)
            .chain(self.scheme_endpoints.values())
            .map(String::as_str)
    }

    fn texts(&self) -> impl Iterator<Item = &str> {
        self.endpoints()
            .chain([self.username.as_str(), self.password.as_str()])
    }

    fn uses(&self, placeholder: Placeholder) -> bool {
        self.texts().any(|text| uses(text, placeholder))
    }
}

impl AccountSpec {
    /// Checks the template and that this account fills all of it.
    pub fn validate(&self) -> Result<(), TemplateError> {
        self.template.validate()?;
        if !self.template.schemes.contains(&self.scheme) {
            return Err(TemplateError::SchemeNotOffered);
        }
        if has_control(&self.username) {
            return Err(TemplateError::ControlCharacter);
        }
        if self.countries.is_empty() {
            return Err(TemplateError::NoCountries);
        }
        let mut seen = Vec::with_capacity(self.countries.len());
        for &country in &self.countries {
            if seen.contains(&country) {
                return Err(TemplateError::DuplicateCountry);
            }
            seen.push(country);
        }
        let form = match self.session {
            SessionMode::Rotating => &self.template.rotating,
            SessionMode::Sticky => self
                .template
                .sticky
                .as_ref()
                .ok_or(TemplateError::StickyUnsupported)?,
        };
        if self.username.is_empty() && form.uses(Placeholder::Username) {
            return Err(TemplateError::UsernameMissing);
        }
        // The password cannot make a difference here, except in an endpoint that uses it.
        let session = SessionToken("00000000".to_owned());
        for country in &self.countries {
            self.resolve(*country, &session, &Secret::new("password"))?;
        }
        Ok(())
    }

    pub fn resolve(
        &self,
        country: CountryCode,
        session: &SessionToken,
        password: &Secret,
    ) -> Result<UpstreamProxy, TemplateError> {
        let form = match self.session {
            SessionMode::Rotating => &self.template.rotating,
            SessionMode::Sticky => self
                .template
                .sticky
                .as_ref()
                .ok_or(TemplateError::StickyUnsupported)?,
        };
        let values = Values {
            username: &self.username,
            password: password.expose(),
            country,
            session: session.as_str(),
            port: self.port,
        };
        let (host, port) = values.expand_endpoint(form.endpoint_for(self.scheme))?;
        let username = values.expand(&form.username)?;
        let password = Secret::new(values.expand(&form.password)?);
        Ok(UpstreamProxy {
            scheme: self.scheme,
            host,
            port,
            credentials: Credentials::unless_empty(username, password),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Placeholder {
    Username,
    Password,
    Country,
    CountryUpper,
    Session,
    Port,
}

enum Segment<'a> {
    Text(&'a str),
    Placeholder(Placeholder),
}

fn segments(template: &str) -> Result<Vec<Segment<'_>>, TemplateError> {
    let mut segments = Vec::new();
    let mut rest = template;
    while let Some(brace) = rest.find(['{', '}']) {
        let (text, from_brace) = rest.split_at(brace);
        let (name, after) = from_brace
            .strip_prefix('{')
            .and_then(|inner| inner.split_once('}'))
            .filter(|(name, _)| !name.contains('{'))
            .ok_or(TemplateError::StrayBrace)?;
        segments.push(Segment::Text(text));
        segments.push(Segment::Placeholder(match name {
            "username" => Placeholder::Username,
            "password" => Placeholder::Password,
            "country" => Placeholder::Country,
            "country_upper" => Placeholder::CountryUpper,
            "session" => Placeholder::Session,
            "port" => Placeholder::Port,
            _ => return Err(TemplateError::UnknownPlaceholder(name.to_owned())),
        }));
        rest = after;
    }
    segments.push(Segment::Text(rest));
    Ok(segments)
}

/// False for a text that `segments` cannot read.
fn uses(template: &str, placeholder: Placeholder) -> bool {
    let is_it =
        |segment: &Segment| matches!(segment, Segment::Placeholder(found) if *found == placeholder);
    segments(template).is_ok_and(|segments| segments.iter().any(is_it))
}

/// Each text of a template with the placeholder that follows it. Only the last can have none.
fn additions(template: &str) -> Vec<(&str, Option<Placeholder>)> {
    let mut additions = Vec::new();
    for segment in segments(template).unwrap_or_default() {
        match (segment, additions.last_mut()) {
            (Segment::Text(text), _) => additions.push((text, None)),
            (Segment::Placeholder(placeholder), Some((_, follows))) => *follows = Some(placeholder),
            // `segments` starts with a text, even if it is empty.
            (Segment::Placeholder(_), None) => {}
        }
    }
    additions
}

fn asks_for_country(template: &str, login: &str) -> bool {
    additions(template)
        .into_iter()
        .filter(|(_, follows)| {
            matches!(
                follows,
                Some(Placeholder::Country | Placeholder::CountryUpper)
            )
        })
        .any(|(label, _)| {
            login
                .match_indices(label)
                .any(|(at, _)| starts_with_country(&login[at + label.len()..]))
        })
}

/// In either case, because providers take both.
fn starts_with_country(text: &str) -> bool {
    first_word(text).parse::<CountryCode>().is_ok()
}

fn first_word(text: &str) -> &str {
    let end = text.find(|c: char| !c.is_ascii_alphanumeric());
    &text[..end.unwrap_or(text.len())]
}

/// Whether `text` starts with the literal + placeholder sequence in `chain`.
fn matches_addition_chain(chain: &[(&str, Option<Placeholder>)], text: &str) -> bool {
    let Some(&(label, follows)) = chain.first() else {
        return true;
    };
    let Some(value) = text.strip_prefix(label) else {
        return false;
    };
    if label.contains(|c: char| c.is_ascii_alphabetic()) {
        return true;
    }
    let word = first_word(value);
    let ok = match follows {
        Some(Placeholder::Country | Placeholder::CountryUpper) => {
            word.parse::<CountryCode>().is_ok()
        }
        Some(Placeholder::Session) => word.parse::<SessionToken>().is_ok(),
        None => label.is_empty() && value.is_empty(),
        _ => false,
    };
    ok && matches_addition_chain(&chain[1..], &value[word.len()..])
}

/// Takes away what `template` writes before the account's `own` text, and everything from the first
/// thing that it writes after it.
fn without_additions<'a>(template: &str, own: Placeholder, text: &'a str) -> &'a str {
    let additions = additions(template);
    let Some(own) = additions
        .iter()
        .position(|(_, follows)| *follows == Some(own))
    else {
        return text;
    };
    let text = text.strip_prefix(additions[own].0).unwrap_or(text);
    let trailing = &additions[own + 1..];
    let end = trailing
        .iter()
        .enumerate()
        .filter_map(|(idx, (label, _))| {
            let mut places = text.match_indices(label).map(|(at, _)| at);
            if label.contains(|c: char| c.is_ascii_alphabetic()) {
                return places.next();
            }
            // A bare "-" appears in ordinary usernames (e.g. "alice-de"), so verify the value and
            // the trailing template suffix that follows it.
            places.find(|&at| matches_addition_chain(&trailing[idx..], &text[at..]))
        })
        .min();
    &text[..end.unwrap_or(text.len())]
}

struct Values<'a> {
    username: &'a str,
    password: &'a str,
    country: CountryCode,
    session: &'a str,
    port: Option<u16>,
}

impl Values<'_> {
    /// One pass over the template, so a brace inside a value is never read as a placeholder.
    fn expand(&self, template: &str) -> Result<String, TemplateError> {
        let mut expanded = String::new();
        for segment in segments(template)? {
            match segment {
                Segment::Text(text) => expanded.push_str(text),
                Segment::Placeholder(Placeholder::Username) => expanded.push_str(self.username),
                Segment::Placeholder(Placeholder::Password) => expanded.push_str(self.password),
                Segment::Placeholder(Placeholder::Country) => {
                    expanded.push_str(&self.country.as_str().to_ascii_lowercase());
                }
                Segment::Placeholder(Placeholder::CountryUpper) => {
                    expanded.push_str(self.country.as_str());
                }
                Segment::Placeholder(Placeholder::Session) => expanded.push_str(self.session),
                Segment::Placeholder(Placeholder::Port) => {
                    expanded.push_str(&self.port.ok_or(TemplateError::PortMissing)?.to_string());
                }
            }
        }
        Ok(expanded)
    }

    fn expand_endpoint(&self, template: &str) -> Result<(String, u16), TemplateError> {
        split_endpoint(&self.expand(template)?).map_err(|_| TemplateError::BadEndpoint)
    }
}

/// What a client shows when [`ProviderTemplate::picks_country_for`] is true for a proxy in a list.
pub fn random_country_notice(provider: &str) -> String {
    format!("{provider} picks a random country for these lines.")
}

/// What a client shows before it uses an account, because a provider that closes ports breaks some
/// apps. `None` when the provider lists no ports.
pub fn documented_ports_notice(provider: &str, ports: &[u16]) -> Option<String> {
    let (last, others) = ports.split_last()?;
    let list = if others.is_empty() {
        format!("port {last}")
    } else {
        let others: Vec<String> = others.iter().map(u16::to_string).collect();
        format!("ports {} and {last}", others.join(", "))
    };
    Some(format!(
        "{provider} opens only {list} by default. Mail and some apps may not work."
    ))
}

/// Only present for a connected gateway with both rotating and sticky forms.
/// Limits are inclusive, in minutes. No limits means the provider chooses the duration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpSession {
    pub mode: SessionMode,
    pub minutes: Option<u16>,
    pub limits: Option<[u16; 2]>,
}

impl crate::ProxySource {
    /// Build a temporary account for this connection. A sticky port can keep the old
    /// address despite a new token, so explicit controls use the preset's gateway.
    pub fn session_account(&self, country: CountryCode) -> Option<(AccountSpec, IpSession)> {
        let (spec, duration) = match self {
            Self::Account(account) => {
                let spec = &account.spec;
                if !spec.template.sticky.as_ref()?.uses(Placeholder::Session) {
                    return None;
                }
                (spec.clone(), None)
            }
            Self::Static(p) => {
                let line = ProviderLine::read(p.scheme, &p.host, p.port, p.username.as_deref())?;
                let value = |key| line.others.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
                let sticky = p.port > 10000 || value("session").is_some();
                let duration = value("sessionduration").map_or(Some(10), |s| s.parse().ok())?;
                if !(1..=1440).contains(&duration) {
                    return None;
                }
                (
                    AccountSpec {
                        template: line.template.clone(),
                        scheme: p.scheme,
                        username: line.name.to_owned(),
                        port: None,
                        countries: vec![country],
                        session: if sticky {
                            SessionMode::Sticky
                        } else {
                            SessionMode::Rotating
                        },
                    },
                    Some(duration),
                )
            }
        };
        // Match the complete stored template, allowing an already-customized session duration.
        // A custom gateway may reuse a preset's ID, so every other field must still match.
        let session_info = preset_session_info(&spec.template);
        let limits = session_info.map(|(limits, _)| limits);
        let mode = spec.session;
        let minutes = session_info
            .filter(|_| mode == SessionMode::Sticky)
            .map(|(_, current)| duration.unwrap_or(current));
        Some((
            spec,
            IpSession {
                mode,
                minutes,
                limits,
            },
        ))
    }

    pub fn with_session(
        &self,
        country: CountryCode,
        mode: SessionMode,
        minutes: Option<u16>,
    ) -> Option<Self> {
        let (mut spec, options) = self.session_account(country)?;
        spec.session = mode;
        match (mode, options.limits, minutes) {
            (SessionMode::Rotating, _, None) | (SessionMode::Sticky, None, None) => {}
            (SessionMode::Sticky, Some([min, max]), Some(n)) if (min..=max).contains(&n) => {
                let form = spec.template.sticky.as_mut()?;
                match spec.template.id.as_str() {
                    "iproyal-residential" => {
                        let (prefix, _) = form.password.rsplit_once("_lifetime-")?;
                        form.password = format!("{prefix}_lifetime-{n}m");
                    }
                    "oxylabs-residential" => {
                        let (prefix, _) = form.username.rsplit_once("-sesstime-")?;
                        form.username = format!("{prefix}-sesstime-{n}");
                    }
                    "decodo-residential" => {
                        let (prefix, _) = form.username.rsplit_once("-sessionduration-")?;
                        form.username = format!("{prefix}-sessionduration-{n}");
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
        Some(Self::Account(crate::ProviderAccount {
            id: self.id(),
            spec,
        }))
    }
}

/// Returns `(limits, current_minutes)` when `template` matches a built-in duration-limited preset,
/// even if an earlier [`ProxySource::with_session`] call already replaced the default duration.
fn preset_session_info(template: &ProviderTemplate) -> Option<([u16; 2], u16)> {
    let preset = PRESETS.iter().find(|preset| preset.id == template.id)?;
    let (limits, default_suffix, current) = match preset.id.as_str() {
        "decodo-residential" => {
            let sticky = template.sticky.as_ref()?;
            let (_, value) = sticky.username.rsplit_once("-sessionduration-")?;
            let current: u16 = value.parse().ok()?;
            ([1, 1440], "1440", current)
        }
        "oxylabs-residential" => {
            let sticky = template.sticky.as_ref()?;
            let (_, value) = sticky.username.rsplit_once("-sesstime-")?;
            let current: u16 = value.parse().ok()?;
            ([10, 1440], "1440", current)
        }
        "iproyal-residential" => {
            let sticky = template.sticky.as_ref()?;
            let (_, value) = sticky.password.rsplit_once("_lifetime-")?;
            let current: u16 = if value == "7d" {
                10080
            } else {
                value.strip_suffix('m')?.parse().ok()?
            };
            ([1, 10080], "7d", current)
        }
        _ => return None,
    };
    if !(limits[0]..=limits[1]).contains(&current) {
        return None;
    }
    let mut normalized = template.clone();
    let sticky = normalized.sticky.as_mut()?;
    match preset.id.as_str() {
        "iproyal-residential" => {
            let (prefix, _) = sticky.password.rsplit_once("_lifetime-")?;
            sticky.password = format!("{prefix}_lifetime-{default_suffix}");
        }
        "oxylabs-residential" => {
            let (prefix, _) = sticky.username.rsplit_once("-sesstime-")?;
            sticky.username = format!("{prefix}-sesstime-{default_suffix}");
        }
        "decodo-residential" => {
            let (prefix, _) = sticky.username.rsplit_once("-sessionduration-")?;
            sticky.username = format!("{prefix}-sessionduration-{default_suffix}");
        }
        _ => return None,
    }
    (normalized == *preset).then_some((limits, current))
}
