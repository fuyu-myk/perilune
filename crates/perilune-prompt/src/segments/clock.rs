use perilune_config::{DurationSegment, Roles};

use crate::color::StyledText;

const SECOND: u64 = 1_000;
const MINUTE: u64 = 60 * SECOND;
const HOUR: u64 = 60 * MINUTE;

pub(super) fn duration(
    duration_ms: Option<u64>,
    config: &DurationSegment,
    roles: &Roles,
) -> Vec<StyledText> {
    duration_ms
        .filter(|ms| *ms >= config.min.0)
        .map(|ms| StyledText::new(format_duration(ms), roles.duration))
        .into_iter()
        .collect()
}

/// `850ms`, `3.2s`, `45s`, `1m04s`, `1h02m`; each unit rounds down.
pub fn format_duration(ms: u64) -> String {
    match ms {
        0..SECOND => format!("{ms}ms"),
        SECOND..10_000 => format!("{}.{}s", ms / SECOND, ms % SECOND / 100),
        10_000..MINUTE => format!("{}s", ms / SECOND),
        MINUTE..HOUR => format!("{}m{:02}s", ms / MINUTE, ms % MINUTE / SECOND),
        _ => format!("{}h{:02}m", ms / HOUR, ms % HOUR / MINUTE),
    }
}

/// Expands `%H %M %S %I %p` and `%%`; anything else is kept as written.
pub fn format_time(format: &str, (hour, minute, second): (u8, u8, u8)) -> String {
    let mut out = String::with_capacity(format.len());
    let mut chars = format.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('H') => out.push_str(&format!("{hour:02}")),
            Some('M') => out.push_str(&format!("{minute:02}")),
            Some('S') => out.push_str(&format!("{second:02}")),
            Some('I') => out.push_str(&format!("{:02}", twelve_hour(hour))),
            Some('p') => out.push_str(if hour < 12 { "AM" } else { "PM" }),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

fn twelve_hour(hour: u8) -> u8 {
    match hour % 12 {
        0 => 12,
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use perilune_config::Millis;

    use super::*;

    #[test]
    fn durations_switch_units_at_the_boundaries() {
        let cases = [
            (0, "0ms"),
            (850, "850ms"),
            (999, "999ms"),
            (1_000, "1.0s"),
            (3_250, "3.2s"),
            (9_999, "9.9s"),
            (10_000, "10s"),
            (45_900, "45s"),
            (59_999, "59s"),
            (60_000, "1m00s"),
            (64_000, "1m04s"),
            (3_599_999, "59m59s"),
            (3_600_000, "1h00m"),
            (3_720_000, "1h02m"),
            (90_000_000, "25h00m"),
        ];
        for (ms, expected) in cases {
            assert_eq!(format_duration(ms), expected, "{ms}ms");
        }
    }

    #[test]
    fn duration_hides_below_the_minimum() {
        let config = DurationSegment { min: Millis(2_000) };
        let roles = Roles::default();
        assert!(duration(Some(1_999), &config, &roles).is_empty());
        assert!(duration(None, &config, &roles).is_empty());
        let shown = duration(Some(2_000), &config, &roles);
        assert_eq!(shown, vec![StyledText::new("2.0s", roles.duration)]);
    }

    #[test]
    fn time_directives() {
        assert_eq!(format_time("%H:%M", (14, 5, 9)), "14:05");
        assert_eq!(format_time("%H:%M:%S", (7, 0, 9)), "07:00:09");
        assert_eq!(format_time("%I:%M %p", (14, 5, 0)), "02:05 PM");
        assert_eq!(format_time("%I %p", (0, 0, 0)), "12 AM");
        assert_eq!(format_time("%I %p", (12, 0, 0)), "12 PM");
        assert_eq!(format_time("100%% %Q%", (1, 2, 3)), "100% %Q%");
    }
}
