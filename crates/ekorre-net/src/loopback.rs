//! The proxy that programs on this machine talk to. It speaks SOCKS5 and HTTP on one port of
//! `127.0.0.1` and hands every connection to the [`Connector`].

use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
};

use ekorre_core::{Credentials, UpstreamFailure, UpstreamProxy};
use tokio::{
    io::{
        AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader, copy,
        copy_bidirectional, sink, split,
    },
    net::{TcpListener, TcpStream, UdpSocket},
    sync::watch,
    task::{JoinHandle, JoinSet},
    time::{Duration, timeout},
};
use tracing::debug;

use crate::{
    connector::{Connector, ProxiedStream, Target},
    http::{self, Forward, ProxyRequest},
    socks5,
};

/// For the request. The connection to the target has its own limit.
const REQUEST_LIMIT: Duration = Duration::from_secs(30);

#[derive(Clone)]
pub enum Access {
    /// Every client must present this login.
    Login(Credentials),
    /// Desktop proxy settings cannot reliably carry a login. Only system-proxy mode uses this.
    Open,
}

/// Listens until it is dropped, which also closes its connections.
pub struct LoopbackServer {
    address: SocketAddr,
    serve: JoinHandle<()>,
}

#[derive(Clone)]
struct Session {
    access: Access,
    route: watch::Receiver<Option<UpstreamProxy>>,
    connector: Connector,
}

impl LoopbackServer {
    /// `route` holds the current upstream. `None` refuses every connection, and a change closes the
    /// connections of the old upstream, because they would still leave from the old country.
    pub async fn bind(
        access: Access,
        route: watch::Receiver<Option<UpstreamProxy>>,
        connector: Connector,
    ) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let session = Session {
            access,
            route,
            connector,
        };
        Ok(Self {
            address,
            serve: tokio::spawn(accept_all(listener, session)),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.address
    }
}

impl Drop for LoopbackServer {
    fn drop(&mut self) {
        self.serve.abort();
    }
}

async fn accept_all(listener: TcpListener, session: Session) {
    // Dropped together with this task, and aborts the connections.
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((client, _)) => {
                    let session = session.clone();
                    connections.spawn(async move {
                        // Clients come and go, and their errors are their own.
                        if let Err(error) = session.serve(client).await {
                            debug!(kind = %error.kind(), "a local connection ended early");
                        }
                    });
                }
                // Usually the limit on open files. Give running connections time to end.
                Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
            },
            Some(_) = connections.join_next() => {}
        }
    }
}

type Client = BufReader<TcpStream>;

impl Session {
    async fn serve(mut self, client: TcpStream) -> io::Result<()> {
        client.set_nodelay(true)?;
        let mut client = BufReader::new(client);
        let upstream = self.route.borrow_and_update().clone();
        let first = timeout(REQUEST_LIMIT, client.fill_buf())
            .await??
            .first()
            .copied();
        let Some(first) = first else {
            return Ok(());
        };
        let mut route = self.route.clone();
        let served = async {
            if first == socks5::VERSION {
                self.serve_socks5(&mut client, upstream.as_ref()).await
            } else {
                self.serve_http(&mut client, upstream.as_ref()).await
            }
        };
        tokio::select! {
            result = served => result,
            // `changed()` tracks the channel version, so an A -> None -> A bounce still tears down
            // connections started on the earlier route (and ends if the sender drops).
            _ = route.changed() => Ok(()),
        }
    }

    async fn serve_socks5(
        &self,
        client: &mut Client,
        upstream: Option<&UpstreamProxy>,
    ) -> io::Result<()> {
        let request = timeout(REQUEST_LIMIT, self.accept_socks5(client)).await??;
        let Some((command, target)) = request else {
            return Ok(());
        };
        match command {
            socks5::CONNECT => match self.open(upstream, &target).await {
                Ok(mut stream) => {
                    // Clients ignore the bound address of a CONNECT.
                    answer_socks5(client, socks5::reply::SUCCEEDED, unspecified()).await?;
                    relay(client, &mut stream).await
                }
                Err(failure) => answer_socks5(client, socks5_code(&failure), unspecified()).await,
            },
            socks5::UDP_ASSOCIATE => self.serve_udp(client, upstream).await,
            _ => {
                let code = socks5::reply::COMMAND_UNSUPPORTED;
                answer_socks5(client, code, unspecified()).await
            }
        }
    }

