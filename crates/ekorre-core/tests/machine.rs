//! Section 4.5 of the contract: every row of the transition table, and what clients may claim.

use ekorre_core::{
    BlockReason, ConnectStage, CountryCode, CountryVerdict, Effect, ErrorReason, ExitObservation,
    Input, Machine, Mode, Protection, Resume, Settings, SourceId, TunnelState, UnixMillis,
    UpstreamFailure, protection,
};

const NOW: UnixMillis = UnixMillis(1_798_118_830_000);

fn country(code: &str) -> CountryCode {
    code.parse().unwrap()
}

fn source() -> SourceId {
    SourceId("6f0c9a52-3c1e-4a4e-9a53-0d2a5f1c7b10".parse().unwrap())
}

fn exit() -> Option<ExitObservation> {
    Some(ExitObservation {
        ip: "198.51.100.24".parse().unwrap(),
        country: Some(country("SE")),
        verdict: CountryVerdict::Match,
        observed_at: NOW,
    })
}

/// A machine with its settings. Each `send` returns the effects.
struct Daemon {
    machine: Machine,
    settings: Settings,
}

impl Daemon {
    fn new(settings: Settings) -> Self {
        Self {
            machine: Machine::new(&settings),
            settings,
        }
    }

    fn send(&mut self, input: Input) -> Vec<Effect> {
        self.machine.step(input, &self.settings, NOW)
    }

    fn state(&self) -> &TunnelState {
        self.machine.state()
    }

    fn attempt(&self) -> u64 {
        self.machine.attempt()
    }

    /// Sends the inputs of a connection that works, up to and including `stage`.
    fn connect_to(&mut self, stage: ConnectStage) {
        self.send(Input::Connect {
            country: country("SE"),
        });
        self.advance_to(stage);
    }

    /// Inputs for stages that are already behind change nothing, so this works from any stage.
    fn advance_to(&mut self, stage: ConnectStage) {
        let attempt = self.attempt();
        for input in [
            Input::FirewallReady { attempt },
            Input::GatewayReady {
                attempt,
                source: source(),
            },
            Input::TunnelReady { attempt },
        ] {
            if self.stage() != Some(stage) {
                self.send(input);
            }
        }
        assert_eq!(self.stage(), Some(stage));
    }

    fn connected() -> Self {
        let mut daemon = Self::new(Settings::default());
        daemon.connect_to(ConnectStage::CheckingExit);
        daemon.send(Input::ExitChecked {
            attempt: daemon.attempt(),
            exit: exit(),
        });
        assert!(matches!(daemon.state(), TunnelState::Connected { .. }));
        daemon
    }

    fn blocked(reason: Input) -> Self {
        let mut daemon = Self::connected();
        daemon.send(reason);
        assert!(matches!(daemon.state(), TunnelState::Blocked { .. }));
        daemon
    }

    /// Direct traffic for "Sign in to Wi-Fi".
    fn signing_in(settings: Settings) -> Self {
        let mut daemon = Self::new(settings);
        daemon.connect_to(ConnectStage::ResolvingGateway);
        daemon.send(Input::SignIn {
            until: UnixMillis(NOW.0 + 300_000),
        });
        daemon
    }

    fn stage(&self) -> Option<ConnectStage> {
        match self.state() {
            TunnelState::Connecting { stage, .. } => Some(*stage),
            _ => None,
        }
    }

    fn fail(&mut self, failure: UpstreamFailure) -> Vec<Effect> {
        self.send(Input::UpstreamFailed {
            attempt: self.attempt(),
            failure,
        })
    }

    /// Asserts that a new attempt has begun.
    #[track_caller]
    fn assert_begins(&mut self, input: Input) {
        let before = self.attempt();
        assert_eq!(self.send(input), [Effect::ApplyBlock]);
        assert_eq!(self.stage(), Some(ConnectStage::Blocking));
        assert!(self.attempt() > before);
    }

    #[track_caller]
    fn assert_ignores(&mut self, input: Input) {
        let before = self.state().clone();
        assert_eq!(self.send(input.clone()), [], "{input:?} in {before:?}");
        assert_eq!(self.state(), &before, "{input:?}");
    }
}

fn blocked(reason: BlockReason, retry_after_seconds: Option<u64>) -> TunnelState {
    TunnelState::Blocked {
        country: country("SE"),
        mode: Mode::Tunnel,
        reason,
        retry_at: retry_after_seconds.map(|seconds| UnixMillis(NOW.0 + seconds * 1000)),
    }
}

