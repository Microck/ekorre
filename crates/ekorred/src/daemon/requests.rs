//! What clients ask for: the answer to each request, and the leases and probes that some of them
//! start.

use std::time::SystemTime;

use ekorre_core::{
    CheckUrl, CountryCode, Input, ProbeReport, ProxySource, SessionToken, Settings, SourceId,
    TunnelState, UnixMillis, UpstreamProxy,
    ipc::{Event, IpcError, Outcome, Request, Response},
    provider_presets,
};
use ekorre_net::{ProbeRequest, Road, SessionUser};
use tokio::sync::{oneshot, watch};
use tracing::warn;
use uuid::Uuid;

use super::{Daemon, Message, Update};
use crate::{
    leases::{Choice, OpenLease},
    network::{Command, open_way},
    store::{Store, failed, invalid, no_proxy, no_source, not_found, unreadable},
    updates,
};

type Reply = Result<Response, IpcError>;

/// What a probe looks at.
struct Subject {
    asked: Option<CountryCode>,
    expected: Option<CountryCode>,
    upstream: UpstreamProxy,
    exit_check: CheckUrl,
}

impl Daemon {
    pub(super) fn on_request(
        &mut self,
        connection: Uuid,
        user: SessionUser,
        request: Request,
        reply: oneshot::Sender<Outcome>,
    ) {
        let answer = match request {
            Request::Hello { .. } | Request::Subscribe => Err(invalid(
                "This request belongs at the start of a connection.",
            )),
            // These take time, and their tasks answer.
            Request::OpenLease { country } => return self.open_lease(connection, country, reply),
            Request::Probe { source, country } => return self.probe(source, country, reply),
            Request::CheckForUpdate => return self.check_for_update(reply),
            Request::PrepareUpdate => return self.prepare_update(reply),
            Request::CloseLease { lease } => self.close_lease(connection, lease),
            Request::InstallUpdate { version } => self.install_update(&version, user),
            Request::GetStatus => Ok(Response::Status {
                status: self.status(),
            }),
            Request::Connect { country } => self.connect(country, user),
            Request::ChangeSession {
                source,
                country,
                mode,
                minutes,
            } => self.change_session(source, country, mode, minutes),
            Request::Disconnect => Ok(self.disconnect()),
            Request::SignInToNetwork { minutes } => self.sign_in(minutes),
            Request::ListCountries => self.store().map(|store| Response::Countries {
                countries: store.countries(),
            }),
            Request::ListSources => self.store().map(|store| Response::Sources {
                sources: store.views(),
            }),
            Request::ListTemplates => Ok(Response::Templates {
                templates: provider_presets(),
            }),
            Request::Import {
                text,
                default_scheme,
                country,
                dry_run,
            } => self
                .change_inventory(|store| store.import(&text, default_scheme, country, dry_run))
                .map(|rows| Response::ImportReport { rows }),
            Request::AddAccount { account } => self
                .change_inventory(|store| store.add_account(account))
                .map(|source| Response::SourceAdded { source }),
            Request::RemoveSource { source } => self
                .change_inventory(|store| store.remove(source))
                .map(|()| self.source_changed(source)),
            Request::SetCountry { source, country } => self
                .change_inventory(|store| store.set_country(source, country))
                .map(|()| self.source_changed(source)),
            Request::GetUsage => Ok(Response::Usage {
                usage: self.connector.meter().usage(),
            }),
            Request::GetSettings => self.store().map(|store| Response::Settings {
                settings: store.settings().clone(),
            }),
            Request::SetSettings { settings } => self.set_settings(settings),
            Request::ExportConfig { include_secrets } => self
                .store()
                .and_then(|store| store.export(include_secrets))
                .map(|document| Response::Config { document }),
            Request::ImportConfig { document } => self
                .change_inventory(|store| store.replace(document))
                .map(|()| self.everything_changed()),
        };
        // Fails when the client is gone.
        let _ = reply.send(answer.map_or_else(Outcome::Error, Outcome::Ok));
    }

    fn connect(&mut self, country: CountryCode, user: SessionUser) -> Reply {
        let store = self.store.as_ref().map_err(unreadable)?;
        let candidates = self
            .picker
            .in_order(country, store.sources(), store.probes());
        if candidates.is_empty() {
            return Err(no_proxy(country));
        }
        self.picker.start(country, store.sources(), store.probes());
        self.user = Some(user);
        self.remember_connection(Some(country));
        if matches!(self.machine.state(), TunnelState::Disconnected { .. }) {
            self.connector.meter().start_session();
        }
        self.step(Input::Connect { country });
        Ok(Response::Done)
    }

