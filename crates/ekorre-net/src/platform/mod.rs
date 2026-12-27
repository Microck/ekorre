//! The seam between the daemon and the operating system.

use std::{
    io,
    net::{IpAddr, SocketAddr},
};

use tokio::{net::TcpStream, sync::broadcast};

mod common;
mod vpn;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

pub(crate) use common::host_prefix;
#[cfg(target_os = "linux")]
pub use linux::Linux as System;
#[cfg(target_os = "macos")]
pub use macos::MacOs as System;
#[cfg(windows)]
pub use windows::Windows as System;

/// What the firewall lets out of the machine. Each value is a complete policy.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FirewallPolicy {
    /// Ekorre changes nothing.
    Open,
    /// Every policy except `Open` also admits the daemon's own lookups to `system_resolvers()`.
    /// When `tunnel` is `Some`, the daemon's own packets are still kept out of that interface so
    /// lookups never reach virtual DNS while a tunnel stays open during a reconnect.
    Block {
        upstreams: Vec<IpAddr>,
        lan: bool,
        tunnel: Option<String>,
    },
    Tunnel {
        interface: String,
        upstreams: Vec<IpAddr>,
        lan: bool,
        /// Without it, UDP fails at once, and a browser turns from QUIC to TCP.
        allow_udp: bool,
    },
    /// Direct DNS, and TCP to ports 80, 443, 8080 and 8443. Nothing else.
    SignIn,
}

impl FirewallPolicy {
    /// A block while no proxy is chosen, so not even the daemon reaches one.
    pub fn block(lan: bool) -> Self {
        Self::Block {
            upstreams: Vec::new(),
            lan,
            tunnel: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlatformEvent {
    Woke,
    RouteChanged,
    Offline,
    Online,
    /// Another VPN is active, for example "Tailscale".
    VpnConflict(String),
}

/// The person whose desktop proxy setting changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionUser(pub UserId);

/// A user ID on Unix and a SID on Windows.
#[cfg(unix)]
pub type UserId = u32;
#[cfg(windows)]
pub type UserId = String;

/// `detail` names an operation and never an address, because clients and the log show it.
#[derive(Debug, thiserror::Error)]
pub enum PlatformError {
    #[error("{0}")]
    Failed(String),
    #[error("this system does not support it")]
    Unsupported,
}

impl PlatformError {
    /// `operation` completes the sentence "could not ...".
    pub(crate) fn during(
        operation: &'static str,
    ) -> impl Fn(&(dyn std::error::Error + 'static)) -> Self {
        move |error| {
            // An I/O error has a safe text of its own. The text of others may quote an address.
            match error.downcast_ref::<io::Error>() {
                Some(error) => Self::Failed(format!("could not {operation}: {}", error.kind())),
                None => Self::Failed(format!("could not {operation}")),
            }
        }
    }
}

/// An open TUN device paired with the interface name the firewall rules match against.
pub struct TunnelDevice {
    pub device: tun::AsyncDevice,
    pub interface: String,
}

/// Everything that needs privileges. The daemon calls it from one task, one call at a time, except
/// for `mark`, `system_resolvers` and `events`.
pub trait PlatformNetwork: Send + Sync + 'static {
    /// Replaces the whole policy in one step. On failure the previous policy stays.
    fn apply_firewall(
        &self,
        policy: &FirewallPolicy,
    ) -> impl Future<Output = Result<(), PlatformError>> + Send;

    /// Whether a policy from an earlier run or from the boot unit is still loaded.
    fn is_firewall_loaded(&self) -> impl Future<Output = bool> + Send;

    /// Blocks from the next boot on, before the daemon starts. `lan` keeps local traffic going, so
    /// that a network folder still mounts. Unsupported on macOS.
    fn set_boot_block(
        &self,
        enabled: bool,
        lan: bool,
    ) -> impl Future<Output = Result<(), PlatformError>> + Send;

    /// Routes these addresses around the tunnel. Replaces the previous set.
    fn pin_upstreams(
        &self,
        upstreams: &[IpAddr],
    ) -> impl Future<Output = Result<(), PlatformError>> + Send;

    /// Creates the TUN device, its addresses, routes and DNS.
    fn open_tunnel(&self) -> impl Future<Output = Result<TunnelDevice, PlatformError>> + Send;

    /// Restores routes and DNS, also those left by an earlier run. Safe to call twice.
    fn close_tunnel(&self) -> impl Future<Output = Result<(), PlatformError>> + Send;

    /// Identifies a socket as the daemon's own before it connects.
    fn mark(&self, socket: &socket2::Socket) -> io::Result<()>;

    /// Connects as any other program does: without a mark, and with the lookup of the system. So
    /// the firewall treats the socket like theirs.
    fn dial_direct(
        &self,
        host: &str,
        port: u16,
    ) -> impl Future<Output = io::Result<TcpStream>> + Send {
        TcpStream::connect((host, port))
    }

    /// `None` restores the user's previous setting, also one saved by an earlier run.
    fn set_system_proxy(
        &self,
        user: &SessionUser,
        proxy: Option<SocketAddr>,
    ) -> impl Future<Output = Result<(), PlatformError>> + Send;

    /// Resolvers in use before the tunnel opened.
    fn system_resolvers(&self) -> Vec<IpAddr>;

    fn events(&self) -> broadcast::Receiver<PlatformEvent>;
}