fn idle(blocking: bool) -> TunnelState {
    TunnelState::Disconnected {
        blocking,
        resume: None,
    }
}

fn no_failover() -> Settings {
    Settings {
        failover: false,
        ..Settings::default()
    }
}

fn block_when_disconnected() -> Settings {
    Settings {
        block_when_disconnected: true,
        ..Settings::default()
    }
}

#[test]
fn a_connection_blocks_first_and_checks_the_exit_last() {
    let mut daemon = Daemon::new(Settings::default());
    assert_eq!(daemon.state(), &idle(false));
    daemon.assert_begins(Input::Connect {
        country: country("SE"),
    });
    let attempt = daemon.attempt();

    let effects = daemon.send(Input::FirewallReady { attempt });
    assert_eq!(
        effects,
        [Effect::PrepareUpstream {
            attempt,
            country: country("SE")
        }]
    );
    assert_eq!(daemon.stage(), Some(ConnectStage::ResolvingGateway));

    let effects = daemon.send(Input::GatewayReady {
        attempt,
        source: source(),
    });
    assert_eq!(
        effects,
        [Effect::OpenTunnel {
            attempt,
            mode: Mode::Tunnel
        }]
    );
    assert_eq!(daemon.stage(), Some(ConnectStage::StartingTunnel));

    let effects = daemon.send(Input::TunnelReady { attempt });
    assert_eq!(effects, [Effect::CheckExit { attempt }]);
    assert_eq!(daemon.stage(), Some(ConnectStage::CheckingExit));

    assert_eq!(
        daemon.send(Input::ExitChecked {
            attempt,
            exit: exit()
        }),
        []
    );
    assert_eq!(
        daemon.state(),
        &TunnelState::Connected {
            country: country("SE"),
            mode: Mode::Tunnel,
            source: source(),
            exit: exit(),
            since: NOW,
        }
    );
}

#[test]
fn a_late_exit_check_fills_in_the_exit_and_a_failed_one_does_not_clear_it() {
    let mut daemon = Daemon::new(Settings::default());
    daemon.connect_to(ConnectStage::CheckingExit);
    let attempt = daemon.attempt();
    daemon.send(Input::ExitChecked {
        attempt,
        exit: None,
    });
    assert!(matches!(
        daemon.state(),
        TunnelState::Connected { exit: None, .. }
    ));

    assert_eq!(
        daemon.send(Input::ExitChecked {
            attempt,
            exit: exit()
        }),
        []
    );
    assert!(matches!(
        daemon.state(),
        TunnelState::Connected {
            exit: Some(_),
            since: NOW,
            ..
        }
    ));
    daemon.assert_ignores(Input::ExitChecked {
        attempt,
        exit: None,
    });
}

#[test]
fn results_of_an_older_attempt_are_ignored() {
    let mut daemon = Daemon::new(Settings::default());
    daemon.connect_to(ConnectStage::ResolvingGateway);
    let old = daemon.attempt();
    daemon.send(Input::Connect {
        country: country("DE"),
    });
    let failure = UpstreamFailure::Timeout;
    for input in [
        Input::FirewallReady { attempt: old },
        Input::UpstreamFailed {
            attempt: old,
            failure,
        },
        Input::TunnelFailed {
            attempt: old,
            detail: "device closed".into(),
        },
        Input::NoProxyLeft { attempt: old },
    ] {
        daemon.assert_ignores(input);
    }
    daemon.advance_to(ConnectStage::ResolvingGateway);
    daemon.assert_ignores(Input::GatewayReady {
        attempt: old,
        source: source(),
    });
    daemon.advance_to(ConnectStage::StartingTunnel);
    daemon.assert_ignores(Input::TunnelReady { attempt: old });
    daemon.advance_to(ConnectStage::CheckingExit);
    daemon.assert_ignores(Input::ExitChecked {
        attempt: old,
        exit: exit(),
    });
}

#[test]
fn failover_tries_another_source_in_the_same_attempt() {
    for mut daemon in [Daemon::connected(), {
        let mut daemon = Daemon::new(Settings::default());
        daemon.connect_to(ConnectStage::CheckingExit);
        daemon
    }] {
        let attempt = daemon.attempt();
        let effects = daemon.fail(UpstreamFailure::Unreachable);
        assert_eq!(
            effects,
            [Effect::PrepareUpstream {
                attempt,
                country: country("SE")
            }]
        );
        assert_eq!(daemon.stage(), Some(ConnectStage::ResolvingGateway));
        assert_eq!(daemon.attempt(), attempt);
    }
}

