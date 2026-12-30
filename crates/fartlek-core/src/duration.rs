use std::time::Duration;

/// The units that a duration is written in, and how many seconds each has.
const UNITS: [(char, u64); 4] = [('d', 86_400), ('h', 3600), ('m', 60), ('s', 1)];

/// How long something has gone on, as short as a person needs it: `42s`, `3m 12s`, `41m`,
/// `2h` or `5d`. Seconds count only in the first minutes.
pub fn short_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (minutes, hours) = (seconds / 60, seconds / 3600);
    match (hours, minutes) {
        (0, 0) => format!("{seconds}s"),
        (0, 1..5) => format!("{minutes}m {}s", seconds % 60),
        (0, _) => format!("{minutes}m"),
        (1..24, _) => format!("{hours}h"),
        _ => format!("{}d", hours / 24),
    }
}

/// Reads a duration such as `90s`, `10m`, `1h30m` or `2d`.
pub fn parse_duration(text: &str) -> Option<Duration> {
    let mut rest = text;
    let mut seconds: u64 = 0;
    // From the largest unit to the smallest, each at most once.
    for (unit, length) in UNITS {
        let Some((number, after)) = rest.split_once(unit) else {
            continue;
        };
        if number.is_empty() || !number.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        let part = number.parse::<u64>().ok()?.checked_mul(length)?;
        seconds = seconds.checked_add(part)?;
        rest = after;
    }
    (rest.is_empty() && !text.is_empty()).then(|| Duration::from_secs(seconds))
}

/// The same the other way round, in whole seconds: `1h30m`.
pub fn exact_duration(duration: Duration) -> String {
    let mut rest = duration.as_secs();
    let mut text = String::new();
    for (unit, length) in UNITS {
        if rest >= length {
            text += &format!("{}{unit}", rest / length);
            rest %= length;
        }
    }
    if text.is_empty() {
        "0s".to_owned()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duration_is_as_exact_as_it_needs_to_be() {
        let cases = [
            (0, "0s"),
            (59, "59s"),
            (60, "1m 0s"),
            (192, "3m 12s"),
            (299, "4m 59s"),
            (300, "5m"),
            (3_599, "59m"),
            (3_600, "1h"),
            (86_399, "23h"),
            (86_400, "1d"),
            (900_000, "10d"),
        ];
        for (seconds, text) in cases {
            assert_eq!(short_duration(Duration::from_secs(seconds)), text);
        }
    }

    #[test]
    fn run_71_a_duration_is_read_as_people_write_it() {
        let cases = [
            ("0s", 0),
            ("90s", 90),
            ("10m", 600),
            ("1h30m", 5400),
            ("2d", 172_800),
            ("1d1h1m1s", 90_061),
        ];
        for (text, seconds) in cases {
            let duration = Duration::from_secs(seconds);
            assert_eq!(parse_duration(text), Some(duration));
            let again = parse_duration(&exact_duration(duration));
            assert_eq!(again, Some(duration), "{}", exact_duration(duration));
        }
        assert_eq!(exact_duration(Duration::from_secs(5400)), "1h30m");
        let wrong = [
            "",
            "10",
            "m",
            "-1m",
            "+1m",
            "1.5h",
            "1m1h",
            "1m1m",
            "10 m",
            "10min",
            "99999999999999999d",
            "2026-12-29",
        ];
        for text in wrong {
            assert_eq!(parse_duration(text), None, "{text:?}");
        }
    }
}