    fn change_session(
        &mut self,
        source: SourceId,
        country: CountryCode,
        mode: ekorre_core::SessionMode,
        minutes: Option<u16>,
    ) -> Reply {
        if !matches!(self.machine.state(),TunnelState::Connected{source:id,country:place,..} if (*id,*place)==(source,country))
        {
            return Err(invalid("The connection changed. Open IP mode again."));
        }
        let known = self.store()?.source(source).ok_or_else(no_source)?;
        let mut options = self
            .status()
            .session
            .ok_or_else(|| invalid("This proxy has no session controls."))?;
        let selected = known
            .with_session(country, mode, minutes)
            .ok_or_else(|| invalid("Choose a supported IP mode and duration."))?;
        options.mode = mode;
        options.minutes = minutes;
        self.picker.change_session(selected, country, options);
        self.step(Input::Connect { country });
        Ok(Response::Done)
    }

    fn disconnect(&mut self) -> Response {
        self.picker.end();
        self.remember_connection(None);
        if self.store.is_ok() {
            self.step(Input::Disconnect);
        } else {
            // The state goes on saying what is wrong. Only the block of an earlier run ends, because
            // the user has no other way back to the internet.
            self.send(Command::Release);
        }
        Response::Done
    }

    fn sign_in(&mut self, minutes: u8) -> Reply {
        if !(1..=10).contains(&minutes) {
            return Err(invalid("Choose between 1 and 10 minutes."));
        }
        self.store()?;
        let now = UnixMillis::from(SystemTime::now());
        let until = UnixMillis(now.0 + u64::from(minutes) * 60_000);
        self.step(Input::SignIn { until });
        match self.machine.state() {
            TunnelState::Disconnected {
                resume: Some(resume),
                ..
            } if resume.at == until => Ok(Response::Done),
            _ => Err(invalid(
                "Signing in to a network is possible only while Ekorre blocks the connection.",
            )),
        }
    }

    fn set_settings(&mut self, settings: Settings) -> Reply {
        let store = self.store_mut()?;
        let old_mode = store.settings().mode;
        store.set_settings(settings)?;
        let has_new_mode = store.settings().mode != old_mode;
        self.settings_changed();
        if has_new_mode {
            self.reconnect();
        }
        Ok(Response::Done)
    }

    fn settings_changed(&mut self) {
        let Ok(store) = &self.store else { return };
        let settings = store.settings().clone();
        self.connector.meter().set_cap(settings.monthly_cap_bytes);
        self.send(Command::AllowLan(settings.allow_lan));
        self.set_boot_block(&settings);
        self.publish(Event::SettingsChanged { settings });
        self.step(Input::SettingsChanged);
    }

    /// After a new configuration nothing may go on as it was.
    fn everything_changed(&mut self) -> Response {
        self.picker.end();
        self.close_leases(|_| true);
        self.settings_changed();
        self.reconnect();
        Response::Done
    }

    /// Nothing may go on through a proxy that is gone or now stands for another country.
    fn source_changed(&mut self, source: SourceId) -> Response {
        let known = self.store.as_ref().ok().and_then(|store| {
            let probe = store.probes().get(&source).cloned();
            Some((store.source(source)?.clone(), probe))
        });
        let is_over = |used: SourceId, country| {
            let serves = known
                .as_ref()
                .is_some_and(|(source, probe)| source.serves(country, probe.as_ref()));
            used == source && !serves
        };
        self.close_leases(|lease| is_over(lease.choice.source, lease.choice.country));
        let is_tunnel_over = match &self.current {
            Some(current) => is_over(current.source, current.country),
            // The attempt may have chosen this proxy already, so it starts over.
            None => matches!(self.machine.state(), TunnelState::Connecting { .. }),
        };
        if is_tunnel_over {
            self.reconnect();
        }
        Response::Done
    }

    /// Starts over with the same country, if the user is connected or wants to be.
    fn reconnect(&mut self) {
        if let (Ok(store), Some(country)) = (&self.store, self.machine.state().country()) {
            self.picker.start(country, store.sources(), store.probes());
            self.step(Input::Connect { country });
        }
    }

    // Leases and probes.

    fn open_lease(&self, connection: Uuid, country: CountryCode, reply: oneshot::Sender<Outcome>) {
        let choice = match self.choose(connection, country) {
            Ok(choice) => choice,
            Err(error) => return drop(reply.send(Outcome::Error(error))),
        };
        let (connector, network) = (self.connector.clone(), self.channels.network.clone());
        let messages = self.channels.messages.clone();
        tokio::spawn(async move {
            match OpenLease::open(choice, connector, &network).await {
                Ok(lease) => {
                    let lease = Box::new(lease);
                    let _ = messages.send(Message::LeaseReady { lease, reply });
                }
                Err(error) => drop(reply.send(Outcome::Error(error))),
            }
        });
    }

