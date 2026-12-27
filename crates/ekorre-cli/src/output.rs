//! Text for people. Scripts use `--json`, so these forms may change.

use ekorre_core::{
    Check, ConnectStage, CountryCode, CountryEntry, CountryVerdict, ExitObservation, ImportOutcome,
    ImportRow, Mode, ProbeReport, Protection, ProviderTemplate, Settings, SourceView, TunnelState,
    UnixMillis, Usage, format_bytes, format_endpoint, ipc::Status,
};

/// Left-aligned columns with two spaces between them, and no spaces at the end of a line.
pub fn table(headers: &[&str], rows: &[Vec<String>]) -> String {
    let headers: Vec<String> = headers.iter().map(ToString::to_string).collect();
    let lines: Vec<&Vec<String>> = std::iter::once(&headers).chain(rows).collect();
    let width = |column: usize| {
        lines
            .iter()
            .map(|line| line[column].chars().count())
            .max()
            .unwrap_or(0)
    };
    let widths: Vec<usize> = (0..headers.len()).map(width).collect();
    let mut text = String::new();
    for line in lines {
        let cells: Vec<String> = line
            .iter()
            .zip(&widths)
            .map(|(cell, width)| format!("{cell:<width$}"))
            .collect();
        text.push_str(cells.join("  ").trim_end());
        text.push('\n');
    }
    text
}

/// `label  value` lines. An empty label continues the line above it.
fn fields(rows: &[(&str, String)]) -> String {
    let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
    rows.iter()
        .map(|(label, value)| format!("{label:<width$}  {value}\n"))
        .collect()
}

pub fn headline(state: &TunnelState) -> String {
    match state {
        TunnelState::Disconnected { blocking: true, .. } => {
            "Disconnected. Traffic is blocked".to_owned()
        }
        TunnelState::Disconnected {
            resume: Some(resume),
            ..
        } => format!(
            "Wi-Fi sign-in active. Reconnecting to {} afterward",
            resume.country.name()
        ),
        TunnelState::Disconnected { .. } => "Disconnected".to_owned(),
        TunnelState::Connecting {
            country,
            mode,
            stage,
        } => {
            let stage = match (stage, mode) {
                (ConnectStage::Blocking, Mode::Tunnel) => "blocking other traffic",
                // This mode has no firewall and no tunnel, so it must not claim either.
                (ConnectStage::Blocking, Mode::SystemProxy) => "getting ready",
                (ConnectStage::ResolvingGateway, _) => "looking up the proxy",
                (ConnectStage::StartingTunnel, Mode::Tunnel) => "starting the tunnel",
                (ConnectStage::StartingTunnel, Mode::SystemProxy) => "setting the system proxy",
                (ConnectStage::CheckingExit, _) => "checking the exit",
            };
            format!("Connecting to {}: {stage}", country.name())
        }
        TunnelState::Connected { country, .. } => match state.disputed_country() {
            Some(seen) => format!(
                "Connected, but websites see {}, not {}",
                seen.name(),
                country.name()
            ),
            None => format!("Connected to {}", country.name()),
        },
        TunnelState::Disconnecting => "Disconnecting".to_owned(),
        TunnelState::Blocked {
            country,
            mode,
            reason,
            ..
        } => match mode {
            Mode::Tunnel => format!("Traffic blocked. {} failed: {reason}", country.name()),
            // This mode has no firewall, so only apps that follow the proxy are held.
            Mode::SystemProxy => format!("{} failed: {reason}", country.name()),
        },
        TunnelState::Error { reason } => format!("Ekorre needs attention: {reason}"),
    }
}

pub fn status(status: &Status, now: UnixMillis) -> String {
    let protection = match status.protection {
        Protection::FullDevice => "all traffic on this device uses the proxy",
        Protection::ProxyAwareAppsOnly => "only apps that follow the system proxy are covered",
        Protection::Blocking => "nothing leaves this device",
        Protection::None => "none",
    };
    let mut rows = vec![("Protection", protection.to_owned())];
    match &status.state {
        TunnelState::Connected { exit, since, .. } => {
            rows.push((
                "Exit",
                exit.as_ref().map_or("not checked".into(), exit_text),
            ));
            rows.push(("Connected", format!("for {}", duration(since.0, now.0))));
        }
        TunnelState::Blocked {
            retry_at: Some(at), ..
        } => rows.push(("Next try", format!("in {}", duration(now.0, at.0)))),
        TunnelState::Disconnected {
            resume: Some(resume),
            ..
        } => rows.push(("Time left", duration(now.0, resume.at.0))),
        _ => {}
    }
    format!("{}\n{}", headline(&status.state), fields(&rows))
}

