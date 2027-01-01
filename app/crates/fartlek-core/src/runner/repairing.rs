//! When a runner can be registered again (RUN-42, RUN-49).

use super::{Runner, State, Work};

/// Why a runner cannot be repaired right now. Each `why` completes "because …".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Nothing is wrong with it, or something else is being done to it.
    NotReady { why: String, next: String },
    /// It runs a job (RUN-49), or may run one (RUN-99).
    Busy { why: String, next: String },
}

impl Runner {
    /// The id that its directory was given to, if the user of its account has another one now
    /// (ACC-45). `None` too while its directory is being made or deleted.
    pub fn stranger(&self, user_now: u32) -> Option<u32> {
        match self.state {
            State::Installing | State::Registering | State::Removing => None,
            _ => self.uid.filter(|given_to| *given_to != user_now),
        }
    }

    /// Whether it can be registered again: it has failed, or it cannot enter its own directory
    /// (RUN-49). `user_now` is the id of its account's user, if there is one. `now` is whether that
    /// may cancel a job.
    pub fn check_repair(&self, user_now: Option<u32>, now: bool) -> Result<(), Refused> {
        let why = match &self.state {
            State::Failed { .. } => return Ok(()),
            State::Installing | State::Registering => "it is still being added",
            State::Removing => "it is being removed",
            _ if user_now.and_then(|uid| self.stranger(uid)).is_some() => {
                return self.idle_enough_to_repair(now);
            }
            _ => {
                let next = format!("To see how it is, run `fartlek status {}`.", self.name());
                let why = "nothing is wrong with it".to_owned();
                return Err(Refused::NotReady { why, next });
            }
        };
        Err(Refused::NotReady {
            why: why.to_owned(),
            next: self.way_out().advice,
        })
    }

    fn idle_enough_to_repair(&self, now: bool) -> Result<(), Refused> {
        match self.state.work() {
            Some(Work { why, over, end }) if !now => Err(Refused::Busy {
                why,
                next: format!(
                    "Stop it {over} with `fartlek stop {name}`, then repair it. To {end} and \
                     repair it at once, run `fartlek repair {name} --now`.",
                    name = self.name()
                ),
            }),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::Target;
    use crate::account::AccountName;
    use crate::runner::{Blocked, Failed, Identity, Mark, Run, RunnerName, Settings};

    /// A runner whose directory was given to the user id 501.
    fn runner(state: State) -> Runner {
        let identity = Identity::new(
            RunnerName::parse("web").unwrap(),
            Target::parse("acme/web").unwrap(),
            AccountName::parse("ci").unwrap(),
            None,
            None,
        );
        let settings = Settings::new([], [], Run::Running).unwrap();
        let (mark, now) = (Mark::new(1), SystemTime::UNIX_EPOCH);
        let mut runner = Runner::new(identity.unwrap(), mark, settings, state, now, 1);
        runner.uid = Some(501);
        runner
    }

    fn not_ready(checked: &Result<(), Refused>) -> bool {
        matches!(checked, Err(Refused::NotReady { .. }))
    }

    #[test]
    fn run_42_run_49_what_can_be_repaired() {
        let failed = Failed::ALL.map(|reason| State::Failed {
            reason,
            why: "it broke".to_owned(),
        });
        for state in failed {
            let runner = runner(state);
            for user_now in [None, Some(501), Some(503)] {
                assert_eq!(runner.check_repair(user_now, false), Ok(()));
            }
        }
        let resting = [State::Stopped, State::Starting, State::Idle];
        for state in resting.into_iter().chain(Blocked::ALL.map(State::Blocked)) {
            let mut runner = runner(state);
            for now in [false, true] {
                assert_eq!(runner.check_repair(Some(503), now), Ok(()));
                assert!(not_ready(&runner.check_repair(Some(501), now)));
                assert!(not_ready(&runner.check_repair(None, now)));
            }
            // One that never had a directory.
            runner.uid = None;
            assert!(not_ready(&runner.check_repair(Some(503), false)));
        }
        for state in [State::Installing, State::Registering, State::Removing] {
            assert!(not_ready(&runner(state).check_repair(Some(503), true)));
        }
    }

    #[test]
    fn run_49_a_job_is_cancelled_only_with_now() {
        let job = || Some("build".to_owned());
        for state in [State::Busy { job: job() }, State::Draining { job: job() }] {
            let busy = runner(state);
            let Err(Refused::Busy { why, next }) = busy.check_repair(Some(503), false) else {
                panic!("it was not refused");
            };
            assert!(why.contains("`build`"), "{why}");
            assert!(next.contains("`fartlek repair web --now`"), "{next}");
            assert_eq!(busy.check_repair(Some(503), true), Ok(()));
            // It is not a way to cancel the job of a runner that is all right.
            assert!(not_ready(&busy.check_repair(Some(501), true)));
        }
        // It may be running one (RUN-99).
        let unsure = runner(State::Busy { job: None });
        let refused = unsure.check_repair(Some(503), false);
        assert!(matches!(refused, Err(Refused::Busy { .. })), "{refused:?}");
        assert_eq!(unsure.check_repair(Some(503), true), Ok(()));
    }
}
