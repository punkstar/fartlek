//! What may be asked of a simulated daemon: operations that only pretend to work, and a fake
//! GitHub that goes wrong.

use std::time::Duration;

use crate::Invalid;

/// The steps of a pretend operation, in order.
pub const STEPS: [&str; 4] = ["prepare", "register", "configure", "finish"];

/// The last step that needs the secret, if the operation was given one.
pub const LAST_WITH_SECRET: &str = "register";

const LONGEST_NAME: usize = 64;
const LONGEST_WAIT: Duration = Duration::from_secs(60);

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

/// Finds a call of the fake GitHub by its name. `known` is every call it answers.
pub fn github_call<'a>(name: &str, known: &[&'a str]) -> Result<&'a str, Invalid> {
    let found = known.iter().find(|known| **known == name);
    found.copied().ok_or_else(|| Invalid {
        field: "call",
        why: format!("the fake GitHub does not answer {name:?}"),
        next: format!("It answers {}.", known.join(", ")),
    })
}

/// How long the fake GitHub waits before it answers.
pub fn github_slowness(time: Duration) -> Result<Duration, Invalid> {
    at_most_longest("slow_milliseconds", "a call", time)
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
    fn dmn_31_what_can_be_used_is_kept_as_it_is() {
        let hold = Some(("finish", Some(Moment::After)));
        let request = PretendRequest::new("ios-app_2.0", SECOND * 60, "register", hold).unwrap();
        assert_eq!(request.name, "ios-app_2.0");
        assert_eq!(request.fail_at, Some("register"));
        assert_eq!(request.hold.unwrap().step, "finish");
    }
}
