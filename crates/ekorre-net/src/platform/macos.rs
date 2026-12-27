//! macOS: a `pf` anchor, `utun`, the system configuration store and `networksetup`.
//!
//! See section 6.6 of the architecture.

use std::{
    ffi::OsStr,
    fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    process,
    sync::{Mutex, Once, PoisonError},
    time::{Duration, Instant, SystemTime},
};

use pfctl::{
    AddrFamily, AnchorChange, AnchorKind, Direction, DropAction, Endpoint, FilterRule,
    FilterRuleAction, FilterRuleBuilder, Icmp6Type, IcmpType, Interface, Ip, PfCtl, Port, Proto,
    StatePolicy, Uid, ipnetwork::IpNetwork,
};
use serde::{Deserialize, Serialize};
use system_configuration::{
    core_foundation::{
        array::CFArray,
        base::{CFType, TCFType, ToVoid},
        dictionary::CFDictionary,
        propertylist::CFPropertyList,
        runloop::{CFRunLoop, kCFRunLoopCommonModes},
        string::CFString,
    },
    dynamic_store::{SCDynamicStore, SCDynamicStoreBuilder, SCDynamicStoreCallBackContext},
};
use tokio::{process::Command, sync::broadcast};
use tracing::warn;
use tun::AbstractDevice;

use super::{
    FirewallPolicy, PlatformError, PlatformEvent, PlatformNetwork, SessionUser, TunnelDevice,
    common::{
        PinnedRoutes, TUNNEL_ADDRESS4, TUNNEL_ADDRESS6, TUNNEL_GATEWAY4, macos_needs_host_pin,
        network_resolvers, output_of, save_settings, saved_settings, uplink_event,
    },
    vpn::{self, KnownVpns},
};
use crate::{
    engine::MTU,
    firewall_plan::{Case, Neighbour, Protocol, Rule, Sender, Through, Verdict, plan_for_root},
};

const ANCHOR: &str = "dev.micr.ekorre";

const GLOBAL_DNS: &str = "State:/Network/Global/DNS";
const GLOBAL_ROUTES: [&str; 2] = ["State:/Network/Global/IPv4", "State:/Network/Global/IPv6"];
const TUNNEL_DNS: &str = "State:/Network/Service/dev.micr.ekorre/DNS";
/// The addresses of every interface. A VPN that carries only some networks leaves the default route
/// alone and shows up here.
const INTERFACE_ADDRESSES: &str = "State:/Network/Interface/[^/]+/IPv[46]";

pub struct MacOs {
    pinned: PinnedRoutes,
    /// The proxies of each network service from before Ekorre changed them.
    saved_proxies: PathBuf,
    /// Name of the active `utun` interface, if any, so `pin_upstreams` can tell whether an IP is
    /// currently captured by the tunnel or already has a more specific local route.
    tunnel: Mutex<Option<String>>,
    events: broadcast::Sender<PlatformEvent>,
    watching: Once,
}

impl MacOs {
    pub fn new(state_dir: &Path) -> Result<Self, PlatformError> {
        Ok(Self {
            pinned: PinnedRoutes(state_dir.join("pinned-routes")),
            saved_proxies: state_dir.join("system-proxy.json"),
            tunnel: Mutex::default(),
            events: broadcast::Sender::new(16),
            watching: Once::new(),
        })
    }
}

impl PlatformNetwork for MacOs {
    async fn apply_firewall(&self, policy: &FirewallPolicy) -> Result<(), PlatformError> {
        load_rules(policy, &self.system_resolvers())
            .map_err(|_| PlatformError::Failed("pf refused the rules".into()))
    }

    async fn is_firewall_loaded(&self) -> bool {
        run("/sbin/pfctl", ["-a", ANCHOR, "-s", "rules"])
            .await
            .is_ok_and(|rules| !rules.trim().is_empty())
    }

