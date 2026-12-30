//! Which GitHub a command talks to, and with whose token.

use std::path::Path;
use std::time::Duration;

use fartlek_api::simulation::v1::GetFakeGithubRequest;
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
use fartlek_core::Host;
use fartlek_github::{Error, FindError, Found, GitHub, Source, find_token};

use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::output::Output;

/// How long the daemon gets to say where its fake GitHub is.
const PATIENCE: Duration = Duration::from_secs(5);

/// GitHub, and where the token it is asked with came from.
pub struct Connection {
    pub github: GitHub,
    /// `None` for the fake GitHub, whose token is nobody's.
    pub source: Option<Source>,
}

impl Connection {
    /// Turns a call that failed into a failure of the command. A token that GitHub does not
    /// accept has to be replaced where it came from.
    ///
    /// `what` completes "Could not …".
    pub fn failure(&self, what: &str, error: &Error) -> Failure {
        let failure = failure(what, error);
        match (&self.source, error) {
            (Some(source), Error::BadToken) => Failure {
                why: format!(
                    "GitHub does not accept the token from {source}, which may have expired"
                ),
                next: match source {
                    Source::Variable(name) => format!(
                        "Put a new token in {name}, or unset it to use one saved with `fartlek \
                         auth login --with-token`. New ones are made at \
                         https://github.com/settings/tokens."
                    ),
                    Source::Saved(_) => failure.next,
                    Source::Gh => "Sign in again with `gh auth login`.".to_owned(),
                },
                ..failure
            },
            (Some(Source::Gh), error) => Failure {
                next: error.next_step_with_gh(),
                ..failure
            },
            _ => failure,
        }
    }
}

/// The GitHub that a command talks to. For a simulated daemon it is the fake, always: the
/// person's own token is not even looked for. Otherwise it is github.com with the person's
/// token, and without one the command fails here (GH-6).
///
/// Only a daemon that says it is simulated is asked where GitHub is. Otherwise a daemon could
/// send a client, and the token it carries, anywhere.
///
/// `client` is `None` for a command that needs no daemon. `what` completes "Could not …".
pub async fn connect(
    output: &Output,
    client: Option<&Client>,
    what: &str,
) -> Result<Connection, Failure> {
    if let Some(client) = client.filter(|client| client.info.simulated) {
        let github = fake(output, client, what).await?;
        return Ok(Connection {
            github,
            source: None,
        });
    }
    let env = |name: &str| std::env::var_os(name);
    let note = |text: &str| output.detail(text);
    let found = find_token(&env, &fartlek_platform::keychain(), &note).await;
    let found = found.map_err(|error| match error {
        FindError::NotAToken(source) => Failure {
            exit: Exit::SignIn,
            what: what.to_owned(),
            why: format!("what is in {source} is not a token"),
            next: "Put a token there, or unset it.".to_owned(),
        },
        FindError::Keychain(error) => cannot_use_keychain(what, &error),
    })?;
    let Found { token, source } = found.ok_or_else(|| no_token(what))?;
    output.detail(&format!("Using the token from {source}."));
    let github = GitHub::new(Host::GitHubCom, token);
    Ok(Connection {
        github: github.map_err(|error| failure(what, &error))?,
        source: Some(source),
    })
}

/// The one place that says how to sign in (GH-6).
fn no_token(what: &str) -> Failure {
    Failure {
        exit: Exit::SignIn,
        what: what.to_owned(),
        why: "no GitHub token was found".to_owned(),
        next: "Sign in with `gh auth login`, pipe a token into `fartlek auth login \
               --with-token`, or put one in `FARTLEK_GITHUB_TOKEN`."
            .to_owned(),
    }
}

pub fn cannot_use_keychain(what: &str, error: &fartlek_platform::Error) -> Failure {
    use fartlek_platform::Error;
    let why = match error {
        Error::Failed { what, why } => format!("Fartlek could not {what}: {why}"),
        error => error.to_string().trim_end_matches('.').to_owned(),
    };
    Failure {
        exit: Exit::CommandFailed,
        what: what.to_owned(),
        why,
        next: "Put that right, or use a token in `FARTLEK_GITHUB_TOKEN` instead.".to_owned(),
    }
}

/// What a person can add runners for.
pub struct Targets {
    pub repositories: Vec<String>,
    pub organisations: Vec<String>,
    /// Why the organisations are not known, if they are not. It completes "because …".
    pub no_organisations: Option<String>,
}

impl Connection {
    /// Lists what the person can add runners for. The repository that was pushed to last is first. An
    /// organisation is one that the person is in, and may turn out to be somebody else's to manage.
    pub async fn targets(&self, what: &str) -> Result<Targets, Failure> {
        let repositories = self.github.repositories().await;
        let repositories = repositories.map_err(|error| self.failure(what, &error))?;
        let repositories = repositories.iter().filter(|found| found.administrator);
        let repositories = repositories.map(|found| found.repository.to_string());
        let (organisations, no_organisations) = match self.github.organisations().await {
            Ok(organisations) => (organisations, None),
            // Many tokens may not list them, and one can be typed all the same.
            Err(error) => (vec![], Some(self.failure(what, &error).why)),
        };
        Ok(Targets {
            repositories: repositories.collect(),
            organisations: organisations.iter().map(ToString::to_string).collect(),
            no_organisations,
        })
    }
}

async fn fake(output: &Output, client: &Client, what: &str) -> Result<GitHub, Failure> {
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
        // It is not about who asks.
        Error::Refused { status: 422, .. } => Exit::CommandFailed,
        Error::BadToken
        | Error::NeedsSingleSignOn { .. }
        | Error::LacksPermission { .. }
        | Error::LacksScope { .. }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn gh_31_whoever_uses_the_gh_tool_is_told_how_it_gets_the_scope() {
        // Nothing is asked of it.
        let connection = |source| Connection {
            github: GitHub::fake(Path::new("/nonexistent/github.sock")).unwrap(),
            source,
        };
        let command = "`gh auth refresh --hostname github.com --scopes admin:org`";
        let next = |source, target: &str| {
            let target = fartlek_core::Target::parse(target).unwrap();
            let failure = connection(source).failure("add", &Error::LacksScope { target });
            assert_eq!(failure.exit, Exit::SignIn);
            failure.next
        };
        assert!(next(Some(Source::Gh), "acme").contains(command));
        for (source, target) in [
            (Some(Source::Gh), "acme/web"),
            (Some(Source::Variable("GH_TOKEN")), "acme"),
            (None, "acme"),
        ] {
            assert!(!next(source, target).contains("gh auth refresh"));
        }
    }
}