#[test]
fn a_failure_without_failover_blocks_and_retries() {
    let mut daemon = Daemon::new(no_failover());
    daemon.connect_to(ConnectStage::CheckingExit);
    assert_eq!(daemon.fail(UpstreamFailure::Timeout), []);
    let failure = UpstreamFailure::Timeout;
    assert_eq!(
        daemon.state(),
        &blocked(BlockReason::UpstreamFailed { failure }, Some(2))
    );
}

#[test]
fn running_out_of_sources_reports_the_last_failure() {
    let mut daemon = Daemon::connected();
    daemon.fail(UpstreamFailure::Timeout);
    daemon.fail(UpstreamFailure::Unreachable);
    let effects = daemon.send(Input::NoProxyLeft {
        attempt: daemon.attempt(),
    });
    assert_eq!(effects, []);
    let failure = UpstreamFailure::Unreachable;
    assert_eq!(
        daemon.state(),
        &blocked(BlockReason::UpstreamFailed { failure }, Some(2))
    );
}

#[test]
fn a_country_without_any_source_blocks_without_a_retry() {
    let mut daemon = Daemon::connected();
    // A failure in an earlier attempt must not be blamed for this one.
    daemon.fail(UpstreamFailure::Timeout);
    daemon.connect_to(ConnectStage::ResolvingGateway);
    assert_eq!(
        daemon.send(Input::NoProxyLeft {
            attempt: daemon.attempt()
        }),
        []
    );
    assert_eq!(
        daemon.state(),
        &blocked(BlockReason::NoProxyForCountry, None)
    );
}

#[test]
fn a_rejected_login_does_not_retry_by_itself() {
    let mut daemon = Daemon::new(no_failover());
    daemon.connect_to(ConnectStage::CheckingExit);
    assert_eq!(daemon.fail(UpstreamFailure::AuthRejected), []);
    let failure = UpstreamFailure::AuthRejected;
    assert_eq!(
        daemon.state(),
        &blocked(BlockReason::UpstreamFailed { failure }, None)
    );
}

#[test]
fn a_dead_engine_blocks_while_connecting_and_while_connected() {
    for mut daemon in [Daemon::connected(), {
        let mut daemon = Daemon::new(Settings::default());
        daemon.connect_to(ConnectStage::StartingTunnel);
        daemon
    }] {
        let detail = "device closed".to_owned();
        let effects = daemon.send(Input::TunnelFailed {
            attempt: daemon.attempt(),
            detail: detail.clone(),
        });
        assert_eq!(effects, []);
        assert_eq!(
            daemon.state(),
            &blocked(BlockReason::TunnelFailed { detail }, Some(2))
        );
    }
}

#[test]
fn retries_slow_down_and_start_over_after_a_success_or_a_new_choice() {
    #[track_caller]
    fn assert_retries_after(daemon: &mut Daemon, seconds: u64) {
        let failure = UpstreamFailure::Timeout;
        daemon.fail(failure.clone());
        let reason = BlockReason::UpstreamFailed { failure };
        assert_eq!(daemon.state(), &blocked(reason, Some(seconds)));
    }
    let mut daemon = Daemon::new(no_failover());
    daemon.connect_to(ConnectStage::ResolvingGateway);
    for seconds in [2, 5, 15, 30, 60, 60] {
        assert_retries_after(&mut daemon, seconds);
        daemon.assert_begins(Input::Recheck);
        daemon.advance_to(ConnectStage::ResolvingGateway);
    }
    daemon.advance_to(ConnectStage::CheckingExit);
    daemon.send(Input::ExitChecked {
        attempt: daemon.attempt(),
        exit: None,
    });
    assert_retries_after(&mut daemon, 2);

    daemon.connect_to(ConnectStage::ResolvingGateway);
    assert_retries_after(&mut daemon, 2);
}

#[test]
fn a_recheck_blocks_and_connects_again() {
    Daemon::connected().assert_begins(Input::Recheck);
    Daemon::blocked(Input::Offline).assert_begins(Input::Recheck);
    Daemon::new(Settings::default()).assert_ignores(Input::Recheck);
    Daemon::signing_in(Settings::default()).assert_ignores(Input::Recheck);
}

