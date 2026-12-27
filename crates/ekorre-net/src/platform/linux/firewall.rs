//! Spells the firewall plan as an `nftables` table.

use std::{fmt::Write, io, net::IpAddr, process::Stdio};

use tokio::{io::AsyncWriteExt, process::Command};

use super::MARK;
use crate::{
    firewall_plan::{
        NEIGHBOURS, Neighbour, Protocol, Remote, Rule, Sender, Through, Traffic, Verdict, plan,
    },
    platform::{FirewallPolicy, PlatformError, host_prefix},
};

/// Loads the whole table in one transaction. On failure the kernel keeps the old one.
pub(super) async fn load(ruleset: &str) -> Result<(), PlatformError> {
    // Run `nft -f -` without `-j`: on nftables 1.0.6 (Debian 12) `-j` makes `nft` try JSON first
    // and fail to rewind an unseekable pipe, exiting 0 without loading any rules.
    let mut child = Command::new("nft")
        .args(["-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|error| PlatformError::Failed(format!("could not run nft: {}", error.kind())))?;
    if let Some(mut stdin) = child.stdin.take() {
        // Ignore BrokenPipe so a fast permission error on stderr is still reported below.
        if let Err(error) = stdin.write_all(ruleset.as_bytes()).await
            && error.kind() != io::ErrorKind::BrokenPipe
        {
            return Err(PlatformError::Failed(format!(
                "could not write rules to nft: {}",
                error.kind()
            )));
        }
        // Dropping `stdin` closes the write end so `nft` sees EOF and commits the batch.
    }
    let output = child
        .wait_with_output()
        .await
        .map_err(|error| PlatformError::Failed(format!("could not run nft: {}", error.kind())))?;
    if output.status.success() {
        return Ok(());
    }
    // The output of `nft` quotes the rules, and those name the user's proxies.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let message = if stderr.contains("Operation not permitted") {
        "nft does not have permission to change the firewall"
    } else {
        "nft refused the rules"
    };
    Err(PlatformError::Failed(message.to_owned()))
}

pub(super) async fn is_loaded() -> bool {
    let Ok(output) = Command::new("nft")
        .args(["list", "chain", "inet", "ekorre", "output"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
    else {
        return false;
    };
    if !output.status.success() {
        return false;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    // An empty or flushed table/chain has no policy drop or final prohibit rule.
    text.contains("policy drop") && text.contains("admin-prohibited")
}

fn is_valid_interface(name: &str) -> bool {
    (1..=15).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// The complete table for a policy. It starts by deleting the old one, which makes the change
/// atomic. The first line creates the table, because deleting a missing one is an error.
pub(super) fn ruleset(
    policy: &FirewallPolicy,
    resolvers: &[IpAddr],
) -> Result<String, PlatformError> {
    let mut text = "add table inet ekorre\ndelete table inet ekorre\n".to_owned();
    let rules = plan(policy, resolvers);
    if rules.is_empty() {
        return Ok(text);
    }
    let tunnel_interface = match policy {
        FirewallPolicy::Tunnel { interface, .. } => Some(interface.as_str()),
        FirewallPolicy::Block { tunnel, .. } => tunnel.as_deref(),
        FirewallPolicy::Open | FirewallPolicy::SignIn => None,
    };
    if let Some(interface) = tunnel_interface
        && !is_valid_interface(interface)
    {
        return Err(PlatformError::Failed(
            "invalid tunnel interface name for nftables".to_owned(),
        ));
    }
    let forward = match policy {
        FirewallPolicy::Tunnel { interface, .. } => vec![
            format!("oifname \"{interface}\" accept"),
            format!("iifname \"{interface}\" ct state established,related accept"),
        ],
        _ => Vec::new(),
    };
    text += "table inet ekorre {\n";
    // The plan names each list of addresses once.
    for rule in &rules {
        write_sets(&mut text, &rule.to);
    }
    let output: Vec<String> = rules.iter().flat_map(lines).collect();
    write_chain(&mut text, "output", &output);
    // Containers and virtual machines.
    write_chain(&mut text, "forward", &forward);
    text += "}\n";
    Ok(text)
}

/// A rule that names addresses takes one line for each address family.
fn lines(rule: &Rule) -> Vec<String> {
    let sender = match rule.sender {
        Sender::Anyone => String::new(),
        Sender::Daemon => format!("meta mark {MARK:#x}"),
    };
    let through = match &rule.through {
        Through::Anything => String::new(),
        Through::Loopback => "oifname \"lo\"".to_owned(),
        Through::Tunnel(name) => format!("oifname \"{name}\""),
    };
    let verdict = match rule.verdict {
        Verdict::Accept => "accept",
        Verdict::Refuse => "reject with icmpx port-unreachable",
        Verdict::Prohibit => "reject with icmpx admin-prohibited",
    };
    let destinations = match &rule.to {
        Remote::Anywhere => vec![String::new()],
        Remote::DhcpV4 => vec!["ip daddr @dhcp4".to_owned()],
        Remote::DhcpV6 => vec!["ip6 daddr @dhcp6".to_owned()],
        other => match set_name(other) {
            None => vec![String::new()],
            Some(set) => vec![format!("ip daddr @{set}4"), format!("ip6 daddr @{set}6")],
        },
    };
    let traffic = spell(rule.traffic);
    destinations
        .iter()
        .map(|to| {
            let mut words = vec![&*sender, &*through, to, &*traffic, verdict];
            words.retain(|part| !part.is_empty());
            words.join(" ")
        })
        .collect()
}

fn spell(traffic: Traffic) -> String {
    match traffic {
        Traffic::All => String::new(),
        Traffic::Dhcp { client, server } => format!("udp sport {client} udp dport {server}"),
        Traffic::Neighbours => {
            let messages = NEIGHBOURS.map(|message| match message {
                Neighbour::Solicit => "nd-neighbor-solicit",
                Neighbour::Advert => "nd-neighbor-advert",
                Neighbour::RouterSolicit => "nd-router-solicit",
            });
            format!("icmpv6 type {{ {} }}", messages.join(", "))
        }
        Traffic::To(protocols, ports) => {
            let protocols: Vec<String> = protocols
                .iter()
                .map(|protocol| match protocol {
                    Protocol::Tcp => "tcp".to_owned(),
                    Protocol::Udp => "udp".to_owned(),
                })
                .collect();
            let protocol = format!("meta l4proto {}", one_or_set(&protocols));
            if ports.is_empty() {
                return protocol;
            }
            let ports: Vec<String> = ports.iter().map(u16::to_string).collect();
            format!("{protocol} th dport {}", one_or_set(&ports))
        }
    }
}

fn one_or_set(values: &[String]) -> String {
    match values {
        [value] => value.clone(),
        values => format!("{{ {} }}", values.join(", ")),
    }
}

/// Each list of addresses is one or two sets in the table, by address family.
fn set_name(remote: &Remote) -> Option<&'static str> {
    match remote {
        Remote::Anywhere => None,
        Remote::Proxies(_) => Some("upstream"),
        Remote::Resolvers(_) => Some("resolver"),
        Remote::Lan => Some("lan"),
        Remote::DhcpV4 | Remote::DhcpV6 => Some("dhcp"),
    }
}

fn write_sets(text: &mut String, remote: &Remote) {
    let Some(name) = set_name(remote) else {
        return;
    };
    let (v4, v6): (Vec<_>, Vec<_>) = remote
        .networks()
        .into_iter()
        .partition(|(ip, _)| ip.is_ipv4());
    // A network covers a range of addresses, and a set takes those only with this flag.
    let flags = match remote {
        Remote::Lan | Remote::DhcpV4 | Remote::DhcpV6 => " flags interval;",
        _ => "",
    };
    let families = match remote {
        Remote::DhcpV4 => vec![("4", "ipv4_addr", v4)],
        Remote::DhcpV6 => vec![("6", "ipv6_addr", v6)],
        _ => vec![("4", "ipv4_addr", v4), ("6", "ipv6_addr", v6)],
    };
    for (family, kind, networks) in families {
        let elements: Vec<String> = networks
            .iter()
            .copied()
            .map(|(ip, prefix)| {
                if prefix == host_prefix(ip) {
                    ip.to_string()
                } else {
                    format!("{ip}/{prefix}")
                }
            })
            .collect();
        // `nft` has no spelling for an empty list of elements.
        let elements = if elements.is_empty() {
            String::new()
        } else {
            format!(" elements = {{ {} }}", elements.join(", "))
        };
        writeln!(
            text,
            "  set {name}{family} {{ type {kind};{flags}{elements} }}"
        )
        .expect("a string takes any text");
    }
}

fn write_chain(text: &mut String, hook: &str, rules: &[String]) {
    write!(
        text,
        "  chain {hook} {{\n    type filter hook {hook} priority filter; policy drop;\n"
    )
    .expect("a string takes any text");
    for rule in rules {
        writeln!(text, "    {rule}").expect("a string takes any text");
    }
    *text += "  }\n";
}

#[cfg(test)]
mod tests {
    use super::{FirewallPolicy, ruleset};

    /// The table in section 6.5 of the architecture. `scripts/test-netns.sh` loads it into a kernel,
    /// and `firewall_plan` tests what the rules mean.
    #[test]
    fn the_tunnel_policy_is_the_documented_table() {
        let policy = FirewallPolicy::Tunnel {
            interface: "ekorre0".into(),
            upstreams: vec!["203.0.113.7".parse().unwrap()],
            lan: true,
            allow_udp: false,
        };
        let expected = r#"add table inet ekorre
delete table inet ekorre
table inet ekorre {
  set upstream4 { type ipv4_addr; elements = { 203.0.113.7 } }
  set upstream6 { type ipv6_addr; }
  set resolver4 { type ipv4_addr; elements = { 192.168.1.1 } }
  set resolver6 { type ipv6_addr; }
  set dhcp4 { type ipv4_addr; flags interval; elements = { 10.0.0.0/8, 100.64.0.0/10, 169.254.0.0/16, 172.16.0.0/12, 192.168.0.0/16, 255.255.255.255 } }
  set dhcp6 { type ipv6_addr; flags interval; elements = { fe80::/10, ff02::1:2 } }
  set lan4 { type ipv4_addr; flags interval; elements = { 10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16, 169.254.0.0/16, 224.0.0.0/4, 255.255.255.255 } }
  set lan6 { type ipv6_addr; flags interval; elements = { fe80::/10, fc00::/7, ff02::/16 } }
  chain output {
    type filter hook output priority filter; policy drop;
    oifname "lo" accept
    meta mark 0x656b6f72 oifname "ekorre0" reject with icmpx port-unreachable
    meta mark 0x656b6f72 ip daddr @upstream4 accept
    meta mark 0x656b6f72 ip6 daddr @upstream6 accept
    meta mark 0x656b6f72 ip daddr @resolver4 meta l4proto { tcp, udp } th dport 53 accept
    meta mark 0x656b6f72 ip6 daddr @resolver6 meta l4proto { tcp, udp } th dport 53 accept
    oifname "ekorre0" meta l4proto udp th dport 53 accept
    oifname "ekorre0" meta l4proto udp reject with icmpx port-unreachable
    oifname "ekorre0" accept
    ip daddr @dhcp4 udp sport 68 udp dport 67 accept
    ip6 daddr @dhcp6 udp sport 546 udp dport 547 accept
    icmpv6 type { nd-neighbor-solicit, nd-neighbor-advert, nd-router-solicit } accept
    meta l4proto { tcp, udp } th dport { 53, 853 } reject with icmpx admin-prohibited
    ip daddr @lan4 accept
    ip6 daddr @lan6 accept
    reject with icmpx admin-prohibited
  }
  chain forward {
    type filter hook forward priority filter; policy drop;
    oifname "ekorre0" accept
    iifname "ekorre0" ct state established,related accept
  }
}
"#;
        assert_eq!(
            ruleset(&policy, &["192.168.1.1".parse().unwrap()]).unwrap(),
            expected
        );
    }

    /// The first two lines delete the table, and nothing may create it again.
    #[test]
    fn an_open_policy_leaves_no_table() {
        let expected = "add table inet ekorre\ndelete table inet ekorre\n";
        assert_eq!(ruleset(&FirewallPolicy::Open, &[]).unwrap(), expected);
    }

    #[test]
    fn rejects_unsafe_tunnel_interface_names() {
        for bad in ["", "ekorre0\" accept", "ek\n0", "ek 0", "0123456789abcdef"] {
            let policy = FirewallPolicy::Tunnel {
                interface: bad.into(),
                upstreams: vec![],
                lan: false,
                allow_udp: false,
            };
            assert!(ruleset(&policy, &[]).is_err(), "{bad:?}");
        }
    }
}
