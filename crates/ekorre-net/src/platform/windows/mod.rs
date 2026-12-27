//! Windows: the Windows Filtering Platform, Wintun and the WinINET proxy setting.
//!
//! See section 6.6 of the architecture.

mod ffi;
mod firewall;

use std::{
    env, fs, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Mutex, Once, PoisonError},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{
    process::Command,
    sync::{broadcast, mpsc},
    time::timeout,
};
use tracing::warn;
use tun::AbstractDeviceExt;

use super::{
    FirewallPolicy, PlatformError, PlatformEvent, PlatformNetwork, SessionUser, TunnelDevice,
    common::{
        TUNNEL_ADDRESS4, TUNNEL_ADDRESS6, TUNNEL_GATEWAY4, host_prefix, network_resolvers,
        output_of, save_settings, saved_settings, uplink_event,
    },
    vpn::{self, KnownVpns},
};
use crate::{engine::MTU, private_file::write_private_file};

const INTERFACE: &str = "ekorre0";
/// Fixed, so that Windows sees one network adapter and not a new one for every connection.
const ADAPTER: u128 = 0x9f3a_60c1_52e4_4d0f_b7a6_656b_6f72_7265;

/// One host route Ekorre added, saved with its original interface and next hop so removal still
/// matches after a gateway change or while offline.
#[derive(Serialize, Deserialize)]
struct PinnedRoute {
    ip: IpAddr,
    way: ffi::WayOut,
}

pub struct Windows {
    pinned: PathBuf,
    /// Exists while the boot block is on, and says whether it lets local traffic through.
    boot_block: PathBuf,
    /// The firewall settings of WSL that Ekorre changed.
    guest_block: PathBuf,
    /// The proxy of the user from before Ekorre changed it.
    saved_proxy: PathBuf,
    /// The policy in force and the identifier of the open tunnel.
    firewall: Mutex<(FirewallPolicy, Option<u64>)>,
    events: broadcast::Sender<PlatformEvent>,
    watching: Once,
}

impl Windows {
    pub fn new(state_dir: &Path) -> Result<Self, PlatformError> {
        Ok(Self {
            pinned: state_dir.join("pinned-routes.json"),
            boot_block: state_dir.join("boot-block"),
            guest_block: state_dir.join("guest-block"),
            saved_proxy: state_dir.join("system-proxy.json"),
            firewall: Mutex::new((FirewallPolicy::Open, None)),
            events: broadcast::Sender::new(16),
            watching: Once::new(),
        })
    }

    /// The service control handler calls this, because Windows reports sleep only there.
    pub fn woke(&self) {
        let _ = self.events.send(PlatformEvent::Woke);
    }

    fn load_firewall(&self, policy: FirewallPolicy, tunnel: Option<u64>) -> io::Result<()> {
        let mut current = self.firewall.lock().unwrap_or_else(PoisonError::into_inner);
        let boot_block = match fs::read(&self.boot_block) {
            Ok(marker) => Some(FirewallPolicy::block(marker == b"lan")),
            Err(_) => None,
        };
        let resolvers = self.system_resolvers();
        firewall::load(&policy, &resolvers, tunnel, boot_block.as_ref())?;
        *current = (policy, tunnel);
        Ok(())
    }

    fn firewall(&self) -> (FirewallPolicy, Option<u64>) {
        let current = self.firewall.lock().unwrap_or_else(PoisonError::into_inner);
        current.clone()
    }
}

impl PlatformNetwork for Windows {
    async fn apply_firewall(&self, policy: &FirewallPolicy) -> Result<(), PlatformError> {
        let (old, tunnel) = self.firewall();
        self.load_firewall(policy.clone(), tunnel)
            .map_err(|error| PlatformError::during("change the firewall")(&error))?;
        // Windows keeps the setting of the guests across restarts of this program and of the
        // computer. `old` knows nothing of an earlier run, so it can save a second block, and it
        // can never show that there is nothing to lift.
        let blocks = *policy != FirewallPolicy::Open;
        if !blocks || old == FirewallPolicy::Open {
            guard_virtual_machines(blocks, &self.guest_block).await;
        }
        Ok(())
    }

