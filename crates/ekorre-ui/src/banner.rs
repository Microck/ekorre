//! What the window and the tray say about protection.
//!
//! Every safety claim here follows from the daemon's [`Protection`]. The state only adds detail,
//! such as the country or the reason for a block. The outer `match` in [`Banner::online`] is on
//! `Protection` for that reason: a state name alone can never produce a green banner. The mask of the
//! squirrel is a safety claim too, so [`logo`] follows the same rule.
//!
//! The banner is also the only place that reads the state for the main view. The window and the tray
//! draw its slots as they are, so the two can never disagree.

use std::io::ErrorKind;

use ekorre_core::{
    BlockReason, ConnectStage, CountryCode, ErrorReason, ExitObservation, Mode, Protection,
    SourceId, TunnelState, UnixMillis, UpstreamFailure,
    ipc::{ClientError, ErrorCode, Status},
    sentence,
};

use crate::{
    setup::Setup,
    theme::{Logo, Look, TrayMark, theme},
};

/// How long "Sign in to Wi-Fi" opens the firewall. The daemon accepts 1 to 10 minutes.
pub const SIGN_IN_MINUTES: u8 = 5;

/// Why the window has no status to show. Each one has its own remedy, so a lost connection must
/// never read as a missing permission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    /// Nothing listens on the daemon's address.
    NotRunning,
    /// This user is not on the daemon's list.
    NotAllowed,
    /// The connection ended without a reason.
    Closed,
    /// The parts of Ekorre do not fit together.
    UnexpectedReply,
    /// The daemon answered with another error, in its own words.
    Refused(String),
}

impl From<ClientError> for Problem {
    fn from(error: ClientError) -> Self {
        match error {
            ClientError::Unreachable(error) if error.kind() == ErrorKind::PermissionDenied => {
                Self::NotAllowed
            }
            ClientError::Unreachable(_) => Self::NotRunning,
            // The link itself sends only short requests.
            ClientError::Disconnected | ClientError::TooLong => Self::Closed,
            ClientError::UnexpectedReply => Self::UnexpectedReply,
            ClientError::Refused(error) if error.code == ErrorCode::Forbidden => Self::NotAllowed,
            ClientError::Refused(error) => Self::Refused(error.message),
        }
    }
}

/// What a button on the main view does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Connect(CountryCode),
    Retry(CountryCode),
    Reconnect(CountryCode),
    Cancel,
    Disconnect,
    SignIn,
    ChooseCountry,
    AddProxies,
    RaiseCap,
    FindService,
    // The rest is only for an app that sets up its own service, as on macOS.
    SetUp,
    Repair,
    /// Lets this user control a service that is there.
    Allow,
    Quit,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connect(_) => "Connect",
            Self::Retry(_) | Self::FindService => "Try again",
            Self::Reconnect(_) => "Reconnect now",
            Self::Cancel => "Cancel",
            Self::Disconnect => "Disconnect",
            Self::SignIn => "Sign in to Wi-Fi",
            Self::ChooseCountry => "Switch country",
            Self::AddProxies => "Add proxies",
            Self::RaiseCap => "Change data cap",
            Self::SetUp => "Set up Ekorre",
            Self::Repair => "Repair Ekorre",
            Self::Allow => "Allow this account",
            Self::Quit => "Quit Ekorre",
        }
    }
}

/// The colour of the title, where the look alone does not settle it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// The title colour of the look.
    Look,
    /// Traffic is held although nothing is wrong.
    Held,
    /// Traffic is direct for a while, as the user asked.
    Warning,
    /// Nothing is known, so no colour may say anything.
    Unknown,
}

/// The row that leads to another country.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchRow {
    Switch,
    /// With a button that connects to this country again.
    SwitchOrReconnect(CountryCode),
}

/// Where "Disconnect" is when another button is the main one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Second {
    Beside,
    Below,
}

