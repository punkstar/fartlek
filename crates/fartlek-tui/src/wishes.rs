//! What a view wants to know of the daemon that the daemon does not say by itself.
//!
//! A view says what it wishes for, for as long as it does. Whenever that changes, whoever talks to the
//! daemon drops what it was asked before, and asks for the new. So nothing goes on for a view that is
//! closed, and after the daemon was away everything is asked again.

use std::time::SystemTime;

use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{Job, ListJobsRequest};
use tokio::sync::mpsc::Sender;
use tokio::sync::watch::Receiver;
use tonic::Status;
use tonic::transport::Channel;

use crate::outside::{AGAIN, Outside};
use crate::{Message, Trouble};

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
}

#[derive(Clone, Debug)]
pub enum Answer {
    /// The one that started last is first.
    Jobs(Vec<Job>),
    /// It did not work. It is tried again.
    Trouble(Trouble),
}

/// Asks the daemon for whatever is wished for, for as long as somebody listens.
pub async fn serve(
    outside: &dyn Outside,
    channel: &Channel,
    wishes: &mut Receiver<Option<Wish>>,
    tell: &Sender<Message>,
) {
    loop {
        let wish = wishes.borrow_and_update().clone();
        let granting = async {
            if let Some(wish) = &wish {
                grant(outside, channel, wish, tell).await;
            }
            std::future::pending::<()>().await;
        };
        tokio::select! {
            changed = wishes.changed() => if changed.is_err() { return },
            () = granting => {}
        }
    }
}

async fn grant(outside: &dyn Outside, channel: &Channel, wish: &Wish, tell: &Sender<Message>) {
    let say = async |answer| {
        let wish = wish.clone();
        // If nobody listens any more, this ends together with everything else.
        let _ = tell.send(Message::Answered { wish, answer }).await;
    };
    loop {
        let (what, status) = match wish {
            Wish::Jobs { runner, since, .. } => match jobs(channel, runner, *since).await {
                Ok(jobs) => return say(Answer::Jobs(jobs)).await,
                Err(status) => (format!("list the jobs of `{runner}`"), status),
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
