//! The single owner of every connection through a proxy.

use std::{
    io,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use ekorre_core::{CheckUrl, Scheme, UpstreamFailure, UpstreamProxy};
use rustls::{ClientConfig, pki_types::ServerName};
use rustls_platform_verifier::ConfigVerifierExt;
use tokio::{
    io::{AsyncBufRead, AsyncRead, AsyncReadExt, AsyncWrite, BufReader, ReadBuf},
    net::{TcpStream, UdpSocket},
    sync::broadcast,
    time::{Instant, timeout, timeout_at},
};
use tokio_rustls::{TlsConnector, client::TlsStream};

use crate::{
    dialer::Dialer,
    handshake,
    meter::{Meter, Metered},
    socks5,
};

/// For the dial and the handshake together.
const CONNECT_LIMIT: Duration = Duration::from_secs(15);
/// For the answer to `UDP ASSOCIATE`, which waits for no destination. Some proxies never give one,
/// and every connect asks.
const ASSOCIATE_LIMIT: Duration = Duration::from_secs(5);

/// Where a connection through a proxy ends. Build a name with [`Target::named`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Goes to the proxy unresolved.
    Domain(String, u16),
    Ip(SocketAddr),
}

impl Target {
    /// `None` when the text is no host name. A name from a client reaches the proxy inside an HTTP
    /// request or a SOCKS message, so a line break or a long name must not get through.
    pub fn named(host: &str, port: u16) -> Option<Self> {
        if port == 0 {
            return None;
        }
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Some(Self::Ip(SocketAddr::new(ip, port)));
        }
        let is_name = (1..=255).contains(&host.len())
            && host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte));
        is_name.then(|| Self::Domain(host.to_owned(), port))
    }

    /// The web service at `url`.
    pub(crate) fn service(url: &CheckUrl) -> Self {
        Self::named(url.host(), url.port()).expect("a `CheckUrl` takes only host names that fit")
    }

    /// Another port of the same host.
    pub(crate) fn with_port(&self, port: u16) -> Self {
        match self {
            Self::Domain(name, _) => Self::Domain(name.clone(), port),
            Self::Ip(address) => Self::Ip(SocketAddr::new(address.ip(), port)),
        }
    }

    pub fn port(&self) -> u16 {
        match self {
            Self::Domain(_, port) => *port,
            Self::Ip(address) => address.port(),
        }
    }

    /// `host:port`, with brackets around an IPv6 address.
    pub(crate) fn authority(&self) -> String {
        match self {
            Self::Domain(name, port) => format!("{name}:{port}"),
            Self::Ip(address) => address.to_string(),
        }
    }
}

/// Whose fault a failure is. Only `Proxy` can justify leaving the proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The proxy cannot be reached or logged in to, or the data cap stops all traffic.
    Proxy,
    /// This one destination failed. Other connections can still work.
    Target,
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{failure}")]
pub struct ConnectError {
    pub failure: UpstreamFailure,
    pub scope: Scope,
}

impl ConnectError {
    pub(crate) fn proxy(failure: UpstreamFailure) -> Self {
        Self {
            failure,
            scope: Scope::Proxy,
        }
    }

    pub(crate) fn target(failure: UpstreamFailure) -> Self {
        Self {
            failure,
            scope: Scope::Target,
        }
    }
}

/// A failed connection, for the daemon. It decides about failover and tells clients about ports.
#[derive(Clone, Debug)]
pub struct Report {
    pub via: UpstreamProxy,
    pub error: ConnectError,
}

/// TLS settings that trust what the operating system trusts. Nothing can turn verification off.
pub fn platform_tls() -> Result<Arc<ClientConfig>, rustls::Error> {
    let config = ClientConfig::with_platform_verifier()?;
    Ok(Arc::new(config))
}

/// Opens connections through proxies. Every proxied byte passes through one of these, so the data
/// cap and the classification of errors live here and nowhere else. Clones share everything.
#[derive(Clone)]
pub struct Connector(Arc<Shared>);

struct Shared {
    dialer: Dialer,
    meter: Meter,
    tls: TlsConnector,
    reports: broadcast::Sender<Report>,
}

impl Connector {
    /// `tls` is [`platform_tls`], except in tests.
    pub fn new(dialer: Dialer, meter: Meter, tls: Arc<ClientConfig>) -> Self {
        Self(Arc::new(Shared {
            dialer,
            meter,
            tls: tls.into(),
            reports: broadcast::Sender::new(64),
        }))
    }

