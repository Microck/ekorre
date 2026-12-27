//! Asks a web service which address the world sees.

use std::{io, net::IpAddr, time::Duration};

use ekorre_core::{CheckUrl, UpstreamFailure, UpstreamProxy, parse_exit_ip};
use rustls::pki_types::ServerName;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    time::timeout,
};

use crate::{
    connector::{ConnectError, Connector, ProxiedStream, Scope, Target},
    http,
};

const ANSWER_LIMIT: Duration = Duration::from_secs(10);
const MAX_REPLY_BYTES: u64 = 16 * 1024;

impl Connector {
    /// The exit address of `via`. `Ok(None)` when the service gives no answer.
    ///
    /// An error means that the proxy itself failed, and the daemon then leaves it. One service that
    /// a proxy cannot or will not reach is no reason for that, whatever the proxy says about it:
    /// every other destination can still work.
    pub async fn check_exit(
        &self,
        via: &UpstreamProxy,
        url: &CheckUrl,
    ) -> Result<Option<IpAddr>, UpstreamFailure> {
        let stream = match self.connect(via, &Target::service(url)).await {
            Ok(stream) => stream,
            Err(ConnectError {
                scope: Scope::Target,
                ..
            }) => return Ok(None),
            Err(ConnectError {
                scope: Scope::Proxy,
                failure,
            }) => return Err(failure),
        };
        let answer = timeout(ANSWER_LIMIT, self.fetch(stream, url)).await;
        if self.meter().is_capped() {
            return Err(UpstreamFailure::DataCapReached);
        }
        Ok(answer.ok().and_then(Result::ok).flatten())
    }

    async fn fetch(&self, stream: ProxiedStream, url: &CheckUrl) -> io::Result<Option<IpAddr>> {
        let (head, reply) = self.request(stream, url).await?;
        let mut reply = reply.take(MAX_REPLY_BYTES);
        if http::status_of(&head) != Some(200) {
            return Ok(None);
        }
        let mut raw = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            match reply.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
                // Many servers close without the TLS close_notify. Keep any bytes already received.
                Err(_) if !raw.is_empty() => break,
                Err(error) => return Err(error),
            }
        }
        let body = String::from_utf8_lossy(&raw);
        Ok(parse_exit_ip(&body))
    }

    /// Asks for `url` over `stream`. Returns the head of the answer, and the body to read.
    /// The body has no limit yet.
    pub(crate) async fn request<S: AsyncRead + AsyncWrite + Unpin>(
        &self,
        stream: S,
        url: &CheckUrl,
    ) -> io::Result<(Vec<u8>, impl AsyncRead + Unpin + use<S>)> {
        let name = ServerName::try_from(url.host().to_owned()).map_err(io::Error::other)?;
        let mut stream = self.tls().connect(name, stream).await?;
        // The usual port goes without saying, and some servers know their name only without it.
        let authority = url.authority();
        let host = authority.strip_suffix(":443").unwrap_or(&authority);
        // HTTP/1.0 keeps the server from splitting the body into chunks. The request names no
        // program, so the service learns nothing about the user.
        let request = format!(
            "GET {} HTTP/1.0\r\nHost: {host}\r\nAccept: */*\r\n\r\n",
            url.path_and_query()
        );
        stream.write_all(request.as_bytes()).await?;
        stream.flush().await?;
        let mut reply = BufReader::new(stream);
        let head = http::read_head(&mut reply).await?;
        Ok((head, reply))
    }
}
