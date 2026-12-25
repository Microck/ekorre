//! Proxy servers of each kind that Ekorre dials.

use std::{
    collections::HashMap,
    io,
    net::{IpAddr, SocketAddr},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use ekorre_core::{Credentials, Scheme, Secret, UpstreamProxy};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    task::{JoinHandle, JoinSet},
};
use tokio_rustls::TlsAcceptor;

use super::services::join;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyKind {
    Http,
    Https,
    /// SOCKS4 with the 4a extension.
    Socks4,
    Socks5,
    /// Refuses `UDP ASSOCIATE`.
    Socks5WithoutUdp,
    /// Never answers `UDP ASSOCIATE`.
    Socks5SilentOnUdp,
    /// Names an address other than its own as the UDP relay.
    Socks5WithForeignRelay,
}

/// A running proxy. Dropping it closes the port and every connection.
pub struct TestProxy {
    kind: ProxyKind,
    address: SocketAddr,
    shared: Arc<Shared>,
    serve: JoinHandle<()>,
}

struct Shared {
    kind: ProxyKind,
    /// Username and password. SOCKS4 has only the first.
    login: Option<(String, String)>,
    /// Where each `host:port` really leads. The proxy cannot reach anything else.
    routes: Mutex<HashMap<String, SocketAddr>>,
    refused_ports: Mutex<Vec<u16>>,
    /// Each `host:port` that ends in SOCKS5 code 1, which names no reason.
    failing: Mutex<Vec<String>>,
    /// Each `host:port` that makes the proxy itself stumble.
    broken: Mutex<Vec<String>>,
    /// Each `host:port` that gets no answer.
    unanswered: Mutex<Vec<String>>,
    /// Each `host:port` that a client asked for, as it was written.
    requests: Mutex<Vec<String>>,
    rejects_everyone: AtomicBool,
}

impl TestProxy {
    pub async fn start(kind: ProxyKind, login: Option<(&str, &str)>) -> Self {
        Self::start_at("127.0.0.1:0".parse().unwrap(), kind, login).await
    }

    pub async fn start_at(
        listen: SocketAddr,
        kind: ProxyKind,
        login: Option<(&str, &str)>,
    ) -> Self {
        let listener = TcpListener::bind(listen).await.unwrap();
        let address = listener.local_addr().unwrap();
        let shared = Arc::new(Shared {
            kind,
            login: login.map(|(user, password)| (user.to_owned(), password.to_owned())),
            routes: Mutex::default(),
            refused_ports: Mutex::default(),
            failing: Mutex::default(),
            broken: Mutex::default(),
            unanswered: Mutex::default(),
            requests: Mutex::default(),
            rejects_everyone: AtomicBool::new(false),
        });
        let session = Arc::clone(&shared);
        let serve = tokio::spawn(async move {
            let mut clients = JoinSet::new();
            while let Ok((client, _)) = listener.accept().await {
                clients.spawn(Arc::clone(&session).serve(client));
            }
        });
        Self {
            kind,
            address,
            shared,
            serve,
        }
    }

    /// Makes `authority` lead to `server`.
    pub fn route(&self, authority: &str, server: SocketAddr) -> &Self {
        let mut routes = self.shared.routes.lock().unwrap();
        routes.insert(authority.to_owned(), server);
        self
    }

    pub fn refuse_port(&self, port: u16) -> &Self {
        self.shared.refused_ports.lock().unwrap().push(port);
        self
    }

    /// Makes `authority` end in "general SOCKS server failure".
    pub fn fail(&self, authority: &str) -> &Self {
        let mut failing = self.shared.failing.lock().unwrap();
        failing.push(authority.to_owned());
        self
    }

    /// Makes `authority` end in an answer that no rule of the protocol explains: HTTP status 500,
    /// or a SOCKS code that does not exist.
    pub fn stumble(&self, authority: &str) -> &Self {
        let mut broken = self.shared.broken.lock().unwrap();
        broken.push(authority.to_owned());
        self
    }

    /// Takes requests for `authority` and never answers them.
    pub fn ignore(&self, authority: &str) -> &Self {
        let mut unanswered = self.shared.unanswered.lock().unwrap();
        unanswered.push(authority.to_owned());
        self
    }

    /// From now on every login is wrong, as when a subscription ends.
    pub fn reject_logins(&self) {
        self.shared.rejects_everyone.store(true, Ordering::SeqCst);
    }

