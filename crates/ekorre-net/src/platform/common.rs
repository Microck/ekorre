//! What the systems do in the same way.

use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
};

use serde::{Serialize, de::DeserializeOwned};
use tokio::process::Command;

use super::PlatformEvent;
use crate::private_file::write_private_file;

pub(super) const TUNNEL_ADDRESS4: Ipv4Addr = Ipv4Addr::new(10, 255, 77, 2);
/// The engine answers DNS here, as on every address inside the tunnel.
pub(super) const TUNNEL_GATEWAY4: Ipv4Addr = Ipv4Addr::new(10, 255, 77, 1);
pub(super) const TUNNEL_ADDRESS6: Ipv6Addr = Ipv6Addr::new(0xfd65, 0x6b6f, 0x7272, 0, 0, 0, 0, 2);

/// Used for proxy-gateway lookups only when the host configures solely local loopback DNS
/// forwarders (such as `127.0.0.55` or `127.0.0.1`), which Ekorre's firewall blocks.
const FALLBACK_RESOLVERS: [IpAddr; 2] = [
    IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9)),
    IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
];

/// Drops loopback, unscoped IPv6 link-local addresses (which cannot be dialled without a scope ID),
/// and the tunnel gateway from a host's resolver list. If the host configured at least one
/// loopback resolver and zero usable ones, returns [`FALLBACK_RESOLVERS`] so gateway hostnames
/// still resolve under the kill switch.
pub(super) fn network_resolvers(servers: impl IntoIterator<Item = IpAddr>) -> Vec<IpAddr> {
    let mut usable = Vec::new();
    let mut saw_loopback = false;
    for ip in servers {
        if ip == IpAddr::V4(TUNNEL_GATEWAY4) || ip.is_unspecified() || is_ipv6_link_local(ip) {
            continue;
        }
        if ip.is_loopback() {
            saw_loopback = true;
            continue;
        }
        if !usable.contains(&ip) {
            usable.push(ip);
        }
    }
    if usable.is_empty() && saw_loopback {
        FALLBACK_RESOLVERS.to_vec()
    } else {
        usable
    }
}

fn is_ipv6_link_local(ip: IpAddr) -> bool {
    matches!(ip, IpAddr::V6(v6) if (v6.segments()[0] & 0xffc0) == 0xfe80)
}

/// The length of the prefix that covers one address.
pub(crate) fn host_prefix(ip: IpAddr) -> u8 {
    if ip.is_ipv4() { 32 } else { 128 }
}

/// What a new way out of the machine means to the daemon. The default value of `W` is no way out.
pub(super) fn uplink_event<W: Default + PartialEq>(before: &W, now: &W) -> Option<PlatformEvent> {
    let nowhere = W::default();
    if before == now {
        None
    } else if *now == nowhere {
        Some(PlatformEvent::Offline)
    } else if *before == nowhere {
        Some(PlatformEvent::Online)
    } else {
        Some(PlatformEvent::RouteChanged)
    }
}

/// Runs a program to its end and returns what it printed, without the last line break.
pub(super) async fn output_of(command: &mut Command) -> io::Result<String> {
    let output = command.output().await?;
    if output.status.success() {
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(text.trim_end().to_owned())
    } else {
        Err(io::Error::other("the program reported a failure"))
    }
}

/// Keeps the settings of the user from before Ekorre changes them. Each system has a type of its
/// own for them. The caller deletes the file after it has restored them.
pub(super) fn save_settings(path: &Path, settings: &impl Serialize) -> io::Result<()> {
    let text = serde_json::to_vec(settings).expect("plain values always serialize");
    write_private_file(path, &text)
}