/// What carries traffic now. It exists only while connected, and so do the details in the window.
#[derive(Clone, Debug, PartialEq)]
pub struct Connection {
    pub source: SourceId,
    /// `None` until the exit check has an answer.
    pub exit: Option<ExitObservation>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Banner {
    pub look: Look,
    pub logo: Logo,
    pub tray: TrayMark,
    pub title: String,
    pub tone: Tone,
    /// The country that Ekorre connects to, uses or holds traffic for. It is the user's choice, so
    /// every button that acts on a country takes this one.
    pub country: Option<CountryCode>,
    /// The country to show, on the map and below the title: the one that websites see when the exit
    /// check disputes the choice, or else the choice, or else the one that comes next.
    pub place: Option<CountryCode>,
    /// Says that `country` and `place` differ. Only while connected.
    pub dispute: Option<String>,
    pub connection: Option<Connection>,
    /// The quarters of the ring around the pin that are done. Only while connecting.
    pub progress: Option<u8>,
    /// Whole sentences. The first says where traffic goes now, and the rest why and what to do.
    pub lines: Vec<String>,
    /// One more sentence, with the time until something happens. It is apart from the others,
    /// because a screen reader that hears it change would read it out every second.
    pub countdown: Option<String>,
    /// Whether the link that opens the network for a login page is offered.
    pub sign_in: bool,
    pub switch_row: Option<SwitchRow>,
    pub main: Action,
    /// False while the daemon already does what the button says.
    pub main_enabled: bool,
    /// A "Disconnect" next to the main button.
    pub disconnect: Option<Second>,
    /// What the menu of the tray offers: the main button, unless that only opens a page.
    pub quick: Option<Action>,
}

impl Banner {
    /// Before the first answer from the daemon.
    pub fn starting() -> Self {
        Self::unknown(vec!["Looking for the Ekorre service.".to_owned()])
    }

    /// Without the daemon nothing is known about protection, so nothing is claimed.
    pub fn offline(problem: &Problem, setup: Setup) -> Self {
        match setup {
            Setup::Elsewhere => {}
            Setup::MoveFirst => return Self::move_first(),
            Setup::Ready { is_installed } => return Self::set_up(problem, is_installed),
        }
        let (failure, what_to_do) = match problem {
            Problem::NotRunning => (
                "is not running",
                // The Linux packages leave the service off until someone turns it on.
                if cfg!(target_os = "linux") {
                    "Turn it on, then try again: sudo systemctl enable --now ekorre-boot-block ekorred"
                } else if cfg!(windows) {
                    "Restart the computer. If this message comes back, install Ekorre again."
                } else {
                    "Restart the computer, then try again."
                }
                .to_owned(),
            ),
            Problem::NotAllowed => (
                "refused this account",
                if cfg!(windows) {
                    "This account is not authorized to control Ekorre. An administrator can \
                     authorize it with: ekorred authorize <SID>"
                } else {
                    "This account is not authorized to control Ekorre. An administrator can \
                     authorize it with: sudo ekorred authorize <user>"
                }
                .to_owned(),
            ),
            Problem::Closed => (
                "closed the connection unexpectedly",
                "It may have stopped. Restart the computer, then try again.".to_owned(),
            ),
            Problem::UnexpectedReply => {
                ("sent an unexpected reply", "Reinstall Ekorre.".to_owned())
            }
            Problem::Refused(message) => ("refused to answer", sentence(message)),
        };
        Self::unknown(vec![
            format!("The Ekorre service {failure}, so protection status is unknown."),
            what_to_do,
        ])
    }

    fn move_first() -> Self {
        Self {
            title: "Move Ekorre first".to_owned(),
            main: Action::Quit,
            quick: None,
            ..Self::unknown(vec![
                "Ekorre is not in your Applications folder yet, so it cannot be set up.".to_owned(),
                "Quit Ekorre, drag it to Applications, then open it from there.".to_owned(),
            ])
        }
    }

