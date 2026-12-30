//! A runner's registration with GitHub, which only a client can look at and remove (D-013).

use fartlek_core::runner::{Mark, RunnerName};
use fartlek_core::{Repository, Target};
use fartlek_github::Listed;

use crate::failure::{Exit, Failure};
use crate::github::Connection;
use crate::runners::Entry;

/// The runner's registration, as it can be asked about.
pub struct Registration {
    pub repository: Repository,
    name: RunnerName,
    mark: Mark,
}

impl Registration {
    /// `what` completes "Could not …", and `next` is what to do about an organisation's runner.
    pub fn of(runner: &Entry, what: &str, next: &str) -> Result<Self, Failure> {
        let failed = |why: String, next: &str| Failure {
            exit: Exit::CommandFailed,
            what: what.to_owned(),
            why,
            next: next.to_owned(),
        };
        let Ok(Target::Repository(repository)) = Target::parse(&runner.target) else {
            let why = format!(
                "`{}` is no repository, and this version of Fartlek manages runners on GitHub only \
                 for repositories",
                runner.target
            );
            return Err(failed(why, next));
        };
        let known = RunnerName::parse(&runner.name).ok();
        let (name, mark) = known.zip(Mark::parse(&runner.mark)).ok_or_else(|| {
            failed(
                "the daemon did not say what its registration is known by".to_owned(),
                "Install the version of Fartlek that the daemon has.",
            )
        })?;
        Ok(Self {
            repository,
            name,
            mark,
        })
    }

    /// Asks GitHub what it lists under the runner's name (RUN-96).
    pub async fn find(
        &self,
        connection: &Connection,
        what: &str,
    ) -> Result<Option<Listed>, Failure> {
        let github = &connection.github;
        let listed = github.registration(&self.repository, &self.name, &self.mark);
        listed
            .await
            .map_err(|error| connection.failure(what, &error))
    }

    /// Has GitHub forget it, by the number that [`find`](Self::find) gave.
    pub async fn remove(
        &self,
        connection: &Connection,
        what: &str,
        id: u64,
    ) -> Result<(), Failure> {
        let forgotten = connection.github.forget_runner(&self.repository, id).await;
        forgotten.map_err(|error| connection.failure(what, &error))
    }
}

/// The page on which a target's runners can be removed by hand.
pub fn page(runner: &Entry) -> String {
    let target = &runner.target;
    match runner.target_kind {
        "organisation" => {
            format!("https://github.com/organizations/{target}/settings/actions/runners")
        }
        _ => format!("https://github.com/{target}/settings/actions/runners"),
    }
}
