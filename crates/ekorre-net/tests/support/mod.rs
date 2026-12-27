//! Real servers on loopback and a platform that records what it is asked to do.
//!
//! The tests of this crate include this module directly. The `testing` feature also puts it into
//! the library, where the tests of `ekorred` find it. The proxies parse HTTP and SOCKS with code of
//! their own, so a mistake in the crate cannot hide behind the same mistake here.
//!
//! `test-ca.crt` signed `test-server.crt`, which is valid for `localhost`, `exit.test`,
//! `proxy.test`, `github.com` and 127.0.0.1. Its key, `test-server-key.txt`, is a public fixture. Making one for
//! each run would need an `openssl` program, which Windows and minimal systems lack.
//! `test-countries.mmdb` puts 192.0.2.0/24 and 2001:db8::/32 in Sweden and 198.51.100.0/24 in
//! Germany.

#![allow(
    dead_code,
    unused_imports,
    reason = "each test crate uses its own part"
)]

mod platform;
mod proxy;
mod services;

use std::{path::PathBuf, sync::Arc};

pub use platform::{Call, TestPlatform};
pub use proxy::{ProxyKind, TestProxy};
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    crypto::CryptoProvider,
    pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
};
pub use services::{
    dns_server, echo_server, echo_server_at, exit_service, release_service, release_with_files,
    udp_responder, udp_responder_at,
};

#[allow(deprecated, reason = "ring is the only provider in this workspace")]
fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Trusts the test authority only, with the checks that real certificates get.
pub fn client_tls() -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    let authority = CertificateDer::from_pem_slice(include_bytes!("test-ca.crt")).unwrap();
    roots.add(authority).unwrap();
    Arc::new(
        ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

fn server_tls() -> Arc<ServerConfig> {
    let certificate = CertificateDer::from_pem_slice(include_bytes!("test-server.crt")).unwrap();
    let key = PrivateKeyDer::from_pem_slice(include_bytes!("test-server-key.txt")).unwrap();
    Arc::new(
        ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .unwrap(),
    )
}

/// Files beside this one, such as `test-ca.crt`.
pub fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support")
        .join(name)
}
