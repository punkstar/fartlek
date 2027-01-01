//! What a view wants to know of the daemon that the daemon does not say by itself.
//!
//! A view says what it wishes for, for as long as it does. Whenever that changes, whoever talks to the
//! daemon drops what it was asked before, and asks for the new. So nothing goes on for a view that is
//! closed, and after the daemon was away everything is asked again.

use std::pin::pin;
use std::time::SystemTime;

use fartlek_api::daemon::v1::{Error, Reason};
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{Job, ListJobsRequest, ReadLogRequest, ReadLogResponse};
use tokio::sync::mpsc::Sender;
use tokio::sync::watch::Receiver;
use tonic::Status;
use tonic::transport::Channel;

use crate::outside::{AGAIN, Outside, Reached};
use crate::{Checked, Message, Targets, TokenPage, Trouble};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    /// The jobs of a runner, once.
    Jobs {
        runner: String,
        /// The ones that started then or later. Without it, all of them.
        since: Option<SystemTime>,
        /// Tells a wish from an earlier one for the same.
        turn: u64,
    },
    /// The log of a runner, for as long as the runner is there.
    Log {
        runner: String,
        /// The runner's own, so that another one with its name is another wish.
        mark: String,
        /// How many lines to start with at most, the last that there are.
        lines: u64,
    },
    /// What it means to remove these runners, once. GitHub is asked about each.
    Removal {
        runners: Vec<String>,
        /// Tells a wish from an earlier one for the same.
        turn: u64,
    },
    /// What it means to repair these runners, once. GitHub is asked about each.
    Repair { runners: Vec<String> },
    /// What the person can add runners for, once.
    Targets { turn: u64 },
    /// Whether the person can add runners for this, once.
    Target { target: String, turn: u64 },
    /// What a token of the fallback action for these repositories takes, once.
    TokenPage {
        repositories: Vec<String>,
        /// Whether their runners belong to the organisation.
        org: bool,
    },
    /// That the browser opens this page, once.
    Open { address: String, turn: u64 },
}

/// What a view wishes for, at most one of each kind: the jobs, the log, and something of GitHub. Asking for
/// one does not end the others.
pub type Wishes = [Option<Wish>; 3];

#[derive(Clone, Debug)]
pub enum Answer {
    /// The one that started last is first.
    Jobs(Vec<Job>),
    /// The log is there. What it says comes next, from the beginning.
    LogBegins,
    /// More of the log.
    Log(ReadLogResponse),
    /// The runner was removed, and its log with it.
    LogEnds,
    /// For each runner, what removing it means, step by step.
    Removal(Vec<Vec<String>>),
    /// For each runner, what repairing it means, step by step. Nothing for one that needs no repair.
    Repair(Vec<Vec<String>>),
    Targets(Targets),
    /// The person can.
    Checked(Checked),
    TokenPage(TokenPage),
    /// Whether the browser opened the page.
    Opened(bool),
    /// It did not work. It is tried again, unless GitHub was asked.
    Trouble(Trouble),
}

/// Asks the daemon for whatever is wished for, for as long as somebody listens.
pub async fn serve(
    outside: &dyn Outside,
    daemon: &Reached,
    wishes: &Receiver<Wishes>,
    tell: &Sender<Message>,
) {
    let serve = |kind| serve_kind(outside, daemon, kind, wishes.clone(), tell);
    tokio::join!(serve(0), serve(1), serve(2));
}

async fn serve_kind(
    outside: &dyn Outside,
    daemon: &Reached,
    kind: usize,
    mut wishes: Receiver<Wishes>,
    tell: &Sender<Message>,
) {
    loop {
        let wish = wishes.borrow_and_update()[kind].clone();
        let mut granting = pin!(async {
            if let Some(wish) = &wish {
                grant(outside, daemon, wish, tell).await;
            }
            std::future::pending::<()>().await;
        });
        let is_other = |wishes: &Wishes| wishes[kind] != wish;
        tokio::select! {
            changed = wishes.wait_for(is_other) => if changed.is_err() { return },
            () = &mut granting => {}
        }
    }
}

