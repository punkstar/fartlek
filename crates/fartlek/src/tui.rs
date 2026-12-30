//! `fartlek` with no arguments: opens the terminal interface.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fartlek_tui::{Options, Outside, Reached, Trouble};
use tonic::Status;

use crate::daemon;
use crate::failure::{Exit, Failure};
use crate::output::{Output, Volume};
use crate::terminal::When;

/// Whether to use colour, if there is a terminal to draw on and one to type at.
pub fn screen(output: &Output) -> Option<bool> {
    output.screen().filter(|_| std::io::stdin().is_terminal())
}

pub async fn run(color: bool, socket: Option<&Path>) -> Result<(), Failure> {
    let options = Options {
        host: rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned(),
        color,
    };
    let outside = Program {
        socket: socket.map(Path::to_owned),
        output: Output::new(When::Never, Volume::Quiet),
    };
    let ended = fartlek_tui::run(options, Arc::new(outside)).await;
    ended.map_err(|error| Failure {
        exit: Exit::CommandFailed,
        what: "show the terminal interface".to_owned(),
        why: format!("the terminal could not be used: {error}"),
        next: "Use another terminal, or a command, such as `fartlek ls`.".to_owned(),
    })
}

/// What the interface gets from the rest of this program.
struct Program {
    socket: Option<PathBuf>,
    /// Says nothing, because it would be printed over the interface.
    output: Output,
}

#[tonic::async_trait]
impl Outside for Program {
    async fn reach(&self) -> Result<Reached, Trouble> {
        let client = daemon::connect(&self.output, self.socket.as_deref()).await;
        let client = client.map_err(trouble)?;
        Ok(Reached {
            info: client.info,
            channel: client.channel,
        })
    }

    fn explain(&self, what: &str, status: &Status) -> Trouble {
        trouble(daemon::failure(what, status))
    }
}

fn trouble(failure: Failure) -> Trouble {
    let Failure {
        what, why, next, ..
    } = failure;
    Trouble { what, why, next }
}
