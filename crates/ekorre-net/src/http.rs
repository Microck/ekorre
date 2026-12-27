//! The parts of HTTP/1 that Ekorre reads and writes: the heads of requests and answers, and the
//! requests that programs send to a proxy.

use std::io;

use ekorre_core::Credentials;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, copy};

use crate::{base64, connector::Target};

/// Of a request and of an answer.
const MAX_HEAD_BYTES: u64 = 64 * 1024;
/// The size of a chunk in hex, and perhaps an extension.
const MAX_CHUNK_LINE_BYTES: u64 = 1024;

/// Reads up to the empty line. What follows stays in the buffer. Some servers end their lines
/// without a carriage return.
pub(crate) async fn read_head(stream: &mut (impl AsyncBufRead + Unpin)) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    let mut limited = stream.take(MAX_HEAD_BYTES);
    loop {
        let start = head.len();
        if limited.read_until(b'\n', &mut head).await? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        if matches!(&head[start..], b"\r\n" | b"\n") {
            return Ok(head);
        }
    }
}

/// The status of an answer. `None` when it is not HTTP/1.
pub(crate) fn status_of(head: &[u8]) -> Option<u16> {
    let [_minor, b' ', rest @ ..] = head.strip_prefix(b"HTTP/1.")? else {
        return None;
    };
    let (code, after) = rest.split_first_chunk::<3>()?;
    // The first three digits of a longer number could look like an interim answer, and the program
    // would then wait for a real one.
    let is_whole = matches!(after.first(), None | Some(b' ' | b'\r' | b'\n'));
    // `parse` alone would take a sign as well.
    if !is_whole || !code.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(code).ok()?.parse().ok()
}

/// The value of a header in the head of an answer.
pub(crate) fn header<'a>(head: &'a [u8], wanted: &str) -> Option<&'a str> {
    head.split(|byte| *byte == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok()?.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
        .map(|(_, value)| value.trim())
}

/// The value of `Proxy-Authorization` for a login.
pub(crate) fn basic_login(login: &Credentials) -> String {
    let login = format!("{}:{}", login.username, login.password.expose());
    format!("Basic {}", base64::encode(login.as_bytes()))
}

/// The head of an answer with `Connection: close` in place of what the server says about the
/// connection. That header is about the way to Ekorre, and the server does not know it.
pub(crate) fn with_close(head: &[u8]) -> Vec<u8> {
    const DROPPED: [&[u8]; 3] = [b"connection", b"keep-alive", b"proxy-connection"];
    let mut lines = head.split_inclusive(|byte| *byte == b'\n');
    let mut closing = lines.next().unwrap_or_default().to_vec();
    closing.extend(b"Connection: close\r\n");
    let mut is_dropped = false;
    for line in lines {
        // An indented line goes on with the header above it.
        if !line.starts_with(b" ") && !line.starts_with(b"\t") {
            let name = line.split(|byte| *byte == b':').next().unwrap_or_default();
            is_dropped = DROPPED
                .iter()
                .any(|dropped| name.trim_ascii().eq_ignore_ascii_case(dropped));
        }
        if !is_dropped {
            closing.extend(line);
        }
    }
    closing
}

/// One request to an HTTP proxy.
#[derive(Debug, PartialEq)]
pub(crate) struct ProxyRequest<'a> {
    pub(crate) target: Target,
    /// The value of `Proxy-Authorization`.
    pub(crate) login: Option<&'a str>,
    /// What to send on for `GET http://host/path`. `None` for `CONNECT`.
    pub(crate) forward: Option<Forward>,
}

/// A request in the form that a web server reads.
#[derive(Debug, PartialEq)]
pub(crate) struct Forward {
    pub(crate) head: String,
    pub(crate) body: Body,
}

/// Where a request ends.
#[derive(Debug, PartialEq)]
pub(crate) enum Body {
    Length(u64),
    Chunked,
}

