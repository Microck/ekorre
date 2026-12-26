//! What each state may claim, and what it offers.

use ekorre_core::{CountryVerdict, Resume, ipc::IpcError};

use super::*;

const NOW: UnixMillis = UnixMillis(1_798_118_830_000);
const PROTECTIONS: [Protection; 4] = [
    Protection::FullDevice,
    Protection::ProxyAwareAppsOnly,
    Protection::Blocking,
    Protection::None,
];

const STAGES: [ConnectStage; 4] = [
    ConnectStage::Blocking,
    ConnectStage::ResolvingGateway,
    ConnectStage::StartingTunnel,
    ConnectStage::CheckingExit,
];

fn sweden() -> CountryCode {
    "SE".parse().unwrap()
}

fn after(seconds: u64) -> UnixMillis {
    UnixMillis(NOW.0 + seconds * 1000)
}

fn connected(mode: Mode) -> TunnelState {
    TunnelState::Connected {
        country: sweden(),
        mode,
        source: SourceId::random(),
        exit: None,
        since: NOW,
    }
}

fn connecting(mode: Mode, stage: ConnectStage) -> TunnelState {
    TunnelState::Connecting {
        country: sweden(),
        mode,
        stage,
    }
}

fn blocked(mode: Mode, reason: BlockReason) -> TunnelState {
    TunnelState::Blocked {
        country: sweden(),
        mode,
        reason,
        retry_at: None,
    }
}

fn failed(failure: UpstreamFailure) -> BlockReason {
    BlockReason::UpstreamFailed { failure }
}

fn idle(blocking: bool) -> TunnelState {
    TunnelState::Disconnected {
        blocking,
        resume: None,
    }
}

fn every_state() -> Vec<TunnelState> {
    let mut states = vec![
        idle(false),
        idle(true),
        TunnelState::Disconnected {
            blocking: false,
            resume: Some(Resume {
                country: sweden(),
                at: after(240),
            }),
        },
        TunnelState::Disconnecting,
    ];
    for mode in [Mode::Tunnel, Mode::SystemProxy] {
        states.push(connected(mode));
        states.extend(STAGES.map(|stage| connecting(mode, stage)));
        let failures = [
            UpstreamFailure::PortRefused { port: 443 },
            UpstreamFailure::TargetRefused,
            UpstreamFailure::AuthRejected,
            UpstreamFailure::GatewayUnresolved,
            UpstreamFailure::Unreachable,
            UpstreamFailure::TlsFailed,
            UpstreamFailure::Timeout,
            UpstreamFailure::UdpUnsupported,
            UpstreamFailure::DataCapReached,
            UpstreamFailure::Protocol {
                detail: "bad reply".into(),
            },
        ];
        states.extend(failures.map(|failure| blocked(mode, failed(failure))));
        states.extend(
            [
                BlockReason::NoProxyForCountry,
                BlockReason::TunnelFailed {
                    detail: "device gone".into(),
                },
                BlockReason::DataCapReached,
                BlockReason::Offline,
            ]
            .map(|reason| blocked(mode, reason)),
        );
    }
    let detail = || "permission denied".to_owned();
    states.extend(
        [
            ErrorReason::FirewallFailed { detail: detail() },
            ErrorReason::ConfigUnreadable { detail: detail() },
            ErrorReason::SecretStoreFailed { detail: detail() },
        ]
        .map(|reason| TunnelState::Error { reason }),
    );
    states
}

fn show(state: TunnelState) -> Banner {
    Banner::online(&Status::new(state), Some(sweden()), NOW)
}

fn text(banner: &Banner) -> String {
    let countdown = banner.countdown.as_deref().unwrap_or_default();
    format!("{}\n{}\n{countdown}", banner.title, banner.lines.join("\n"))
}