    async fn set_boot_block(&self, enabled: bool, _: bool) -> Result<(), PlatformError> {
        // The system loads no anchor of its own before the daemon starts. The app says so.
        if enabled {
            Err(PlatformError::Unsupported)
        } else {
            Ok(())
        }
    }

    async fn pin_upstreams(&self, upstreams: &[IpAddr]) -> Result<(), PlatformError> {
        let failed = PlatformError::during("pin the route to the proxy");
        for ip in self.pinned.known() {
            // The system drops routes by itself when a network goes away.
            let _ = route("delete", ip, "").await;
        }
        let tunnel = self
            .tunnel
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut unique = Vec::new();
        for ip in upstreams.iter().copied().filter(|ip| !ip.is_loopback()) {
            if !unique.contains(&ip) {
                unique.push(ip);
            }
        }
        let mut to_pin = Vec::new();
        for ip in unique {
            // Only pin addresses that fall through to default, the tunnel, or a cached clone of
            // the default route. A LAN host or more specific route already beats `/1`.
            let Some((gateway, default_interface)) = default_route_info(ip.is_ipv6()).await else {
                continue;
            };
            if gateway.parse::<IpAddr>().ok() == Some(ip) {
                continue;
            }
            let family = if ip.is_ipv6() { "-inet6" } else { "-inet" };
            let target = ip.to_string();
            let lookup = run("/sbin/route", ["-n", "get", family, &target])
                .await
                .ok();
            if lookup.as_deref().is_some_and(|output| {
                macos_needs_host_pin(
                    output,
                    tunnel.as_deref(),
                    &gateway,
                    default_interface.as_deref(),
                )
            }) {
                to_pin.push((ip, gateway));
            }
        }
        let ips: Vec<IpAddr> = to_pin.iter().map(|(ip, _)| *ip).collect();
        self.pinned.remember(&ips).map_err(|error| failed(&error))?;
        for (ip, gateway) in to_pin {
            route("add", ip, &gateway)
                .await
                .map_err(|error| failed(&error))?;
        }
        Ok(())
    }

    async fn open_tunnel(&self) -> Result<TunnelDevice, PlatformError> {
        let mut settings = tun::configure();
        settings
            .address(TUNNEL_ADDRESS4)
            .destination(TUNNEL_GATEWAY4)
            .netmask(Ipv4Addr::new(255, 255, 255, 252))
            .mtu(MTU)
            .up();
        settings.platform_config(|platform| {
            platform.enable_routing(false);
        });
        let device = tun::create_as_async(&settings)
            .map_err(|error| PlatformError::during("create the tunnel device")(&error))?;
        let name = device
            .tun_name()
            .map_err(|error| PlatformError::during("find the tunnel device")(&error))?;
        let routes = async {
            let address = TUNNEL_ADDRESS6.to_string();
            let address = [&name, "inet6", &address, "prefixlen", "126"];
            run(IFCONFIG, address).await?;
            for (family, half) in [
                ("-inet", "0.0.0.0/1"),
                ("-inet", "128.0.0.0/1"),
                ("-inet6", "::/1"),
                ("-inet6", "8000::/1"),
            ] {
                let route = ["-n", "add", family, "-net", half, "-interface", &name];
                run("/sbin/route", route).await?;
            }
            io::Result::Ok(())
        };
        routes
            .await
            .map_err(|error| PlatformError::during("route traffic into the tunnel")(&error))?;
        if set_tunnel_dns() {
            *self.tunnel.lock().unwrap_or_else(PoisonError::into_inner) = Some(name.clone());
            Ok(TunnelDevice {
                device,
                interface: name,
            })
        } else {
            Err(PlatformError::Failed(
                "could not change the DNS settings".into(),
            ))
        }
    }

    async fn close_tunnel(&self) -> Result<(), PlatformError> {
        *self.tunnel.lock().unwrap_or_else(PoisonError::into_inner) = None;
        // The system removes the addresses and routes of the device together with it. Removing a
        // key that is not there fails, and that is fine.
        if let Some(store) = store() {
            store.remove(TUNNEL_DNS);
        }
        Ok(())
    }

