//! Starting an operation and seeing it through (CLI-40, CLI-41).
//!
//! A command that starts one flattens [`WaitArgs`] and [`ResultArgs`] into its arguments and
//! ends with [`run`].

use std::collections::VecDeque;
use std::time::Duration;

use clap::Args;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{Operation, OperationState, Reason, Step, WatchOperationRequest};
use fartlek_core::runner::AT_ONCE;
use serde::Serialize;
use tokio::signal::unix::{Signal, SignalKind, signal};
use tonic::Status;

use crate::checklist::Checklist;
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::output::{Output, Report, ResultArgs};
use crate::table::{Cell, Column, Table};

/// How long the daemon gets to say that an operation has started.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Args, Default)]
pub struct WaitArgs {
    /// Return as soon as the operation has started, and print its number.
    #[arg(long)]
    no_wait: bool,
}

/// Ctrl-C, from the moment this is made. Until then it ends the program at once.
pub struct Interrupt(Signal);

impl Interrupt {
    pub fn listen() -> Result<Self, Failure> {
        let interrupt = signal(SignalKind::interrupt()).map_err(|error| Failure {
            exit: Exit::CommandFailed,
            what: "listen for Ctrl-C".to_owned(),
            why: format!("the system refused: {error}"),
            next: "Close some programs, then run the command again.".to_owned(),
        })?;
        Ok(Self(interrupt))
    }

    /// Waits for it.
    pub async fn pressed(&mut self) {
        self.0.recv().await;
    }
}

/// Starts an operation, follows it to its end and prints its result. With `--no-wait` it
/// prints its number instead.
///
/// `start` is the call that starts it and gives its number. `what` completes "Could not …".
pub async fn run(
    output: &Output,
    client: &Client,
    wait: &WaitArgs,
    result: &ResultArgs,
    what: &str,
    start: impl Future<Output = Result<u64, Status>>,
) -> Result<(), Failure> {
    // First, so that Ctrl-C never leaves someone not knowing that an operation started.
    let interrupt = Interrupt::listen()?;
    let id = started(what.to_owned(), start).await?;
    if wait.no_wait {
        return output.answer(result, &Started { operation: id }, &id.to_string());
    }
    see_through(output, client, result, id, interrupt).await
}

/// The same for a command that does one thing to each of several runners. They all start before
/// the first one is followed, so nothing waits for another. One that fails does not stop the
/// others.
///
/// `starts` has what starts each and gives its number, such as [`started`]. `verb` is what is done
/// to a runner.
pub async fn run_each<S>(
    output: &Output,
    client: &Client,
    wait: &WaitArgs,
    result: &ResultArgs,
    verb: &str,
    starts: impl Iterator<Item = S>,
) -> Result<(), Failure>
where
    S: Future<Output = Result<u64, Failure>>,
{
    let batch = Batch::start(verb, starts).await?;
    batch.see_through(output, client, wait, result, None).await
}

/// The same for operations that are each given a token, which is asked for just before it is used
/// (GH-23). The daemon works on no more than [`AT_ONCE`] at a time (RUN-92), so no more than that are
/// started before one has ended, and no token waits for its turn. With `--no-wait` they all start.
pub async fn run_each_with_token<S>(
    output: &Output,
    client: &Client,
    wait: &WaitArgs,
    result: &ResultArgs,
    verb: &str,
    starts: impl Iterator<Item = S>,
) -> Result<(), Failure>
where
    S: Future<Output = Result<u64, Failure>>,
{
    let mut batch = Batch::new(verb)?;
    for start in starts {
        if !wait.no_wait && batch.ids.len() >= AT_ONCE {
            let followed = batch.follow_first(output, client).await;
            followed.map_err(|failure| match failure.exit {
                Exit::Interrupted => stopped_before_all(verb),
                _ => failure,
            })?;
        }
        batch.start_one(start).await?;
    }
    batch.see_through(output, client, wait, result, None).await
}