#[test]
fn the_data_cap_blocks_until_it_is_cleared() {
    let reached = blocked(BlockReason::DataCapReached, None);
    let mut connecting = Daemon::new(Settings::default());
    connecting.connect_to(ConnectStage::StartingTunnel);
    for mut daemon in [
        connecting,
        Daemon::connected(),
        Daemon::blocked(Input::Offline),
    ] {
        assert_eq!(daemon.send(Input::CapReached), []);
        assert_eq!(daemon.state(), &reached);
        daemon.assert_begins(Input::CapCleared);
    }
    // The connector reports the same thing as a failure. Another source cannot help.
    let mut daemon = Daemon::connected();
    assert_eq!(daemon.fail(UpstreamFailure::DataCapReached), []);
    assert_eq!(daemon.state(), &reached);
    Daemon::blocked(Input::Offline).assert_ignores(Input::CapCleared);
}

#[test]
fn losing_the_network_blocks_without_a_retry() {
    let mut connecting = Daemon::new(Settings::default());
    connecting.connect_to(ConnectStage::ResolvingGateway);
    for mut daemon in [
        connecting,
        Daemon::connected(),
        Daemon::blocked(Input::CapReached),
    ] {
        assert_eq!(daemon.send(Input::Offline), []);
        assert_eq!(daemon.state(), &blocked(BlockReason::Offline, None));
    }
    Daemon::new(Settings::default()).assert_ignores(Input::Offline);
}

#[test]
fn disconnecting_closes_the_tunnel_before_the_firewall_opens() {
    let error = {
        let mut daemon = Daemon::connected();
        daemon.send(Input::FirewallFailed {
            detail: "permission denied".into(),
        });
        daemon
    };
    for mut daemon in [
        Daemon::connected(),
        Daemon::blocked(Input::Offline),
        Daemon::signing_in(Settings::default()),
        error,
    ] {
        assert_eq!(daemon.send(Input::Disconnect), [Effect::CloseTunnel]);
        assert_eq!(daemon.state(), &TunnelState::Disconnecting);
        assert_eq!(daemon.send(Input::TornDown), [Effect::ReleaseFirewall]);
        assert_eq!(daemon.state(), &idle(false));
        daemon.assert_ignores(Input::Disconnect);
        daemon.assert_ignores(Input::TornDown);
    }
}

#[test]
fn block_when_disconnected_replaces_the_sign_in_policy_before_it_claims_a_block() {
    let mut daemon = Daemon::signing_in(block_when_disconnected());
    daemon.send(Input::Disconnect);
    // The firewall still lets web traffic out here, so keeping it would leak.
    assert_eq!(daemon.send(Input::TornDown), [Effect::ApplyBlock]);
    assert_eq!(daemon.state(), &idle(false));
    assert_eq!(
        daemon.send(Input::FirewallReady {
            attempt: daemon.attempt()
        }),
        []
    );
    assert_eq!(daemon.state(), &idle(true));
}

#[test]
fn block_when_disconnected_follows_the_setting_while_idle() {
    let mut daemon = Daemon::new(Settings::default());
    daemon.assert_ignores(Input::SettingsChanged);

    daemon.settings = block_when_disconnected();
    assert_eq!(daemon.send(Input::SettingsChanged), [Effect::ApplyBlock]);
    assert_eq!(daemon.state(), &idle(false));
    let confirmed = Input::FirewallReady {
        attempt: daemon.attempt(),
    };
    daemon.send(confirmed.clone());
    assert_eq!(daemon.state(), &idle(true));
    daemon.assert_ignores(Input::SettingsChanged);

    daemon.settings = Settings::default();
    assert_eq!(
        daemon.send(Input::SettingsChanged),
        [Effect::ReleaseFirewall]
    );
    assert_eq!(daemon.state(), &idle(false));
    daemon.assert_ignores(confirmed);
    assert_eq!(
        Machine::new(&block_when_disconnected()).state(),
        &idle(true)
    );
}

#[test]
fn system_proxy_mode_has_no_firewall_so_it_never_blocks_while_idle() {
    let settings = Settings {
        mode: Mode::SystemProxy,
        ..block_when_disconnected()
    };
    let mut daemon = Daemon::new(settings);
    assert_eq!(daemon.state(), &idle(false));
    daemon.connect_to(ConnectStage::StartingTunnel);
    daemon.send(Input::Disconnect);
    assert_eq!(daemon.send(Input::TornDown), [Effect::ReleaseFirewall]);
    assert_eq!(daemon.state(), &idle(false));
}

