//! What may be asked of a simulated daemon: operations that only pretend to work, runners that
//! do not exist, and a fake GitHub that goes wrong.

use std::time::{Duration, SystemTime};

use crate::account::AccountName;
use crate::runner::{
    Blocked, Failed, Identity, Job, JobEnded, JobResult, Mark, PoolName, Run, Runner, RunnerName,
    Settings, State,
};
use crate::{Invalid, Target};

/// The steps of a pretend operation, in order.
pub const STEPS: [&str; 4] = ["prepare", "register", "configure", "finish"];

/// The last step that needs the secret, if the operation was given one.
pub const LAST_WITH_SECRET: &str = "register";

const LONGEST_NAME: usize = 64;
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// What a pretend runner prints at once at most. It is more than a log keeps.
const MOST_LINES: u32 = 1_000_000;
const LONGEST_LINE: u32 = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PretendRequest {
    pub name: String,
    pub step_time: Duration,
    pub fail_at: Option<&'static str>,
    pub hold: Option<Hold>,
}

/// Where the operation waits to be killed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hold {
    pub step: &'static str,
    pub moment: Moment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moment {
    Before,
    /// The step took effect, and nobody has recorded it.
    After,
    BeforeUndo,
    AfterUndo,
}

impl PretendRequest {
    /// `hold` is a step's name, and a moment if a known one was given.
    pub fn new(
        name: &str,
        step_time: Duration,
        fail_at: &str,
        hold: Option<(&str, Option<Moment>)>,
    ) -> Result<Self, Invalid> {
        if !is_name(name) {
            return Err(Invalid {
                field: "name",
                why: format!("{name:?} cannot be a name"),
                next: format!(
                    "Use 1 to {LONGEST_NAME} lower-case letters, digits, `-`, `_` and `.`, \
                     starting with a letter or a digit."
                ),
            });
        }
        let step_time = at_most_longest("step_milliseconds", "a step", step_time)?;
        let fail_at = match fail_at {
            "" => None,
            step => Some(step_named("fail_at", step)?),
        };
        let hold = match hold {
            None => None,
            Some((step, moment)) => Some(Hold {
                step: step_named("hold.step", step)?,
                moment: moment.ok_or_else(|| Invalid {
                    field: "hold.moment",
                    why: "it does not say when to wait".to_owned(),
                    next: "Choose before or after the step, or before or after undoing it."
                        .to_owned(),
                })?,
            }),
        };
        Ok(Self {
            name: name.to_owned(),
            step_time,
            fail_at,
            hold,
        })
    }
}

/// What a pretend runner can be told to do, as if something had happened to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    /// Start a job with this name, as if GitHub had sent one.
    StartJob(String),
    /// End the job it runs, with this result.
    FinishJob(String),
    /// End with this code, without having been asked to stop.
    End(u8),
    /// From now on, go on when asked to stop.
    RefuseToStop,
    /// Notice that GitHub does not know it any more.
    LoseRegistration,
    /// Print its environment, as a job could.
    PrintEnvironment,
    /// Print exactly this.
    Print(Vec<u8>),
    /// Print `line 1`, `line 2` and so on, each filled up with dots to a length.
    PrintLines { count: u32, length: u32 },
    /// Write a file with this name into its home, as a job that caches something does.
    Cache(String),
}

impl Order {
    /// The line that it is written as for the runner to read.
    pub fn line(&self) -> String {
        match self {
            Self::StartJob(name) => format!("start-job {name}"),
            Self::FinishJob(result) => format!("finish-job {result}"),
            Self::End(code) => format!("end {code}"),
            Self::RefuseToStop => "refuse-to-stop".to_owned(),
            Self::LoseRegistration => "lose-registration".to_owned(),
            Self::PrintEnvironment => "print-environment".to_owned(),
            Self::Print(bytes) => {
                let bytes = bytes.iter().map(|byte| format!("{byte:02x}"));
                format!("print {}", bytes.collect::<String>())
            }
            Self::PrintLines { count, length } => format!("print-lines {count} {length}"),
            Self::Cache(name) => format!("cache {name}"),
        }
    }

