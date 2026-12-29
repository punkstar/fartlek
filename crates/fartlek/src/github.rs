//! Which GitHub a command talks to.

use std::path::Path;
use std::time::Duration;

use fartlek_api::simulation::v1::GetFakeGithubRequest;
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
use fartlek_github::{Error, GitHub};

use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::output::Output;

/// How long the daemon gets to say where its fake GitHub is.
const PATIENCE: Duration = Duration::from_secs(5);

/// The GitHub that belongs to this daemon. For a simulated one it is the fake, always: the
/// person's own token is not even looked for.
///
/// Only a daemon that says it is simulated is asked where GitHub is. Otherwise a daemon could
/// send a client, and the token it carries, anywhere.
///
/// `what` completes "Could not …".
pub async fn connect(output: &Output, client: &Client, what: &str) -> Result<GitHub, Failure> {
    if !client.info.simulated {
        // F-011 finds the person's token here and uses github.com.
        return Err(Failure {
            exit: Exit::CommandFailed,
            what: what.to_owned(),
            why: "this version of Fartlek cannot sign in to github.com yet".to_owned(),
            next: "Try it on a pretend machine, with `fartlek daemon run --simulate`.".to_owned(),
        });
    }
    let mut simulation = SimulationServiceClient::new(client.channel.clone());
    let asked = simulation.get_fake_github(GetFakeGithubRequest {});
    let answer = tokio::time::timeout(PATIENCE, asked).await;
    let answer = answer.map_err(|_| daemon::no_answer(what, PATIENCE))?;
    let answer = answer.map_err(|status| daemon::failure(what, &status))?;
    let socket = answer.into_inner().socket;
    output.detail(&format!(
        "The daemon is simulated, so GitHub is the fake one at {socket}."
    ));
    GitHub::fake(Path::new(&socket)).map_err(|error| failure(what, &error))
}

/// Turns a call to GitHub that failed into a failure of the command.
pub fn failure(what: &str, error: &Error) -> Failure {
    let exit = match error {
        Error::BadToken
        | Error::NeedsSingleSignOn { .. }
        | Error::LacksPermission { .. }
        | Error::LacksRepoScope { .. }
        | Error::NotAdministrator { .. }
        | Error::Refused { .. } => Exit::SignIn,
        Error::NotFound { .. } => Exit::NoSuchThing,
        Error::RateLimited { .. }
        | Error::Broken { .. }
        | Error::TookTooLong
        | Error::Failed(_)
        | Error::Nonsense(_) => Exit::CommandFailed,
    };
    Failure {
        exit,
        what: what.to_owned(),
        why: error.to_string(),
        next: error.next_step(),
    }
}