/// Ends a command for several runners that has nothing to do to any. `why` is whole sentences.
pub fn nothing_to_do(output: &Output, result: &ResultArgs, why: &str) -> Result<(), Failure> {
    let nothing = Several::<Ended> {
        operations: vec![],
        left_on_github: None,
    };
    output.outcome(result, &nothing, why)
}

/// Operations that were started together.
pub struct Batch<'a> {
    verb: &'a str,
    /// The ones that were not followed to their end yet.
    ids: VecDeque<u64>,
    ended: Vec<Operation>,
    failures: Vec<Failure>,
    interrupt: Interrupt,
}

/// A registration that a removal leaves on GitHub (RUN-63).
#[derive(Serialize)]
pub struct LeftOnGithub {
    pub runner: String,
    pub target: String,
    /// Where it can be removed.
    pub url: String,
    /// The label by which it can be told from another runner with the same name.
    pub mark: String,
}

impl<'a> Batch<'a> {
    /// The first half of [`run_each`].
    pub async fn start<S>(verb: &'a str, starts: impl Iterator<Item = S>) -> Result<Self, Failure>
    where
        S: Future<Output = Result<u64, Failure>>,
    {
        let mut this = Self::new(verb)?;
        for start in starts {
            this.start_one(start).await?;
        }
        Ok(this)
    }

    fn new(verb: &'a str) -> Result<Self, Failure> {
        Ok(Self {
            verb,
            ids: VecDeque::new(),
            ended: vec![],
            failures: vec![],
            interrupt: Interrupt::listen()?,
        })
    }

    /// Starts one more. That it cannot be started is no reason not to go on with the others.
    async fn start_one(
        &mut self,
        start: impl Future<Output = Result<u64, Failure>>,
    ) -> Result<(), Failure> {
        let started = tokio::select! {
            biased;
            _ = self.interrupt.0.recv() => return Err(stopped_starting(self.verb)),
            started = start => started,
        };
        match started {
            Ok(id) => self.ids.push_back(id),
            Err(failure) => self.failures.push(failure),
        }
        Ok(())
    }

    /// Follows the one that started first to its end.
    async fn follow_first(&mut self, output: &Output, client: &Client) -> Result<(), Failure> {
        if let Some(id) = self.ids.pop_front() {
            let ended = follow_until(output, client, id, &mut self.interrupt).await?;
            self.ended.push(ended);
        }
        Ok(())
    }

    pub fn has_started(&self) -> bool {
        !self.ids.is_empty() || !self.ended.is_empty()
    }

    /// The second half. `left_on_github` is only for a command that can leave something there.
    pub async fn see_through(
        mut self,
        output: &Output,
        client: &Client,
        wait: &WaitArgs,
        result: &ResultArgs,
        left_on_github: Option<Vec<LeftOnGithub>>,
    ) -> Result<(), Failure> {
        let count = self.ids.len() + self.ended.len() + self.failures.len();
        while !wait.no_wait && !self.ids.is_empty() {
            self.follow_first(output, client).await?;
        }
        let Self {
            verb,
            ids,
            ended,
            mut failures,
            ..
        } = self;
        if wait.no_wait {
            let operations = ids.iter().map(|id| Started { operation: *id }).collect();
            let lines: Vec<_> = ids.iter().map(u64::to_string).collect();
            if !ids.is_empty() || result.is_json() {
                let report = Several {
                    operations,
                    left_on_github,
                };
                output.answer(result, &report, &lines.join("\n"))?;
            }
        } else {
            let mut operations = vec![];
            for ended in ended {
                operations.push(Ended::from(&ended));
                if ended.state() != OperationState::Succeeded {
                    failures.push(daemon::failure_from(ended.error.unwrap_or_default()));
                }
            }
            let succeeded = |ended: &Ended| ended.error.is_none();
            if operations.iter().any(succeeded) || result.is_json() {
                let report = Several {
                    operations,
                    left_on_github,
                };
                output.page(result, &report, |stream| {
                    let mut page = report.table().render(stream);
                    if count > 1 {
                        let failed = failures.len();
                        page += &format!("\n{}\n", tally(done(verb), count - failed, failed));
                    }
                    page
                })?;
            }
        }

        all_done(output, verb, count, failures)
    }
}

/// What was done to several runners, in one line: `3 added, 1 failed.`
pub fn tally(done: &str, succeeded: usize, failed: usize) -> String {
    match failed {
        0 => format!("{succeeded} {done}."),
        _ => format!("{succeeded} {done}, {failed} failed."),
    }
}

/// `added` for `add`.
fn done(verb: &str) -> &'static str {
    match verb {
        "add" => "added",
        "start" => "started",
        "stop" => "stopped",
        "restart" => "restarted",
        "remove" => "removed",
        "repair" => "repaired",
        _ => "done",
    }
}

