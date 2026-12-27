//! Reads proxy lists. `extension/` implements the same grammar, and `fixtures/import-cases.json`
//! holds both to it.

use std::{
    collections::HashSet,
    net::{Ipv4Addr, Ipv6Addr},
};

use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};

use crate::value::{Credentials, Scheme, Secret, UpstreamProxy};

/// One line of a proxy list that is neither blank nor a comment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedRow {
    /// Counts every line of the text, from 1.
    pub line: u32,
    pub outcome: ParsedOutcome,
}

/// Unlike [`ImportOutcome`], this holds the password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedOutcome {
    Parsed(UpstreamProxy),
    /// In the order the endpoints appear on the line. [`UpstreamProxy::to_uri`] spells out the one
    /// that the user picks.
    Ambiguous {
        readings: Vec<UpstreamProxy>,
    },
    Invalid {
        reason: ImportError,
    },
}

/// What clients see of a [`ParsedRow`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ImportRow {
    pub line: u32,
    pub outcome: ImportOutcome,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ImportOutcome {
    Parsed {
        scheme: Scheme,
        host: String,
        port: u16,
        username: Option<String>,
        has_password: bool,
    },
    /// Each reading as `host:port`, in the order they appear on the line. The logins stay out,
    /// because this goes to clients.
    Ambiguous {
        readings: Vec<String>,
    },
    Invalid {
        reason: ImportError,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "snake_case")]
pub enum ImportError {
    #[error("use http, https, socks4 or socks5")]
    UnknownScheme,
    #[error("the port is missing")]
    MissingPort,
    #[error("the port must be a number from 1 to 65535")]
    BadPort,
    #[error("the host is not a valid name or address, and an IPv6 address needs brackets")]
    BadHost,
    #[error("the login has a bad % code or a control character")]
    BadEncoding,
    #[error("this proxy is already in the list")]
    Duplicate,
}

impl From<&ParsedRow> for ImportRow {
    fn from(row: &ParsedRow) -> Self {
        let outcome = match &row.outcome {
            ParsedOutcome::Parsed(proxy) => ImportOutcome::Parsed {
                scheme: proxy.scheme,
                host: proxy.host.clone(),
                port: proxy.port,
                username: proxy
                    .credentials
                    .as_ref()
                    .map(|login| login.username.clone()),
                has_password: proxy
                    .credentials
                    .as_ref()
                    .is_some_and(|login| !login.password.expose().is_empty()),
            },
            ParsedOutcome::Ambiguous { readings } => ImportOutcome::Ambiguous {
                readings: readings
                    .iter()
                    .map(|proxy| format_endpoint(&proxy.host, proxy.port))
                    .collect(),
            },
            ParsedOutcome::Invalid { reason } => ImportOutcome::Invalid { reason: *reason },
        };
        Self {
            line: row.line,
            outcome,
        }
    }
}

/// Splits on `\r\n`, `\n`, or bare `\r`, matching `str::lines` on a trailing line ending.
fn split_lines(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        match text.find(['\r', '\n']) {
            Some(at) => {
                let line = &text[..at];
                let rest = &text[at + 1..];
                text = if text.as_bytes()[at] == b'\r' {
                    rest.strip_prefix('\n').unwrap_or(rest)
                } else {
                    rest
                };
                Some(line)
            }
            None => Some(std::mem::take(&mut text)),
        }
    })
}

/// Reads one proxy per line. Skips blank lines and lines that start with `#`.
pub fn parse_list(text: &str, default_scheme: Scheme) -> Vec<ParsedRow> {
    // Windows editors put a byte order mark at the start of a file.
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut rows: Vec<ParsedRow> = (1..)
        .zip(split_lines(text).map(str::trim))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
        .map(|(number, line)| {
            let outcome = parse_line(line, default_scheme)
                .unwrap_or_else(|reason| ParsedOutcome::Invalid { reason });
            ParsedRow {
                line: number,
                outcome,
            }
        })
        .collect();
    for index in duplicates(&rows) {
        rows[index].outcome = ParsedOutcome::Invalid {
            reason: ImportError::Duplicate,
        };
    }
    rows
}

