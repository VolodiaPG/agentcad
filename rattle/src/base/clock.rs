//! Timestamps as Python writes them.
use std::time::{SystemTime, UNIX_EPOCH};

fn civil(days: i64) -> (i64, i64, i64) {
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + if month <= 2 { 1 } else { 0 }, month, doy - (153 * mp + 2) / 5 + 1)
}

pub fn now_ns() -> i64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos() as i64).unwrap_or(0) }

/// `datetime.now(timezone.utc).isoformat()`.
pub fn utc_iso() -> String { iso(now_ns()) }

pub fn iso(ns: i64) -> String {
    let micros = ns.div_euclid(1000);
    let seconds = micros.div_euclid(1_000_000);
    let part = micros.rem_euclid(1_000_000);
    let (y, m, d) = civil(seconds.div_euclid(86400));
    let s = seconds.rem_euclid(86400);
    let base = format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}", y, m, d, s / 3600, s / 60 % 60, s % 60);
    // `isoformat` leaves out a fraction of zero.
    if part == 0 { format!("{}+00:00", base) } else { format!("{}.{:06}+00:00", base, part) }
}
