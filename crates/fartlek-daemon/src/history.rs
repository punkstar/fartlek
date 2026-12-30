//! The history of jobs, which [`listening`](crate::listening) writes (RUN-83, RUN-84).

use std::time::{Duration, SystemTime};

use fartlek_api::runners::v1 as api;
use fartlek_core::Invalid;
use fartlek_core::runner::{JOBS_KEPT_FOR, Job, JobResult, RunnerName};
use fartlek_store::{JobsBefore, JobsWanted, Store};
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;

use crate::follow::Messages;
use crate::operations::Operations;
use crate::problem::Problem;
use crate::runners::since;

/// How many jobs are read and sent at once.
const PART: u32 = 500;

/// How often the daemon looks for jobs that were kept long enough.
const DELETE_EVERY: Duration = Duration::from_secs(60 * 60);

/// Deletes what is too old, now and for as long as the daemon runs.
pub async fn keep_deleting(store: &Store, operations: &Operations) {
    delete_old(store, SystemTime::now()).await;
    let store = store.clone();
    operations.every(DELETE_EVERY, move || {
        let store = store.clone();
        async move { delete_old(&store, SystemTime::now()).await }
    });
}

/// Deletes the jobs that ended more than 90 days ago (RUN-83).
async fn delete_old(store: &Store, now: SystemTime) {
    if let Err(error) = store.delete_jobs_ended_before(now - JOBS_KEPT_FOR).await {
        tracing::error!("{error} Trying again in an hour.");
    }
}

/// Checks which jobs a client wants.
pub fn wanted(request: &api::ListJobsRequest) -> Result<JobsWanted, Invalid> {
    let runners = request.runners.iter().map(|name| RunnerName::parse(name));
    // Not `results()`, which leaves out what it does not know.
    let results = request.results.iter().map(|result| {
        let mut all = JobResult::ALL.into_iter();
        let known = all.find(|known| i32::from(to_api(*known)) == *result);
        known.ok_or_else(|| Invalid {
            field: "results",
            why: "this version of Fartlek does not know one of them".to_owned(),
            next: "Leave that one out.".to_owned(),
        })
    });
    Ok(JobsWanted {
        runners: runners
            .collect::<Result<_, _>>()
            .map_err(|invalid| Invalid {
                field: "runners",
                ..invalid
            })?,
        since: request.since.map(since).transpose()?,
        results: results.collect::<Result<_, _>>()?,
    })
}

/// Sends the jobs that are wanted, a part at a time. What waits for a slow client waits in the
/// store.
pub fn list(store: Store, wanted: JobsWanted) -> Messages<api::ListJobsResponse> {
    let (to_client, messages) = mpsc::channel(1);
    tokio::spawn(async move {
        let mut before: Option<JobsBefore> = None;
        loop {
            let part = store.jobs(wanted.clone(), before, PART).await;
            let part = part.map_err(|error| Problem::Store(error).status("list the jobs"));
            let message = match part {
                Ok(part) => {
                    let Some((last, ..)) = part.last() else {
                        return;
                    };
                    before = Some(*last);
                    let jobs = part
                        .into_iter()
                        .map(|(_, runner, job)| message(&runner, job));
                    Ok(api::ListJobsResponse {
                        jobs: jobs.collect(),
                    })
                }
                Err(status) => Err(status),
            };
            let is_last = message.is_err();
            if to_client.send(message).await.is_err() || is_last {
                return;
            }
        }
    });
    ReceiverStream::new(messages)
}

fn message(runner: &RunnerName, job: Job) -> api::Job {
    api::Job {
        runner: runner.to_string(),
        name: job.name,
        started_at: Some(job.started_at.into()),
        ended_at: job.ended.map(|ended| ended.at.into()),
        result: job
            .ended
            .map_or(api::JobResult::Unspecified, |ended| to_api(ended.result))
            .into(),
    }
}