/// Covers pairs that the daemon never sends too, because the promise is about `Protection`.
#[test]
fn no_pair_of_state_and_protection_claims_more_than_the_protection() {
    for state in every_state() {
        for protection in PROTECTIONS {
            let status = Status {
                session: None,
                state: state.clone(),
                protection,
            };
            let banner = Banner::online(&status, Some(sweden()), NOW);
            let text = text(&banner);

            let is_full = protection == Protection::FullDevice;
            assert_eq!(banner.look == Look::Connected, is_full, "{status:?}");
            assert_eq!(banner.title == "Connected", is_full);

            let is_proxy = protection == Protection::ProxyAwareAppsOnly;
            assert_eq!(banner.look == Look::ProxyBypass, is_proxy, "{status:?}");
            assert_eq!(text.contains("No kill switch"), is_proxy);

            let holds = text.contains("The internet is blocked");
            assert_eq!(
                holds,
                protection == Protection::Blocking,
                "{status:?}\n{text}"
            );

            if matches!(state, TunnelState::Connected { .. }) {
                let is_on = is_full || is_proxy;
                assert_eq!(banner.tray == TrayMark::On, is_on, "{status:?}");
            } else {
                assert_ne!(banner.tray, TrayMark::On, "{status:?}");
            }
        }
    }
}

#[test]
fn every_banner_has_a_title_whole_sentences_and_a_way_on() {
    for state in every_state() {
        for chosen in [None, Some(sweden())] {
            let status = Status::new(state.clone());
            let banner = Banner::online(&status, chosen, NOW);
            assert!(!banner.title.is_empty());
            let mut sentences = banner.lines.iter().chain(&banner.countdown).peekable();
            if matches!(
                state,
                TunnelState::Disconnected {
                    blocking: false,
                    resume: None
                } | TunnelState::Connected {
                    mode: Mode::Tunnel,
                    ..
                }
            ) {
                assert!(sentences.peek().is_none());
            } else {
                assert!(sentences.peek().is_some(), "{state:?}");
            }
            for line in sentences {
                assert!(line.ends_with('.'), "{line}");
                assert!(!line.starts_with(char::is_lowercase), "{line}");
                assert!(!line.contains(['\u{2014}', '\u{2013}']), "{line}");
            }
            assert!(!banner.main.label().is_empty());
            // Never two buttons that say the same.
            assert!(banner.disconnect.is_none() || banner.main != Action::Disconnect);
        }
    }
}

/// The mask is a promise. It covers pairs that the daemon never sends too.
#[test]
fn the_mask_is_off_whenever_nothing_is_protected() {
    for state in every_state() {
        for protection in PROTECTIONS {
            let status = Status {
                session: None,
                state: state.clone(),
                protection,
            };
            let is_idle = matches!(state, TunnelState::Disconnected { .. });
            // The mask only hangs above the head until the connection is ready.
            let is_connecting = matches!(state, TunnelState::Connecting { .. });
            let is_protected = protection != Protection::None && !is_idle && !is_connecting;
            let mask = if is_protected { Logo::On } else { Logo::Off };
            let banner = Banner::online(&status, Some(sweden()), NOW);
            assert_eq!(banner.logo, mask, "{status:?}");
        }
    }

    // The states by name, as the daemon sends them.
    let logo = |state| show(state).logo;
    let timeout = || failed(UpstreamFailure::Timeout);
    let error = ErrorReason::FirewallFailed {
        detail: "permission denied".into(),
    };
    assert_eq!(logo(idle(false)), Logo::Off);
    assert_eq!(logo(idle(true)), Logo::Off);
    assert_eq!(logo(TunnelState::Disconnecting), Logo::Off);
    assert_eq!(logo(TunnelState::Error { reason: error }), Logo::Off);
    assert_eq!(logo(blocked(Mode::SystemProxy, timeout())), Logo::Off);
    assert_eq!(logo(blocked(Mode::Tunnel, timeout())), Logo::On);
    assert_eq!(logo(connected(Mode::Tunnel)), Logo::On);
    assert_eq!(logo(connected(Mode::SystemProxy)), Logo::On);
    for stage in STAGES {
        assert_eq!(logo(connecting(Mode::Tunnel, stage)), Logo::Off);
        assert_eq!(logo(connecting(Mode::SystemProxy, stage)), Logo::Off);
    }
}

#[test]
fn the_tunnel_is_green_and_masked() {
    let banner = show(connected(Mode::Tunnel));
    assert_eq!(banner.look, Look::Connected);
    assert_eq!(banner.title, "Connected");
    assert_eq!((banner.logo, banner.tray), (Logo::On, TrayMark::On));
    assert_eq!(banner.country, Some(sweden()));
    assert_eq!(banner.main, Action::Disconnect);
    assert_eq!(
        banner.switch_row,
        Some(SwitchRow::SwitchOrReconnect(sweden()))
    );
}