    async fn is_firewall_loaded(&self) -> bool {
        let is_loaded = firewall::is_loaded().unwrap_or(false);
        if !is_loaded {
            // A reboot ends the filters and not the setting of the guests, and nothing else would
            // lift that one until the user connects and disconnects.
            guard_virtual_machines(false, &self.guest_block).await;
        }
        is_loaded
    }

    async fn set_boot_block(&self, enabled: bool, lan: bool) -> Result<(), PlatformError> {
        let marker = if enabled {
            write_private_file(&self.boot_block, if lan { b"lan" } else { b"" })
        } else {
            match fs::remove_file(&self.boot_block) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            }
        };
        let (policy, tunnel) = self.firewall();
        marker
            .and_then(|()| self.load_firewall(policy, tunnel))
            .map_err(|error| PlatformError::during("change the boot block")(&error))
    }

    async fn pin_upstreams(&self, upstreams: &[IpAddr]) -> Result<(), PlatformError> {
        let failed = PlatformError::during("pin the route to the proxy");
        let previous: Vec<PinnedRoute> = saved_settings(&self.pinned)
            .ok()
            .flatten()
            .unwrap_or_default();
        for old in previous {
            ffi::remove_route(old.ip, host_prefix(old.ip), old.way);
        }
        let tunnel = self.firewall().1;
        let mut to_pin = Vec::new();
        for ip in upstreams.iter().copied().filter(|ip| !ip.is_loopback()) {
            // Only routes with prefix <= 1 (the default route) lose to Ekorre's `/1` split routes.
            // Specific routes such as a local subnet already bypass the tunnel on their own.
            if let Some((prefix, way)) = ffi::route_for(ip, tunnel)
                && prefix <= 1
            {
                to_pin.push(PinnedRoute { ip, way });
            }
        }
        save_settings(&self.pinned, &to_pin).map_err(|error| failed(&error))?;
        for pinned in to_pin {
            ffi::add_route(pinned.ip, host_prefix(pinned.ip), pinned.way)
                .map_err(|error| failed(&error))?;
        }
        Ok(())
    }

    async fn open_tunnel(&self) -> Result<TunnelDevice, PlatformError> {
        let failed = PlatformError::during("create the tunnel device");
        // The signed library lies beside the program. Windows would also look elsewhere.
        let library = env::current_exe()
            .map_err(|error| failed(&error))?
            .with_file_name("wintun.dll");
        let mut settings = tun::configure();
        settings
            .tun_name(INTERFACE)
            .address(TUNNEL_ADDRESS4)
            .netmask(Ipv4Addr::new(255, 255, 255, 252))
            .mtu(MTU)
            .up();
        settings.platform_config(|platform| {
            platform.device_guid(ADAPTER);
            platform.wintun_file(library);
            platform.dns_servers(&[TUNNEL_GATEWAY4.into()]);
            platform.wait_for_interfaces(true, true, Duration::from_secs(5));
        });
        let device = tun::create_as_async(&settings).map_err(|error| failed(&error))?;
        let tunnel = device.tun_luid();

        let failed = PlatformError::during("route traffic into the tunnel");
        let name = format!("interface={INTERFACE}");
        let address = format!("address={TUNNEL_ADDRESS6}/126");
        let commands: [&[&str]; 3] = [
            &[
                "interface",
                "ipv6",
                "add",
                "address",
                &name,
                &address,
                "store=active",
            ],
            &[
                "interface",
                "ipv4",
                "set",
                "interface",
                &name,
                "metric=1",
                "store=active",
            ],
            &[
                "interface",
                "ipv6",
                "set",
                "interface",
                &name,
                "metric=1",
                "store=active",
            ],
        ];
        for arguments in commands {
            run("netsh.exe", arguments)
                .await
                .map_err(|error| failed(&error))?;
        }
        let halves: [IpAddr; 4] = [
            Ipv4Addr::new(0, 0, 0, 0).into(),
            Ipv4Addr::new(128, 0, 0, 0).into(),
            Ipv6Addr::UNSPECIFIED.into(),
            Ipv6Addr::new(0x8000, 0, 0, 0, 0, 0, 0, 0).into(),
        ];
        for half in halves {
            ffi::add_route(half, 1, ffi::through(tunnel)).map_err(|error| failed(&error))?;
        }
        let mut current = self.firewall.lock().unwrap_or_else(PoisonError::into_inner);
        current.1 = Some(tunnel);
        drop(current);
        Ok(TunnelDevice {
            device,
            interface: INTERFACE.to_owned(),
        })
    }

    async fn close_tunnel(&self) -> Result<(), PlatformError> {
        // Windows removes the addresses, routes and DNS servers together with the adapter.
        let mut current = self.firewall.lock().unwrap_or_else(PoisonError::into_inner);
        current.1 = None;
        Ok(())
    }

    fn mark(&self, _: &socket2::Socket) -> io::Result<()> {
        // The filters recognize the daemon by its program, and the pinned route picks the adapter.
        Ok(())
    }

    async fn set_system_proxy(
        &self,
        user: &SessionUser,
        proxy: Option<SocketAddr>,
    ) -> Result<(), PlatformError> {
        let changed = async {
            restore_proxy(&self.saved_proxy).await?;
            if let Some(proxy) = proxy {
                replace_proxy(&self.saved_proxy, user, proxy).await?;
            }
            ffi::announce_proxy();
            Ok(())
        };
        changed
            .await
            .map_err(|error: io::Error| PlatformError::during("change the desktop proxy")(&error))
    }

    fn system_resolvers(&self) -> Vec<IpAddr> {
        let adapters = ffi::adapters().into_iter();
        let others = adapters.filter(|adapter| adapter.name != INTERFACE);
        network_resolvers(others.flat_map(|adapter| adapter.resolvers))
    }

    fn events(&self) -> broadcast::Receiver<PlatformEvent> {
        let receiver = self.events.subscribe();
        self.watching.call_once(|| {
            tokio::spawn(watch_network(self.events.clone()));
        });
        receiver
    }
}