#[test]
fn signing_in_to_a_network_opens_traffic_until_it_expires() {
    let until = UnixMillis(NOW.0 + 300_000);
    let mut connecting = Daemon::new(Settings::default());
    connecting.connect_to(ConnectStage::ResolvingGateway);
    for mut daemon in [connecting, Daemon::blocked(Input::Offline)] {
        let effects = daemon.send(Input::SignIn { until });
        assert_eq!(effects, [Effect::CloseTunnel, Effect::ApplySignIn]);
        let resume = Some(Resume {
            country: country("SE"),
            at: until,
        });
        assert_eq!(
            daemon.state(),
            &TunnelState::Disconnected {
                blocking: false,
                resume
            }
        );
        assert_eq!(protection(daemon.state()), Protection::None);
        assert_eq!(daemon.state().country(), None);
        // The answer to `CloseTunnel` and a late `ApplyBlock` must not end the sign-in.
        daemon.assert_ignores(Input::TornDown);
        daemon.assert_ignores(Input::FirewallReady {
            attempt: daemon.attempt(),
        });
        daemon.assert_begins(Input::SignInExpired);
    }
    Daemon::connected().assert_ignores(Input::SignIn { until });
    Daemon::new(Settings::default()).assert_ignores(Input::SignInExpired);
    Daemon::signing_in(Settings::default()).assert_begins(Input::Connect {
        country: country("DE"),
    });
}

#[test]
fn a_firewall_failure_is_an_error_from_any_state() {
    for mut daemon in [
        Daemon::new(Settings::default()),
        Daemon::connected(),
        Daemon::blocked(Input::Offline),
        Daemon::signing_in(Settings::default()),
    ] {
        let detail = "permission denied".to_owned();
        assert_eq!(
            daemon.send(Input::FirewallFailed {
                detail: detail.clone()
            }),
            []
        );
        let reason = ErrorReason::FirewallFailed { detail };
        assert_eq!(daemon.state(), &TunnelState::Error { reason });
        assert_eq!(protection(daemon.state()), Protection::None);
        daemon.assert_ignores(Input::Recheck);
        daemon.assert_begins(Input::Connect {
            country: country("SE"),
        });
    }
}

#[test]
fn an_unreadable_configuration_or_secret_store_refuses_to_connect() {
    let detail = || "permission denied".to_owned();
    for reason in [
        ErrorReason::ConfigUnreadable { detail: detail() },
        ErrorReason::SecretStoreFailed { detail: detail() },
    ] {
        let machine = Machine::failed(reason.clone());
        let mut daemon = Daemon {
            machine,
            settings: Settings::default(),
        };
        assert_eq!(daemon.state(), &TunnelState::Error { reason });
        daemon.assert_ignores(Input::Connect {
            country: country("SE"),
        });
        // The user can still take the block down.
        assert_eq!(daemon.send(Input::Disconnect), [Effect::CloseTunnel]);
    }
}

#[test]
fn a_state_names_its_country_while_ekorre_acts_for_it() {
    let sweden = Some(country("SE"));
    let mut daemon = Daemon::new(Settings::default());
    assert_eq!(daemon.state().country(), None);
    daemon.connect_to(ConnectStage::Blocking);
    assert_eq!(daemon.state().country(), sweden);
    assert_eq!(Daemon::connected().state().country(), sweden);
    let mut daemon = Daemon::blocked(Input::Offline);
    assert_eq!(daemon.state().country(), sweden);
    daemon.send(Input::Disconnect);
    assert_eq!(daemon.state().country(), None);
}

