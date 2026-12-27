//! Everything that touches the network: connections through proxies, the local proxy server, the
//! packet engine, and the firewall and routes of each operating system.
//!
//! `docs/ARCHITECTURE.md`, section 6, is the contract.

#[cfg(feature = "testing")]
extern crate self as ekorre_net;

mod base64;
mod connector;
mod dialer;
mod engine;
mod exit_check;
mod firewall_plan;
mod handshake;
mod http;
mod loopback;
mod meter;
mod platform;
mod private_file;
mod probe;
mod releases;
mod socks5;
#[cfg(feature = "testing")]
#[path = "../tests/support/mod.rs"]
pub mod testing;

pub use connector::{
    ConnectError, Connector, ProxiedStream, ProxiedUdp, Report, Scope, Target, platform_tls,
};
pub use dialer::Dialer;
pub use engine::{Engine, MTU};
pub use loopback::{Access, LoopbackServer};
pub use meter::Meter;
pub use platform::{
    FirewallPolicy, PlatformError, PlatformEvent, PlatformNetwork, SessionUser, System,
    TunnelDevice, UserId, is_valid_windows_sid,
};
pub use private_file::write_private_file;
pub use probe::ProbeRequest;
pub use releases::Road;
pub use rustls::ClientConfig as TlsConfig;
