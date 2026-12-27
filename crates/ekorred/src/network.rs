//! The one task that changes the network. It carries out commands in the order in which the daemon
//! sent them, so the firewall, the routes and the tunnel never race.

use std::{
    collections::{HashMap, HashSet},
    net::IpAddr,
    sync::Arc,
    time::Duration,
};

use ekorre_core::{Credentials, Input, Mode, Secret, UpstreamFailure, UpstreamProxy};
use ekorre_net::{
    Access, Connector, Dialer, Engine, FirewallPolicy, LoopbackServer, PlatformError,
    PlatformNetwork, SessionUser,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::MissedTickBehavior,
};
use tracing::{info, warn};
use uuid::Uuid;

use crate::daemon::Message;

/// Between attempts to give a desktop its own proxy back. A person who has just logged in waits at
/// most this long, and while nobody is logged in an attempt costs one look at a folder.
const RESTORE_INTERVAL: Duration = Duration::from_secs(2);

pub enum Command {
    /// Answers with `FirewallReady`.
    Block {
        attempt: u64,
        mode: Mode,
    },
    /// Answers with `TunnelReady`. Does little when the tunnel is already open.
    OpenTunnel {
        attempt: u64,
        mode: Mode,
        allow_udp: bool,
        user: Option<SessionUser>,
    },
    /// Answers with `TornDown`.
    CloseTunnel,
    SignIn {
        mode: Mode,
    },
    Release,
    /// Pins the network's resolvers around an open tunnel while a proxy name is looked up.
    /// Only [`open_way`] sends it.
    BeginLookup {
        lookup: Uuid,
        done: oneshot::Sender<bool>,
    },
    /// Drops the pin from [`Command::BeginLookup`]. Only a dropped [`Lookup`] sends it.
    EndLookup {
        lookup: Uuid,
    },
    /// Lets the daemon reach a proxy, and no other program. Only [`open_way`] sends it.
    Admit {
        way: Uuid,
        upstreams: Vec<IpAddr>,
        /// Whether the daemon can reach the addresses now.
        done: oneshot::Sender<bool>,
    },
    /// Takes that back. Only a dropped [`Way`] sends it.
    Dismiss {
        way: Uuid,
    },
    AllowLan(bool),
    BootBlock(bool),
    /// The network changed, so the routes and resolvers may be out of date.
    Refresh,
    /// Tries a restore that failed again now. Someone is there, so the desktop may be as well.
    RestoreDesktop,
    /// Ends the task and leaves the firewall as it is. What comes later has no effect, such as the
    /// `Dismiss` of each [`Way`] that ends with the daemon.
    Stop,
}

/// The firewall and the routes let the daemon reach one proxy for as long as this exists.
///
/// Drop it after what uses the proxy. The daemon carries out commands in order, so one that must
/// come first, such as a block, has to be sent before this is dropped.
pub struct Way {
    id: Uuid,
    network: mpsc::UnboundedSender<Command>,
}

impl Drop for Way {
    fn drop(&mut self) {
        // Fails when the daemon has stopped.
        let _ = self.network.send(Command::Dismiss { way: self.id });
    }
}

/// Keeps the network's resolvers pinned around an open tunnel while a lookup is in flight.
struct Lookup {
    id: Uuid,
    network: mpsc::UnboundedSender<Command>,
}

impl Drop for Lookup {
    fn drop(&mut self) {
        // Fails when the daemon has stopped.
        let _ = self.network.send(Command::EndLookup { lookup: self.id });
    }
}

/// Looks up a proxy and waits until the firewall and the routes let the daemon reach it.
pub async fn open_way(
    connector: &Connector,
    network: &mpsc::UnboundedSender<Command>,
    upstream: &UpstreamProxy,
) -> Result<Way, UpstreamFailure> {
    let lookup = if Dialer::needs_lookup(&upstream.host) {
        let (done, is_ready) = oneshot::channel();
        let lookup = Lookup {
            id: Uuid::new_v4(),
            network: network.clone(),
        };
        let _ = network.send(Command::BeginLookup {
            lookup: lookup.id,
            done,
        });
        if !matches!(is_ready.await, Ok(true)) {
            return Err(UpstreamFailure::Unreachable);
        }
        Some(lookup)
    } else {
        None
    };
    let upstreams = connector.dialer().resolve(&upstream.host).await?;
    // Unpin the resolvers right after the lookup, so other programs can still reach those
    // addresses (such as 1.1.1.1 over HTTPS) through the tunnel.
    drop(lookup);
    let (done, is_open) = oneshot::channel();
    // From here on the way gets taken back, also when nobody waits for the answer any more.
    let way = Way {
        id: Uuid::new_v4(),
        network: network.clone(),
    };
    let _ = network.send(Command::Admit {
        way: way.id,
        upstreams,
        done,
    });
    match is_open.await {
        Ok(true) => Ok(way),
        _ => Err(UpstreamFailure::Unreachable),
    }
}