fn exit_text(exit: &ExitObservation) -> String {
    let place = match (exit.country, exit.verdict) {
        (Some(country), CountryVerdict::Disputed) => {
            format!("GeoIP maps it to {}", country.name())
        }
        (Some(country), _) => country.name().to_owned(),
        (None, _) => "country unknown".to_owned(),
    };
    format!("{}, {place}", exit.ip)
}

/// Rounded down to one unit, which is enough to read at a glance.
fn duration(from: u64, to: u64) -> String {
    let seconds = to.saturating_sub(from) / 1000;
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        3600..86400 => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
        _ => format!("{} d {} h", seconds / 86400, seconds % 86400 / 3600),
    }
}

pub fn countries(entries: &[CountryEntry]) -> String {
    if entries.is_empty() {
        return "No proxies yet. Add some with ekorre import.\n".to_owned();
    }
    let rows: Vec<Vec<String>> = entries
        .iter()
        .filter(|entry| !entry.on_request)
        .map(|entry| {
            let (code, name) = match entry.country {
                Some(country) => (country.to_string(), country.name()),
                None => ("-".to_owned(), "Unknown (run ekorre probe)"),
            };
            let note = if entry.disputed {
                "exit IP mapped to another country"
            } else {
                ""
            };
            vec![code, name.into(), entry.sources.to_string(), note.into()]
        })
        .collect();
    let mut text = if rows.is_empty() {
        String::new()
    } else {
        table(&["CODE", "COUNTRY", "PROXIES", ""], &rows)
    };
    // More than 200 rows would bury the ones that the user set up.
    if let Some(entry) = entries.iter().find(|entry| entry.on_request) {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!(
            "Every other country works too. Ekorre asks the provider for it (proxies: {}).\n",
            entry.sources
        ));
    }
    text
}

pub fn sources(sources: &[SourceView]) -> String {
    if sources.is_empty() {
        return "No proxies yet. Add some with ekorre import.\n".to_owned();
    }
    let rows: Vec<Vec<String>> = sources
        .iter()
        .map(|source| {
            vec![
                source.id.short(),
                source.label.clone(),
                source.scheme.to_string(),
                source.username.clone().unwrap_or_else(|| "-".to_owned()),
                if source.asks_for_country() {
                    "any".to_owned()
                } else {
                    codes(&source.countries)
                },
            ]
        })
        .collect();
    table(&["ID", "PROXY", "PROTOCOL", "USERNAME", "COUNTRIES"], &rows)
}

fn codes(countries: &[CountryCode]) -> String {
    if countries.is_empty() {
        return "unknown".to_owned();
    }
    let codes: Vec<&str> = countries.iter().map(CountryCode::as_str).collect();
    codes.join(", ")
}

pub fn templates(templates: &[ProviderTemplate]) -> String {
    let rows: Vec<Vec<String>> = templates
        .iter()
        .map(|template| {
            let schemes: Vec<&str> = template.schemes.iter().map(|s| s.as_str()).collect();
            vec![
                template.id.clone(),
                template.name.clone(),
                schemes.join(", "),
                template.docs_url.clone().unwrap_or_default(),
            ]
        })
        .collect();
    table(&["ID", "PROVIDER", "PROTOCOLS", "DOCUMENTATION"], &rows)
}