#[test]
fn system_proxy_mode_warns_and_never_says_protected() {
    let banner = show(connected(Mode::SystemProxy));
    assert_eq!(banner.look, Look::ProxyBypass);
    assert_eq!(banner.title, "Partly connected");
    assert_eq!(
        banner.lines,
        ["Apps that ignore the system proxy connect directly. No kill switch."]
    );
    // Not in any other state of this mode either, nor a firewall or a tunnel that it lacks.
    for state in every_state() {
        let (TunnelState::Connecting { mode, .. }
        | TunnelState::Connected { mode, .. }
        | TunnelState::Blocked { mode, .. }) = &state
        else {
            continue;
        };
        if *mode == Mode::SystemProxy {
            let is_step = matches!(state, TunnelState::Connecting { .. });
            let text = text(&show(state)).to_lowercase();
            assert!(!text.contains("protected"), "{text}");
            assert!(!is_step || !text.contains("block"), "{text}");
            assert!(!is_step || !text.contains("tunnel"), "{text}");
        }
    }
    // This state does not say which mode it ends.
    let ending = text(&show(TunnelState::Disconnecting));
    assert!(!ending.to_lowercase().contains("protected"), "{ending}");
}

#[test]
fn a_failed_system_proxy_does_not_claim_a_block() {
    let banner = show(blocked(
        Mode::SystemProxy,
        failed(UpstreamFailure::Unreachable),
    ));
    assert_eq!(banner.look, Look::Disconnected);
    assert_eq!(banner.title, "The proxy failed");
    assert!(text(&banner).contains("Other apps connect directly."));
    // There is no firewall to open for a login page.
    assert!(!banner.sign_in);
    assert_eq!(banner.disconnect, Some(Second::Beside));
}

#[test]
fn connecting_is_not_masked_yet_and_can_be_cancelled() {
    for mode in [Mode::Tunnel, Mode::SystemProxy] {
        let banner = show(connecting(mode, ConnectStage::CheckingExit));
        assert_eq!(banner.look, Look::Connecting);
        assert_eq!(
            (banner.logo, banner.tray),
            (Logo::Off, TrayMark::Connecting)
        );
        assert_eq!(banner.main, Action::Cancel);
        assert_eq!(banner.progress, Some(4));
    }
    // Until the firewall answers, nothing proves that the block is in place.
    let first = show(connecting(Mode::Tunnel, ConnectStage::Blocking));
    assert_eq!(
        first.lines,
        [
            "Blocking other traffic.",
            "This device is not protected yet."
        ]
    );
    assert_eq!(first.progress, Some(1));
    let proxy = show(connecting(Mode::SystemProxy, ConnectStage::Blocking));
    assert_eq!(
        proxy.lines,
        [
            "Getting ready.",
            "Apps may connect directly until the system proxy is ready."
        ]
    );
}

#[test]
fn a_block_names_its_reason_and_the_ways_out() {
    let banner = show(blocked(Mode::Tunnel, failed(UpstreamFailure::Timeout)));
    assert_eq!(banner.look, Look::Blocked);
    assert_eq!((banner.logo, banner.tray), (Logo::On, TrayMark::Blocked));
    assert_eq!(banner.title, "Blocked connection");
    assert_eq!(
        banner.lines,
        [
            "The internet is blocked on this device until Ekorre reconnects or you disconnect.",
            "The proxy did not answer in time."
        ]
    );
    assert_eq!(banner.main, Action::Retry(sweden()));
    assert_eq!(banner.disconnect, Some(Second::Beside));
    assert!(banner.sign_in);
}

#[test]
fn a_login_page_is_offered_only_when_the_network_failed() {
    let offers = |reason| show(blocked(Mode::Tunnel, reason)).sign_in;
    assert!(offers(BlockReason::Offline));
    assert!(offers(failed(UpstreamFailure::GatewayUnresolved)));
    assert!(offers(failed(UpstreamFailure::Unreachable)));
    assert!(!offers(failed(UpstreamFailure::AuthRejected)));
    assert!(!offers(BlockReason::DataCapReached));
    assert!(!offers(BlockReason::NoProxyForCountry));
}

