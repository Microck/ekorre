//! Byte totals, the monthly cap and the billing estimate.

use ekorre_core::{ByteCount, Month, MonthlyUsage, UnixMillis, Usage, UsageLedger, format_bytes};

/// 2026-12-24T13:27:10Z, 2026-12-31T23:59:59.999Z and the millisecond after it.
const DECEMBER: UnixMillis = UnixMillis(1_798_118_830_000);
const LAST_OF_DECEMBER: UnixMillis = UnixMillis(1_798_761_599_999);
const JANUARY: UnixMillis = UnixMillis(1_798_761_600_000);

fn bytes(up: u64, down: u64) -> ByteCount {
    ByteCount { up, down }
}

#[test]
fn a_session_starts_at_zero_and_the_month_goes_on() {
    let mut ledger = UsageLedger::new(DECEMBER);
    ledger.add(bytes(100, 1_000), DECEMBER);
    ledger.add(bytes(1, 2), DECEMBER);
    let expected = Usage {
        session: bytes(101, 1_002),
        month: bytes(101, 1_002),
        monthly_cap_bytes: Some(5_000),
    };
    assert_eq!(ledger.usage(Some(5_000)), expected);

    ledger.start_session();
    ledger.add(bytes(10, 20), DECEMBER);
    let usage = ledger.usage(None);
    assert_eq!(
        (usage.session, usage.month),
        (bytes(10, 20), bytes(111, 1_022))
    );
}

#[test]
fn the_month_follows_utc() {
    let mut ledger = UsageLedger::new(DECEMBER);
    ledger.add(bytes(1, 1), LAST_OF_DECEMBER);
    assert_eq!(
        ledger.monthly().month,
        Month {
            year: 2026,
            month: 12
        }
    );
    ledger.add(bytes(5, 5), JANUARY);
    let expected = MonthlyUsage {
        month: Month {
            year: 2027,
            month: 1,
        },
        bytes: bytes(5, 5),
    };
    assert_eq!(ledger.monthly(), &expected);
    assert_eq!(ledger.usage(None).session, bytes(6, 6));
}

#[test]
fn a_restart_keeps_the_month_and_a_clock_that_runs_behind_does_not_reset_it() {
    let mut ledger = UsageLedger::new(DECEMBER);
    ledger.add(bytes(400, 600), DECEMBER);
    let file = serde_json::to_string(ledger.monthly()).unwrap();
    assert_eq!(
        file,
        r#"{"month":{"year":2026,"month":12},"bytes":{"up":400,"down":600}}"#
    );

    // A computer without a battery clock starts in 1970.
    let mut ledger = UsageLedger::resume(serde_json::from_str(&file).unwrap(), UnixMillis(0));
    ledger.add(bytes(1, 1), UnixMillis(0));
    assert_eq!(ledger.usage(None).month, bytes(401, 601));
    assert_eq!(ledger.usage(None).session, bytes(1, 1));

    let ledger = UsageLedger::resume(serde_json::from_str(&file).unwrap(), JANUARY);
    assert_eq!(ledger.usage(None).month, bytes(0, 0));
}

#[test]
fn the_cap_counts_both_directions_of_the_month() {
    let usage = |cap| Usage {
        session: bytes(0, 0),
        month: bytes(400, 600),
        monthly_cap_bytes: cap,
    };
    assert_eq!(usage(None).month.billing_estimate(), 1_000);
    assert!(!usage(None).cap_reached());
    assert!(!usage(Some(1_001)).cap_reached());
    assert!(usage(Some(1_000)).cap_reached());
    assert!(usage(Some(0)).cap_reached());
    let huge = Usage {
        month: bytes(u64::MAX, 1),
        ..usage(Some(u64::MAX))
    };
    assert!(huge.cap_reached());
}

#[test]
fn sizes_use_the_decimal_units_that_providers_bill_in() {
    for (size, expected) in [
        (0, "0 B"),
        (999, "999 B"),
        (1_000, "1.0 kB"),
        (999_999, "999.9 kB"),
        (1_250_000, "1.2 MB"),
        (50_000_000_000, "50.0 GB"),
        (7_300_000_000_000, "7.3 TB"),
        (u64::MAX, "18446744.0 TB"),
    ] {
        assert_eq!(format_bytes(size), expected);
    }
}

#[test]
fn month_deserialization_rejects_out_of_range_months() {
    for bad in [0, 13, 99, 255] {
        let json = format!(r#"{{"year":2026,"month":{bad}}}"#);
        assert!(serde_json::from_str::<Month>(&json).is_err(), "{json}");
    }
    let valid: Month = serde_json::from_str(r#"{"year":2026,"month":12}"#).unwrap();
    assert_eq!(
        valid,
        Month {
            year: 2026,
            month: 12
        }
    );
}
