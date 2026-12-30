//! Several runners that are alike in everything but their names (CFG-3), and what is done to several
//! runners at a time (RUN-92).
//!
//! A pool is nothing but the name that its runners were made from. It is there for as long as one of
//! them is. Whatever takes the name of a runner takes a pool's too (CLI-30), so no pool and no runner
//! have the same name.

use super::{Identity, PoolName, RunnerName};
use crate::Invalid;

/// How many operations on runners go on at the same time (RUN-92).
pub const AT_ONCE: usize = 4;

/// The runners that a name and a `count` stand for, in order, and the name of the pool that they make.
/// One alone makes none, and is called what was given.
pub fn expand(
    name: &RunnerName,
    count: u16,
) -> Result<(Vec<RunnerName>, Option<PoolName>), Invalid> {
    match count {
        0 => Err(Invalid {
            field: "count",
            why: "a count of 0 stands for no runner".to_owned(),
            next: "Give a count of 1 or more, or leave it out for one runner.".to_owned(),
        }),
        1 => Ok((vec![name.clone()], None)),
        _ => {
            let pool = PoolName(name.0.clone());
            let names = (1..=count).map(|number| pool.runner(number));
            let names = names.collect::<Result<_, _>>()?;
            Ok((names, Some(pool)))
        }
    }
}

/// Makes sure that these names, and the one of the pool that they make, are free on this machine. `others`
/// are the names of the runners that there are, each with its pool's, which is empty for one that was made
/// alone.
pub fn check_free(
    names: &[RunnerName],
    pool: Option<&PoolName>,
    others: &[(&str, &str)],
) -> Result<(), Invalid> {
    let is_runner = |name: &str| others.iter().any(|(runner, _)| *runner == name);
    let is_pool = |name: &str| others.iter().any(|(_, pool)| *pool == name);
    for name in names {
        if is_runner(name.as_str()) {
            return Err(name.taken());
        }
        if is_pool(name.as_str()) {
            return Err(name.taken_by_pool());
        }
    }
    match pool.filter(|pool| is_runner(pool.as_str())) {
        Some(pool) => Err(pool.taken_by_runner()),
        None => Ok(()),
    }
}

impl PoolName {
    /// The name of the runner with this number.
    fn runner(&self, number: u16) -> Result<RunnerName, Invalid> {
        let name = format!("{self}-{number}");
        RunnerName::parse(&name).map_err(|_| Invalid {
            field: "name",
            why: format!("a runner of it would be called `{name}`, which is too long"),
            next: "Choose a shorter name.".to_owned(),
        })
    }

    /// What to say when a runner has this name.
    pub fn taken_by_runner(&self) -> Invalid {
        Invalid {
            field: "pool",
            why: format!(
                "this machine already has a runner called `{self}`, and the name could then mean \
                 either"
            ),
            next: "Choose another name. `fartlek ls` shows the ones in use.".to_owned(),
        }
    }
}

impl RunnerName {
    /// What to say when a pool has this name.
    pub fn taken_by_pool(&self) -> Invalid {
        Invalid {
            field: "name",
            why: format!("this machine already has several runners that `{self}` stands for"),
            next: "Choose another name. `fartlek ls` shows the ones in use.".to_owned(),
        }
    }
}

impl Identity {
    /// Makes sure that a runner that belongs to a pool is called as the runners of that pool are.
    pub fn check_pool(&self) -> Result<(), Invalid> {
        let Some(pool) = &self.pool else {
            return Ok(());
        };
        let number = self.name.as_str().strip_prefix(pool.as_str());
        let number = number.and_then(|rest| rest.strip_prefix('-'));
        let is_number = |text: &str| {
            text.parse::<u16>()
                .is_ok_and(|number| number > 0 && number.to_string() == text)
        };
        if number.is_some_and(is_number) {
            return Ok(());
        }
        Err(Invalid {
            field: "pool",
            why: format!("`{}` is not what a runner of `{pool}` is called", self.name),
            next: format!("Call it `{pool}-1`, or `{pool}-` and another number."),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Target;
    use crate::account::AccountName;

    fn name(text: &str) -> RunnerName {
        RunnerName::parse(text).unwrap()
    }

    #[test]
    fn cfg_3_a_count_stands_for_that_many_runners_with_numbers() {
        let (names, pool) = expand(&name("ios-app"), 3).unwrap();
        assert_eq!(names, ["ios-app-1", "ios-app-2", "ios-app-3"].map(name));
        assert_eq!(pool.unwrap().as_str(), "ios-app");
        let one = expand(&name("ios-app"), 1).unwrap();
        assert_eq!(one, (vec![name("ios-app")], None));
        assert_eq!(expand(&name("ios-app"), 0).unwrap_err().field, "count");
        // The longest one decides.
        let long = name(&"a".repeat(61));
        assert_eq!(expand(&long, 9).unwrap().0.len(), 9);
        assert_eq!(expand(&long, 10).unwrap_err().field, "name");
    }

    #[test]
    fn cfg_3_a_runner_of_a_pool_has_the_pool_s_name_and_a_number() {
        let check = |runner: &str, pool: Option<&str>| {
            let identity = Identity::new(
                name(runner),
                Target::parse("acme/web").unwrap(),
                AccountName::parse("ci").unwrap(),
                None,
                pool.map(|pool| PoolName::parse(pool).unwrap()),
            );
            identity.unwrap().check_pool().map_err(|error| error.field)
        };
        for (runner, pool) in [
            ("web", None),
            ("web-1", Some("web")),
            ("a-1-20", Some("a-1")),
        ] {
            assert_eq!(check(runner, pool), Ok(()), "{runner}");
        }
        for runner in ["web", "web-", "web-0", "web-01", "web-a", "web1", "api-1"] {
            assert_eq!(check(runner, Some("web")), Err("pool"), "{runner}");
        }
    }
}
