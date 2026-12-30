//! What is to happen to the variables of a runner's jobs.
//!
//! It says what to set and what to take away, and not what is left, so that whoever asks for it need
//! not know what else is there. Two people's changes then both hold, in whichever order they are made
//! (RUN-3).

use std::collections::{BTreeMap, BTreeSet};

use super::{EnvName, Run, Settings};
use crate::Invalid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvChange {
    set: BTreeMap<EnvName, String>,
    unset: BTreeSet<EnvName>,
    /// Whether to take away all that are not set here.
    clear: bool,
}

impl EnvChange {
    /// Checks names and values as they were given (RUN-4).
    pub fn new<'a>(
        set: impl IntoIterator<Item = (&'a str, &'a str)>,
        unset: impl IntoIterator<Item = &'a str>,
        clear: bool,
    ) -> Result<Self, Invalid> {
        let set = Settings::new([], set, Run::Stopped)?.env;
        let unset = unset.into_iter().map(EnvName::parse);
        let unset = unset.collect::<Result<BTreeSet<_>, _>>()?;
        if let Some(both) = unset.iter().find(|name| set.contains_key(name)) {
            return Err(Invalid {
                field: "unset",
                why: format!("`{both}` is to be both set and taken away"),
                next: "Leave out one of the two.".to_owned(),
            });
        }
        Ok(Self { set, unset, clear })
    }

    /// Whether it leaves every runner as it is.
    pub fn is_empty(&self) -> bool {
        self.set.is_empty() && self.unset.is_empty() && !self.clear
    }

    /// The variables to set, with their values.
    pub fn set(&self) -> &BTreeMap<EnvName, String> {
        &self.set
    }

    /// The variables to take away by name.
    pub fn unset(&self) -> &BTreeSet<EnvName> {
        &self.unset
    }

    /// Whether all are taken away that are not set.
    pub fn clears(&self) -> bool {
        self.clear
    }

    /// Whether a runner that has this variable loses it.
    pub fn takes_away(&self, name: &str) -> bool {
        let is_set = self.set.keys().any(|set| set.as_str() == name);
        !is_set && (self.clear || self.unset.iter().any(|unset| unset.as_str() == name))
    }

    pub fn apply_to(&self, env: &mut BTreeMap<EnvName, String>) {
        env.retain(|name, _| !self.takes_away(name.as_str()));
        env.extend(self.set.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(all: &[(&str, &str)]) -> BTreeMap<EnvName, String> {
        let settings = Settings::new([], all.iter().copied(), Run::Stopped);
        settings.unwrap().env
    }

    fn change(set: &[(&str, &str)], unset: &[&str], clear: bool) -> EnvChange {
        EnvChange::new(set.iter().copied(), unset.iter().copied(), clear).unwrap()
    }

    #[test]
    fn run_3_changes_of_different_variables_both_hold_in_either_order() {
        let before = env(&[("KEEP", "0"), ("OLD", "0")]);
        let (one, other) = (
            change(&[("A", "1")], &["OLD", "GONE"], false),
            change(&[("B", "2")], &[], false),
        );
        for order in [[&one, &other], [&other, &one]] {
            let mut after = before.clone();
            order.iter().for_each(|change| change.apply_to(&mut after));
            assert_eq!(after, env(&[("A", "1"), ("B", "2"), ("KEEP", "0")]));
        }
    }

    #[test]
    fn run_3_clearing_leaves_what_is_set_with_it() {
        let mut after = env(&[("A", "0"), ("B", "0")]);
        let clearing = change(&[("A", "1")], &[], true);
        assert!(clearing.takes_away("B") && !clearing.takes_away("A"));
        clearing.apply_to(&mut after);
        assert_eq!(after, env(&[("A", "1")]));
        assert!(!clearing.is_empty() && change(&[], &[], false).is_empty());
    }

    #[test]
    fn run_4_a_change_that_makes_no_sense_is_refused() {
        for (set, unset) in [
            (&[("GITHUB_TOKEN", "hunter2")][..], &[][..]),
            (&[], &["RUNNER_X"]),
            (&[("A", "hunter2")], &["A"]),
        ] {
            let refused = EnvChange::new(set.iter().copied(), unset.iter().copied(), false);
            assert!(!refused.unwrap_err().why.contains("hunter2"));
        }
    }
}