/// Rows that repeat an earlier row in full. Rows that differ only in the login are separate exits,
/// because some providers put the country in the username or the password.
fn duplicates(rows: &[ParsedRow]) -> Vec<usize> {
    let mut seen = HashSet::new();
    rows.iter()
        .enumerate()
        .filter_map(|(index, row)| {
            let ParsedOutcome::Parsed(proxy) = &row.outcome else {
                return None;
            };
            (!seen.insert(proxy)).then_some(index)
        })
        .collect()
}

fn parse_line(line: &str, default_scheme: Scheme) -> Result<ParsedOutcome, ImportError> {
    if let Some((scheme, rest)) = line.split_once("://")
        && is_scheme_name(scheme)
    {
        return parse_uri(scheme, rest).map(ParsedOutcome::Parsed);
    }

    // The two forms with a login can both fit one line, because a password may hold `:` and `@`.
    // Read the line each way, and accept it only when exactly one way works.
    let login_last = parse_login_last(line, default_scheme);
    let Some((login, endpoint)) = line.rsplit_once('@') else {
        let proxy = login_last?;
        return Ok(match parse_reversed(line, default_scheme) {
            Some(second) if second != proxy => ParsedOutcome::Ambiguous {
                readings: vec![proxy, second],
            },
            _ => ParsedOutcome::Parsed(proxy),
        });
    };
    let login_first = parse_login_first(login, endpoint, default_scheme);
    match (login_last, login_first) {
        (Ok(last), Ok(first)) if last != first => Ok(ParsedOutcome::Ambiguous {
            readings: vec![last, first],
        }),
        (Ok(proxy), _) => Ok(ParsedOutcome::Parsed(proxy)),
        (Err(_), first) => first.map(ParsedOutcome::Parsed),
    }
}

