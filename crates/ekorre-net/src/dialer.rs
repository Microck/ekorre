//! Opens every outbound socket of the daemon and looks up the names of proxies.

use std::{
    collections::HashMap,
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    pin::Pin,
    str::FromStr,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use ekorre_core::UpstreamFailure;
use hickory_proto::{
    op::{Message, MessageType, OpCode, Query, ResponseCode},
    rr::{Name, RData, RecordType},
};
use socket2::{Domain, Protocol, SockAddr, Socket, TcpKeepalive, Type};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpSocket, TcpStream, UdpSocket},
    time::timeout,
};

use crate::platform::PlatformNetwork;

const ANSWER_LIMIT: Duration = Duration::from_secs(2);
/// For one address. A name can have several, and a dead one must leave time for the next.
const ADDRESS_LIMIT: Duration = Duration::from_secs(5);

type Mark = dyn Fn(&Socket) -> io::Result<()> + Send + Sync;
type Direct = dyn Fn(String, u16) -> DirectDial + Send + Sync;
type DirectDial = Pin<Box<dyn Future<Output = io::Result<TcpStream>> + Send>>;

/// The only code that opens an outbound socket. The platform marks each one, so that the firewall
/// can tell it from the sockets of other programs. [`Dialer::direct`] is the one exception.
pub struct Dialer {
    mark: Box<Mark>,
    direct: Box<Direct>,
    resolvers: Box<dyn Fn() -> Vec<IpAddr> + Send + Sync>,
    /// The addresses that the daemon admitted through the firewall, by proxy name.
    resolved: Mutex<HashMap<String, Vec<IpAddr>>>,
}

impl Dialer {
    pub fn new(platform: Arc<impl PlatformNetwork>) -> Self {
        let marker = Arc::clone(&platform);
        let direct = Arc::clone(&platform);
        Self {
            mark: Box::new(move |socket| marker.mark(socket)),
            direct: Box::new(move |host, port| {
                let platform = Arc::clone(&direct);
                Box::pin(async move { platform.dial_direct(&host, port).await })
            }),
            resolvers: Box::new(move || platform.system_resolvers()),
            resolved: Mutex::default(),
        }
    }

    /// Whether resolving `host` sends DNS queries to `system_resolvers()`.
    pub fn needs_lookup(host: &str) -> bool {
        without_lookup(host).is_none()
    }

    /// Looks up a proxy and remembers the result for [`Dialer::connect`]. The caller must admit
    /// these addresses before anything dials them.
    pub async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, UpstreamFailure> {
        if let Some(addresses) = without_lookup(host) {
            return Ok(addresses);
        }
        let addresses = self
            .look_up(host)
            .await
            .ok_or(UpstreamFailure::GatewayUnresolved)?;
        self.resolved
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(host.to_owned(), addresses.clone());
        Ok(addresses)
    }

    /// Dials the addresses found by [`Dialer::resolve`], one after the other.
    pub(crate) async fn connect(
        &self,
        host: &str,
        port: u16,
    ) -> Result<(TcpStream, IpAddr), UpstreamFailure> {
        let addresses = without_lookup(host)
            .or_else(|| {
                let resolved = self.resolved.lock().unwrap_or_else(PoisonError::into_inner);
                resolved.get(host).cloned()
            })
            .ok_or(UpstreamFailure::GatewayUnresolved)?;
        let mut failure = UpstreamFailure::Unreachable;
        for address in addresses {
            match timeout(ADDRESS_LIMIT, self.tcp((address, port).into())).await {
                Ok(Ok(stream)) => return Ok((stream, address)),
                Ok(Err(_)) => failure = UpstreamFailure::Unreachable,
                Err(_) => failure = UpstreamFailure::Timeout,
            }
        }
        Err(failure)
    }

    /// Connects without a proxy, as any other program does. Only for [`crate::Road::Direct`].
    pub(crate) async fn direct(&self, host: &str, port: u16) -> io::Result<TcpStream> {
        (self.direct)(host.to_owned(), port).await
    }

    /// A UDP socket that exchanges datagrams with `peer` only.
    pub(crate) async fn udp(&self, peer: SocketAddr) -> io::Result<UdpSocket> {
        let socket = self.socket(peer, Type::DGRAM, Protocol::UDP)?;
        let any: IpAddr = match peer {
            SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
            SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
        };
        socket.bind(&SockAddr::from(SocketAddr::from((any, 0))))?;
        let socket = UdpSocket::from_std(socket.into())?;
        socket.connect(peer).await?;
        Ok(socket)
    }

    async fn tcp(&self, peer: SocketAddr) -> io::Result<TcpStream> {
        let socket = self.socket(peer, Type::STREAM, Protocol::TCP)?;
        // Finds a proxy that went away while a connection was idle.
        socket.set_tcp_keepalive(
            &TcpKeepalive::new()
                .with_time(Duration::from_secs(30))
                .with_interval(Duration::from_secs(10)),
        )?;
        let stream = TcpSocket::from_std_stream(socket.into())
            .connect(peer)
            .await?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }

