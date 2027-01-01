//! What the interface needs from the program it is part of, and following the daemon with it.

use std::cell::RefCell;
use std::time::Duration;

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::watch_response::Event;
use fartlek_api::daemon::v1::{Error, GetInfoResponse, Reason, WatchRequest};
use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::sync::mpsc::{Sender, UnboundedReceiver};
use tokio::sync::watch;
use tonic::Status;
use tonic::transport::Channel;

use crate::wishes::{Wishes, serve};
use crate::{Begun, Checked, Errand, Findings, Message, SignIn, Targets, TokenPage, Trouble};

/// How long to wait before looking again for a daemon that could not be reached.
pub const AGAIN: Duration = Duration::from_secs(1);

/// How long to wait before asking GitHub again who the person is.
const STILL_SIGNED_IN: Duration = Duration::from_secs(10 * 60);
/// The same while nobody is signed in.
const SIGNED_IN_NOW: Duration = Duration::from_secs(30);

/// The rest of the program. The CLI has all of this already, with the same words for what goes wrong,
/// so it is handed in.
#[tonic::async_trait(?Send)]
pub trait Outside {
    /// Connects to the daemon and asks who it is. This prints nothing.
    async fn reach(&self) -> Result<Reached, Trouble>;

    /// Asks GitHub who the person is. Like everything a client of a simulated daemon asks GitHub, this
    /// goes to the fake one.
    async fn sign_in(&self, daemon: &Reached) -> SignIn;

    /// Runs an errand, and says what it began. This always comes to an end, also when the daemon goes away meanwhile.
    async fn run_errand(&self, daemon: &Reached, errand: &Errand) -> Result<Begun, Trouble>;

    /// Looks at these runners, here and on GitHub, and says for each what removing it means, step by step.
    /// Each step can be read after "This will". A job that is running is not among them.
    async fn look_at_removal(
        &self,
        daemon: &Reached,
        runners: &[String],
    ) -> Result<Vec<Vec<String>>, Trouble>;

    /// Looks at these runners in the same way, and says for each what repairing it means. Among several, one
    /// that needs no repair has no steps. Alone, it is a trouble.
    async fn look_at_repair(
        &self,
        daemon: &Reached,
        runners: &[String],
    ) -> Result<Vec<Vec<String>>, Trouble>;

    /// Asks GitHub what the person can add runners for: the repository that was pushed to last first.
    async fn targets(&self, daemon: &Reached) -> Result<Targets, Trouble>;

    /// Makes sure that the person can add runners for this.
    async fn check_target(&self, daemon: &Reached, target: &str) -> Result<Checked, Trouble>;

    /// Makes sure that the person can save a token for these repositories, and says how to make one. With
    /// `org` it is for the runners of the organisation that owns them.
    async fn token_page(
        &self,
        daemon: &Reached,
        repositories: &[String],
        org: bool,
    ) -> Result<TokenPage, Trouble>;

    /// Opens a page in the person's browser. Returns whether that worked.
    async fn open(&self, address: &str) -> bool;

    /// Looks for what is wrong with the machine, as `fartlek doctor` does.
    async fn check_machine(&self, daemon: &Reached) -> Result<Findings, Trouble>;

    /// Says what a call that failed means. `what` completes "Could not …".
    fn explain(&self, what: &str, status: &Status) -> Trouble;
}

/// A daemon that answers, and answers this user.
#[derive(Clone)]
pub struct Reached {
    pub info: GetInfoResponse,
    pub channel: Channel,
    /// What to do if its version is not this program's (DMN-61). A whole sentence.
    pub update: Option<String>,
}

/// How listening to the daemon ended.
enum End {
    /// Nobody wants to hear any more.
    NotWanted,
    /// The daemon went away after it had said how everything is.
    Gone,
    /// It never said that.
    Refused(Trouble),
}

/// What the interface wants to know at the moment.
pub struct Wanted {
    pub wishes: watch::Receiver<Wishes>,
    /// The number of a checkup of the machine.
    pub checkup: watch::Receiver<Option<u64>>,
}

/// Tells everything the daemon says, for as long as somebody listens. If the daemon is not there, or
/// goes away, it looks for it until it is (TUI-25). While it is there, it is also asked what is wished for.
///
/// Errands do not depend on that. One that has begun is seen through to its end, because half of it may
/// have happened when the daemon goes away, and only the errand can say which half.
pub async fn follow(
    outside: &dyn Outside,
    tell: Sender<Message>,
    wanted: Wanted,
    errands: UnboundedReceiver<Errand>,
) {
    let daemon = RefCell::new(None);
    tokio::select! {
        () = listen_for_ever(outside, &tell, wanted, &daemon) => {}
        () = run_errands(outside, &tell, errands, &daemon) => {}
    }
}

/// How many errands are on their way at once. The others wait.
const ERRANDS: usize = 4;

