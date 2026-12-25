//! Finds other VPNs. Two of them on one machine fight over routes and DNS, so the user should know.

use std::collections::HashSet;
#[cfg(any(test, not(target_os = "linux")))]
use std::net::IpAddr;

use tokio::sync::broadcast::Sender;

use super::PlatformEvent;

/// A part of the name of an interface, an adapter or a program in lower case, and its product. The
/// ones that run WireGuard or OpenVPN under a name of their own come before those two.
const PRODUCTS: [(&str, &str); 9] = [
    ("tailscale", "Tailscale"),
    ("mullvad", "Mullvad VPN"),
    ("nordlynx", "NordVPN"),
    ("nordvpn", "NordVPN"),
    ("protonvpn", "Proton VPN"),
    ("proton vpn", "Proton VPN"),
    ("openvpn", "OpenVPN"),
    ("tap-windows", "OpenVPN"),
    ("wireguard", "WireGuard"),
];

/// `None` for a name that says nothing.
pub(super) fn product(name: &str) -> Option<&'static str> {
    let name = name.to_ascii_lowercase();
    let mut products = PRODUCTS.iter();
    products
        .find(|(part, _)| name.contains(part))
        .map(|(_, product)| *product)
}

/// Whether a tunnel with these addresses carries traffic. One whose VPN is off, and those that macOS
/// opens for its own services, have no address or only a link-local one.
#[cfg(any(test, not(target_os = "linux")))]
pub(super) fn is_in_use(addresses: &[IpAddr]) -> bool {
    addresses.iter().any(|ip| match ip {
        IpAddr::V4(ip) => !ip.is_link_local(),
        IpAddr::V6(ip) => !ip.is_unicast_link_local(),
    })
}

/// The VPNs that the daemon has heard of. Each one is news only once.
#[derive(Default)]
pub(super) struct KnownVpns(HashSet<String>);

impl KnownVpns {
    pub(super) fn report(&mut self, active: Vec<String>, events: &Sender<PlatformEvent>) {
        for vpn in active {
            if self.0.insert(vpn.clone()) {
                // Fails when nobody listens yet.
                let _ = events.send(PlatformEvent::VpnConflict(vpn));
            }
        }
    }
}

/// What `ifconfig` and `ps` of macOS tell about other VPNs.
#[cfg(any(test, target_os = "macos"))]
pub(super) mod macos {
    use std::net::{IpAddr, Ipv6Addr};

    use super::{is_in_use, product};
    use crate::platform::common::TUNNEL_ADDRESS4;

    const TAILSCALE: &str = "Tailscale";

    /// The active VPNs, from the output of `ifconfig` and the paths of the running programs.
    ///
    /// macOS calls every tunnel `utun` and a number, so the interface shows only that there is a
    /// VPN. Its name comes from the programs, and a program alone proves nothing: many run in the
    /// background while their VPN is off.
    pub(in crate::platform) fn active_vpns(ifconfig: &str, programs: &str) -> Vec<String> {
        // Tailscale is known by its addresses, so its program cannot explain another tunnel.
        let running = programs.lines().filter_map(product);
        let running: Vec<&str> = running.filter(|vpn| *vpn != TAILSCALE).collect();
        let mut vpns: Vec<String> = Vec::new();
        for (interface, addresses) in tunnels(ifconfig) {
            let vpn = if addresses.iter().any(is_of_tailscale) {
                TAILSCALE
            } else {
                let unseen = |name: &&&str| !vpns.iter().any(|vpn| vpn == **name);
                running.iter().find(unseen).copied().unwrap_or(interface)
            };
            vpns.push(vpn.to_owned());
        }
        vpns
    }

