//! Tells the daemon when the network under it changes.

use std::{
    io,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use futures_util::StreamExt;
use rtnetlink::{
    MulticastGroup, new_multicast_connection,
    packet_route::link::{InfoKind, LinkAttribute, LinkFlags, LinkInfo, LinkMessage},
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    sync::broadcast::Sender,
    time::{sleep, timeout},
};
use tracing::warn;

use super::{firewall, routes::Routes};
use crate::platform::{
    PlatformEvent,
    common::uplink_event,
    vpn::{self, KnownVpns},
};

/// One change of network makes many messages.
const QUIET: Duration = Duration::from_millis(300);

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Login {
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

/// Runs until the process ends.
pub(super) async fn watch_sleep(events: Sender<PlatformEvent>) {
    let watch = async {
        let bus = zbus::Connection::system().await?;
        let login = LoginProxy::new(&bus).await?;
        let mut signals = login.receive_prepare_for_sleep().await?;
        while let Some(signal) = signals.next().await {
            // The signal comes twice: before sleep and after it.
            if !signal.args()?.start {
                let _ = events.send(PlatformEvent::Woke);
            }
        }
        zbus::Result::Ok(())
    };
    if watch.await.is_err() {
        warn!("logind is not available, so only route changes show that the machine woke");
    }
}

/// Runs until the process ends. Another program can clear every table, and `nftables.service` does
/// so whenever it starts. The daemon would then promise a protection that is gone.
pub(super) async fn watch_rules(expected: Arc<AtomicBool>, events: Sender<PlatformEvent>) {
    loop {
        if let Err(error) = follow_rules(&expected, &events).await {
            warn!(kind = %error.kind(), "cannot watch the firewall");
        }
        // `nft` is missing or ended. Look for lost rules before trying again.
        sleep(Duration::from_secs(10)).await;
        report_lost_rules(&expected, &events).await;
    }
}

/// Returns when `nft` ends.
async fn follow_rules(expected: &AtomicBool, events: &Sender<PlatformEvent>) -> io::Result<()> {
    // Plain `nft monitor` watches table, chain, rule, and ruleset flush events across nft 1.0–1.1.
    let mut monitor = Command::new("nft")
        .args(["monitor"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let output = monitor.stdout.take().ok_or(io::ErrorKind::BrokenPipe)?;
    let mut lines = BufReader::new(output).lines();
    while let Some(line) = lines.next_line().await? {
        // The daemon deletes its own table too, to replace it in the same transaction. After a
        // moment only rules that someone else deleted or flushed are still missing.
        let tampered = line.contains("delete table inet ekorre")
            || line.contains("flush ruleset")
            || line.contains("flush table inet ekorre")
            || line.contains("delete chain inet ekorre")
            || line.contains("flush chain inet ekorre")
            || line.contains("delete rule inet ekorre");
        if tampered {
            sleep(QUIET).await;
            report_lost_rules(expected, events).await;
        }
    }
    Ok(())
}

async fn report_lost_rules(expected: &AtomicBool, events: &Sender<PlatformEvent>) {
    if expected.load(Ordering::SeqCst) && !firewall::is_loaded().await {
        warn!("another program removed the firewall rules");
        // The daemon answers this with a new block and a new exit check.
        let _ = events.send(PlatformEvent::RouteChanged);
    }
}

/// Runs until the process ends.
pub(super) async fn watch_network(routes: Routes, events: Sender<PlatformEvent>) {
    let groups = [
        MulticastGroup::Link,
        MulticastGroup::Ipv4Route,
        MulticastGroup::Ipv6Route,
    ];
    let (connection, _, mut messages) = match new_multicast_connection(&groups) {
        Ok(parts) => parts,
        Err(error) => {
            warn!(kind = %error.kind(), "cannot watch the network");
            return;
        }
    };
    tokio::spawn(connection);
    let mut uplink = routes.uplink().await.unwrap_or_default();
    let mut vpns = KnownVpns::default();
    loop {
        vpns.report(active_vpns(&routes).await, &events);
        if messages.next().await.is_none() {
            return;
        }
        while let Ok(Some(_)) = timeout(QUIET, messages.next()).await {}
        // Containers and other local links change routes too. Only the way out matters.
        let Ok(now) = routes.uplink().await else {
            continue;
        };
        if let Some(event) = uplink_event(&uplink, &now) {
            // Fails when nobody listens yet.
            let _ = events.send(event);
        }
        uplink = now;
    }
}

async fn active_vpns(routes: &Routes) -> Vec<String> {
    let links = routes.0.link().get().execute();
    links
        .filter_map(async |link| vpn_name(&link.ok()?))
        .collect()
        .await
}

fn vpn_name(link: &LinkMessage) -> Option<String> {
    let name = link
        .attributes
        .iter()
        .find_map(|attribute| match attribute {
            LinkAttribute::IfName(name) => Some(name.as_str()),
            _ => None,
        })?;
    let is_tunnel = link.attributes.iter().any(|attribute| match attribute {
        LinkAttribute::LinkInfo(infos) => infos
            .iter()
            .any(|info| matches!(info, LinkInfo::Kind(InfoKind::Wireguard | InfoKind::Tun))),
        _ => false,
    });
    if !is_tunnel || !link.header.flags.contains(LinkFlags::Up) || name == super::INTERFACE {
        return None;
    }
    // Virtual machines use bridged `tap` and `vnet` devices, which carry no traffic of the host.
    let is_bridged = link
        .attributes
        .iter()
        .any(|attribute| matches!(attribute, LinkAttribute::Controller(_)));
    if is_bridged {
        return None;
    }
    Some(match vpn::product(name) {
        Some(product) => product.to_owned(),
        None if name.starts_with("wg") => format!("WireGuard ({name})"),
        None => name.to_owned(),
    })
}