/// `None` when nothing waits to be restored.
pub(super) fn saved_settings<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(text) => Ok(Some(serde_json::from_slice(&text)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The addresses whose routes lead around the tunnel, one on each line of a file. Routes outlive
/// the daemon, so a new run must find them. Linux marks its routes and Windows saves full hops.
#[cfg(any(test, target_os = "macos"))]
pub(super) struct PinnedRoutes(pub(super) std::path::PathBuf);

#[cfg(any(test, target_os = "macos"))]
impl PinnedRoutes {
    /// What an earlier call remembered, also in an earlier run.
    pub(super) fn known(&self) -> Vec<IpAddr> {
        let list = fs::read_to_string(&self.0).unwrap_or_default();
        list.lines().filter_map(|line| line.parse().ok()).collect()
    }

    /// Returns the addresses that need a route. Call it before the routes exist, so that a crash
    /// cannot leave one that nobody knows.
    pub(super) fn remember(&self, upstreams: &[IpAddr]) -> io::Result<Vec<IpAddr>> {
        let pinned: Vec<IpAddr> = upstreams
            .iter()
            .filter(|ip| !ip.is_loopback())
            .copied()
            .collect();
        let list: String = pinned.iter().map(|ip| format!("{ip}\n")).collect();
        write_private_file(&self.0, list.as_bytes())?;
        Ok(pinned)
    }
}

/// Whether macOS `route -n get` shows an address that falls through to the default route, into the
/// open tunnel, or to a cached clone of the default route (as opposed to an on-link LAN host or a
/// more specific static/VPN route, which already beats Ekorre's `/1` split routes).
#[cfg(any(test, target_os = "macos"))]
pub(super) fn macos_needs_host_pin(
    route_output: &str,
    tunnel: Option<&str>,
    default_gateway: &str,
    default_interface: Option<&str>,
) -> bool {
    let field = |name: &str| {
        route_output
            .lines()
            .map(str::trim)
            .find_map(|line| Some(line.strip_prefix(name)?.trim()))
    };
    let interface = field("interface:");
    if let (Some(active), Some(interface)) = (tunnel, interface)
        && interface == active
    {
        return true;
    }
    if field("destination:") == Some("default") {
        return true;
    }
    let has_flag = |flag: &str| {
        field("flags:")
            .and_then(|flags| flags.strip_prefix('<')?.strip_suffix('>'))
            .is_some_and(|flags| flags.split(',').any(|entry| entry == flag))
    };
    has_flag("WASCLONED")
        && has_flag("GATEWAY")
        && field("gateway:") == Some(default_gateway)
        && default_interface.is_none_or(|default_if| interface == Some(default_if))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_way_out_is_not_the_same_as_none() {
        let (none, home, cafe) = (Vec::new(), vec!["192.0.2.1"], vec!["198.51.100.1"]);
        for (before, now, event) in [
            (&none, &none, None),
            (&home, &home, None),
            (&home, &none, Some(PlatformEvent::Offline)),
            (&none, &cafe, Some(PlatformEvent::Online)),
            (&home, &cafe, Some(PlatformEvent::RouteChanged)),
        ] {
            assert_eq!(uplink_event(before, now), event, "{before:?} {now:?}");
        }
    }

    #[test]
    fn a_new_run_finds_the_routes_of_the_last_one() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("pinned-routes");
        let routes = PinnedRoutes(file.clone());
        assert_eq!(routes.known(), Vec::<IpAddr>::new());
        let ips = ["203.0.113.7", "127.0.0.1", "2001:db8::7"].map(|ip| ip.parse().unwrap());
        // Loopback never enters the tunnel, so it needs no route around it.
        assert_eq!(routes.remember(&ips).unwrap(), [ips[0], ips[2]]);
        assert_eq!(PinnedRoutes(file).known(), [ips[0], ips[2]]);
    }

    #[test]
    fn macos_host_pin_handles_default_tunnel_clones_and_local_routes() {
        let default_route = "\
   route to: 1.1.1.1
destination: default
       mask: default
    gateway: 192.168.1.1
  interface: en0
      flags: <UP,GATEWAY,DONE,STATIC,PRCLONING,GLOBAL>
";
        assert!(macos_needs_host_pin(
            default_route,
            None,
            "192.168.1.1",
            Some("en0")
        ));

        let tunnel_route = "\
   route to: 1.1.1.1
destination: 0.0.0.0
       mask: 128.0.0.0
  interface: utun3
      flags: <UP,DONE,STATIC,PRCLONING>
";
        assert!(macos_needs_host_pin(
            tunnel_route,
            Some("utun3"),
            "192.168.1.1",
            Some("en0")
        ));

        let gateway_clone = "\
   route to: 203.0.113.7
destination: 203.0.113.7
    gateway: 192.168.1.1
  interface: en0
      flags: <UP,GATEWAY,HOST,DONE,WASCLONED,IFSCOPE,IFREF,GLOBAL>
";
        assert!(macos_needs_host_pin(
            gateway_clone,
            None,
            "192.168.1.1",
            Some("en0")
        ));

        // On-link LAN host (e.g., Pi-hole or router): WASCLONED without GATEWAY.
        let on_link_clone = "\
   route to: 192.168.1.53
destination: 192.168.1.53
  interface: en0
      flags: <UP,HOST,DONE,LLINFO,WASCLONED,IFSCOPE,IFREF>
";
        assert!(!macos_needs_host_pin(
            on_link_clone,
            None,
            "192.168.1.1",
            Some("en0")
        ));

        // Specific static/VPN route or clone using another gateway or interface.
        let specific_route = "\
   route to: 10.50.0.5
destination: 10.50.0.0
       mask: 255.255.0.0
    gateway: 10.0.0.1
  interface: utun9
      flags: <UP,GATEWAY,DONE,STATIC>
";
        assert!(!macos_needs_host_pin(
            specific_route,
            Some("utun3"),
            "192.168.1.1",
            Some("en0")
        ));
        let other_gw_clone = "\
   route to: 10.50.0.5
destination: 10.50.0.5
    gateway: 10.0.0.1
  interface: en0
      flags: <UP,GATEWAY,HOST,DONE,WASCLONED,IFSCOPE,IFREF,GLOBAL>
";
        assert!(!macos_needs_host_pin(
            other_gw_clone,
            None,
            "192.168.1.1",
            Some("en0")
        ));
    }

    #[test]
    fn loopback_only_resolvers_fall_back_without_affecting_network_or_empty_lists() {
        let lan: IpAddr = "192.168.1.1".parse().unwrap();
        let loopback: IpAddr = "127.0.0.55".parse().unwrap();
        let link_local: IpAddr = "fe80::5c9b:a6ff:feb8:b964".parse().unwrap();
        assert_eq!(network_resolvers([loopback, link_local, lan, lan]), [lan]);
        assert_eq!(network_resolvers([loopback]), FALLBACK_RESOLVERS);
        assert_eq!(
            network_resolvers(Vec::<IpAddr>::new()),
            Vec::<IpAddr>::new()
        );
        assert_eq!(
            network_resolvers([
                IpAddr::V4(TUNNEL_GATEWAY4),
                IpAddr::V4(Ipv4Addr::UNSPECIFIED),
                IpAddr::V6(Ipv6Addr::UNSPECIFIED),
                link_local,
            ]),
            Vec::<IpAddr>::new()
        );
    }
}
