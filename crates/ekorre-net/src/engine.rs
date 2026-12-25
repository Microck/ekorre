//! Turns the packets of the TUN device into connections to the loopback server.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use ekorre_core::Credentials;
use tokio::task::JoinHandle;
use tun2proxy::{ArgDns, Args, CancellationToken, ProxyParameters, ProxyType, UserKey};

use crate::platform::TunnelDevice;

/// Must match the MTU that the platform gives the device.
pub const MTU: u16 = 1500;

/// Answers MX, TXT and SRV lookups, over TCP and through the proxy. Address lookups never leave
/// the machine: the engine invents an address and gives the proxy the name.
const DNS_SERVER: IpAddr = IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9));

/// The default of 200 is too low for a whole device. The service definition allows the six file
/// descriptors that each session can use.
const MAX_SESSIONS: usize = 8192;

/// `tun2proxy`, running until [`Engine::stop`] or until the device fails.
pub struct Engine {
    interface: String,
    token: CancellationToken,
    run: JoinHandle<()>,
}

impl Engine {
    /// `server` and `login` belong to a [`crate::LoopbackServer`].
    pub fn start(tunnel: TunnelDevice, server: SocketAddr, login: &Credentials) -> Self {
        let TunnelDevice { device, interface } = tunnel;
        let login = UserKey::new(&login.username, login.password.expose());
        let args = Args {
            proxy: ProxyParameters::new(ProxyType::Socks5, Some(server.into()), Some(login)),
            dns: ArgDns::Virtual,
            dns_addr: DNS_SERVER,
            // The platform module owns the routes. The default would change them outside Linux.
            setup: false,
            ipv6_enabled: true,
            max_sessions: MAX_SESSIONS,
            ..Args::default()
        };
        let token = CancellationToken::new();
        let run = tun2proxy::run(device, MTU, args, token.clone());
        Self {
            interface,
            token,
            // Its result says nothing useful: every end before `stop` is a failure.
            run: tokio::spawn(async move { drop(run.await) }),
        }
    }

    /// The name of the device, for the firewall. macOS picks it.
    pub fn interface(&self) -> &str {
        &self.interface
    }

    /// Waits until the engine ends by itself. Dropping the future loses nothing.
    pub async fn ended(&mut self) {
        // An error here is a panic inside the engine, which also ends it.
        let _ = (&mut self.run).await;
    }

    /// Stops the engine and closes its device.
    pub async fn stop(mut self) {
        self.token.cancel();
        if !self.run.is_finished() {
            self.ended().await;
        }
    }
}

/// A forgotten engine must not keep the device open.
impl Drop for Engine {
    fn drop(&mut self) {
        self.token.cancel();
    }
}