    fn socket(&self, peer: SocketAddr, kind: Type, protocol: Protocol) -> io::Result<Socket> {
        let socket = Socket::new(Domain::for_address(peer), kind, Some(protocol))?;
        socket.set_nonblocking(true)?;
        (self.mark)(&socket)?;
        Ok(socket)
    }

    /// Asks each resolver in turn, twice over, because one lost datagram must not fail a connect.
    async fn look_up(&self, host: &str) -> Option<Vec<IpAddr>> {
        let name = Name::from_str(&format!("{}.", host.trim_end_matches('.'))).ok()?;
        let resolvers = (self.resolvers)();
        for resolver in resolvers.iter().chain(&resolvers) {
            let server = SocketAddr::new(*resolver, 53);
            let (v4, v6) = tokio::join!(
                self.ask(server, &name, RecordType::A),
                self.ask(server, &name, RecordType::AAAA),
            );
            let both_answered = v4.is_ok() && v6.is_ok();
            let addresses: Vec<IpAddr> = [v4, v6].into_iter().flatten().flatten().collect();
            if !addresses.is_empty() {
                return Some(addresses);
            }
            if both_answered {
                // Both A and AAAA succeeded with no addresses. Another resolver would say the same.
                return None;
            }
        }
        None
    }

    async fn ask(
        &self,
        server: SocketAddr,
        name: &Name,
        kind: RecordType,
    ) -> io::Result<Vec<IpAddr>> {
        let mut id = [0; 2];
        getrandom::fill(&mut id).map_err(io::Error::other)?;
        let query = Query::query(name.clone(), kind);
        let mut request = Message::new(u16::from_be_bytes(id), MessageType::Query, OpCode::Query);
        request.metadata.recursion_desired = true;
        request.add_query(query);
        let request_bytes = request.to_vec().map_err(io::Error::other)?;

        let reply = timeout(
            ANSWER_LIMIT,
            self.exchange_udp(server, &request, &request_bytes),
        )
        .await??;
        let reply = if reply.metadata.truncation {
            timeout(
                ANSWER_LIMIT,
                self.exchange_tcp(server, &request, &request_bytes),
            )
            .await??
        } else {
            reply
        };
        match reply.metadata.response_code {
            ResponseCode::NoError | ResponseCode::NXDomain => Ok(reply
                .answers
                .iter()
                .filter_map(|record| match &record.data {
                    RData::A(address) => Some(IpAddr::V4(address.0)),
                    RData::AAAA(address) => Some(IpAddr::V6(address.0)),
                    _ => None,
                })
                .collect()),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    async fn exchange_udp(
        &self,
        server: SocketAddr,
        request: &Message,
        request_bytes: &[u8],
    ) -> io::Result<Message> {
        let socket = self.udp(server).await?;
        socket.send(request_bytes).await?;
        let mut buffer = [0; 4096];
        loop {
            let length = socket.recv(&mut buffer).await?;
            // Anything else is a late or forged datagram, and the real answer can still come.
            if let Ok(reply) = Message::from_vec(&buffer[..length])
                && answers(&reply, request)
            {
                return Ok(reply);
            }
        }
    }

    async fn exchange_tcp(
        &self,
        server: SocketAddr,
        request: &Message,
        request_bytes: &[u8],
    ) -> io::Result<Message> {
        let mut stream = self.tcp(server).await?;
        let length = u16::try_from(request_bytes.len()).map_err(io::Error::other)?;
        stream
            .write_all(&[&length.to_be_bytes(), request_bytes].concat())
            .await?;
        let length = stream.read_u16().await?;
        let mut buffer = vec![0; length.into()];
        stream.read_exact(&mut buffer).await?;
        match Message::from_vec(&buffer) {
            Ok(reply) if answers(&reply, request) => Ok(reply),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }
}

/// Literal addresses, and `localhost`, which RFC 6761 keeps away from DNS.
fn without_lookup(host: &str) -> Option<Vec<IpAddr>> {
    let trimmed = host.strip_suffix('.').unwrap_or(host);
    let is_localhost = trimmed.eq_ignore_ascii_case("localhost")
        || trimmed.rsplit_once('.').is_some_and(|(prefix, suffix)| {
            !prefix.is_empty() && suffix.eq_ignore_ascii_case("localhost")
        });
    if is_localhost {
        return Some(vec![Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()]);
    }
    host.parse().ok().map(|address| vec![address])
}

fn answers(reply: &Message, request: &Message) -> bool {
    reply.metadata.message_type == MessageType::Response
        && reply.metadata.id == request.metadata.id
        && reply.queries == request.queries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_lookup_handles_uppercase_and_trailing_dot_localhost() {
        let expected = Some(vec![Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()]);
        for host in [
            "localhost",
            "LOCALHOST",
            "localhost.",
            "LOCALHOST.",
            "sub.LOCALHOST.",
        ] {
            assert_eq!(without_lookup(host), expected, "{host}");
        }
        assert_eq!(without_lookup(".localhost"), None);
        assert_eq!(without_lookup("localhost.example.com"), None);
    }
}
