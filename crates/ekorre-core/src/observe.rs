//! What Ekorre learned by using a proxy.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::{
    country::CountryCode,
    value::{SourceId, UnixMillis},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ExitObservation {
    pub ip: IpAddr,
    /// From the local database. `None` when the address is not listed.
    pub country: Option<CountryCode>,
    pub verdict: CountryVerdict,
    pub observed_at: UnixMillis,
}

/// `Disputed` informs the user. It never removes a proxy or triggers failover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CountryVerdict {
    Match,
    Disputed,
    Unknown,
}

impl CountryVerdict {
    /// `Unknown` when either side is missing, because there is nothing to compare.
    pub fn new(expected: Option<CountryCode>, observed: Option<CountryCode>) -> Self {
        match (expected, observed) {
            (Some(expected), Some(observed)) if expected == observed => Self::Match,
            (Some(_), Some(_)) => Self::Disputed,
            _ => Self::Unknown,
        }
    }
}

/// Reads the reply of the exit check: the `ip=` line, or the whole body when it is a bare address.
/// Any country in the reply is ignored.
pub fn parse_exit_ip(body: &str) -> Option<IpAddr> {
    let address = body
        .lines()
        .find_map(|line| line.strip_prefix("ip="))
        .unwrap_or(body);
    address.trim().parse().ok()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UpstreamFailure {
    #[error("the provider refuses port {port}")]
    PortRefused { port: u16 },
    #[error("the provider refuses this destination")]
    TargetRefused,
    #[error("the proxy rejected the username or password")]
    AuthRejected,
    #[error("the proxy's name could not be resolved")]
    GatewayUnresolved,
    #[error("the proxy cannot be reached")]
    Unreachable,
    #[error("the proxy's TLS certificate or handshake failed")]
    TlsFailed,
    #[error("the proxy did not answer in time")]
    Timeout,
    #[error("the proxy does not carry UDP")]
    UdpUnsupported,
    #[error("the monthly data cap is reached")]
    DataCapReached,
    /// `detail` never contains a host, username or password.
    #[error("the proxy sent an unexpected reply: {detail}")]
    Protocol { detail: String },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProbeReport {
    pub source: SourceId,
    /// The country that Ekorre asked the provider for. `None` for a proxy with one exit.
    pub country: Option<CountryCode>,
    pub tcp: Check,
    pub remote_dns: Check,
    pub udp: Check,
    pub ports: Vec<PortCheck>,
    pub exit: Option<ExitObservation>,
    pub checked_at: UnixMillis,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Check {
    Works,
    Failed { failure: UpstreamFailure },
    NotTested,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortCheck {
    pub port: u16,
    pub check: Check,
}