    /// The tunnels of other programs that carry traffic, with their addresses.
    fn tunnels(ifconfig: &str) -> Vec<(&str, Vec<IpAddr>)> {
        const KINDS: [&str; 4] = ["utun", "tun", "ppp", "ipsec"];
        let mut interfaces: Vec<(&str, Vec<IpAddr>)> = Vec::new();
        for line in ifconfig.lines() {
            // The lines about an interface are indented below its name.
            if !line.starts_with(char::is_whitespace) {
                let name = line.split(':').next().unwrap_or_default();
                interfaces.push((name, Vec::new()));
                continue;
            }
            let mut words = line.split_whitespace();
            let Some("inet" | "inet6") = words.next() else {
                continue;
            };
            // `fe80::1%utun3` names its interface again.
            let address = words.next().and_then(|word| word.split('%').next());
            let address = address.and_then(|address| address.parse().ok());
            if let (Some((_, addresses)), Some(address)) = (interfaces.last_mut(), address) {
                addresses.push(address);
            }
        }
        interfaces.retain(|(name, addresses)| {
            KINDS.iter().any(|kind| name.starts_with(kind))
                && is_in_use(addresses)
                && !addresses.contains(&IpAddr::V4(TUNNEL_ADDRESS4))
        });
        interfaces
    }

    /// Tailscale gives every machine an address in this network and nobody else uses it.
    fn is_of_tailscale(ip: &IpAddr) -> bool {
        const NETWORK: [u16; 3] = [0xfd7a, 0x115c, 0xa1e0];
        matches!(ip, IpAddr::V6(ip) if Ipv6Addr::segments(ip)[..3] == NETWORK)
    }
}

#[cfg(test)]
mod tests {
    use super::{macos::active_vpns, product};

    #[test]
    fn a_product_that_runs_wireguard_keeps_its_own_name() {
        for (name, expected) in [
            ("tailscale0", Some("Tailscale")),
            ("wg0-mullvad", Some("Mullvad VPN")),
            ("Mullvad Tunnel", Some("Mullvad VPN")),
            ("NordLynx Tunnel", Some("NordVPN")),
            ("TAP-Windows Adapter V9", Some("OpenVPN")),
            ("OpenVPN Data Channel Offload", Some("OpenVPN")),
            ("WireGuard Tunnel", Some("WireGuard")),
            ("Intel(R) Ethernet Connection I219-V", None),
            ("ekorre0", None),
        ] {
            assert_eq!(product(name), expected, "{name}");
        }
    }

    /// The network card, one of the tunnels that macOS opens for itself, and Ekorre's own.
    const IFCONFIG: &str = "\
en0: flags=8863<UP,BROADCAST,SMART,RUNNING,SIMPLEX,MULTICAST> mtu 1500
\tinet 192.168.1.20 netmask 0xffffff00 broadcast 192.168.1.255
utun0: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1500
\tinet6 fe80::5a2e:1%utun0 prefixlen 64 scopeid 0x10
\tnd6 options=201<PERFORMNUD,DAD>
utun5: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1500
\tinet 10.255.77.2 --> 10.255.77.1 netmask 0xfffffffc
\tinet6 fd65:6b6f:7272::2 prefixlen 126
";
    const TAILSCALE: &str = "\
utun4: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1280
\tinet 100.101.102.103 --> 100.101.102.103 netmask 0xffffffff
\tinet6 fd7a:115c:a1e0::7 prefixlen 48
";
    const OTHER: &str = "\
utun6: flags=8051<UP,POINTOPOINT,RUNNING,MULTICAST> mtu 1420
\tinet 10.64.0.9 --> 10.64.0.9 netmask 0xffffffff
";
    const PROGRAMS: &str = "\
/sbin/launchd
/Applications/Tailscale.app/Contents/MacOS/Tailscale
/Applications/Mullvad VPN.app/Contents/Resources/mullvad-daemon
";

    #[test]
    fn a_tunnel_of_macos_gets_its_name_from_the_programs() {
        let vpns = |extra: &str, programs| active_vpns(&format!("{IFCONFIG}{extra}"), programs);
        assert!(vpns("", PROGRAMS).is_empty(), "both are switched off");
        assert_eq!(vpns(TAILSCALE, ""), ["Tailscale"]);
        assert_eq!(vpns(TAILSCALE, PROGRAMS), ["Tailscale"]);
        let both = [TAILSCALE, OTHER].concat();
        assert_eq!(vpns(&both, PROGRAMS), ["Tailscale", "Mullvad VPN"]);
        assert_eq!(vpns(OTHER, PROGRAMS), ["Mullvad VPN"]);
        assert_eq!(vpns(OTHER, "/sbin/launchd\n"), ["utun6"]);
        assert!(active_vpns("", "").is_empty());
    }
}