/// Ends a command that did `verb` to `count` runners, of which these failed (CLI-15).
pub fn all_done(
    output: &Output,
    verb: &str,
    count: usize,
    mut failures: Vec<Failure>,
) -> Result<(), Failure> {
    let failed = failures.len();
    match failures.pop() {
        None => Ok(()),
        Some(only) if count == 1 => Err(only),
        Some(last) => {
            for failure in failures.iter().chain([&last]) {
                output.fail(failure);
            }
            Err(Failure {
                exit: match failed < count {
                    true => Exit::SomeFailed,
                    false => Exit::CommandFailed,
                },
                what: format!("{verb} {failed} of {count} runners"),
                why: "of what is said above".to_owned(),
                next: "Run `fartlek status <name>` to see how a runner is now.".to_owned(),
            })
        }
    }
}

/// Makes the call that starts an operation, and returns its number. `what` completes "Could not …".
pub async fn started(
    what: String,
    start: impl Future<Output = Result<u64, Status>>,
) -> Result<u64, Failure> {
    let started = tokio::time::timeout(PATIENCE, start).await;
    let started = started.map_err(|_| daemon::no_answer(&what, PATIENCE))?;
    started.map_err(|status| daemon::failure(&what, &status))
}

/// Follows an operation to its end and prints its result.
pub async fn see_through(
    output: &Output,
    client: &Client,
    result: &ResultArgs,
    id: u64,
    mut interrupt: Interrupt,
) -> Result<(), Failure> {
    let ended = follow_until(output, client, id, &mut interrupt).await?;
    let report = Ended::from(&ended);
    if ended.state() == OperationState::Succeeded {
        return output.result(result, &report);
    }
    if result.is_json() {
        output.result(result, &report)?;
    }
    Err(daemon::failure_from(ended.error.unwrap_or_default()))
}

/// Follows an operation to its end, or until Ctrl-C.
async fn follow_until(
    output: &Output,
    client: &Client,
    id: u64,
    interrupt: &mut Interrupt,
) -> Result<Operation, Failure> {
    tokio::select! {
        biased;
        _ = interrupt.0.recv() => Err(stopped_following(id)),
        ended = follow(output, client, id) => ended,
    }
}

/// Shows an operation's steps as they happen, until it has ended.
pub async fn follow(output: &Output, client: &Client, id: u64) -> Result<Operation, Failure> {
    let mut checklist = Checklist::new(output);
    let mut daemon = DaemonServiceClient::new(client.channel.clone());
    let what = format!("follow operation {id} to its end");
    loop {
        let request = WatchOperationRequest { operation_id: id };
        let answers = daemon.watch_operation(request).await;
        let mut answers = answers
            .map_err(|status| daemon::failure(&what, &status))?
            .into_inner();
        let status = loop {
            let answer = tokio::select! {
                answer = answers.message() => answer,
                () = checklist.turn() => continue,
            };
            match answer.map(|answer| answer.and_then(|answer| answer.operation)) {
                Ok(Some(operation)) => {
                    let ended = operation.finished_at.is_some();
                    checklist.show(operation.clone());
                    if ended {
                        return Ok(operation);
                    }
                }
                Ok(None) => break None,
                Err(status) => break Some(status),
            }
        };
        let reason = status.as_ref().and_then(daemon::reason);
        // Asking again starts with how it is now, so nothing is missed.
        if reason != Some(Reason::FellBehind) {
            return Err(Failure {
                exit: Exit::DaemonUnreachable,
                what,
                why: match reason {
                    Some(Reason::DaemonStopping) => "the daemon stopped",
                    _ => "the connection to the daemon was lost",
                }
                .to_owned(),
                next: format!(
                    "The daemon goes on with the operation when it runs again. Then see it \
                     with `fartlek follow {id}`."
                ),
            });
        }
    }
}