pub struct Network<P> {
    platform: Arc<P>,
    connector: Connector,
    /// The upstream of the tunnel. `None` until the exit check passed.
    route: watch::Receiver<Option<UpstreamProxy>>,
    daemon: mpsc::UnboundedSender<Message>,
    attempt: u64,
    posture: Posture,
    /// The addresses behind each [`Way`].
    ways: HashMap<Uuid, Vec<IpAddr>>,
    /// Active name lookups that need the network's resolvers pinned around an open tunnel.
    lookups: HashSet<Uuid>,
    allow_lan: bool,
    /// The last policy that the platform took. `None` when the daemon does not know what is loaded.
    applied: Option<FirewallPolicy>,
    open: Open,
    /// Whose desktop still has the proxy of an earlier connection. It leads to a closed port, so
    /// the restore goes on until it succeeds.
    unrestored: Option<SessionUser>,
}

#[derive(Clone, Copy, PartialEq)]
enum Posture {
    Open,
    Block,
    Tunnel { allow_udp: bool },
    SignIn,
}

/// What programs send their traffic to.
enum Open {
    Nothing,
    Tunnel {
        engine: Engine,
        _server: LoopbackServer,
    },
    SystemProxy {
        user: SessionUser,
        _server: LoopbackServer,
    },
}

impl<P: PlatformNetwork> Network<P> {
    /// `is_blocking` says whether the caller already loaded a block, and `unrestored` whose desktop
    /// it could not restore.
    pub fn new(
        platform: Arc<P>,
        connector: Connector,
        route: watch::Receiver<Option<UpstreamProxy>>,
        daemon: mpsc::UnboundedSender<Message>,
        allow_lan: bool,
        is_blocking: bool,
        unrestored: Option<SessionUser>,
    ) -> Self {
        Self {
            platform,
            connector,
            route,
            daemon,
            attempt: 0,
            posture: if is_blocking {
                Posture::Block
            } else {
                Posture::Open
            },
            ways: HashMap::new(),
            lookups: HashSet::new(),
            allow_lan,
            // Without a block from an earlier run there is nothing to clear, and system-proxy mode
            // must work on a machine that has no `nft`.
            applied: (!is_blocking).then_some(FirewallPolicy::Open),
            open: Open::Nothing,
            unrestored,
        }
    }

