//! Provider formats are data. Nothing in this module knows a provider by name.

use std::{collections::BTreeMap, iter, str::FromStr};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    config::{AccountSpec, SessionMode},
    country::CountryCode,
    import::split_endpoint,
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
    #[error("{{session}} belongs only in the sticky form")]
    SessionInRotating,
    #[error("the sticky form needs {{session}} or an endpoint of its own")]
    NoSessionInSticky,
    #[error("the template lists no scheme")]
    NoScheme,
    #[error("the endpoint must have the form host:port")]
    BadEndpoint,
    #[error("the template has an endpoint for {0}, which is not one of its schemes")]
    SchemeEndpointNotOffered(Scheme),
    #[error("the template does not list the chosen scheme")]
    SchemeNotOffered,
    #[error("the template needs a port")]
    PortMissing,
    #[error("the template has no sticky form")]
    StickyUnsupported,
    #[error("choose at least one country")]
    NoCountries,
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

/// The templates that ship with Ekorre. `extension/` reads the same file.
pub fn provider_presets() -> Vec<ProviderTemplate> {
    serde_json::from_str(include_str!("../data/provider-presets.json"))
        .expect("the embedded presets are valid, and a test checks them")
}

impl ProviderTemplate {
    pub fn validate(&self) -> Result<(), TemplateError> {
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
            // listed scheme so one scheme cannot silently reuse the rotating endpoint.
            let is_told_apart = self.schemes.iter().all(|scheme| {
                let endpoint = sticky.endpoint_for(*scheme);
                let has_session = [endpoint, &sticky.username, &sticky.password]
                    .into_iter()
                    .any(|text| uses(text, Placeholder::Session));
                has_session || endpoint != self.rotating.endpoint_for(*scheme)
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

    fn uses(&self, placeholder: Placeholder) -> bool {
        self.rotating.uses(placeholder)
            || self
                .sticky
                .as_ref()
                .is_some_and(|sticky| sticky.uses(placeholder))
    }

    /// Checks everything that both forms share.
    fn check(&self, form: &EndpointTemplate) -> Result<(), TemplateError> {
        let mut own_endpoints = form.scheme_endpoints.keys();
        if let Some(scheme) = own_endpoints.find(|scheme| !self.schemes.contains(scheme)) {
            return Err(TemplateError::SchemeEndpointNotOffered(*scheme));
        }
        for text in form.texts() {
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
        if self.countries.is_empty() {
            return Err(TemplateError::NoCountries);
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
