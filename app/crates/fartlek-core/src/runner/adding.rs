//! What there is to know about a runner before it exists: a name for it (CLI-50), and what
//! GitHub's runner is told when it is registered (RUN-21).

use std::time::SystemTime;

use super::{GroupName, Runner, RunnerName, State};
use crate::Target;
use crate::name::LONGEST;

/// The directory for its jobs, inside the runner's own.
const WORK: &str = "_work";

/// The name for a runner that nobody named: the repository's or the organisation's, with a
/// number if that is taken (CLI-50). `taken` are the names that others have. GitHub does not
/// tell capital letters apart, and neither does this.
pub fn default_name<'a>(target: &Target, taken: impl IntoIterator<Item = &'a str>) -> RunnerName {
    let taken: Vec<_> = taken.into_iter().map(str::to_ascii_lowercase).collect();
    first_free(target, 0, |name| !taken.iter().any(|taken| taken == name))
}

/// The same for the pool that `count` runners make, none of which may have a name that is taken
/// either (CFG-3).
pub fn default_pool_name<'a>(
    target: &Target,
    count: u16,
    taken: impl IntoIterator<Item = &'a str>,
) -> RunnerName {
    let taken: Vec<_> = taken.into_iter().map(str::to_ascii_lowercase).collect();
    let is_free = |name: &str| {
        let own = |taken: &str| {
            let number = taken
                .strip_prefix(name)
                .and_then(|rest| rest.strip_prefix('-'));
            let number = number.and_then(|number| number.parse::<u16>().ok());
            number.is_some_and(|number| (1..=count).contains(&number))
        };
        !taken.iter().any(|taken| taken == name || own(taken))
    };
    first_free(target, format!("-{count}").len(), is_free)
}

/// Finds a name that is free, and short enough for so many more characters after it.
fn first_free(target: &Target, room: usize, is_free: impl Fn(&str) -> bool) -> RunnerName {
    let base = match target {
        Target::Repository(repository) => repository.name(),
        Target::Organisation(organisation) => organisation.login(),
    };
    // Targets have no other characters than names do, but for capital letters, and they may
    // start with a dot.
    let base = base.to_ascii_lowercase();
    let base = match base.trim_start_matches(|c: char| !c.is_ascii_alphanumeric()) {
        "" => "runner",
        base => base,
    };
    let mut number = 1_u64;
    loop {
        let suffix = match number {
            1 => String::new(),
            number => format!("-{number}"),
        };
        let length = base.len().min(LONGEST - room - suffix.len());
        let name = format!("{}{suffix}", &base[..length]);
        if is_free(&name) {
            return RunnerName(name);
        }
        number += 1;
    }
}

/// Every input that GitHub's runner is configured with but the token, as environment variables
/// (RUN-21). `specs/runners/upstream.md` says how it reads them.
///
/// It is told nothing about updating itself, which it then does (RUN-24).
pub fn registration_inputs(runner: &Runner, replace: bool) -> Vec<(&'static str, String)> {
    let identity = runner.identity();
    let labels = runner.settings.labels.iter().map(|label| label.as_str());
    // Every registration carries the mark (RUN-26).
    let labels: Vec<_> = labels.chain([runner.mark().as_str()]).collect();
    let mut inputs = vec![
        // Without this it would ask, and wait for an answer.
        ("ACTIONS_RUNNER_INPUT_UNATTENDED", "true".to_owned()),
        ("ACTIONS_RUNNER_INPUT_URL", identity.target().page()),
        ("ACTIONS_RUNNER_INPUT_NAME", identity.name().to_string()),
        ("ACTIONS_RUNNER_INPUT_WORK", WORK.to_owned()),
        ("ACTIONS_RUNNER_INPUT_LABELS", labels.join(",")),
    ];
    if let Some(group) = identity.group().map(GroupName::as_str) {
        inputs.push(("ACTIONS_RUNNER_INPUT_RUNNERGROUP", group.to_owned()));
    }
    if replace {
        inputs.push(("ACTIONS_RUNNER_INPUT_REPLACE", "true".to_owned()));
    }
    inputs
}

