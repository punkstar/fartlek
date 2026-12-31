//! What runners said about their jobs (RUN-80, RUN-83).

use std::time::SystemTime;

use fartlek_core::runner::log::Position;
use fartlek_core::runner::{Job, JobEnded, JobResult, Runner, RunnerName};
use rusqlite::types::Value;
use rusqlite::{OptionalExtension, Row, Transaction, params, params_from_iter};

use crate::values::{milliseconds, time, unknown, wrong};
use crate::{Result, Store, runners};

/// How many jobs of one runner are kept at most, however new they are. No real runner has that many
/// in the time for which they are kept: it would be one every 78 seconds, day and night. A job can
/// write what it likes to its runner's log, and must not fill the disk with a history that it makes
/// up.
const MOST_PER_RUNNER: u32 = 100_000;

/// Where a runner's output was read to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    pub position: Position,
    /// The job that the runner runs.
    pub job: Option<Job>,
}

/// Which jobs are wanted. Each part that is empty leaves out none.
#[derive(Clone, Debug, Default)]
pub struct JobsWanted {
    pub runners: Vec<RunnerName>,
    /// The ones that started at this time or later.
    pub since: Option<SystemTime>,
    /// The ones that ended like this. None that still runs did.
    pub results: Vec<JobResult>,
}

/// A place in the history, to go on from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobsBefore {
    started_at: i64,
    id: i64,
}

impl Store {
    /// Where to go on with a runner's output. `None` if none of it was read.
    pub async fn heard(&self, runner: &RunnerName) -> Result<Option<Heard>> {
        let runner = runner.clone();
        self.read("read what a runner did in Fartlek's database", move |t| {
            let sql = "SELECT file, place FROM runner_output WHERE runner = ?1";
            let position = t.query_row(sql, [runner.as_str()], |row| {
                Ok(Position {
                    number: row.get::<_, i64>(0)?.cast_unsigned(),
                    offset: row.get::<_, i64>(1)?.cast_unsigned(),
                })
            });
            let Some(position) = position.optional()? else {
                return Ok(None);
            };
            let sql = "SELECT id, runner, name, started_at, ended_at, result
                       FROM jobs WHERE runner = ?1 AND ended_at IS NULL";
            let job = t.query_row(sql, [runner.as_str()], read).optional()?;
            let job = job.map(|(_, _, job)| job);
            Ok(Some(Heard { position, job }))
        })
        .await
    }

    /// Keeps what came of reading a runner's output up to a place: how the runner is now, the jobs
    /// that ended, and the one that runs. It is all kept or nothing is. Returns `false`, and keeps
    /// nothing, if there is no runner with its name.
    pub async fn save_heard(&self, runner: &Runner, ended: Vec<Job>, heard: Heard) -> Result<bool> {
        let runner = runner.clone();
        self.write("record what a runner did in Fartlek's database", move |t| {
            if !runners::update(t, &runner)? {
                return Ok(false);
            }
            let name = runner.name().as_str();
            let Heard { position, job } = heard;
            t.execute(
                "INSERT OR REPLACE INTO runner_output VALUES (?1, ?2, ?3, ?4)",
                params![
                    name,
                    runner.output.name(),
                    position.number.cast_signed(),
                    position.offset.cast_signed(),
                ],
            )?;
            // The one that ran is among the others now, or is this one again.
            t.execute(
                "DELETE FROM jobs WHERE runner = ?1 AND ended_at IS NULL",
                [name],
            )?;
            let mut insert = t.prepare(
                "INSERT INTO jobs (runner, name, started_at, ended_at, result)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for job in ended.iter().chain(&job) {
                insert.execute(params![
                    name,
                    job.name,
                    milliseconds(job.started_at),
                    job.ended.map(|ended| milliseconds(ended.at)),
                    job.ended.map(|ended| ended.result.name()),
                ])?;
            }
            delete_beyond(t, name, MOST_PER_RUNNER)?;
            Ok(true)
        })
        .await
    }

    /// Jobs, the one that started last first, and at most so many. `before` is what an earlier call
    /// returned with its last one, to go on after that.
    pub async fn jobs(
        &self,
        wanted: JobsWanted,
        before: Option<JobsBefore>,
        most: u32,
    ) -> Result<Vec<(JobsBefore, RunnerName, Job)>> {
        self.read("read the jobs in Fartlek's database", move |t| {
            let mut sql = "SELECT id, runner, name, started_at, ended_at, result
                           FROM jobs WHERE true"
                .to_owned();
            let mut values: Vec<Value> = vec![];
            if let Some(JobsBefore { started_at, id }) = before {
                sql += " AND (started_at, id) < (?, ?)";
                values.extend([started_at.into(), id.into()]);
            }
            if let Some(since) = wanted.since {
                sql += " AND started_at >= ?";
                values.push(milliseconds(since).into());
            }
            let names = wanted.runners.iter().map(RunnerName::as_str);
            let results = wanted.results.iter().map(|result| result.name());
            for (column, any) in [
                ("runner", names.collect::<Vec<_>>()),
                ("result", results.collect()),
            ] {
                if !any.is_empty() {
                    let places = vec!["?"; any.len()].join(", ");
                    sql += &format!(" AND {column} IN ({places})");
                    values.extend(any.into_iter().map(|text| Value::from(text.to_owned())));
                }
            }
            sql += " ORDER BY started_at DESC, id DESC LIMIT ?";
            values.push(most.into());
            t.prepare(&sql)?
                .query_map(params_from_iter(values), |row| {
                    let (id, runner, job) = read(row)?;
                    let started_at = row.get(3)?;
                    Ok((JobsBefore { started_at, id }, runner, job))
                })?
                .collect()
        })
        .await
    }