    pub fn dialer(&self) -> &Dialer {
        &self.0.dialer
    }

    pub fn meter(&self) -> &Meter {
        &self.0.meter
    }

    /// Every failed connection from now on.
    pub fn reports(&self) -> broadcast::Receiver<Report> {
        self.0.reports.subscribe()
    }

    /// Opens a connection to `to` through `via`. The daemon must have resolved and admitted `via`.
    pub async fn connect(
        &self,
        via: &UpstreamProxy,
        to: &Target,
    ) -> Result<ProxiedStream, ConnectError> {
        self.report(via, self.open(via, to).await)
    }

    async fn open(&self, via: &UpstreamProxy, to: &Target) -> Result<ProxiedStream, ConnectError> {
        let deadline = Instant::now() + CONNECT_LIMIT;
        let (mut stream, _) = self.dial(via, deadline).await?;
        if via.scheme == Scheme::Socks5 {
            log_in(&mut stream, via, deadline).await?;
        }
        let handshake = async {
            match via.scheme {
                Scheme::Http | Scheme::Https => handshake::http_connect(&mut stream, via, to).await,
                Scheme::Socks4 => handshake::socks4_connect(&mut stream, via, to).await,
                Scheme::Socks5 => handshake::socks5_command(&mut stream, socks5::CONNECT, to)
                    .await
                    .map(drop),
            }
        };
        // The proxy took the connection. It may be waiting for a slow destination.
        timeout_at(deadline, handshake)
            .await
            .unwrap_or(Err(ConnectError::target(UpstreamFailure::Timeout)))?;
        Ok(stream)
    }

    /// Asks a SOCKS5 proxy to relay datagrams.
    pub async fn associate_udp(&self, via: &UpstreamProxy) -> Result<ProxiedUdp, ConnectError> {
        self.report(via, self.open_udp(via).await)
    }

    async fn open_udp(&self, via: &UpstreamProxy) -> Result<ProxiedUdp, ConnectError> {
        let unsupported = || ConnectError::target(UpstreamFailure::UdpUnsupported);
        if via.scheme != Scheme::Socks5 {
            return Err(unsupported());
        }
        let deadline = Instant::now() + CONNECT_LIMIT;
        let (mut control, proxy) = self.dial(via, deadline).await?;
        log_in(&mut control, via, deadline).await?;
        // The client does not know its own port yet, and says so with zeros.
        let any = Target::Ip(SocketAddr::from(([0, 0, 0, 0], 0)));
        let command = handshake::socks5_command(&mut control, socks5::UDP_ASSOCIATE, &any);
        // The proxy took the login, so it works. It only ignores what it does not know.
        let bound = timeout(ASSOCIATE_LIMIT, command)
            .await
            .unwrap_or(Err(unsupported()))?;
        let relay = match bound {
            Target::Ip(relay)
                if relay.port() != 0 && (relay.ip().is_unspecified() || relay.ip() == proxy) =>
            {
                SocketAddr::new(proxy, relay.port())
            }
            // The firewall admits only a real port on the proxy itself.
            _ => return Err(unsupported()),
        };
        let socket = self
            .0
            .dialer
            .udp(relay)
            .await
            .map_err(|_| ConnectError::proxy(UpstreamFailure::Unreachable))?;
        Ok(ProxiedUdp {
            control,
            socket,
            meter: self.0.meter.clone(),
        })
    }

    async fn dial(
        &self,
        via: &UpstreamProxy,
        deadline: Instant,
    ) -> Result<(ProxiedStream, IpAddr), ConnectError> {
        if self.0.meter.is_capped() {
            return Err(ConnectError::proxy(UpstreamFailure::DataCapReached));
        }
        let dial = async {
            let (socket, address) = self.0.dialer.connect(&via.host, via.port).await?;
            // Below TLS, because the provider bills what crosses the wire.
            let socket = Metered::new(socket, self.0.meter.clone());
            let transport = if via.scheme == Scheme::Https {
                let name = ServerName::try_from(via.host.clone())
                    .map_err(|_| UpstreamFailure::TlsFailed)?;
                let stream = self.0.tls.connect(name, socket).await.map_err(|error| {
                    let capped = error
                        .get_ref()
                        .and_then(|inner| inner.downcast_ref::<UpstreamFailure>())
                        == Some(&UpstreamFailure::DataCapReached)
                        || self.0.meter.is_capped();
                    if capped {
                        UpstreamFailure::DataCapReached
                    } else {
                        UpstreamFailure::TlsFailed
                    }
                })?;
                Transport::Tls(Box::new(stream))
            } else {
                Transport::Plain(socket)
            };
            Ok((ProxiedStream(BufReader::new(transport)), address))
        };
        timeout_at(deadline, dial)
            .await
            .unwrap_or(Err(UpstreamFailure::Timeout))
            .map_err(ConnectError::proxy)
    }

