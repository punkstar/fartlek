//! What is counted of a runner's jobs (MET-20, MET-22, MET-23).

use std::time::Duration;

use crate::runner::{Job, JobResult};

/// The steps of the histogram, in seconds.
pub(super) const STEPS: [u64; 11] = [
    10,
    30,
    60,
    2 * 60,
    5 * 60,
    10 * 60,
    20 * 60,
    30 * 60,
    60 * 60,
    2 * 60 * 60,
    6 * 60 * 60,
];

/// The jobs of one runner, as far as this daemon learnt of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub(super) started: u64,
    /// How many ended with each result, in the order of [`JobResult::ALL`].
    pub(super) finished: [u64; JobResult::ALL.len()],
    /// How many took no longer than each step, and longer than the one before.
    pub(super) took: [u64; STEPS.len()],
    /// How many ended with a known result, and how long those took together.
    pub(super) measured: u64,
    pub(super) together: Duration,
    /// Whether it ran a job when it was last heard.
    runs: bool,
}

impl Counts {
    /// Begins to count. `runs` says whether the runner ran a job already, which is not counted as started
    /// again.
    pub fn from_here(runs: bool) -> Self {
        Self {
            runs,
            ..Self::default()
        }
    }

    /// Takes in what came of listening: the jobs that ended, and whether one runs now. A job that ran
    /// before is among them, or is the one that runs.
    pub fn heard(&mut self, ended: &[Job], runs: bool) {
        let all = ended.len() as u64 + u64::from(runs);
        self.started += all.saturating_sub(u64::from(self.runs));
        self.runs = runs;
        for job in ended {
            let Some(end) = job.ended else { continue };
            let known = JobResult::ALL.iter().zip(&mut self.finished);
            for (_, count) in known.filter(|(result, _)| **result == end.result) {
                *count += 1;
            }
            if end.result == JobResult::Unknown {
                continue;
            }
            // A clock that was put back makes it no time at all.
            let took = end.at.duration_since(job.started_at).unwrap_or_default();
            self.measured += 1;
            self.together += took;
            let mut steps = STEPS.iter().zip(&mut self.took);
            if let Some((_, count)) = steps.find(|(step, _)| took <= Duration::from_secs(**step)) {
                *count += 1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::runner::JobEnded;

    fn job(seconds: u64, result: JobResult) -> Job {
        let started_at = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let at = started_at + Duration::from_secs(seconds);
        Job {
            name: "build".to_owned(),
            started_at,
            ended: Some(JobEnded { at, result }),
        }
    }

    #[test]
    fn met_22_a_job_is_counted_once_when_it_starts_and_once_when_it_ends() {
        let mut counts = Counts::from_here(false);
        counts.heard(&[], true);
        // Heard again while it runs.
        counts.heard(&[], true);
        assert_eq!((counts.started, counts.finished), (1, [0; 7]));
        // It ended, two more ran from start to end, and a fourth has started.
        let ended = [
            job(1, JobResult::Failed),
            job(1, JobResult::Succeeded),
            job(1, JobResult::Succeeded),
        ];
        counts.heard(&ended, true);
        assert_eq!(
            (counts.started, counts.finished),
            (4, [2, 0, 1, 0, 0, 0, 0])
        );
        counts.heard(&[job(1, JobResult::Unknown)], false);
        assert_eq!(
            (counts.started, counts.finished),
            (4, [2, 0, 1, 0, 0, 0, 1])
        );
    }

    #[test]
    fn met_22_a_job_that_ran_when_counting_began_only_ends() {
        let mut counts = Counts::from_here(true);
        counts.heard(&[job(1, JobResult::Succeeded)], false);
        assert_eq!((counts.started, counts.finished[0]), (0, 1));
    }

    #[test]
    fn met_23_how_long_jobs_took_falls_into_steps() {
        let mut counts = Counts::default();
        let took = [0, 10, 11, 6 * 60 * 60, 6 * 60 * 60 + 1];
        counts.heard(&took.map(|seconds| job(seconds, JobResult::Failed)), false);
        // Nobody knows when it really ended.
        counts.heard(&[job(20, JobResult::Unknown)], false);
        assert_eq!(counts.took, [2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
        assert_eq!(counts.measured, 5);
        assert_eq!(counts.together.as_secs(), 21 + 12 * 60 * 60 + 1);
    }
}