impl<'a> ProxyRequest<'a> {
    pub(crate) fn parse(head: &'a str) -> Option<Self> {
        let mut lines = head.trim_end_matches("\r\n").split("\r\n");
        let mut words = lines.next()?.split(' ');
        let (method, address, version) = (words.next()?, words.next()?, words.next()?);
        if !version.starts_with("HTTP/1.") || words.next().is_some() {
            return None;
        }
        // The web server must read the same headers, or it could see another end of the request.
        let headers: Vec<(&str, &str)> = lines
            .map(|line| line.split_once(':'))
            .map(|header| {
                header.filter(|(name, value)| {
                    let is_name = |name: &str| name.bytes().all(|byte| byte.is_ascii_graphic());
                    !name.is_empty() && is_name(name) && !value.contains(['\r', '\n'])
                })
            })
            .collect::<Option<_>>()?;
        let login = headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("proxy-authorization"))
            .map(|(_, value)| value.trim());
        if method == "CONNECT" {
            return Some(Self {
                target: split_authority(address, None)?,
                login,
                forward: None,
            });
        }
        let rest = address.strip_prefix("http://")?;
        let path_start = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(path_start);
        let slash = if path.starts_with('/') { "" } else { "/" };
        let mut head = format!("{method} {slash}{path} {version}\r\n");
        for (name, value) in &headers {
            let is_for_the_proxy = name.to_ascii_lowercase().starts_with("proxy-")
                || name.eq_ignore_ascii_case("connection");
            if !is_for_the_proxy {
                head += &format!("{name}:{value}\r\n");
            }
        }
        // The next request may name another host, so each connection carries one.
        head += "Connection: close\r\n\r\n";
        let body = Body::of(&headers)?;
        Some(Self {
            target: split_authority(authority, Some(80))?,
            login,
            forward: Some(Forward { head, body }),
        })
    }
}

/// `host:port`, where an IPv6 host has brackets.
fn split_authority(authority: &str, default_port: Option<u16>) -> Option<Target> {
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.ends_with(']') => (host, port.parse().ok()?),
        _ => (authority, default_port?),
    };
    let host = match host.strip_prefix('[') {
        Some(rest) => rest.strip_suffix(']')?,
        None => host,
    };
    Target::named(host, port)
}

impl Body {
    /// `None` when the headers can be read in two ways.
    fn of(headers: &[(&str, &str)]) -> Option<Self> {
        let values = |wanted: &str| -> Vec<&str> {
            headers
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case(wanted))
                .map(|(_, value)| value.trim())
                .collect()
        };
        let (lengths, codings) = (values("content-length"), values("transfer-encoding"));
        match (&lengths[..], &codings[..]) {
            ([], []) => Some(Self::Length(0)),
            // `parse` alone would take a sign as well.
            ([length], []) if length.bytes().all(|byte| byte.is_ascii_digit()) => {
                length.parse().ok().map(Self::Length)
            }
            ([], [coding]) if coding.eq_ignore_ascii_case("chunked") => Some(Self::Chunked),
            _ => None,
        }
    }

    /// Sends the body on, and nothing after it.
    pub(crate) async fn send(
        &self,
        from: &mut (impl AsyncBufRead + Unpin),
        to: &mut (impl AsyncWrite + Unpin),
    ) -> io::Result<()> {
        if let Self::Length(length) = self {
            return copy_exactly(from, to, *length).await;
        }
        loop {
            // Written anew, so that both sides read the same size.
            let size = read_chunk_size(from).await?;
            to.write_all(format!("{size:x}\r\n").as_bytes()).await?;
            if size == 0 {
                break;
            }
            copy_exactly(from, to, size).await?;
            let mut end = [0; 2];
            from.read_exact(&mut end).await?;
            if end != *b"\r\n" {
                return Err(io::ErrorKind::InvalidData.into());
            }
            to.write_all(b"\r\n").await?;
            to.flush().await?;
        }
        // A proxy may drop the trailers, which look like a head without a first line.
        read_head(from).await?;
        to.write_all(b"\r\n").await?;
        to.flush().await
    }
}