/// Runs until the process ends.
async fn watch_network(events: broadcast::Sender<PlatformEvent>) {
    let uplink = || [false, true].map(ffi::default_route);
    let (sender, mut changes) = mpsc::unbounded_channel();
    if let Err(error) = ffi::watch_routes(sender) {
        warn!(kind = %error.kind(), "cannot watch the network");
        return;
    }
    let mut last = uplink();
    let mut vpns = KnownVpns::default();
    loop {
        // Before the first wait too, for a VPN that is already up. One that connects adds routes.
        vpns.report(active_vpns(), &events);
        if changes.recv().await.is_none() {
            return;
        }
        // One change of network makes many messages.
        while let Ok(Some(())) = timeout(Duration::from_millis(300), changes.recv()).await {}
        let now = uplink();
        if let Some(event) = uplink_event(&last, &now) {
            // Fails when nobody listens yet.
            let _ = events.send(event);
        }
        last = now;
    }
}

/// The VPNs of other programs that carry traffic now. Some keep their adapter while they are off,
/// and then it is down or has no address of its own.
fn active_vpns() -> Vec<String> {
    ffi::adapters()
        .into_iter()
        .filter(|adapter| adapter.is_up && adapter.name != INTERFACE)
        .filter(|adapter| vpn::is_in_use(&adapter.addresses))
        .filter_map(|adapter| {
            // The user can rename the adapter, so the driver has the first word.
            let product = vpn::product(&adapter.description).or(vpn::product(&adapter.name));
            match product {
                Some(product) => Some(product.to_owned()),
                None => adapter.is_virtual.then_some(adapter.name),
            }
        })
        .collect()
}