#[test]
fn a_block_that_a_retry_cannot_fix_offers_what_can() {
    for reason in [
        BlockReason::DataCapReached,
        failed(UpstreamFailure::DataCapReached),
    ] {
        let banner = show(blocked(Mode::Tunnel, reason));
        assert_eq!(banner.main, Action::RaiseCap);
        // The form for the cap needs the window, and the tray has none.
        assert_eq!(banner.quick, Some(Action::Disconnect));
    }
    // The row above leads to another country, so the main button only ends this one.
    let banner = show(blocked(Mode::Tunnel, BlockReason::NoProxyForCountry));
    assert_eq!(banner.switch_row, Some(SwitchRow::Switch));
    assert_eq!((banner.main, banner.disconnect), (Action::Disconnect, None));
}

#[test]
fn the_retry_counts_down() {
    let mut state = blocked(Mode::Tunnel, failed(UpstreamFailure::Timeout));
    let TunnelState::Blocked { retry_at, .. } = &mut state else {
        unreachable!()
    };
    *retry_at = Some(after(12));
    assert_eq!(deadline(&state), Some(after(12)));
    let at = |now| Banner::online(&Status::new(state.clone()), None, now);
    let countdown = |now| at(now).countdown.unwrap();
    assert_eq!(countdown(NOW), "Next try in 12 seconds.");
    assert_eq!(countdown(after(11)), "Next try in 1 second.");
    assert_eq!(countdown(after(13)), "Trying again now.");
    // A screen reader hears the lines again when they change, and they must not.
    assert_eq!(at(NOW).lines, at(after(11)).lines);
}

#[test]
fn disconnected_only_explains_an_active_block() {
    let open = show(idle(false));
    assert_eq!(open.title, "Disconnected");
    assert!(open.lines.is_empty());
    assert_eq!((open.logo, open.tray), (Logo::Off, TrayMark::Off));
    assert_eq!(open.main, Action::Connect(sweden()));

    let held = show(idle(true));
    assert_eq!(held.title, "Disconnected");
    assert_eq!(
        held.lines,
        ["The internet is blocked on this device until you connect."]
    );
    assert_eq!((held.logo, held.tray), (Logo::Off, TrayMark::Off));
    assert_eq!((open.tone, held.tone), (Tone::Look, Tone::Held));

    let empty = Banner::online(&Status::new(idle(false)), None, NOW);
    assert_eq!((empty.main, empty.quick), (Action::AddProxies, None));
    assert_eq!((empty.place, empty.switch_row), (None, None));
}

#[test]
fn signing_in_to_wifi_says_that_traffic_is_direct_and_for_how_long() {
    let banner = show(TunnelState::Disconnected {
        blocking: false,
        resume: Some(Resume {
            country: sweden(),
            at: after(240),
        }),
    });
    assert_eq!(banner.title, "Sign in to Wi-Fi");
    assert_eq!(
        banner.countdown.unwrap(),
        "Web traffic and DNS bypass your proxy for 4 more minutes. Then Ekorre \
         reconnects to Sweden."
    );
    assert_eq!(banner.main, Action::Reconnect(sweden()));
    assert_eq!(banner.disconnect, Some(Second::Below));
    assert_eq!((banner.country, banner.place), (None, Some(sweden())));
}

#[test]
fn an_error_says_not_protected_and_offers_only_what_the_daemon_accepts() {
    let detail = || "permission denied".to_owned();
    let firewall = show(TunnelState::Error {
        reason: ErrorReason::FirewallFailed { detail: detail() },
    });
    assert_eq!(firewall.title, "Not protected");
    assert_eq!(firewall.tray, TrayMark::Blocked);
    assert_eq!(firewall.main, Action::Retry(sweden()));
    assert_eq!(firewall.disconnect, Some(Second::Beside));

    let config = show(TunnelState::Error {
        reason: ErrorReason::ConfigUnreadable { detail: detail() },
    });
    assert_eq!((config.main, config.disconnect), (Action::Disconnect, None));
}

fn refused(code: ErrorCode, message: &str) -> ClientError {
    ClientError::Refused(IpcError {
        code,
        message: message.to_owned(),
    })
}

#[test]
fn without_the_daemon_nothing_is_claimed() {
    for error in [
        ClientError::Unreachable(ErrorKind::NotFound.into()),
        ClientError::Unreachable(ErrorKind::PermissionDenied.into()),
        ClientError::Disconnected,
        ClientError::UnexpectedReply,
        refused(ErrorCode::Forbidden, "No."),
        refused(ErrorCode::ProtocolMismatch, "No."),
    ] {
        let banner = Banner::offline(&error.into(), Setup::Elsewhere);
        assert_eq!(banner.look, Look::Unknown);
        assert_eq!((banner.logo, banner.tray), (Logo::Off, TrayMark::Off));
        assert_eq!(banner.main, Action::FindService);
        assert_eq!(banner.title, "Status unknown");
        let doubt = "so protection status is unknown.";
        assert!(banner.lines[0].ends_with(doubt), "{}", banner.lines[0]);
    }
}