fn to_api(result: JobResult) -> api::JobResult {
    match result {
        JobResult::Succeeded => api::JobResult::Succeeded,
        JobResult::SucceededWithIssues => api::JobResult::SucceededWithIssues,
        JobResult::Failed => api::JobResult::Failed,
        JobResult::Canceled => api::JobResult::Canceled,
        JobResult::Skipped => api::JobResult::Skipped,
        JobResult::Abandoned => api::JobResult::Abandoned,
        JobResult::Unknown => api::JobResult::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use fartlek_core::runner::log::Position;
    use fartlek_core::runner::{JobEnded, Run};
    use fartlek_store::Heard;
    use tokio_stream::StreamExt;

    use super::*;
    use crate::adding::tests::{Machine, machine};
    use crate::runners::word;

    /// A machine whose runner `web` ran so many jobs, one a day, the last one a second ago.
    async fn after_jobs(count: u32) -> (Machine, Store) {
        let machine = Machine {
            run: Run::Stopped,
            ..machine().await
        };
        let daemon = machine.daemon().await;
        daemon.add_and_wait(&machine, false).await;
        // Not now: a job that ended 90 days ago to the millisecond is still kept.
        let last = SystemTime::now() - Duration::from_secs(1);
        let jobs = (0..count).rev().map(|days| {
            let at = last - Duration::from_secs(86_400) * days;
            Job {
                name: days.to_string(),
                started_at: at,
                ended: Some(JobEnded {
                    at,
                    result: JobResult::Succeeded,
                }),
            }
        });
        let heard = Heard {
            position: Position::beginning_of(1),
            job: None,
        };
        let store = Store::open(machine.dir.path()).await.unwrap();
        let web = daemon.runner();
        let saved = store.save_heard(&web, jobs.collect(), heard).await;
        assert_eq!(saved, Ok(true));
        (machine, store)
    }

    #[tokio::test]
    async fn run_83_a_job_is_kept_for_90_days() {
        let (machine, store) = after_jobs(100).await;
        let daemon = machine.daemon().await;
        keep_deleting(&store, &daemon.operations).await;
        let jobs = store.jobs(JobsWanted::default(), None, 1000).await.unwrap();
        let names: Vec<_> = jobs.into_iter().map(|(_, _, job)| job.name).collect();
        let expected: Vec<_> = (0..90).map(|days: u32| days.to_string()).collect();
        assert_eq!(names, expected);
    }

    #[tokio::test]
    async fn run_83_a_long_history_is_sent_in_parts() {
        let count = PART * 2 + 1;
        let (_machine, store) = after_jobs(count).await;
        let mut messages = list(store, JobsWanted::default());
        let mut names = vec![];
        let mut parts = 0;
        while let Some(message) = messages.next().await {
            names.extend(message.unwrap().jobs.into_iter().map(|job| job.name));
            parts += 1;
        }
        let expected: Vec<_> = (0..count).map(|days| days.to_string()).collect();
        assert_eq!(names, expected);
        assert_eq!(parts, 3);
    }

    #[test]
    fn run_80_the_api_calls_each_result_by_its_name() {
        for result in JobResult::ALL {
            let name = word(to_api(result).as_str_name(), "JOB_RESULT_");
            assert_eq!(name, result.name());
        }
    }

    #[test]
    fn dmn_31_what_cannot_be_looked_for_is_refused() {
        let field = |request| wanted(&request).unwrap_err().field;
        let request = api::ListJobsRequest::default;
        assert_eq!(
            field(api::ListJobsRequest {
                runners: vec!["No".to_owned()],
                ..request()
            }),
            "runners"
        );
        for result in [0, 99] {
            let results = vec![result];
            assert_eq!(
                field(api::ListJobsRequest {
                    results,
                    ..request()
                }),
                "results"
            );
        }
        let since = Some(prost_types::Timestamp {
            seconds: i64::MAX,
            nanos: 0,
        });
        assert_eq!(field(api::ListJobsRequest { since, ..request() }), "since");
        assert!(wanted(&request()).is_ok());
    }
}