/// Returns once the wish is granted.
async fn grant(outside: &dyn Outside, daemon: &Reached, wish: &Wish, tell: &Sender<Message>) {
    let say = async |answer| {
        let wish = wish.clone();
        // If nobody listens any more, this ends together with everything else.
        let _ = tell.send(Message::Answered { wish, answer }).await;
    };
    let channel = &daemon.channel;
    loop {
        let (what, status) = match wish {
            Wish::Targets { .. } => {
                let found = outside.targets(daemon).await;
                return say(found.map_or_else(Answer::Trouble, Answer::Targets)).await;
            }
            Wish::Target { target, .. } => {
                let checked = outside.check_target(daemon, target).await;
                return say(checked.map_or_else(Answer::Trouble, Answer::Checked)).await;
            }
            // What is wrong with GitHub, or with who asks, does not pass in a second. The person asks again.
            Wish::Removal { runners, .. } => {
                let seen = outside.look_at_removal(daemon, runners).await;
                return say(seen.map_or_else(Answer::Trouble, Answer::Removal)).await;
            }
            Wish::Repair { runners } => {
                let seen = outside.look_at_repair(daemon, runners).await;
                return say(seen.map_or_else(Answer::Trouble, Answer::Repair)).await;
            }
            Wish::TokenPage { repositories, org } => {
                let page = outside.token_page(daemon, repositories, *org).await;
                return say(page.map_or_else(Answer::Trouble, Answer::TokenPage)).await;
            }
            Wish::Open { address, .. } => {
                return say(Answer::Opened(outside.open(address).await)).await;
            }
            Wish::Jobs { runner, since, .. } => match jobs(channel, runner, *since).await {
                Ok(jobs) => return say(Answer::Jobs(jobs)).await,
                Err(status) => (format!("list the jobs of `{runner}`"), status),
            },
            Wish::Log { runner, lines, .. } => match log(channel, runner, *lines, &say).await {
                Ok(()) => return say(Answer::LogEnds).await,
                Err(status) => (format!("read the log of `{runner}`"), status),
            },
        };
        say(Answer::Trouble(outside.explain(&what, &status))).await;
        tokio::time::sleep(AGAIN).await;
    }
}

async fn jobs(
    channel: &Channel,
    runner: &str,
    since: Option<SystemTime>,
) -> Result<Vec<Job>, Status> {
    let request = ListJobsRequest {
        runners: vec![runner.to_owned()],
        since: since.map(Into::into),
        ..Default::default()
    };
    let mut daemon = RunnersServiceClient::new(channel.clone());
    let mut answers = daemon.list_jobs(request).await?.into_inner();
    let mut jobs = vec![];
    while let Some(answer) = answers.message().await? {
        jobs.extend(answer.jobs);
    }
    Ok(jobs)
}

/// Says what is in a log, and then what comes, until the runner is removed. What the screen has no time
/// for waits at the daemon.
async fn log(
    channel: &Channel,
    runner: &str,
    lines: u64,
    say: &impl AsyncFn(Answer),
) -> Result<(), Status> {
    let is_gone = |status: &Status| {
        let error = Error::from_status(status);
        error.is_some_and(|error| error.reason() == Reason::NoSuchRunner)
    };
    let request = ReadLogRequest {
        name: runner.to_owned(),
        since: None,
        lines: Some(lines),
        follow: true,
    };
    let mut daemon = RunnersServiceClient::new(channel.clone());
    let mut answers = match daemon.read_log(request).await {
        Ok(answers) => answers.into_inner(),
        Err(status) if is_gone(&status) => return Ok(()),
        Err(status) => return Err(status),
    };
    say(Answer::LogBegins).await;
    while let Some(more) = answers.message().await? {
        say(Answer::Log(more)).await;
    }
    Ok(())
}
