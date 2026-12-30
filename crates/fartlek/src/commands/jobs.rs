//! `fartlek jobs [name…]`

use std::path::Path;
use std::time::{Duration, SystemTime};

use anstyle::{AnsiColor, Style};
use clap::{Args, ValueEnum};
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{self as api, ListJobsRequest};
use fartlek_core::runner::RunnerName;
use fartlek_core::short_duration;
use serde::Serialize;

use super::logs::moment;
use crate::daemon;
use crate::failure::Failure;
use crate::output::{Output, Report, ResultArgs};
use crate::runners;
use crate::table::{Cell, Column, Table};

const WHAT: &str = "list the jobs";

/// How long the daemon gets to go on with the list.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Args)]
pub struct JobsArgs {
    /// The runners whose jobs to show. The name of several that were added together stands for all of
    /// them. Without any, shows the jobs of all.
    #[arg(value_name = "NAME")]
    names: Vec<String>,

    /// Show the jobs of all, also of runners that were removed. It is the same without any name.
    #[arg(long, conflicts_with = "names")]
    all: bool,

    /// Show jobs that started at this time or later: how long ago, such as `10m` or `2d`, or a time,
    /// such as `2026-12-29T17:18:00Z`, which is in UTC unless it says otherwise.
    #[arg(long, value_name = "TIME")]
    since: Option<String>,

    /// Show jobs that ended like this. It can be given several times.
    #[arg(long, value_enum, value_name = "RESULT")]
    result: Vec<JobResult>,

    #[command(flatten)]
    output: ResultArgs,
}

/// How a job ended.
#[derive(Clone, Copy, ValueEnum)]
enum JobResult {
    Succeeded,
    SucceededWithIssues,
    Failed,
    #[value(alias = "cancelled")]
    Canceled,
    Skipped,
    Abandoned,
    /// The runner did not say how it ended.
    Unknown,
}

impl From<JobResult> for api::JobResult {
    fn from(result: JobResult) -> Self {
        match result {
            JobResult::Succeeded => Self::Succeeded,
            JobResult::SucceededWithIssues => Self::SucceededWithIssues,
            JobResult::Failed => Self::Failed,
            JobResult::Canceled => Self::Canceled,
            JobResult::Skipped => Self::Skipped,
            JobResult::Abandoned => Self::Abandoned,
            JobResult::Unknown => Self::Unknown,
        }
    }
}

/// The jobs, the one that started last first.
#[derive(Serialize)]
struct Jobs {
    jobs: Vec<Job>,
}

/// The fields are what `--json` prints, so they are only ever added to (CLI-2).
#[derive(Serialize)]
struct Job {
    runner: String,
    name: String,
    started_at: Option<String>,
    /// `null` while it runs.
    ended_at: Option<String>,
    /// `null` while it runs, and `unknown` if the runner did not say.
    result: Option<String>,
    #[serde(skip)]
    known_result: api::JobResult,
    #[serde(skip)]
    started_ago: Option<Duration>,
    /// How long it took, or how long it has been running.
    #[serde(skip)]
    took: Option<Duration>,
}

impl Job {
    fn new(job: api::Job, now: SystemTime) -> Self {
        let known_result = job.result();
        let time = |time: Option<_>| time.and_then(|time| SystemTime::try_from(time).ok());
        let (start, end) = (time(job.started_at), time(job.ended_at));
        // A clock that was put back is no reason to fail.
        let since =
            |then: SystemTime, now: SystemTime| now.duration_since(then).unwrap_or_default();
        Self {
            runner: job.runner,
            name: job.name,
            started_at: job.started_at.map(|time| time.to_string()),
            ended_at: job.ended_at.map(|time| time.to_string()),
            result: job
                .ended_at
                .map(|_| runners::word(known_result.as_str_name(), "JOB_RESULT_")),
            known_result,
            started_ago: start.map(|start| since(start, now)),
            took: start.map(|start| since(start, end.unwrap_or(now))),
        }
    }

    /// The word says the same (CLI-4).
    fn style(&self) -> Style {
        match self.known_result {
            // It runs.
            api::JobResult::Unspecified => AnsiColor::Blue.on_default(),
            api::JobResult::Succeeded => AnsiColor::Green.on_default(),
            api::JobResult::Failed => AnsiColor::Red.on_default(),
            _ => Style::new().dimmed(),
        }
    }
}

impl Report<5> for Jobs {
    fn table(&self) -> Table<5> {
        let time = |time: Option<Duration>| time.map(short_duration);
        let nothing = || runners::NOTHING.to_owned();
        let row = |job: &Job| {
            let ago = time(job.started_ago).map(|ago| format!("{ago} ago"));
            [
                Cell::new(job.result.as_deref().unwrap_or("running")).style(job.style()),
                Cell::new(&job.runner),
                Cell::new(&job.name),
                Cell::new(ago.unwrap_or_else(nothing)),
                Cell::new(time(job.took).unwrap_or_else(nothing)),
            ]
        };
        Table {
            columns: [
                Column::new("RESULT", 5),
                Column::new("RUNNER", 4),
                Column::new("JOB", 1),
                Column::new("STARTED", 3),
                Column::new("TOOK", 2),
            ],
            rows: self.jobs.iter().map(row).collect(),
        }
    }
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &JobsArgs) -> Result<(), Failure> {
    let since = args.since.as_deref();
    let since = since.map(|since| moment(since, SystemTime::now()));
    let since = since.transpose();
    let since = since.map_err(|invalid| Failure::invalid(WHAT, invalid))?;
    let results = args
        .result
        .iter()
        .map(|result| api::JobResult::from(*result).into());
    let client = daemon::connect(output, socket).await?;
    let runners = runners::list(&client).await?;
    let mut names = vec![];
    for name in &args.names {
        // One that is neither may be a runner that was removed.
        let is_runner = runners.iter().any(|runner| runner.name == *name);
        match runners::of_pool(&runners, name) {
            pool if !is_runner && !pool.is_empty() => {
                names.extend(pool.iter().map(|runner| runner.name.clone()));
            }
            _ => names.push(name.clone()),
        }
    }
    let request = ListJobsRequest {
        runners: names.clone(),
        since,
        results: results.collect(),
    };
    // One that cannot be a runner's name is not one that was removed either.
    for name in names.iter().filter(|name| RunnerName::parse(name).is_err()) {
        runners::named(&runners, name)?;
    }

    let mut daemon = RunnersServiceClient::new(client.channel.clone());
    let refused = |status| daemon::failure(WHAT, &status);
    let mut answers = daemon
        .list_jobs(request)
        .await
        .map_err(refused)?
        .into_inner();
    let now = SystemTime::now();
    let mut jobs = vec![];
    loop {
        let answer = tokio::time::timeout(PATIENCE, answers.message()).await;
        let answer = answer.map_err(|_| daemon::no_answer(WHAT, PATIENCE))?;
        let Some(answer) = answer.map_err(refused)? else {
            break;
        };
        jobs.extend(answer.jobs.into_iter().map(|job| Job::new(job, now)));
    }
    // A runner that was removed has a history, and one that never was has none.
    for name in &names {
        if !jobs.iter().any(|job| job.runner == *name) {
            runners::named(&runners, name)?;
        }
    }
    let jobs = Jobs { jobs };
    if jobs.jobs.is_empty() {
        let all = args.names.is_empty() && args.since.is_none() && args.result.is_empty();
        let nothing = match all {
            true => "No runner has run a job in the last 90 days.",
            false => "There is no such job. `fartlek jobs` shows them all.",
        };
        return output.outcome(&args.output, &jobs, nothing);
    }
    output.result(&args.output, &jobs)
}