    /// The same problems for people who never heard of a service, with a button for each.
    fn set_up(problem: &Problem, is_installed: bool) -> Self {
        let (title, lines, main) = match problem {
            Problem::NotRunning if !is_installed => (
                "One step left",
                [
                    "Ekorre needs a helper that runs in the background. It sends your internet \
                     traffic through your proxies and blocks it when a proxy fails.",
                    "macOS asks for your password to add it. You do this only once.",
                ],
                Action::SetUp,
            ),
            Problem::NotRunning | Problem::Closed => (
                "Status unknown",
                [
                    "Ekorre's background service has stopped, so protection status is unknown.",
                    "It usually starts again within seconds. If it does not, repair it. macOS asks \
                     for your password.",
                ],
                Action::Repair,
            ),
            Problem::NotAllowed => (
                "Status unknown",
                [
                    "This account does not have permission to control Ekorre yet, so protection \
                     status is unknown.",
                    "Allow it once to use Ekorre here. macOS asks for an administrator's password.",
                ],
                Action::Allow,
            ),
            // An update of the app can leave a service that speaks another language.
            Problem::UnexpectedReply | Problem::Refused(_) => (
                "Status unknown",
                [
                    "Ekorre's background service does not match this version of the app, so \
                     protection status is unknown.",
                    "Repair Ekorre to bring both to the same version. macOS asks for your password.",
                ],
                Action::Repair,
            ),
        };
        Self {
            title: title.to_owned(),
            main,
            // The password prompt belongs to the window that explains it.
            quick: None,
            ..Self::unknown(lines.map(str::to_owned).to_vec())
        }
    }

    /// While the password prompt is open and the service starts. The rest stays as it was.
    pub fn setting_up(self) -> Self {
        Self {
            lines: vec![
                "Enter your password in the macOS prompt. Setup can take a minute.".to_owned(),
            ],
            main_enabled: false,
            ..self
        }
    }

    /// The service is on its way out or in, so it cannot be asked for anything.
    pub fn updating() -> Self {
        Self {
            title: "Updating Ekorre".to_owned(),
            main_enabled: false,
            quick: None,
            ..Self::unknown(vec![
                "Ekorre opens again when the update is done. This takes about a minute.".to_owned(),
            ])
        }
    }

    fn unknown(lines: Vec<String>) -> Self {
        Self {
            look: Look::Unknown,
            logo: Logo::Off,
            tray: TrayMark::Off,
            title: "Status unknown".to_owned(),
            tone: Tone::Unknown,
            country: None,
            place: None,
            dispute: None,
            connection: None,
            progress: None,
            lines,
            countdown: None,
            sign_in: false,
            switch_row: None,
            main: Action::FindService,
            main_enabled: true,
            disconnect: None,
            quick: Some(Action::FindService),
        }
    }

