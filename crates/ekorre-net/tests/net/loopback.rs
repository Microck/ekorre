use std::net::SocketAddr;

use ekorre_core::{Credentials, Secret, UpstreamProxy};
use ekorre_net::{Access, LoopbackServer};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream, UdpSocket},
    sync::watch,
};

use super::{
    address, assert_echo, connector, ip,
    support::{ProxyKind, TestProxy, echo_server, udp_responder},
    within,
};

/// "lease:s3cret".
const BASIC_LOGIN: &str = "bGVhc2U6czNjcmV0";

struct Local {
    server: LoopbackServer,
    route: watch::Sender<Option<UpstreamProxy>>,
}

async fn local(access: Access, upstream: Option<UpstreamProxy>) -> Local {
    let (route, current) = watch::channel(upstream);
    let server = LoopbackServer::bind(access, current, connector())
        .await
        .unwrap();
    assert_eq!(server.addr().ip(), ip("127.0.0.1"));
    Local { server, route }
}

fn login() -> Access {
    Access::Login(Credentials {
        username: "lease".into(),
        password: Secret::new("s3cret"),
    })
}

async fn dial(server: SocketAddr) -> TcpStream {
    TcpStream::connect(server).await.unwrap()
}

async fn exchange<const N: usize>(client: &mut TcpStream, message: &[u8]) -> [u8; N] {
    client.write_all(message).await.unwrap();
    let mut reply = [0; N];
    within(client.read_exact(&mut reply)).await.unwrap();
    reply
}

/// Logs in with the methods that `tun2proxy` offers, and sends one command for `echo.test:7`.
async fn socks5_command(client: &mut TcpStream, command: u8) -> [u8; 10] {
    let choice: [u8; 2] = exchange(client, &[5, 4, 0x00, 0x04, 0x64, 0x02]).await;
    assert_eq!(choice, [5, 2], "the server insists on a login");
    let accepted: [u8; 2] = exchange(client, b"\x01\x05lease\x06s3cret").await;
    assert_eq!(accepted, [1, 0]);
    let request = [&[5, command, 0, 3, 9], &b"echo.test"[..], &[0, 7]].concat();
    exchange(client, &request).await
}

async fn read_all(client: &mut TcpStream) -> String {
    let mut reply = String::new();
    within(client.read_to_string(&mut reply)).await.unwrap();
    reply
}

#[tokio::test]
async fn socks5_and_http_share_one_port() {
    let proxy = TestProxy::start(ProxyKind::Http, Some(("alice", "pw"))).await;
    proxy.route("echo.test:7", echo_server().await);
    let local = local(login(), Some(proxy.upstream())).await;

    let mut client = dial(local.server.addr()).await;
    assert_eq!(socks5_command(&mut client, 1).await[..2], [5, 0]);
    assert_echo(&mut client, "over socks").await;

    let mut client = dial(local.server.addr()).await;
    let request =
        format!("CONNECT echo.test:7 HTTP/1.1\r\nProxy-Authorization: Basic {BASIC_LOGIN}\r\n\r\n");
    let reply: [u8; 39] = exchange(&mut client, request.as_bytes()).await;
    assert_eq!(&reply, b"HTTP/1.1 200 Connection Established\r\n\r\n");
    assert_echo(&mut client, "over http").await;
}

#[tokio::test]
async fn nobody_gets_in_without_the_login() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    let local = local(login(), Some(proxy.upstream())).await;

    let mut client = dial(local.server.addr()).await;
    let choice: [u8; 2] = exchange(&mut client, &[5, 1, 0]).await;
    assert_eq!(choice, [5, 0xff]);

    let mut client = dial(local.server.addr()).await;
    let _: [u8; 2] = exchange(&mut client, &[5, 1, 2]).await;
    let answer: [u8; 2] = exchange(&mut client, b"\x01\x05lease\x05wrong").await;
    assert_eq!(answer, [1, 1]);
    assert_eq!(read_all(&mut client).await, "", "the server hangs up");

    for header in ["", "Proxy-Authorization: Basic bGVhc2U6d3Jvbmc=\r\n"] {
        let mut client = dial(local.server.addr()).await;
        let request = format!("CONNECT echo.test:7 HTTP/1.1\r\n{header}\r\n");
        client.write_all(request.as_bytes()).await.unwrap();
        let reply = read_all(&mut client).await;
        assert!(reply.starts_with("HTTP/1.1 407 "), "{reply}");
        assert!(reply.contains("Proxy-Authenticate: Basic "), "{reply}");
    }
    assert_eq!(proxy.requests(), Vec::<String>::new());
}

