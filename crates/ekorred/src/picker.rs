//! Chooses the proxy for a country, and remembers which ones worked.

use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use ekorre_core::{
    CountryCode, CountryVerdict, ProbeReport, ProxySource, SessionMode, SessionToken, SourceId,
};

/// A proxy that failed goes to the end of the line for this long.
const FAILURE_MEMORY: Duration = Duration::from_secs(10 * 60);

#[derive(Default)]
pub struct Picker {
    /// By country too, because one account can serve one country and fail for another.
    health: HashMap<(SourceId, CountryCode), Health>,
    /// Failed in this attempt.
    tried: HashSet<SourceId>,
    held: Option<Held>,
}

#[derive(Default)]
struct Health {
    failed_at: Option<Instant>,
    worked_at: Option<Instant>,
    /// Whether the last exit check that could tell saw another country.
    is_elsewhere: Option<bool>,
}

/// The proxy that this connection must keep, also across retries: a sticky account, because the
/// user wants one address, or any proxy while failover is off.
struct Held {
    source: SourceId,
    country: CountryCode,
    token: SessionToken,
    // An explicit choice lasts for this connection only. Never change the saved login.
    override_session: Option<(Box<ProxySource>, ekorre_core::IpSession)>,
}

impl Picker {
    /// The user asked for a country. A sticky session goes on when the country stays the same and
    /// the held source still serves it.
    pub fn start(
        &mut self,
        country: CountryCode,
        sources: &[ProxySource],
        probes: &HashMap<SourceId, ProbeReport>,
    ) {
        let keeps = self.held.as_ref().is_some_and(|held| {
            held.country == country
                && sources.iter().any(|source| {
                    source.id() == held.source
                        && source.serves(country, probes.get(&held.source))
                        && (held.override_session.is_some() || is_sticky(source))
                })
        });
        if !keeps {
            self.held = None;
        }
    }

    pub fn change_session(
        &mut self,
        source: ProxySource,
        country: CountryCode,
        options: ekorre_core::IpSession,
    ) {
        self.held = Some(Held {
            source: source.id(),
            country,
            token: SessionToken::random(),
            override_session: Some((Box::new(source), options)),
        });
    }

    pub fn session(&self, source: SourceId) -> Option<(&ProxySource, ekorre_core::IpSession)> {
        let held = self.held.as_ref().filter(|h| h.source == source)?;
        let (proxy, options) = held.override_session.as_ref()?;
        Some((proxy, *options))
    }

    /// The user disconnected, which ends a sticky session.
    pub fn end(&mut self) {
        self.held = None;
    }

    /// A new attempt may try every proxy again.
    pub fn new_attempt(&mut self) {
        self.tried.clear();
    }