    fn mark(&self, _: &socket2::Socket) -> io::Result<()> {
        // `pf` recognizes the daemon by its user, and the pinned route picks the interface.
        Ok(())
    }

    async fn set_system_proxy(
        &self,
        _: &SessionUser,
        proxy: Option<SocketAddr>,
    ) -> Result<(), PlatformError> {
        let changed = async {
            restore_proxies(&self.saved_proxies).await?;
            match proxy {
                Some(proxy) => replace_proxies(&self.saved_proxies, proxy).await,
                None => Ok(()),
            }
        };
        changed
            .await
            .map_err(|error| PlatformError::during("change the system proxy")(&error))
    }

    fn system_resolvers(&self) -> Vec<IpAddr> {
        let Some(store) = store() else {
            return Vec::new();
        };
        let read_dns = |key: &str| {
            store
                .get(key)
                .map(|settings| strings(&settings, "ServerAddresses"))
                .unwrap_or_default()
                .into_iter()
                .filter_map(|server| server.parse::<IpAddr>().ok())
        };
        // While our tunnel DNS key is absent, Global/DNS holds the merged resolvers. Once the
        // tunnel adds `State:/Network/Service/dev.micr.ekorre/DNS`, configd replaces Global/DNS
        // with `10.255.77.1`, so fall back to the primary service's Setup and State DNS keys.
        let global = network_resolvers(read_dns(GLOBAL_DNS));
        if !global.is_empty() {
            return global;
        }
        let mut servers = Vec::new();
        let mut services = Vec::new();
        for key in GLOBAL_ROUTES {
            if let Some(settings) = store.get(key) {
                for service in strings(&settings, "PrimaryService") {
                    if !service.is_empty() && !services.contains(&service) {
                        services.push(service);
                    }
                }
            }
        }
        for service in services {
            let setup: Vec<IpAddr> =
                read_dns(&format!("Setup:/Network/Service/{service}/DNS")).collect();
            if !setup.is_empty() {
                servers.extend(setup);
            } else {
                servers.extend(read_dns(&format!("State:/Network/Service/{service}/DNS")));
            }
        }
        network_resolvers(servers)
    }

    fn events(&self) -> broadcast::Receiver<PlatformEvent> {
        let receiver = self.events.subscribe();
        self.watching.call_once(|| {
            let events = self.events.clone();
            // The store reports changes to a run loop, which needs a thread of its own.
            std::thread::spawn(move || watch_network(events));
            tokio::spawn(watch_clock(self.events.clone()));
        });
        receiver
    }
}

fn load_rules(policy: &FirewallPolicy, resolvers: &[IpAddr]) -> pfctl::Result<()> {
    let mut pf = PfCtl::new()?;
    let mut change = AnchorChange::new();
    if *policy == FirewallPolicy::Open {
        change.set_filter_rules(Vec::new());
        // Fails when the anchor was never there.
        let _ = pf.set_rules(ANCHOR, change);
        return pf.try_remove_anchor(ANCHOR, AnchorKind::Filter);
    }
    pf.try_enable()?;
    pf.try_add_anchor(ANCHOR, AnchorKind::Filter)?;
    change.set_filter_rules(rules(policy, resolvers)?);
    pf.set_rules(ANCHOR, change)?;
    // A connection that `pf` already tracks skips the rules, so the old policy would live on.
    pf.clear_states(ANCHOR, AnchorKind::Filter).map(drop)
}

fn rules(policy: &FirewallPolicy, resolvers: &[IpAddr]) -> pfctl::Result<Vec<FilterRule>> {
    plan_for_root(policy, resolvers)
        .iter()
        .flat_map(|rule| rule.cases().into_iter().map(move |case| spell(rule, case)))
        .collect()
}

