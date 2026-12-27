//! The one task that owns the state machine, the store and the leases. Everything else sends it
//! messages, so nothing here needs a lock.

use std::{
    collections::HashSet,
    future::pending,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use ekorre_core::{
    CountryCode, Effect, ErrorReason, ExitObservation, GeoDb, Input, Machine, Mode, ProbeReport,
    Settings, SourceId, TunnelState, UnixMillis, UpstreamFailure, UpstreamProxy, Usage,
    ipc::{Event, IpcError, Outcome, Request, Response, Status},
};
use ekorre_net::{Connector, PlatformError, PlatformEvent, Report, Road, Scope, SessionUser};
use tokio::{
    sync::{
        broadcast::{self, error::RecvError},
        mpsc, oneshot, watch,
    },
    task::AbortHandle,
    time::MissedTickBehavior,
};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::{
    leases::{Choice, Leases, OpenLease},
    network::{Command, Way, open_way},
    picker::Picker,
    state_dir::StateDir,
    store::Store,
    updates::{Ready, Updates},
};

mod requests;

/// Clients get usage at most this often, and a due retry waits at most this long.
const TICK: Duration = Duration::from_secs(1);
/// The most usage that a power cut can lose.
const USAGE_SAVE_INTERVAL: Duration = Duration::from_secs(30);
/// After the exit check got no answer.
const EXIT_CHECK_INTERVAL: Duration = Duration::from_secs(60);

#[expect(
    clippy::large_enum_variant,
    reason = "messages are handled one at a time"
)]
pub enum Message {
    Request {
        connection: Uuid,
        user: SessionUser,
        request: Request,
        reply: oneshot::Sender<Outcome>,
    },
    /// A client got through `hello`.
    ClientConnected,
    /// Ends the leases of this connection.
    ConnectionClosed {
        connection: Uuid,
    },
    Input(Input),
    Prepared {
        attempt: u64,
        current: Current,
    },
    /// The proxy failed before the tunnel could use it.
    Unprepared {
        attempt: u64,
        source: SourceId,
        country: CountryCode,
        failure: UpstreamFailure,
    },
    ExitChecked {
        attempt: u64,
        result: Result<Option<ExitObservation>, UpstreamFailure>,
    },
    LeaseReady {
        lease: Box<OpenLease>,
        reply: oneshot::Sender<Outcome>,
    },
    Probed {
        report: ProbeReport,
        reply: oneshot::Sender<Outcome>,
    },
    UpdatePrepared {
        result: Result<Ready, IpcError>,
        reply: oneshot::Sender<Outcome>,
    },
    /// The installer ended, and the daemon still runs.
    UpdateFailed {
        reason: String,
    },
}

/// The proxy of the tunnel, from the moment when the daemon can reach it.
pub struct Current {
    source: SourceId,
    country: CountryCode,
    upstream: UpstreamProxy,
    allow_udp: bool,
    _way: Way,
}

/// How the daemon talks to the other tasks.
pub struct Channels {
    pub network: mpsc::UnboundedSender<Command>,
    /// The upstream of the tunnel. `None` until the exit check passed.
    pub route: watch::Sender<Option<UpstreamProxy>>,
    /// To the daemon itself.
    pub messages: mpsc::UnboundedSender<Message>,
    /// To every client that listens.
    pub events: broadcast::Sender<Event>,
}

/// One at a time, because each uses the same file.
enum Update {
    None,
    /// The download or the installer runs.
    Busy,
    Ready(Ready),
}

pub struct Daemon {
    machine: Machine,
    /// The reason when the files cannot be read. The machine then stays in that error, because
    /// there is nothing to connect with, and every request that needs the store gets it as answer.
    store: Result<Store, ErrorReason>,
    state_dir: StateDir,
    countries: Option<Arc<GeoDb>>,
    picker: Picker,
    connector: Connector,
    channels: Channels,
    /// How the daemon may reach GitHub. `None` while Ekorre blocks traffic, so that an update can
    /// neither show the user's own address nor get around the block.
    road: watch::Sender<Option<Road>>,
    updates: Updates,
    update: Update,
    current: Option<Current>,
    /// The lookup or the exit check of the current attempt.
    task: Option<AbortHandle>,
    exit_check_due: Option<Instant>,
    /// Told to clients in this connection.
    refused_ports: HashSet<u16>,
    leases: Leases,
    /// Who connected last. System-proxy mode changes this person's desktop.
    user: Option<SessionUser>,
    reported_usage: Usage,
    saved_usage: (Usage, Instant),
}