    /// The next proxy for this connection and the token for its session. Never one of another
    /// country, and `None` when nothing is left to try.
    pub fn pick<'a>(
        &mut self,
        country: CountryCode,
        sources: &'a [ProxySource],
        probes: &HashMap<SourceId, ProbeReport>,
        failover: bool,
    ) -> Option<(&'a ProxySource, SessionToken)> {
        if failover
            && self.held.as_ref().is_some_and(|held| {
                self.tried.contains(&held.source)
                    && match &held.override_session {
                        Some((_, options)) => options.mode == SessionMode::Rotating,
                        None => sources
                            .iter()
                            .find(|source| source.id() == held.source)
                            .is_none_or(|source| !is_sticky(source)),
                    }
            })
        {
            self.end();
        }
        if let Some(held) = self.held.as_ref().filter(|held| held.country == country)
            && let Some(source) = sources.iter().find(|source| {
                source.id() == held.source && source.serves(country, probes.get(&held.source))
            })
        {
            let may_try = !self.tried.contains(&held.source);
            return may_try.then(|| (source, held.token.clone()));
        }
        let source = self
            .in_order(country, sources, probes)
            .into_iter()
            .find(|source| !self.tried.contains(&source.id()))?;
        let token = SessionToken::random();
        self.held = (is_sticky(source) || !failover).then(|| Held {
            source: source.id(),
            country,
            token: token.clone(),
            override_session: None,
        });
        Some((source, token))
    }

    /// Every proxy for a country, the best one first. The earlier a reason stands here, the more it
    /// counts. None of them takes a proxy off the list, because an address database can be wrong.
    pub fn in_order<'a>(
        &self,
        country: CountryCode,
        sources: &'a [ProxySource],
        probes: &HashMap<SourceId, ProbeReport>,
    ) -> Vec<&'a ProxySource> {
        let mut candidates: Vec<_> = sources
            .iter()
            .filter(|source| source.serves(country, probes.get(&source.id())))
            .collect();
        candidates.sort_by_cached_key(|source| {
            let probe = probes.get(&source.id());
            let health = self.health.get(&(source.id(), country));
            let failed_at = health.and_then(|health| health.failed_at);
            let has_failed = failed_at.is_some_and(|at| at.elapsed() < FAILURE_MEMORY);
            let (is_random, keeps_address) = match source {
                ProxySource::Static(proxy) => {
                    (proxy.leaves_country_open(), proxy.asks_for_country())
                }
                ProxySource::Account(_) => (false, false),
            };
            // The connection itself knows better than an older probe.
            let is_elsewhere = health
                .and_then(|health| health.is_elsewhere)
                .unwrap_or_else(|| source.is_disputed(country, probe));
            // A provider can keep the address of a port when the country in the login changes, so
            // another port is the better choice after a switch.
            let is_taken = keeps_address && self.has_worked_elsewhere(source.id(), country);
            // One that the user set to this country comes before one that can ask for any.
            let is_listed = source.countries(probe).contains(&country);
            (
                has_failed,
                is_random,
                is_elsewhere,
                is_taken,
                !is_listed,
                Reverse(health.and_then(|health| health.worked_at)),
            )
        });
        candidates
    }

    fn has_worked_elsewhere(&self, source: SourceId, country: CountryCode) -> bool {
        self.health.iter().any(|((known, place), health)| {
            *known == source && *place != country && health.worked_at.is_some()
        })
    }

    pub fn failed(&mut self, source: SourceId, country: CountryCode) {
        self.tried.insert(source);
        let health = self.health.entry((source, country)).or_default();
        health.failed_at = Some(Instant::now());
    }

    /// `verdict` is what the exit check said about the country, if it could look.
    pub fn worked(
        &mut self,
        source: SourceId,
        country: CountryCode,
        verdict: Option<CountryVerdict>,
    ) {
        let health = self.health.entry((source, country)).or_default();
        health.failed_at = None;
        health.worked_at = Some(Instant::now());
        match verdict {
            Some(CountryVerdict::Match) => health.is_elsewhere = Some(false),
            Some(CountryVerdict::Disputed) => health.is_elsewhere = Some(true),
            Some(CountryVerdict::Unknown) | None => {}
        }
    }
}

fn is_sticky(source: &ProxySource) -> bool {
    matches!(source, ProxySource::Account(account) if account.spec.session == SessionMode::Sticky)
}

#[cfg(test)]
mod tests {
    use ekorre_core::{AccountSpec, ProviderAccount, Scheme, StaticProxy, provider_presets};

    use super::*;

    fn sweden() -> CountryCode {
        "SE".parse().unwrap()
    }

    fn proxy(country: &str) -> ProxySource {
        ProxySource::Static(StaticProxy {
            id: SourceId::random(),
            scheme: Scheme::Http,
            host: "192.0.2.1".into(),
            port: 8080,
            username: None,
            country: Some(country.parse().unwrap()),
        })
    }

    fn sticky_account() -> ProxySource {
        ProxySource::Account(ProviderAccount {
            id: SourceId::random(),
            spec: AccountSpec {
                template: provider_presets().remove(0),
                scheme: Scheme::Http,
                username: "alice".into(),
                port: None,
                countries: vec![sweden(), "DE".parse().unwrap()],
                session: SessionMode::Sticky,
            },
        })
    }

    struct Bench {
        picker: Picker,
        sources: Vec<ProxySource>,
        failover: bool,
    }