fn stopped_starting(verb: &str) -> Failure {
    Failure {
        exit: Exit::Interrupted,
        what: format!("{verb} what you named"),
        why: "you interrupted it".to_owned(),
        next: "What had started by then goes on. Run `fartlek ls` to see how the runners are, and \
               the command again to finish."
            .to_owned(),
    }
}

fn stopped_before_all(verb: &str) -> Failure {
    Failure {
        exit: Exit::Interrupted,
        what: format!("{verb} all of them"),
        why: "you interrupted it".to_owned(),
        next:
            "The ones that had started go on, and the others were not begun. Run `fartlek ls` to \
               see which there are."
                .to_owned(),
    }
}

fn stopped_following(id: u64) -> Failure {
    Failure {
        exit: Exit::Interrupted,
        what: format!("follow operation {id} to its end"),
        why: "you stopped following it".to_owned(),
        next: format!(
            "The operation itself was not cancelled and goes on. See it again with \
             `fartlek follow {id}`."
        ),
    }
}

#[derive(Serialize)]
struct Started {
    operation: u64,
}

/// What a command prints that takes several names, also if it was given one.
#[derive(Serialize)]
struct Several<T> {
    operations: Vec<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    left_on_github: Option<Vec<LeftOnGithub>>,
}

/// An operation that has ended.
#[derive(Serialize)]
struct Ended {
    operation: u64,
    what: String,
    state: String,
    steps: Vec<EndedStep>,
    /// The name of the step that failed, or `null`.
    failed_step: Option<String>,
    /// `null` when it succeeded.
    error: Option<Why>,
    started_at: Option<String>,
    finished_at: Option<String>,
}

#[derive(Serialize)]
struct EndedStep {
    name: String,
    title: String,
    state: String,
}

#[derive(Serialize)]
struct Why {
    reason: String,
    why: String,
    next: String,
}

impl From<&Operation> for Ended {
    fn from(operation: &Operation) -> Self {
        let step = |step: &Step| EndedStep {
            name: step.name.clone(),
            title: step.title.clone(),
            state: word(step.state().as_str_name(), "STEP_STATE_"),
        };
        let failed_step = &operation.failed_step;
        Self {
            operation: operation.id,
            what: operation.what.clone(),
            state: word(operation.state().as_str_name(), "OPERATION_STATE_"),
            steps: operation.steps.iter().map(step).collect(),
            failed_step: (!failed_step.is_empty()).then(|| failed_step.clone()),
            error: operation.error.as_ref().map(|error| Why {
                reason: word(error.reason().as_str_name(), "REASON_"),
                why: error.why.clone(),
                next: error.next.clone(),
            }),
            started_at: operation.started_at.map(|time| time.to_string()),
            finished_at: operation.finished_at.map(|time| time.to_string()),
        }
    }
}

/// `succeeded` for `OPERATION_STATE_SUCCEEDED`.
fn word(name: &str, prefix: &str) -> String {
    name.trim_start_matches(prefix).to_lowercase()
}

impl Ended {
    fn row(&self) -> [Cell; 3] {
        [
            Cell::new(self.operation.to_string()),
            Cell::new(&self.state),
            Cell::new(&self.what),
        ]
    }
}

fn table(rows: Vec<[Cell; 3]>) -> Table<3> {
    Table {
        columns: [
            Column::new("OPERATION", 3),
            Column::new("STATE", 2),
            Column::new("WHAT", 1),
        ],
        rows,
    }
}

impl Report<3> for Ended {
    fn table(&self) -> Table<3> {
        table(vec![self.row()])
    }
}

impl Report<3> for Several<Ended> {
    fn table(&self) -> Table<3> {
        table(self.operations.iter().map(Ended::row).collect())
    }
}