    /// `chosen` is the country that "Connect" uses. `None` when there is no proxy yet.
    pub fn online(status: &Status, chosen: Option<CountryCode>, now: UnixMillis) -> Self {
        let state = &status.state;
        let (look, title, lines) = match status.protection {
            Protection::FullDevice => (Look::Connected, label(Look::Connected), vec![]),
            Protection::ProxyAwareAppsOnly => (
                Look::ProxyBypass,
                label(Look::ProxyBypass),
                vec![
                    "Apps that ignore the system proxy connect directly. No kill switch."
                        .to_owned(),
                ],
            ),
            Protection::Blocking => blocking(state),
            Protection::None => unprotected(state),
        };
        let resume = match state {
            TunnelState::Disconnected { resume, .. } => *resume,
            _ => None,
        };
        let target = state
            .country()
            .or(resume.map(|resume| resume.country))
            .or(chosen);
        let seen = state.disputed_country();
        let (main, disconnect) = main_buttons(state, chosen);
        Self {
            look,
            logo: logo(status),
            tray: tray_mark(status),
            title,
            tone: match state {
                TunnelState::Disconnected {
                    resume: Some(_), ..
                } => Tone::Warning,
                TunnelState::Disconnected { blocking: true, .. } => Tone::Held,
                _ => Tone::Look,
            },
            country: state.country(),
            place: seen.or(target),
            dispute: state.country().zip(seen).map(|(picked, seen)| {
                format!(
                    "You picked {}, but websites see {}.",
                    picked.name(),
                    seen.name()
                )
            }),
            connection: match state {
                TunnelState::Connected { source, exit, .. } => Some(Connection {
                    source: *source,
                    exit: exit.clone(),
                }),
                _ => None,
            },
            progress: match state {
                TunnelState::Connecting { stage, .. } => Some(quarters(*stage)),
                _ => None,
            },
            lines,
            countdown: countdown(status, now),
            // Only a firewall needs opening, and system-proxy mode has none.
            sign_in: status.protection == Protection::Blocking
                && matches!(state, TunnelState::Blocked { reason, .. } if may_be_a_login_page(reason)),
            switch_row: target.and_then(|target| match state {
                TunnelState::Connected { .. } => Some(SwitchRow::SwitchOrReconnect(target)),
                TunnelState::Connecting { .. }
                | TunnelState::Blocked { .. }
                | TunnelState::Disconnected { resume: None, .. } => Some(SwitchRow::Switch),
                // There is nothing to switch, or something else comes first.
                TunnelState::Disconnected { .. }
                | TunnelState::Disconnecting
                | TunnelState::Error { .. } => None,
            }),
            main,
            main_enabled: *state != TunnelState::Disconnecting,
            disconnect,
            quick: match main {
                Action::AddProxies => None,
                Action::RaiseCap => Some(Action::Disconnect),
                main => Some(main),
            },
        }
    }
}

type Text = (Look, String, Vec<String>);

fn blocking(state: &TunnelState) -> Text {
    match state {
        TunnelState::Connecting { mode, stage, .. } => (
            Look::Connecting,
            label(Look::Connecting),
            vec![
                progress(*mode, *stage),
                "The internet is blocked until the connection is ready.".to_owned(),
            ],
        ),
        TunnelState::Blocked { reason, .. } => {
            let mut lines = vec![
                "The internet is blocked on this device until Ekorre reconnects or you \
                 disconnect."
                    .to_owned(),
                sentence(&reason.to_string()),
            ];
            lines.extend(advice(reason).map(str::to_owned));
            (Look::Blocked, label(Look::Blocked), lines)
        }
        TunnelState::Disconnected { .. } => (
            Look::Disconnected,
            label(Look::Disconnected),
            vec!["The internet is blocked on this device until you connect.".to_owned()],
        ),
        _ => (
            Look::Blocked,
            label(Look::Blocked),
            vec!["The internet is blocked on this device.".to_owned()],
        ),
    }
}

fn unprotected(state: &TunnelState) -> Text {
    match state {
        TunnelState::Disconnected {
            resume: Some(_), ..
        } => (
            Look::Disconnected,
            "Sign in to Wi-Fi".to_owned(),
            // The countdown says it all, together with how long it lasts.
            vec![],
        ),
        TunnelState::Disconnected { .. } => (Look::Disconnected, label(Look::Disconnected), vec![]),
        TunnelState::Connecting { mode, stage, .. } => (
            Look::Connecting,
            label(Look::Connecting),
            vec![
                progress(*mode, *stage),
                match mode {
                    Mode::Tunnel => "This device is not protected yet.",
                    // This mode has no kill switch, so direct traffic must stay explicit.
                    Mode::SystemProxy => {
                        "Apps may connect directly until the system proxy is ready."
                    }
                }
                .to_owned(),
            ],
        ),
        TunnelState::Disconnecting => (
            Look::Connecting,
            "Disconnecting".to_owned(),
            // The state does not say which mode ends, so this must be true in both.
            vec!["Websites may see your public IP address.".to_owned()],
        ),
        // Only system-proxy mode gets here. It has no firewall, so "blocked" would be a lie.
        TunnelState::Blocked { reason, .. } => {
            let mut lines = vec![
                "Apps that use the system proxy cannot connect. Other apps connect directly."
                    .to_owned(),
                sentence(&reason.to_string()),
            ];
            lines.extend(advice(reason).map(str::to_owned));
            // There is no firewall to open here, so there is no button that would say it.
            if may_be_a_login_page(reason) {
                lines.push("On hotel or airport Wi-Fi, sign in to the network first.".to_owned());
            }
            (Look::Disconnected, "The proxy failed".to_owned(), lines)
        }
        TunnelState::Error { reason } => (
            Look::Blocked,
            "Not protected".to_owned(),
            vec![
                "Websites may see your public IP address.".to_owned(),
                sentence(&reason.to_string()),
                match reason {
                    ErrorReason::FirewallFailed { .. } => {
                        "Try again. If it fails again, restart the computer.".to_owned()
                    }
                    ErrorReason::ConfigUnreadable { .. }
                    | ErrorReason::SecretStoreFailed { .. } => {
                        "Repair the file, then restart the Ekorre service.".to_owned()
                    }
                },
            ],
        ),
        // The daemon derives protection from the state, so this pair does not occur. If it ever
        // does, the weaker of the two claims is the safe one to show.
        TunnelState::Connected { .. } => (
            Look::Disconnected,
            "Not protected".to_owned(),
            vec!["The Ekorre service reports no protection.".to_owned()],
        ),
    }
}

fn label(look: Look) -> String {
    theme()
        .status(look)
        .map(|status| status.label.clone())
        .unwrap_or_default()
}

/// System-proxy mode has neither a firewall nor a tunnel, so its steps have other names.
fn progress(mode: Mode, stage: ConnectStage) -> String {
    match (stage, mode) {
        (ConnectStage::Blocking, Mode::Tunnel) => "Blocking other traffic.",
        (ConnectStage::Blocking, Mode::SystemProxy) => "Getting ready.",
        (ConnectStage::ResolvingGateway, _) => "Finding the proxy.",
        (ConnectStage::StartingTunnel, Mode::Tunnel) => "Starting the tunnel.",
        (ConnectStage::StartingTunnel, Mode::SystemProxy) => "Starting the local proxy.",
        (ConnectStage::CheckingExit, _) => "Checking the exit address.",
    }
    .to_owned()
}

fn quarters(stage: ConnectStage) -> u8 {
    match stage {
        ConnectStage::Blocking => 1,
        ConnectStage::ResolvingGateway => 2,
        ConnectStage::StartingTunnel => 3,
        ConnectStage::CheckingExit => 4,
    }
}

/// What the user can do, where the reason alone does not say it.
fn advice(reason: &BlockReason) -> Option<&'static str> {
    match reason {
        BlockReason::Offline => Some("Ekorre reconnects when the network returns."),
        BlockReason::UpstreamFailed {
            failure: UpstreamFailure::AuthRejected,
        } => Some("Check the username and password, or remove and re-add the proxy."),
        _ => None,
    }
}

