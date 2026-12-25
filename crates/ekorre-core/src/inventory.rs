//! What clients see of the proxies: one view for each source, and one entry for each country.

use std::ops::Not;

use serde::{Deserialize, Serialize};

use crate::{
    config::{ProviderAccount, ProxySource, StaticProxy},
    country::CountryCode,
    import::format_endpoint,
    observe::{CountryVerdict, ProbeReport},
    value::{Scheme, SourceId},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CountryEntry {
    /// `None` groups sources whose country is still unknown.
    pub country: Option<CountryCode>,
    pub sources: u32,
    pub disputed: bool,
}

/// What clients may see of a source. Never a password.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceView {
    pub id: SourceId,
    /// `host:port`, or the template name for an account.
    pub label: String,
    pub scheme: Scheme,
    pub username: Option<String>,
    pub countries: Vec<CountryCode>,
    pub documented_ports: Vec<u16>,
    pub last_probe: Option<ProbeReport>,
    /// Whether this is a provider account and not a single proxy. The JSON leaves out `false`: a
    /// full list has room for about 40 characters of login per proxy, and this would take 19.
    #[serde(default, skip_serializing_if = "Not::not")]
    pub is_account: bool,
    /// The country that the user set for a single proxy. `countries` does not tell it from an
    /// observed one.
    pub country_override: Option<CountryCode>,
}

impl ProxySource {
    /// The countries this source can serve. For a static proxy that is the one the user set, or
    /// else the one its last probe observed.
    pub fn countries(&self, last_probe: Option<&ProbeReport>) -> Vec<CountryCode> {
        match self {
            Self::Static(proxy) => proxy
                .country
                .or(observed_country(last_probe))
                .into_iter()
                .collect(),
            Self::Account(account) => account.spec.countries.clone(),
        }
    }

    pub fn view(&self, last_probe: Option<ProbeReport>) -> SourceView {
        let countries = self.countries(last_probe.as_ref());
        match self {
            Self::Static(StaticProxy {
                id,
                scheme,
                host,
                port,
                username,
                country,
            }) => SourceView {
                id: *id,
                label: format_endpoint(host, *port),
                scheme: *scheme,
                username: username.clone(),
                countries,
                documented_ports: Vec::new(),
                last_probe,
                is_account: false,
                country_override: *country,
            },
            Self::Account(ProviderAccount { id, spec }) => SourceView {
                id: *id,
                label: spec.template.name.clone(),
                scheme: spec.scheme,
                username: Some(spec.username.clone()),
                countries,
                documented_ports: spec.template.documented_ports.clone(),
                last_probe,
                is_account: true,
                country_override: None,
            },
        }
    }

    /// Whether the last probe saw another country than the one this source is listed under. The
    /// verdict in the report can be out of date, because the user may have set a country since.
    fn is_disputed(&self, listed: CountryCode, last_probe: Option<&ProbeReport>) -> bool {
        let is_about_listed = match self {
            Self::Static(_) => true,
            Self::Account(_) => last_probe.and_then(|report| report.country) == Some(listed),
        };
        is_about_listed
            && CountryVerdict::new(Some(listed), observed_country(last_probe))
                == CountryVerdict::Disputed
    }
}

fn observed_country(report: Option<&ProbeReport>) -> Option<CountryCode> {
    report?.exit.as_ref()?.country
}

/// Groups the sources by country, sorted by English name, with the unknown group last.
pub fn group_by_country<'a>(
    sources: &[ProxySource],
    last_probe: impl Fn(SourceId) -> Option<&'a ProbeReport>,
) -> Vec<CountryEntry> {
    let mut entries: Vec<CountryEntry> = Vec::new();
    let mut add = |country: Option<CountryCode>, disputed: bool| {
        if let Some(entry) = entries.iter_mut().find(|entry| entry.country == country) {
            entry.sources += 1;
            entry.disputed |= disputed;
        } else {
            entries.push(CountryEntry {
                country,
                sources: 1,
                disputed,
            });
        }
    };
    for source in sources {
        let probe = last_probe(source.id());
        let countries = source.countries(probe);
        if countries.is_empty() {
            add(None, false);
        }
        for country in countries {
            add(Some(country), source.is_disputed(country, probe));
        }
    }
    entries.sort_by_key(|entry| {
        (
            entry.country.is_none(),
            entry.country.map(CountryCode::name),
        )
    });
    entries
}
