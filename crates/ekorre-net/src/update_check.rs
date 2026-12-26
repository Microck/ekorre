//! Asks GitHub which release of Ekorre is the newest one.

use std::{io, time::Duration};

use ekorre_core::{CheckUrl, UpstreamProxy};
use tokio::time::timeout;

use crate::connector::{Connector, Target};

/// GitHub answers with a redirect to the page of the newest release, and that names the version. So
/// the check needs no account, no API with a limit for each address, and nothing after the head.
const LATEST_RELEASE: &str = "https://github.com/Microck/ekorre/releases/latest";
const RELEASE_PAGE: &str = "https://github.com/Microck/ekorre/releases/tag/v";
const ANSWER_LIMIT: Duration = Duration::from_secs(10);

impl Connector {
    /// The version of the newest release, such as "0.1.2". Like all traffic of the daemon it goes
    /// through `via`, which also looks up the name, so GitHub sees only the exit address.
    pub async fn latest_release(&self, via: &UpstreamProxy) -> io::Result<String> {
        let url = CheckUrl::parse(LATEST_RELEASE).expect("the address of the releases is valid");
        let stream = self
            .connect(via, &Target::service(&url))
            .await
            .map_err(io::Error::other)?;
        let (head, _) = timeout(ANSWER_LIMIT, self.request(stream, &url)).await??;
        version_in(&head)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "GitHub named no release"))
    }
}

/// Only a page of Ekorre's own releases counts, and only a plain version. Clients put it into a link.
fn version_in(head: &[u8]) -> Option<String> {
    let (_, page) = head
        .split(|byte| *byte == b'\n')
        .filter_map(|line| std::str::from_utf8(line).ok()?.split_once(':'))
        .find(|(name, _)| name.eq_ignore_ascii_case("location"))?;
    let version = page.trim().strip_prefix(RELEASE_PAGE)?;
    let numbers: Vec<&str> = version.split('.').collect();
    // `parse` alone would take a sign as well.
    let is_number =
        |text: &&str| text.bytes().all(|byte| byte.is_ascii_digit()) && text.parse::<u32>().is_ok();
    (numbers.len() == 3 && numbers.iter().all(is_number)).then(|| version.to_owned())
}

#[cfg(test)]
mod tests {
    use super::version_in;

    #[test]
    fn takes_a_version_only_from_a_release_of_ekorre() {
        let version = |location: &str| {
            version_in(format!("HTTP/1.1 302 Found\r\n{location}\r\n\r\n").as_bytes())
        };
        let page = "https://github.com/Microck/ekorre/releases/tag";
        for header in ["Location", "location"] {
            let found = version(&format!("{header}: {page}/v0.10.2"));
            assert_eq!(found.as_deref(), Some("0.10.2"));
        }
        for location in [
            "Server: github.com".to_owned(),
            // Where GitHub leads when there is no release.
            "Location: https://github.com/Microck/ekorre/releases".to_owned(),
            "Location: https://example.com/Microck/ekorre/releases/tag/v9.0.0".to_owned(),
            format!("Location: {page}/v1.0.0-rc.1"),
            format!("Location: {page}/v1.0"),
            format!("Location: {page}/v1.0.+1"),
            format!("Location: {page}/v1.0.0/../../../../evil"),
        ] {
            assert_eq!(version(&location), None, "{location}");
        }
    }
}
