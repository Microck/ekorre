//! Linux: `nftables`, netlink and, where it runs, `systemd-resolved`.

mod desktop;
mod dns;
mod events;
mod firewall;
mod routes;

use std::{
    fs, io,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Once,
        atomic::{AtomicBool, Ordering},
    },
};

use tokio::sync::broadcast;
use tun::AbstractDevice;

use super::{
    FirewallPolicy, PlatformError, PlatformEvent, PlatformNetwork, SessionUser, TunnelDevice,
    common::{TUNNEL_ADDRESS4, TUNNEL_ADDRESS6, TUNNEL_GATEWAY4},
};
use crate::{engine::MTU, private_file::write_private_file};

const INTERFACE: &str = "ekorre0";

/// "ekor" on the daemon's sockets. The firewall reads it, and no route does: a mark in the routing
/// policy breaks under `rp_filter=1`. An ordinary program may not set it.
const MARK: u32 = 0x656b_6f72;

pub struct Linux {
    routes: routes::Routes,
    dns: dns::Dns,
    desktop: desktop::DesktopProxy,
    /// `ekorre-boot-block.service` loads this file before the network starts.
    boot_rules: PathBuf,
    /// Whether the kernel should hold a table of Ekorre now.
    expects_rules: Arc<AtomicBool>,
    events: broadcast::Sender<PlatformEvent>,
    watching: Once,
}

impl Linux {
    /// Needs a tokio runtime. `state_dir` keeps what must be undone after a crash.
    pub fn new(state_dir: &Path) -> Result<Self, PlatformError> {
        let (connection, handle, _) = rtnetlink::new_connection()
            .map_err(|error| PlatformError::during("open netlink")(&error))?;
        tokio::spawn(connection);
        Ok(Self {
            routes: routes::Routes(handle),
            dns: dns::Dns::new(state_dir),
            desktop: desktop::DesktopProxy::new(state_dir),
            boot_rules: state_dir.join("boot.nft"),
            expects_rules: Arc::default(),
            events: broadcast::Sender::new(16),
            watching: Once::new(),
        })
    }
}

impl PlatformNetwork for Linux {
    async fn apply_firewall(&self, policy: &FirewallPolicy) -> Result<(), PlatformError> {
        let expects = *policy != FirewallPolicy::Open;
        let previous = self.expects_rules.load(Ordering::SeqCst);
        if !expects {
            // Clear before removing the table so `watch_rules` does not race a normal disconnect.
            self.expects_rules.store(false, Ordering::SeqCst);
        }
        let rules = firewall::ruleset(policy, &self.system_resolvers())?;
        if let Err(error) = firewall::load(&rules).await {
            self.expects_rules.store(previous, Ordering::SeqCst);
            return Err(error);
        }
        self.expects_rules.store(expects, Ordering::SeqCst);
        Ok(())
    }

    async fn is_firewall_loaded(&self) -> bool {
        firewall::is_loaded().await
    }

    async fn set_boot_block(&self, enabled: bool, lan: bool) -> Result<(), PlatformError> {
        let changed = if enabled {
            let rules = firewall::ruleset(&FirewallPolicy::block(lan), &[])?;
            write_private_file(&self.boot_rules, rules.as_bytes())
        } else {
            match fs::remove_file(&self.boot_rules) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            }
        };
        changed.map_err(|error| PlatformError::during("change the boot rules")(&error))
    }

    async fn pin_upstreams(&self, upstreams: &[IpAddr]) -> Result<(), PlatformError> {
        self.routes
            .pin(upstreams)
            .await
            .map_err(|error| PlatformError::during("pin the route to the proxy")(&error))
    }

    async fn open_tunnel(&self) -> Result<TunnelDevice, PlatformError> {
        let mut settings = tun::configure();
        settings.tun_name(INTERFACE).mtu(MTU);
        // Netlink sets the addresses below, for both families in the same way.
        settings.platform_config(|platform| {
            platform.ensure_root_privileges(false);
        });
        let device = tun::create_as_async(&settings)
            .map_err(|error| PlatformError::during("create the tunnel device")(&error))?;
        let index = device
            .tun_index()
            .map_err(|error| PlatformError::during("find the tunnel device")(&error))?;
        // The routes go first. Names that resolve before them would have nowhere to go.
        self.routes
            .fill_tunnel(index.unsigned_abs())
            .await
            .map_err(|error| PlatformError::during("route traffic into the tunnel")(&error))?;
        self.dns
            .point_at_tunnel(index)
            .await
            .map_err(|error| PlatformError::during("change the DNS settings")(&error))?;
        Ok(TunnelDevice {
            device,
            interface: INTERFACE.to_owned(),
        })
    }

    async fn close_tunnel(&self) -> Result<(), PlatformError> {
        // The kernel removes the addresses and routes of the device together with it.
        self.dns
            .restore()
            .map_err(|error| PlatformError::during("restore the DNS settings")(&error))
    }

    fn mark(&self, socket: &socket2::Socket) -> io::Result<()> {
        socket.set_mark(MARK)
    }

    async fn set_system_proxy(
        &self,
        user: &SessionUser,
        proxy: Option<SocketAddr>,
    ) -> Result<(), PlatformError> {
        match proxy {
            Some(proxy) => self.desktop.set(user, proxy).await,
            None => self.desktop.restore().await,
        }
    }

    fn system_resolvers(&self) -> Vec<IpAddr> {
        self.dns.network_resolvers()
    }

    fn events(&self) -> broadcast::Receiver<PlatformEvent> {
        let receiver = self.events.subscribe();
        // From here on, so that the first subscriber hears about a VPN that is already up.
        self.watching.call_once(|| {
            tokio::spawn(events::watch_network(
                self.routes.clone(),
                self.events.clone(),
            ));
            tokio::spawn(events::watch_sleep(self.events.clone()));
            let expects_rules = Arc::clone(&self.expects_rules);
            tokio::spawn(events::watch_rules(expects_rules, self.events.clone()));
        });
        receiver
    }
}