    pub fn parse(line: &str) -> Option<Self> {
        let (order, rest) = line.split_once(' ').unwrap_or((line, ""));
        let text = || (!rest.is_empty() && !rest.contains(char::is_control)).then(|| rest.into());
        Some(match order {
            "start-job" => Self::StartJob(text()?),
            "finish-job" => Self::FinishJob(text()?),
            "end" => Self::End(rest.parse().ok()?),
            "refuse-to-stop" => Self::RefuseToStop,
            "lose-registration" => Self::LoseRegistration,
            "print-environment" => Self::PrintEnvironment,
            "print" => Self::Print(from_hex(rest)?),
            "print-lines" => {
                let (count, length) = rest.split_once(' ')?;
                let (count, length) = (count.parse().ok()?, length.parse().ok()?);
                let sensible = count <= MOST_LINES && length <= LONGEST_LINE;
                sensible.then_some(Self::PrintLines { count, length })?
            }
            // Only a name, so that it leads nowhere else.
            "cache" => is_name(rest).then(|| Self::Cache(rest.to_owned()))?,
            _ => return None,
        })
    }
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digit = |c: &u8| char::from(*c).to_digit(16);
    let byte = |pair: &[u8]| match pair {
        [high, low] => u8::try_from(digit(high)? * 16 + digit(low)?).ok(),
        _ => None,
    };
    text.as_bytes().chunks(2).map(byte).collect()
}

/// Finds a call of the fake GitHub by its name. `known` is every call it answers.
pub fn github_call<'a>(name: &str, known: &[&'a str]) -> Result<&'a str, Invalid> {
    let found = known.iter().find(|known| **known == name);
    found.copied().ok_or_else(|| Invalid {
        field: "call",
        why: format!("the fake GitHub does not answer {name:?}"),
        next: format!("It answers {}.", known.join(", ")),
    })
}

/// What to say about a target that the fake GitHub does not have.
pub fn unknown_target(target: &Target) -> Invalid {
    Invalid {
        field: "repository",
        why: format!("the fake GitHub has no {target}"),
        next: "Name one that it has.".to_owned(),
    }
}

/// How long the fake GitHub waits before it answers.
pub fn github_slowness(time: Duration) -> Result<Duration, Invalid> {
    at_most_longest("slow_milliseconds", "a call", time)
}

/// The state of a pretend runner, and since when it is in it. `since` is `None` if nothing was
/// said, and `Some(None)` if what was said is no moment.
pub fn runner_status(
    state: &str,
    reason: &str,
    job: &str,
    why: &str,
    since: Option<Option<SystemTime>>,
    now: SystemTime,
) -> Result<(State, SystemTime), Invalid> {
    let given = |text: &str| (!text.is_empty()).then(|| text.to_owned());
    let known = State::from_parts(state, given(reason).as_deref(), given(job), given(why));
    // The simulation has no words for one that nobody knows enough about (RUN-99).
    let known = known.filter(|known| !known.is_unsure());
    let known = known.ok_or_else(|| Invalid {
        field: "status",
        why: "it does not say what state the runner is in".to_owned(),
        next: "Give a state. A busy or draining runner also needs a job, a blocked one a \
               reason, and one that has failed a reason and why."
            .to_owned(),
    })?;
    let since = since.unwrap_or(Some(now)).filter(|since| *since <= now);
    let since = since.ok_or_else(|| Invalid {
        field: "status.since",
        why: "a runner cannot have entered its state in the future".to_owned(),
        next: "Give a moment that has passed, or none.".to_owned(),
    })?;
    Ok((known, since))
}

/// The users that every pretend machine has besides root and the person who started it. A new
/// one also has an account for each, by the same name, which its runners use.
pub const USERS: [&str; 2] = ["ci", "desktop"];

/// What a new pretend machine has on it, so that there is something to look at.
pub fn runners(now: SystemTime) -> Result<Vec<Runner>, Invalid> {
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    let runner = |name: &str, target, account, state, seconds| {
        let pool = name.starts_with("ios-app-").then_some("ios-app");
        let identity = Identity::new(
            RunnerName::parse(name)?,
            Target::parse(target)?,
            AccountName::parse(account)?,
            None,
            pool.map(PoolName::parse).transpose()?,
        )?;
        let identity = identity.with_gui(name == "mac-app");
        let run = match state {
            State::Stopped => Run::Stopped,
            _ => Run::Running,
        };
        let settings = Settings::new(pool.map(|_| "xcode"), [], run)?;
        let since = now - Duration::from_secs(seconds);
        Ok(move |mark| Runner::new(identity, mark, settings, state, since, 1))
    };
    let busy = State::Busy {
        job: Some("build-and-test / ios".to_owned()),
    };
    let lost = State::Failed {
        reason: Failed::RegistrationLost,
        why: "GitHub does not know its registration any more".to_owned(),
    };
    let no_session = State::Blocked(Blocked::SessionRequired);
    [
        runner("api", "acme/api", "ci", lost, 3 * HOUR),
        runner("ios-app-1", "acme/ios-app", "ci", busy, 12 * MINUTE),
        runner("ios-app-2", "acme/ios-app", "ci", State::Idle, 41 * MINUTE),
        runner("mac-app", "acme/mac-app", "desktop", no_session, 6 * MINUTE),
        runner("shared", "example-org", "ci", State::Stopped, 26 * HOUR),
        runner("web", "acme/web", "ci", State::Idle, 2 * HOUR),
    ]
    .into_iter()
    .zip(1..)
    // They were never registered, so nothing has to tell their marks from others.
    .map(|(runner, number)| Ok(runner?(Mark::new(number))))
    .collect()
}

