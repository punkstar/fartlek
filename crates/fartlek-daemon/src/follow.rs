//! Streams that go on until there is nothing more to tell.

use std::time::Duration;

use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;

use crate::operations::{Change, End, Subscription};
use crate::problem::Problem;

/// How long a client that is not reading gets to take the reason why its stream ends.
const LAST_WORD: Duration = Duration::from_secs(1);

pub type Messages<T> = ReceiverStream<Result<T, Status>>;

/// What a change means for one stream.
pub enum Tell<T> {
    Nothing,
    This(T),
    /// This, and then the stream is over.
    Last(T),
}

/// Sends what `first` says, and then what `tell` makes of each change.
///
/// The stream also ends, with an error, when the daemon stops, so that watching does not
/// keep it from stopping. `what` completes "Could not …".
pub fn follow<T: Send + 'static>(
    what: &'static str,
    first: Tell<T>,
    subscription: Subscription,
    mut tell: impl FnMut(Change) -> Tell<T> + Send + 'static,
) -> Messages<T> {
    let Subscription {
        mut changes, end, ..
    } = subscription;
    // Small, because what waits for the client waits in the subscription.
    let (to_client, messages) = mpsc::channel(1);
    tokio::spawn(async move {
        let telling = async {
            let mut next = first;
            loop {
                match next {
                    Tell::Nothing => {}
                    Tell::This(message) => to_client.send(Ok(message)).await?,
                    Tell::Last(message) => return to_client.send(Ok(message)).await,
                }
                next = match changes.recv().await {
                    Some(change) => tell(change),
                    // `end` says why there are no more.
                    None => std::future::pending().await,
                };
            }
        };
        let end = tokio::select! {
            biased;
            _ = telling => return,
            () = to_client.closed() => return,
            end = end => end,
        };
        let problem = match end {
            Ok(End::FellBehind) => Problem::FellBehind,
            Ok(End::Stopping) | Err(_) => Problem::Stopping,
        };
        let _ = to_client
            .send_timeout(Err(problem.status(what)), LAST_WORD)
            .await;
    });
    ReceiverStream::new(messages)
}