pub fn import_rows(rows: &[ImportRow]) -> String {
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| {
            let (reading, note) = match &row.outcome {
                ImportOutcome::Parsed {
                    scheme,
                    host,
                    port,
                    username,
                    has_password,
                } => {
                    let login = match (username, has_password) {
                        (None, _) => "no login".to_owned(),
                        (Some(name), true) => format!("login {name}, with password"),
                        (Some(name), false) => format!("login {name}, no password"),
                    };
                    (
                        format!("{scheme}://{}", format_endpoint(host, *port)),
                        login,
                    )
                }
                ImportOutcome::Ambiguous { readings } => (
                    "skipped".to_owned(),
                    format!(
                        "this could be {}. Write it as scheme://user:password@host:port",
                        readings.join(" or ")
                    ),
                ),
                ImportOutcome::Invalid { reason } => ("skipped".to_owned(), reason.to_string()),
            };
            vec![row.line.to_string(), reading, note]
        })
        .collect();
    table(&["LINE", "PROXY", ""], &rows)
}

pub fn probe(label: &str, report: &ProbeReport) -> String {
    let mut rows = vec![
        ("  TCP", check(&report.tcp)),
        ("  Remote DNS", check(&report.remote_dns)),
        ("  UDP", check(&report.udp)),
    ];
    let ports: Vec<(String, String)> = report
        .ports
        .iter()
        .map(|port| (format!("  Port {}", port.port), check(&port.check)))
        .collect();
    rows.extend(
        ports
            .iter()
            .map(|(name, text)| (name.as_str(), text.clone())),
    );
    let exit = report.exit.as_ref();
    rows.push(("  Exit", exit.map_or("not checked".into(), exit_text)));
    format!("{label} ({})\n{}", report.source.short(), fields(&rows))
}

fn check(check: &Check) -> String {
    match check {
        Check::Works => "works".to_owned(),
        Check::Failed { failure } => format!("failed: {failure}"),
        Check::NotTested => "not tested".to_owned(),
    }
}

pub fn usage(usage: &Usage) -> String {
    let row = |name: &str, bytes: ekorre_core::ByteCount| {
        vec![
            name.to_owned(),
            format_bytes(bytes.up),
            format_bytes(bytes.down),
            format_bytes(bytes.billing_estimate()),
        ]
    };
    let mut text = table(
        &["", "SENT", "RECEIVED", "TOTAL"],
        &[
            row("This session", usage.session),
            row("This month (UTC)", usage.month),
        ],
    );
    if let Some(cap) = usage.monthly_cap_bytes {
        let state = if usage.cap_reached() {
            "reached (proxy stopped; internet blocked in tunnel mode)".to_owned()
        } else {
            let left = cap - usage.month.billing_estimate();
            format!("{} left", format_bytes(left))
        };
        text.push_str(&format!("\nMonthly cap {}: {state}\n", format_bytes(cap)));
    }
    text.push_str("\nEstimates only. Your provider's meter decides billing.\n");
    text
}

pub fn mode(mode: Mode) -> &'static str {
    match mode {
        Mode::Tunnel => "tunnel",
        Mode::SystemProxy => "system-proxy",
    }
}

pub fn settings(settings: &Settings) -> String {
    let switch = |on: bool| if on { "on" } else { "off" }.to_owned();
    fields(&[
        ("mode", mode(settings.mode).to_owned()),
        ("lan", switch(settings.allow_lan)),
        (
            "block-when-disconnected",
            switch(settings.block_when_disconnected),
        ),
        ("failover", switch(settings.failover)),
        (
            "cap",
            settings
                .monthly_cap_bytes
                .map_or("off".into(), format_bytes),
        ),
        (
            "auto-connect",
            settings
                .auto_connect
                .map_or("off".into(), |country| country.to_string()),
        ),
        ("exit-check-url", settings.exit_check_url.clone()),
    ])
}

#[cfg(test)]
mod tests {
    use ekorre_core::{BlockReason, ByteCount, SourceId, UpstreamFailure};

    use super::*;

    fn code(text: &str) -> CountryCode {
        text.parse().unwrap()
    }