    impl Bench {
        fn new(sources: Vec<ProxySource>, failover: bool) -> Self {
            Self {
                picker: Picker::default(),
                sources,
                failover,
            }
        }

        fn pick(&mut self, country: &str) -> Option<(SourceId, SessionToken)> {
            let country = country.parse().unwrap();
            self.picker
                .pick(country, &self.sources, &HashMap::new(), self.failover)
                .map(|(source, token)| (source.id(), token))
        }

        fn order(&self, country: &str) -> Vec<SourceId> {
            let country = country.parse().unwrap();
            let order = self
                .picker
                .in_order(country, &self.sources, &HashMap::new());
            order.into_iter().map(ProxySource::id).collect()
        }

        fn pick_id(&mut self) -> Option<SourceId> {
            self.pick("SE").map(|(id, _)| id)
        }
    }

    #[test]
    fn failover_tries_each_proxy_of_the_country_once() {
        let mut bench = Bench::new(vec![proxy("SE"), proxy("DE"), proxy("SE")], true);
        let ids: Vec<_> = bench.sources.iter().map(ProxySource::id).collect();
        assert_eq!(bench.pick_id(), Some(ids[0]));
        bench.picker.failed(ids[0], sweden());
        assert_eq!(bench.pick_id(), Some(ids[2]), "never the German one");
        bench.picker.failed(ids[2], sweden());
        assert_eq!(bench.pick_id(), None);
        bench.picker.new_attempt();
        assert!(bench.pick_id().is_some(), "a retry starts over");
    }

    #[test]
    fn the_last_one_that_worked_comes_first() {
        let mut bench = Bench::new(vec![proxy("SE"), proxy("SE"), proxy("SE")], true);
        let ids: Vec<_> = bench.sources.iter().map(ProxySource::id).collect();
        bench.picker.failed(ids[0], sweden());
        bench.picker.worked(ids[2], sweden(), None);
        let order = bench
            .picker
            .in_order(sweden(), &bench.sources, &HashMap::new());
        let order: Vec<_> = order.into_iter().map(ProxySource::id).collect();
        assert_eq!(order, [ids[2], ids[1], ids[0]]);
    }

    /// The owner's case: old lines whose provider picks the country, which even worked before.
    #[test]
    fn a_line_with_a_random_country_comes_after_every_proxy_that_asks_for_it() {
        let line = |host: &str, port, username: &str| {
            ProxySource::Static(StaticProxy {
                id: SourceId::random(),
                scheme: Scheme::Http,
                host: host.into(),
                port,
                username: Some(username.into()),
                country: Some(sweden()),
            })
        };
        // This port is not one where the provider reads a country.
        let random = line("gate.decodo.com", 9000, "alice");
        let asking = line("gate.decodo.com", 10001, "alice");
        let mut bench = Bench::new(vec![random, asking, sticky_account()], true);
        let ids: Vec<_> = bench.sources.iter().map(ProxySource::id).collect();
        bench.picker.worked(ids[0], sweden(), None);
        assert_eq!(bench.order("SE"), [ids[1], ids[2], ids[0]]);
        bench.picker.failed(ids[1], sweden());
        bench.picker.failed(ids[2], sweden());
        assert_eq!(bench.order("SE")[0], ids[0], "better than one that failed");
    }

    #[test]
    fn an_exit_in_another_country_goes_behind_until_it_is_right_again() {
        let mut bench = Bench::new(vec![proxy("SE"), proxy("SE")], true);
        let ids: Vec<_> = bench.sources.iter().map(ProxySource::id).collect();
        bench
            .picker
            .worked(ids[0], sweden(), Some(CountryVerdict::Disputed));
        assert_eq!(bench.order("SE"), [ids[1], ids[0]]);
        // A check that could not tell changes nothing.
        bench
            .picker
            .worked(ids[0], sweden(), Some(CountryVerdict::Unknown));
        assert_eq!(bench.order("SE"), [ids[1], ids[0]]);
        bench
            .picker
            .worked(ids[0], sweden(), Some(CountryVerdict::Match));
        assert_eq!(bench.order("SE"), [ids[0], ids[1]]);
    }

