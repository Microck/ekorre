//! Routes and addresses over netlink.

use std::{net::IpAddr, pin::pin};

use futures_util::TryStreamExt;
use rtnetlink::{
    Error, Handle, LinkUnspec, RouteMessageBuilder,
    packet_route::{
        AddressFamily,
        route::{
            RouteAddress, RouteAttribute, RouteHeader, RouteMessage, RouteProtocol, RouteType,
        },
    },
};

use crate::platform::host_prefix;

/// Marks the routes of Ekorre, so that it finds them again after a crash and never touches others.
const PROTOCOL: RouteProtocol = RouteProtocol::Other(101);

const TUNNEL4: (IpAddr, u8) = (IpAddr::V4(super::TUNNEL_ADDRESS4), 30);
const TUNNEL6: (IpAddr, u8) = (IpAddr::V6(super::TUNNEL_ADDRESS6), 126);

#[derive(Clone)]
pub(super) struct Routes(pub(super) Handle);

/// Where traffic leaves the machine without a tunnel, for each address family.
pub(super) type Uplink = Vec<(Option<RouteAddress>, Option<u32>, Option<RouteAddress>)>;

impl Routes {
    /// Sends each address out as it would go without the tunnel, and drops the pins of all others.
    /// A pin is a host route, so it wins over the routes into the tunnel, and replies pass a strict
    /// `rp_filter`.
    pub(super) async fn pin(&self, upstreams: &[IpAddr]) -> Result<(), Error> {
        let routes = self.dump().await?;
        for upstream in upstreams.iter().filter(|ip| !ip.is_loopback()) {
            // Without a route, for example to an IPv6 address on an IPv4 network, the dial fails
            // with a clear error of its own.
            if let Some(route) = best_route(&routes, *upstream) {
                self.0
                    .route()
                    .add(pinned(route, *upstream))
                    .replace()
                    .execute()
                    .await?;
            }
        }
        for route in routes.into_iter().filter(is_ours) {
            let is_pin = matches!(destination(&route), Some(ip) if is_host_route(&route, ip));
            if is_pin && !upstreams.iter().any(|ip| destination(&route) == Some(*ip)) {
                self.0.route().del(route).execute().await?;
            }
        }
        Ok(())
    }

    /// Gives the TUN device its addresses and sends everything into it. Two halves of the address
    /// space win over the default route, which stays as it is.
    pub(super) async fn fill_tunnel(&self, index: u32) -> Result<(), Error> {
        let mut families = vec![(TUNNEL4, ["0.0.0.0", "128.0.0.0"])];
        if has_ipv6() {
            families.push((TUNNEL6, ["::", "8000::"]));
        }
        for ((address, prefix), _) in &families {
            self.0
                .address()
                .add(index, *address, *prefix)
                .execute()
                .await?;
        }
        let up = LinkUnspec::new_with_index(index).up().build();
        self.0.link().set(up).execute().await?;
        for half in families.iter().flat_map(|(_, halves)| halves) {
            let half = half.parse().expect("a constant address");
            let route = RouteMessageBuilder::<IpAddr>::new()
                .destination_prefix(half, 1)
                .expect("a constant prefix")
                .output_interface(index)
                .protocol(PROTOCOL)
                .build();
            self.0.route().add(route).execute().await?;
        }
        Ok(())
    }

    /// Empty when the machine is offline.
    pub(super) async fn uplink(&self) -> Result<Uplink, Error> {
        let routes = self.dump().await?;
        let anywhere =
            ["192.0.2.1", "2001:db8::1"].map(|ip| ip.parse().expect("a constant address"));
        Ok(anywhere
            .into_iter()
            .filter_map(|ip| best_route(&routes, ip))
            .map(|route| {
                let find = |pick: fn(&RouteAttribute) -> Option<RouteAddress>| {
                    route.attributes.iter().find_map(pick)
                };
                let gateway = find(|attribute| match attribute {
                    RouteAttribute::Gateway(gateway) => Some(gateway.clone()),
                    _ => None,
                });
                let source = find(|attribute| match attribute {
                    RouteAttribute::PrefSource(source) => Some(source.clone()),
                    _ => None,
                });
                let interface = route
                    .attributes
                    .iter()
                    .find_map(|attribute| match attribute {
                        RouteAttribute::Oif(index) => Some(*index),
                        _ => None,
                    });
                (gateway, interface, source)
            })
            .collect())
    }

    /// The main table of both address families.
    async fn dump(&self) -> Result<Vec<RouteMessage>, Error> {
        let mut routes = Vec::new();
        for family in [AddressFamily::Inet, AddressFamily::Inet6] {
            let mut request = RouteMessage::default();
            request.header.address_family = family;
            let mut answers = pin!(self.0.route().get(request).execute());
            while let Some(route) = answers.try_next().await? {
                if route.header.table == RouteHeader::RT_TABLE_MAIN {
                    routes.push(route);
                }
            }
        }
        Ok(routes)
    }
}