impl Daemon {
    pub fn new(
        store: Result<Store, ErrorReason>,
        state_dir: StateDir,
        user: Option<SessionUser>,
        connector: Connector,
        countries: Option<Arc<GeoDb>>,
        channels: Channels,
        updates: Updates,
    ) -> Self {
        let usage = connector.meter().usage();
        let machine = match &store {
            Ok(store) => Machine::new(store.settings()),
            Err(reason) => Machine::failed(reason.clone()),
        };
        Self {
            road: watch::Sender::new(road(machine.state(), None)),
            machine,
            updates,
            update: Update::None,
            store,
            state_dir,
            countries,
            picker: Picker::default(),
            connector,
            channels,
            current: None,
            task: None,
            exit_check_due: None,
            refused_ports: HashSet::new(),
            leases: Leases::default(),
            user,
            reported_usage: usage,
            saved_usage: (usage, Instant::now()),
        }
    }

    /// `was_loaded` says whether rules of an earlier run were there, and `blocked` whether the block
    /// that replaced them holds.
    pub fn begin(&mut self, was_loaded: bool, blocked: Result<(), PlatformError>) {
        match (&self.store, blocked) {
            (Err(reason), _) => error!(%reason, "Ekorre cannot connect until this is repaired"),
            (Ok(_), Err(error)) => self.step(Input::FirewallFailed {
                detail: error.to_string(),
            }),
            (Ok(_), Ok(())) => self.pick_up(was_loaded),
        }
    }

    /// Goes on where the last run stopped, or connects as the settings ask.
    fn pick_up(&mut self, was_loaded: bool) {
        let Ok(store) = &self.store else { return };
        let interrupted = self.state_dir.connection().filter(|_| was_loaded);
        let country = interrupted.or(store.settings().auto_connect);
        self.set_boot_block(store.settings());
        match country {
            Some(country) => {
                self.picker.start(country, store.sources(), store.probes());
                self.step(Input::Connect { country });
            }
            // Nothing asks for the old rules any more.
            None if *self.machine.state()
                == TunnelState::Disconnected {
                    blocking: false,
                    resume: None,
                } =>
            {
                self.send(Command::Release);
            }
            None => {}
        }
    }