#[test]
fn protection_is_claimed_only_where_it_is_certain() {
    let connecting = |mode, stage| TunnelState::Connecting {
        country: country("SE"),
        mode,
        stage,
    };
    let connected = |mode| TunnelState::Connected {
        country: country("SE"),
        mode,
        source: source(),
        exit: None,
        since: NOW,
    };
    let held = |mode| TunnelState::Blocked {
        country: country("SE"),
        mode,
        reason: BlockReason::Offline,
        retry_at: None,
    };
    let reason = ErrorReason::FirewallFailed {
        detail: String::new(),
    };
    for (state, expected) in [
        (connected(Mode::Tunnel), Protection::FullDevice),
        (connected(Mode::SystemProxy), Protection::ProxyAwareAppsOnly),
        (held(Mode::Tunnel), Protection::Blocking),
        (held(Mode::SystemProxy), Protection::None),
        // The block is still on its way in the first stage.
        (
            connecting(Mode::Tunnel, ConnectStage::Blocking),
            Protection::None,
        ),
        (
            connecting(Mode::Tunnel, ConnectStage::ResolvingGateway),
            Protection::Blocking,
        ),
        (
            connecting(Mode::Tunnel, ConnectStage::StartingTunnel),
            Protection::Blocking,
        ),
        (
            connecting(Mode::Tunnel, ConnectStage::CheckingExit),
            Protection::Blocking,
        ),
        (
            connecting(Mode::SystemProxy, ConnectStage::CheckingExit),
            Protection::None,
        ),
        (idle(true), Protection::Blocking),
        (idle(false), Protection::None),
        (TunnelState::Disconnecting, Protection::None),
        (TunnelState::Error { reason }, Protection::None),
    ] {
        assert_eq!(protection(&state), expected, "{state:?}");
    }
}

#[test]
fn only_a_disputed_exit_names_another_country() {
    let connected = |exit| TunnelState::Connected {
        country: country("IL"),
        mode: Mode::Tunnel,
        source: source(),
        exit,
        since: NOW,
    };
    let seen = |country, verdict| {
        connected(Some(ExitObservation {
            country,
            verdict,
            ..exit().unwrap()
        }))
        .disputed_country()
    };
    let india = Some(country("IN"));
    assert_eq!(seen(india, CountryVerdict::Disputed), india);
    assert_eq!(seen(india, CountryVerdict::Match), None);
    assert_eq!(seen(india, CountryVerdict::Unknown), None);
    assert_eq!(seen(None, CountryVerdict::Unknown), None);
    assert_eq!(connected(None).disputed_country(), None);
}

#[test]
fn data_cap_reached_is_not_escaped_by_recheck_or_sign_in() {
    let mut daemon = Daemon::blocked(Input::CapReached);
    daemon.assert_ignores(Input::Recheck);
    daemon.assert_ignores(Input::SignIn {
        until: UnixMillis(NOW.0 + 300_000),
    });
}

#[test]
fn fatal_startup_errors_stay_fatal_across_disconnect_and_firewall_failure() {
    for reason in [
        ErrorReason::ConfigUnreadable {
            detail: "bad json".into(),
        },
        ErrorReason::SecretStoreFailed {
            detail: "locked".into(),
        },
    ] {
        let mut daemon = Daemon {
            machine: Machine::failed(reason.clone()),
            settings: block_when_disconnected(),
        };
        daemon.assert_ignores(Input::FirewallFailed {
            detail: "nft error".into(),
        });
        assert_eq!(daemon.send(Input::Disconnect), [Effect::CloseTunnel]);
        assert_eq!(daemon.send(Input::TornDown), [Effect::ReleaseFirewall]);
        assert_eq!(daemon.state(), &TunnelState::Error { reason });
        daemon.assert_ignores(Input::Connect {
            country: country("SE"),
        });
    }
}

#[test]
fn turning_off_idle_block_while_apply_block_is_in_flight_releases_firewall() {
    let mut daemon = Daemon::new(Settings::default());
    daemon.settings = block_when_disconnected();
    assert_eq!(daemon.send(Input::SettingsChanged), [Effect::ApplyBlock]);
    let in_flight = daemon.attempt();
    assert_eq!(daemon.state(), &idle(false));

    daemon.settings = Settings::default();
    assert_eq!(
        daemon.send(Input::SettingsChanged),
        [Effect::ReleaseFirewall]
    );
    assert!(daemon.attempt() > in_flight);
    daemon.assert_ignores(Input::FirewallReady { attempt: in_flight });
    assert_eq!(daemon.state(), &idle(false));
}

#[test]
fn sign_in_is_ignored_in_system_proxy_mode() {
    let mut daemon = Daemon::new(Settings {
        mode: Mode::SystemProxy,
        ..Settings::default()
    });
    daemon.connect_to(ConnectStage::ResolvingGateway);
    daemon.assert_ignores(Input::SignIn {
        until: UnixMillis(NOW.0 + 300_000),
    });
}
