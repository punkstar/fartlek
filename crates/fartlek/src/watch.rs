//! Listings that are drawn again as things change (CLI-42).
//!
//! On a terminal it is one page that is drawn again in place. Anywhere else each new page comes after
//! the one before it, with an empty line between them.

use std::time::Duration;

use clap::Args;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::watch_response::Event;
use fartlek_api::daemon::v1::{Reason, WatchRequest, WatchResponse};
use tonic::{Status, Streaming};

use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::output::Output;
use crate::terminal::Stream;

/// How long to wait for more changes after one, so that what happens together is drawn once.
const SETTLING: Duration = Duration::from_millis(50);

/// How often a page is drawn again on a terminal although nothing changed, because it says how long
/// things have been as they are.
const TICK: Duration = Duration::from_secs(1);

/// The option of every command that lists things.
#[derive(Args)]
pub struct WatchArgs {
    /// Go on, and show the list again whenever something changes.
    #[arg(long, conflicts_with = "json")]
    pub watch: bool,
}

/// Shows a page for as long as the daemon answers and somebody reads. `fetch` asks the daemon for what
/// is on it, and `page` draws that. `what` is what is listed, such as "runners".
pub async fn watch<T>(
    output: &Output,
    client: &Client,
    what: &str,
    fetch: impl AsyncFn() -> Result<T, Failure>,
    page: impl Fn(&T, Stream) -> String,
) -> Result<(), Failure> {
    if output.is_quiet() {
        return Ok(());
    }
    let what = format!("go on showing the {what}");
    let mut screen = Screen::new(output);
    // Once for each time that the daemon was too fast for this.
    loop {
        // First, so that nothing is missed that changes after `fetch`.
        let mut changes = Changes::start(client, &what).await?;
        while !changes.fell_behind {
            let known = fetch().await?;
            loop {
                if !screen.draw(|stream| page(&known, stream))? {
                    return Ok(());
                }
                tokio::select! {
                    changed = changes.next() => {
                        changed?;
                        break;
                    }
                    () = screen.tick() => {}
                }
            }
            let more = async { while !changes.fell_behind && changes.next().await.is_ok() {} };
            // Whatever ended the stream is found again by the next one who waits for it.
            let _ = tokio::time::timeout(SETTLING, more).await;
        }
    }
}

/// What the daemon says about runners and accounts.
struct Changes<'a> {
    stream: Streaming<WatchResponse>,
    what: &'a str,
    /// Whether this was too slow, so that it has to start again (DMN-51).
    fell_behind: bool,
}

impl<'a> Changes<'a> {
    async fn start(client: &Client, what: &'a str) -> Result<Self, Failure> {
        let mut daemon =
            DaemonServiceClient::new(client.channel.clone()).max_decoding_message_size(usize::MAX);
        let stream = daemon.watch(WatchRequest {}).await;
        let stream = stream.map_err(|status| daemon::failure(what, &status))?;
        let mut changes = Self {
            stream: stream.into_inner(),
            what,
            fell_behind: false,
        };
        // How things are now comes first, and that is asked for in another way.
        while !changes.fell_behind {
            if let Some(Event::SnapshotComplete(_)) = changes.event().await? {
                break;
            }
        }
        Ok(changes)
    }

    /// Waits until something that is in a list has changed, or until this has to start again.
    async fn next(&mut self) -> Result<(), Failure> {
        while !self.fell_behind {
            let event = self.event().await?;
            if let Some(
                Event::Runner(_)
                | Event::DeletedRunner(_)
                | Event::Account(_)
                | Event::DeletedAccount(_),
            ) = event
            {
                return Ok(());
            }
        }
        Ok(())
    }

    /// `None` is something that only a newer daemon says, or that this has to start again.
    async fn event(&mut self) -> Result<Option<Event>, Failure> {
        match self.stream.message().await {
            Ok(Some(answer)) => Ok(answer.event),
            Ok(None) => Err(self.ended(None)),
            Err(status) if daemon::reason(&status) == Some(Reason::FellBehind) => {
                self.fell_behind = true;
                Ok(None)
            }
            Err(status) => Err(self.ended(Some(&status))),
        }
    }

    fn ended(&self, status: Option<&Status>) -> Failure {
        let why = match status.and_then(daemon::reason) {
            Some(Reason::DaemonStopping) => "the daemon stopped",
            _ => "the connection to the daemon was lost",
        };
        Failure {
            exit: Exit::DaemonUnreachable,
            what: self.what.to_owned(),
            why: why.to_owned(),
            next: "Run the command again when the daemon runs again.".to_owned(),
        }
    }
}

struct Screen<'a> {
    output: &'a Output,
    /// What was drawn last.
    shown: Option<String>,
    /// How many lines of it are above the cursor.
    height: usize,
}

impl<'a> Screen<'a> {
    fn new(output: &'a Output) -> Self {
        Self {
            output,
            shown: None,
            height: 0,
        }
    }

    /// Waits until it is time to draw again. Where a page stays where it is, that is never.
    async fn tick(&self) {
        let (stream, _) = self.output.stdout_now();
        match stream.live {
            true => tokio::time::sleep(TICK).await,
            false => std::future::pending().await,
        }
    }

    /// Returns whether anyone still reads.
    fn draw(&mut self, page: impl FnOnce(Stream) -> String) -> Result<bool, Failure> {
        let (stream, rows) = self.output.stdout_now();
        let page = page(stream);
        if self.shown.as_ref() == Some(&page) {
            return Ok(true);
        }
        let frame = match (stream.live, &self.shown) {
            (true, _) => {
                let page = crop(&page, rows);
                let above = self.height;
                self.height = page.lines().count();
                match above {
                    0 => page,
                    // In one piece, so that it does not flicker.
                    above => format!("\x1b[{above}A\x1b[J{page}"),
                }
            }
            (false, None) => page.clone(),
            (false, Some(_)) => format!("\n{page}"),
        };
        self.shown = Some(page);
        self.output.bytes(frame.as_bytes())
    }
}

/// Leaves out the last lines of a page that does not fit on the screen, because what has gone off its
/// top cannot be drawn again. The cursor needs a line too.
fn crop(page: &str, rows: Option<usize>) -> String {
    let lines: Vec<_> = page.lines().collect();
    let room = rows.map_or(usize::MAX, |rows| rows.saturating_sub(1).max(1));
    if lines.len() <= room {
        return page.to_owned();
    }
    let kept = &lines[..room - 1];
    let left_out = lines.len() - kept.len();
    let kept: String = kept.iter().map(|line| format!("{line}\n")).collect();
    format!("{kept}… {left_out} more\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_42_a_page_never_reaches_the_top_of_the_screen() {
        let page = "1\n2\n3\n4\n";
        assert_eq!(crop(page, None), page);
        assert_eq!(crop(page, Some(5)), page);
        assert_eq!(crop(page, Some(4)), "1\n2\n… 2 more\n");
        assert_eq!(crop(page, Some(1)), "… 4 more\n");
        for rows in 2..9 {
            assert!(crop(page, Some(rows)).lines().count() < rows, "{rows}");
        }
    }
}
