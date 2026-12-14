//! Section 4.3: the accounting day.
//!
//! "The accounting day only moves forward. It is a calendar day in the
//! installation's configured time zone." The kernel reads no clock and no
//! time-zone database: the day is computed from the time each input carries
//! and a configured fixed offset from UTC. Interim, see r21 question: a zone
//! with daylight saving needs an offset that changes, which a fixed offset
//! does not give.
//!
//! A day is a number of days since 1970-01-01, and is written `YYYY-MM-DD`.

const DAY_MS: i64 = 86_400_000;

/// The day `now` (milliseconds since the Unix epoch) falls on, at `offset`
/// minutes east of UTC.
pub fn day_of(now: u64, offset_minutes: i32) -> i64 {
    let local = i64::try_from(now).unwrap_or(i64::MAX) + i64::from(offset_minutes) * 60_000;
    local.div_euclid(DAY_MS)
}

/// The day written as `YYYY-MM-DD` (the proleptic Gregorian calendar).
pub fn day_string(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The day a `YYYY-MM-DD` string names, if it names one.
pub fn parse_day(s: &str) -> Option<i64> {
    let mut parts = s.splitn(3, '-');
    let y: i64 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let d: u32 = parts.next()?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let day = days_from_civil(y, m, d);
    (day_string(day) == s).then_some(day)
}

// Howard Hinnant's algorithms, public domain.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_round_trip_and_follow_the_offset() {
        assert_eq!(day_string(0), "1970-01-01");
        assert_eq!(parse_day("1970-01-01"), Some(0));
        let d = parse_day("2026-12-11").expect("a day");
        assert_eq!(day_string(d), "2026-12-11");
        assert_eq!(
            parse_day("2024-02-29").map(day_string).as_deref(),
            Some("2024-02-29")
        );
        assert_eq!(parse_day("2023-02-29"), None);
        assert_eq!(parse_day("2026-13-01"), None);
        // 23:30 UTC is the next day at UTC+1 and the same day at UTC-1.
        let t = (d as u64) * 86_400_000 + 23 * 3_600_000 + 30 * 60_000;
        assert_eq!(day_of(t, 0), d);
        assert_eq!(day_of(t, 60), d + 1);
        assert_eq!(day_of(t, -60), d);
    }
}
