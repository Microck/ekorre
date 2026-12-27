//! The connection state machine. It performs nothing itself: the daemon carries out the effects in
//! order and reports back with an [`Input`].

use serde::{Deserialize, Serialize};

use crate::{
    config::{Mode, Settings},
    country::CountryCode,
    observe::{CountryVerdict, ExitObservation, UpstreamFailure},
    value::{SourceId, UnixMillis},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum TunnelState {
    /// `resume` is set during "Sign in to Wi-Fi": traffic is direct until the time given.
    Disconnected {
        blocking: bool,
        resume: Option<Resume>,
    },
    Connecting {
        country: CountryCode,
        mode: Mode,
        stage: ConnectStage,
    },
    Connected {
        country: CountryCode,
        mode: Mode,
        source: SourceId,
        exit: Option<ExitObservation>,
        since: UnixMillis,
    },
    Disconnecting,
    /// Traffic is held. In tunnel mode nothing leaves the device. The daemon sends
    /// [`Input::Recheck`] at `retry_at`.
    Blocked {
        country: CountryCode,
        mode: Mode,
        reason: BlockReason,
        retry_at: Option<UnixMillis>,
    },
    /// Ekorre cannot promise protection, and the user must act.
    Error {
        reason: ErrorReason,
    },
}

impl TunnelState {
    /// The country that Ekorre connects to, uses or holds traffic for. `None` while the user signs
    /// in to a network: `resume` names a country then, but traffic is direct.
    pub fn country(&self) -> Option<CountryCode> {
        match self {
            Self::Connecting { country, .. }
            | Self::Connected { country, .. }
            | Self::Blocked { country, .. } => Some(*country),
            Self::Disconnected { .. } | Self::Disconnecting | Self::Error { .. } => None,
        }
    }

    /// Whether Ekorre stays out of the way: programs connect as if it were not there.
    pub fn is_idle(&self) -> bool {
        matches!(
            self,
            Self::Disconnected {
                blocking: false,
                resume: None
            }
        )
    }

    /// The country that websites see, when the exit check found another one than
    /// [`Self::country`]. `None` also while nothing is known.
    pub fn disputed_country(&self) -> Option<CountryCode> {
        match self {
            Self::Connected {
                exit: Some(exit), ..
            } if exit.verdict == CountryVerdict::Disputed => exit.country,
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    pub country: CountryCode,
    pub at: UnixMillis,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectStage {
    Blocking,
    ResolvingGateway,
    StartingTunnel,
    CheckingExit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BlockReason {
    #[error("{failure}")]
    UpstreamFailed { failure: UpstreamFailure },
    #[error("no proxy is set up for this country")]
    NoProxyForCountry,
    #[error("the tunnel stopped: {detail}")]
    TunnelFailed { detail: String },
    #[error("the monthly data cap is reached")]
    DataCapReached,
    #[error("there is no network")]
    Offline,
}

impl BlockReason {
    /// Whether waiting can help. A rejected login, a missing proxy and a reached cap need the user,
    /// and the daemon hears when the network returns.
    fn retries(&self) -> bool {
        match self {
            Self::UpstreamFailed { failure } => *failure != UpstreamFailure::AuthRejected,
            Self::TunnelFailed { .. } => true,
            Self::NoProxyForCountry | Self::DataCapReached | Self::Offline => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ErrorReason {
    #[error("the firewall could not be changed: {detail}")]
    FirewallFailed { detail: String },
    #[error("the configuration cannot be read: {detail}")]
    ConfigUnreadable { detail: String },
    #[error("the password store cannot be opened: {detail}")]
    SecretStoreFailed { detail: String },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Protection {
    FullDevice,
    ProxyAwareAppsOnly,
    Blocking,
    None,
}

/// `attempt` rises with every `ApplyBlock`. `step` ignores a result from an older attempt.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Connect {
        country: CountryCode,
    },
    Disconnect,
    SignIn {
        until: UnixMillis,
    },
    SignInExpired,
    /// `ApplyBlock` succeeded. Report `Machine::attempt` as it was when `step` returned the effect.
    FirewallReady {
        attempt: u64,
    },
    GatewayReady {
        attempt: u64,
        source: SourceId,
    },
    TunnelReady {
        attempt: u64,
    },
    /// `None` when the proxy works but the exit-check service does not answer.
    ExitChecked {
        attempt: u64,
        exit: Option<ExitObservation>,
    },
    UpstreamFailed {
        attempt: u64,
        failure: UpstreamFailure,
    },
    TunnelFailed {
        attempt: u64,
        detail: String,
    },
    FirewallFailed {
        detail: String,
    },
    NoProxyLeft {
        attempt: u64,
    },
    TornDown,
    CapReached,
    CapCleared,
    Offline,
    /// The network returned, a route changed, the machine woke, or a retry is due.
    Recheck,
    /// `block_when_disconnected` or `mode` may have changed.
    SettingsChanged,
}

impl Input {
    fn attempt(&self) -> Option<u64> {
        match self {
            Self::FirewallReady { attempt }
            | Self::GatewayReady { attempt, .. }
            | Self::TunnelReady { attempt }
            | Self::ExitChecked { attempt, .. }
            | Self::UpstreamFailed { attempt, .. }
            | Self::TunnelFailed { attempt, .. }
            | Self::NoProxyLeft { attempt } => Some(*attempt),
            _ => None,
        }
    }
}

/// The daemon performs effects in order and reports back with an `Input`.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    ApplyBlock,
    /// Choose a source, resolve its gateway and pin the route. Skips sources that already failed
    /// in this attempt when failover allows another one.
    PrepareUpstream {
        attempt: u64,
        country: CountryCode,
    },
    OpenTunnel {
        attempt: u64,
        mode: Mode,
    },
    CheckExit {
        attempt: u64,
    },
    CloseTunnel,
    /// Lets sign-in traffic out. The daemon sends `SignInExpired` at the time in `resume`.
    ApplySignIn,
    ReleaseFirewall,
}

const RETRY_SECONDS: [u64; 5] = [2, 5, 15, 30, 60];

#[derive(Debug)]
pub struct Machine {
    state: TunnelState,
    attempt: u64,
    /// The source in use since `GatewayReady`.
    source: Option<SourceId>,
    /// In this attempt.
    last_failure: Option<UpstreamFailure>,
    /// Since the user last chose a country or a connection last worked. Picks the next delay.
    retries: usize,
    /// A startup error that stays fatal even after the user lifts an active firewall block.
    fatal: Option<ErrorReason>,
    /// An idle `ApplyBlock` has been emitted and not yet confirmed or superseded.
    pending_block: bool,
}

impl Machine {
    /// The daemon applies the block that `settings` ask for before it calls this.
    pub fn new(settings: &Settings) -> Self {
        Self::with_state(
            TunnelState::Disconnected {
                blocking: blocks_while_idle(settings),
                resume: None,
            },
            None,
        )
    }

    /// For a daemon that cannot read its configuration or open its secret store.
    pub fn failed(reason: ErrorReason) -> Self {
        let fatal = matches!(
            reason,
            ErrorReason::ConfigUnreadable { .. } | ErrorReason::SecretStoreFailed { .. }
        )
        .then(|| reason.clone());
        Self::with_state(TunnelState::Error { reason }, fatal)
    }

    fn with_state(state: TunnelState, fatal: Option<ErrorReason>) -> Self {
        Self {
            state,
            attempt: 0,
            source: None,
            last_failure: None,
            retries: 0,
            fatal,
            pending_block: false,
        }
    }

    pub fn state(&self) -> &TunnelState {
        &self.state
    }

    /// The attempt to report with `FirewallReady`. The other effects carry theirs.
    pub fn attempt(&self) -> u64 {
        self.attempt
    }

    /// Changes the state and returns what to do about it. A pair of state and input that is not
    /// listed in section 4.5 changes nothing.
    pub fn step(&mut self, input: Input, settings: &Settings, now: UnixMillis) -> Vec<Effect> {
        use TunnelState::{Blocked, Connected, Connecting, Disconnected, Disconnecting, Error};

        if input
            .attempt()
            .is_some_and(|attempt| attempt != self.attempt)
        {
            return Vec::new();
        }
        let attempt = self.attempt;
        match (input, self.state.clone()) {
            (Input::FirewallFailed { .. }, _) if self.fatal.is_some() => {
                self.pending_block = false;
                Vec::new()
            }
            (Input::FirewallFailed { detail }, _) => {
                self.pending_block = false;
                self.state = Error {
                    reason: ErrorReason::FirewallFailed { detail },
                };
                Vec::new()
            }

            (Input::Connect { .. }, _) if self.fatal.is_some() => Vec::new(),
            (Input::Connect { country }, _) => {
                self.retries = 0;
                self.begin(country, settings)
            }
            (
                Input::SignInExpired,
                Disconnected {
                    resume: Some(Resume { country, .. }),
                    ..
                },
            )
            | (Input::Recheck, Connected { country, .. })
            | (
                Input::Recheck,
                Blocked {
                    country,
                    reason:
                        BlockReason::UpstreamFailed { .. }
                        | BlockReason::NoProxyForCountry
                        | BlockReason::TunnelFailed { .. }
                        | BlockReason::Offline,
                    ..
                },
            )
            | (
                Input::CapCleared,
                Blocked {
                    country,
                    reason: BlockReason::DataCapReached,
                    ..
                },
            ) => self.begin(country, settings),

            (
                Input::FirewallReady { .. },
                Connecting {
                    country,
                    mode,
                    stage: ConnectStage::Blocking,
                },
            ) => {
                self.state = Connecting {
                    country,
                    mode,
                    stage: ConnectStage::ResolvingGateway,
                };
                vec![Effect::PrepareUpstream { attempt, country }]
            }
            (
                Input::GatewayReady { source, .. },
                Connecting {
                    country,
                    mode,
                    stage: ConnectStage::ResolvingGateway,
                },
            ) => {
                self.source = Some(source);
                self.state = Connecting {
                    country,
                    mode,
                    stage: ConnectStage::StartingTunnel,
                };
                vec![Effect::OpenTunnel { attempt, mode }]
            }
            (
                Input::TunnelReady { .. },
                Connecting {
                    country,
                    mode,
                    stage: ConnectStage::StartingTunnel,
                },
            ) => {
                self.state = Connecting {
                    country,
                    mode,
                    stage: ConnectStage::CheckingExit,
                };
                vec![Effect::CheckExit { attempt }]
            }
            (
                Input::ExitChecked { exit, .. },
                Connecting {
                    country,
                    mode,
                    stage: ConnectStage::CheckingExit,
                },
            ) => {
                let source = self.source.expect("GatewayReady comes before CheckingExit");
                self.retries = 0;
                self.state = Connected {
                    country,
                    mode,
                    source,
                    exit,
                    since: now,
                };
                Vec::new()
            }
            // The daemon repeats a check that got no answer.
            (
                Input::ExitChecked {
                    exit: Some(exit), ..
                },
                Connected {
                    country,
                    mode,
                    source,
                    since,
                    ..
                },
            ) => {
                self.state = Connected {
                    country,
                    mode,
                    source,
                    exit: Some(exit),
                    since,
                };
                Vec::new()
            }

            // The cap covers all sources, so failover cannot help.
            (
                Input::CapReached
                | Input::UpstreamFailed {
                    failure: UpstreamFailure::DataCapReached,
                    ..
                },
                Connecting { country, mode, .. } | Connected { country, mode, .. },
            )
            | (Input::CapReached, Blocked { country, mode, .. }) => {
                self.block(country, mode, BlockReason::DataCapReached, now);
                Vec::new()
            }
            (
                Input::UpstreamFailed { failure, .. },
                Connecting { country, mode, .. } | Connected { country, mode, .. },
            ) => {
                if settings.failover {
                    // The daemon answers `NoProxyLeft` when nothing else may be tried, as with a
                    // sticky account.
                    self.source = None;
                    self.last_failure = Some(failure);
                    self.state = Connecting {
                        country,
                        mode,
                        stage: ConnectStage::ResolvingGateway,
                    };
                    vec![Effect::PrepareUpstream { attempt, country }]
                } else {
                    self.block(country, mode, BlockReason::UpstreamFailed { failure }, now);
                    Vec::new()
                }
            }
            (Input::NoProxyLeft { .. }, Connecting { country, mode, .. }) => {
                let reason = match self.last_failure.take() {
                    Some(failure) => BlockReason::UpstreamFailed { failure },
                    None => BlockReason::NoProxyForCountry,
                };
                self.block(country, mode, reason, now);
                Vec::new()
            }
            (
                Input::TunnelFailed { detail, .. },
                Connecting { country, mode, .. } | Connected { country, mode, .. },
            ) => {
                self.block(country, mode, BlockReason::TunnelFailed { detail }, now);
                Vec::new()
            }
            (
                Input::Offline,
                Connecting { country, mode, .. }
                | Connected { country, mode, .. }
                | Blocked { country, mode, .. },
            ) => {
                self.block(country, mode, BlockReason::Offline, now);
                Vec::new()
            }

            (Input::Disconnect, Disconnected { resume: None, .. }) => Vec::new(),
            (Input::Disconnect, _) => {
                self.state = Disconnecting;
                vec![Effect::CloseTunnel]
            }
            (Input::TornDown, Disconnecting) => self.settle(settings),
            (
                Input::SettingsChanged,
                Disconnected {
                    blocking,
                    resume: None,
                },
            ) if (blocking || self.pending_block) != blocks_while_idle(settings) => {
                self.settle(settings)
            }
            (Input::FirewallReady { .. }, Disconnected { resume: None, .. })
                if blocks_while_idle(settings) =>
            {
                self.pending_block = false;
                self.state = Disconnected {
                    blocking: true,
                    resume: None,
                };
                Vec::new()
            }

            (
                Input::SignIn { until },
                Connecting {
                    country,
                    mode: Mode::Tunnel,
                    ..
                },
            )
            | (
                Input::SignIn { until },
                Blocked {
                    country,
                    mode: Mode::Tunnel,
                    reason:
                        BlockReason::UpstreamFailed { .. }
                        | BlockReason::NoProxyForCountry
                        | BlockReason::TunnelFailed { .. }
                        | BlockReason::Offline,
                    ..
                },
            ) => {
                self.pending_block = false;
                let resume = Some(Resume { country, at: until });
                self.state = Disconnected {
                    blocking: false,
                    resume,
                };
                vec![Effect::CloseTunnel, Effect::ApplySignIn]
            }

            _ => Vec::new(),
        }
    }

    /// Starts a new attempt, block first.
    fn begin(&mut self, country: CountryCode, settings: &Settings) -> Vec<Effect> {
        self.attempt += 1;
        self.source = None;
        self.last_failure = None;
        self.pending_block = false;
        self.state = TunnelState::Connecting {
            country,
            mode: settings.mode,
            stage: ConnectStage::Blocking,
        };
        vec![Effect::ApplyBlock]
    }

    /// Goes idle with the firewall that the settings ask for. The firewall may still hold the
    /// sign-in policy here, so the block is applied again, and `blocking` stays false until
    /// `FirewallReady` confirms it.
    fn settle(&mut self, settings: &Settings) -> Vec<Effect> {
        self.attempt += 1;
        if let Some(reason) = self.fatal.clone() {
            self.pending_block = false;
            self.state = TunnelState::Error { reason };
            return vec![Effect::ReleaseFirewall];
        }
        self.state = TunnelState::Disconnected {
            blocking: false,
            resume: None,
        };
        if blocks_while_idle(settings) {
            self.pending_block = true;
            vec![Effect::ApplyBlock]
        } else {
            self.pending_block = false;
            vec![Effect::ReleaseFirewall]
        }
    }

    /// Needs no effect: the block of this attempt is still in place, and `retry_at` is in the state.
    fn block(&mut self, country: CountryCode, mode: Mode, reason: BlockReason, now: UnixMillis) {
        let retry_at = reason.retries().then(|| {
            let seconds = RETRY_SECONDS[self.retries.min(RETRY_SECONDS.len() - 1)];
            self.retries += 1;
            UnixMillis(now.0.saturating_add(seconds * 1000))
        });
        self.state = TunnelState::Blocked {
            country,
            mode,
            reason,
            retry_at,
        };
    }
}

fn blocks_while_idle(settings: &Settings) -> bool {
    settings.block_when_disconnected && settings.can_block_while_idle()
}

/// What clients may promise the user. Claims less when the state alone cannot prove more.
pub fn protection(state: &TunnelState) -> Protection {
    match state {
        TunnelState::Connected {
            mode: Mode::Tunnel, ..
        } => Protection::FullDevice,
        TunnelState::Connected {
            mode: Mode::SystemProxy,
            ..
        } => Protection::ProxyAwareAppsOnly,
        TunnelState::Connecting {
            mode: Mode::Tunnel,
            stage:
                ConnectStage::ResolvingGateway
                | ConnectStage::StartingTunnel
                | ConnectStage::CheckingExit,
            ..
        }
        | TunnelState::Blocked {
            mode: Mode::Tunnel, ..
        }
        | TunnelState::Disconnected { blocking: true, .. } => Protection::Blocking,
        TunnelState::Connecting { .. }
        | TunnelState::Blocked { .. }
        | TunnelState::Disconnected { .. }
        | TunnelState::Disconnecting
        | TunnelState::Error { .. } => Protection::None,
    }
}