fn is_ours(route: &RouteMessage) -> bool {
    route.header.protocol == PROTOCOL
}

/// The longest prefix wins, and then the lowest metric, as in the kernel. Skips routes of Ekorre.
fn best_route(routes: &[RouteMessage], ip: IpAddr) -> Option<&RouteMessage> {
    routes
        .iter()
        .filter(|route| !is_ours(route) && route.header.kind == RouteType::Unicast)
        .filter(|route| contains(route, ip))
        .min_by_key(|route| {
            let metric = route
                .attributes
                .iter()
                .find_map(|attribute| match attribute {
                    RouteAttribute::Priority(metric) => Some(*metric),
                    _ => None,
                });
            (
                u8::MAX - route.header.destination_prefix_length,
                metric.unwrap_or(0),
            )
        })
}

fn contains(route: &RouteMessage, ip: IpAddr) -> bool {
    let prefix = u32::from(route.header.destination_prefix_length);
    match (route.header.address_family, ip, destination(route)) {
        // A default route has no destination.
        (AddressFamily::Inet, IpAddr::V4(_), None)
        | (AddressFamily::Inet6, IpAddr::V6(_), None) => prefix == 0,
        (_, IpAddr::V4(ip), Some(IpAddr::V4(network))) if prefix <= 32 => {
            let mask = u32::MAX.checked_shl(32 - prefix).unwrap_or(0);
            ip.to_bits() & mask == network.to_bits() & mask
        }
        (_, IpAddr::V6(ip), Some(IpAddr::V6(network))) if prefix <= 128 => {
            let mask = u128::MAX.checked_shl(128 - prefix).unwrap_or(0);
            ip.to_bits() & mask == network.to_bits() & mask
        }
        _ => false,
    }
}

fn destination(route: &RouteMessage) -> Option<IpAddr> {
    route
        .attributes
        .iter()
        .find_map(|attribute| match attribute {
            RouteAttribute::Destination(RouteAddress::Inet(ip)) => Some(IpAddr::V4(*ip)),
            RouteAttribute::Destination(RouteAddress::Inet6(ip)) => Some(IpAddr::V6(*ip)),
            _ => None,
        })
}

fn is_host_route(route: &RouteMessage, ip: IpAddr) -> bool {
    route.header.destination_prefix_length == host_prefix(ip)
}

/// The same way out as `route`, for one address.
fn pinned(route: &RouteMessage, ip: IpAddr) -> RouteMessage {
    let mut pin = RouteMessageBuilder::<IpAddr>::new()
        .destination_prefix(ip, host_prefix(ip))
        .expect("a host prefix fits its address")
        .protocol(PROTOCOL)
        .scope(route.header.scope)
        .build();
    pin.header.flags = route.header.flags;
    pin.attributes.extend(
        route
            .attributes
            .iter()
            .filter(|attribute| {
                matches!(
                    attribute,
                    RouteAttribute::Gateway(_)
                        | RouteAttribute::Via(_)
                        | RouteAttribute::Oif(_)
                        | RouteAttribute::MultiPath(_)
                        | RouteAttribute::PrefSource(_)
                )
            })
            .cloned(),
    );
    pin
}

/// Without IPv6 in the kernel nothing can leak over it, and adding addresses would fail.
fn has_ipv6() -> bool {
    [
        "/proc/sys/net/ipv6/conf/all/disable_ipv6",
        "/proc/sys/net/ipv6/conf/default/disable_ipv6",
    ]
    .iter()
    .all(|path| std::fs::read_to_string(path).is_ok_and(|disabled| disabled.trim() == "0"))
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, Ipv6Addr};

    use super::*;

    #[test]
    fn contains_rejects_out_of_range_prefixes_without_panicking() {
        let mut v4 = RouteMessage::default();
        v4.header.address_family = AddressFamily::Inet;
        v4.header.destination_prefix_length = 33;
        v4.attributes
            .push(RouteAttribute::Destination(RouteAddress::Inet(
                Ipv4Addr::new(10, 0, 0, 0),
            )));
        assert!(!contains(&v4, IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));

        let mut v6 = RouteMessage::default();
        v6.header.address_family = AddressFamily::Inet6;
        v6.header.destination_prefix_length = 129;
        v6.attributes
            .push(RouteAttribute::Destination(RouteAddress::Inet6(
                Ipv6Addr::LOCALHOST,
            )));
        assert!(!contains(&v6, IpAddr::V6(Ipv6Addr::LOCALHOST)));
    }
}