/// A network that wants a login page first looks exactly like a proxy that does not answer.
fn may_be_a_login_page(reason: &BlockReason) -> bool {
    matches!(
        reason,
        BlockReason::Offline
            | BlockReason::UpstreamFailed {
                failure: UpstreamFailure::GatewayUnresolved
                    | UpstreamFailure::Unreachable
                    | UpstreamFailure::Timeout
            }
    )
}

/// The main button, and where "Disconnect" goes when it is not that one.
fn main_buttons(state: &TunnelState, chosen: Option<CountryCode>) -> (Action, Option<Second>) {
    match state {
        TunnelState::Disconnected { resume: None, .. } => {
            (chosen.map_or(Action::AddProxies, Action::Connect), None)
        }
        TunnelState::Disconnected {
            resume: Some(resume),
            ..
        } => (Action::Reconnect(resume.country), Some(Second::Below)),
        TunnelState::Connecting { .. } => (Action::Cancel, None),
        TunnelState::Connected { .. } | TunnelState::Disconnecting => (Action::Disconnect, None),
        TunnelState::Blocked {
            country, reason, ..
        } => match reason {
            // Another country is the way out, and the row above leads there.
            BlockReason::NoProxyForCountry => (Action::Disconnect, None),
            BlockReason::DataCapReached
            | BlockReason::UpstreamFailed {
                failure: UpstreamFailure::DataCapReached,
            } => (Action::RaiseCap, Some(Second::Beside)),
            _ => (Action::Retry(*country), Some(Second::Beside)),
        },
        TunnelState::Error { reason } => match (reason, chosen) {
            (ErrorReason::FirewallFailed { .. }, Some(country)) => {
                (Action::Retry(country), Some(Second::Beside))
            }
            // The daemon refuses to connect until it can read its files again.
            _ => (Action::Disconnect, None),
        },
    }
}