/// "Not authorized" is the remedy for one cause only.
#[test]
fn each_reason_for_no_service_has_its_own_words() {
    let says = |error: ClientError| {
        Banner::offline(&error.into(), Setup::Elsewhere)
            .lines
            .join(" ")
    };
    for (error, words) in [
        (
            ClientError::Unreachable(ErrorKind::NotFound.into()),
            "is not running, ",
        ),
        (
            ClientError::Disconnected,
            "closed the connection unexpectedly, ",
        ),
        (ClientError::UnexpectedReply, "Reinstall Ekorre."),
        (
            refused(ErrorCode::ProtocolMismatch, "the parts do not match"),
            "The parts do not match.",
        ),
    ] {
        let text = says(error);
        assert!(text.contains(words), "{text}");
        assert!(!text.contains("authorize"), "{text}");
    }
    for error in [
        refused(ErrorCode::Forbidden, "No."),
        ClientError::Unreachable(ErrorKind::PermissionDenied.into()),
    ] {
        assert!(says(error).contains("not authorized to control Ekorre"));
    }
}

/// The app sets up its own service there, so nobody needs a terminal.
#[test]
fn where_the_app_can_help_every_problem_has_a_button_for_it() {
    let missing = ClientError::Unreachable(ErrorKind::NotFound.into());
    for (error, is_installed, action) in [
        (missing, false, Action::SetUp),
        (
            ClientError::Unreachable(ErrorKind::ConnectionRefused.into()),
            true,
            Action::Repair,
        ),
        (ClientError::Disconnected, true, Action::Repair),
        (ClientError::UnexpectedReply, true, Action::Repair),
        (
            refused(ErrorCode::ProtocolMismatch, "No."),
            true,
            Action::Repair,
        ),
        (refused(ErrorCode::Forbidden, "No."), true, Action::Allow),
    ] {
        let banner = Banner::offline(&error.into(), Setup::Ready { is_installed });
        assert_eq!((banner.main, banner.quick), (action, None));
        assert_eq!((banner.look, banner.logo), (Look::Unknown, Logo::Off));
        let text = banner.lines.join(" ");
        assert!(
            text.contains("password") && !text.contains("ekorred"),
            "{text}"
        );
    }
    let banner = Banner::offline(&Problem::NotRunning, Setup::MoveFirst);
    assert_eq!(banner.main, Action::Quit);
}

/// The window leads with what websites see, and every button keeps to what the user picked.
#[test]
fn a_disputed_exit_changes_what_is_shown_and_not_what_was_picked() {
    let country = |code: &str| code.parse::<CountryCode>().unwrap();
    for mode in [Mode::Tunnel, Mode::SystemProxy] {
        let show_exit = |seen: Option<CountryCode>, verdict| {
            let mut state = connected(mode);
            if let TunnelState::Connected { exit, .. } = &mut state {
                *exit = Some(ExitObservation {
                    ip: "198.51.100.24".parse().unwrap(),
                    country: seen,
                    verdict,
                    observed_at: NOW,
                });
            }
            show(state)
        };
        let disputed = show_exit(Some(country("IN")), CountryVerdict::Disputed);
        assert_eq!(disputed.place, Some(country("IN")));
        assert_eq!(
            disputed.dispute.as_deref(),
            Some("You picked Sweden, but websites see India.")
        );
        assert_eq!(disputed.country, Some(sweden()));

        let unknown = show_exit(None, CountryVerdict::Unknown);
        for banner in [&unknown, &show(connected(mode))] {
            assert_eq!(banner.place, Some(sweden()));
            assert_eq!(banner.dispute, None);
        }
        // A dispute is news and never a reason to disconnect or to offer something else.
        assert_eq!(
            disputed.switch_row,
            Some(SwitchRow::SwitchOrReconnect(sweden()))
        );
        assert_eq!(disputed.main, unknown.main);
        assert_eq!(disputed.look, unknown.look);
    }
}