    /// `None` when the client was turned away.
    async fn accept_socks5(&self, client: &mut Client) -> io::Result<Option<(u8, Target)>> {
        if client.read_u8().await? != socks5::VERSION {
            return Ok(None);
        }
        let mut methods = vec![0; client.read_u8().await?.into()];
        client.read_exact(&mut methods).await?;
        // `tun2proxy` offers "no login" first. Taking the first offer would let in every program
        // on this machine.
        let method = match self.access {
            Access::Login(_) => socks5::PASSWORD_LOGIN,
            Access::Open => socks5::NO_LOGIN,
        };
        if !methods.contains(&method) {
            client
                .write_all(&[socks5::VERSION, socks5::NO_METHOD])
                .await?;
            return Ok(None);
        }
        client.write_all(&[socks5::VERSION, method]).await?;
        if let Access::Login(expected) = &self.access {
            let auth_version = client.read_u8().await?;
            let mut username = vec![0; client.read_u8().await?.into()];
            client.read_exact(&mut username).await?;
            let mut password = vec![0; client.read_u8().await?.into()];
            client.read_exact(&mut password).await?;
            let is_valid = auth_version == socks5::LOGIN_VERSION
                && username == expected.username.as_bytes()
                && password == expected.password.expose().as_bytes();
            client
                .write_all(&[socks5::LOGIN_VERSION, u8::from(!is_valid)])
                .await?;
            if !is_valid {
                return Ok(None);
            }
        }
        let mut head = [0; 3];
        client.read_exact(&mut head).await?;
        if head[0] != socks5::VERSION || head[2] != 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(Some((head[1], socks5::read_target(client).await?)))
    }

    async fn serve_udp(
        &self,
        client: &mut Client,
        upstream: Option<&UpstreamProxy>,
    ) -> io::Result<()> {
        let relay = match upstream {
            Some(via) => self
                .connector
                .associate_udp(via)
                .await
                .map_err(|error| error.failure),
            None => Err(UpstreamFailure::Unreachable),
        };
        let mut relay = match relay {
            Ok(relay) => relay,
            Err(failure) => {
                return answer_socks5(client, socks5_code(&failure), unspecified()).await;
            }
        };
        let local = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        // `tun2proxy` gets nothing back through an unspecified address.
        answer_socks5(client, socks5::reply::SUCCEEDED, local.local_addr()?).await?;

        let mut outgoing = vec![0; usize::from(u16::MAX)];
        let mut incoming = vec![0; usize::from(u16::MAX)];
        let mut unexpected = [0; 1];
        let mut peer = None;
        loop {
            tokio::select! {
                received = local.recv_from(&mut outgoing) => {
                    let (length, sender) = received?;
                    // The first sender owns the relay. Another program could guess the port.
                    if *peer.get_or_insert(sender) == sender
                        && socks5::is_whole_datagram(&outgoing[..length])
                    {
                        relay.send_frame(&outgoing[..length]).await?;
                    }
                }
                received = relay.receive_frame(&mut incoming) => {
                    let length = received?;
                    if let Some(peer) = peer {
                        local.send_to(&incoming[..length], peer).await?;
                    }
                }
                // The relay lives as long as this connection.
                _ = client.read(&mut unexpected) => return Ok(()),
            }
        }
    }

    async fn serve_http(
        &self,
        client: &mut Client,
        upstream: Option<&UpstreamProxy>,
    ) -> io::Result<()> {
        let head = timeout(REQUEST_LIMIT, http::read_head(client)).await??;
        let head = String::from_utf8(head).map_err(|_| io::ErrorKind::InvalidData)?;
        let Some(request) = ProxyRequest::parse(&head) else {
            return answer_http(client, "400 Bad Request", "").await;
        };
        if let Access::Login(expected) = &self.access
            && !request
                .login
                .is_some_and(|login| http::matches_basic_login(login, expected))
        {
            let challenge = "Proxy-Authenticate: Basic realm=\"Ekorre\"\r\n";
            return answer_http(client, "407 Proxy Authentication Required", challenge).await;
        }
        let mut stream = match self.open(upstream, &request.target).await {
            Ok(stream) => stream,
            Err(failure) => return answer_http(client, http_status(&failure), "").await,
        };
        match &request.forward {
            Some(forward) => exchange(client, &mut stream, forward).await,
            None => {
                client
                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await?;
                relay(client, &mut stream).await
            }
        }
    }

