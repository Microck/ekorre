//! What the window says about proxies, ports, checks and data. `banner.rs` has the words about
//! protection.

use ekorre_core::{
    Check, CountryVerdict, ExitObservation, ProbeReport, UnixMillis, UpstreamFailure, Usage,
    format_bytes, sentence,
};

pub fn ago(then: UnixMillis, now: UnixMillis) -> String {
    match now.0.saturating_sub(then.0) / 60_000 {
        0 => "just now".to_owned(),
        minutes @ 1..=59 => format!("{minutes} min ago"),
        minutes @ 60..=1439 => format!("{} h ago", minutes / 60),
        minutes @ 1440..=2879 => format!("{} day ago", minutes / 1440),
        minutes => format!("{} days ago", minutes / 1440),
    }
}

/// "80", "80 and 443", "25, 465 and 587".
fn join(ports: &[u16]) -> String {
    match ports {
        [] => String::new(),
        [only] => only.to_string(),
        [first @ .., last] => {
            let first: Vec<String> = first.iter().map(u16::to_string).collect();
            format!("{} and {last}", first.join(", "))
        }
    }
}

fn port_word(ports: &[u16]) -> &'static str {
    if ports.len() == 1 { "port" } else { "ports" }
}

/// For ports that the provider refused. `None` when there are none.
pub fn refused_ports(ports: &[u16]) -> Option<String> {
    // SMTP, submission, IMAP and POP3, with and without TLS.
    const MAIL: [u16; 7] = [25, 110, 143, 465, 587, 993, 995];
    if ports.is_empty() {
        return None;
    }
    let effect = if ports.iter().all(|port| MAIL.contains(port)) {
        "Mail apps will not work while connected."
    } else {
        "Apps that need it will not work while connected."
    };
    Some(format!(
        "Provider blocks {} {}. {}",
        port_word(ports),
        join(ports),
        if ports.len() == 1 {
            effect.to_owned()
        } else {
            effect.replace("need it", "need them")
        }
    ))
}

/// Where traffic comes out, as far as the exit check knows. It follows an address and a comma.
pub fn exit_country(exit: &ExitObservation) -> String {
    match (exit.verdict, exit.country) {
        (CountryVerdict::Match, Some(country)) => country.name().to_owned(),
        (CountryVerdict::Disputed, Some(country)) => {
            format!("mapped to {}", country.name())
        }
        (_, Some(country)) => format!("{} (detected)", country.name()),
        (_, None) => "country unknown".to_owned(),
    }
}

