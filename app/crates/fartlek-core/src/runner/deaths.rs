//! When a runner whose process keeps ending is given up on (RUN-35).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// This many deaths within [`WITHIN`] are too many.
const TOO_MANY: usize = 5;
const WITHIN: Duration = Duration::from_secs(10 * 60);

/// The deaths of one service's process that count at the moment.
#[derive(Clone, Debug, Default)]
pub struct Deaths {
    /// How many there have been since the service was started.
    known: u32,
    /// When the recent ones were noticed, oldest first.
    recent: VecDeque<Instant>,
}

impl Deaths {
    /// For a service that has died this often at times that nobody knows. They do not count.
    pub fn since(known: u32) -> Self {
        Self {
            known,
            recent: VecDeque::new(),
        }
    }

    /// Takes in how often the service has died since it was started. Returns whether that is too
    /// often. Saying the same again changes nothing.
    pub fn notice(&mut self, total: u32, now: Instant) -> bool {
        // More than are too many need not be remembered.
        let new = (total.saturating_sub(self.known) as usize).min(TOO_MANY);
        self.known = total;
        self.recent.extend(std::iter::repeat_n(now, new));
        self.recent
            .retain(|then| now.duration_since(*then) < WITHIN);
        self.recent.len() >= TOO_MANY
    }

    /// Why it was given up on. Completes "because …".
    pub fn why() -> String {
        let minutes = WITHIN.as_secs() / 60;
        format!("GitHub's runner ended {TOO_MANY} times within {minutes} minutes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn run_35_five_deaths_within_ten_minutes_are_too_many() {
        let start = Instant::now();
        let mut deaths = Deaths::default();
        for total in 1..=4 {
            for _ in 0..2 {
                assert!(!deaths.notice(total, start + MINUTE * total));
            }
        }
        let mut later = deaths.clone();
        assert!(deaths.notice(5, start + MINUTE * 11 - Duration::from_secs(1)));
        // The first of them is ten minutes old by then.
        assert!(!later.notice(5, start + MINUTE * 11));
        assert!(later.notice(6, start + MINUTE * 11));

        let mut at_once = Deaths::default();
        assert!(at_once.notice(u32::MAX, start));
    }

    #[test]
    fn run_35_deaths_that_nobody_saw_do_not_count() {
        let now = Instant::now();
        let mut deaths = Deaths::since(20);
        assert!(!deaths.notice(20, now));
        assert!(!deaths.notice(24, now));
        assert!(deaths.notice(25, now));
    }

    #[test]
    fn run_35_the_numbers_are_the_ones_in_the_spec() {
        let spec = include_str!("../../../../../specs/runners/spec.md");
        let spec = spec.split_whitespace().collect::<Vec<_>>().join(" ");
        let rule = format!("After {TOO_MANY} deaths within 10 minutes the daemon stops");
        assert!(spec.contains(&rule));
        let why = "GitHub's runner ended 5 times within 10 minutes";
        assert_eq!(Deaths::why(), why);
    }
}
