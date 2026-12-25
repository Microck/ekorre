use crate::import::{format_endpoint, parse_port, split_host};

const HTTPS_PORT: u16 = 443;

/// The address of the service that says where traffic comes out.
///
/// Its parts go into an HTTP request and to the proxy as they are, so a value exists only when
/// nothing in it can change the request or the destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckUrl {
    text: String,
    host: String,
    port: u16,
    path_and_query: String,
}

/// The text never quotes the address, which can hold a login by mistake.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CheckUrlError {
    /// Without TLS the proxy could forge the answer.
    #[error("the exit check address must start with https://")]
    NotHttps,
    #[error("the exit check address must not contain a login")]
    HasLogin,
    #[error("the exit check address has no valid host")]
    BadHost,
    #[error("the port of the exit check address must be a number from 1 to 65535")]
    BadPort,
    #[error("the exit check address must not contain #")]
    HasFragment,
    #[error("the exit check address may hold only ASCII characters and no spaces")]
    BadPath,
}

impl CheckUrl {
    pub fn parse(text: &str) -> Result<Self, CheckUrlError> {
        let rest = text
            .strip_prefix("https://")
            .ok_or(CheckUrlError::NotHttps)?;
        if rest.contains('#') {
            return Err(CheckUrlError::HasFragment);
        }
        let (authority, path) = rest.split_at(rest.find(['/', '?']).unwrap_or(rest.len()));
        if authority.contains('@') {
            return Err(CheckUrlError::HasLogin);
        }
        // The same rules as for the host and port of a proxy.
        let (host, port) = split_host(authority).map_err(|_| CheckUrlError::BadHost)?;
        let port = match port {
            Some(port) => parse_port(port).map_err(|_| CheckUrlError::BadPort)?,
            None => HTTPS_PORT,
        };
        if !path.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(CheckUrlError::BadPath);
        }
        let path_and_query = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("/{path}")
        };
        Ok(Self {
            text: text.to_owned(),
            host,
            port,
            path_and_query,
        })
    }

    /// The address as it was written.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// In lower case. An IPv6 address has no brackets.
    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// What an HTTP request asks for. Always starts with `/`.
    pub fn path_and_query(&self) -> &str {
        &self.path_and_query
    }

    /// `host:port`, with brackets around an IPv6 address.
    pub fn authority(&self) -> String {
        format_endpoint(&self.host, self.port)
    }
}