/// What the runners of a new pretend machine did, oldest first. The one that is busy still runs its
/// last job.
pub fn jobs(now: SystemTime) -> Result<Vec<(RunnerName, Vec<Job>)>, Invalid> {
    use JobResult::{Canceled, Failed, Succeeded};
    const MINUTE: u64 = 60;
    const HOUR: u64 = 60 * MINUTE;
    const DAY: u64 = 24 * HOUR;
    // How long ago it started, how long it took, and how it ended.
    let job = |name: &str, ago: u64, end: Option<(u64, JobResult)>| {
        let started_at = now - Duration::from_secs(ago);
        Job {
            name: name.to_owned(),
            started_at,
            ended: end.map(|(took, result)| JobEnded {
                at: started_at + Duration::from_secs(took),
                result,
            }),
        }
    };
    const IOS: &str = "build-and-test / ios";
    [
        (
            "ios-app-1",
            vec![
                job(IOS, 2 * DAY, Some((14 * MINUTE + 3, Succeeded))),
                job(IOS, 5 * HOUR, Some((9 * MINUTE + 41, Failed))),
                job(IOS, 12 * MINUTE, None),
            ],
        ),
        (
            "ios-app-2",
            vec![
                job(IOS, 26 * HOUR, Some((13 * MINUTE, Succeeded))),
                job("lint", 42 * MINUTE, Some((58, Succeeded))),
            ],
        ),
        (
            "web",
            vec![
                job(
                    "deploy (staging)",
                    3 * DAY,
                    Some((4 * MINUTE + 12, Canceled)),
                ),
                job("test", 2 * HOUR + 3 * MINUTE, Some((3 * MINUTE, Succeeded))),
            ],
        ),
    ]
    .into_iter()
    .map(|(name, jobs)| Ok((RunnerName::parse(name)?, jobs)))
    .collect()
}

fn at_most_longest(field: &'static str, what: &str, time: Duration) -> Result<Duration, Invalid> {
    if time <= LONGEST_WAIT {
        return Ok(time);
    }
    Err(Invalid {
        field,
        why: format!("{what} cannot take {} milliseconds", time.as_millis()),
        next: format!("Use at most {}.", LONGEST_WAIT.as_millis()),
    })
}

/// The name becomes a directory's name, so it cannot hold a path.
fn is_name(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    name.len() <= LONGEST_NAME
        && name.starts_with(plain)
        && name.chars().all(|c| plain(c) || "-_.".contains(c))
}