/// `None` below 80%, and at the cap itself, where the blocked state says it.
pub fn cap_warning(usage: &Usage) -> Option<String> {
    let cap = usage.monthly_cap_bytes.filter(|cap| *cap > 0)?;
    if usage.cap_reached() {
        return None;
    }
    let used = usage.month.billing_estimate();
    // Exact integer math, rounded down so it never warns below 80% or says 100% while traffic
    // still flows.
    let percent = u128::from(used) * 100 / u128::from(cap);
    if percent < 80 {
        return None;
    }
    Some(format!("{}% of monthly data cap used.", percent.min(99)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Good,
    Bad,
    Untested,
}

/// "TCP", "DNS", "UDP unsupported". One that works needs only its name.
pub fn capabilities(report: &ProbeReport) -> [(String, Outcome); 3] {
    let describe = |name: &str, check: &Check| match check {
        Check::Works => (name.to_owned(), Outcome::Good),
        Check::Failed {
            failure: UpstreamFailure::UdpUnsupported,
        } => (format!("{name} unsupported"), Outcome::Bad),
        Check::Failed { .. } => (format!("{name} fails"), Outcome::Bad),
        Check::NotTested => (format!("{name} not tested"), Outcome::Untested),
    };
    [
        describe("TCP", &report.tcp),
        describe("DNS", &report.remote_dns),
        describe("UDP", &report.udp),
    ]
}

/// The first failure worth telling, for a proxy that a check found broken.
pub fn probe_failure(report: &ProbeReport) -> Option<String> {
    match &report.tcp {
        Check::Failed { failure } => Some(sentence(&failure.to_string())),
        Check::Works | Check::NotTested => None,
    }
}

/// The ports that a check found closed.
pub fn closed_ports(report: &ProbeReport) -> Vec<u16> {
    report
        .ports
        .iter()
        .filter(|port| matches!(port.check, Check::Failed { .. }))
        .map(|port| port.port)
        .collect()
}

/// This month's total beside its cap, and how much of the cap is used.
pub fn month_usage(usage: &Usage) -> (String, Option<f32>) {
    let used = usage.month.billing_estimate();
    match usage.monthly_cap_bytes {
        Some(cap) => (
            format!("{} of {}", format_bytes(used), format_bytes(cap)),
            Some((used as f64 / cap.max(1) as f64).clamp(0.0, 1.0) as f32),
        ),
        None => (format_bytes(used), None),
    }
}

/// Reads "1.5" or "1,5" as thousandths. Whole numbers avoid the rounding of floats.
pub fn parse_thousandths(text: &str) -> Option<u64> {
    let text = text.trim().replace(',', ".");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let digits = |part: &str| part.chars().all(|c| c.is_ascii_digit());
    if whole.is_empty() || fraction.len() > 3 || !digits(whole) || !digits(fraction) {
        return None;
    }
    let fraction: u64 = format!("{fraction:0<3}").parse().ok()?;
    whole
        .parse::<u64>()
        .ok()?
        .checked_mul(1000)?
        .checked_add(fraction)
}

/// The opposite of [`parse_thousandths`], without the zeros at the end.
pub fn format_thousandths(value: u64) -> String {
    let text = format!("{}.{:03}", value / 1000, value % 1000);
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Parses a decimal number scaled by `10^exp` into exact whole bytes, accepting '.' or ','.
pub fn parse_decimal_bytes(text: &str, exp: u32) -> Option<u64> {
    let text = text.trim().replace(',', ".");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    if whole.is_empty() || fraction.len() > exp as usize || !digits(whole) || !digits(fraction) {
        return None;
    }
    let scale = 10_u128.pow(exp);
    let whole_bytes = whole.parse::<u128>().ok()?.checked_mul(scale)?;
    let frac_bytes = if fraction.is_empty() {
        0
    } else {
        fraction
            .parse::<u128>()
            .ok()?
            .checked_mul(10_u128.pow(exp - fraction.len() as u32))?
    };
    u64::try_from(whole_bytes.checked_add(frac_bytes)?).ok()
}

/// Formats exact whole bytes in decimal units of `10^exp`, without trailing zeros.
pub fn format_decimal_bytes(bytes: u64, exp: u32) -> String {
    let scale = 10_u64.pow(exp);
    let whole = bytes / scale;
    let rem = bytes % scale;
    if rem == 0 {
        return whole.to_string();
    }
    let width = exp as usize;
    let text = format!("{whole}.{rem:0width$}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The month's cost at a price in thousandths for each GB, with two decimals. The user knows the
/// currency, so none is shown.
pub fn cost(bytes: u64, price: u64) -> String {
    let hundredths = u128::from(bytes) * u128::from(price) / 10_000_000_000;
    format!("{}.{:02}", hundredths / 100, hundredths % 100)
}

#[cfg(test)]
mod tests {
    use ekorre_core::{ByteCount, PortCheck, SourceId};

    use super::*;

    const NOW: UnixMillis = UnixMillis(1_798_118_830_000);

    #[test]
    fn refused_ports_are_named_with_their_effect() {
        assert_eq!(refused_ports(&[]), None);
        assert_eq!(
            refused_ports(&[993]).unwrap(),
            "Provider blocks port 993. Mail apps will not work while connected."
        );
        assert_eq!(
            refused_ports(&[22]).unwrap(),
            "Provider blocks port 22. Apps that need it will not work while connected."
        );
        assert_eq!(
            refused_ports(&[22, 25, 993]).unwrap(),
            "Provider blocks ports 22, 25 and 993. Apps that need them will not work while \
             connected."
        );
    }

    #[test]
    fn a_check_reads_as_words() {
        let report = ProbeReport {
            source: SourceId::random(),
            country: None,
            tcp: Check::Works,
            remote_dns: Check::NotTested,
            udp: Check::Failed {
                failure: UpstreamFailure::UdpUnsupported,
            },
            ports: vec![
                PortCheck {
                    port: 443,
                    check: Check::Works,
                },
                PortCheck {
                    port: 993,
                    check: Check::Failed {
                        failure: UpstreamFailure::PortRefused { port: 993 },
                    },
                },
            ],
            exit: None,
            checked_at: NOW,
        };
        assert_eq!(
            capabilities(&report),
            [
                ("TCP".to_owned(), Outcome::Good),
                ("DNS not tested".to_owned(), Outcome::Untested),
                ("UDP unsupported".to_owned(), Outcome::Bad),
            ]
        );
        assert_eq!(closed_ports(&report), [993]);
        assert_eq!(probe_failure(&report), None);
    }

    #[test]
    fn usage_shows_the_cap_only_when_there_is_one() {
        let mut usage = Usage {
            session: ByteCount::default(),
            month: ByteCount {
                up: 200_000_000,
                down: 1_000_000_000,
            },
            monthly_cap_bytes: Some(5_000_000_000),
        };
        let (text, part) = month_usage(&usage);
        assert_eq!(text, "1.2 GB of 5.0 GB");
        assert!((part.unwrap() - 0.24).abs() < 1e-6);
        usage.monthly_cap_bytes = None;
        assert_eq!(month_usage(&usage), ("1.2 GB".to_owned(), None));
    }

    #[test]
    fn the_cap_warns_from_80_percent_until_it_blocks() {
        let warning = |used, cap| {
            cap_warning(&Usage {
                session: ByteCount::default(),
                month: ByteCount { up: 0, down: used },
                monthly_cap_bytes: cap,
            })
        };
        assert_eq!(warning(799, Some(1000)), None);
        assert_eq!(warning(7_999_999_999, Some(10_000_000_000)), None);
        assert_eq!(
            warning(8_000_000_000, Some(10_000_000_000)).unwrap(),
            "80% of monthly data cap used."
        );
        assert_eq!(
            warning(840, Some(1000)).unwrap(),
            "84% of monthly data cap used."
        );
        assert_eq!(
            warning(9_999_999_999, Some(10_000_000_000)).unwrap(),
            "99% of monthly data cap used."
        );
        assert!(warning(999, Some(1000)).unwrap().contains("99%"));
        assert_eq!(warning(1000, Some(1000)), None);
        assert_eq!(warning(1000, None), None);
    }

    #[test]
    fn decimal_bytes_round_trip_without_truncation() {
        assert_eq!(format_decimal_bytes(500, 6), "0.0005");
        assert_eq!(parse_decimal_bytes("0.0005", 6), Some(500));
        assert_eq!(format_decimal_bytes(1_000_500_000, 9), "1.0005");
        assert_eq!(parse_decimal_bytes("1.0005", 9), Some(1_000_500_000));
        assert_eq!(format_decimal_bytes(5_000_000_000, 9), "5");
        assert_eq!(parse_decimal_bytes("5", 9), Some(5_000_000_000));
        assert_eq!(parse_decimal_bytes("1,5", 9), Some(1_500_000_000));
        assert_eq!(parse_decimal_bytes("0.0000001", 6), None);
    }

    #[test]
    fn numbers_are_read_and_written_without_rounding() {
        assert_eq!(parse_thousandths("5"), Some(5000));
        assert_eq!(parse_thousandths(" 1.25 "), Some(1250));
        assert_eq!(parse_thousandths("0,5"), Some(500));
        for bad in [
            "",
            ".5",
            "-1",
            "1.2.3",
            "1.2345",
            "5 GB",
            "99999999999999999999",
        ] {
            assert_eq!(parse_thousandths(bad), None, "{bad}");
        }
        assert_eq!(format_thousandths(5000), "5");
        assert_eq!(format_thousandths(1250), "1.25");
        assert_eq!(cost(1_200_000_000, 3000), "3.60");
        assert_eq!(cost(0, 3000), "0.00");
    }

    #[test]
    fn times_read_naturally() {
        let past = |minutes: u64| UnixMillis(NOW.0 - minutes * 60_000);
        assert_eq!(ago(NOW, NOW), "just now");
        assert_eq!(ago(past(5), NOW), "5 min ago");
        assert_eq!(ago(past(125), NOW), "2 h ago");
        assert_eq!(ago(past(1500), NOW), "1 day ago");
        assert_eq!(ago(past(6000), NOW), "4 days ago");
    }
}