    /// Deletes the jobs that ended before this time (RUN-83).
    pub async fn delete_jobs_ended_before(&self, time: SystemTime) -> Result<usize> {
        self.write("delete old jobs in Fartlek's database", move |t| {
            t.execute("DELETE FROM jobs WHERE ended_at < ?1", [milliseconds(time)])
        })
        .await
    }
}

/// Keeps so many jobs of a runner, the last ones.
fn delete_beyond(t: &Transaction<'_>, runner: &str, most: u32) -> rusqlite::Result<usize> {
    t.execute(
        "DELETE FROM jobs WHERE runner = ?1 AND id <=
            (SELECT id FROM jobs WHERE runner = ?1 ORDER BY id DESC LIMIT 1 OFFSET ?2)",
        params![runner, most],
    )
}

fn read(row: &Row<'_>) -> rusqlite::Result<(i64, RunnerName, Job)> {
    let runner: String = row.get(1)?;
    let ended_at: Option<i64> = row.get(4)?;
    let result: Option<String> = row.get(5)?;
    let ended = match ended_at.zip(result) {
        Some((at, result)) => Some(JobEnded {
            at: time(at),
            result: JobResult::from_name(&result).ok_or_else(|| unknown(5, &result))?,
        }),
        None => None,
    };
    let job = Job {
        name: row.get(2)?,
        started_at: time(row.get(3)?),
        ended,
    };
    let runner = RunnerName::parse(&runner).map_err(|error| wrong(1, &error))?;
    Ok((row.get(0)?, runner, job))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use fartlek_core::account::{Account, AccountKind, AccountName, UserName};
    use fartlek_core::runner::{Identity, Mark, Output, Run, Settings, State};
    use fartlek_core::{Repository, Target};
    use tempfile::TempDir;

    use super::*;

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn name(name: &str) -> RunnerName {
        RunnerName::parse(name).unwrap()
    }

    fn runner(runner: &str) -> Runner {
        let identity = Identity::new(
            name(runner),
            Target::Repository(Repository::parse("acme/web").unwrap()),
            AccountName::parse("ci").unwrap(),
            None,
            None,
        );
        let settings = Settings::new([], [], Run::Running).unwrap();
        let mark = Mark::new(1);
        Runner::new(identity.unwrap(), mark, settings, State::Starting, at(0), 1)
    }

    fn running(name: &str, start: u64) -> Job {
        Job {
            name: name.to_owned(),
            started_at: at(start),
            ended: None,
        }
    }

    fn ended(name: &str, start: u64, end: u64, result: JobResult) -> Job {
        Job {
            ended: Some(JobEnded {
                at: at(end),
                result,
            }),
            ..running(name, start)
        }
    }

    fn heard(offset: u64, job: Option<Job>) -> Heard {
        let position = Position { number: 3, offset };
        Heard { position, job }
    }

    /// One with the runners `web` and `api`.
    async fn store(dir: &TempDir) -> Store {
        let store = Store::open(dir.path()).await.unwrap();
        let ci = Account {
            name: AccountName::parse("ci").unwrap(),
            kind: AccountKind::Existing,
            user: UserName::parse("ci").unwrap(),
            path: None,
        };
        store.add_account(&ci, false).await.unwrap();
        for name in ["web", "api"] {
            store.add_runner(&runner(name)).await.unwrap();
        }
        store
    }

    async fn names(store: &Store, wanted: JobsWanted) -> Vec<String> {
        let jobs = store.jobs(wanted, None, 100).await.unwrap().into_iter();
        jobs.map(|(_, _, job)| job.name).collect()
    }

    #[tokio::test]
    async fn run_80_a_job_the_runner_and_the_place_in_its_output_are_kept_together() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir).await;
        let mut web = runner("web");
        assert_eq!(store.heard(web.name()).await, Ok(None));

        web.does(Some("a"), at(10), false);
        let first = heard(40, Some(running("a", 10)));
        assert_eq!(
            store.save_heard(&web, vec![], first.clone()).await,
            Ok(true)
        );
        assert_eq!(store.heard(web.name()).await, Ok(Some(first)));

        web.does(Some("c"), at(30), false);
        let jobs = vec![
            ended("a", 10, 20, JobResult::Succeeded),
            ended("b", 20, 30, JobResult::Unknown),
        ];
        let second = heard(90, Some(running("c", 30)));
        let saved = store.save_heard(&web, jobs.clone(), second.clone()).await;
        assert_eq!(saved, Ok(true));
        drop(store);

        let store = Store::open(dir.path()).await.unwrap();
        assert_eq!(store.heard(web.name()).await, Ok(Some(second)));
        let kept = store.runners().await.unwrap();
        assert!(kept.contains(&web), "{kept:?}");
        let all = store.jobs(JobsWanted::default(), None, 100).await.unwrap();
        let all: Vec<_> = all.into_iter().map(|(_, _, job)| job).collect();
        let [a, b] = &jobs[..] else { panic!() };
        assert_eq!(all, [running("c", 30), b.clone(), a.clone()]);

        // One that is not there has no history.
        let gone = runner("gone");
        let saved = store.save_heard(&gone, jobs, heard(1, None)).await;
        assert_eq!(saved, Ok(false));
        assert_eq!(names(&store, JobsWanted::default()).await, ["c", "b", "a"]);
    }

    #[tokio::test]
    async fn run_82_what_was_seen_begins_again_when_the_runner_does() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir).await;
        let mut web = runner("web");
        web.does(None, at(1), false);
        store
            .save_heard(&web, vec![], heard(1, None))
            .await
            .unwrap();
        let output = async || {
            let runners = store.runners().await.unwrap();
            let web = runners.iter().find(|runner| runner.name() == &name("web"));
            web.unwrap().output
        };
        assert_eq!(output().await, Output::Recognised);
        web.died(at(2));
        store.save_runner(&web).await.unwrap();
        assert_eq!(output().await, Output::Nothing);
    }

    #[tokio::test]
    async fn run_80_run_83_the_history_can_be_searched_and_read_in_parts() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir).await;
        let web = [
            ended("w1", 10, 20, JobResult::Succeeded),
            ended("w2", 30, 40, JobResult::Failed),
        ];
        let api = [
            ended("a1", 10, 90, JobResult::Failed),
            ended("a2", 90, 95, JobResult::Canceled),
        ];
        let last = heard(1, Some(running("w3", 50)));
        store
            .save_heard(&runner("web"), web.into(), last)
            .await
            .unwrap();
        store
            .save_heard(&runner("api"), api.into(), heard(1, None))
            .await
            .unwrap();

        let all = || JobsWanted::default();
        assert_eq!(names(&store, all()).await, ["a2", "w3", "w2", "a1", "w1"]);
        let of = |runners: &[&str]| JobsWanted {
            runners: runners.iter().map(|text| name(text)).collect(),
            ..all()
        };
        assert_eq!(names(&store, of(&["web"])).await, ["w3", "w2", "w1"]);
        assert_eq!(names(&store, of(&["web", "api"])).await.len(), 5);
        let since = JobsWanted {
            since: Some(at(30)),
            results: vec![JobResult::Failed, JobResult::Canceled],
            ..all()
        };
        assert_eq!(names(&store, since).await, ["a2", "w2"]);

        let (mut read, mut before) = (vec![], None);
        loop {
            let part = store.jobs(all(), before, 2).await.unwrap();
            assert!(part.len() <= 2);
            let Some((last, ..)) = part.last() else { break };
            before = Some(*last);
            read.extend(part.into_iter().map(|(_, _, job)| job.name));
        }
        assert_eq!(read, ["a2", "w3", "w2", "a1", "w1"]);

        // The one that runs is not old, whenever it started.
        store.delete_jobs_ended_before(at(41)).await.unwrap();
        assert_eq!(names(&store, all()).await, ["a2", "w3", "a1"]);
    }

    #[test]
    fn run_83_as_many_jobs_are_kept_as_the_spec_says() {
        let spec = include_str!("../../../../specs/runners/spec.md");
        let spec = spec.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(MOST_PER_RUNNER, 100_000);
        assert!(spec.contains("At most 100,000 jobs are kept for one runner."));
    }

    /// A job can make up as many as it likes.
    #[tokio::test]
    async fn run_83_run_84_a_made_up_history_does_not_grow_for_ever() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir).await;
        let jobs = (0..10).map(|n| ended(&format!("{n}"), n, n, JobResult::Failed));
        let web = runner("web");
        store
            .save_heard(&web, jobs.collect(), heard(1, None))
            .await
            .unwrap();
        let other = vec![ended("other", 0, 0, JobResult::Failed)];
        store
            .save_heard(&runner("api"), other, heard(1, None))
            .await
            .unwrap();
        for _ in 0..2 {
            let delete = store.write("delete some", |t| delete_beyond(t, "web", 3));
            delete.await.unwrap();
            assert_eq!(
                names(&store, JobsWanted::default()).await,
                ["9", "8", "7", "other"]
            );
        }
    }
}
