//! What the firewall holds for each policy, as one list of rules for every system.
//!
//! The order and the scope of a rule decide whether traffic leaks, so they are here and nowhere
//! else. The code of each system only spells the rules in the language of its firewall. A rule uses
//! nothing that one of the three firewalls cannot say.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use crate::platform::{FirewallPolicy, host_prefix};

/// Applies to a packet on its way out that matches every part. The first rule that applies decides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Rule {
    pub(crate) verdict: Verdict,
    pub(crate) sender: Sender,
    pub(crate) through: Through,
    pub(crate) to: Remote,
    pub(crate) traffic: Traffic,
}

/// A program hears of a refusal at once, because one that waits for a timeout looks broken. Only
/// Linux can say which kind it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Accept,
    /// As if nothing listened there. A browser then turns from QUIC to TCP.
    Refuse,
    /// The policy forbids it.
    Prohibit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Sender {
    Anyone,
    Daemon,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Through {
    Anything,
    Loopback,
    /// The interface with this name.
    Tunnel(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Remote {
    Anywhere,
    /// The proxies in use.
    Proxies(Vec<IpAddr>),
    /// The resolvers of the network, for the names of proxies.
    Resolvers(Vec<IpAddr>),
    Lan,
    /// Broadcast, RFC 1918, link-local, and CGNAT destinations for IPv4 DHCP.
    DhcpV4,
    /// All-DHCP-Relay-Agents-and-Servers multicast and link-local unicast for IPv6 DHCP.
    DhcpV6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Traffic {
    All,
    /// Over one of these protocols to one of these ports. Without ports, to any.
    To(&'static [Protocol], &'static [u16]),
    /// UDP from the port of a DHCP client to the port of a server. Any program may send from a port
    /// of its own, so both count.
    Dhcp {
        client: u16,
        server: u16,
    },
    /// IPv6 needs these messages before anything else works.
    Neighbours,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Protocol {
    Tcp,
    Udp,
}

/// The ICMPv6 messages of [`Traffic::Neighbours`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Neighbour {
    Solicit,
    Advert,
    RouterSolicit,
}

pub(crate) const NEIGHBOURS: [Neighbour; 3] = [
    Neighbour::Solicit,
    Neighbour::Advert,
    Neighbour::RouterSolicit,
];

const TCP: &[Protocol] = &[Protocol::Tcp];
const UDP: &[Protocol] = &[Protocol::Udp];
const TCP_AND_UDP: &[Protocol] = &[Protocol::Tcp, Protocol::Udp];

const LAN: [(IpAddr, u8); 9] = [
    (v4(10, 0), 8),
    (v4(172, 16), 12),
    (v4(192, 168), 16),
    (v4(169, 254), 16),
    (v4(224, 0), 4),
    (IpAddr::V4(Ipv4Addr::BROADCAST), 32),
    (v6(0xfe80), 10),
    (v6(0xfc00), 7),
    (v6(0xff02), 16),
];

const DHCP_V4: [(IpAddr, u8); 6] = [
    (v4(10, 0), 8),
    (v4(100, 64), 10),
    (v4(169, 254), 16),
    (v4(172, 16), 12),
    (v4(192, 168), 16),
    (IpAddr::V4(Ipv4Addr::BROADCAST), 32),
];

const DHCP_V6: [(IpAddr, u8); 2] = [
    (v6(0xfe80), 10),
    (IpAddr::V6(Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 1, 2)), 128),
];

const fn v4(first: u8, second: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(first, second, 0, 0))
}

const fn v6(first: u16) -> IpAddr {
    IpAddr::V6(Ipv6Addr::new(first, 0, 0, 0, 0, 0, 0, 0))
}

impl Remote {
    /// The networks behind the name. Empty for `Anywhere`, which needs no address.
    pub(crate) fn networks(&self) -> Vec<(IpAddr, u8)> {
        match self {
            Self::Anywhere => Vec::new(),
            Self::Proxies(hosts) | Self::Resolvers(hosts) => {
                hosts.iter().map(|ip| (*ip, host_prefix(*ip))).collect()
            }
            Self::Lan => LAN.to_vec(),
            Self::DhcpV4 => DHCP_V4.to_vec(),
            Self::DhcpV6 => DHCP_V6.to_vec(),
        }
    }
}

impl Rule {
    fn new(verdict: Verdict, traffic: Traffic) -> Self {
        Self {
            verdict,
            sender: Sender::Anyone,
            through: Through::Anything,
            to: Remote::Anywhere,
            traffic,
        }
    }

    fn of_daemon(self) -> Self {
        Self {
            sender: Sender::Daemon,
            ..self
        }
    }

    fn through(self, through: Through) -> Self {
        Self { through, ..self }
    }

    fn to(self, to: Remote) -> Self {
        Self { to, ..self }
    }
}

/// The rules of a policy. `Open` has none, and every other policy ends by refusing the rest.
pub(crate) fn plan(policy: &FirewallPolicy, resolvers: &[IpAddr]) -> Vec<Rule> {
    use Verdict::{Accept, Prohibit, Refuse};

    let (upstreams, lan, tunnel_loop, tunnel): (&[IpAddr], _, _, _) = match policy {
        FirewallPolicy::Open => return Vec::new(),
        FirewallPolicy::Block {
            upstreams,
            lan,
            tunnel,
        } => (upstreams, *lan, tunnel.clone().map(Through::Tunnel), None),
        FirewallPolicy::Tunnel {
            interface,
            upstreams,
            lan,
            allow_udp,
        } => {
            let inside = Through::Tunnel(interface.clone());
            (
                upstreams,
                *lan,
                Some(inside.clone()),
                Some((inside, *allow_udp)),
            )
        }
        FirewallPolicy::SignIn => (&[], false, None, None),
    };

    let mut rules = vec![Rule::new(Accept, Traffic::All).through(Through::Loopback)];
    if let Some(inside) = tunnel_loop {
        // A proxy or resolver connection inside the tunnel would dial itself or hit virtual DNS.
        // This is about the daemon alone: other programs may talk to the address of the proxy,
        // through the proxy.
        rules.push(Rule::new(Refuse, Traffic::All).of_daemon().through(inside));
    }
    rules.extend([
        Rule::new(Accept, Traffic::All)
            .of_daemon()
            .to(Remote::Proxies(unique(upstreams))),
        Rule::new(Accept, Traffic::To(TCP_AND_UDP, &[53]))
            .of_daemon()
            .to(Remote::Resolvers(unique(resolvers))),
    ]);
    if let Some((inside, allow_udp)) = tunnel {
        if !allow_udp {
            // The engine answers DNS itself. Other datagrams would vanish without an error.
            rules.extend([
                Rule::new(Accept, Traffic::To(UDP, &[53])).through(inside.clone()),
                Rule::new(Refuse, Traffic::To(UDP, &[])).through(inside.clone()),
            ]);
        }
        rules.push(Rule::new(Accept, Traffic::All).through(inside));
    }
    rules.extend([
        Rule::new(
            Accept,
            Traffic::Dhcp {
                client: 68,
                server: 67,
            },
        )
        .to(Remote::DhcpV4),
        Rule::new(
            Accept,
            Traffic::Dhcp {
                client: 546,
                server: 547,
            },
        )
        .to(Remote::DhcpV6),
        Rule::new(Accept, Traffic::Neighbours),
    ]);
    if *policy == FirewallPolicy::SignIn {
        rules.extend([
            Rule::new(Accept, Traffic::To(TCP_AND_UDP, &[53])),
            Rule::new(Accept, Traffic::To(TCP, &[80, 443, 8080, 8443])),
        ]);
    } else {
        // Before the local network, or DNS would leak to the router.
        rules.push(Rule::new(Prohibit, Traffic::To(TCP_AND_UDP, &[53, 853])));
    }
    if lan {
        rules.push(Rule::new(Accept, Traffic::All).to(Remote::Lan));
    }
    rules.push(Rule::new(Prohibit, Traffic::All));
    rules
}

fn unique(hosts: &[IpAddr]) -> Vec<IpAddr> {
    let mut hosts = hosts.to_vec();
    hosts.sort();
    hosts.dedup();
    hosts
}

/// The plan for `pf`, which knows the daemon only as a TCP or UDP socket of root. Other programs of
/// root belong in the tunnel, so there a rule against the daemon names what the daemon dials.
#[cfg(any(test, target_os = "macos"))]
pub(crate) fn plan_for_root(policy: &FirewallPolicy, resolvers: &[IpAddr]) -> Vec<Rule> {
    let mut rules = plan(policy, resolvers);
    for rule in &mut rules {
        if rule.sender == Sender::Daemon && rule.traffic == Traffic::All {
            rule.traffic = Traffic::To(TCP_AND_UDP, &[]);
        }
    }
    let is_vague = |rule: &Rule| rule.sender == Sender::Daemon && rule.to == Remote::Anywhere;
    let dialled: Vec<Rule> = rules
        .iter()
        .filter(|rule| rule.sender == Sender::Daemon && !is_vague(rule))
        .cloned()
        .collect();
    rules
        .into_iter()
        .flat_map(|rule| {
            if !is_vague(&rule) {
                return vec![rule];
            }
            let narrowed = dialled.iter().map(|accepted| Rule {
                to: accepted.to.clone(),
                traffic: accepted.traffic,
                ..rule.clone()
            });
            narrowed.collect()
        })
        .collect()
}

/// One combination that a rule covers, for firewalls that take no lists. `None` matches anything.
#[cfg(any(test, not(target_os = "linux")))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Case {
    pub(crate) network: Option<(IpAddr, u8)>,
    pub(crate) protocol: Option<Protocol>,
    pub(crate) from_port: Option<u16>,
    pub(crate) to_port: Option<u16>,
    /// ICMPv6, and then there is no `protocol`.
    pub(crate) neighbour: Option<Neighbour>,
}

#[cfg(any(test, not(target_os = "linux")))]
impl Rule {
    /// Every combination. Empty when the rule names a list of addresses that has none.
    pub(crate) fn cases(&self) -> Vec<Case> {
        let any = Case::default();
        let traffic: Vec<Case> = match self.traffic {
            Traffic::All => vec![any],
            Traffic::To(protocols, ports) => {
                let ports: Vec<Option<u16>> = if ports.is_empty() {
                    vec![None]
                } else {
                    ports.iter().copied().map(Some).collect()
                };
                protocols
                    .iter()
                    .flat_map(|protocol| {
                        ports.iter().map(|port| Case {
                            protocol: Some(*protocol),
                            to_port: *port,
                            ..any
                        })
                    })
                    .collect()
            }
            Traffic::Dhcp { client, server } => vec![Case {
                protocol: Some(Protocol::Udp),
                from_port: Some(client),
                to_port: Some(server),
                ..any
            }],
            Traffic::Neighbours => NEIGHBOURS
                .map(|message| Case {
                    neighbour: Some(message),
                    ..any
                })
                .to_vec(),
        };
        if self.to == Remote::Anywhere {
            return traffic;
        }
        let networks = self.to.networks().into_iter();
        networks
            .flat_map(|network| {
                traffic.iter().map(move |case| Case {
                    network: Some(network),
                    ..*case
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROXY: &str = "203.0.113.7";
    const ROUTER: &str = "192.168.1.1";
    const SITE: &str = "198.51.100.10";
    /// Never in a list, so only the rules about any port can match it.
    const OTHER_PORT: u16 = 4000;

    /// A packet on its way out, from a port that no rule names unless a test sets one.
    #[derive(Clone, Copy)]
    struct Packet {
        is_daemon: bool,
        through: &'static str,
        to: IpAddr,
        /// The protocol, the port that it comes from and the port that it goes to. `None` is ICMPv6
        /// neighbour discovery.
        socket: Option<(Protocol, u16, u16)>,
    }

    fn ip(text: &str) -> IpAddr {
        text.parse().unwrap()
    }

    fn tcp(to: &str, port: u16) -> Packet {
        Packet {
            is_daemon: false,
            through: "eth0",
            to: ip(to),
            socket: Some((Protocol::Tcp, 50_000, port)),
        }
    }

    fn udp(to: &str, port: u16) -> Packet {
        Packet {
            socket: Some((Protocol::Udp, 50_000, port)),
            ..tcp(to, port)
        }
    }

    impl Packet {
        fn of_daemon(self) -> Self {
            Self {
                is_daemon: true,
                ..self
            }
        }

        fn inside(self) -> Self {
            Self {
                through: "ekorre0",
                ..self
            }
        }

        fn matches(&self, rule: &Rule) -> bool {
            let is_sender = rule.sender == Sender::Anyone || self.is_daemon;
            let is_way = match &rule.through {
                Through::Anything => true,
                Through::Loopback => self.through == "lo",
                Through::Tunnel(name) => self.through == name,
            };
            is_sender && is_way && rule.cases().iter().any(|case| self.is_in(case))
        }

        fn is_in(&self, case: &Case) -> bool {
            let is_there = case
                .network
                .is_none_or(|(network, prefix)| contains(network, prefix, self.to));
            let is_kind = match self.socket {
                None => case.protocol.is_none(),
                Some((protocol, from, to)) => {
                    case.neighbour.is_none()
                        && case.protocol.is_none_or(|wanted| wanted == protocol)
                        && case.from_port.is_none_or(|port| port == from)
                        && case.to_port.is_none_or(|port| port == to)
                }
            };
            is_there && is_kind
        }
    }

    fn contains(network: IpAddr, prefix: u8, ip: IpAddr) -> bool {
        let bits = |ip: IpAddr| match ip {
            IpAddr::V4(ip) => u128::from(ip.to_bits()) << 96,
            IpAddr::V6(ip) => ip.to_bits(),
        };
        let mask = u128::MAX << (128 - u32::from(prefix));
        network.is_ipv4() == ip.is_ipv4() && bits(network) & mask == bits(ip) & mask
    }

    /// What the first rule that applies says. A plan that lets a packet fall through is a leak.
    fn verdict(rules: &[Rule], packet: Packet) -> Verdict {
        let rule = rules.iter().find(|rule| packet.matches(rule));
        rule.expect("some rule decides about every packet").verdict
    }

    fn block(lan: bool) -> Vec<Rule> {
        let upstreams = vec![ip(PROXY)];
        plan(
            &FirewallPolicy::Block {
                upstreams,
                lan,
                tunnel: None,
            },
            &[ip(ROUTER)],
        )
    }

    fn tunnel_policy(allow_udp: bool) -> FirewallPolicy {
        FirewallPolicy::Tunnel {
            interface: "ekorre0".into(),
            upstreams: vec![ip(PROXY)],
            lan: true,
            allow_udp,
        }
    }

    fn tunnel(allow_udp: bool) -> Vec<Rule> {
        plan(&tunnel_policy(allow_udp), &[ip(ROUTER)])
    }

    use Verdict::{Accept, Prohibit, Refuse};

    #[test]
    fn an_open_policy_has_no_rules_and_every_other_one_refuses_the_rest() {
        assert_eq!(plan(&FirewallPolicy::Open, &[ip(ROUTER)]), []);
        let policies = [
            FirewallPolicy::block(false),
            FirewallPolicy::block(true),
            tunnel_policy(true),
            FirewallPolicy::SignIn,
        ];
        for policy in policies {
            let rules = plan(&policy, &[]);
            assert_eq!(rules.last(), Some(&Rule::new(Prohibit, Traffic::All)));
            for packet in [tcp(SITE, OTHER_PORT), udp("2001:db8::7", OTHER_PORT)] {
                assert_eq!(verdict(&rules, packet), Prohibit, "{policy:?}");
            }
            let local = Packet {
                through: "lo",
                ..tcp("127.0.0.1", 53)
            };
            assert_eq!(verdict(&rules, local), Accept, "{policy:?}");
        }
    }

    #[test]
    fn only_the_daemon_reaches_the_proxy_and_the_resolver() {
        for rules in [block(false), tunnel(true)] {
            assert_eq!(verdict(&rules, tcp(PROXY, 1080).of_daemon()), Accept);
            assert_eq!(verdict(&rules, udp(PROXY, 5000).of_daemon()), Accept);
            assert_eq!(verdict(&rules, tcp(PROXY, 1080)), Prohibit);
            assert_eq!(verdict(&rules, udp(ROUTER, 53).of_daemon()), Accept);
            assert_eq!(verdict(&rules, tcp(ROUTER, 53).of_daemon()), Accept);
            assert_eq!(verdict(&rules, udp(ROUTER, 53)), Prohibit);
            assert_eq!(verdict(&rules, tcp(SITE, 443).of_daemon()), Prohibit);
        }
        let resolver = tcp(ROUTER, 443).of_daemon();
        assert_eq!(verdict(&block(false), resolver), Prohibit, "only for names");
    }

    /// Whatever the daemon sends into the tunnel comes back to it. Other programs may look at the
    /// website of their provider there.
    #[test]
    fn inside_the_tunnel_only_the_daemon_is_kept_from_the_proxy() {
        for rules in [tunnel(true), tunnel(false)] {
            assert_eq!(verdict(&rules, tcp(PROXY, 443).inside()), Accept);
            for packet in [tcp(PROXY, 443), udp(ROUTER, 53), tcp(SITE, 443)] {
                assert_eq!(verdict(&rules, packet.inside().of_daemon()), Refuse);
            }
        }
        // During a reconnect with the tunnel still open, the block keeps daemon DNS out of it too.
        let blocking_with_tunnel = plan(
            &FirewallPolicy::Block {
                upstreams: vec![ip(PROXY)],
                lan: true,
                tunnel: Some("ekorre0".into()),
            },
            &[ip(ROUTER)],
        );
        assert_eq!(
            verdict(&blocking_with_tunnel, udp(ROUTER, 53).inside().of_daemon()),
            Refuse
        );
        assert_eq!(
            verdict(&blocking_with_tunnel, udp(ROUTER, 53).of_daemon()),
            Accept
        );
        assert_eq!(
            verdict(&blocking_with_tunnel, tcp(SITE, 443).inside()),
            Prohibit
        );
    }

    /// On macOS every program of root looks like the daemon.
    #[test]
    fn a_rule_against_root_names_what_the_daemon_dials() {
        let rules = plan_for_root(&tunnel_policy(true), &[ip(ROUTER)]);
        let as_root = |packet: Packet| verdict(&rules, packet.of_daemon());
        assert_eq!(as_root(tcp(PROXY, 443).inside()), Refuse);
        assert_eq!(as_root(udp(ROUTER, 53).inside()), Refuse);
        assert_eq!(as_root(tcp(SITE, 443).inside()), Accept, "root updates");
        assert_eq!(as_root(tcp(ROUTER, 443).inside()), Accept);
        assert_eq!(verdict(&rules, tcp(PROXY, 443).inside()), Accept);
        assert_eq!(as_root(tcp(PROXY, 1080)), Accept, "outside the tunnel");
        assert_eq!(as_root(tcp(SITE, 443)), Prohibit);

        // `pf` finds the user of TCP and UDP sockets only.
        for rule in rules.iter().filter(|rule| rule.sender == Sender::Daemon) {
            assert_ne!(rule.to, Remote::Anywhere);
            assert!(rule.cases().iter().all(|case| case.protocol.is_some()));
        }
        // Everything else is the same as on the other systems.
        let others = |rules: Vec<Rule>| -> Vec<Rule> {
            let rules = rules.into_iter();
            rules.filter(|rule| rule.sender == Sender::Anyone).collect()
        };
        assert_eq!(others(rules.clone()), others(tunnel(true)));
        let block = FirewallPolicy::block(true);
        assert_eq!(
            others(plan_for_root(&block, &[])),
            others(plan(&block, &[]))
        );
    }

    #[test]
    fn udp_that_the_proxy_cannot_carry_fails_at_once_and_dns_goes_on() {
        let quic = udp(SITE, 443).inside();
        assert_eq!(verdict(&tunnel(false), quic), Refuse);
        assert_eq!(verdict(&tunnel(true), quic), Accept);
        for rules in [tunnel(false), tunnel(true)] {
            assert_eq!(verdict(&rules, udp(SITE, 53).inside()), Accept);
            assert_eq!(verdict(&rules, tcp(SITE, 443).inside()), Accept);
        }
    }

    #[test]
    fn the_local_network_opens_without_its_dns() {
        for lan in ["192.168.1.1", "10.1.2.3", "255.255.255.255", "fe80::1"] {
            assert_eq!(verdict(&block(true), tcp(lan, 445)), Accept, "{lan}");
            assert_eq!(verdict(&block(false), tcp(lan, 445)), Prohibit, "{lan}");
            for port in [53, 853] {
                for packet in [udp(lan, port), tcp(lan, port)] {
                    assert_eq!(verdict(&block(true), packet), Prohibit, "{lan}:{port}");
                }
            }
        }
        assert_eq!(verdict(&block(true), tcp("172.32.0.1", 445)), Prohibit);
    }

    /// The machine keeps its address and finds its router under every policy, also at boot.
    #[test]
    fn dhcp_and_neighbours_always_work() {
        let from_port = |port, packet: Packet| {
            let (protocol, _, to) = packet.socket.unwrap();
            Packet {
                socket: Some((protocol, port, to)),
                ..packet
            }
        };
        let neighbour = |to| Packet {
            socket: None,
            ..tcp(to, 0)
        };
        for policy in [FirewallPolicy::block(false), FirewallPolicy::SignIn] {
            let rules = plan(&policy, &[]);
            let dhcp4 = udp("255.255.255.255", 67);
            assert_eq!(verdict(&rules, from_port(68, dhcp4)), Accept);
            assert_eq!(verdict(&rules, dhcp4), Prohibit, "not the DHCP client");
            let dhcp6 = udp("ff02::1:2", 547);
            assert_eq!(verdict(&rules, from_port(546, dhcp6)), Accept);
            // Unicast DHCP renewals on local/CGNAT/link-local networks remain allowed.
            for allowed in [udp("192.168.1.1", 67), udp("100.64.0.1", 67)] {
                assert_eq!(verdict(&rules, from_port(68, allowed)), Accept);
            }
            assert_eq!(verdict(&rules, from_port(546, udp("fe80::1", 547))), Accept);
            // Arbitrary public internet destinations on DHCP ports must be blocked.
            assert_eq!(verdict(&rules, from_port(68, udp(SITE, 67))), Prohibit);
            assert_eq!(
                verdict(&rules, from_port(546, udp("2001:db8::7", 547))),
                Prohibit
            );
            // A neighbour that is already known is asked at its own address, which can be global.
            for to in ["ff02::1:ff00:7", "2001:db8::7"] {
                assert_eq!(verdict(&rules, neighbour(to)), Accept, "{to}");
            }
        }
    }

    /// Nobody has looked up a proxy yet, so the block before the daemon starts admits none.
    #[test]
    fn the_boot_block_lets_no_program_out() {
        for lan in [false, true] {
            let rules = plan(&FirewallPolicy::block(lan), &[]);
            let admitted = rules.iter().filter(|rule| rule.sender == Sender::Daemon);
            assert!(admitted.flat_map(Rule::cases).next().is_none());
            for packet in [tcp(PROXY, 1080), udp(ROUTER, 53), tcp(SITE, 443)] {
                assert_eq!(verdict(&rules, packet.of_daemon()), Prohibit);
            }
            let folder = verdict(&rules, tcp("192.168.1.20", 445));
            assert_eq!(folder == Accept, lan, "a network folder");
        }
    }

    #[test]
    fn signing_in_opens_dns_and_the_web_and_nothing_else() {
        let rules = plan(&FirewallPolicy::SignIn, &[ip(ROUTER)]);
        for port in [80, 443, 8080, 8443] {
            assert_eq!(verdict(&rules, tcp(SITE, port)), Accept, "{port}");
        }
        for packet in [udp(ROUTER, 53), tcp(ROUTER, 53)] {
            assert_eq!(verdict(&rules, packet), Accept);
        }
        for packet in [
            udp(SITE, 443),
            tcp(SITE, 22),
            tcp(ROUTER, 853),
            tcp(ROUTER, 445),
        ] {
            assert_eq!(verdict(&rules, packet), Prohibit);
        }
    }

    #[test]
    fn a_list_becomes_one_case_for_each_address_and_port() {
        let rule = Rule::new(Accept, Traffic::To(TCP_AND_UDP, &[53, 853]))
            .to(Remote::Resolvers(unique(&[ip(SITE), ip(ROUTER), ip(SITE)])));
        let cases = rule.cases();
        assert_eq!(cases.len(), 2 * 2 * 2, "the second mention adds nothing");
        assert!(cases.contains(&Case {
            network: Some((ip(ROUTER), 32)),
            protocol: Some(Protocol::Udp),
            to_port: Some(853),
            ..Case::default()
        }));
    }
}