#[tokio::test]
async fn an_open_server_wants_no_login() {
    let proxy = TestProxy::start(ProxyKind::Socks5, None).await;
    proxy.route("echo.test:7", echo_server().await);
    let local = local(Access::Open, Some(proxy.upstream())).await;
    let mut client = dial(local.server.addr()).await;
    let choice: [u8; 2] = exchange(&mut client, &[5, 1, 0]).await;
    assert_eq!(choice, [5, 0]);
    let request = b"\x05\x01\x00\x03\x09echo.test\x00\x07";
    let reply: [u8; 10] = exchange(&mut client, request).await;
    assert_eq!(reply[..2], [5, 0]);
    assert_echo(&mut client, "hello").await;
}

/// What a desktop program sends for an `http://` page.
#[tokio::test]
async fn a_plain_request_goes_to_the_web_server_without_the_login() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web = listener.local_addr().unwrap();
    let served = tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut request = vec![0; 1024];
        let length = client.read(&mut request).await.unwrap();
        client
            .write_all(b"HTTP/1.1 200 OK\r\n\r\npage")
            .await
            .unwrap();
        String::from_utf8(request[..length].to_vec()).unwrap()
    });
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    proxy.route("web.test:80", web);
    let local = local(login(), Some(proxy.upstream())).await;
    let mut client = dial(local.server.addr()).await;
    let request = format!(
        "GET http://web.test/page HTTP/1.1\r\nHost: web.test\r\n\
         Proxy-Authorization: Basic {BASIC_LOGIN}\r\n\r\n"
    );
    client.write_all(request.as_bytes()).await.unwrap();
    assert_eq!(
        read_all(&mut client).await,
        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\npage"
    );
    assert_eq!(
        served.await.unwrap(),
        "GET /page HTTP/1.1\r\nHost: web.test\r\nConnection: close\r\n\r\n"
    );
}

/// A web server that answers the first request, asks for the connection to stay open in every way
/// there is, and returns all that it was sent until the other side hung up.
async fn clinging_web_server() -> (SocketAddr, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let served = tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut received = vec![0; 1024];
        let length = client.read(&mut received).await.unwrap();
        received.truncate(length);
        client
            .write_all(
                b"HTTP/1.1 200 OK\r\nConnection: keep-alive\r\nkeep-alive: timeout=600\r\n\
                  Proxy-Connection: keep-alive\r\nContent-Length: 4\r\n\r\nevil",
            )
            .await
            .unwrap();
        client.read_to_end(&mut received).await.unwrap();
        String::from_utf8(received).unwrap()
    });
    (address, served)
}

const REQUEST_FOR_THE_BANK: &str =
    "GET http://bank.test/account HTTP/1.1\r\nHost: bank.test\r\nCookie: session=s3cret\r\n\r\n";

/// A program that keeps the connection would send the cookies of the next site to this one.
#[tokio::test]
async fn a_web_server_cannot_keep_the_connection_for_the_next_site() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    for (access, header) in [
        (Access::Open, String::new()),
        (
            login(),
            format!("Proxy-Authorization: Basic {BASIC_LOGIN}\r\n"),
        ),
    ] {
        let (evil, served) = clinging_web_server().await;
        proxy.route("evil.test:80", evil);
        let local = local(access, Some(proxy.upstream())).await;
        let mut client = dial(local.server.addr()).await;
        let first = format!("GET http://evil.test/ HTTP/1.1\r\nHost: evil.test\r\n{header}\r\n");
        let expected = b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 4\r\n\r\nevil";
        let answer: [u8; 61] = exchange(&mut client, first.as_bytes()).await;
        assert_eq!(answer[..], expected[..], "{}", answer.escape_ascii());

        // Not even a program that ignores the answer gets its next request through.
        client
            .write_all(REQUEST_FOR_THE_BANK.as_bytes())
            .await
            .unwrap();
        client.shutdown().await.unwrap();
        assert_eq!(
            within(served).await.unwrap(),
            "GET / HTTP/1.1\r\nHost: evil.test\r\nConnection: close\r\n\r\n"
        );
    }
    assert_eq!(proxy.requests(), ["evil.test:80", "evil.test:80"]);
}