    pub(crate) fn tls(&self) -> &TlsConnector {
        &self.0.tls
    }

    fn report<T>(
        &self,
        via: &UpstreamProxy,
        result: Result<T, ConnectError>,
    ) -> Result<T, ConnectError> {
        if let Err(error) = &result {
            // Fails when nobody listens, and then nobody needs to know.
            let _ = self.0.reports.send(Report {
                via: via.clone(),
                error: error.clone(),
            });
        }
        result
    }
}

/// The proxy does not know the destination yet, so its silence is its own fault.
async fn log_in(
    stream: &mut ProxiedStream,
    via: &UpstreamProxy,
    deadline: Instant,
) -> Result<(), ConnectError> {
    timeout_at(deadline, handshake::socks5_log_in(stream, via))
        .await
        .unwrap_or(Err(ConnectError::proxy(UpstreamFailure::Timeout)))
}

enum Transport {
    Plain(Metered<TcpStream>),
    Tls(Box<TlsStream<Metered<TcpStream>>>),
}

/// An open connection to the target. The buffer keeps bytes that arrived together with the end of
/// the handshake.
pub struct ProxiedStream(BufReader<Transport>);

/// Datagrams through a SOCKS5 proxy. The relay lives as long as the TCP connection beside it.
pub struct ProxiedUdp {
    control: ProxiedStream,
    socket: UdpSocket,
    meter: Meter,
}

impl ProxiedUdp {
    /// Sends one SOCKS5 datagram, header included.
    pub async fn send_frame(&self, frame: &[u8]) -> io::Result<()> {
        if self.meter.is_capped() {
            return Err(io::Error::other(UpstreamFailure::DataCapReached));
        }
        let up = self.socket.send(frame).await? as u64;
        self.meter.add(ekorre_core::ByteCount { up, down: 0 });
        Ok(())
    }

    /// Waits for the next SOCKS5 datagram. Fails when the proxy ends the relay and at the data cap.
    /// Dropping the future loses nothing.
    pub async fn receive_frame(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.meter.is_capped() {
            return Err(io::Error::other(UpstreamFailure::DataCapReached));
        }
        let mut unexpected = [0; 1];
        let mut capped = self.meter.capped();
        tokio::select! {
            biased;
            _ = capped.wait_for(|reached| *reached) => {
                Err(io::Error::other(UpstreamFailure::DataCapReached))
            }
            ended = self.control.read(&mut unexpected) => {
                Err(ended.err().unwrap_or(io::ErrorKind::UnexpectedEof.into()))
            }
            received = self.socket.recv(buffer) => {
                if self.meter.is_capped() {
                    return Err(io::Error::other(UpstreamFailure::DataCapReached));
                }
                let length = received?;
                self.meter.add(ekorre_core::ByteCount { up: 0, down: length as u64 });
                Ok(length)
            }
        }
    }
}

/// Forwards one poll method to whichever transport is in use.
macro_rules! each_transport {
    ($self:ident, $socket:ident => $call:expr) => {
        match $self.get_mut() {
            Transport::Plain(socket) => {
                let $socket = Pin::new(socket);
                $call
            }
            Transport::Tls(socket) => {
                let $socket = Pin::new(socket);
                $call
            }
        }
    };
}

impl AsyncRead for Transport {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        each_transport!(self, socket => socket.poll_read(cx, buffer))
    }
}

impl AsyncWrite for Transport {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        each_transport!(self, socket => socket.poll_write(cx, bytes))
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        each_transport!(self, socket => socket.poll_flush(cx))
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        each_transport!(self, socket => socket.poll_shutdown(cx))
    }
}

impl AsyncRead for ProxiedStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buffer)
    }
}

impl AsyncBufRead for ProxiedStream {
    fn poll_fill_buf(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<&[u8]>> {
        Pin::new(&mut self.get_mut().0).poll_fill_buf(cx)
    }

    fn consume(mut self: Pin<&mut Self>, amount: usize) {
        Pin::new(&mut self.0).consume(amount);
    }
}

impl AsyncWrite for ProxiedStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}