/// The mask on the face means that Ekorre covers this device, so it comes off whenever nothing is
/// protected: after an error, and in system-proxy mode when the proxy failed, because other apps go
/// online directly. While Ekorre connects it is off too. The window lets it hang above the head
/// then, and it comes down onto the face only when this function says so.
fn logo(status: &Status) -> Logo {
    let is_on = match status.state {
        TunnelState::Disconnected { .. } | TunnelState::Connecting { .. } => false,
        _ => status.protection != Protection::None,
    };
    if is_on { Logo::On } else { Logo::Off }
}

fn tray_mark(status: &Status) -> TrayMark {
    match (&status.state, status.protection) {
        (TunnelState::Disconnected { .. }, _) => TrayMark::Off,
        (TunnelState::Connecting { .. } | TunnelState::Disconnecting, _) => TrayMark::Connecting,
        (TunnelState::Blocked { .. } | TunnelState::Error { .. }, _)
        | (TunnelState::Connected { .. }, Protection::Blocking) => TrayMark::Blocked,
        (
            TunnelState::Connected { .. },
            Protection::FullDevice | Protection::ProxyAwareAppsOnly,
        ) => TrayMark::On,
        (TunnelState::Connected { .. }, Protection::None) => TrayMark::Off,
    }
}

fn countdown(status: &Status, now: UnixMillis) -> Option<String> {
    match (&status.state, status.protection) {
        (
            TunnelState::Disconnected {
                resume: Some(resume),
                ..
            },
            Protection::None,
        ) => Some(format!(
            "Web traffic and DNS bypass your proxy for {}. Then Ekorre reconnects to {}.",
            time_left(resume.at, now),
            resume.country.name()
        )),
        (TunnelState::Blocked { retry_at, .. }, Protection::Blocking | Protection::None) => {
            retry_at.map(|at| next_try(at, now))
        }
        _ => None,
    }
}

/// The time that the banner counts down to, if any.
pub fn deadline(state: &TunnelState) -> Option<UnixMillis> {
    match state {
        TunnelState::Disconnected { resume, .. } => resume.map(|resume| resume.at),
        TunnelState::Blocked { retry_at, .. } => *retry_at,
        _ => None,
    }
}

fn next_try(at: UnixMillis, now: UnixMillis) -> String {
    match at.0.saturating_sub(now.0).div_ceil(1000) {
        0 => "Trying again now.".to_owned(),
        1 => "Next try in 1 second.".to_owned(),
        seconds => format!("Next try in {seconds} seconds."),
    }
}

fn time_left(at: UnixMillis, now: UnixMillis) -> String {
    match at.0.saturating_sub(now.0).div_ceil(1000) {
        seconds @ 0..=59 => format!("{seconds} more seconds"),
        60 => "1 more minute".to_owned(),
        seconds => format!("{} more minutes", seconds.div_ceil(60)),
    }
}

#[cfg(test)]
mod tests;