    /// Runs until [`Command::Stop`], or until every sender is gone.
    pub async fn run(mut self, mut commands: mpsc::UnboundedReceiver<Command>) {
        let mut restore = tokio::time::interval(RESTORE_INTERVAL);
        restore.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::Stop) | None => return,
                    Some(command) => self.carry_out(command).await,
                },
                () = tunnel_ended(&mut self.open) => {
                    self.close().await;
                    // Switch out of `FirewallPolicy::Tunnel` before reporting so no stale tunnel
                    // interface rule stays loaded.
                    self.assume(Posture::Block).await;
                    self.tunnel_failed("the tunnel device stopped".to_owned());
                }
                _ = restore.tick(), if self.unrestored.is_some() => self.restore_desktop().await,
            }
        }
    }

    async fn carry_out(&mut self, command: Command) {
        match command {
            Command::Block { attempt, mode } => {
                self.attempt = attempt;
                let is_ready = match mode {
                    // Block first. The desktop proxy of the other mode can wait.
                    Mode::Tunnel => {
                        let is_blocked = self.assume(Posture::Block).await;
                        if self.is_open(Mode::SystemProxy) {
                            self.close().await;
                        }
                        is_blocked
                    }
                    // This mode has no firewall, and the user chose it over the tunnel.
                    Mode::SystemProxy => {
                        if self.is_open(Mode::Tunnel) {
                            self.close().await;
                        }
                        self.assume(Posture::Open).await
                    }
                };
                if is_ready {
                    self.answer(Input::FirewallReady { attempt });
                }
            }
            Command::OpenTunnel {
                attempt,
                mode,
                allow_udp,
                user,
            } => {
                if attempt != self.attempt {
                    return;
                }
                let opened = match mode {
                    Mode::Tunnel => self.open_tunnel().await,
                    Mode::SystemProxy => self.open_system_proxy(user).await,
                };
                if let Err(detail) = opened {
                    self.close().await;
                    return self.tunnel_failed(detail);
                }
                if mode == Mode::SystemProxy || self.assume(Posture::Tunnel { allow_udp }).await {
                    self.answer(Input::TunnelReady { attempt });
                } else {
                    // Applying the tunnel firewall failed; tear down the newly opened TUN/DNS.
                    self.close().await;
                }
            }
            Command::CloseTunnel => {
                self.close().await;
                self.answer(Input::TornDown);
            }
            Command::SignIn { mode: Mode::Tunnel } => {
                self.assume(Posture::SignIn).await;
            }
            // Nothing blocks in this mode, so there is nothing to lift.
            Command::SignIn {
                mode: Mode::SystemProxy,
            } => {}
            Command::Release => {
                self.assume(Posture::Open).await;
            }
            Command::BeginLookup { lookup, done } => {
                self.lookups.insert(lookup);
                let _ = done.send(self.pin().await);
            }
            Command::EndLookup { lookup } => {
                if self.lookups.remove(&lookup) && self.lookups.is_empty() {
                    self.pin().await;
                }
            }
            Command::Admit {
                way,
                upstreams,
                done,
            } => {
                self.ways.insert(way, upstreams);
                let _ = done.send(self.reapply().await);
            }
            Command::Dismiss { way } => {
                if self.ways.remove(&way).is_some() {
                    self.reapply().await;
                }
            }
            Command::AllowLan(allowed) => {
                self.allow_lan = allowed;
                self.reapply().await;
            }
            Command::BootBlock(enabled) => {
                // macOS cannot do this, and the app says so.
                match self.platform.set_boot_block(enabled, self.allow_lan).await {
                    Err(PlatformError::Failed(detail)) => {
                        warn!(detail, "the block before the next start may be out of date");
                    }
                    Err(PlatformError::Unsupported) | Ok(()) => {}
                }
            }
            Command::Refresh => {
                self.reapply().await;
            }
            Command::RestoreDesktop => self.restore_desktop().await,
            // `run` ends before it.
            Command::Stop => {}
        }
    }

    /// `false` when the firewall did not change, and then the state machine knows.
    async fn assume(&mut self, posture: Posture) -> bool {
        self.posture = posture;
        self.load_firewall().await
    }

    /// Puts the current posture and upstreams in force. `false` when the daemon cannot reach the
    /// upstreams.
    async fn reapply(&mut self) -> bool {
        self.load_firewall().await && self.pin().await
    }

    async fn pin(&self) -> bool {
        match self.platform.pin_upstreams(&self.pinned_targets()).await {
            Ok(()) => true,
            // The firewall holds, so this is only a proxy that cannot be reached for now.
            Err(error) => {
                warn!(detail = %error, "the routes did not change");
                false
            }
        }
    }

    fn upstreams(&self) -> Vec<IpAddr> {
        let mut upstreams: Vec<IpAddr> = self.ways.values().flatten().copied().collect();
        upstreams.sort();
        upstreams.dedup();
        upstreams
    }

    /// Everything that needs a host route around the tunnel: every active proxy, plus the
    /// network's resolvers while a lookup is in flight.
    fn pinned_targets(&self) -> Vec<IpAddr> {
        let mut targets = self.upstreams();
        if !self.lookups.is_empty() {
            targets.extend(self.platform.system_resolvers());
            targets.sort();
            targets.dedup();
        }
        targets
    }

    async fn load_firewall(&mut self) -> bool {
        let (upstreams, lan) = (self.upstreams(), self.allow_lan);
        let tunnel = match &self.open {
            Open::Tunnel { engine, .. } => Some(engine.interface().to_owned()),
            _ => None,
        };
        let policy = match (self.posture, tunnel) {
            (Posture::Open, _) => FirewallPolicy::Open,
            (Posture::SignIn, _) => FirewallPolicy::SignIn,
            (Posture::Tunnel { allow_udp }, Some(interface)) => FirewallPolicy::Tunnel {
                interface,
                upstreams,
                lan,
                allow_udp,
            },
            // A tunnel that is gone lets nothing through. While one stays open during a block,
            // keep the daemon's own packets out of it so lookups never hit virtual DNS.
            (Posture::Block | Posture::Tunnel { .. }, tunnel) => FirewallPolicy::Block {
                upstreams,
                lan,
                tunnel,
            },
        };
        // Every other policy loads again, because the resolvers may be new or another program may
        // have cleared the rules.
        if policy == FirewallPolicy::Open && self.applied.as_ref() == Some(&policy) {
            return true;
        }
        match self.platform.apply_firewall(&policy).await {
            Ok(()) => {
                self.applied = Some(policy);
                true
            }
            Err(error) => {
                let detail = error.to_string();
                warn!(detail, "the firewall did not change");
                self.answer(Input::FirewallFailed { detail });
                false
            }
        }
    }

    fn is_open(&self, mode: Mode) -> bool {
        match self.open {
            Open::Nothing => false,
            Open::Tunnel { .. } => mode == Mode::Tunnel,
            Open::SystemProxy { .. } => mode == Mode::SystemProxy,
        }
    }

    async fn open_tunnel(&mut self) -> Result<(), String> {
        if self.is_open(Mode::Tunnel) {
            return Ok(());
        }
        let login = random_login().map_err(|error| error.to_string())?;
        let server = self.serve(Access::Login(login.clone())).await?;
        let device = self
            .platform
            .open_tunnel()
            .await
            .map_err(|error| error.to_string())?;
        let engine = Engine::start(device, server.addr(), &login);
        self.open = Open::Tunnel {
            engine,
            _server: server,
        };
        info!("the tunnel is open");
        Ok(())
    }

    async fn open_system_proxy(&mut self, user: Option<SessionUser>) -> Result<(), String> {
        if self.is_open(Mode::SystemProxy) {
            return Ok(());
        }
        let user = user.ok_or("no desktop user has connected to Ekorre yet")?;
        let server = self.serve(Access::Open).await?;
        let changed = self
            .platform
            .set_system_proxy(&user, Some(server.addr()))
            .await;
        // A change that worked put the old setting back first, and a late restore would undo it. One
        // that failed may have stopped halfway.
        self.unrestored = changed.is_err().then(|| user.clone());
        changed.map_err(|error| match error {
            PlatformError::Unsupported => {
                "this desktop has no proxy setting that Ekorre knows".to_owned()
            }
            PlatformError::Failed(detail) => detail,
        })?;
        self.open = Open::SystemProxy {
            user,
            _server: server,
        };
        info!("the desktop proxy is set");
        Ok(())
    }

    async fn serve(&self, access: Access) -> Result<LoopbackServer, String> {
        LoopbackServer::bind(access, self.route.clone(), self.connector.clone())
            .await
            .map_err(|error| format!("could not open a local port: {}", error.kind()))
    }

    /// Closes whatever is open. Leaves the firewall alone.
    async fn close(&mut self) {
        let closed = match std::mem::replace(&mut self.open, Open::Nothing) {
            Open::Nothing => Ok(()),
            Open::Tunnel { engine, .. } => {
                engine.stop().await;
                self.platform.close_tunnel().await
            }
            Open::SystemProxy { user, .. } => {
                let restored = self.platform.set_system_proxy(&user, None).await;
                self.unrestored = restored.is_err().then_some(user);
                restored
            }
        };
        if let Err(error) = closed {
            warn!(detail = %error, "could not restore the settings of the system");
        }
    }

    /// Does nothing unless an earlier restore failed. That one is in the log, and a line for each
    /// new attempt would say nothing more.
    async fn restore_desktop(&mut self) {
        if let Some(user) = &self.unrestored
            && self.platform.set_system_proxy(user, None).await.is_ok()
        {
            self.unrestored = None;
            info!("the desktop has its own proxy setting back");
        }
    }

    fn tunnel_failed(&self, detail: String) {
        warn!(detail, "the tunnel failed");
        self.answer(Input::TunnelFailed {
            attempt: self.attempt,
            detail,
        });
    }

    fn answer(&self, input: Input) {
        // Fails when the daemon is stopping.
        let _ = self.daemon.send(Message::Input(input));
    }
}

/// Pending for ever unless a tunnel is open.
async fn tunnel_ended(open: &mut Open) {
    match open {
        Open::Tunnel { engine, .. } => engine.ended().await,
        _ => std::future::pending().await,
    }
}

/// A login for one local port: 128 random bits as the password.
pub fn random_login() -> Result<Credentials, getrandom::Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)?;
    let password: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(Credentials {
        username: "ekorre".to_owned(),
        password: Secret::new(password),
    })
}
