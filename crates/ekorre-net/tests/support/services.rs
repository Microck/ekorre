//! The servers that a test proxy leads to, and the name server of a test network.

use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
};

use hickory_proto::{
    op::{Message, MessageType, ResponseCode},
    rr::{RData, Record, RecordType},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional},
    net::{TcpListener, UdpSocket},
};
use tokio_rustls::TlsAcceptor;

/// Sends back what it receives.
pub async fn echo_server() -> SocketAddr {
    echo_server_at("127.0.0.1:0".parse().unwrap()).await
}

pub async fn echo_server_at(listen: SocketAddr) -> SocketAddr {
    let listener = TcpListener::bind(listen).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut read, mut write) = socket.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
                let _ = write.shutdown().await;
            });
        }
    });
    address
}

/// The web service of the exit check, over HTTPS. It reports `ip` for every caller, in the format of
/// Cloudflare's trace page.
pub async fn exit_service(listen: SocketAddr, ip: IpAddr) -> SocketAddr {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nConnection: close";
    let body = format!("fl=1f1\nh=exit.test\nip={ip}\nts=1798118830\nloc=XX\n");
    let reply = format!("{head}\r\n\r\n{body}").into_bytes();
    https_service(listen, move |_| reply.clone()).await
}

/// Leads to the page of `version`, as GitHub does for the newest release.
pub async fn release_service(version: &str) -> SocketAddr {
    release_with_files(version, Vec::new()).await
}

/// The same, with the files of that release. As at GitHub, each is behind a redirect.
pub async fn release_with_files(version: &str, files: Vec<(&str, Vec<u8>)>) -> SocketAddr {
    let redirect = |to: String| {
        format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n").into_bytes()
    };
    let releases = "/Microck/ekorre/releases";
    let page = format!("https://github.com{releases}/tag/v{version}");
    let mut replies = HashMap::from([(format!("{releases}/latest"), redirect(page))]);
    for (name, content) in files {
        let stored = format!("/stored/{name}?signature=a%2Fb");
        replies.insert(
            format!("{releases}/download/v{version}/{name}"),
            redirect(format!("https://github.com{stored}")),
        );
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n",
            content.len()
        );
        replies.insert(stored, [head.into_bytes(), content].concat());
    }
    let missing = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n";
    let answer = move |path: &str| {
        let reply = replies.get(path).cloned();
        reply.unwrap_or_else(|| missing.to_vec())
    };
    https_service("127.0.0.1:0".parse().unwrap(), answer).await
}

/// `answer` gets the path of each request.
async fn https_service(
    listen: SocketAddr,
    answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
) -> SocketAddr {
    let listener = TcpListener::bind(listen).await.unwrap();
    let address = listener.local_addr().unwrap();
    let acceptor = TlsAcceptor::from(super::server_tls());
    let answer = Arc::new(answer);
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (acceptor, answer) = (acceptor.clone(), Arc::clone(&answer));
            tokio::spawn(async move {
                let Ok(mut socket) = acceptor.accept(socket).await else {
                    return;
                };
                let mut request = Vec::new();
                let mut buffer = [0; 1024];
                while !request.ends_with(b"\r\n\r\n") {
                    match socket.read(&mut buffer).await {
                        Ok(length @ 1..) => request.extend(&buffer[..length]),
                        _ => return,
                    }
                }
                let request = String::from_utf8(request).unwrap();
                let path = request.split(' ').nth(1).unwrap_or_default();
                let _ = socket.write_all(&answer(path)).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    address
}

/// Sends each datagram back in upper case.
pub async fn udp_responder() -> SocketAddr {
    udp_responder_at("127.0.0.1:0".parse().unwrap()).await
}

pub async fn udp_responder_at(listen: SocketAddr) -> SocketAddr {
    let socket = UdpSocket::bind(listen).await.unwrap();
    let address = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buffer = [0; 2048];
        while let Ok((length, sender)) = socket.recv_from(&mut buffer).await {
            buffer[..length].make_ascii_uppercase();
            let _ = socket.send_to(&buffer[..length], sender).await;
        }
    });
    address
}

/// Knows one name. Returns the list of names that clients ask for.
pub async fn dns_server(listen: SocketAddr, name: &str, ip: IpAddr) -> Arc<Mutex<Vec<String>>> {
    let socket = UdpSocket::bind(listen).await.unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let (log, name) = (Arc::clone(&asked), name.to_owned());
    tokio::spawn(async move {
        let mut buffer = [0; 2048];
        while let Ok((length, client)) = socket.recv_from(&mut buffer).await {
            let mut message = Message::from_vec(&buffer[..length]).unwrap();
            let query = message.queries[0].clone();
            let wanted = query.name().to_ascii().trim_end_matches('.').to_owned();
            message.metadata.message_type = MessageType::Response;
            if wanted != name {
                message.metadata.response_code = ResponseCode::NXDomain;
            } else if let (RecordType::A, IpAddr::V4(ip)) = (query.query_type(), ip) {
                let answer = RData::A(ip.into());
                message.add_answer(Record::from_rdata(query.name().clone(), 60, answer));
            }
            log.lock().unwrap().push(wanted);
            let _ = socket.send_to(&message.to_vec().unwrap(), client).await;
        }
    });
    asked
}

pub(super) async fn join(
    mut one: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
    mut other: impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
) {
    let _ = copy_bidirectional(&mut one, &mut other).await;
}