/// Traffic of Hyper-V guests and WSL does not pass the filters of the host. Their own firewall
/// exists since Windows 11 22H2. While Ekorre holds a policy it stops everything, because a guest
/// would go out directly as soon as the tunnel ends.
async fn guard_virtual_machines(blocks: bool, ours: &Path) {
    let ours = ours.to_owned();
    let result =
        tokio::task::spawn_blocking(move || ffi::set_hyperv_outbound_block(blocks, &ours)).await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(_)) | Err(_) if blocks => {
            warn!("this version of Windows cannot block traffic of Hyper-V guests and WSL");
        }
        Ok(Err(_)) | Err(_) => warn!("traffic of Hyper-V guests and WSL may still be blocked"),
    }
}

/// Runs a program of the system folder, never one that lies somewhere on the path.
async fn run(program: &str, arguments: &[&str]) -> io::Result<String> {
    let root = env::var_os("SystemRoot").ok_or(io::ErrorKind::NotFound)?;
    let program = Path::new(&root).join("System32").join(program);
    output_of(Command::new(program).args(arguments)).await
}

/// What the desktop proxy was before Ekorre changed it.
#[derive(Serialize, Deserialize)]
struct SavedProxy {
    /// The registry key of the user.
    key: String,
    settings: Vec<OldValue>,
}

#[derive(Serialize, Deserialize)]
struct OldValue {
    name: String,
    /// The type in the registry, such as `REG_SZ`.
    kind: String,
    /// `None` was not set.
    value: Option<String>,
}

async fn replace_proxy(saved: &Path, user: &SessionUser, proxy: SocketAddr) -> io::Result<()> {
    if !super::is_valid_windows_sid(&user.0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Windows user SID",
        ));
    }
    let key = format!(
        r"HKU\{}\Software\Microsoft\Windows\CurrentVersion\Internet Settings",
        user.0
    );
    let settings = [
        ("ProxyServer", "REG_SZ", proxy.to_string()),
        ("ProxyOverride", "REG_SZ", "<local>".to_owned()),
        ("ProxyEnable", "REG_DWORD", "1".to_owned()),
    ];
    let mut old = SavedProxy {
        key: key.clone(),
        settings: Vec::new(),
    };
    for (name, kind, _) in &settings {
        // Fails when the value is not set. The answer ends with the name, the type and the value.
        let answer = run("reg.exe", &["query", &key, "/v", name]).await.ok();
        let value = answer.and_then(|answer| {
            let (_, value) = answer.split_once(kind)?;
            Some(value.lines().next()?.trim().to_owned())
        });
        old.settings.push(OldValue {
            name: (*name).to_owned(),
            kind: (*kind).to_owned(),
            value,
        });
    }
    save_settings(saved, &old)?;
    for (name, kind, value) in &settings {
        write_setting(&key, name, kind, value).await?;
    }
    Ok(())
}

async fn restore_proxy(saved: &Path) -> io::Result<()> {
    let Some(SavedProxy { key, settings }) = saved_settings(saved)? else {
        return Ok(());
    };
    // Backwards, so that the switch goes off before the address changes.
    for old in settings.iter().rev() {
        match &old.value {
            Some(value) => write_setting(&key, &old.name, &old.kind, value).await?,
            // Fails when the user deleted it in the meantime.
            None => drop(run("reg.exe", &["delete", &key, "/v", &old.name, "/f"]).await),
        }
    }
    fs::remove_file(saved)
}

async fn write_setting(key: &str, name: &str, kind: &str, value: &str) -> io::Result<()> {
    let arguments = ["add", key, "/v", name, "/t", kind, "/d", value, "/f"];
    run("reg.exe", &arguments).await.map(drop)
}
