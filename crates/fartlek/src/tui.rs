//! `fartlek` with no arguments: opens the terminal interface.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use fartlek_tui::{Options, Outside, Reached, SignIn, Trouble};
use tonic::Status;

use crate::daemon::{self, Client, Machine};
use crate::failure::{Exit, Failure};
use crate::github;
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
    let ended = fartlek_tui::run(options, &outside).await;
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

#[tonic::async_trait(?Send)]
impl Outside for Program {
    async fn reach(&self) -> Result<Reached, Trouble> {
        let client = daemon::connect(&self.output, self.socket.as_deref()).await;
        let client = client.map_err(trouble)?;
        let machine = (!client.info.simulated).then_some(&Machine::This);
        let differs = daemon::version_differs(&client.info.version, machine);
        Ok(Reached {
            update: differs.map(|differs| differs.next),
            info: client.info,
            channel: client.channel,
        })
    }

    async fn sign_in(&self, daemon: &Reached) -> SignIn {
        let client = Client {
            info: daemon.info.clone(),
            channel: daemon.channel.clone(),
        };
        match self.who_am_i(&client).await {
            Ok(login) => SignIn::As(login),
            Err(failure) if failure.exit == Exit::SignIn => SignIn::Missing(trouble(failure)),
            Err(failure) => SignIn::Unclear(trouble(failure)),
        }
    }

    fn explain(&self, what: &str, status: &Status) -> Trouble {
        trouble(daemon::failure(what, status))
    }
}

impl Program {
    async fn who_am_i(&self, client: &Client) -> Result<String, Failure> {
        const WHAT: &str = "ask GitHub who you are";
        let connection = github::connect(&self.output, Some(client), WHAT).await?;
        let me = connection.github.who_am_i().await;
        let me = me.map_err(|error| connection.failure(WHAT, &error))?;
        Ok(me.login)
    }
}

fn trouble(failure: Failure) -> Trouble {
    let Failure {
        what, why, next, ..
    } = failure;
    Trouble { what, why, next }
}