    /// The provider can keep the address of a port although the login asks for another country.
    #[test]
    fn a_switch_of_the_country_takes_a_fresh_port() {
        let line = |port| {
            ProxySource::Static(StaticProxy {
                id: SourceId::random(),
                scheme: Scheme::Http,
                host: "gate.decodo.com".into(),
                port,
                username: Some("alice".into()),
                country: Some(sweden()),
            })
        };
        let own = proxy("DE");
        let mut bench = Bench::new(vec![line(10001), line(10002), own], true);
        let ids: Vec<_> = bench.sources.iter().map(ProxySource::id).collect();
        assert_eq!(bench.order("DE")[0], ids[2], "the user set this one to it");
        bench.picker.worked(ids[0], sweden(), None);
        assert_eq!(bench.order("FR"), [ids[1], ids[0]]);
        assert_eq!(bench.order("SE")[0], ids[0]);
    }

    #[test]
    fn a_sticky_account_is_kept_with_its_session() {
        let mut bench = Bench::new(vec![sticky_account(), proxy("SE")], true);
        let (account, token) = bench.pick("SE").unwrap();
        assert_eq!(account, bench.sources[0].id());
        bench.picker.failed(account, sweden());
        assert_eq!(bench.pick_id(), None, "no other proxy takes over");
        bench.picker.new_attempt();
        let sources = bench.sources.clone();
        bench.picker.start(sweden(), &sources, &HashMap::new());
        assert_eq!(bench.pick("SE"), Some((account, token.clone())));

        let germany = "DE".parse().unwrap();
        bench.picker.start(germany, &sources, &HashMap::new());
        assert_ne!(
            bench.pick("DE").unwrap().1,
            token,
            "a new country, a new session"
        );
        bench.picker.end();
        assert_ne!(bench.pick("DE").unwrap().1, token);
    }

    #[test]
    fn without_failover_a_retry_stays_with_the_same_proxy() {
        let mut bench = Bench::new(vec![proxy("SE"), proxy("SE")], false);
        let first = bench.pick_id().unwrap();
        bench.picker.failed(first, sweden());
        assert_eq!(bench.pick_id(), None);
        bench.picker.new_attempt();
        assert_eq!(bench.pick_id(), Some(first));
        // The user presses connect again, and the healthy one gets its turn.
        let sources = bench.sources.clone();
        bench.picker.start(sweden(), &sources, &HashMap::new());
        bench.picker.new_attempt();
        assert_ne!(bench.pick_id(), Some(first));
    }

    #[test]
    fn enabling_failover_releases_a_failed_non_sticky_held_source() {
        let mut bench = Bench::new(vec![proxy("SE"), proxy("SE")], false);
        let first = bench.pick_id().unwrap();
        bench.picker.failed(first, sweden());
        // Enabling failover mid-connection must rotate to the second proxy instead of wedging.
        bench.failover = true;
        let second = bench.pick_id();
        assert!(second.is_some());
        assert_ne!(second, Some(first));
    }

    #[test]
    fn start_clears_override_session_when_source_no_longer_serves_country() {
        let mut bench = Bench::new(vec![proxy("SE")], true);
        let se = bench.sources[0].clone();
        bench.picker.change_session(
            se.clone(),
            sweden(),
            ekorre_core::IpSession {
                mode: SessionMode::Sticky,
                minutes: Some(10),
                limits: None,
            },
        );
        assert!(bench.picker.session(se.id()).is_some());
        // Reassign the source to Germany; starting SE must drop the stale override_session.
        let moved = ProxySource::Static(StaticProxy {
            id: se.id(),
            scheme: Scheme::Http,
            host: "192.0.2.1".into(),
            port: 8080,
            username: None,
            country: Some("DE".parse().unwrap()),
        });
        bench.picker.start(sweden(), &[moved], &HashMap::new());
        assert!(bench.picker.session(se.id()).is_none());
    }
}
