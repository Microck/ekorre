//! Points the lookups of other programs at the tunnel, and finds the resolvers of the network.

use std::{
    fs, io,
    net::IpAddr,
    os::unix::fs::{PermissionsExt, symlink},
    path::{Path, PathBuf},
};

use crate::private_file::write_private_file;

const RESOLV_CONF: &str = "/etc/resolv.conf";
/// The servers behind the local stub of `systemd-resolved`.
const RESOLVED_SERVERS: &str = "/run/systemd/resolve/resolv.conf";
const STUB: [&str; 2] = ["127.0.0.53", "127.0.0.54"];
/// Names the program that must not edit the file, for people who look into it.
const HEADER: &str = "# Written by Ekorre while its tunnel is open.\n";

pub(super) struct Dns {
    /// The original `resolv.conf`, while Ekorre replaces it.
    saved: PathBuf,
}

#[zbus::proxy(
    interface = "org.freedesktop.resolve1.Manager",
    default_service = "org.freedesktop.resolve1",
    default_path = "/org/freedesktop/resolve1"
)]
trait Resolved {
    #[zbus(name = "SetLinkDNS")]
    fn set_link_dns(&self, interface: i32, servers: &[(i32, Vec<u8>)]) -> zbus::Result<()>;
    fn set_link_domains(&self, interface: i32, domains: &[(&str, bool)]) -> zbus::Result<()>;
}

impl Dns {
    pub(super) fn new(state_dir: &Path) -> Self {
        Self {
            saved: state_dir.join("resolv.conf.saved"),
        }
    }

    pub(super) async fn point_at_tunnel(&self, interface: i32) -> io::Result<()> {
        let current = fs::read_to_string(RESOLV_CONF)?;
        if uses_stub(&current) {
            // The setting belongs to the link and ends with it, so nothing needs restoring.
            return ask_resolved(interface).await.map_err(io::Error::other);
        }
        if current.starts_with(HEADER) {
            return Ok(());
        }
        // The first line of the saved file is the target of the link, or empty for a plain file.
        let link = fs::read_link(RESOLV_CONF).ok();
        let target = link.as_deref().and_then(Path::to_str).unwrap_or_default();
        write_private_file(&self.saved, format!("{target}\n{current}").as_bytes())?;
        let ours = format!("{HEADER}nameserver {}\n", super::TUNNEL_GATEWAY4);
        if link.is_some() {
            // Writing through the link would change a file of another program.
            replace(|temporary| {
                fs::write(temporary, &ours)?;
                fs::set_permissions(temporary, fs::Permissions::from_mode(0o644))
            })
        } else {
            // In place, because in a container the file can be a mount, which cannot be renamed.
            fs::write(RESOLV_CONF, ours)?;
            let _ = fs::set_permissions(RESOLV_CONF, fs::Permissions::from_mode(0o644));
            Ok(())
        }
    }

    pub(super) fn restore(&self) -> io::Result<()> {
        let saved = match fs::read_to_string(&self.saved) {
            Ok(saved) => saved,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        // Another program may have written a newer file since.
        if fs::read_to_string(RESOLV_CONF).is_ok_and(|current| current.starts_with(HEADER)) {
            let (target, contents) = saved.split_once('\n').unwrap_or_default();
            if target.is_empty() {
                fs::write(RESOLV_CONF, contents)?;
            } else {
                replace(|temporary| symlink(target, temporary))?;
            }
        }
        fs::remove_file(&self.saved)
    }

    /// The resolvers of the network, also while the tunnel is open.
    pub(super) fn network_resolvers(&self) -> Vec<IpAddr> {
        let current = fs::read_to_string(RESOLV_CONF).unwrap_or_default();
        let source = if uses_stub(&current) {
            fs::read_to_string(RESOLVED_SERVERS).unwrap_or_default()
        } else if current.starts_with(HEADER) {
            fs::read_to_string(&self.saved).unwrap_or_default()
        } else {
            current
        };
        name_servers(&source)
    }
}

/// Builds the new file beside the old one and swaps them.
fn replace(create: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let temporary = Path::new("/etc/.resolv.conf.ekorre");
    match fs::remove_file(temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    create(temporary)?;
    fs::rename(temporary, RESOLV_CONF)
}

async fn ask_resolved(interface: i32) -> zbus::Result<()> {
    const AF_INET: i32 = 2;
    let bus = zbus::Connection::system().await?;
    let resolved = ResolvedProxy::new(&bus).await?;
    let server = super::TUNNEL_GATEWAY4.octets().to_vec();
    resolved
        .set_link_dns(interface, &[(AF_INET, server)])
        .await?;
    // `~.` sends every name to this link and no name to the others.
    resolved.set_link_domains(interface, &[(".", true)]).await
}

fn nameserver_entry(line: &str) -> Option<&str> {
    let without_comment = line.split(['#', ';']).next().unwrap_or("");
    let mut parts = without_comment.split_ascii_whitespace();
    (parts.next() == Some("nameserver")).then(|| parts.next())?
}

fn uses_stub(resolv_conf: &str) -> bool {
    resolv_conf
        .lines()
        .filter_map(nameserver_entry)
        .any(|server| STUB.contains(&server))
}

/// Leaves out loopback. A resolver on this machine would need the network itself, and the firewall
/// stops it; if only loopback resolvers are configured, fall back for gateway lookups only.
fn name_servers(resolv_conf: &str) -> Vec<IpAddr> {
    let parsed = resolv_conf
        .lines()
        .filter_map(nameserver_entry)
        .filter_map(|server| server.parse::<IpAddr>().ok());
    crate::platform::common::network_resolvers(parsed)
}

#[cfg(test)]
mod tests {
    use super::{IpAddr, name_servers, uses_stub};

    #[test]
    fn reads_the_servers_of_the_network() {
        let file = "# generated\nnameserver 127.0.0.1\n  nameserver 192.168.1.1 # primary\n\
                    nameserver\t2001:db8::53 ; secondary\nnameserverfoo 8.8.8.8\n                    nameserver 10.255.77.1\nsearch lan\n";
        let expected: [IpAddr; 2] = ["192.168.1.1", "2001:db8::53"].map(|ip| ip.parse().unwrap());
        assert_eq!(name_servers(file), expected);
        assert!(!uses_stub(file));
        assert!(uses_stub("  nameserver 127.0.0.53 # stub\noptions edns0\n"));
    }
}