    pub async fn serve(
        mut self,
        mut inbox: mpsc::UnboundedReceiver<Message>,
        mut platform_events: broadcast::Receiver<PlatformEvent>,
        stop: impl Future<Output = ()>,
    ) {
        let mut reports = self.connector.reports();
        let mut capped = self.connector.meter().capped();
        let mut stop = std::pin::pin!(stop);
        // One timer for the whole run. A new one in each round would never finish while clients keep
        // the daemon busy, and a retry would never come.
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = &mut stop => break,
                // Never closes, because `self` holds a sender.
                Some(message) = inbox.recv() => self.receive(message),
                event = next(&mut platform_events) => self.on_platform_event(event),
                report = next(&mut reports) => self.on_report(&report),
                Ok(()) = capped.changed() => {
                    let is_capped = *capped.borrow_and_update();
                    self.save_usage();
                    self.step(if is_capped { Input::CapReached } else { Input::CapCleared });
                }
                _ = tick.tick(), if self.needs_tick() => self.on_tick(),
            }
        }
        self.save_usage();
        // The firewall stays as it is. If the user was connected, traffic stays blocked until the
        // daemon runs again. This comes before `self` goes, which takes every way to a proxy back.
        self.send(Command::Stop);
        info!("stopped");
    }

    fn receive(&mut self, message: Message) {
        match message {
            Message::Request {
                connection,
                user,
                request,
                reply,
            } => self.on_request(connection, user, request, reply),
            Message::ClientConnected => self.send(Command::RestoreDesktop),
            Message::ConnectionClosed { connection } => {
                self.close_leases(|lease| lease.choice.connection == connection);
            }
            Message::Input(input) => self.step(input),
            Message::Prepared { attempt, current } => {
                if attempt == self.machine.attempt() {
                    let source = current.source;
                    self.current = Some(current);
                    self.step(Input::GatewayReady { attempt, source });
                }
            }
            Message::Unprepared {
                attempt,
                source,
                country,
                failure,
            } => {
                if attempt == self.machine.attempt() {
                    warn!(source = source.short(), %failure, "a proxy failed");
                    self.picker.failed(source, country);
                    self.step(Input::UpstreamFailed { attempt, failure });
                }
            }
            Message::ExitChecked { attempt, result } => self.on_exit_checked(attempt, result),
            Message::LeaseReady { lease, reply } => self.on_lease_ready(*lease, reply),
            Message::Probed { report, reply } => {
                self.on_probed(&report);
                let _ = reply.send(Outcome::Ok(Response::ProbeReport { report }));
            }
            Message::UpdatePrepared { result, reply } => {
                let (update, answer) = match result {
                    Ok(ready) => {
                        let answer = Outcome::Ok(Response::UpdateReady {
                            version: ready.version.clone(),
                            app: ready.app.clone(),
                        });
                        (Update::Ready(ready), answer)
                    }
                    Err(error) => (Update::None, Outcome::Error(error)),
                };
                self.update = update;
                let _ = reply.send(answer);
            }
            Message::UpdateFailed { reason } => {
                self.update = Update::None;
                self.publish(Event::UpdateFailed { reason });
            }
        }
    }

    // The state machine.

    fn status(&self) -> Status {
        let mut status = Status::new(self.machine.state().clone());
        if let TunnelState::Connected {
            source, country, ..
        } = status.state
        {
            status.session = self
                .picker
                .session(source)
                .map(|(_, options)| options)
                .or_else(|| {
                    self.store
                        .as_ref()
                        .ok()?
                        .source(source)?
                        .session_account(country)
                        .map(|(_, options)| options)
                });
        }
        status
    }

    fn step(&mut self, input: Input) {
        let Ok(store) = &self.store else { return };
        let mode = store.settings().mode;
        let before = self.machine.state().clone();
        let now = SystemTime::now().into();
        let effects = self.machine.step(input, store.settings(), now);
        let state = self.machine.state();
        if *state != before {
            // Before any effect, so that no program gets through on the way to another state.
            let upstream = match (state, &self.current) {
                (TunnelState::Connected { .. }, Some(current)) => Some(current.upstream.clone()),
                _ => None,
            };
            replace(&self.road, road(state, upstream.as_ref()));
            replace(&self.channels.route, upstream);
            self.publish(Event::StatusChanged {
                status: self.status(),
            });
        }
        for effect in effects {
            self.perform(effect, mode);
        }
    }

    fn perform(&mut self, effect: Effect, mode: Mode) {
        match effect {
            Effect::ApplyBlock => {
                self.send(Command::Block {
                    attempt: self.machine.attempt(),
                    mode,
                });
                // After the block, which must not wait until the way to the old proxy is gone.
                self.forget_connection();
                self.picker.new_attempt();
                self.refused_ports.clear();
            }
            Effect::PrepareUpstream { attempt, country } => self.prepare(attempt, country, mode),
            Effect::OpenTunnel { attempt, mode } => {
                let allow_udp = self
                    .current
                    .as_ref()
                    .is_some_and(|current| current.allow_udp);
                self.send(Command::OpenTunnel {
                    attempt,
                    mode,
                    allow_udp,
                    user: self.user.clone(),
                });
            }
            Effect::CheckExit { attempt } => self.check_exit(attempt),
            Effect::CloseTunnel => {
                self.send(Command::CloseTunnel);
                // After the tunnel, whose connections still use the way to the proxy.
                self.forget_connection();
            }
            Effect::ApplySignIn => self.send(Command::SignIn { mode }),
            Effect::ReleaseFirewall => self.send(Command::Release),
        }
    }

    fn forget_connection(&mut self) {
        self.current = None;
        self.exit_check_due = None;
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }

    /// Chooses a proxy, looks up its address and asks for a way to it.
    fn prepare(&mut self, attempt: u64, country: CountryCode, mode: Mode) {
        self.forget_connection();
        let Ok(store) = &self.store else { return };
        let failover = store.settings().failover;
        let Some((source, token)) =
            self.picker
                .pick(country, store.sources(), store.probes(), failover)
        else {
            return self.queue(Message::Input(Input::NoProxyLeft { attempt }));
        };
        let source = self
            .picker
            .session(source.id())
            .map_or(source, |(selected, _)| selected);
        let upstream = store.resolve(source, country, &token);
        let source = source.id();
        let unprepared = move |failure| Message::Unprepared {
            attempt,
            source,
            country,
            failure,
        };
        let upstream = match upstream {
            Ok(upstream) => upstream,
            Err(error) => {
                return self.queue(unprepared(UpstreamFailure::Protocol {
                    detail: error.message,
                }));
            }
        };
        info!(source = source.short(), "trying a proxy");
        let (connector, network) = (self.connector.clone(), self.channels.network.clone());
        let messages = self.channels.messages.clone();
        self.spawn(async move {
            let prepared = async {
                let way = open_way(&connector, &network, &upstream).await?;
                // System proxy mode carries HTTP/CONNECT only and never uses a SOCKS5 UDP relay.
                if mode == Mode::SystemProxy {
                    return Ok((way, false));
                }
                // The firewall lets UDP into the tunnel only when it can leave it.
                match connector.associate_udp(&upstream).await {
                    Ok(_) => Ok((way, true)),
                    Err(error) if error.scope == Scope::Target => Ok((way, false)),
                    Err(error) => Err(error.failure),
                }
            };
            let message = match prepared.await {
                Ok((way, allow_udp)) => Message::Prepared {
                    attempt,
                    current: Current {
                        source,
                        country,
                        upstream,
                        allow_udp,
                        _way: way,
                    },
                },
                Err(failure) => unprepared(failure),
            };
            let _ = messages.send(message);
        });
    }

    fn check_exit(&mut self, attempt: u64) {
        let (Ok(store), Some(current)) = (&self.store, &self.current) else {
            return;
        };
        let (via, country) = (current.upstream.clone(), current.country);
        let (connector, countries) = (self.connector.clone(), self.countries.clone());
        let url = store.exit_check();
        let messages = self.channels.messages.clone();
        self.spawn(async move {
            let result = connector
                .observe_exit(&via, &url, Some(country), countries.as_deref())
                .await;
            let _ = messages.send(Message::ExitChecked { attempt, result });
        });
    }

    fn on_exit_checked(
        &mut self,
        attempt: u64,
        result: Result<Option<ExitObservation>, UpstreamFailure>,
    ) {
        if attempt != self.machine.attempt() {
            return;
        }
        match result {
            Ok(exit) => {
                if let Some(current) = &self.current {
                    let verdict = exit.as_ref().map(|exit| exit.verdict);
                    self.picker.worked(current.source, current.country, verdict);
                }
                self.exit_check_due = exit.is_none().then(|| Instant::now() + EXIT_CHECK_INTERVAL);
                self.step(Input::ExitChecked { attempt, exit });
            }
            Err(failure) => self.upstream_failed(failure),
        }
    }

    /// The proxy of the tunnel failed, not one destination behind it.
    fn upstream_failed(&mut self, failure: UpstreamFailure) {
        if let Some(current) = &self.current {
            warn!(source = current.source.short(), %failure, "a proxy failed");
            // The cap covers every proxy, so this one is not to blame.
            if failure != UpstreamFailure::DataCapReached {
                self.picker.failed(current.source, current.country);
            }
        }
        let attempt = self.machine.attempt();
        self.step(Input::UpstreamFailed { attempt, failure });
    }

    fn on_report(&mut self, report: &Report) {
        let is_tunnel = self
            .current
            .as_ref()
            .is_some_and(|current| current.upstream == report.via);
        match (&report.error.failure, report.error.scope) {
            (UpstreamFailure::PortRefused { port }, _) => {
                if self.refused_ports.insert(*port) {
                    self.publish(Event::PortRefused { port: *port });
                }
            }
            // During an attempt the exit check reports for itself.
            (failure, Scope::Proxy)
                if is_tunnel && matches!(self.machine.state(), TunnelState::Connected { .. }) =>
            {
                self.upstream_failed(failure.clone());
            }
            // The next lease for this country gets another proxy, if there is one.
            (_, Scope::Proxy) => {
                for lease in self.leases.through(&report.via) {
                    let Choice {
                        source, country, ..
                    } = lease.choice;
                    self.picker.failed(source, country);
                }
            }
            _ => {}
        }
    }

    fn on_platform_event(&mut self, event: PlatformEvent) {
        let input = match event {
            PlatformEvent::VpnConflict(name) => return self.publish(Event::VpnConflict { name }),
            PlatformEvent::Offline => Input::Offline,
            PlatformEvent::Woke | PlatformEvent::RouteChanged | PlatformEvent::Online => {
                Input::Recheck
            }
        };
        info!(?event, "the network changed");
        // Leases need fresh routes too, in every state.
        self.send(Command::Refresh);
        self.step(input);
    }

    /// Whether time alone can change something.
    fn needs_tick(&self) -> bool {
        self.connector.meter().usage() != self.saved_usage.0
            || self.exit_check_due.is_some()
            || !self.leases.is_empty()
            || matches!(
                self.machine.state(),
                TunnelState::Connected { .. }
                    | TunnelState::Blocked { .. }
                    | TunnelState::Disconnected {
                        resume: Some(_),
                        ..
                    }
            )
    }

    fn on_tick(&mut self) {
        let meter = self.connector.meter();
        // A new month lifts the cap.
        meter.refresh();
        let usage = meter.usage();
        if usage != self.reported_usage {
            self.reported_usage = usage;
            self.publish(Event::UsageChanged { usage });
        }
        if usage != self.saved_usage.0 && self.saved_usage.1.elapsed() >= USAGE_SAVE_INTERVAL {
            self.save_usage();
        }
        if self.exit_check_due.is_some_and(|due| Instant::now() >= due) {
            self.exit_check_due = None;
            self.check_exit(self.machine.attempt());
        }
        // By the wall clock, because timers stand still while the machine sleeps.
        let now = UnixMillis::from(SystemTime::now());
        match self.machine.state() {
            TunnelState::Blocked {
                retry_at: Some(at), ..
            } if now >= *at => self.step(Input::Recheck),
            TunnelState::Disconnected {
                resume: Some(resume),
                ..
            } if now >= resume.at => self.step(Input::SignInExpired),
            _ => {}
        }
    }

    fn save_usage(&mut self) {
        let meter = self.connector.meter();
        self.saved_usage = (meter.usage(), Instant::now());
        if let Err(error) = self.state_dir.save_usage(&meter.monthly()) {
            warn!(kind = %error.kind(), "could not save the usage");
        }
    }

    fn set_boot_block(&self, settings: &Settings) {
        let wants_block = settings.block_when_disconnected || settings.auto_connect.is_some();
        self.send(Command::BootBlock(
            settings.can_block_while_idle() && wants_block,
        ));
    }

    // Helpers.

    /// Replaces the task of the current attempt.
    fn spawn(&mut self, task: impl Future<Output = ()> + Send + 'static) {
        let task = tokio::spawn(task).abort_handle();
        if let Some(old) = self.task.replace(task) {
            old.abort();
        }
    }

    /// For what follows from an effect at once. `step` is still working on the effects.
    fn queue(&self, message: Message) {
        let _ = self.channels.messages.send(message);
    }

    fn send(&self, command: Command) {
        // Fails only when the network task panicked. The firewall then stays as it was.
        if self.channels.network.send(command).is_err() {
            error!("the network task is gone");
        }
    }

    fn publish(&self, event: Event) {
        // Fails when no client listens.
        let _ = self.channels.events.send(event);
    }
}

/// The way to GitHub in a state. `upstream` is there only when it carries the traffic.
fn road(state: &TunnelState, upstream: Option<&UpstreamProxy>) -> Option<Road> {
    match upstream {
        Some(upstream) => Some(Road::Proxy(upstream.clone())),
        None => state.is_idle().then_some(Road::Direct),
    }
}

/// Tells those who watch only when the value is another one.
fn replace<T: PartialEq>(watched: &watch::Sender<T>, new: T) {
    watched.send_if_modified(|value| {
        let changed = *value != new;
        *value = new;
        changed
    });
}

/// The next message that is still there. Pending for ever when no sender is left.
async fn next<T: Clone>(receiver: &mut broadcast::Receiver<T>) -> T {
    loop {
        match receiver.recv().await {
            Ok(message) => return message,
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return pending().await,
        }
    }
}
