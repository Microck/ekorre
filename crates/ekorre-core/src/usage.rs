//! Byte totals and the monthly cap, over all sources and leases together.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::value::UnixMillis;

/// Bytes on the upstream sockets. Clients label this an estimate of the provider's bill.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Usage {
    pub session: ByteCount,
    pub month: ByteCount,
    pub monthly_cap_bytes: Option<u64>,
}

impl Usage {
    pub fn cap_reached(&self) -> bool {
        self.monthly_cap_bytes
            .is_some_and(|cap| self.month.billing_estimate() >= cap)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByteCount {
    pub up: u64,
    pub down: u64,
}

impl ByteCount {
    /// Providers bill both directions together. The bill can still differ, because each provider
    /// counts its own overhead in its own way.
    pub fn billing_estimate(self) -> u64 {
        self.up.saturating_add(self.down)
    }

    fn add(&mut self, more: Self) {
        self.up = self.up.saturating_add(more.up);
        self.down = self.down.saturating_add(more.down);
    }
}

/// A calendar month in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "RawMonth")]
pub struct Month {
    pub year: i32,
    pub month: u8,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawMonth {
    year: i32,
    month: u8,
}

impl TryFrom<RawMonth> for Month {
    type Error = &'static str;

    fn try_from(raw: RawMonth) -> Result<Self, Self::Error> {
        if !(1..=12).contains(&raw.month) {
            return Err("month must be between 1 and 12");
        }
        Ok(Self {
            year: raw.year,
            month: raw.month,
        })
    }
}

impl From<UnixMillis> for Month {
    fn from(time: UnixMillis) -> Self {
        let seconds = i64::try_from(time.0 / 1000).unwrap_or(i64::MAX);
        // Out of range only after the year 9999.
        let date = OffsetDateTime::from_unix_timestamp(seconds)
            .unwrap_or(time::PrimitiveDateTime::MAX.assume_utc());
        Self {
            year: date.year(),
            month: date.month().into(),
        }
    }
}

/// The contents of `usage.json`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonthlyUsage {
    pub month: Month,
    pub bytes: ByteCount,
}

/// Adds up the traffic of a session and of a month.
#[derive(Clone, Debug)]
pub struct UsageLedger {
    session: ByteCount,
    monthly: MonthlyUsage,
}

impl UsageLedger {
    pub fn new(now: UnixMillis) -> Self {
        Self::resume(
            MonthlyUsage {
                month: now.into(),
                bytes: ByteCount::default(),
            },
            now,
        )
    }

    /// Goes on from the totals in `usage.json`.
    pub fn resume(monthly: MonthlyUsage, now: UnixMillis) -> Self {
        let mut ledger = Self {
            session: ByteCount::default(),
            monthly,
        };
        ledger.roll_over(now);
        ledger
    }

    pub fn start_session(&mut self) {
        self.session = ByteCount::default();
    }

    pub fn add(&mut self, bytes: ByteCount, now: UnixMillis) {
        self.roll_over(now);
        self.session.add(bytes);
        self.monthly.bytes.add(bytes);
    }

    pub fn usage(&self, monthly_cap_bytes: Option<u64>) -> Usage {
        Usage {
            session: self.session,
            month: self.monthly.bytes,
            monthly_cap_bytes,
        }
    }

    /// What to write to `usage.json`.
    pub fn monthly(&self) -> &MonthlyUsage {
        &self.monthly
    }

    /// Only forwards. A computer without a battery clock starts in the past, and a reset there
    /// would lift the cap at every boot.
    fn roll_over(&mut self, now: UnixMillis) {
        let month = Month::from(now);
        if month > self.monthly.month {
            self.monthly = MonthlyUsage {
                month,
                bytes: ByteCount::default(),
            };
        }
    }
}

/// "1.2 GB", in the decimal units that providers bill in, rounded down.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [(u64, &str); 4] = [
        (1_000_000_000_000, "TB"),
        (1_000_000_000, "GB"),
        (1_000_000, "MB"),
        (1_000, "kB"),
    ];
    match UNITS.iter().find(|(size, _)| bytes >= *size) {
        Some((size, unit)) => format!("{}.{} {unit}", bytes / size, bytes % size / (size / 10)),
        None => format!("{bytes} B"),
    }
}