/// One case of the plan as a `pf` rule. With `quick` the first match decides, as in the plan.
fn spell(rule: &Rule, case: Case) -> pfctl::Result<FilterRule> {
    let mut spelled = FilterRuleBuilder::default();
    spelled.direction(Direction::Out).quick(true);
    match rule.verdict {
        Verdict::Accept => spelled
            .action(FilterRuleAction::Pass)
            .keep_state(StatePolicy::Keep),
        Verdict::Refuse | Verdict::Prohibit => {
            spelled.action(FilterRuleAction::Drop(DropAction::Return))
        }
    };
    spelled.interface(match &rule.through {
        Through::Anything => Interface::Any,
        Through::Loopback => Interface::from("lo0"),
        Through::Tunnel(name) => Interface::from(name),
    });
    if rule.sender == Sender::Daemon {
        spelled.user(Uid::from(0));
    }
    if let Some(protocol) = case.protocol {
        spelled.proto(match protocol {
            Protocol::Tcp => Proto::Tcp,
            Protocol::Udp => Proto::Udp,
        });
    }
    if let Some(message) = case.neighbour {
        let message = match message {
            Neighbour::Solicit => Icmp6Type::NeighbrSol,
            Neighbour::Advert => Icmp6Type::NeighbrAdv,
            Neighbour::RouterSolicit => Icmp6Type::RouterSol,
        };
        spelled
            .af(AddrFamily::Ipv6)
            .proto(Proto::IcmpV6)
            .icmp_type(IcmpType::Icmp6(message));
    }
    let port = |port: Option<u16>| port.map_or(Port::Any, Port::from);
    let network = case.network.map_or(Ip::Any, |(ip, prefix)| {
        let network = IpNetwork::new(ip, prefix).expect("the plan has only valid prefixes");
        network.into()
    });
    spelled
        .from(Endpoint::new(Ip::Any, port(case.from_port)))
        .to(Endpoint::new(network, port(case.to_port)))
        .build()
}

async fn route(action: &str, ip: IpAddr, gateway: &str) -> io::Result<String> {
    let family = if ip.is_ipv4() { "-inet" } else { "-inet6" };
    let ip = ip.to_string();
    let arguments = ["-n", action, family, "-host", &ip, gateway];
    run(
        "/sbin/route",
        arguments
            .into_iter()
            .filter(|argument| !argument.is_empty()),
    )
    .await
}

/// The tunnel leaves the default route alone, so this answer is right while it is open too.
async fn default_route_info(v6: bool) -> Option<(String, Option<String>)> {
    let family = if v6 { "-inet6" } else { "-inet" };
    let answer = run("/sbin/route", ["-n", "get", family, "default"])
        .await
        .ok()?;
    let field = |name: &str| {
        answer
            .lines()
            .map(str::trim)
            .find_map(|line| Some(line.strip_prefix(name)?.trim().to_owned()))
    };
    Some((field("gateway:")?, field("interface:")))
}

async fn run(
    program: &str,
    arguments: impl IntoIterator<Item = impl AsRef<OsStr>>,
) -> io::Result<String> {
    output_of(Command::new(program).args(arguments)).await
}

/// One kind of proxy of one network service, from before Ekorre changed it.
#[derive(Serialize, Deserialize)]
struct OldProxy {
    service: String,
    kind: String,
    was_on: bool,
    server: String,
    port: String,
}

const PROXY_KINDS: [&str; 3] = ["webproxy", "securewebproxy", "socksfirewallproxy"];
const NETWORK_SETUP: &str = "/usr/sbin/networksetup";
const IFCONFIG: &str = "/sbin/ifconfig";

