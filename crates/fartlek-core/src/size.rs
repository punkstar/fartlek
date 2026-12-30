const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];

/// How much there is, as short as a person needs it: `500 bytes`, `3.1 KB`, `12 GB`. A kilobyte is
/// 1000 bytes, as on a Mac.
pub fn short_size(bytes: u64) -> String {
    match bytes {
        1 => return "1 byte".to_owned(),
        0..1000 => return format!("{bytes} bytes"),
        _ => {}
    }
    // In tenths, so that nothing is lost to rounding on the way.
    let (mut unit, mut size) = (0, 100);
    while unit + 1 < UNITS.len() && tenths(bytes, size) >= 10_000 {
        unit += 1;
        size *= 1000;
    }
    let tenths = tenths(bytes, size);
    match tenths {
        0..100 => format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit]),
        _ => format!("{} {}", (tenths + 5) / 10, UNITS[unit]),
    }
}

/// How many times this fits, rounded.
fn tenths(bytes: u64, size: u64) -> u64 {
    bytes / size + u64::from(bytes % size >= size / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acc_24_a_size_is_written_for_people() {
        for (bytes, text) in [
            (0, "0 bytes"),
            (1, "1 byte"),
            (999, "999 bytes"),
            (1000, "1.0 KB"),
            (3_072, "3.1 KB"),
            (9_949, "9.9 KB"),
            (9_951, "10 KB"),
            (999_400, "999 KB"),
            (999_950, "1.0 MB"),
            (12_345_678_901, "12 GB"),
            (u64::MAX, "18447 PB"),
        ] {
            assert_eq!(short_size(bytes), text, "{bytes}");
        }
    }
}