/// Runs errands with the daemon that was reached last, for as long as somebody listens.
async fn run_errands(
    outside: &dyn Outside,
    tell: &Sender<Message>,
    mut errands: UnboundedReceiver<Errand>,
    daemon: &RefCell<Option<Reached>>,
) {
    let run = async |errand: Errand| {
        let daemon = daemon.borrow().clone();
        let answer = match daemon {
            Some(daemon) => outside.run_errand(&daemon, &errand).await,
            // Nobody can ask for anything before there was a daemon.
            None => Err(Trouble::default()),
        };
        let errand = errand.number;
        Message::CameBack { errand, answer }
    };
    let mut running = FuturesUnordered::new();
    loop {
        tokio::select! {
            Some(message) = running.next() => if tell.send(message).await.is_err() {
                return;
            },
            Some(errand) = errands.recv(), if running.len() < ERRANDS => running.push(run(errand)),
            // Nothing is on its way, and nothing more comes.
            else => std::future::pending().await,
        }
    }
}

async fn listen_for_ever(
    outside: &dyn Outside,
    tell: &Sender<Message>,
    wanted: Wanted,
    daemon: &RefCell<Option<Reached>>,
) {
    loop {
        let trouble = match outside.reach().await {
            Err(trouble) => trouble,
            Ok(reached) => {
                daemon.replace(Some(reached.clone()));
                let message = Message::Reached {
                    info: Box::new(reached.info.clone()),
                    update: reached.update.clone(),
                };
                if tell.send(message).await.is_err() {
                    return;
                }
                let end = tokio::select! {
                    end = listen(outside, reached.channel.clone(), tell) => end,
                    () = ask_github(outside, &reached, tell) => return,
                    () = serve(outside, &reached, &wanted.wishes, tell) => return,
                    () = check_machine(outside, &reached, wanted.checkup.clone(), tell) => return,
                };
                match end {
                    End::NotWanted => return,
                    End::Refused(trouble) => trouble,
                    End::Gone => {
                        if tell.send(Message::Lost).await.is_err() {
                            return;
                        }
                        // At once, because then it can say why.
                        continue;
                    }
                }
            }
        };
        if tell.send(Message::Unreachable(trouble)).await.is_err() {
            return;
        }
        tokio::time::sleep(AGAIN).await;
    }
}

/// Tells who the person is on GitHub, for as long as somebody listens. A token can expire while the screen
/// is open, and a person can sign in meanwhile.
async fn ask_github(outside: &dyn Outside, daemon: &Reached, tell: &Sender<Message>) {
    loop {
        let sign_in = outside.sign_in(daemon).await;
        let again = match sign_in {
            SignIn::As(_) => STILL_SIGNED_IN,
            SignIn::Missing(_) | SignIn::Unclear(_) => SIGNED_IN_NOW,
        };
        if tell.send(Message::SignIn(sign_in)).await.is_err() {
            return;
        }
        tokio::time::sleep(again).await;
    }
}

/// Looks for what is wrong with the machine, once for each checkup that is wanted.
async fn check_machine(
    outside: &dyn Outside,
    daemon: &Reached,
    mut wanted: watch::Receiver<Option<u64>>,
    tell: &Sender<Message>,
) {
    let mut last = None;
    loop {
        let next = wanted.wait_for(|turn| turn.is_some() && *turn != last);
        let Some(turn) = next.await.ok().and_then(|turn| *turn) else {
            return;
        };
        last = Some(turn);
        let found = outside.check_machine(daemon).await;
        if tell.send(Message::Found { turn, found }).await.is_err() {
            return;
        }
    }
}

/// Tells what the daemon says until that ends.
async fn listen(outside: &dyn Outside, channel: Channel, tell: &Sender<Message>) -> End {
    let mut daemon = DaemonServiceClient::new(channel);
    let mut complete = false;
    loop {
        let status = match daemon.watch(WatchRequest {}).await {
            Err(status) => status,
            Ok(answers) => {
                let mut answers = answers.into_inner();
                loop {
                    match answers.message().await {
                        Ok(Some(said)) => {
                            complete |= matches!(said.event, Some(Event::SnapshotComplete(_)));
                            // This waits while the screen is busy. The daemon does not, and says so
                            // if that goes on for too long (DMN-51).
                            if tell.send(Message::Heard(Box::new(said))).await.is_err() {
                                return End::NotWanted;
                            }
                        }
                        Ok(None) => break Status::unavailable("it stopped answering"),
                        Err(status) => break status,
                    }
                }
            }
        };
        let reason = Error::from_status(&status).map(|error| error.reason());
        if reason == Some(Reason::FellBehind) {
            if tell.send(Message::FellBehind).await.is_err() {
                return End::NotWanted;
            }
        } else if complete {
            return End::Gone;
        } else {
            return End::Refused(outside.explain("follow what the daemon does", &status));
        }
    }
}

#[cfg(test)]
mod tests;