async fn replace_proxies(saved: &Path, proxy: SocketAddr) -> io::Result<()> {
    let services = run(NETWORK_SETUP, ["-listallnetworkservices"]).await?;
    // The first line is an explanation, and a star marks a service that is off.
    let services = services
        .lines()
        .skip(1)
        .filter(|name| !name.starts_with('*'));
    let mut old = Vec::new();
    for service in services {
        for kind in PROXY_KINDS {
            let answer = run(NETWORK_SETUP, [&format!("-get{kind}"), service]).await?;
            let field = |name: &str| {
                let value = answer.lines().find_map(|line| line.strip_prefix(name));
                value.unwrap_or_default().trim().to_owned()
            };
            old.push(OldProxy {
                service: service.to_owned(),
                kind: kind.to_owned(),
                was_on: field("Enabled:") == "Yes",
                server: field("Server:"),
                port: field("Port:"),
            });
        }
    }
    save_settings(saved, &old)?;
    let (host, port) = (proxy.ip().to_string(), proxy.port().to_string());
    for OldProxy { service, kind, .. } in &old {
        // This also turns the proxy on.
        run(
            NETWORK_SETUP,
            [&format!("-set{kind}"), service, &host, &port],
        )
        .await?;
    }
    Ok(())
}

async fn restore_proxies(saved: &Path) -> io::Result<()> {
    let Some(old) = saved_settings::<Vec<OldProxy>>(saved)? else {
        return Ok(());
    };
    let active: Option<Vec<String>> = run(NETWORK_SETUP, ["-listallnetworkservices"])
        .await
        .ok()
        .map(|output| {
            output
                .lines()
                .skip(1)
                .map(|line| line.trim_start_matches('*').to_owned())
                .collect()
        });
    let mut last_error = None;
    for proxy in &old {
        // A removable interface (e.g., USB adapter) may have disappeared since proxies were saved.
        if active
            .as_ref()
            .is_some_and(|services| !services.iter().any(|name| name == &proxy.service))
        {
            continue;
        }
        let (service, kind) = (&proxy.service, &proxy.kind);
        if !proxy.server.is_empty() {
            let address = [&proxy.server, &proxy.port];
            let change = [&format!("-set{kind}"), service, address[0], address[1]];
            if let Err(error) = run(NETWORK_SETUP, change).await {
                last_error = Some(error);
                continue;
            }
        }
        let state = if proxy.was_on { "on" } else { "off" };
        if let Err(error) = run(NETWORK_SETUP, [&format!("-set{kind}state"), service, state]).await
        {
            last_error = Some(error);
        }
    }
    if let Some(error) = last_error {
        return Err(error);
    }
    fs::remove_file(saved)
}

fn store() -> Option<SCDynamicStore> {
    SCDynamicStoreBuilder::new("ekorre").build()
}

/// Sends every lookup to the engine, which answers on any address inside the tunnel.
fn set_tunnel_dns() -> bool {
    let list = |value: String| CFArray::from_CFTypes(&[CFString::new(&value)]).into_CFType();
    let settings: CFDictionary<CFString, CFType> = CFDictionary::from_CFType_pairs(&[
        (
            CFString::from_static_string("ServerAddresses"),
            list(TUNNEL_GATEWAY4.to_string()),
        ),
        // The empty domain matches every name.
        (
            CFString::from_static_string("SupplementalMatchDomains"),
            list(String::new()),
        ),
    ]);
    store().is_some_and(|store| store.set(TUNNEL_DNS, settings.into_untyped()))
}

/// The texts under `key`, which holds one text or a list of them.
fn strings(settings: &CFPropertyList, key: &str) -> Vec<String> {
    let Some(settings) = settings.downcast::<CFDictionary>() else {
        return Vec::new();
    };
    let key = CFString::new(key);
    let Some(value) = settings.find(key.to_void()) else {
        return Vec::new();
    };
    // SAFETY: the dictionary owns the value and outlives this borrow, and every value of a
    // property list is a Core Foundation object. The get rule adds a reference of its own.
    #[allow(unsafe_code)]
    let value = unsafe { CFType::wrap_under_get_rule(*value) };
    if let Some(text) = value.downcast::<CFString>() {
        return vec![text.to_string()];
    }
    let Some(list) = value.downcast::<CFArray>() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            // SAFETY: as above, with the list as the owner.
            #[allow(unsafe_code)]
            let item = unsafe { CFType::wrap_under_get_rule(*item) };
            item.downcast::<CFString>().map(|text| text.to_string())
        })
        .collect()
}

