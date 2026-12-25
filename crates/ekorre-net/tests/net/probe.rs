use ekorre_core::{Check, CheckUrl, CountryVerdict, GeoDb, PortCheck, SourceId, UpstreamFailure};
use ekorre_net::{ProbeRequest, Scope};

use super::{
    address, connector, ip, name, run_out_of_time,
    support::{ProxyKind, TestProxy, exit_service, fixture, udp_responder},
};

fn check(url: &str) -> CheckUrl {
    CheckUrl::parse(url).unwrap()
}

fn exit_check() -> CheckUrl {
    check("https://exit.test/cdn-cgi/trace")
}

fn failed(failure: UpstreamFailure) -> Check {
    Check::Failed { failure }
}

#[tokio::test]
async fn a_probe_reports_what_the_proxy_can_do() {
    let service = exit_service(address("127.0.0.1:0"), ip("192.0.2.24")).await;
    let proxy = TestProxy::start(ProxyKind::Socks5, Some(("alice", "s3cret"))).await;
    proxy
        .route("exit.test:443", service)
        .route("9.9.9.9:53", udp_responder().await)
        .refuse_port(587)
        .refuse_port(993);
    let countries = GeoDb::open(&fixture("test-countries.mmdb")).unwrap();
    let (source, url) = (SourceId::random(), exit_check());
    let request = ProbeRequest {
        source,
        asked: None,
        expected: Some("DE".parse().unwrap()),
        exit_check: &url,
        countries: Some(&countries),
    };
    let report = connector().probe(&proxy.upstream(), request).await;

    assert_eq!(report.source, source);
    assert_eq!(report.tcp, Check::Works);
    assert_eq!(report.remote_dns, Check::Works);
    assert_eq!(report.udp, Check::Works);
    let ports = [
        // Nothing answers there, which says nothing about the provider.
        (22, Check::NotTested),
        (80, Check::NotTested),
        (443, Check::Works),
        (587, failed(UpstreamFailure::PortRefused { port: 587 })),
        (993, failed(UpstreamFailure::PortRefused { port: 993 })),
    ];
    assert_eq!(
        report.ports,
        ports.map(|(port, check)| PortCheck { port, check })
    );
    let exit = report.exit.unwrap();
    assert_eq!(exit.ip, ip("192.0.2.24"));
    assert_eq!(exit.country, Some("SE".parse().unwrap()));
    assert_eq!(exit.verdict, CountryVerdict::Disputed);
}

#[tokio::test]
async fn a_probe_tells_a_missing_name_from_a_dead_proxy() {
    let url = exit_check();
    let request = ProbeRequest {
        source: SourceId::random(),
        asked: None,
        expected: None,
        exit_check: &url,
        countries: None,
    };
    // Reaches addresses and no names.
    let proxy = TestProxy::start(ProxyKind::Http, None).await;
    let service = exit_service(address("127.0.0.1:0"), ip("192.0.2.24")).await;
    proxy.route("1.1.1.1:443", service);
    let report = connector().probe(&proxy.upstream(), request).await;
    assert_eq!(report.tcp, Check::Works);
    assert_eq!(report.remote_dns, failed(UpstreamFailure::Unreachable));
    assert_eq!(report.udp, failed(UpstreamFailure::UdpUnsupported));
    assert_eq!(report.exit, None);

    proxy.reject_logins();
    let report = connector().probe(&proxy.upstream(), request).await;
    assert_eq!(report.tcp, failed(UpstreamFailure::AuthRejected));
    assert_eq!(report.remote_dns, Check::NotTested);
    assert_eq!(report.ports, []);
}

#[tokio::test]
async fn an_exit_check_separates_the_service_from_the_proxy() {
    let proxy = TestProxy::start(ProxyKind::Https, None).await;
    let connector = connector();
    let via = proxy.upstream();
    assert_eq!(connector.check_exit(&via, &exit_check()).await, Ok(None));

    let service = exit_service(address("127.0.0.1:0"), ip("2001:db8::24")).await;
    proxy
        .route("exit.test:443", service)
        .route("other.test:443", service);
    assert_eq!(
        connector.check_exit(&via, &exit_check()).await,
        Ok(Some(ip("2001:db8::24")))
    );
    // The certificate is for another name, so this could be the proxy itself.
    assert_eq!(
        connector
            .check_exit(&via, &check("https://other.test/"))
            .await,
        Ok(None)
    );

    proxy.reject_logins();
    assert_eq!(
        connector.check_exit(&via, &exit_check()).await,
        Err(UpstreamFailure::AuthRejected)
    );
}

/// The proxy works for everything else, so the user gets the connection with "Exit not checked".
#[tokio::test]
async fn a_proxy_that_cannot_reach_the_service_passes_unchecked() {
    let proxy = TestProxy::start(ProxyKind::Socks5, None).await;
    let connector = connector();
    let via = proxy.upstream();
    proxy.fail("exit.test:443");
    assert_eq!(connector.check_exit(&via, &exit_check()).await, Ok(None));

    proxy.ignore("slow.test:443");
    let slow = check("https://slow.test/");
    let (checked, ()) = tokio::join!(
        connector.check_exit(&via, &slow),
        run_out_of_time(|| proxy.requests().contains(&"slow.test:443".into())),
    );
    assert_eq!(checked, Ok(None));
}

/// An error would make the daemon leave this proxy, or block while it has no other, although every
/// site works.
#[tokio::test]
async fn an_unexpected_answer_about_the_service_does_not_condemn_the_proxy() {
    let service = exit_service(address("127.0.0.1:0"), ip("192.0.2.24")).await;
    for kind in [
        ProxyKind::Http,
        ProxyKind::Https,
        ProxyKind::Socks4,
        ProxyKind::Socks5,
    ] {
        let proxy = TestProxy::start(kind, None).await;
        proxy
            .stumble("exit.test:443")
            .refuse_port(8443)
            .route("other.exit.test:443", service);
        let (via, connector) = (proxy.upstream(), connector());

        // HTTP status 500, or its like in SOCKS.
        let error = connector.connect(&via, &name("exit.test", 443)).await;
        let error = error.err().unwrap();
        assert!(
            matches!(error.failure, UpstreamFailure::Protocol { .. }),
            "{kind:?}: {error:?}"
        );
        assert_eq!(error.scope, Scope::Target, "{kind:?}");
        let checked = connector.check_exit(&via, &exit_check()).await;
        assert_eq!(checked, Ok(None), "{kind:?}");
        // The provider refuses the port of the service.
        let refused = check("https://exit.test:8443/");
        let checked = connector.check_exit(&via, &refused).await;
        assert_eq!(checked, Ok(None), "{kind:?}");

        let other = connector.connect(&via, &name("other.exit.test", 443)).await;
        assert!(other.is_ok(), "{kind:?}");
    }
}
