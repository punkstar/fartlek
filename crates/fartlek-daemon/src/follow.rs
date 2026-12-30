//! Streams that go on until there is nothing more to tell.

use std::time::Duration;

use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;

use crate::hub::{Change, End, Subscription};
use crate::problem::Problem;
use crate::socket::Peer;

/// How long a client that is not reading gets to take the reason why its stream ends.
pub const LAST_WORD: Duration = Duration::from_secs(5);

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
///
/// A client that fell behind and does not even take the error is cut off at the socket. The
/// stream cannot end otherwise: its end waits behind what the client does not read (DMN-51).
pub fn follow<T: Send + 'static>(
    what: &'static str,
    peer: Option<Peer>,
    first: impl Iterator<Item = Tell<T>> + Send + 'static,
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
            let mut first = first;
            loop {
                let next = match first.next() {
                    Some(next) => next,
                    None => match changes.recv().await {
                        Some(change) => tell(change),
                        // `end` says why there are no more.
                        None => std::future::pending().await,
                    },
                };
                match next {
                    Tell::Nothing => {}
                    Tell::This(message) => to_client.send(Ok(message)).await?,
                    Tell::Last(message) => return to_client.send(Ok(message)).await,
                }
            }
        };
        let end = tokio::select! {
            biased;
            _ = telling => return,
            () = to_client.closed() => return,
            end = end => end,
        };
        let (problem, peer) = match end {
            Ok(End::FellBehind) => (Problem::FellBehind, peer),
            // Every connection is about to be closed.
            Ok(End::Stopping) | Err(_) => (Problem::Stopping, None),
        };
        let last_word = async {
            let _ = to_client.send(Err(problem.status(what))).await;
            to_client.closed().await;
        };
        if tokio::time::timeout(LAST_WORD, last_word).await.is_err()
            && let Some(peer) = peer
        {
            tracing::warn!(
                uid = peer.uid,
                "Disconnected a client that stopped reading."
            );
            peer.hang_up();
        }
    });
    ReceiverStream::new(messages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fartlek_api::daemon::v1::{Error, Reason};
    use tokio::sync::oneshot;
    use tokio_stream::StreamExt;

    /// Sends one message, then ends the subscription, and returns the error the client reads.
    async fn end_with(why: End) -> Reason {
        let (_queue, changes) = mpsc::channel(1);
        let (end, has_ended) = oneshot::channel();
        let subscription = Subscription {
            storage: None,
            operations: vec![],
            accounts: vec![],
            runners: vec![],
            changes,
            end: has_ended,
        };
        let first = [Tell::This("now")].into_iter();
        let mut stream = follow("watch", None, first, subscription, |_| Tell::Nothing);
        assert_eq!(stream.next().await.unwrap().unwrap(), "now");
        end.send(why).unwrap();
        let error = stream.next().await.unwrap().unwrap_err();
        assert!(stream.next().await.is_none());
        Error::from_status(&error).unwrap().reason()
    }

    #[tokio::test]
    async fn dmn_51_a_client_that_reads_again_in_time_is_told_that_it_fell_behind() {
        assert_eq!(end_with(End::FellBehind).await, Reason::FellBehind);
    }

    #[tokio::test]
    async fn a_client_is_told_that_the_daemon_is_stopping() {
        assert_eq!(end_with(End::Stopping).await, Reason::DaemonStopping);
    }
}