async fn copy_exactly(
    from: &mut (impl AsyncBufRead + Unpin),
    to: &mut (impl AsyncWrite + Unpin),
    length: u64,
) -> io::Result<()> {
    if copy(&mut from.take(length), to).await? == length {
        Ok(())
    } else {
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}

async fn read_chunk_size(from: &mut (impl AsyncBufRead + Unpin)) -> io::Result<u64> {
    let mut line = Vec::new();
    from.take(MAX_CHUNK_LINE_BYTES)
        .read_until(b'\n', &mut line)
        .await?;
    line.strip_suffix(b"\r\n")
        .and_then(|line| std::str::from_utf8(line).ok())
        .and_then(|line| line.split(';').next())
        .map(str::trim)
        .filter(|size| size.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .and_then(|size| u64::from_str_radix(size, 16).ok())
        .ok_or_else(|| io::ErrorKind::InvalidData.into())
}

#[cfg(test)]
mod tests {
    use super::{Body, ProxyRequest, Target, header, status_of, with_close};

    #[test]
    fn rewrites_a_plain_request_for_the_web_server() {
        let head = "GET http://example.com/a?b=c HTTP/1.1\r\nHost: example.com\r\n\
                    Proxy-Authorization: Basic eDp5\r\nProxy-Connection: keep-alive\r\n\
                    Connection: keep-alive\r\nAccept: */*\r\n\r\n";
        let request = ProxyRequest::parse(head).unwrap();
        assert_eq!(request.target, Target::Domain("example.com".into(), 80));
        assert_eq!(request.login, Some("Basic eDp5"));
        let forward = request.forward.unwrap();
        assert_eq!(
            forward.head,
            "GET /a?b=c HTTP/1.1\r\nHost: example.com\r\nAccept: */*\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(forward.body, Body::Length(0));
    }

    /// Bytes that are not UTF-8 pass, because old web servers send them in file names.
    #[test]
    fn an_answer_says_nothing_else_about_the_connection() {
        let head = b"HTTP/1.0 200 OK\nDate: x\nCONNECTION : keep-alive,\n\tfoo\nName: \xe9\n\n";
        assert_eq!(
            with_close(head),
            b"HTTP/1.0 200 OK\nConnection: close\r\nDate: x\nName: \xe9\n\n"
        );
    }

    #[test]
    fn finds_a_header_in_any_case() {
        let head = b"HTTP/1.1 302 Found\r\nServer: x\r\nlocation: https://a.test/b:c\r\n\r\n";
        assert_eq!(header(head, "Location"), Some("https://a.test/b:c"));
        assert_eq!(header(head, "content-length"), None);
    }

    #[test]
    fn a_status_has_exactly_three_digits() {
        for (line, status) in [
            ("HTTP/1.1 200 OK\r\n", Some(200)),
            ("HTTP/1.0 404\r\n", Some(404)),
            ("HTTP/1.1 100\n", Some(100)),
            ("HTTP/1.1 204", Some(204)),
            ("HTTP/1.1 1000 OK\r\n", None),
            ("HTTP/1.1 100x\r\n", None),
            ("HTTP/1.1 10\r\n", None),
            ("HTTP/1.1 +10 OK\r\n", None),
            ("HTTP/1.1  200 OK\r\n", None),
            ("HTTP/2 200 OK\r\n", None),
        ] {
            assert_eq!(status_of(line.as_bytes()), status, "{line:?}");
        }
    }

    #[test]
    fn refuses_what_is_not_a_proxy_request() {
        for head in [
            "GET / HTTP/1.1\r\n\r\n",
            "CONNECT example.com HTTP/1.1\r\n\r\n",
            "CONNECT exa\tmple.com:443 HTTP/1.1\r\n\r\n",
            "GET http://user@example.com/ HTTP/1.1\r\n\r\n",
            "GET http://example.com/ HTTP/2\r\n\r\n",
            "\x16\x03\x01\r\n\r\n",
        ] {
            assert_eq!(ProxyRequest::parse(head), None, "{head:?}");
        }
    }
}