/// Tells `http://host:80` from `host:80:alice:http://x`, where the `://` belongs to a password.
fn is_scheme_name(text: &str) -> bool {
    text.starts_with(|first: char| first.is_ascii_alphabetic())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// `scheme://host:port` or `scheme://user:pass@host:port`, with the login percent-encoded.
fn parse_uri(scheme: &str, rest: &str) -> Result<UpstreamProxy, ImportError> {
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "http" => Scheme::Http,
        "https" => Scheme::Https,
        "socks4" | "socks4a" => Scheme::Socks4,
        "socks5" | "socks5h" => Scheme::Socks5,
        _ => return Err(ImportError::UnknownScheme),
    };
    // RFC 3986 §3.2: authority ends at the first `/`, `?`, or `#`. Only a bare trailing `/` is
    // allowed (browsers and shells add one when copying a URL); anything after it cannot hijack `@`.
    let (authority, tail) = match rest.find(['/', '?', '#']) {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    if !tail.is_empty() && tail != "/" {
        return Err(ImportError::BadPort);
    }
    let (login, endpoint) = authority.rsplit_once('@').unwrap_or(("", authority));
    let (host, port) = split_endpoint(endpoint)?;
    let (username, password) = split_login(login);
    let credentials = credentials(percent_decode(username)?, percent_decode(password)?)?;
    Ok(UpstreamProxy {
        scheme,
        host,
        port,
        credentials,
    })
}

/// `user:pass@host:port` or `user:pass:host:port`, already split between login and endpoint.
fn parse_login_first(
    login: &str,
    endpoint: &str,
    scheme: Scheme,
) -> Result<UpstreamProxy, ImportError> {
    let (host, port) = split_endpoint(endpoint)?;
    let (username, password) = split_login(login);
    let credentials = credentials(username.to_owned(), password.to_owned())?;
    Ok(UpstreamProxy {
        scheme,
        host,
        port,
        credentials,
    })
}

/// `host:port` or `host:port:user:pass`. The password may contain `:`.
fn parse_login_last(line: &str, scheme: Scheme) -> Result<UpstreamProxy, ImportError> {
    let (host, rest) = split_host(line)?;
    let fields: Vec<&str> = rest
        .ok_or(ImportError::MissingPort)?
        .splitn(3, ':')
        .collect();
    let credentials = match fields[1..] {
        [] => None,
        [username, password] => credentials(username.to_owned(), password.to_owned())?,
        _ => return Err(ImportError::BadPort),
    };
    Ok(UpstreamProxy {
        scheme,
        host,
        port: parse_port(fields[0])?,
        credentials,
    })
}

/// A line that also reads as `user:pass:host:port`.
fn parse_reversed(line: &str, scheme: Scheme) -> Option<UpstreamProxy> {
    let endpoint = line.splitn(3, ':').nth(2)?;
    let login = line.strip_suffix(endpoint)?.strip_suffix(':')?;
    parse_login_first(login, endpoint, scheme).ok()
}

/// Splits at the first `:`. A login without one is a username.
fn split_login(login: &str) -> (&str, &str) {
    login.split_once(':').unwrap_or((login, ""))
}

/// `None` when there is no login at all. HTTP does not allow control characters in a login (RFC
/// 7617), and a zero byte would end a SOCKS4 username early.
fn credentials(username: String, password: String) -> Result<Option<Credentials>, ImportError> {
    if [&username, &password]
        .iter()
        .any(|text| text.contains(|c: char| c.is_ascii_control()))
    {
        return Err(ImportError::BadEncoding);
    }
    Ok(Credentials::unless_empty(username, Secret::new(password)))
}

/// Stricter than the `percent-encoding` crate, which leaves a `%` that starts no code as it is.
fn percent_decode(text: &str) -> Result<String, ImportError> {
    let is_code = |after: &str| {
        after
            .as_bytes()
            .get(..2)
            .is_some_and(|code| code.iter().all(u8::is_ascii_hexdigit))
    };
    if !text.split('%').skip(1).all(is_code) {
        return Err(ImportError::BadEncoding);
    }
    let decoded = percent_decode_str(text)
        .decode_utf8()
        .map_err(|_| ImportError::BadEncoding)?;
    Ok(decoded.into_owned())
}

/// `host:port`, with brackets around an IPv6 address.
pub(crate) fn split_endpoint(text: &str) -> Result<(String, u16), ImportError> {
    let (host, port) = split_host(text)?;
    Ok((host, parse_port(port.ok_or(ImportError::MissingPort)?)?))
}

/// `host:port`, with brackets around an IPv6 address, which `host` itself does not have.
pub fn format_endpoint(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// The host in lower case without brackets, and what follows the next `:`.
pub(crate) fn split_host(text: &str) -> Result<(String, Option<&str>), ImportError> {
    if let Some(inner) = text.strip_prefix('[') {
        let (address, rest) = inner.split_once(']').ok_or(ImportError::BadHost)?;
        let ip = address
            .parse::<Ipv6Addr>()
            .map_err(|_| ImportError::BadHost)?;
        let rest = match rest {
            "" => None,
            _ => Some(rest.strip_prefix(':').ok_or(ImportError::BadHost)?),
        };
        return Ok((ip.to_string(), rest));
    }
    let (host, rest) = match text.split_once(':') {
        Some((host, rest)) => (host, Some(rest)),
        None => (text, None),
    };
    // `fe80::7` would otherwise read as the host `fe80` with a bad port.
    if !is_name_or_ipv4(host) || text.parse::<Ipv6Addr>().is_ok() {
        return Err(ImportError::BadHost);
    }
    Ok((host.to_ascii_lowercase(), rest))
}

/// Whether `host` is one that this module would return: a name, an IPv4 address, or an IPv6
/// address without brackets.
pub(crate) fn is_host(host: &str) -> bool {
    is_name_or_ipv4(host) || host.parse::<Ipv6Addr>().is_ok()
}

fn is_name_or_ipv4(host: &str) -> bool {
    let is_label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    };
    // System resolvers read `1.2.3` as an address in an old notation, so a host that ends in a
    // number must be a whole IPv4 address.
    let last = host.rsplit('.').next().unwrap_or(host);
    if !last.is_empty() && last.chars().all(|c| c.is_ascii_digit()) {
        return host.parse::<Ipv4Addr>().is_ok();
    }
    host.len() <= 253 && host.split('.').all(is_label)
}

/// Digits only, because `u16` also parses `+80`.
pub(crate) fn parse_port(text: &str) -> Result<u16, ImportError> {
    if !text.chars().all(|c| c.is_ascii_digit()) {
        return Err(ImportError::BadPort);
    }
    match text.parse() {
        Ok(0) | Err(_) => Err(ImportError::BadPort),
        Ok(port) => Ok(port),
    }
}