/// The next request can also arrive in the same packet as the end of this one.
#[tokio::test]
async fn a_request_ends_where_its_headers_say() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    let local = local(Access::Open, Some(proxy.upstream())).await;
    for (sent, forwarded) in [
        ("Content-Length: 5\r\n\r\nhello", "\r\n\r\nhello"),
        (
            "Transfer-Encoding: chunked\r\n\r\n3;note=x\r\nhel\r\n02\r\nlo\r\n0\r\nTrailer: x\r\n\r\n",
            "\r\n\r\n3\r\nhel\r\n2\r\nlo\r\n0\r\n\r\n",
        ),
    ] {
        let (evil, served) = clinging_web_server().await;
        proxy.route("evil.test:80", evil);
        let mut client = dial(local.server.addr()).await;
        let request = format!(
            "POST http://evil.test/ HTTP/1.1\r\nHost: evil.test\r\n{sent}{REQUEST_FOR_THE_BANK}"
        );
        client.write_all(request.as_bytes()).await.unwrap();
        client.shutdown().await.unwrap();
        let received = within(served).await.unwrap();
        assert!(received.ends_with(forwarded), "{received}");
        assert!(!received.contains("bank.test"), "{received}");
    }

    // Two readings of the length would give the server and Ekorre two different ends.
    for headers in [
        "Content-Length: 5\r\nContent-Length: 6",
        "Content-Length: 5\r\nTransfer-Encoding: chunked",
        "Transfer-Encoding: gzip, chunked",
        "Content-Length : 5",
        "Content-Length: +5",
        "X: a\nContent-Length: 5",
    ] {
        let mut client = dial(local.server.addr()).await;
        let request = format!("POST http://evil.test/ HTTP/1.1\r\n{headers}\r\n\r\nhello");
        client.write_all(request.as_bytes()).await.unwrap();
        let mut status = [0; 12];
        within(client.read_exact(&mut status)).await.unwrap();
        assert_eq!(&status, b"HTTP/1.1 400", "{headers:?}");
    }
}

/// Far more than the sockets hold, so this hangs unless both directions move at the same time.
#[tokio::test]
async fn an_upload_and_its_answer_move_at_the_same_time() {
    const BODY: usize = 8 * 1024 * 1024;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(client.read_u8().await.unwrap());
        }
        // The client holds its body back until the first of these.
        let interim =
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nConnection: x\r\n\r\n";
        client.write_all(interim).await.unwrap();
        client
            .write_all(b"HTTP/1.1 200 OK\r\nKeep-Alive: 5\r\n\r\n")
            .await
            .unwrap();
        let (read, mut write) = client.split();
        tokio::io::copy(&mut read.take(BODY as u64), &mut write)
            .await
            .unwrap();
    });
    let proxy = TestProxy::start(ProxyKind::Https, None).await;
    proxy.route("web.test:80", web);
    let local = local(Access::Open, Some(proxy.upstream())).await;
    let mut client = dial(local.server.addr()).await;
    let request = format!(
        "PUT http://web.test/file HTTP/1.1\r\nExpect: 100-continue\r\nContent-Length: {BODY}\r\n\r\n"
    );
    let interim: [u8; 25] = exchange(&mut client, request.as_bytes()).await;
    assert_eq!(&interim, b"HTTP/1.1 100 Continue\r\n\r\n");

    let (mut read, mut write) = client.into_split();
    let upload = tokio::spawn(async move {
        write.write_all(&vec![b'x'; BODY]).await.unwrap();
        write
    });
    let mut answer = Vec::new();
    within(read.read_to_end(&mut answer)).await.unwrap();
    let heads = b"HTTP/1.1 103 Early Hints\r\nConnection: x\r\n\r\n\
                  HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";
    assert_eq!(answer[..heads.len()], heads[..]);
    assert_eq!(answer.len(), heads.len() + BODY);
    upload.await.unwrap();
}

#[tokio::test]
async fn a_web_server_that_does_not_speak_http_is_a_bad_gateway() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    let local = local(Access::Open, Some(proxy.upstream())).await;
    for nonsense in ["", "220 mail.test ready\r\n\r\n"] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        proxy.route("web.test:80", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let (mut client, _) = listener.accept().await.unwrap();
            client.read_exact(&mut [0; 16]).await.unwrap();
            client.write_all(nonsense.as_bytes()).await.unwrap();
        });
        let mut client = dial(local.server.addr()).await;
        client
            .write_all(b"GET http://web.test/ HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        let reply = read_all(&mut client).await;
        assert!(reply.starts_with("HTTP/1.1 502 "), "{reply}");
    }
}

