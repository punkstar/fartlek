//! How long a runner gets to end its job before it is not stopped after all (RUN-50, RUN-51).

use std::time::Duration;

use super::RunnerName;
use crate::operation::{Failure, Reason};
use crate::{Invalid, exact_duration};

const HOUR: Duration = Duration::from_secs(60 * 60);

/// How long that is if nobody says (RUN-51).
pub const DRAIN_LIMIT: Duration = HOUR.saturating_mul(6);

/// Far longer than a job runs. It keeps what makes no sense out of the store.
const LONGEST: Duration = HOUR.saturating_mul(24 * 30);

/// Checks how long somebody wants to wait. Not at all is fine: then the runner is stopped only if
/// it runs no job.
pub fn drain_limit(asked: Option<Duration>) -> Result<Duration, Invalid> {
    let limit = asked.unwrap_or(DRAIN_LIMIT);
    if limit <= LONGEST {
        return Ok(limit);
    }
    Err(Invalid {
        field: "timeout",
        why: format!("{} is too long to wait", exact_duration(limit)),
        next: format!("Wait at most {}.", exact_duration(LONGEST)),
    })
}

/// What is said when a runner still runs a job after this long.
pub fn drain_timed_out(name: &RunnerName, limit: Duration) -> Failure {
    let why = match limit {
        Duration::ZERO => "it is running a job".to_owned(),
        limit => format!("it was still running a job after {}", exact_duration(limit)),
    };
    Failure {
        reason: Reason::TimedOut,
        why,
        next: format!(
            "It goes on running. To cancel the job and stop it at once, run \
             `fartlek stop {name} --now`."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_51_the_limit_is_the_one_in_the_spec() {
        let spec = include_str!("../../../../../specs/runners/spec.md");
        let hours = DRAIN_LIMIT.as_secs() / 3600;
        assert!(spec.contains(&format!(
            "A drain has a time limit, {hours} hours by default."
        )));
        assert_eq!(drain_limit(None), Ok(DRAIN_LIMIT));
        for limit in [Duration::ZERO, Duration::from_millis(1), LONGEST] {
            assert_eq!(drain_limit(Some(limit)), Ok(limit));
        }
        let invalid = drain_limit(Some(LONGEST + Duration::from_secs(1))).unwrap_err();
        assert_eq!(invalid.field, "timeout");
    }

    #[test]
    fn run_51_a_drain_that_took_too_long_says_how_to_force_it() {
        let web = RunnerName::parse("web").unwrap();
        let failure = drain_timed_out(&web, DRAIN_LIMIT);
        assert_eq!(failure.why, "it was still running a job after 6h");
        assert!(failure.next.contains("`fartlek stop web --now`"));
    }
}