impl Runner {
    /// Counts one more registration with GitHub (RUN-68). This has to be stored before GitHub
    /// hears of it, so that no registration is ever left out. Doing it again before the
    /// registration has ended changes nothing.
    pub fn start_registering(&mut self, now: SystemTime) {
        if self.state != State::Registering {
            self.registrations = self.registrations.saturating_add(1);
            self.on_github = true;
            self.enter(State::Registering, now);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account::AccountName;
    use crate::runner::{Identity, Mark, Run, Settings};

    fn name(target: &str, taken: &[&str]) -> String {
        let name = default_name(&Target::parse(target).unwrap(), taken.iter().copied());
        assert_eq!(RunnerName::parse(name.as_str()), Ok(name.clone()));
        name.to_string()
    }

    #[test]
    fn cli_50_a_runner_is_named_after_its_target() {
        assert_eq!(name("acme/ios-app", &[]), "ios-app");
        assert_eq!(name("acme/iOS_App.2", &["acme"]), "ios_app.2");
        assert_eq!(name("Acme", &[]), "acme");
        assert_eq!(name("acme/.github", &[]), "github");
        assert_eq!(name("acme/-._", &[]), "runner");
    }

    #[test]
    fn cli_50_a_number_is_added_when_the_name_is_taken() {
        assert_eq!(name("acme/app", &["app"]), "app-2");
        assert_eq!(name("acme/app", &["App", "app-2", "app-4"]), "app-3");
        let long = format!("acme/{}", "a".repeat(100));
        let longest = "a".repeat(63);
        assert_eq!(name(&long, &[]), longest);
        assert_eq!(name(&long, &[&longest]), format!("{}-2", "a".repeat(61)));
    }

    #[test]
    fn cfg_3_cli_50_a_pool_gets_a_name_of_which_nothing_is_taken() {
        let name = |target: &str, count, taken: &[&str]| {
            let target = Target::parse(target).unwrap();
            let name = default_pool_name(&target, count, taken.iter().copied());
            crate::runner::expand(&name, count).unwrap();
            name.to_string()
        };
        assert_eq!(name("acme/App", 3, &[]), "app");
        assert_eq!(name("acme/app", 3, &["app-4", "app-x", "apps-1"]), "app");
        assert_eq!(name("acme/app", 3, &["app"]), "app-2");
        assert_eq!(name("acme/app", 3, &["App-3"]), "app-2");
        assert_eq!(name("acme/app", 2, &["app-2", "app-3-1"]), "app-4");
        let long = format!("acme/{}", "a".repeat(100));
        assert_eq!(name(&long, 10, &[]), "a".repeat(60));
    }

    fn runner(target: &str, group: Option<&str>, labels: &[&str]) -> Runner {
        let identity = Identity::new(
            RunnerName::parse("web").unwrap(),
            Target::parse(target).unwrap(),
            AccountName::parse("ci").unwrap(),
            group.map(|group| GroupName::parse(group).unwrap()),
            None,
        );
        let settings = Settings::new(labels.iter().copied(), [("A", "1")], Run::Stopped);
        let now = SystemTime::UNIX_EPOCH;
        Runner::new(
            identity.unwrap(),
            Mark::new(1),
            settings.unwrap(),
            State::Installing,
            now,
            0,
        )
    }

    #[test]
    fn run_21_run_22_run_26_github_s_runner_is_told_what_it_would_ask() {
        let plain = registration_inputs(&runner("acme/web", None, &[]), false);
        assert_eq!(
            plain,
            [
                ("ACTIONS_RUNNER_INPUT_UNATTENDED", "true".to_owned()),
                (
                    "ACTIONS_RUNNER_INPUT_URL",
                    "https://github.com/acme/web".to_owned()
                ),
                ("ACTIONS_RUNNER_INPUT_NAME", "web".to_owned()),
                ("ACTIONS_RUNNER_INPUT_WORK", "_work".to_owned()),
                (
                    "ACTIONS_RUNNER_INPUT_LABELS",
                    "fartlek-0000000000000001".to_owned()
                ),
            ]
        );
        let shared = runner("acme", Some("Mac minis"), &["xcode", "gpu"]);
        let all = registration_inputs(&shared, true);
        assert_eq!(
            all[4..],
            [
                (
                    "ACTIONS_RUNNER_INPUT_LABELS",
                    "gpu,xcode,fartlek-0000000000000001".to_owned()
                ),
                ("ACTIONS_RUNNER_INPUT_RUNNERGROUP", "Mac minis".to_owned()),
                ("ACTIONS_RUNNER_INPUT_REPLACE", "true".to_owned()),
            ]
        );
    }

    #[test]
    fn run_24_the_runner_goes_on_updating_itself() {
        let shared = runner("acme", Some("Mac minis"), &["xcode"]);
        for (name, _) in registration_inputs(&shared, true) {
            assert_ne!(name, "ACTIONS_RUNNER_INPUT_DISABLEUPDATE");
        }
    }

    #[test]
    fn run_68_a_registration_counts_as_soon_as_it_starts_and_only_once() {
        let mut web = runner("acme/web", None, &[]);
        for _ in 0..2 {
            web.start_registering(SystemTime::UNIX_EPOCH);
            assert_eq!((web.state(), web.registrations), (&State::Registering, 1));
        }
        web.enter(State::Stopped, SystemTime::UNIX_EPOCH);
        web.start_registering(SystemTime::UNIX_EPOCH);
        assert_eq!(web.registrations, 2);
    }
}