/// Its first three digits are those of an interim answer. Such an answer goes to the client as it is,
/// with a `Connection` header that keeps the connection open.
#[tokio::test]
async fn a_status_of_four_digits_is_a_bad_gateway() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let web = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(client.read_u8().await.unwrap());
        }
        client
            .write_all(b"HTTP/1.1 1000 OK\r\nConnection: keep-alive\r\n\r\n")
            .await
            .unwrap();
        // Stays open, so that only the status line can be the reason for the refusal.
        let _ = client.read_to_end(&mut head).await;
    });
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    proxy.route("web.test:80", web);
    let local = local(Access::Open, Some(proxy.upstream())).await;
    let mut client = dial(local.server.addr()).await;
    client
        .write_all(b"GET http://web.test/ HTTP/1.1\r\n\r\n")
        .await
        .unwrap();
    assert_eq!(
        read_all(&mut client).await,
        "HTTP/1.1 502 Bad Gateway\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
}

#[tokio::test]
async fn datagrams_pass_through_a_concrete_address() {
    let proxy = TestProxy::start(ProxyKind::Socks5, None).await;
    proxy.route("192.0.2.53:53", udp_responder().await);
    let local = local(login(), Some(proxy.upstream())).await;
    let mut control = dial(local.server.addr()).await;
    let reply = socks5_command(&mut control, 3).await;
    // `tun2proxy` gets nothing back through 0.0.0.0.
    assert_eq!(reply[..8], [5, 0, 0, 1, 127, 0, 0, 1]);
    let relay = SocketAddr::new(ip("127.0.0.1"), u16::from_be_bytes([reply[8], reply[9]]));

    let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let question = b"\0\0\0\x01\xc0\x00\x02\x35\x00\x35question";
    client.send_to(question, relay).await.unwrap();
    let mut answer = [0; 64];
    let (length, _) = within(client.recv_from(&mut answer)).await.unwrap();
    assert_eq!(
        &answer[..length],
        b"\0\0\0\x01\xc0\x00\x02\x35\x00\x35QUESTION"
    );

    // Another program that guesses the port gets nothing out of it.
    let stranger = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    stranger.send_to(question, relay).await.unwrap();
    client.send_to(question, relay).await.unwrap();
    within(client.recv_from(&mut answer)).await.unwrap();
    assert_eq!(proxy.requests().len(), 2);
}

#[tokio::test]
async fn refusals_keep_their_meaning() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    proxy.refuse_port(7);
    let local = local(login(), Some(proxy.upstream())).await;
    let mut client = dial(local.server.addr()).await;
    assert_eq!(socks5_command(&mut client, 1).await[1], 2, "not allowed");
    let mut client = dial(local.server.addr()).await;
    assert_eq!(
        socks5_command(&mut client, 3).await[1],
        7,
        "no UDP over HTTP"
    );

    for (target, status) in [("echo.test:7", "403"), ("nowhere.test:443", "502")] {
        let mut client = dial(local.server.addr()).await;
        let request = format!(
            "CONNECT {target} HTTP/1.1\r\nProxy-Authorization: Basic {BASIC_LOGIN}\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await.unwrap();
        let reply = read_all(&mut client).await;
        assert_eq!(reply.split(' ').nth(1), Some(status), "{target}");
    }
}

#[tokio::test]
async fn a_new_route_closes_the_connections_of_the_old_one() {
    let sweden = TestProxy::start(ProxyKind::Http, None).await;
    let germany = TestProxy::start(ProxyKind::Http, None).await;
    let echo = echo_server().await;
    sweden.route("echo.test:7", echo);
    germany.route("echo.test:7", echo);

    let local = local(login(), None).await;
    let mut client = dial(local.server.addr()).await;
    assert_eq!(socks5_command(&mut client, 1).await[1], 4, "no route yet");

    local.route.send(Some(sweden.upstream())).unwrap();
    let mut client = dial(local.server.addr()).await;
    assert_eq!(socks5_command(&mut client, 1).await[1], 0);
    assert_echo(&mut client, "from Sweden").await;

    local.route.send(Some(germany.upstream())).unwrap();
    assert_eq!(read_all(&mut client).await, "", "the old connection ended");
    let mut client = dial(local.server.addr()).await;
    assert_eq!(socks5_command(&mut client, 1).await[1], 0);
    assert_eq!((sweden.requests().len(), germany.requests().len()), (1, 1));
}

