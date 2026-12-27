//! Asks GitHub which release of Ekorre is the newest one, and fetches its files.

use std::{io, time::Duration};

use ekorre_core::{CheckUrl, UpstreamProxy};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

use crate::{
    connector::{Connector, Target},
    http,
};

/// GitHub answers with a redirect to the page of the newest release, and that names the version. So
/// the check needs no account, no API with a limit for each address, and nothing after the head.
const LATEST_RELEASE: &str = "https://github.com/Microck/ekorre/releases/latest";
const RELEASE_PAGE: &str = "https://github.com/Microck/ekorre/releases/tag/v";
const RELEASE_FILES: &str = "https://github.com/Microck/ekorre/releases/download/v";
/// For the connection and the head of an answer, and again for each piece of a file.
const ANSWER_LIMIT: Duration = Duration::from_secs(20);
/// GitHub sends every download on to its file servers once.
const MAX_REDIRECTS: usize = 3;

/// How the daemon reaches GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Road {
    /// Like all traffic of the tunnel. The proxy looks up the name, so GitHub sees only the exit.
    Proxy(UpstreamProxy),
    /// Like any other program, while Ekorre neither carries nor blocks traffic. The socket has no
    /// mark, so a block that comes in the meantime stops it too.
    Direct,
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

impl Connector {
    /// The version of the newest release, such as "0.1.2".
    pub async fn latest_release(&self, road: &Road) -> io::Result<String> {
        let url = CheckUrl::parse(LATEST_RELEASE).expect("the address of the releases is valid");
        let (head, _) = self.ask_github(road, &url).await?;
        if !matches!(http::status_of(&head), Some(301 | 302 | 303 | 307 | 308)) {
            return Err(invalid("GitHub named no release"));
        }
        http::header(&head, "location")
            .and_then(version_in)
            .ok_or_else(|| invalid("GitHub named no release"))
    }

    /// Writes one file of a release to `to`. It is only what GitHub sent: the caller must check it.
    pub async fn release_file(
        &self,
        road: &Road,
        version: &str,
        name: &str,
        max_bytes: u64,
        to: &mut (impl AsyncWrite + Unpin),
    ) -> io::Result<()> {
        let mut address = format!("{RELEASE_FILES}{version}/{name}");
        for _ in 0..=MAX_REDIRECTS {
            let url = CheckUrl::parse(&address).map_err(io::Error::other)?;
            if !is_github(&url) {
                return Err(invalid("GitHub named another server"));
            }
            let (head, mut body) = self.ask_github(road, &url).await?;
            match http::status_of(&head) {
                Some(200) => {
                    let length = http::header(&head, "content-length")
                        .and_then(|length| length.parse().ok())
                        .filter(|length| *length <= max_bytes)
                        .ok_or_else(|| invalid("the file has no usable length"))?;
                    return copy_steadily(&mut body, to, length).await;
                }
                Some(301 | 302 | 303 | 307 | 308) => {
                    address = http::header(&head, "location")
                        .ok_or_else(|| invalid("the redirect leads nowhere"))?
                        .to_owned();
                }
                _ => return Err(io::ErrorKind::NotFound.into()),
            }
        }
        Err(invalid("too many redirects"))
    }

    async fn ask_github(
        &self,
        road: &Road,
        url: &CheckUrl,
    ) -> io::Result<(Vec<u8>, impl AsyncRead + Unpin + use<>)> {
        let ask = async {
            let stream: Box<dyn Stream> = match road {
                Road::Proxy(via) => Box::new(
                    self.connect(via, &Target::service(url))
                        .await
                        .map_err(io::Error::other)?,
                ),
                Road::Direct => Box::new(self.dialer().direct(url.host(), url.port()).await?),
            };
            self.request(stream, url).await
        };
        timeout(ANSWER_LIMIT, ask).await?
    }
}

/// Fails when the sender pauses for too long. A slow proxy may take as long as it needs.
async fn copy_steadily(
    from: &mut (impl AsyncRead + Unpin),
    to: &mut (impl AsyncWrite + Unpin),
    length: u64,
) -> io::Result<()> {
    let mut from = from.take(length);
    let mut piece = vec![0; 64 * 1024];
    while from.limit() > 0 {
        let read = timeout(ANSWER_LIMIT, from.read(&mut piece)).await??;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        to.write_all(&piece[..read]).await?;
    }
    to.flush().await
}

/// The signature protects the files. This keeps a wrong redirect from telling others about them.
fn is_github(url: &CheckUrl) -> bool {
    let host = url.host();
    url.port() == 443 && (host == "github.com" || host.ends_with(".githubusercontent.com"))
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

/// Only a page of Ekorre's own releases counts, and only a plain version. It goes into links and the
/// names of files.
fn version_in(page: &str) -> Option<String> {
    let version = page.strip_prefix(RELEASE_PAGE)?;
    let numbers: Vec<&str> = version.split('.').collect();
    // `parse` alone would take a sign or leading zeros.
    let is_number = |text: &&str| {
        !(text.len() > 1 && text.starts_with('0'))
            && text.bytes().all(|byte| byte.is_ascii_digit())
            && text.parse::<u32>().is_ok()
    };
    (numbers.len() == 3 && numbers.iter().all(is_number)).then(|| version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::{CheckUrl, is_github, version_in};

    #[test]
    fn takes_a_version_only_from_a_release_of_ekorre() {
        let page = "https://github.com/Microck/ekorre/releases/tag";
        assert_eq!(
            version_in(&format!("{page}/v0.10.2")).as_deref(),
            Some("0.10.2")
        );
        for location in [
            // Where GitHub leads when there is no release.
            "https://github.com/Microck/ekorre/releases".to_owned(),
            "https://example.com/Microck/ekorre/releases/tag/v9.0.0".to_owned(),
            format!("{page}/v1.0.0-rc.1"),
            format!("{page}/v01.2.3"),
            format!("{page}/v1.02.3"),
            format!("{page}/v1.0"),
            format!("{page}/v1.0.+1"),
            format!("{page}/v1.0.0/../../../../evil"),
        ] {
            assert_eq!(version_in(&location), None, "{location}");
        }
    }

    #[test]
    fn follows_a_download_only_to_the_servers_of_github() {
        let is_github = |url: &str| is_github(&CheckUrl::parse(url).unwrap());
        assert!(is_github(
            "https://release-assets.githubusercontent.com/a?b=c"
        ));
        for other in [
            "https://github.com.example.com/a",
            "https://githubusercontent.com.example.com/a",
            "https://evilgithubusercontent.com/a",
            "https://github.com:8443/a",
        ] {
            assert!(!is_github(other), "{other}");
        }
    }
}
