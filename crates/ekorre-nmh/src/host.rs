//! Relays the messages of `ekorre_core::nmh` between one extension and the daemon.
//!
//! The extension can ask for countries and leases, and nothing else. `ExtensionRequest` has no
//! field that could hold a proxy password, and it rejects unknown fields, so a message that carries
//! one ends the connection before anything reaches the daemon.

use std::{
    ffi::OsString,
    io::{ErrorKind, Read, Write},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use ekorre_core::{
    FrameError, TunnelState,
    ipc::{Client, ClientError, ErrorCode, Event, Events, IpcAddress, IpcError, Status},
    nmh::{
        self, DesktopStatus, ExtensionMessage, ExtensionRequest, HostEvent, HostMessage,
        HostOutcome, HostResponse, NMH_PROTOCOL_VERSION,
    },
};

use crate::install::ExtensionIds;

/// The extension that a browser says it started this program for.
#[derive(Debug, PartialEq, Eq)]
pub enum Caller {
    Chromium(String),
    Firefox(String),
}

impl Caller {
    /// Chromium passes the origin first, and on Windows a window handle after it. Firefox passes
    /// the path of the manifest and then the add-on ID. A person's command line looks like neither.
    pub fn from_arguments(arguments: &[OsString]) -> Option<Self> {
        let first = arguments.first()?.to_str()?;
        if let Some(origin) = first.strip_prefix("chrome-extension://") {
            return Some(Self::Chromium(origin.trim_end_matches('/').to_owned()));
        }
        match arguments {
            [manifest, id] if manifest.to_str()?.ends_with(".json") => {
                Some(Self::Firefox(id.to_str()?.to_owned()))
            }
            _ => None,
        }
    }

    pub fn is_known(&self, ids: &ExtensionIds) -> bool {
        match self {
            Self::Chromium(id) => ids.chromium.contains(id),
            Self::Firefox(id) => ids.firefox.contains(id),
        }
    }
}

/// Answers the extension until the browser closes `input`. Dropping the session on return closes
/// the daemon connection, and that ends every lease.
pub fn serve(
    mut input: impl Read,
    output: impl Write + Send + 'static,
    address: &IpcAddress,
) -> Result<(), FrameError> {
    let browser = Browser(Arc::new(Mutex::new(output)));
    let mut session: Option<Session> = None;
    while let Some(ExtensionMessage { id, request }) = nmh::read_message(&mut input)? {
        let outcome = match (request, &session) {
            (ExtensionRequest::Hello { protocol }, _) => {
                if protocol != NMH_PROTOCOL_VERSION {
                    Err(ipc_error(
                        ErrorCode::ProtocolMismatch,
                        "The extension and the desktop app have different versions. Update both.",
                    ))
                } else {
                    // The extension repeats `hello` to reach a daemon that has come back. End the
                    // old session only after validating the protocol so a bad Hello cannot kill an
                    // active session and its leases.
                    drop(session.take());
                    match Session::open(protocol, address) {
                        Ok((opened, events, desktop)) => {
                            let welcome = HostResponse::Welcome {
                                protocol: NMH_PROTOCOL_VERSION,
                                desktop,
                            };
                            browser.reply(id, HostOutcome::Ok(welcome))?;
                            // Only now, because events must follow the reply.
                            browser.forward(events, desktop, Arc::clone(&opened.closing));
                            session = Some(opened);
                            continue;
                        }
                        Err(error) => Err(error),
                    }
                }
            }
            (_, None) => Err(ipc_error(
                ErrorCode::InvalidRequest,
                "The first message must be hello.",
            )),
            (ExtensionRequest::ListCountries {}, Some(session)) => session
                .client
                .list_countries()
                // The extension offers countries by name, so it has no use for the unknown group. It
                // starts with the first, which must be one that the user named.
                .map(|mut entries| {
                    entries.sort_by_key(|entry| entry.on_request);
                    HostResponse::Countries {
                        countries: entries.iter().filter_map(|entry| entry.country).collect(),
                    }
                })
                .map_err(describe),
            (ExtensionRequest::OpenLease { country }, Some(session)) => session
                .client
                .open_lease(country)
                .map(|lease| HostResponse::Lease { lease })
                .map_err(describe),
            (ExtensionRequest::CloseLease { lease }, Some(session)) => session
                .client
                .close_lease(lease)
                .map(|()| HostResponse::Done)
                .map_err(describe),
        };
        browser.reply(id, outcome.map_or_else(HostOutcome::Error, HostOutcome::Ok))?;
    }
    Ok(())
}

/// One connection to the daemon. Its leases live as long as it does.
struct Session {
    client: Client,
    /// Tells the event thread that the connection ended on purpose.
    closing: Arc<AtomicBool>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
    }
}

impl Session {
    fn open(
        protocol: u32,
        address: &IpcAddress,
    ) -> Result<(Self, Events, DesktopStatus), IpcError> {
        if protocol != NMH_PROTOCOL_VERSION {
            return Err(ipc_error(
                ErrorCode::ProtocolMismatch,
                "The extension and the desktop app have different versions. Update both.",
            ));
        }
        let (client, mut events) = Client::connect(address).map_err(describe)?;
        client.subscribe().map_err(describe)?;
        // Drop any event received on the wire before the `GetStatus` reply so stale pre-Welcome
        // state cannot overwrite the snapshot delivered in `Welcome`.
        let desktop = desktop_status(&client.status_synced(&mut events).map_err(describe)?);
        let session = Self {
            client,
            closing: Arc::new(AtomicBool::new(false)),
        };
        Ok((session, events, desktop))
    }
}