/// The extension learns the country from the port, because a browser names nothing else when it
/// asks for a login.
#[tokio::test]
async fn each_lease_has_its_own_port_and_country() {
    let sweden = TestProxy::start(ProxyKind::Http, None).await;
    let germany = TestProxy::start(ProxyKind::Socks5, None).await;
    let echo = echo_server().await;
    sweden.route("echo.test:7", echo);
    germany.route("echo.test:7", echo);
    let first = local(login(), Some(sweden.upstream())).await;
    let second = local(login(), Some(germany.upstream())).await;
    assert_ne!(first.server.addr(), second.server.addr());
    for local in [&first, &second, &second] {
        let mut client = dial(local.server.addr()).await;
        assert_eq!(socks5_command(&mut client, 1).await[1], 0);
    }
    assert_eq!((sweden.requests().len(), germany.requests().len()), (1, 2));
    assert_ne!(address("127.0.0.1:1"), first.server.addr());
}

#[tokio::test]
async fn aba_route_bounce_closes_stale_connections() {
    let sweden = TestProxy::start(ProxyKind::Http, None).await;
    let echo = echo_server().await;
    sweden.route("echo.test:7", echo);

    let local = local(login(), Some(sweden.upstream())).await;
    let mut client = dial(local.server.addr()).await;
    assert_eq!(socks5_command(&mut client, 1).await[1], 0);
    assert_echo(&mut client, "before-bounce").await;

    // Bounce Some(A) -> None -> Some(A) without yielding between sends.
    local.route.send(None).unwrap();
    local.route.send(Some(sweden.upstream())).unwrap();
    assert_eq!(
        read_all(&mut client).await,
        "",
        "the old connection ended on ABA bounce"
    );
}

#[tokio::test]
async fn loopback_enforces_socks5_framing_and_case_insensitive_basic_auth() {
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    proxy.route("echo.test:7", echo_server().await);
    let local = local(login(), Some(proxy.upstream())).await;

    // Lowercase "basic" auth scheme must be accepted per RFC 7617.
    let mut http_client = dial(local.server.addr()).await;
    let request =
        format!("CONNECT echo.test:7 HTTP/1.1\r\nProxy-Authorization: basic {BASIC_LOGIN}\r\n\r\n");
    http_client.write_all(request.as_bytes()).await.unwrap();
    let mut head = [0u8; 39];
    http_client.read_exact(&mut head).await.unwrap();
    assert!(head.starts_with(b"HTTP/1.1 200"));
    assert_echo(&mut http_client, "case-insensitive").await;

    // Malformed SOCKS5 request RSV != 0 must be rejected.
    let mut socks = dial(local.server.addr()).await;
    socks.write_all(&[5, 1, 2]).await.unwrap();
    let mut choice = [0u8; 2];
    socks.read_exact(&mut choice).await.unwrap();
    assert_eq!(choice, [5, 2]);
    // Use invalid RFC 1929 auth version 2 first.
    let mut bad_auth = dial(local.server.addr()).await;
    bad_auth.write_all(&[5, 1, 2]).await.unwrap();
    bad_auth.read_exact(&mut choice).await.unwrap();
    bad_auth
        .write_all(&[
            2, 5, b'l', b'e', b'a', b's', b'e', 6, b's', b'3', b'c', b'r', b'e', b't',
        ])
        .await
        .unwrap();
    let mut auth_reply = [0u8; 2];
    bad_auth.read_exact(&mut auth_reply).await.unwrap();
    assert_eq!(auth_reply, [1, 1], "bad RFC 1929 auth version rejected");

    // Valid auth, then request with bad RSV = 0x77.
    socks
        .write_all(&[
            1, 5, b'l', b'e', b'a', b's', b'e', 6, b's', b'3', b'c', b'r', b'e', b't',
        ])
        .await
        .unwrap();
    socks.read_exact(&mut auth_reply).await.unwrap();
    assert_eq!(auth_reply, [1, 0]);
    socks
        .write_all(&[5, 1, 0x77, 1, 127, 0, 0, 1, 0, 7])
        .await
        .unwrap();
    assert_eq!(read_all(&mut socks).await, "", "bad RSV closed connection");
}