    pub fn requests(&self) -> Vec<String> {
        self.shared.requests.lock().unwrap().clone()
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// What the daemon would dial, with the right login.
    pub fn upstream(&self) -> UpstreamProxy {
        let login = self.shared.login.clone();
        UpstreamProxy {
            scheme: match self.kind {
                ProxyKind::Http => Scheme::Http,
                ProxyKind::Https => Scheme::Https,
                ProxyKind::Socks4 => Scheme::Socks4,
                _ => Scheme::Socks5,
            },
            host: self.address.ip().to_string(),
            port: self.address.port(),
            credentials: login.map(|(username, password)| Credentials {
                username,
                password: Secret::new(password),
            }),
        }
    }
}

impl Drop for TestProxy {
    fn drop(&mut self) {
        self.serve.abort();
    }
}

enum Route {
    Open(TcpStream),
    PortRefused,
    NoSuchHost,
    Failure,
    Nonsense,
}

impl Shared {
    async fn serve(self: Arc<Self>, client: TcpStream) {
        // A client that breaks off is part of several tests.
        let _ = match self.kind {
            ProxyKind::Http => self.serve_http(client).await,
            ProxyKind::Https => match TlsAcceptor::from(super::server_tls()).accept(client).await {
                Ok(client) => self.serve_http(client).await,
                Err(error) => Err(error),
            },
            ProxyKind::Socks4 => self.serve_socks4(client).await,
            _ => self.serve_socks5(client).await,
        };
    }

    fn accepts(&self, login: Option<(&str, &str)>) -> bool {
        let expected = self.login.as_ref();
        !self.rejects_everyone.load(Ordering::SeqCst)
            && expected.is_none_or(|(user, password)| login == Some((user, password)))
    }

    async fn dial(&self, host: &str, port: u16) -> Route {
        let authority = format!("{host}:{port}");
        self.requests.lock().unwrap().push(authority.clone());
        if self.refused_ports.lock().unwrap().contains(&port) {
            return Route::PortRefused;
        }
        if self.unanswered.lock().unwrap().contains(&authority) {
            std::future::pending::<()>().await;
        }
        if self.failing.lock().unwrap().contains(&authority) {
            return Route::Failure;
        }
        if self.broken.lock().unwrap().contains(&authority) {
            return Route::Nonsense;
        }
        let server = self.routes.lock().unwrap().get(&authority).copied();
        match server {
            Some(server) => match TcpStream::connect(server).await {
                Ok(server) => Route::Open(server),
                Err(_) => Route::NoSuchHost,
            },
            None => Route::NoSuchHost,
        }
    }