    #[test]
    fn columns_line_up_with_names_outside_ascii() {
        let entry = |country, sources, disputed| CountryEntry {
            country,
            sources,
            disputed,
            on_request: false,
        };
        let text = countries(&[
            entry(Some(code("AX")), 1, false),
            entry(Some(code("SE")), 12, true),
            entry(None, 3, false),
        ]);
        assert_eq!(
            text,
            "\
CODE  COUNTRY                     PROXIES
AX    Åland Islands               1
SE    Sweden                      12       exit IP mapped to another country
-     Unknown (run ekorre probe)  3
"
        );
        let asked = CountryEntry {
            on_request: true,
            ..entry(Some(code("DE")), 2, false)
        };
        let text = countries(&[asked.clone(), entry(Some(code("IL")), 2, false)]);
        assert!(!text.contains("Germany"), "{text}");
        assert!(
            text.ends_with("Ekorre asks the provider for it (proxies: 2).\n"),
            "{text}"
        );
        // When every entry is on_request, omit the empty table header.
        let only_on_request = countries(&[asked]);
        assert!(!only_on_request.contains("CODE"), "{only_on_request}");
        assert_eq!(
            only_on_request,
            "Every other country works too. Ekorre asks the provider for it (proxies: 2).\n"
        );
    }

    #[test]
    fn a_connected_status_says_what_is_covered_and_where_it_exits() {
        let connected = |mode, exit| {
            Status::new(TunnelState::Connected {
                country: code("SE"),
                mode,
                source: SourceId::random(),
                exit,
                since: UnixMillis(0),
            })
        };
        let exit = ExitObservation {
            ip: [198, 51, 100, 24].into(),
            country: Some(code("DE")),
            verdict: CountryVerdict::Disputed,
            observed_at: UnixMillis(0),
        };
        assert_eq!(
            status(&connected(Mode::Tunnel, Some(exit)), UnixMillis(3_900_000)),
            "\
Connected, but websites see Germany, not Sweden
Protection  all traffic on this device uses the proxy
Exit        198.51.100.24, GeoIP maps it to Germany
Connected   for 1 h 5 min
"
        );
        let text = status(&connected(Mode::SystemProxy, None), UnixMillis(0));
        assert!(text.contains("only apps that follow the system proxy"));
        assert!(text.contains("not checked"));
    }

    /// System-proxy mode has no firewall and no tunnel, so no step may claim either.
    #[test]
    fn connecting_names_only_steps_that_the_mode_has() {
        let steps = |mode| {
            [
                ConnectStage::Blocking,
                ConnectStage::ResolvingGateway,
                ConnectStage::StartingTunnel,
                ConnectStage::CheckingExit,
            ]
            .map(|stage| {
                headline(&TunnelState::Connecting {
                    country: code("SE"),
                    mode,
                    stage,
                })
            })
            .join("\n")
        };
        assert!(steps(Mode::Tunnel).contains("blocking other traffic"));
        let proxy = steps(Mode::SystemProxy);
        for claim in ["blocking", "tunnel", "protected"] {
            assert!(!proxy.contains(claim), "{proxy}");
        }
    }

    /// System-proxy mode has no firewall, so the text must not claim a block.
    #[test]
    fn blocked_is_claimed_only_in_tunnel_mode() {
        let blocked = |mode| {
            status(
                &Status::new(TunnelState::Blocked {
                    country: code("SE"),
                    mode,
                    reason: BlockReason::UpstreamFailed {
                        failure: UpstreamFailure::AuthRejected,
                    },
                    retry_at: Some(UnixMillis(15_000)),
                }),
                UnixMillis(0),
            )
        };
        assert_eq!(
            blocked(Mode::Tunnel),
            "\
Traffic blocked. Sweden failed: the proxy rejected the username or password
Protection  nothing leaves this device
Next try    in 15 s
"
        );
        assert_eq!(
            blocked(Mode::SystemProxy),
            "\
Sweden failed: the proxy rejected the username or password
Protection  none
Next try    in 15 s
"
        );
    }

    #[test]
    fn usage_shows_what_is_left_of_the_cap() {
        let mut totals = Usage {
            session: ByteCount { up: 1200, down: 0 },
            month: ByteCount {
                up: 5_000_000,
                down: 910_000_000,
            },
            monthly_cap_bytes: Some(1_000_000_000),
        };
        let text = usage(&totals);
        assert!(
            text.contains("This month (UTC)  5.0 MB  910.0 MB  915.0 MB"),
            "{text}"
        );
        assert!(text.contains("Monthly cap 1.0 GB: 85.0 MB left"), "{text}");
        totals.monthly_cap_bytes = Some(1);
        assert!(usage(&totals).contains("internet blocked in tunnel mode"));
    }
}
