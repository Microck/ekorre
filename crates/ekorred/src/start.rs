//! Brings the daemon up. The order matters: the block comes before everything else.

use std::{
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use ekorre_core::{ErrorReason, GeoDb, UnixMillis, UsageLedger, ipc::IpcAddress};
use ekorre_net::{
    Connector, Dialer, FirewallPolicy, Meter, PlatformError, PlatformNetwork, SessionUser,
    TlsConfig,
};
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{info, warn};

use crate::{
    daemon::{Channels, Daemon},
    network::Network,
    server::{self, ServerError},
    state_dir::StateDir,
    store::Store,
    updates::{self, Updates},
};

pub struct Options {
    pub address: IpcAddress,
    pub state_dir: PathBuf,
    /// The DB-IP database. Without it every exit country is unknown.
    pub countries: PathBuf,
    pub updates: Updates,
}

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("the state directory cannot be opened: {}", .0.kind())]
    StateDir(io::Error),
    #[error(transparent)]
    Server(#[from] ServerError),
}

/// Runs until `stop` completes. `ready` is called when clients can connect.
pub async fn run<P: PlatformNetwork>(
    options: Options,
    platform: Arc<P>,
    tls: Arc<TlsConfig>,
    ready: impl FnOnce(),
    stop: impl Future<Output = ()>,
) -> Result<(), StartError> {
    let state_dir = StateDir::open(&options.state_dir).map_err(StartError::StateDir)?;
    let Footing {
        store,
        was_loaded,
        is_blocking,
        blocked,
    } = block_first(&*platform, &state_dir).await;
    // The user in the saved file counts, not this one.
    let user = state_dir.access().users.into_iter().next().map(SessionUser);
    let unrestored = undo_last_run(&*platform, user.as_ref()).await;

    let settings = store.as_ref().map(Store::settings).ok();
    let cap = settings.and_then(|settings| settings.monthly_cap_bytes);
    // Without the settings only the stricter answer is safe.
    let allow_lan = settings.is_some_and(|settings| settings.allow_lan);
    let dialer = Dialer::new(Arc::clone(&platform));
    let connector = Connector::new(dialer, count_usage(&state_dir, cap), tls);

    let (messages, inbox) = mpsc::unbounded_channel();
    let (network, commands) = mpsc::unbounded_channel();
    let (route, tunnel_route) = watch::channel(None);
    let events = broadcast::Sender::new(256);
    let platform_events = platform.events();
    let task = Network::new(
        platform,
        connector.clone(),
        tunnel_route,
        messages.clone(),
        allow_lan,
        is_blocking,
        unrestored,
    );
    let network_task = tokio::spawn(task.run(commands));
    let server = server::start(
        &options.address,
        options.state_dir,
        messages.clone(),
        events.clone(),
        options.updates.installer.is_some(),
    )?;

    let channels = Channels {
        network,
        route,
        messages,
        events,
    };
    let countries = open_countries(&options.countries);
    updates::clean_up(&options.updates, state_dir.path());
    let mut daemon = Daemon::new(
        store,
        state_dir,
        user,
        connector,
        countries,
        channels,
        options.updates,
    );
    daemon.begin(was_loaded, blocked);
    ready();
    info!("ready");
    daemon.serve(inbox, platform_events, stop).await;
    // What the daemon still ordered gets done, such as opening the firewall after a disconnect.
    let _ = network_task.await;
    server.stop().await;
    Ok(())
}

/// What the daemon stands on after the first look at the firewall and the files.
struct Footing {
    store: Result<Store, ErrorReason>,
    /// Rules of an earlier run or of the boot unit were there.
    was_loaded: bool,
    /// Whether a block should be in place now.
    is_blocking: bool,
    blocked: Result<(), PlatformError>,
}

/// Blocks before anything that can fail or take time. The settings come after that, and may open
/// the local network or ask for a block of their own.
async fn block_first(platform: &impl PlatformNetwork, state_dir: &StateDir) -> Footing {
    let was_loaded = platform.is_firewall_loaded().await;
    let mut blocked = Ok(());
    if was_loaded {
        blocked = platform.apply_firewall(&FirewallPolicy::block(false)).await;
    }
    let store = Store::open(state_dir);
    let mut is_blocking = was_loaded;
    // Without the settings the first block stays as it is.
    if let Ok(store) = &store {
        let settings = store.settings();
        is_blocking |= settings.block_when_disconnected && settings.can_block_while_idle();
        if is_blocking {
            let policy = FirewallPolicy::block(settings.allow_lan);
            blocked = platform.apply_firewall(&policy).await;
        }
    }
    Footing {
        store,
        was_loaded,
        is_blocking,
        blocked,
    }
}

/// Removes what a daemon left behind that did not stop in order. The block is in place, so DNS that
/// works again cannot leak. Always attempts desktop proxy restore even if `access.json` is empty,
/// because platform restore reads `system-proxy.json` directly.
async fn undo_last_run(
    platform: &impl PlatformNetwork,
    user: Option<&SessionUser>,
) -> Option<SessionUser> {
    if let Err(error) = platform.close_tunnel().await {
        warn!(detail = %error, "could not restore the network settings");
    }
    let restore_user = user
        .cloned()
        .unwrap_or_else(|| SessionUser(Default::default()));
    let error = platform.set_system_proxy(&restore_user, None).await.err()?;
    // Usual after a reboot, because nobody has logged in yet. The network task tries again.
    warn!(detail = %error, "could not restore the desktop proxy yet");
    Some(restore_user)
}

fn count_usage(state_dir: &StateDir, cap: Option<u64>) -> Meter {
    let now = UnixMillis::from(SystemTime::now());
    let ledger = match state_dir.usage() {
        Some(usage) => UsageLedger::resume(usage, now),
        None => UsageLedger::new(now),
    };
    Meter::new(ledger, cap)
}

fn open_countries(path: &Path) -> Option<Arc<GeoDb>> {
    GeoDb::open(path)
        .inspect_err(|_| warn!("the country database is missing, so exit countries are unknown"))
        .ok()
        .map(Arc::new)
}
