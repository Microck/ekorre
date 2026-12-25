//! Leases: local ports that each lead through a proxy of their own, whatever the tunnel does.

use std::collections::HashMap;

use ekorre_core::{
    CountryCode, SessionToken, SourceId, UpstreamProxy,
    ipc::{IpcError, Lease},
    sentence,
};
use ekorre_net::{Access, Connector, LoopbackServer};
use tokio::sync::{mpsc, watch};
use uuid::Uuid;

use crate::{
    network::{Command, Way, open_way, random_login},
    store::internal,
};

/// Who asked for a lease, and the proxy that the daemon chose for it.
pub struct Choice {
    /// The lease ends with this connection.
    pub connection: Uuid,
    pub country: CountryCode,
    pub source: SourceId,
    /// Part of the login at an account. With it the same account gives the same `upstream` again.
    pub token: SessionToken,
    pub upstream: UpstreamProxy,
}

/// Dropping it closes its port, the connections through it and the way to its proxy.
pub struct OpenLease {
    pub choice: Choice,
    /// What the client gets.
    pub lease: Lease,
    // In the order in which they end. The connections need the way.
    _server: LoopbackServer,
    _route: watch::Sender<Option<UpstreamProxy>>,
    _way: Way,
}

impl OpenLease {
    pub async fn open(
        choice: Choice,
        connector: Connector,
        network: &mpsc::UnboundedSender<Command>,
    ) -> Result<Self, IpcError> {
        let way = open_way(&connector, network, &choice.upstream)
            .await
            .map_err(|failure| internal(&sentence(&failure.to_string())))?;
        let login = random_login().map_err(|error| internal(&error.to_string()))?;
        let (route, current) = watch::channel(Some(choice.upstream.clone()));
        let server = LoopbackServer::bind(Access::Login(login.clone()), current, connector)
            .await
            .map_err(|error| internal(&sentence(&error.kind().to_string())))?;
        Ok(Self {
            lease: Lease {
                id: Uuid::new_v4(),
                country: choice.country,
                host: server.addr().ip(),
                port: server.addr().port(),
                username: login.username,
                password: login.password,
            },
            choice,
            _server: server,
            _route: route,
            _way: way,
        })
    }
}

/// The leases that clients hold, by ID.
#[derive(Default)]
pub struct Leases(HashMap<Uuid, OpenLease>);

impl Leases {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn add(&mut self, lease: OpenLease) {
        self.0.insert(lease.lease.id, lease);
    }

    pub fn get(&self, id: Uuid) -> Option<&OpenLease> {
        self.0.get(&id)
    }

    /// Those that lead through this proxy.
    pub fn through(&self, upstream: &UpstreamProxy) -> impl Iterator<Item = &OpenLease> {
        let leases = self.0.values();
        leases.filter(move |lease| lease.choice.upstream == *upstream)
    }

    /// Ends every lease that `ends` picks, and returns their IDs.
    pub fn end(&mut self, ends: impl Fn(&OpenLease) -> bool) -> Vec<Uuid> {
        self.0
            .extract_if(|_, lease| ends(lease))
            .map(|(id, _)| id)
            .collect()
    }
}