fn step_named(field: &'static str, name: &str) -> Result<&'static str, Invalid> {
    let found = STEPS.into_iter().find(|step| *step == name);
    found.ok_or_else(|| Invalid {
        field,
        why: format!("there is no step called {name:?}"),
        next: format!("The steps are {}.", STEPS.join(", ")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn dmn_31_each_field_that_cannot_be_used_is_named() {
        let long = "a".repeat(65);
        let field = |request: Result<PretendRequest, Invalid>| request.unwrap_err().field;
        for name in ["", "A", "..", ".a", "a/b", "a b", "a\0", "ä", long.as_str()] {
            let request = PretendRequest::new(name, SECOND, "", None);
            assert_eq!(field(request), "name", "{name:?}");
        }
        let request = |time, fail_at, hold| PretendRequest::new("a", time, fail_at, hold);
        assert_eq!(field(request(SECOND * 61, "", None)), "step_milliseconds");
        assert_eq!(field(request(SECOND, "sleep", None)), "fail_at");
        let hold = Some(("sleep", Some(Moment::After)));
        assert_eq!(field(request(SECOND, "", hold)), "hold.step");
        let hold = Some(("finish", None));
        assert_eq!(field(request(SECOND, "", hold)), "hold.moment");
    }

    #[test]
    fn an_order_for_a_pretend_runner_is_one_line_that_can_be_read_back() {
        for order in [
            Order::StartJob("build / test".to_owned()),
            Order::FinishJob("Succeeded".to_owned()),
            Order::End(3),
            Order::RefuseToStop,
            Order::LoseRegistration,
            Order::PrintEnvironment,
            Order::Print(b"\x1b[2J\n\xff\0".to_vec()),
            Order::Print(vec![]),
            Order::PrintLines {
                count: 1_000_000,
                length: 1000,
            },
            Order::Cache("npm.tgz".to_owned()),
        ] {
            assert_eq!(Order::parse(&order.line()), Some(order));
        }
        for wrong in [
            "",
            "start-job",
            "start-job a\nb",
            "end 256",
            "sleep",
            "print 1",
            "print é",
            "print-lines 1",
            "print-lines 1000001 1",
            "print-lines 1 1001",
            "cache",
            "cache ../npm",
            "cache a/b",
        ] {
            assert_eq!(Order::parse(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn dmn_31_a_fault_of_the_fake_github_is_checked_too() {
        let known = ["GET /user", "GET /user/orgs"];
        assert_eq!(github_call("GET /user", &known), Ok("GET /user"));
        let invalid = github_call("GET /users", &known).unwrap_err();
        assert_eq!(invalid.field, "call");
        assert_eq!(invalid.next, "It answers GET /user, GET /user/orgs.");
        assert_eq!(github_slowness(SECOND * 60), Ok(SECOND * 60));
        let invalid = github_slowness(SECOND * 61).unwrap_err();
        assert_eq!(invalid.field, "slow_milliseconds");
    }

    #[test]
    fn dmn_31_a_pretend_runner_s_status_has_to_make_sense() {
        let now = SystemTime::UNIX_EPOCH + SECOND;
        let status = |state, reason, since| runner_status(state, reason, "", "", since, now);
        assert_eq!(status("idle", "", None), Ok((State::Idle, now)));
        let blocked = status("blocked", "account-missing", Some(Some(now - SECOND)));
        let expected = State::Blocked(Blocked::AccountMissing);
        assert_eq!(blocked, Ok((expected, now - SECOND)));
        for (state, reason) in [
            ("unspecified", ""),
            ("busy", ""),
            ("blocked", "unspecified"),
        ] {
            assert_eq!(status(state, reason, None).unwrap_err().field, "status");
        }
        for since in [None, Some(now + SECOND)] {
            let invalid = status("idle", "", Some(since)).unwrap_err();
            assert_eq!(invalid.field, "status.since");
        }
    }

    #[test]
    fn a_new_pretend_machine_has_runners_in_different_states() {
        let now = SystemTime::UNIX_EPOCH + SECOND * 1_000_000;
        let runners = runners(now).unwrap();
        let mut states: Vec<_> = runners.iter().map(|r| r.state().name()).collect();
        for runner in &runners {
            let account = runner.identity().account().as_str();
            assert!(USERS.contains(&account), "{account}");
        }
        states.sort_unstable();
        states.dedup();
        assert_eq!(states, ["blocked", "busy", "failed", "idle", "stopped"]);
    }

    #[test]
    fn a_new_pretend_machine_has_a_history_that_fits_its_runners() {
        let now = SystemTime::UNIX_EPOCH + SECOND * 1_000_000;
        let jobs = jobs(now).unwrap();
        for runner in runners(now).unwrap() {
            let jobs = jobs.iter().find(|(name, _)| name == runner.name());
            let running = jobs.and_then(|(_, jobs)| jobs.iter().find(|job| job.ended.is_none()));
            assert_eq!(runner.state().job(), running.map(|job| &*job.name));
            if let Some(job) = running {
                assert_eq!(runner.since(), job.started_at);
            }
        }
    }

    #[test]
    fn dmn_31_what_can_be_used_is_kept_as_it_is() {
        let hold = Some(("finish", Some(Moment::After)));
        let request = PretendRequest::new("ios-app_2.0", SECOND * 60, "register", hold).unwrap();
        assert_eq!(request.name, "ios-app_2.0");
        assert_eq!(request.fail_at, Some("register"));
        assert_eq!(request.hold.unwrap().step, "finish");
    }
}