    async fn open(
        &self,
        upstream: Option<&UpstreamProxy>,
        target: &Target,
    ) -> Result<ProxiedStream, UpstreamFailure> {
        let via = upstream.ok_or(UpstreamFailure::Unreachable)?;
        self.connector
            .connect(via, target)
            .await
            .map_err(|error| error.failure)
    }
}

async fn relay(client: &mut Client, stream: &mut ProxiedStream) -> io::Result<()> {
    copy_bidirectional(client, stream).await.map(drop)
}

/// Carries one request to a web server, and the answer back.
///
/// A program may keep a connection to its proxy and use it for the next site, and this server would
/// then receive that request with its cookies. So the server gets nothing after the end of the
/// request, and the answer tells the program to close, whatever the server says.
async fn exchange(
    client: &mut Client,
    server: &mut ProxiedStream,
    request: &Forward,
) -> io::Result<()> {
    let (client_read, mut client_write) = split(client);
    let (server_read, mut server_write) = split(server);
    let mut client_read = BufReader::new(client_read);
    let mut server_read = BufReader::new(server_read);
    let ask = async {
        let sent = async {
            server_write.write_all(request.head.as_bytes()).await?;
            server_write.flush().await?;
            request
                .body
                .send(&mut client_read, &mut server_write)
                .await?;
            // Until the client leaves. Unread bytes would turn the end of the answer into a reset.
            copy(&mut client_read, &mut sink()).await
        };
        // A server may answer and close before it has read everything, and that answer counts too.
        let _ = sent.await;
        let _ = server_write.shutdown().await;
    };
    let answer = async {
        loop {
            let head = http::read_head(&mut server_read).await.unwrap_or_default();
            let Some(status) = http::status_of(&head) else {
                return answer_http(&mut client_write, "502 Bad Gateway", "").await;
            };
            // Interim answers come before the real one. 101 is not among them: it is the last one.
            if (100..200).contains(&status) && status != 101 {
                client_write.write_all(&head).await?;
                continue;
            }
            client_write.write_all(&http::with_close(&head)).await?;
            copy(&mut server_read, &mut client_write).await?;
            return client_write.shutdown().await;
        }
    };
    tokio::pin!(answer);
    // Both at once. The answer to a long upload can start before the upload ends, and a server that
    // cannot send stops reading.
    tokio::select! {
        result = &mut answer => result,
        () = ask => answer.await,
    }
}

fn unspecified() -> SocketAddr {
    (Ipv4Addr::UNSPECIFIED, 0).into()
}

async fn answer_socks5(client: &mut Client, code: u8, bound: SocketAddr) -> io::Result<()> {
    let mut reply = vec![socks5::VERSION, code, 0];
    socks5::write_target(&mut reply, &Target::Ip(bound))?;
    client.write_all(&reply).await
}

fn socks5_code(failure: &UpstreamFailure) -> u8 {
    match failure {
        UpstreamFailure::PortRefused { .. } | UpstreamFailure::TargetRefused => {
            socks5::reply::REFUSED
        }
        UpstreamFailure::Unreachable => socks5::reply::HOST_UNREACHABLE,
        UpstreamFailure::Timeout => socks5::reply::TIMED_OUT,
        UpstreamFailure::UdpUnsupported => socks5::reply::COMMAND_UNSUPPORTED,
        _ => socks5::reply::FAILED,
    }
}

fn http_status(failure: &UpstreamFailure) -> &'static str {
    match failure {
        UpstreamFailure::PortRefused { .. } | UpstreamFailure::TargetRefused => "403 Forbidden",
        UpstreamFailure::Timeout => "504 Gateway Timeout",
        UpstreamFailure::DataCapReached => "503 Service Unavailable",
        _ => "502 Bad Gateway",
    }
}

/// Ends the connection. A browser opens a new one to answer a login challenge.
async fn answer_http(
    client: &mut (impl AsyncWrite + Unpin),
    status: &str,
    headers: &str,
) -> io::Result<()> {
    let reply =
        format!("HTTP/1.1 {status}\r\n{headers}Connection: close\r\nContent-Length: 0\r\n\r\n");
    client.write_all(reply.as_bytes()).await?;
    client.shutdown().await
}