    fn choose(&self, connection: Uuid, country: CountryCode) -> Result<Choice, IpcError> {
        let store = self.store()?;
        let candidates = self
            .picker
            .in_order(country, store.sources(), store.probes());
        let source = candidates.first().ok_or_else(|| no_proxy(country))?;
        let token = SessionToken::random();
        Ok(Choice {
            connection,
            country,
            source: source.id(),
            upstream: store.resolve(source, country, &token)?,
            token,
        })
    }

    pub(super) fn on_lease_ready(&mut self, lease: OpenLease, reply: oneshot::Sender<Outcome>) {
        if !self.is_up_to_date(&lease.choice) {
            // `close_leases` could not find it yet. No client knows its port, so this one can still
            // get what the new configuration has for the country.
            if !reply.is_closed() {
                self.open_lease(lease.choice.connection, lease.choice.country, reply);
            }
            return;
        }
        let response = Response::Lease {
            lease: lease.lease.clone(),
        };
        // Fails when the client left in the meantime, and then the lease ends here.
        if reply.send(Outcome::Ok(response)).is_ok() {
            self.leases.add(lease);
        }
    }

    /// Whether the configuration still leads from the country of a lease to its proxy. A source
    /// keeps its ID when its country, its address or its password changes.
    fn is_up_to_date(&self, choice: &Choice) -> bool {
        let Ok(store) = &self.store else {
            return false;
        };
        let country = choice.country;
        store.serves(choice.source, country)
            && store.source(choice.source).is_some_and(|source| {
                store
                    .resolve(source, country, &choice.token)
                    .is_ok_and(|upstream| upstream == choice.upstream)
            })
    }

    fn close_lease(&mut self, connection: Uuid, id: Uuid) -> Reply {
        let lease = self.leases.get(id);
        if lease.is_none_or(|lease| lease.choice.connection != connection) {
            return Err(not_found("This lease does not exist."));
        }
        self.close_leases(|lease| lease.lease.id == id);
        Ok(Response::Done)
    }

    pub(super) fn close_leases(&mut self, ends: impl Fn(&OpenLease) -> bool) {
        for lease in self.leases.end(ends) {
            // The owner cannot tell a closed port from a proxy that does not answer.
            self.publish(Event::LeaseEnded { lease });
        }
    }

    fn probe(
        &self,
        source: SourceId,
        country: Option<CountryCode>,
        reply: oneshot::Sender<Outcome>,
    ) {
        let subject = match self.examine(source, country) {
            Ok(subject) => subject,
            Err(error) => return drop(reply.send(Outcome::Error(error))),
        };
        let (connector, network) = (self.connector.clone(), self.channels.network.clone());
        let (countries, messages) = (self.countries.clone(), self.channels.messages.clone());
        tokio::spawn(async move {
            // An address that does not resolve shows up in the report as well.
            let way = open_way(&connector, &network, &subject.upstream).await;
            let request = ProbeRequest {
                source,
                asked: subject.asked,
                expected: subject.expected,
                exit_check: &subject.exit_check,
                countries: countries.as_deref(),
            };
            let report = connector.probe(&subject.upstream, request).await;
            drop(way);
            let _ = messages.send(Message::Probed { report, reply });
        });
    }

    fn check_for_update(&self, reply: oneshot::Sender<Outcome>) {
        let connector = self.connector.clone();
        let latest = on_the_road(self.road.subscribe(), async move |road| {
            connector.latest_release(&road).await.map_err(|error| {
                warn!(%error, "the check for an update failed");
                updates::no_answer(&road)
            })
        });
        tokio::spawn(async move {
            let _ = reply.send(match latest.await {
                Ok(version) => Outcome::Ok(Response::LatestRelease { version }),
                Err(error) => Outcome::Error(error),
            });
        });
    }

    fn prepare_update(&mut self, reply: oneshot::Sender<Outcome>) {
        let refuse =
            |reply: oneshot::Sender<Outcome>, error| drop(reply.send(Outcome::Error(error)));
        let Some(installer) = self.updates.installer else {
            return refuse(
                reply,
                invalid(
                    "This copy of Ekorre cannot update itself. Update it the way you installed it.",
                ),
            );
        };
        if matches!(self.update, Update::Busy) {
            return refuse(reply, invalid("An update is already on its way."));
        }
        self.update = Update::Busy;
        let (connector, key) = (self.connector.clone(), self.updates.key.clone());
        let folder = self.state_dir.path().to_owned();
        let downloaded = on_the_road(self.road.subscribe(), async move |road| {
            updates::download(&connector, &road, &key, installer, &folder).await
        });
        let messages = self.channels.messages.clone();
        tokio::spawn(async move {
            // A change of the connection ends the download, but not what comes after it.
            let result = match downloaded.await {
                Ok(package) => updates::unpack(installer, package).await,
                Err(error) => Err(error),
            };
            let _ = messages.send(Message::UpdatePrepared { result, reply });
        });
    }