    async fn serve_http(&self, mut client: impl AsyncRead + AsyncWrite + Unpin) -> io::Result<()> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(client.read_u8().await?);
        }
        let head = String::from_utf8(head).unwrap();
        let login = self
            .login
            .as_ref()
            .map(|(user, password)| basic_login(&format!("{user}:{password}")));
        let is_allowed = !self.rejects_everyone.load(Ordering::SeqCst)
            && login.is_none_or(|login| {
                head.lines()
                    .any(|line| line == format!("Proxy-Authorization: Basic {login}"))
            });
        if !is_allowed {
            let reply = b"HTTP/1.1 407 Proxy Authentication Required\r\n\
                          Proxy-Authenticate: Basic realm=\"test\"\r\n\r\n";
            return client.write_all(reply).await;
        }
        let authority = head
            .strip_prefix("CONNECT ")
            .and_then(|rest| rest.split(' ').next())
            .expect("Ekorre uses CONNECT for every port");
        let (host, port) = authority.rsplit_once(':').unwrap();
        match self.dial(host, port.parse().unwrap()).await {
            Route::Open(server) => {
                client
                    .write_all(b"HTTP/1.1 200 OK\r\nVia: test\r\n\r\n")
                    .await?;
                join(client, server).await;
                Ok(())
            }
            Route::PortRefused => client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await,
            Route::NoSuchHost | Route::Failure => {
                client.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await
            }
            Route::Nonsense => {
                let reply = b"HTTP/1.1 500 Internal Server Error\r\n\r\n";
                client.write_all(reply).await
            }
        }
    }

    async fn serve_socks4(&self, mut client: TcpStream) -> io::Result<()> {
        let mut head = [0; 8];
        client.read_exact(&mut head).await?;
        assert_eq!(head[..2], [4, 1], "SOCKS4 CONNECT");
        let port = u16::from_be_bytes([head[2], head[3]]);
        let user = read_until_zero(&mut client).await?;
        let host = if head[4..7] == [0, 0, 0] {
            read_until_zero(&mut client).await?
        } else {
            IpAddr::from([head[4], head[5], head[6], head[7]]).to_string()
        };
        let password = self.login.as_ref().map(|(_, password)| password.as_str());
        if !self.accepts(Some((&user, password.unwrap_or_default()))) {
            return client.write_all(&[0, 0x5d, 0, 0, 0, 0, 0, 0]).await;
        }
        match self.dial(&host, port).await {
            Route::Open(server) => {
                client.write_all(&[0, 0x5a, 0, 0, 0, 0, 0, 0]).await?;
                join(client, server).await;
                Ok(())
            }
            Route::Nonsense => client.write_all(&[0, 0x7f, 0, 0, 0, 0, 0, 0]).await,
            _ => client.write_all(&[0, 0x5b, 0, 0, 0, 0, 0, 0]).await,
        }
    }

    async fn serve_socks5(&self, mut client: TcpStream) -> io::Result<()> {
        assert_eq!(client.read_u8().await?, 5, "SOCKS5 greeting");
        let mut methods = vec![0; client.read_u8().await?.into()];
        client.read_exact(&mut methods).await?;
        let wanted = if self.login.is_some() { 2 } else { 0 };
        if !methods.contains(&wanted) {
            return client.write_all(&[5, 0xff]).await;
        }
        client.write_all(&[5, wanted]).await?;
        if wanted == 2 {
            assert_eq!(client.read_u8().await?, 1, "login version");
            let user = read_short_text(&mut client).await?;
            let password = read_short_text(&mut client).await?;
            if !self.accepts(Some((&user, &password))) {
                return client.write_all(&[1, 1]).await;
            }
            client.write_all(&[1, 0]).await?;
        }
        let mut request = [0; 4];
        client.read_exact(&mut request).await?;
        let host = match request[3] {
            1 => IpAddr::from(client.read_u32().await?.to_be_bytes()).to_string(),
            3 => read_short_text(&mut client).await?,
            4 => format!(
                "[{}]",
                IpAddr::from(client.read_u128().await?.to_be_bytes())
            ),
            kind => panic!("address type {kind}"),
        };
        let port = client.read_u16().await?;
        match request[1] {
            1 => match self.dial(&host, port).await {
                Route::Open(server) => {
                    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                    join(client, server).await;
                    Ok(())
                }
                Route::PortRefused => client.write_all(&[5, 2, 0, 1, 0, 0, 0, 0, 0, 0]).await,
                Route::NoSuchHost => client.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]).await,
                Route::Failure => client.write_all(&[5, 1, 0, 1, 0, 0, 0, 0, 0, 0]).await,
                Route::Nonsense => client.write_all(&[5, 0x7f, 0, 1, 0, 0, 0, 0, 0, 0]).await,
            },
            3 if self.kind == ProxyKind::Socks5WithoutUdp => {
                client.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await
            }
            3 if self.kind == ProxyKind::Socks5SilentOnUdp => {
                self.requests.lock().unwrap().push("udp associate".into());
                // Until the client gives up.
                client.read_u8().await.map(drop)
            }
            3 => self.serve_udp(client).await,
            command => panic!("SOCKS5 command {command}"),
        }
    }

    /// Relays IPv4 datagrams until the client closes `control`.
    async fn serve_udp(&self, mut control: TcpStream) -> io::Result<()> {
        let relay = UdpSocket::bind((control.local_addr()?.ip(), 0)).await?;
        let outside = UdpSocket::bind("0.0.0.0:0").await?;
        let announced = match self.kind {
            ProxyKind::Socks5WithForeignRelay => [203, 0, 113, 77],
            // Many servers do not know their public address.
            _ => [0, 0, 0, 0],
        };
        let port = relay.local_addr()?.port().to_be_bytes();
        let reply = [&[5, 0, 0, 1][..], &announced, &port].concat();
        control.write_all(&reply).await?;

        let (mut from_client, mut from_server) = ([0; 2048], [0; 2048]);
        let mut client = None;
        // The header to put on answers, which is the header of the last question.
        let mut header = Vec::new();
        loop {
            tokio::select! {
                received = relay.recv_from(&mut from_client) => {
                    let (length, sender) = received?;
                    client = Some(sender);
                    assert_eq!(from_client[..4], [0, 0, 0, 1], "an IPv4 datagram");
                    header = from_client[..10].to_vec();
                    let ip = IpAddr::from([header[4], header[5], header[6], header[7]]);
                    let port = u16::from_be_bytes([header[8], header[9]]);
                    let authority = format!("{ip}:{port}");
                    self.requests.lock().unwrap().push(format!("udp {authority}"));
                    let server = self.routes.lock().unwrap().get(&authority).copied();
                    if let Some(server) = server {
                        outside.send_to(&from_client[10..length], server).await?;
                    }
                }
                received = outside.recv_from(&mut from_server) => {
                    let (length, _) = received?;
                    let frame = [&header[..], &from_server[..length]].concat();
                    relay.send_to(&frame, client.unwrap()).await?;
                }
                _ = control.read_u8() => return Ok(()),
            }
        }
    }
}

async fn read_short_text(client: &mut TcpStream) -> io::Result<String> {
    let mut text = vec![0; client.read_u8().await?.into()];
    client.read_exact(&mut text).await?;
    Ok(String::from_utf8(text).unwrap())
}

async fn read_until_zero(client: &mut TcpStream) -> io::Result<String> {
    let mut text = Vec::new();
    loop {
        match client.read_u8().await? {
            0 => return Ok(String::from_utf8(text).unwrap()),
            byte => text.push(byte),
        }
    }
}

/// Written apart from the encoder of the crate: it works on bits as text.
fn basic_login(login: &str) -> String {
    let alphabet: Vec<char> = ('A'..='Z')
        .chain('a'..='z')
        .chain('0'..='9')
        .chain(['+', '/'])
        .collect();
    let mut bits: String = login.bytes().map(|byte| format!("{byte:08b}")).collect();
    while !bits.len().is_multiple_of(6) {
        bits.push('0');
    }
    let mut text: String = (0..bits.len())
        .step_by(6)
        .map(|start| alphabet[usize::from_str_radix(&bits[start..start + 6], 2).unwrap()])
        .collect();
    while !text.len().is_multiple_of(4) {
        text.push('=');
    }
    text
}
