//! What clients see of the proxies: one view for each source, and one entry for each country.

use std::ops::Not;

use serde::{Deserialize, Serialize};

use crate::{
    config::{ProviderAccount, ProxySource, StaticProxy},
    country::CountryCode,
    import::format_endpoint,
    observe::{CountryVerdict, ProbeReport},
    template::ProviderLine,
    value::{Scheme, SourceId},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CountryEntry {
    /// `None` groups sources whose country is still unknown.
    pub country: Option<CountryCode>,
    pub sources: u32,
    pub disputed: bool,
    /// No proxy is set to this country, but Ekorre can ask a provider for it. The JSON leaves out
    /// `false`.
    #[serde(default, skip_serializing_if = "Not::not")]
    pub on_request: bool,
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

impl SourceView {
    /// The host of a single proxy. `None` for an account, whose label is a name.
    pub fn host(&self) -> Option<&str> {
        Some(self.endpoint()?.0)
    }

    fn endpoint(&self) -> Option<(&str, u16)> {
        let (host, port) = self.label.rsplit_once(':').filter(|_| !self.is_account)?;
        let host = host
            .strip_prefix('[')
            .and_then(|inner| inner.strip_suffix(']'))
            .unwrap_or(host);
        Some((host, port.parse().ok()?))
    }

    /// Whether this is a single proxy that Ekorre can ask for any country.
    pub fn asks_for_country(&self) -> bool {
        self.endpoint().is_some_and(|(host, port)| {
            ProviderLine::read(self.scheme, host, port, self.username.as_deref()).is_some()
        })
    }
}

impl ProxySource {
    /// The countries that this source is listed under. For a static proxy that is the one the user
    /// set, or else the one its last probe observed.
    pub fn countries(&self, last_probe: Option<&ProbeReport>) -> Vec<CountryCode> {
        match self {
            // Without a country its provider picks one each time, so what a probe saw means nothing.
            Self::Static(proxy) if proxy.asks_for_country() => {
                proxy.own_country().into_iter().collect()
            }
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

    /// Whether Ekorre can reach `country` through this source.
    pub fn serves(&self, country: CountryCode, last_probe: Option<&ProbeReport>) -> bool {
        self.is_any_country() || self.countries(last_probe).contains(&country)
    }

    fn is_any_country(&self) -> bool {
        matches!(self, Self::Static(proxy) if proxy.asks_for_country())
    }

    /// Whether the last probe saw another country than `listed`. The verdict in the report can be out
    /// of date, because the user may have set a country since.
    pub fn is_disputed(&self, listed: CountryCode, last_probe: Option<&ProbeReport>) -> bool {
        let is_fixed = matches!(self, Self::Static(proxy) if !proxy.asks_for_country());
        // Where Ekorre asks for a country, a probe says nothing about the others.
        let is_about_listed =
            is_fixed || last_probe.and_then(|report| report.country) == Some(listed);
        is_about_listed
            && CountryVerdict::new(Some(listed), observed_country(last_probe))
                == CountryVerdict::Disputed
    }
}

fn observed_country(report: Option<&ProbeReport>) -> Option<CountryCode> {
    report?.exit.as_ref()?.country
}

/// Groups the sources by country, sorted by English name, with the unknown group last. A source that
/// can ask for any country counts in every one.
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
                on_request: false,
            });
        }
    };
    let (flexible, fixed): (Vec<&ProxySource>, Vec<_>) =
        sources.iter().partition(|source| source.is_any_country());
    for source in fixed {
        let probe = last_probe(source.id());
        let countries = source.countries(probe);
        if countries.is_empty() {
            add(None, false);
        }
        let mut seen = Vec::with_capacity(countries.len());
        for country in countries {
            if !seen.contains(&country) {
                seen.push(country);
                add(Some(country), source.is_disputed(country, probe));
            }
        }
    }
    if !flexible.is_empty() {
        let own: Vec<CountryCode> = flexible
            .iter()
            .flat_map(|source| source.countries(None))
            .collect();
        for &country in CountryCode::all() {
            let disputed = flexible
                .iter()
                .any(|source| source.is_disputed(country, last_probe(source.id())));
            let found = entries
                .iter()
                .position(|entry| entry.country == Some(country));
            let place = found.unwrap_or_else(|| {
                entries.push(CountryEntry {
                    country: Some(country),
                    sources: 0,
                    disputed: false,
                    on_request: !own.contains(&country),
                });
                entries.len() - 1
            });
            entries[place].sources += u32::try_from(flexible.len()).unwrap_or(u32::MAX);
            entries[place].disputed |= disputed;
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
