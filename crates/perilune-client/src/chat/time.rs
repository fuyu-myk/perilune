//! Timestamps as harnesses write them: UTC in ISO 8601, such as `2026-11-09T14:05:11.204Z`.

/// Seconds since the Unix epoch, for a UTC timestamp; fractions are dropped.
pub(crate) fn unix_of(iso: &str) -> Option<u64> {
    let (date, time) = iso.trim().split_once('T')?;
    let time = time.strip_suffix('Z')?;
    let mut parts = date.splitn(3, '-').map(str::parse::<u32>);
    let (year, month, day) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    let whole = time.split('.').next()?;
    let mut parts = whole.splitn(3, ':').map(str::parse::<u64>);
    let (hour, minute, second) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let days = u64::try_from(days_from_civil(year, month, day)).ok()?;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// Days from 1970-01-01 to a date in the proleptic Gregorian calendar (Howard Hinnant's
/// algorithm).
fn days_from_civil(year: u32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month = i64::from(month);
    let day_of_year = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_timestamps_read_as_unix_seconds() {
        assert_eq!(unix_of("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(unix_of("2026-11-09T14:05:11.204Z"), Some(1_794_233_111));
        assert_eq!(
            unix_of("2000-02-29T23:59:59Z"),
            Some(951_868_799),
            "a leap day"
        );
        assert_eq!(unix_of("2024-03-01T00:00:00.5Z"), Some(1_709_251_200));
    }

    #[test]
    fn anything_else_reads_as_nothing() {
        for text in [
            "",
            "2026-11-09",
            "2026-11-09T14:05:11",
            "2026-11-09T14:05:11+02:00",
            "2026-13-09T14:05:11Z",
            "1969-12-31T23:59:59Z",
            "soon",
        ] {
            assert_eq!(unix_of(text), None, "{text}");
        }
    }
}