    fn install_update(&mut self, version: &str, user: SessionUser) -> Reply {
        let Some(installer) = self.updates.installer else {
            return Err(invalid("This copy of Ekorre cannot update itself."));
        };
        let ready = match std::mem::replace(&mut self.update, Update::Busy) {
            // Another client may have prepared another release since.
            Update::Ready(ready) if ready.version == version => ready,
            other => {
                self.update = other;
                return Err(invalid("No update is ready."));
            }
        };
        let folder = self.state_dir.path().to_owned();
        let messages = self.channels.messages.clone();
        tokio::spawn(async move {
            let reason = updates::install(installer, ready, user, folder).await;
            let _ = messages.send(Message::UpdateFailed { reason });
        });
        Ok(Response::Done)
    }

    fn examine(&self, source: SourceId, country: Option<CountryCode>) -> Result<Subject, IpcError> {
        let store = self.store()?;
        let known = store.source(source).ok_or_else(no_source)?;
        let any = || "SE".parse().expect("Sweden is a country");
        let (asked, expected) = match known {
            ProxySource::Static(proxy) if proxy.asks_for_country() => {
                // The login names one in any case, so the report must say which.
                let asked = country.or(proxy.own_country()).unwrap_or_else(any);
                (Some(asked), Some(asked))
            }
            ProxySource::Static(proxy) => (None, proxy.country),
            ProxySource::Account(account) => {
                let asked = country.or(account.spec.countries.first().copied());
                (asked, asked)
            }
        };
        // Any other static proxy has the same address for every country.
        let country = expected.unwrap_or_else(any);
        Ok(Subject {
            asked,
            expected,
            upstream: store.resolve(known, country, &SessionToken::random())?,
            exit_check: store.exit_check(),
        })
    }

    /// A probe can find a proxy in another country than before, unless the user set one.
    pub(super) fn on_probed(&mut self, report: &ProbeReport) {
        let Ok(store) = &mut self.store else { return };
        // Someone may have removed it in the meantime.
        if store.source(report.source).is_none() {
            return;
        }
        let before = store.countries_of(report.source);
        store.record_probe(report.clone());
        let now = store.countries_of(report.source);
        self.publish(Event::InventoryChanged);
        // One that did not see the exit says nothing against the country. The service of the check
        // may be down, and that must not end what works.
        if now != before && !now.is_empty() {
            self.source_changed(report.source);
        }
    }

    // Helpers.

    fn store(&self) -> Result<&Store, IpcError> {
        self.store.as_ref().map_err(unreadable)
    }

    fn store_mut(&mut self) -> Result<&mut Store, IpcError> {
        self.store.as_mut().map_err(|reason| unreadable(reason))
    }

    /// Lets `change` work on the proxies, and tells the clients when they are not the same after it.
    fn change_inventory<T>(
        &mut self,
        change: impl FnOnce(&mut Store) -> Result<T, IpcError>,
    ) -> Result<T, IpcError> {
        let store = self.store_mut()?;
        let before = store.sources().to_vec();
        let answer = change(store)?;
        if store.sources() != before {
            self.publish(Event::InventoryChanged);
        }
        Ok(answer)
    }

    fn remember_connection(&self, country: Option<CountryCode>) {
        if let Err(error) = self.state_dir.save_connection(country) {
            warn!(kind = %error.kind(), "could not save the chosen country");
        }
    }
}

/// Goes where the traffic of other programs goes: through the proxy while connected, and directly
/// while Ekorre is idle. When that changes, what `ask` does ends with its connections.
async fn on_the_road<T, F: Future<Output = Result<T, IpcError>>>(
    mut watched: watch::Receiver<Option<Road>>,
    ask: impl FnOnce(Road) -> F,
) -> Result<T, IpcError> {
    let Some(road) = watched.borrow_and_update().clone() else {
        return Err(invalid(
            "Ekorre is blocking your traffic, so it cannot reach GitHub now.",
        ));
    };
    tokio::select! {
        _ = watched.changed() => Err(failed("The connection changed. Try again.")),
        answer = ask(road) => answer,
    }
}
