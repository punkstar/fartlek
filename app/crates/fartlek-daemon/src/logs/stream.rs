//! Sends a log to a client (RUN-71).

use std::io;
use std::time::Duration;

use fartlek_api::runners::v1 as api;
use fartlek_core::runner::log::Position;
use prost_types::Timestamp;
use tokio::sync::mpsc;
use tokio_stream::wrappers::ReceiverStream;
use tonic::Status;

use super::reader::{Next, Reader, piece};
use crate::follow::{LAST_WORD, Messages};
use crate::operations::Operations;
use crate::problem::Problem;

/// How often it looks whether there is more.
const LOOK_EVERY: Duration = Duration::from_millis(200);

/// What a client wants of a log.
pub struct Wanted {
    /// In milliseconds since 1970.
    pub since: Option<u64>,
    pub lines: Option<u64>,
    pub follow: bool,
}

/// Sends what is wanted of a log. If it is followed, that goes on until `is_there` says that its
/// runner is not there any more, or until the daemon stops.
///
/// What waits for a client that reads slowly waits in the log's files. Here is never more than two
/// parts of [`AT_ONCE`](super::reader::AT_ONCE).
///
/// `what` completes "Could not …".
pub fn read_log(
    what: String,
    reader: Reader,
    wanted: Wanted,
    operations: Operations,
    is_there: impl Fn() -> bool + Send + Sync + 'static,
) -> Messages<api::ReadLogResponse> {
    let (to_client, messages) = mpsc::channel(1);
    tokio::spawn(async move {
        let sending = operations.unless_stopping(send(&to_client, reader, wanted, is_there));
        let sent = tokio::select! {
            sent = sending => sent,
            () = to_client.closed() => return,
        };
        let problem = match sent {
            Some(Ok(())) => return,
            Some(Err(error)) => Problem::Log(error),
            None => Problem::Stopping,
        };
        let last_word = to_client.send(Err(problem.status(&what)));
        let _ = tokio::time::timeout(LAST_WORD, last_word).await;
    });
    ReceiverStream::new(messages)
}

async fn send(
    to_client: &mpsc::Sender<Result<api::ReadLogResponse, Status>>,
    reader: Reader,
    wanted: Wanted,
    is_there: impl Fn() -> bool,
) -> io::Result<()> {
    let Wanted {
        since,
        lines,
        follow,
    } = wanted;
    let start = move |reader: &Reader| Ok((reader.end()?, reader.start(since, lines)?));
    let (end, mut at) = on_files(&reader, start).await?;
    let mut missed = false;
    while follow || at < end {
        // Asked first, so that the last that it printed is sent.
        let was_there = is_there();
        let read = move |reader: &Reader| {
            let next = reader.next(&mut at)?;
            Ok((next, at))
        };
        let (next, now_at): (Next, Position) = on_files(&reader, read).await?;
        at = now_at;
        match next {
            Next::Missed => missed = true,
            Next::Lines(lines) => {
                let message = api::ReadLogResponse {
                    missed: std::mem::take(&mut missed),
                    pieces: pieces(&lines),
                };
                if to_client.send(Ok(message)).await.is_err() {
                    return Ok(());
                }
            }
            Next::Nothing if follow && was_there => tokio::time::sleep(LOOK_EVERY).await,
            Next::Nothing => return Ok(()),
        }
    }
    Ok(())
}

/// Files can take their time, and other calls must not wait for that.
async fn on_files<T: Send + 'static>(
    reader: &Reader,
    work: impl FnOnce(&Reader) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let reader = reader.clone();
    let done = tokio::task::spawn_blocking(move || work(&reader)).await;
    done.unwrap_or_else(|error| Err(io::Error::other(error)))
}

fn pieces(lines: &[u8]) -> Vec<api::LogPiece> {
    let lines = lines.split_inclusive(|c| *c == b'\n');
    let pieces = lines.filter_map(piece);
    pieces
        .map(|piece| api::LogPiece {
            time: Some(Timestamp {
                // A piece has no time that would not fit.
                seconds: (piece.time / 1000).cast_signed(),
                nanos: (piece.time % 1000 * 1_000_000) as i32,
            }),
            text: piece.text.to_vec(),
            continues: !piece.ends_line,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::SystemTime;

    use fartlek_api::daemon::v1::{Error, Reason};
    use fartlek_core::runner::log::file_names;
    use tempfile::TempDir;
    use tokio_stream::StreamExt;

    use super::super::Writer;
    use super::*;
    use crate::adding::tests::{Daemon, machine};

    struct Followed {
        log: TempDir,
        writer: Writer,
        there: Arc<AtomicBool>,
        daemon: Daemon,
        messages: Messages<api::ReadLogResponse>,
    }

    /// Follows a log that is empty.
    async fn followed() -> Followed {
        let log = tempfile::tempdir().unwrap();
        for name in file_names() {
            fs::write(log.path().join(name), "").unwrap();
        }
        let writer = Writer::open(log.path()).unwrap();
        let there = Arc::new(AtomicBool::new(true));
        let is_there = there.clone();
        let daemon = machine().await.daemon().await;
        let wanted = Wanted {
            since: None,
            lines: None,
            follow: true,
        };
        let messages = read_log(
            "read it".to_owned(),
            Reader::new(log.path().to_owned()),
            wanted,
            daemon.operations.clone(),
            move || is_there.load(Ordering::SeqCst),
        );
        Followed {
            log,
            writer,
            there,
            daemon,
            messages,
        }
    }

    impl Followed {
        async fn next(&mut self) -> Vec<u8> {
            let message = self.messages.next().await.unwrap().unwrap();
            let pieces = message.pieces.into_iter();
            pieces.flat_map(|piece| piece.text).collect()
        }
    }

    #[tokio::test]
    async fn run_71_following_ends_when_the_runner_is_gone_with_the_last_it_printed() {
        let mut followed = followed().await;
        followed.writer.take(b"first\n", SystemTime::now());
        assert_eq!(followed.next().await, b"first");
        followed.writer.take(b"last\n", SystemTime::now());
        followed.there.store(false, Ordering::SeqCst);
        assert_eq!(followed.next().await, b"last");
        assert!(followed.messages.next().await.is_none());
    }

    #[tokio::test]
    async fn run_71_following_ends_when_the_files_are_deleted_with_the_runner() {
        let mut followed = followed().await;
        followed.writer.take(b"first\n", SystemTime::now());
        assert_eq!(followed.next().await, b"first");
        fs::remove_dir_all(followed.log.path()).unwrap();
        tokio::time::sleep(LOOK_EVERY * 2).await;
        followed.there.store(false, Ordering::SeqCst);
        assert!(followed.messages.next().await.is_none());
    }

    #[tokio::test]
    async fn run_71_following_ends_and_says_why_when_the_daemon_stops() {
        let mut followed = followed().await;
        followed.writer.take(b"first\n", SystemTime::now());
        assert_eq!(followed.next().await, b"first");
        followed.daemon.operations.begin_to_stop();
        let error = followed.messages.next().await.unwrap().unwrap_err();
        let error = Error::from_status(&error).unwrap();
        assert_eq!(error.reason(), Reason::DaemonStopping);
        assert!(followed.messages.next().await.is_none());
    }
}
