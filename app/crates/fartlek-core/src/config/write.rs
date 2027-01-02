//! A file that describes a machine as it is (CFG-40).

use std::collections::BTreeSet;

use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

use super::{Condition, KnownAccount, KnownRunner, Machine, Metrics, User, VERSION};
use crate::config::AccountState;
use crate::runner::size_in_words;
use crate::runner::{Arch, EnvName, Identity, PoolName, Run};
use crate::{Target, exact_duration, looks_like_token};

impl Machine {
    /// The text of a file with which nothing has to be changed on this machine. What is being removed is
    /// not in it.
    pub fn to_file(&self) -> String {
        let mut file = DocumentMut::new();
        file.insert("version", value(i64::from(VERSION)));

        let mut storage = Table::new();
        let root = self.storage_root.path().to_string_lossy();
        storage.insert("root", value(&*root));
        file.insert("storage", Item::Table(storage));

        if let Metrics::At(listen) = self.metrics {
            let mut metrics = Table::new();
            metrics.insert("listen", value(listen.to_string()));
            file.insert("metrics", Item::Table(metrics));
        }

        let mut accounts = Table::new();
        accounts.set_implicit(true);
        for account in self.accounts.iter().filter(|account| stays(account)) {
            accounts.insert(account.name.as_str(), Item::Table(described(account)));
        }
        if !accounts.is_empty() {
            file.insert("accounts", Item::Table(accounts));
        }

        let mut entries = ArrayOfTables::new();
        for (name, count, runner) in self.entries() {
            entries.push(entry(name, count, runner));
        }
        if !entries.is_empty() {
            file.insert("runners", Item::ArrayOfTables(entries));
        }
        file.to_string()
    }

    /// What is not as it should be, so that applying the file changes it or leaves it out, and what should
    /// not be in a file. Each is one or more whole sentences.
    pub fn not_for_a_file(&self) -> Vec<String> {
        let mut warnings = vec![];
        for account in &self.accounts {
            let name = &account.name;
            match account.state {
                AccountState::Ready => {}
                AccountState::Creating => warnings.push(format!(
                    "The account `{name}` is not created to the end. Applying the file finishes it."
                )),
                AccountState::Deleting => warnings.push(format!(
                    "The account `{name}` is being deleted, so it is not in the file."
                )),
            }
        }
        for runner in &self.runners {
            let name = runner.identity.name();
            match &runner.condition {
                Condition::Whole => {}
                Condition::Broken(_) => warnings.push(format!(
                    "The runner `{name}` has failed. Applying the file repairs it."
                )),
                Condition::Removing => {
                    warnings.push(format!(
                        "The runner `{name}` is being removed, so it is not in the file."
                    ));
                    continue;
                }
            }
            let env = runner.settings.env.iter();
            // CFG-7.
            for (variable, _) in env.filter(|(name, value)| looks_like_secret(name, value)) {
                warnings.push(format!(
                    "The variable `{variable}` of the runner `{name}` looks like a secret, and it is \
                     in the file. Keep the file to yourself, or take the variable away with \
                     `fartlek env {name} --unset {variable}`."
                ));
            }
        }
        warnings
    }

    /// Each runner, or several that are one entry with a `count` (CFG-41): the name of the entry, the count
    /// if there is one, and a runner that it describes.
    fn entries(&self) -> Vec<(&str, Option<usize>, &KnownRunner)> {
        let there = self.runners.iter();
        let there: Vec<_> = there
            .filter(|r| r.condition != Condition::Removing)
            .collect();
        let mut entries = vec![];
        let mut done = BTreeSet::new();
        for runner in &there {
            if let Some(pool) = runner.identity.pool() {
                let of_pool = there.iter().filter(|r| r.identity.pool() == Some(pool));
                let of_pool: Vec<&KnownRunner> = of_pool.copied().collect();
                if is_one_entry(pool, &of_pool) {
                    if done.insert(pool) {
                        entries.push((pool.as_str(), Some(of_pool.len()), *runner));
                    }
                    continue;
                }
            }
            entries.push((runner.identity.name().as_str(), None, *runner));
        }
        entries
    }
}

