//! Removing a runner: how the daemon is asked for it, and when it is refused (RUN-62 to RUN-68,
//! RUN-94 to RUN-97).
//!
//! The daemon cannot ask GitHub anything (D-007), and is never given a token to remove a runner
//! (D-013). So the client looks at GitHub and removes the registration there, and then asks for the
//! rest: `ClientLook`, `ClientApiDelete` and `ReqRemove` in the model of the lifecycle.

use std::time::SystemTime;

use super::{Runner, State, Work};

/// What a client says about the runner's registration when it asks for the removal: `Modes` in the
/// model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// GitHub does not have it. Whoever asks has removed it, or has seen that it is gone (RUN-62,
    /// RUN-95).
    Confirmed,
    /// It stays where it is, and the person is told so (RUN-63).
    Local,
}

/// Why a runner cannot be removed right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It runs a job (RUN-65), or may run one (RUN-99).
    Busy {
        /// Completes "because …".
        why: String,
        next: String,
    },
    /// It was registered again since the client looked (RUN-68).
    RegisteredAgain,
}

impl Runner {
    /// Whether it runs no job, or its removal cannot wait for that (RUN-65).
    pub fn check_removal(&self, now: bool) -> Result<(), Refused> {
        match self.state.work() {
            Some(Work { why, over, end }) if !now => Err(Refused::Busy {
                why,
                next: format!(
                    "Stop it {over} with `fartlek stop {name}`, then remove it. To {end} and \
                     remove it at once, run `fartlek rm {name} --now`.",
                    name = self.name()
                ),
            }),
            _ => Ok(()),
        }
    }

    /// Whether this is the registration that a client looked at (RUN-68).
    pub fn check_registration(&self, looked_at: u32) -> Result<(), Refused> {
        match self.registrations == looked_at {
            true => Ok(()),
            false => Err(Refused::RegisteredAgain),
        }
    }

    /// Takes in that its removal was accepted. It cannot be anything but removed now (RUN-97).
    pub fn removing(&mut self, mode: Mode, now: SystemTime) {
        if mode == Mode::Confirmed {
            self.on_github = false;
        }
        self.enter(State::Removing, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Target;
    use crate::account::AccountName;
    use crate::runner::{Failed, Identity, Mark, Run, RunnerName, Settings};

    const NOW: SystemTime = SystemTime::UNIX_EPOCH;

    fn runner(state: State, registrations: u32) -> Runner {
        let identity = Identity::new(
            RunnerName::parse("web").unwrap(),
            Target::parse("acme/web").unwrap(),
            AccountName::parse("ci").unwrap(),
            None,
            None,
        );
        let settings = Settings::new([], [], Run::Running).unwrap();
        let mark = Mark::new(1);
        Runner::new(identity.unwrap(), mark, settings, state, NOW, registrations)
    }

    #[test]
    fn run_65_only_a_job_stands_in_the_way_and_only_without_now() {
        let job = || Some("build".to_owned());
        for state in [State::Busy { job: job() }, State::Draining { job: job() }] {
            let busy = runner(state, 1);
            let Err(Refused::Busy { why, next }) = busy.check_removal(false) else {
                panic!("it was not refused");
            };
            assert!(why.contains("`build`"), "{why}");
            assert!(next.contains("`fartlek rm web --now`"), "{next}");
            assert_eq!(busy.check_removal(true), Ok(()));
        }
        for state in [State::Idle, State::Starting, State::Removing] {
            assert_eq!(runner(state, 1).check_removal(false), Ok(()));
        }
    }

    #[test]
    fn run_99_run_65_one_that_may_be_running_a_job_is_removed_only_with_now() {
        for state in [State::Busy { job: None }, State::Draining { job: None }] {
            let unsure = runner(state, 1);
            let Err(Refused::Busy { why, next }) = unsure.check_removal(false) else {
                panic!("it was not refused");
            };
            assert!(why.contains("missed"), "{why}");
            assert!(next.contains("`fartlek rm web --now`"), "{next}");
            assert_eq!(unsure.check_removal(true), Ok(()));
        }
    }

    #[test]
    fn run_68_a_removal_means_one_registration() {
        let web = runner(State::Idle, 2);
        assert_eq!(web.check_registration(2), Ok(()));
        for other in [0, 1, 3] {
            let refused = web.check_registration(other);
            assert_eq!(refused, Err(Refused::RegisteredAgain));
        }
    }

    /// GitHub may have registered a runner and its answer may have been lost, so only somebody who
    /// has looked there knows.
    #[test]
    fn run_95_run_97_github_may_have_what_it_was_asked_for_until_somebody_has_looked() {
        let refused = || State::Failed {
            reason: Failed::RegistrationRefused,
            why: "it broke".to_owned(),
        };
        let mut web = runner(State::Installing, 0);
        assert!(!web.on_github, "GitHub never heard of it");
        web.start_registering(NOW);
        web.enter(refused(), NOW);
        assert!(web.on_github);
        web.removing(Mode::Local, NOW);
        assert_eq!((web.state(), web.on_github), (&State::Removing, true));
        web.removing(Mode::Confirmed, NOW);
        assert_eq!((web.state(), web.on_github), (&State::Removing, false));
    }
}
