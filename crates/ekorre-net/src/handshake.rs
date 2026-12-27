//! What Ekorre says to a proxy before the tunnel is open, and what each refusal means.

use std::{io, net::SocketAddr};

use ekorre_core::{UpstreamFailure, UpstreamProxy};
use tokio::io::{AsyncBufRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::{
    connector::{ConnectError, Target},
    http, socks5,
};

pub(crate) async fn http_connect(
    stream: &mut (impl AsyncBufRead + AsyncWrite + Unpin),
    via: &UpstreamProxy,
    to: &Target,
) -> Result<(), ConnectError> {
    let authority = to.authority();
    let mut request = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
    if let Some(login) = &via.credentials {
        request += &format!("Proxy-Authorization: {}\r\n", http::basic_login(login));
    }
    request += "\r\n";
    send(stream, request.as_bytes()).await?;

    // What follows the head belongs to the tunnel.
    let head = http::read_head(stream).await.map_err(broken)?;
    let status = http::status_of(&head).ok_or_else(|| protocol("the reply is not HTTP"))?;
    match status {
        200..=299 => Ok(()),
        403 => Err(refused(to)),
        407 => Err(ConnectError::proxy(UpstreamFailure::AuthRejected)),
        502..=504 => Err(ConnectError::target(UpstreamFailure::Unreachable)),
        _ => Err(protocol(&format!("HTTP status {status}"))),
    }
}

/// SOCKS4, with the 4a extension for names. It has no password and no IPv6.
pub(crate) async fn socks4_connect(
    stream: &mut (impl AsyncBufRead + AsyncWrite + Unpin),
    via: &UpstreamProxy,
    to: &Target,
) -> Result<(), ConnectError> {
    let user = via
        .credentials
        .as_ref()
        .map(|login| login.username.as_str());
    let user = user.unwrap_or_default();
    if user.contains('\0') {
        return Err(protocol("the username cannot be sent over SOCKS4"));
    }
    let mut request = vec![4, 1];
    request.extend(to.port().to_be_bytes());
    match to {
        Target::Ip(SocketAddr::V4(address)) => {
            let octets = address.ip().octets();
            // SOCKS4a proxies treat 0.0.0.1..=0.0.0.255 as the domain-name sentinel.
            if octets[..3] == [0, 0, 0] && octets[3] != 0 {
                return Err(ConnectError::target(UpstreamFailure::TargetRefused));
            }
            request.extend(octets);
            request.extend(user.as_bytes());
        }
        // An address of the form 0.0.0.x announces a name after the user.
        Target::Domain(name, _) => {
            if name.contains('\0') {
                return Err(protocol("the destination cannot be sent over SOCKS4"));
            }
            request.extend([0, 0, 0, 1]);
            request.extend(user.as_bytes());
            request.push(0);
            request.extend(name.as_bytes());
        }
        Target::Ip(SocketAddr::V6(_)) => {
            return Err(ConnectError::target(UpstreamFailure::TargetRefused));
        }
    }
    request.push(0);
    send(stream, &request).await?;

    let mut reply = [0; 8];
    stream.read_exact(&mut reply).await.map_err(broken)?;
    if reply[0] != 0 {
        return Err(protocol(&format!("SOCKS4 reply version {}", reply[0])));
    }
    match reply[1] {
        0x5a => Ok(()),
        0x5b => Err(ConnectError::target(UpstreamFailure::Unreachable)),
        0x5c | 0x5d => Err(ConnectError::proxy(UpstreamFailure::AuthRejected)),
        code => Err(protocol(&format!("SOCKS4 code {code}"))),
    }
}

/// The part of SOCKS5 before the command, with or without a login.
pub(crate) async fn socks5_log_in(
    stream: &mut (impl AsyncBufRead + AsyncWrite + Unpin),
    via: &UpstreamProxy,
) -> Result<(), ConnectError> {
    let greeting: &[u8] = match via.credentials {
        // Some proxies know their users by address and refuse a login.
        Some(_) => &[socks5::VERSION, 2, socks5::NO_LOGIN, socks5::PASSWORD_LOGIN],
        None => &[socks5::VERSION, 1, socks5::NO_LOGIN],
    };
    send_proxy(stream, greeting).await?;
    let mut choice = [0; 2];
    stream.read_exact(&mut choice).await.map_err(broken_proxy)?;
    match (choice, &via.credentials) {
        ([socks5::VERSION, socks5::NO_LOGIN], _) => Ok(()),
        ([socks5::VERSION, socks5::PASSWORD_LOGIN], Some(login)) => {
            let fields = [
                login.username.as_bytes(),
                login.password.expose().as_bytes(),
            ];
            let mut request = vec![socks5::LOGIN_VERSION];
            for field in fields {
                let length = u8::try_from(field.len())
                    .map_err(|_| protocol_proxy("the login is too long for SOCKS5"))?;
                request.push(length);
                request.extend(field);
            }
            send_proxy(stream, &request).await?;
            let mut reply = [0; 2];
            stream.read_exact(&mut reply).await.map_err(broken_proxy)?;
            if reply[0] != socks5::LOGIN_VERSION {
                return Err(protocol_proxy("the reply is not SOCKS5 login"));
            }
            if reply[1] == 0 {
                Ok(())
            } else {
                Err(ConnectError::proxy(UpstreamFailure::AuthRejected))
            }
        }
        ([socks5::VERSION, _], _) => Err(ConnectError::proxy(UpstreamFailure::AuthRejected)),
        _ => Err(protocol_proxy("the reply is not SOCKS5")),
    }
}

/// Sends one command after the login. Returns the address that the proxy bound for it.
pub(crate) async fn socks5_command(
    stream: &mut (impl AsyncBufRead + AsyncWrite + Unpin),
    command: u8,
    to: &Target,
) -> Result<Target, ConnectError> {
    let mut request = vec![socks5::VERSION, command, 0];
    socks5::write_target(&mut request, to)
        .map_err(|_| protocol("the destination is too long for SOCKS5"))?;
    send(stream, &request).await?;
    let mut reply = [0; 3];
    stream.read_exact(&mut reply).await.map_err(broken)?;
    if reply[0] != socks5::VERSION || reply[2] != 0 {
        return Err(protocol("the reply is not SOCKS5"));
    }
    match reply[1] {
        socks5::reply::SUCCEEDED => socks5::read_target(stream).await.map_err(broken),
        socks5::reply::REFUSED if command == socks5::CONNECT => Err(refused(to)),
        socks5::reply::REFUSED | socks5::reply::COMMAND_UNSUPPORTED
            if command == socks5::UDP_ASSOCIATE =>
        {
            Err(ConnectError::target(UpstreamFailure::UdpUnsupported))
        }
        // Many proxies answer "general failure" for whatever goes wrong behind them. The login and
        // the command were fine by then, so it says nothing against the proxy.
        socks5::reply::FAILED | socks5::reply::NETWORK_UNREACHABLE..=socks5::reply::TIMED_OUT => {
            Err(ConnectError::target(UpstreamFailure::Unreachable))
        }
        code => Err(protocol(&format!("SOCKS5 code {code}"))),
    }
}

/// Providers that sell web access refuse other ports. On a web port the destination itself is what
/// they refuse.
fn refused(to: &Target) -> ConnectError {
    ConnectError::target(match to.port() {
        80 | 443 => UpstreamFailure::TargetRefused,
        port => UpstreamFailure::PortRefused { port },
    })
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> Result<(), ConnectError> {
    let sent = async {
        stream.write_all(bytes).await?;
        stream.flush().await
    };
    sent.await.map_err(broken)
}

/// The connection failed in the middle of the handshake.
fn broken(error: io::Error) -> ConnectError {
    let inner = error.get_ref().and_then(|inner| inner.downcast_ref());
    match inner {
        Some(UpstreamFailure::DataCapReached) => {
            ConnectError::proxy(UpstreamFailure::DataCapReached)
        }
        // The kind alone, because the text of a library error could quote the login.
        _ => protocol(&format!("the connection broke ({})", error.kind())),
    }
}

async fn send_proxy(
    stream: &mut (impl AsyncWrite + Unpin),
    bytes: &[u8],
) -> Result<(), ConnectError> {
    let sent = async {
        stream.write_all(bytes).await?;
        stream.flush().await
    };
    sent.await.map_err(broken_proxy)
}

fn broken_proxy(error: io::Error) -> ConnectError {
    let inner = error.get_ref().and_then(|inner| inner.downcast_ref());
    match inner {
        Some(UpstreamFailure::DataCapReached) => {
            ConnectError::proxy(UpstreamFailure::DataCapReached)
        }
        _ => protocol_proxy(&format!("the connection broke ({})", error.kind())),
    }
}

fn protocol(detail: &str) -> ConnectError {
    ConnectError::target(UpstreamFailure::Protocol {
        detail: detail.to_owned(),
    })
}

fn protocol_proxy(detail: &str) -> ConnectError {
    ConnectError::proxy(UpstreamFailure::Protocol {
        detail: detail.to_owned(),
    })
}
