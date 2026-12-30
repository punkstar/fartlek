//! Removing a runner: what becomes of its registration with GitHub, and when it is refused
//! (RUN-60 to RUN-69).
//!
//! The daemon cannot ask GitHub anything (D-007), so the client looks at both sides and decides.
//! `specs/runners/lifecycle.tla` has the same: its `ClientLook`, `ClientApiDelete` and
//! `ReqRemove`.

use std::time::SystemTime;

use super::{Runner, State};

/// How a removal deals with the runner's registration: `Modes` in the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// The runner's own script takes it back, with a removal token (RUN-61).
    Token,
    /// There is none any more. Whoever asked has made sure of that (RUN-62, RUN-67).
    Confirmed,
    /// It stays where it is, and the person is told so (RUN-63).
    Local,
}

/// What this machine has of a runner's registration: `creds` in the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// All that the runner's own script needs to take it back.
    Here,
    /// Not enough for that, although GitHub may have one.
    Missing,
    /// None was ever made, or an earlier removal has dealt with it. What GitHub lists by the
    /// runner's name is not this runner.
    Nothing,
}

/// What a client does about a registration before it asks for the removal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// Get a removal token, for [`Mode::Token`].
    GetToken,
    /// Have GitHub forget the runner, for [`Mode::Confirmed`].
    ForgetFirst,
    /// Nothing is left to do: [`Mode::Confirmed`].
    Nothing,
}

impl Held {
    /// `listed` is whether GitHub lists a runner with this one's name.
    pub fn way(self, listed: bool) -> Way {
        match (self, listed) {
            (Self::Nothing, _) | (_, false) => Way::Nothing,
            (Self::Here, true) => Way::GetToken,
            (Self::Missing, true) => Way::ForgetFirst,
        }
    }
}

/// Why a runner cannot be removed right now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It runs a job (RUN-65).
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
        match self.state.job() {
            Some(job) if !now => Err(Refused::Busy {
                why: format!("it is running the job `{job}`"),
                next: format!(
                    "Stop it after this job with `fartlek stop {name}`, then remove it. To cancel \
                     the job and remove it at once, run `fartlek rm {name} --now`.",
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

    /// Takes in that GitHub has registered it.
    pub fn registered(&mut self) {
        self.on_github = true;
    }

    /// Takes in that its registration was dealt with. It cannot be anything but removed now
    /// (RUN-69).
    pub fn removing(&mut self, now: SystemTime) {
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

    /// The model's conditions for each mode of `ReqRemove`, and for `ClientApiDelete`.
    #[test]
    fn run_61_run_62_run_67_what_is_seen_decides_how_the_registration_is_dealt_with() {
        for (held, listed, way) in [
            (Held::Here, true, Way::GetToken),
            (Held::Here, false, Way::Nothing),
            (Held::Missing, true, Way::ForgetFirst),
            (Held::Missing, false, Way::Nothing),
            (Held::Nothing, true, Way::Nothing),
            (Held::Nothing, false, Way::Nothing),
        ] {
            assert_eq!(held.way(listed), way, "{held:?} {listed}");
        }
    }

    #[test]
    fn run_65_only_a_job_stands_in_the_way_and_only_without_now() {
        let job = || "build".to_owned();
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
    fn run_68_a_removal_means_one_registration() {
        let web = runner(State::Idle, 2);
        assert_eq!(web.check_registration(2), Ok(()));
        for other in [0, 1, 3] {
            let refused = web.check_registration(other);
            assert_eq!(refused, Err(Refused::RegisteredAgain));
        }
    }

    /// Otherwise a runner of another machine, with the same name, would be taken for this one.
    #[test]
    fn run_67_a_refused_registration_is_not_on_github_unless_an_earlier_one_is() {
        let failed = |reason| State::Failed {
            reason,
            why: "it broke".to_owned(),
        };
        let mut web = runner(State::Installing, 0);
        web.start_registering(NOW);
        web.enter(failed(Failed::RegistrationRefused), NOW);
        assert!(!web.on_github);
        web.start_registering(NOW);
        web.enter(failed(Failed::RegistrationInterrupted), NOW);
        assert!(web.on_github, "nobody knows");
        web.start_registering(NOW);
        web.enter(failed(Failed::RegistrationRefused), NOW);
        assert!(web.on_github, "the one before may still be there");
        web.removing(NOW);
        assert!(!web.on_github);

        let mut added = runner(State::Installing, 0);
        added.start_registering(NOW);
        added.registered();
        added.stopped(NOW);
        assert!(added.on_github);
    }
}
