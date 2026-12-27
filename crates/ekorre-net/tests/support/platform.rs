//! A platform that changes nothing and remembers what it was told.

use std::{
    collections::HashMap,
    io,
    net::{IpAddr, SocketAddr},
    os::fd::IntoRawFd,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use ekorre_net::{
    FirewallPolicy, PlatformError, PlatformEvent, PlatformNetwork, SessionUser, TunnelDevice,
};
use socket2::{Domain, Socket, Type};
use tokio::{
    net::TcpStream,
    sync::{Mutex as AsyncMutex, MutexGuard as AsyncMutexGuard, broadcast},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    Firewall(FirewallPolicy),
    BootBlock { enabled: bool, lan: bool },
    Pin(Vec<IpAddr>),
    OpenTunnel,
    CloseTunnel,
    SystemProxy(Option<SocketAddr>),
}

/// Starts with no firewall. The tunnel device is one end of a socket pair, so the real engine runs
/// on it and no privileges are needed.
pub struct TestPlatform {
    calls: Mutex<Vec<Call>>,
    firewall_fails: AtomicBool,
    firewall_loaded: AtomicBool,
    desktop_missing: AtomicBool,
    marked_sockets: AtomicUsize,
    /// Held by a test that wants routes to take time.
    routes: AsyncMutex<()>,
    /// Where `host:port` leads without a proxy.
    direct: Mutex<HashMap<String, SocketAddr>>,
    dialed_directly: Mutex<Vec<String>>,
    /// Reported by `system_resolvers`. Empty by default.
    resolvers: Mutex<Vec<IpAddr>>,
    /// The other end of the open tunnel. Dropping it ends the engine.
    tunnel: Mutex<Option<Socket>>,
    events: broadcast::Sender<PlatformEvent>,
}

impl Default for TestPlatform {
    fn default() -> Self {
        Self {
            calls: Mutex::default(),
            firewall_fails: AtomicBool::new(false),
            firewall_loaded: AtomicBool::new(false),
            desktop_missing: AtomicBool::new(false),
            marked_sockets: AtomicUsize::new(0),
            routes: AsyncMutex::default(),
            direct: Mutex::default(),
            dialed_directly: Mutex::default(),
            resolvers: Mutex::default(),
            tunnel: Mutex::default(),
            events: broadcast::Sender::new(16),
        }
    }
}

impl TestPlatform {
    /// As after a crash, or when the boot unit has run.
    pub fn with_firewall_loaded() -> Self {
        let platform = Self::default();
        platform.firewall_loaded.store(true, Ordering::SeqCst);
        platform
    }

    pub fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    /// The policy in force.
    pub fn firewall(&self) -> Option<FirewallPolicy> {
        let calls = self.calls.lock().unwrap();
        calls.iter().rev().find_map(|call| match call {
            Call::Firewall(policy) => Some(policy.clone()),
            _ => None,
        })
    }

    pub fn fail_firewall(&self, fails: bool) {
        self.firewall_fails.store(fails, Ordering::SeqCst);
    }

    /// As before the user logs in, when there is no session to change.
    pub fn hide_desktop(&self, is_missing: bool) {
        self.desktop_missing.store(is_missing, Ordering::SeqCst);
    }

    /// Until the guard is gone, `pin_upstreams` records its call and then waits.
    pub async fn hold_routes(&self) -> AsyncMutexGuard<'_, ()> {
        self.routes.lock().await
    }

    pub fn set_resolvers(&self, resolvers: Vec<IpAddr>) {
        *self.resolvers.lock().unwrap() = resolvers;
    }

    /// Makes `authority` lead to `server` for whoever uses no proxy.
    pub fn route_direct(&self, authority: &str, server: SocketAddr) {
        let mut direct = self.direct.lock().unwrap();
        direct.insert(authority.to_owned(), server);
    }

    /// Everything that was dialed without a proxy.
    pub fn dialed_directly(&self) -> Vec<String> {
        self.dialed_directly.lock().unwrap().clone()
    }

    pub fn marked_sockets(&self) -> usize {
        self.marked_sockets.load(Ordering::SeqCst)
    }

    pub fn emit(&self, event: PlatformEvent) {
        self.events.send(event).expect("the daemon listens");
    }

    /// Ends the tunnel device, as when something deletes it.
    pub fn break_tunnel(&self) {
        self.tunnel
            .lock()
            .unwrap()
            .take()
            .expect("a tunnel is open");
    }

    fn record(&self, call: Call) {
        self.calls.lock().unwrap().push(call);
    }
}

impl PlatformNetwork for TestPlatform {
    async fn apply_firewall(&self, policy: &FirewallPolicy) -> Result<(), PlatformError> {
        if self.firewall_fails.load(Ordering::SeqCst) {
            return Err(PlatformError::Failed("could not load the firewall".into()));
        }
        self.firewall_loaded
            .store(*policy != FirewallPolicy::Open, Ordering::SeqCst);
        self.record(Call::Firewall(policy.clone()));
        Ok(())
    }

    async fn is_firewall_loaded(&self) -> bool {
        self.firewall_loaded.load(Ordering::SeqCst)
    }

    async fn set_boot_block(&self, enabled: bool, lan: bool) -> Result<(), PlatformError> {
        self.record(Call::BootBlock { enabled, lan });
        Ok(())
    }

    async fn pin_upstreams(&self, upstreams: &[IpAddr]) -> Result<(), PlatformError> {
        self.record(Call::Pin(upstreams.to_vec()));
        drop(self.routes.lock().await);
        Ok(())
    }

    async fn open_tunnel(&self) -> Result<TunnelDevice, PlatformError> {
        self.record(Call::OpenTunnel);
        // STREAM works on both Linux and macOS (XNU lacks AF_UNIX SEQPACKET) and delivers EOF when
        // the far end drops.
        let (near, far) = Socket::pair(Domain::UNIX, Type::STREAM, None).unwrap();
        let mut settings = tun::configure();
        settings.tun_name("test0").raw_fd(near.into_raw_fd());
        *self.tunnel.lock().unwrap() = Some(far);
        Ok(TunnelDevice {
            device: tun::create_as_async(&settings).unwrap(),
            interface: "test0".to_owned(),
        })
    }

    async fn close_tunnel(&self) -> Result<(), PlatformError> {
        self.tunnel.lock().unwrap().take();
        self.record(Call::CloseTunnel);
        Ok(())
    }

    fn mark(&self, _: &Socket) -> io::Result<()> {
        self.marked_sockets.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn dial_direct(&self, host: &str, port: u16) -> io::Result<TcpStream> {
        let authority = format!("{host}:{port}");
        let server = self.direct.lock().unwrap().get(&authority).copied();
        self.dialed_directly.lock().unwrap().push(authority);
        TcpStream::connect(server.ok_or(io::ErrorKind::HostUnreachable)?).await
    }

    async fn set_system_proxy(
        &self,
        _: &SessionUser,
        proxy: Option<SocketAddr>,
    ) -> Result<(), PlatformError> {
        if self.desktop_missing.load(Ordering::SeqCst) {
            return Err(PlatformError::Failed(
                "could not change the desktop proxy".into(),
            ));
        }
        self.record(Call::SystemProxy(proxy));
        Ok(())
    }

    fn system_resolvers(&self) -> Vec<IpAddr> {
        self.resolvers.lock().unwrap().clone()
    }

    fn events(&self) -> broadcast::Receiver<PlatformEvent> {
        self.events.subscribe()
    }
}
