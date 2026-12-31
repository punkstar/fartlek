use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;

use fartlek_core::Secret;
use fartlek_core::operation::{Failure, Plan, Reason};

/// One kind of operation: what its steps do.
///
/// A step can be stopped at any `await`, or by the daemon being killed, whether or not it
/// took effect. It is then run again, or undone. So every step and every undoing looks
/// before it acts, and does only what is missing (RUN-44).
#[tonic::async_trait]
pub trait Work: Send + Sync + 'static {
    /// The same each time it is asked, also after a restart.
    fn plan(&self) -> Plan;

    /// Does one step. It is given the secret only if the plan says that it needs it.
    async fn run(&self, step: &str, secret: Option<&Secret>) -> Result<(), Failure>;

    /// Whether a step does nothing but wait for something that can take hours, such as for a job to
    /// end. Then others go on meanwhile, however many wait (RUN-92).
    fn only_waits(&self, _step: &str) -> bool {
        false
    }

    /// Whether it begins at once, however many are at work on runners, and takes none of their places
    /// (RUN-92). Only for what is over quickly and what a person wants without delay.
    fn needs_no_place(&self) -> bool {
        false
    }

    /// Undoes one step, which may have been done, done in part, or not have started. An
    /// operation that failed because its secret was lost may have to leave more behind than
    /// one that failed by itself, so it is told why.
    ///
    /// The error completes "because …".
    async fn undo(&self, step: &str, because: &Failure) -> Result<(), String>;

    /// What a person is told to do when the operation cannot go on because its secret was lost
    /// (DMN-43), in whole sentences. `None` if it is enough to run the command again.
    fn after_lost_secret(&self) -> Option<String> {
        None
    }
}

/// Makes the work of an operation again from the request that was stored with it. `None` if
/// it makes no sense.
pub type Restore = Box<dyn Fn(&str) -> Option<Arc<dyn Work>> + Send + Sync>;

/// The kinds of operation this daemon knows, by the name in their plan.
pub type Kinds = HashMap<&'static str, Restore>;

/// Waits for a step. A panic in it is a failure like any other, so that the operation still
/// ends.
pub async fn guarded<T>(step: impl Future<Output = T>) -> Result<T, Failure> {
    let mut step = pin!(step);
    std::future::poll_fn(|context| {
        // After a panic the step is never polled again, so nobody sees what it left behind.
        match catch_unwind(AssertUnwindSafe(|| step.as_mut().poll(context))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(value)) => Poll::Ready(Ok(value)),
            Err(_) => Poll::Ready(Err(Failure {
                reason: Reason::Internal,
                why: "of a mistake in Fartlek's daemon".to_owned(),
                next: "Look in the daemon's log for the word \"panicked\", and report it at \
                       https://github.com/punkstar/fartlek/issues."
                    .to_owned(),
            })),
        }
    })
    .await
}