/// The router and interface of each address family. Empty when the machine is offline.
fn uplink(store: &SCDynamicStore) -> Vec<String> {
    GLOBAL_ROUTES
        .into_iter()
        .filter_map(|key| store.get(key))
        .flat_map(|settings| {
            ["Router", "PrimaryInterface"].map(|field| strings(&settings, field).concat())
        })
        .collect()
}

struct NetworkWatch {
    uplink: Vec<String>,
    vpns: KnownVpns,
    events: broadcast::Sender<PlatformEvent>,
}

impl NetworkWatch {
    /// Tells the daemon what is new. The watch has a thread of its own, so this may block.
    fn look(&mut self, store: &SCDynamicStore) {
        let now = uplink(store);
        if let Some(event) = uplink_event(&self.uplink, &now) {
            // Fails when nobody listens yet.
            let _ = self.events.send(event);
        }
        self.uplink = now;
        self.look_for_vpns();
    }

    fn look_for_vpns(&mut self) {
        let printed = |program: &str, arguments: &[&str]| {
            let output = process::Command::new(program).args(arguments).output();
            let output = output.map(|output| output.stdout).unwrap_or_default();
            String::from_utf8_lossy(&output).into_owned()
        };
        let programs = printed("/bin/ps", &["-axo", "comm="]);
        let active = vpn::macos::active_vpns(&printed(IFCONFIG, &[]), &programs);
        self.vpns.report(active, &self.events);
    }
}

/// Runs until the process ends.
fn watch_network(events: broadcast::Sender<PlatformEvent>) {
    let mut watch = NetworkWatch {
        uplink: store().map(|store| uplink(&store)).unwrap_or_default(),
        vpns: KnownVpns::default(),
        events,
    };
    // The first subscriber hears about a VPN that is already up.
    watch.look_for_vpns();
    let context = SCDynamicStoreCallBackContext {
        callout: |store, _, watch: &mut NetworkWatch| watch.look(&store),
        info: watch,
    };
    let store = SCDynamicStoreBuilder::new("ekorre-watch")
        .callback_context(context)
        .build();
    let keys = CFArray::from_CFTypes(&GLOBAL_ROUTES.map(CFString::from_static_string));
    let patterns = CFArray::from_CFTypes(&[CFString::from_static_string(INTERFACE_ADDRESSES)]);
    let source = store
        .as_ref()
        .filter(|store| store.set_notification_keys(&keys, &patterns))
        .and_then(SCDynamicStore::create_run_loop_source);
    let Some(source) = source else {
        warn!("cannot watch the network");
        return;
    };
    // SAFETY: a constant of the system library, set before any code of this program runs.
    #[allow(unsafe_code)]
    let mode = unsafe { kCFRunLoopCommonModes };
    CFRunLoop::get_current().add_source(&source, mode);
    CFRunLoop::run_current();
}

/// `Instant` stands still while a Mac sleeps and the wall clock does not, so a gap between them
/// means that the machine woke. `IORegisterForSystemPower` would tell a few seconds earlier, for a
/// good deal of unsafe code. Nothing leaks in that time, because the firewall stays as it is.
async fn watch_clock(events: broadcast::Sender<PlatformEvent>) {
    const STEP: Duration = Duration::from_secs(3);
    loop {
        let (awake, wall) = (Instant::now(), SystemTime::now());
        tokio::time::sleep(STEP).await;
        let passed = wall.elapsed().unwrap_or_default();
        if passed > awake.elapsed() + STEP {
            let _ = events.send(PlatformEvent::Woke);
        }
    }
}
