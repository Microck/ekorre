//! Finds out what a proxy can do.

use std::{
    net::{Ipv4Addr, SocketAddr},
    str::FromStr,
    time::{Duration, SystemTime},
};

use ekorre_core::{
    Check, CheckUrl, CountryCode, CountryVerdict, ExitObservation, GeoDb, PortCheck, ProbeReport,
    SourceId, UpstreamFailure, UpstreamProxy,
};
use hickory_proto::{
    op::{Message, Query},
    rr::{Name, RecordType},
};
use tokio::{task::JoinSet, time::timeout};

use crate::{
    connector::{ConnectError, Connector, Scope, Target},
    socks5,
};

/// Web, SSH and mail. Many providers sell web access only.
const PORTS: [u16; 5] = [80, 443, 22, 587, 993];
/// A provider refuses a port at once. An open port on a host that ignores it takes much longer.
const PORT_LIMIT: Duration = Duration::from_secs(5);
const UDP_LIMIT: Duration = Duration::from_secs(5);
/// Tells a proxy that cannot resolve names from one that cannot connect at all.
const ADDRESS_TARGET: SocketAddr =
    SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 443);
/// Answers DNS over UDP, which shows that datagrams make the round trip.
const UDP_TARGET: SocketAddr = SocketAddr::new(std::net::IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9)), 53);

/// What to put in the report, and what to compare the exit with.
#[derive(Clone, Copy)]
pub struct ProbeRequest<'a> {
    pub source: SourceId,
    /// The country asked of an account. `None` for a static proxy.
    pub asked: Option<CountryCode>,
    /// The country that the user expects. An account's is the one asked for.
    pub expected: Option<CountryCode>,
    pub exit_check: &'a CheckUrl,
    pub countries: Option<&'a GeoDb>,
}

impl Connector {
    /// Tries TCP, names, UDP and common ports through `via`, and looks at the exit address. The
    /// daemon must have resolved and admitted `via`.
    pub async fn probe(&self, via: &UpstreamProxy, request: ProbeRequest<'_>) -> ProbeReport {
        let mut report = ProbeReport {
            source: request.source,
            country: request.asked,
            tcp: Check::NotTested,
            remote_dns: Check::NotTested,
            udp: Check::NotTested,
            ports: Vec::new(),
            exit: None,
            checked_at: SystemTime::now().into(),
        };
        let service = Target::service(request.exit_check);
        match self.connect(via, &service).await {
            Ok(_) => {
                report.tcp = Check::Works;
                // An address in the setting proves nothing about names.
                if matches!(service, Target::Domain(..)) {
                    report.remote_dns = Check::Works;
                }
            }
            Err(ConnectError {
                failure,
                scope: Scope::Proxy,
            }) => {
                report.tcp = Check::Failed { failure };
                return report;
            }
            Err(ConnectError {
                failure,
                scope: Scope::Target,
            }) => {
                report.tcp = outcome(self.connect(via, &Target::Ip(ADDRESS_TARGET)).await);
                if matches!(service, Target::Domain(..)) {
                    report.remote_dns = Check::Failed { failure };
                }
                if !matches!(report.tcp, Check::Works) {
                    return report;
                }
            }
        }
        let (udp, ports, exit) = tokio::join!(
            self.probe_udp(via),
            self.probe_ports(via, &service),
            self.observe_exit(via, request.exit_check, request.expected, request.countries),
        );
        report.udp = udp;
        report.ports = ports;
        // A failure here would repeat what `tcp` already says.
        report.exit = exit.ok().flatten();
        report
    }

    /// The exit address with its country from the local database.
    pub async fn observe_exit(
        &self,
        via: &UpstreamProxy,
        url: &CheckUrl,
        expected: Option<CountryCode>,
        countries: Option<&GeoDb>,
    ) -> Result<Option<ExitObservation>, UpstreamFailure> {
        let ip = self.check_exit(via, url).await?;
        Ok(ip.map(|ip| {
            let country = countries.and_then(|countries| countries.country(ip));
            ExitObservation {
                ip,
                country,
                verdict: CountryVerdict::new(expected, country),
                observed_at: SystemTime::now().into(),
            }
        }))
    }

    async fn probe_udp(&self, via: &UpstreamProxy) -> Check {
        let mut relay = match self.associate_udp(via).await {
            Ok(relay) => relay,
            Err(error) => {
                return Check::Failed {
                    failure: error.failure,
                };
            }
        };
        let mut query = Message::query();
        query.metadata.recursion_desired = true;
        let root = Name::from_str(".").expect("the root is a name");
        query.add_query(Query::query(root, RecordType::NS));
        let query = query.to_vec().expect("a fixed query always encodes");
        let exchange = async {
            relay
                .send_frame(&socks5::udp_frame(&Target::Ip(UDP_TARGET), &query))
                .await?;
            relay.receive_frame(&mut [0; 4096]).await
        };
        match timeout(UDP_LIMIT, exchange).await {
            Ok(Ok(_)) => Check::Works,
            Ok(Err(error)) => {
                let capped = error
                    .get_ref()
                    .and_then(|inner| inner.downcast_ref::<UpstreamFailure>())
                    == Some(&UpstreamFailure::DataCapReached)
                    || self.meter().is_capped();
                Check::Failed {
                    failure: if capped {
                        UpstreamFailure::DataCapReached
                    } else {
                        UpstreamFailure::UdpUnsupported
                    },
                }
            }
            Err(_) => Check::Failed {
                failure: UpstreamFailure::Timeout,
            },
        }
    }

    async fn probe_ports(&self, via: &UpstreamProxy, service: &Target) -> Vec<PortCheck> {
        let mut checks = JoinSet::new();
        for port in PORTS {
            let (connector, via) = (self.clone(), via.clone());
            let target = service.with_port(port);
            checks.spawn(async move {
                let check = match timeout(PORT_LIMIT, connector.connect(&via, &target)).await {
                    Ok(Ok(_)) => Check::Works,
                    Ok(Err(error)) if is_refusal(&error.failure) => Check::Failed {
                        failure: error.failure,
                    },
                    // The provider let the port through, or never said. The host is what failed.
                    _ => Check::NotTested,
                };
                PortCheck { port, check }
            });
        }
        let mut ports = checks.join_all().await;
        ports.sort_by_key(|check| check.port);
        ports
    }
}

fn is_refusal(failure: &UpstreamFailure) -> bool {
    matches!(
        failure,
        UpstreamFailure::PortRefused { .. } | UpstreamFailure::TargetRefused
    )
}

fn outcome<T>(result: Result<T, ConnectError>) -> Check {
    match result {
        Ok(_) => Check::Works,
        Err(error) => Check::Failed {
            failure: error.failure,
        },
    }
}
