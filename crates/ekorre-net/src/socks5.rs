//! The parts of SOCKS5 (RFC 1928 and RFC 1929) that the upstream side and the loopback side share.

use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};

use tokio::io::{AsyncRead, AsyncReadExt};

use crate::connector::Target;

pub(crate) const VERSION: u8 = 5;
pub(crate) const NO_LOGIN: u8 = 0;
pub(crate) const PASSWORD_LOGIN: u8 = 2;
pub(crate) const NO_METHOD: u8 = 0xff;
/// Of the login exchange, which has its own version number.
pub(crate) const LOGIN_VERSION: u8 = 1;

pub(crate) const CONNECT: u8 = 1;
pub(crate) const UDP_ASSOCIATE: u8 = 3;

pub(crate) mod reply {
    pub(crate) const SUCCEEDED: u8 = 0;
    pub(crate) const FAILED: u8 = 1;
    pub(crate) const REFUSED: u8 = 2;
    pub(crate) const NETWORK_UNREACHABLE: u8 = 3;
    pub(crate) const HOST_UNREACHABLE: u8 = 4;
    pub(crate) const TIMED_OUT: u8 = 6;
    pub(crate) const COMMAND_UNSUPPORTED: u8 = 7;
}

const IPV4: u8 = 1;
const DOMAIN: u8 = 3;
const IPV6: u8 = 4;

/// Appends the address type, address and port. Rejects names longer than 255 bytes instead of
/// truncating their length byte.
pub(crate) fn write_target(message: &mut Vec<u8>, target: &Target) -> io::Result<()> {
    match target {
        Target::Domain(name, _) => {
            let len = u8::try_from(name.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
            message.extend([DOMAIN, len]);
            message.extend(name.as_bytes());
        }
        Target::Ip(address) => match address.ip() {
            IpAddr::V4(ip) => {
                message.push(IPV4);
                message.extend(ip.octets());
            }
            IpAddr::V6(ip) => {
                message.push(IPV6);
                message.extend(ip.octets());
            }
        },
    }
    message.extend(target.port().to_be_bytes());
    Ok(())
}

/// Reads what [`write_target`] writes.
pub(crate) async fn read_target(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Target> {
    let ip: IpAddr = match stream.read_u8().await? {
        IPV4 => Ipv4Addr::from(stream.read_u32().await?).into(),
        IPV6 => Ipv6Addr::from(stream.read_u128().await?).into(),
        DOMAIN => {
            let mut name = vec![0; stream.read_u8().await?.into()];
            stream.read_exact(&mut name).await?;
            let port = stream.read_u16().await?;
            return std::str::from_utf8(&name)
                .ok()
                .and_then(|name| Target::named(name, port))
                .ok_or_else(|| io::ErrorKind::InvalidData.into());
        }
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    let port = stream.read_u16().await?;
    Ok(Target::Ip(SocketAddr::new(ip, port)))
}

/// A datagram for a UDP relay: a header with the target, then the payload.
pub(crate) fn udp_frame(target: &Target, payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![0, 0, 0];
    write_target(&mut frame, target).expect("a Target name fits in 255 bytes");
    frame.extend(payload);
    frame
}

/// Two reserved bytes (`0x0000`), then the fragment number (`0x00`). Ekorre drops malformed or
/// fragmented datagrams, as RFC 1928 requires.
pub(crate) fn is_whole_datagram(frame: &[u8]) -> bool {
    frame.len() > 4 && frame[0] == 0 && frame[1] == 0 && frame[2] == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_datagram_rsv_and_domain_length() {
        assert!(is_whole_datagram(&[0, 0, 0, 1, 127]));
        assert!(!is_whole_datagram(&[1, 0, 0, 1, 127]));
        assert!(!is_whole_datagram(&[0, 1, 0, 1, 127]));
        assert!(!is_whole_datagram(&[0, 0, 1, 1, 127]));
        let mut buf = Vec::new();
        let long = Target::Domain("a".repeat(256), 80);
        assert!(write_target(&mut buf, &long).is_err());
    }
}