/// The browser's end of stdout. Replies and events come from two threads.
struct Browser<W>(Arc<Mutex<W>>);

impl<W: Write + Send + 'static> Browser<W> {
    fn send(output: &Mutex<W>, message: &HostMessage) -> Result<(), FrameError> {
        let mut output = output.lock().unwrap_or_else(PoisonError::into_inner);
        nmh::write_message(&mut *output, message)
    }

    fn reply(&self, id: u64, outcome: HostOutcome) -> Result<(), FrameError> {
        Self::send(&self.0, &HostMessage::Response { id, outcome })
    }

    /// Reports each change of `DesktopStatus`, each lease that ends, and the loss of the daemon.
    fn forward(&self, events: Events, mut last: DesktopStatus, closing: Arc<AtomicBool>) {
        let output = Arc::clone(&self.0);
        thread::spawn(move || {
            // A failed write means that the browser is gone, and `serve` sees that as well.
            let send = |event| Self::send(&output, &HostMessage::Event { event });
            for event in events {
                match event {
                    Event::StatusChanged { status } => {
                        let desktop = desktop_status(&status);
                        if desktop != last {
                            last = desktop;
                            let _ = send(HostEvent::DesktopChanged { desktop });
                        }
                    }
                    // The extension knows which lease is its own.
                    Event::LeaseEnded { lease } => drop(send(HostEvent::LeaseEnded { lease })),
                    _ => {}
                }
            }
            if !closing.load(Ordering::Acquire) {
                let _ = send(HostEvent::DaemonLost);
            }
        });
    }
}

fn desktop_status(status: &Status) -> DesktopStatus {
    DesktopStatus {
        protection: status.protection,
        country: match status.state {
            TunnelState::Connected { country, .. } => Some(country),
            _ => None,
        },
        seen: status.state.disputed_country(),
    }
}

/// Only a refusal says that this user may not connect. A connection that ends, or a reply that makes
/// no sense, has another cause and needs another remedy.
fn describe(error: ClientError) -> IpcError {
    match error {
        ClientError::Refused(error) => error,
        ClientError::Unreachable(error) if error.kind() == ErrorKind::PermissionDenied => {
            ipc_error(
                ErrorCode::Forbidden,
                "This account is not authorized to control the Ekorre desktop service.",
            )
        }
        ClientError::Unreachable(_) => ipc_error(
            ErrorCode::Internal,
            "The Ekorre desktop service is not running.",
        ),
        ClientError::Disconnected => ipc_error(
            ErrorCode::Internal,
            "The Ekorre desktop service closed the connection unexpectedly.",
        ),
        ClientError::UnexpectedReply => ipc_error(
            ErrorCode::Internal,
            "The Ekorre desktop service sent an unexpected reply. Reinstall Ekorre.",
        ),
        ClientError::TooLong => ipc_error(ErrorCode::InvalidRequest, "The request is too long."),
    }
}

fn ipc_error(code: ErrorCode, message: &str) -> IpcError {
    IpcError {
        code,
        message: message.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(arguments: &[&str]) -> Option<Caller> {
        Caller::from_arguments(&arguments.iter().map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn each_browser_family_names_its_extension_in_its_own_way() {
        let chromium = Some(Caller::Chromium("abcdefghijklmnopabcdefghijklmnop".into()));
        let origin = "chrome-extension://abcdefghijklmnopabcdefghijklmnop/";
        assert_eq!(caller(&[origin]), chromium);
        assert_eq!(caller(&[origin, "--parent-window=0"]), chromium);
        assert_eq!(
            caller(&[
                "/home/ada/.mozilla/native-messaging-hosts/dev.micr.ekorre.json",
                "ekorre@micr.dev"
            ]),
            Some(Caller::Firefox("ekorre@micr.dev".into()))
        );
    }

    #[test]
    fn a_persons_command_line_is_not_a_browser() {
        for arguments in [
            &[][..],
            &["install"],
            &["status", "--system"],
            &["install", "--browser", "firefox"],
        ] {
            assert_eq!(caller(arguments), None, "{arguments:?}");
        }
    }

    #[test]
    fn only_a_refusal_says_that_the_user_may_not_connect() {
        let forbidden = ipc_error(ErrorCode::Forbidden, "This user may not control Ekorre.");
        let denied = ClientError::Unreachable(ErrorKind::PermissionDenied.into());
        assert_eq!(describe(ClientError::Refused(forbidden.clone())), forbidden);
        assert_eq!(describe(denied).code, ErrorCode::Forbidden);

        for (error, words) in [
            (
                ClientError::Unreachable(ErrorKind::NotFound.into()),
                "is not running",
            ),
            (
                ClientError::Disconnected,
                "closed the connection unexpectedly",
            ),
            (ClientError::UnexpectedReply, "Reinstall Ekorre"),
        ] {
            let described = describe(error);
            assert_eq!(described.code, ErrorCode::Internal, "{described}");
            assert!(described.message.contains(words), "{described}");
        }
    }

    #[test]
    fn only_listed_extensions_are_known() {
        let ids = ExtensionIds::with(vec![], vec!["dev@example.com".into()]);
        assert!(Caller::Firefox("ekorre@micr.dev".into()).is_known(&ids));
        assert!(Caller::Firefox("dev@example.com".into()).is_known(&ids));
        assert!(!Caller::Firefox("other@example.com".into()).is_known(&ids));
        assert!(!Caller::Chromium("ekorre@micr.dev".into()).is_known(&ids));
    }
}
