//! A runner's registration with GitHub, which only a client can look at and remove (D-013).

use std::collections::BTreeSet;

use fartlek_core::Target;
use fartlek_core::runner::{Label, Mark, RunnerName};
use fartlek_github::Listed;

use crate::failure::{Exit, Failure};
use crate::github::Connection;
use crate::runners::Entry;

/// The runner's registration, as it can be asked about.
pub struct Registration {
    pub target: Target,
    name: RunnerName,
    mark: Mark,
}

impl Registration {
    /// `what` completes "Could not …".
    pub fn of(runner: &Entry, what: &str) -> Result<Self, Failure> {
        let failed = |why: &str| Failure {
            exit: Exit::CommandFailed,
            what: what.to_owned(),
            why: why.to_owned(),
            next: "Install the version of Fartlek that the daemon has.".to_owned(),
        };
        let target = Target::parse(&runner.target);
        let target = target.map_err(|_| failed("this program does not know what it is for"))?;
        let known = RunnerName::parse(&runner.name).ok();
        let (name, mark) = known
            .zip(Mark::parse(&runner.mark))
            .ok_or_else(|| failed("the daemon did not say what its registration is known by"))?;
        Ok(Self { target, name, mark })
    }

    /// Asks GitHub what it lists under the runner's name (RUN-96).
    pub async fn find(
        &self,
        connection: &Connection,
        what: &str,
    ) -> Result<Option<Listed>, Failure> {
        let github = &connection.github;
        let listed = github.registration(&self.target, &self.name, &self.mark);
        listed
            .await
            .map_err(|error| connection.failure(what, &error))
    }

    /// Asks GitHub for all that a Linux runner's machines have left there (LNX-16).
    pub async fn find_marked(
        &self,
        connection: &Connection,
        what: &str,
    ) -> Result<Vec<u64>, Failure> {
        let marked = connection.github.marked(&self.target, &self.mark).await;
        marked.map_err(|error| connection.failure(what, &error))
    }

    /// Has GitHub forget it, by the number that [`find`](Self::find) gave.
    pub async fn remove(
        &self,
        connection: &Connection,
        what: &str,
        id: u64,
    ) -> Result<(), Failure> {
        let forgotten = connection.github.forget_runner(&self.target, id).await;
        forgotten.map_err(|error| connection.failure(what, &error))
    }

    /// Gives it these labels in place of the ones it has, by the number that [`find`](Self::find)
    /// gave. GitHub replaces all that were chosen, so the mark goes along: without it nobody would
    /// know any more that this is Fartlek's (RUN-26).
    pub async fn set_labels(
        &self,
        connection: &Connection,
        what: &str,
        id: u64,
        labels: &BTreeSet<Label>,
    ) -> Result<(), Failure> {
        let labels = labels.iter().map(ToString::to_string);
        let labels: Vec<_> = labels.chain([self.mark.to_string()]).collect();
        let set = connection.github.set_labels(&self.target, id, &labels);
        set.await
            .map_err(|error| connection.failure(what, &error))?;
        Ok(())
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