/// Whether a variable may hold something that is not for everyone to see, by its name or by what it holds.
/// A false alarm, as for `KEYBOARD`, does little harm.
fn looks_like_secret(name: &EnvName, value: &str) -> bool {
    const NAMES: [&str; 4] = ["TOKEN", "SECRET", "PASSWORD", "KEY"];
    let name = name.as_str().to_ascii_uppercase();
    looks_like_token(value) || NAMES.iter().any(|secret| name.contains(secret))
}

/// Whether a `count` gives just these runners: they are alike, and no number is missing.
fn is_one_entry(pool: &PoolName, runners: &[&KnownRunner]) -> bool {
    let alike = |one: &KnownRunner, other: &KnownRunner| {
        let (a, b) = (&one.identity, &other.identity);
        // Each Linux runner has an account of its own.
        let account = |one: &Identity| (!one.linux()).then(|| one.account().clone());
        (a.target(), account(a), a.group(), a.gui(), a.arch())
            == (b.target(), account(b), b.group(), b.gui(), b.arch())
            && one.settings == other.settings
    };
    let names: BTreeSet<_> = runners.iter().map(|r| r.identity.name().as_str()).collect();
    let every_number = (1..=runners.len()).all(|number| {
        let name = format!("{pool}-{number}");
        names.contains(name.as_str())
    });
    // One alone would be called by the name that is given.
    runners.len() > 1 && every_number && runners.windows(2).all(|two| alike(two[0], two[1]))
}

fn stays(account: &KnownAccount) -> bool {
    account.state != AccountState::Deleting
}

fn described(account: &KnownAccount) -> Table {
    let mut table = Table::new();
    match &account.user {
        User::Managed => {
            table.insert("kind", value("managed"));
        }
        User::Existing(user) => {
            table.insert("kind", value("existing"));
            table.insert("user", value(user.as_str()));
        }
    }
    if let Some(path) = &account.path {
        table.insert("path", value(path.as_str()));
    }
    table
}

fn entry(name: &str, count: Option<usize>, runner: &KnownRunner) -> Table {
    let KnownRunner {
        identity, settings, ..
    } = runner;
    let mut table = Table::new();
    table.insert("name", value(name));
    let key = match identity.target() {
        Target::Repository(_) => "repo",
        Target::Organisation(_) => "org",
    };
    table.insert(key, value(identity.target().to_string()));
    if identity.linux() {
        table.insert("linux", value(true));
        if let Some(arch) = identity.arch().filter(|arch| *arch != Arch::default()) {
            table.insert("arch", value(arch.name()));
        }
    } else {
        table.insert("account", value(identity.account().as_str()));
    }
    let machine = &settings.machine;
    if let Some(cpus) = machine.cpus {
        table.insert("cpus", value(i64::from(cpus)));
    }
    for (key, size) in [("memory", machine.memory), ("disk", machine.disk)] {
        if let Some(size) = size {
            table.insert(key, value(size_in_words(size)));
        }
    }
    if let Some(limit) = machine.time_limit {
        table.insert("time-limit", value(exact_duration(limit)));
    }
    if let Some(group) = identity.group() {
        table.insert("group", value(group.as_str()));
    }
    if identity.gui() {
        table.insert("gui", value(true));
    }
    if !settings.labels.is_empty() {
        let labels: Array = settings.labels.iter().map(|label| label.as_str()).collect();
        table.insert("labels", value(labels));
    }
    if settings.run == Run::Stopped {
        table.insert("run", value(settings.run.name()));
    }
    if let Some(count) = count.and_then(|count| i64::try_from(count).ok()) {
        table.insert("count", value(count));
    }
    if !settings.env.is_empty() {
        let mut env = Table::new();
        for (name, text) in &settings.env {
            env.insert(name.as_str(), value(text));
        }
        table.insert("env", Item::Table(env));
    }
    table
}

#[cfg(test)]
mod tests;
