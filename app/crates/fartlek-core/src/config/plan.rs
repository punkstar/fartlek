//! What has to change to make a machine as a file says (CFG-20 to CFG-23).
//!
//! Nothing here looks at the machine. Whoever calls this has asked the daemon how it is, and GitHub
//! about the targets that [`Plan::targets`] names.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Display;

use super::{Account, File, Metrics, Problem, Refused, Runner, User};
use crate::account::{AccountName, SearchPath};
use crate::runner::{
    self, Arch, EnvName, Identity, Label, Mac, Run, RunnerName, Settings, check_desktop,
    size_in_words, warn_of_one_desktop,
};
use crate::storage::{self, StorageRoot};
use crate::{Target, exact_duration};

/// The machine as it is.
#[derive(Clone, Debug)]
pub struct Machine {
    /// Whether it is a pretend one.
    pub simulated: bool,
    pub storage_root: StorageRoot,
    pub metrics: Metrics,
    /// What its Linux runners share.
    pub mac: Mac,
    /// Whether those can be for x64 (LNX-64).
    pub has_translator: bool,
    /// Without the ones of Linux runners, which come and go with those (LNX-2).
    pub accounts: Vec<KnownAccount>,
    pub runners: Vec<KnownRunner>,
}

/// An account that the machine has.
#[derive(Clone, Debug)]
pub struct KnownAccount {
    pub name: AccountName,
    pub user: User,
    pub path: Option<SearchPath>,
    pub state: AccountState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountState {
    Ready,
    /// It was not created to the end.
    Creating,
    /// It was not deleted to the end.
    Deleting,
}

/// A runner that the machine has.
#[derive(Clone, Debug)]
pub struct KnownRunner {
    pub identity: Identity,
    pub settings: Settings,
    pub condition: Condition,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    /// Whatever it is doing, it needs nothing but its settings.
    Whole,
    /// It is not registered, or not any more, and has to be repaired. Says why, to complete "because …".
    Broken(String),
    Removing,
}

/// A target for which no runner can be registered.
#[derive(Clone, Debug)]
pub struct Unusable {
    pub target: Target,
    /// Completes "because …".
    pub why: String,
    pub next: String,
}

/// Something that a plan is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Thing {
    /// Where runners' files go. There is only one.
    Storage(StorageRoot),
    /// Whether Prometheus can read metrics. There is only one.
    Metrics(Metrics),
    Account(AccountName),
    Runner(RunnerName),
}

/// The groups in which changes are shown (CFG-20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Create,
    Change,
    Replace,
    Remove,
}

/// One change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// Only while nothing is in the one there is (STO-14).
    ChooseStorage {
        root: StorageRoot,
        instead_of: StorageRoot,
    },
    ServeMetrics {
        metrics: Metrics,
        instead_of: Metrics,
    },
    CreateAccount {
        account: Account,
        /// Whether some of it is there already, and is finished.
        begun: bool,
        /// Whether what is there has a `PATH` that it should not have.
        resets_path: bool,
    },
    SetPath {
        account: AccountName,
        path: Option<SearchPath>,
    },
    CreateRunner(Runner),
    ChangeRunner(RunnerChange),
    /// Removes it, and then creates it.
    ReplaceRunner {
        runner: Runner,
        /// What is different.
        because: Vec<String>,
    },
    RemoveRunner(RunnerName),
    RemoveAccount {
        account: AccountName,
        managed: bool,
    },
}

/// What changes about a runner that stays the one it is. `None` for what stays too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunnerChange {
    pub name: RunnerName,
    /// Whether it is a Linux runner, whose labels and repair need nothing of GitHub.
    pub linux: bool,
    pub labels: Option<BTreeSet<Label>>,
    pub env: Option<BTreeMap<EnvName, String>>,
    pub run: Option<Run>,
    /// What a Linux runner's machines may use.
    pub machine: Option<runner::Machine>,
    /// Why it has to be repaired, if it does.
    pub repair: Option<String>,
    details: Vec<String>,
}

/// Something that the file asks for and that cannot be had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Impossible {
    pub thing: Thing,
    /// Completes "because …".
    pub why: String,
    /// Whole sentences.
    pub next: String,
}

/// Something that is not in the file and stays (CFG-23).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LeftAlone {
    pub thing: Thing,
    /// Why it stays although such things are to be removed. Completes "because …".
    pub why: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    /// In an order that works: the storage root first, then metrics, accounts before the runners that use
    /// them, and what goes before what may take its name.
    pub changes: Vec<Change>,
    pub impossible: Vec<Impossible>,
    pub left_alone: Vec<LeftAlone>,
    /// What to think about before the changes are made.
    pub warnings: Vec<String>,
}

/// Why there is no plan at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoPlan {
    /// The file names something that is nowhere.
    File(Refused),
    /// The storage root is another one, and cannot be changed (CFG-22, STO-14).
    Storage {
        /// Completes "because …".
        why: String,
        next: String,
    },
}

impl Thing {
    /// What it is, in a word.
    pub fn word(&self) -> &'static str {
        match self {
            Self::Storage(_) => "storage",
            Self::Metrics(_) => "metrics",
            Self::Account(_) => "account",
            Self::Runner(_) => "runner",
        }
    }

    /// Its name, the path of the storage root, or where metrics are served.
    pub fn name(&self) -> Cow<'_, str> {
        match self {
            Self::Storage(root) => root.path().to_string_lossy(),
            Self::Metrics(metrics) => metrics.to_string().into(),
            Self::Account(name) => name.as_str().into(),
            Self::Runner(name) => name.as_str().into(),
        }
    }
}

impl Kind {
    pub const ALL: [Self; 4] = [Self::Create, Self::Change, Self::Replace, Self::Remove];

    pub fn word(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Change => "change",
            Self::Replace => "replace",
            Self::Remove => "remove",
        }
    }
}

impl Change {
    pub fn kind(&self) -> Kind {
        match self {
            Self::CreateAccount { .. } | Self::CreateRunner(_) => Kind::Create,
            Self::ChooseStorage { .. }
            | Self::ServeMetrics { .. }
            | Self::SetPath { .. }
            | Self::ChangeRunner(_) => Kind::Change,
            Self::ReplaceRunner { .. } => Kind::Replace,
            Self::RemoveRunner(_) | Self::RemoveAccount { .. } => Kind::Remove,
        }
    }

    pub fn thing(&self) -> Thing {
        match self {
            Self::ChooseStorage { root, .. } => Thing::Storage(root.clone()),
            Self::ServeMetrics { metrics, .. } => Thing::Metrics(*metrics),
            Self::CreateAccount { account, .. } => Thing::Account(account.name.clone()),
            Self::SetPath { account, .. } | Self::RemoveAccount { account, .. } => {
                Thing::Account(account.clone())
            }
            Self::CreateRunner(runner) | Self::ReplaceRunner { runner, .. } => {
                Thing::Runner(runner.identity.name().clone())
            }
            Self::ChangeRunner(change) => Thing::Runner(change.name.clone()),
            Self::RemoveRunner(name) => Thing::Runner(name.clone()),
        }
    }

    /// What there is to know about it, in a few words each. What a variable holds is never among them.
    pub fn details(&self) -> Vec<String> {
        match self {
            Self::ChooseStorage { instead_of, .. } => vec![format!(
                "for runners' files, instead of {}",
                instead_of.path().display()
            )],
            Self::ServeMetrics { instead_of, .. } => {
                let mut details = vec![format!("instead of {instead_of}")];
                if self.asks() {
                    details.push("other machines can read them without a password".to_owned());
                }
                details
            }
            Self::CreateAccount { account, begun, .. } => {
                let mut details = vec![match &account.user {
                    User::Managed => "managed, with a user of its own".to_owned(),
                    User::Existing(user) => format!("for the user `{user}`"),
                }];
                if *begun {
                    details.push("finish what was begun".to_owned());
                }
                details.extend(account.path.as_ref().map(|path| format!("`PATH` {path}")));
                details
            }
            Self::SetPath { path, .. } => vec![match path {
                Some(path) => format!("`PATH` {path}"),
                None => "the default `PATH`".to_owned(),
            }],
            Self::CreateRunner(runner) => described(runner),
            Self::ChangeRunner(change) => change.details.clone(),
            Self::ReplaceRunner { because, .. } => because.clone(),
            Self::RemoveRunner(_) => vec![],
            Self::RemoveAccount { managed, .. } => vec![match managed {
                true => "with its user and its home".to_owned(),
                false => "its user stays".to_owned(),
            }],
        }
    }

    /// Whether a person is asked first, because something is lost by it or is hard to take back (CFG-30,
    /// CLI-20).
    pub fn asks(&self) -> bool {
        match self {
            Self::ChooseStorage { .. } => true,
            // MET-3.
            Self::ServeMetrics { metrics, .. } => {
                matches!(metrics, Metrics::At(listen) if listen.is_reachable_by_others())
            }
            Self::ChangeRunner(change) => change.repair.is_some(),
            _ => matches!(self.kind(), Kind::Replace | Kind::Remove),
        }
    }

    fn registers(&self) -> Option<&Runner> {
        match self {
            Self::CreateRunner(runner) | Self::ReplaceRunner { runner, .. } => Some(runner),
            _ => None,
        }
    }
}

fn described(runner: &Runner) -> Vec<String> {
    let Runner {
        identity, settings, ..
    } = runner;
    let mut details = vec![
        format!("for {}", identity.target()),
        match identity.linux() {
            true => on_linux(identity),
            false => format!("as the account `{}`", identity.account()),
        },
    ];
    if settings.machine != runner::Machine::default() {
        details.push(format!("which has {}", machine_in_words(&settings.machine)));
    }
    let group = identity.group();
    details.extend(group.map(|group| format!("in the group `{group}`")));
    details.extend(identity.gui().then(|| "with a desktop".to_owned()));
    if !settings.labels.is_empty() {
        details.push(format!("labels {}", listed(&settings.labels)));
    }
    if !settings.env.is_empty() {
        details.push(format!("variables {}", listed(settings.env.keys())));
    }
    if settings.run == Run::Stopped {
        details.push("stopped".to_owned());
    }
    details
}

const LINUX: &str = "each job in a new Linux machine";

fn on_linux(identity: &Identity) -> String {
    match identity.arch() {
        Some(arch) if arch != Arch::default() => format!("{LINUX} for {}", arch.name()),
        _ => LINUX.to_owned(),
    }
}

/// What was asked for. The rest follows from the Mac.
fn machine_in_words(machine: &runner::Machine) -> String {
    let parts = [
        machine.cpus.map(|cpus| match cpus {
            1 => "1 core".to_owned(),
            cpus => format!("{cpus} cores"),
        }),
        machine
            .memory
            .map(|size| format!("{} of memory", size_in_words(size))),
        machine
            .disk
            .map(|size| format!("a disk of {}", size_in_words(size))),
        machine
            .time_limit
            .map(|limit| format!("{} for a job", exact_duration(limit))),
    ];
    let parts: Vec<_> = parts.into_iter().flatten().collect();
    match parts.is_empty() {
        true => "what follows from the Mac".to_owned(),
        false => parts.join(", "),
    }
}

fn listed(names: impl IntoIterator<Item = impl Display>) -> String {
    let names = names.into_iter().map(|name| format!("`{name}`"));
    names.collect::<Vec<_>>().join(", ")
}

/// GitHub ignores case in names.
fn same_target(one: &Target, other: &Target) -> bool {
    let text = |target: &Target| target.to_string().to_ascii_lowercase();
    one.host() == other.host() && text(one) == text(other)
}

impl File {
    /// The same file with other targets, as GitHub names them. A repository that was renamed is known by
    /// both names, and only the new one is recorded.
    pub fn with_targets(&self, named: &[(Target, Target)]) -> Self {
        let mut file = self.clone();
        for runner in &mut file.runners {
            let old = &runner.identity;
            let Some((_, new)) = named.iter().find(|(asked, _)| asked == old.target()) else {
                continue;
            };
            // Its key keeper asks for it, and not this.
            if old.linux() {
                continue;
            }
            let identity = Identity::new(
                old.name().clone(),
                new.clone(),
                old.account().clone(),
                old.group().cloned(),
                old.pool().cloned(),
            );
            if let Ok(identity) = identity {
                runner.identity = identity.with_gui(runner.identity.gui());
            }
        }
        file
    }

    /// Refuses the file for something that could be known only with the machine at hand.
    fn refused(&self, problems: Vec<Problem>) -> NoPlan {
        NoPlan::File(Refused::new(self.shown.clone(), problems))
    }
}

impl Plan {
    /// Compares a file with a machine. With `prune`, what the file lacks goes. `unusable` are the targets
    /// that GitHub refused.
    pub fn new(
        file: &File,
        machine: &Machine,
        prune: bool,
        unusable: &[Unusable],
    ) -> Result<Self, NoPlan> {
        let storage = storage(file, machine)?;
        every_account_is_somewhere(file, machine)?;
        every_desktop_can_be(file, machine)?;

        let mut plan = Self::default();
        plan.changes.extend(storage);
        plan.metrics(file, machine);
        for account in &file.accounts {
            plan.account(account, machine.account(&account.name));
        }
        for runner in &file.runners {
            let known = machine.runner(runner.identity.name());
            if let Some(change) = runner_change(runner, known) {
                plan.runner(change, runner, unusable);
            }
        }
        let is_listed = |name: &RunnerName| {
            let mut listed = file.runners.iter();
            listed.any(|runner| runner.identity.name() == name)
        };
        let others = machine.runners.iter().map(|runner| runner.identity.name());
        for name in others.filter(|name| !is_listed(name)) {
            if prune {
                plan.changes.push(Change::RemoveRunner(name.clone()));
            } else {
                plan.leave(Thing::Runner(name.clone()), None);
            }
        }
        plan.give_up_what_is_too_much(machine);
        plan.give_up_what_clashes(machine);
        plan.other_accounts(file, machine, prune);
        plan.changes.sort_by_key(turn);
        plan.warnings = plan.shared_desktops(machine);
        Ok(plan)
    }

    /// A warning for each account that gets another runner with a desktop and then has several (GUI-6).
    fn shared_desktops(&self, machine: &Machine) -> Vec<String> {
        let new = self.changes.iter().filter_map(Change::registers);
        let new: Vec<_> = new.map(|runner| &runner.identity).collect();
        let stays = machine.runners.iter().map(|runner| &runner.identity);
        let stays = stays.filter(|old| {
            let removal = Change::RemoveRunner(old.name().clone());
            !self.changes.contains(&removal) && !new.iter().any(|new| new.name() == old.name())
        });
        let all: Vec<_> = stays
            .chain(new.iter().copied())
            .filter(|r| r.gui())
            .collect();
        let accounts: BTreeSet<_> = new
            .iter()
            .filter(|r| r.gui())
            .map(|r| r.account())
            .collect();
        let warnings = accounts.into_iter().filter_map(|account| {
            let sharing = all.iter().filter(|runner| runner.account() == account);
            let mut names: Vec<_> = sharing.map(|runner| runner.name().as_str()).collect();
            names.sort_unstable();
            warn_of_one_desktop(account.as_str(), &names)
        });
        warnings.collect()
    }

    /// The targets that runners would be registered with, each once. Whether that can be done, only GitHub
    /// knows.
    pub fn targets(&self) -> Vec<Target> {
        let mut targets: Vec<Target> = vec![];
        let registers = self.changes.iter().filter_map(Change::registers);
        // The machines of a Linux runner are registered by the key keeper, with a key of its own.
        for runner in registers.filter(|runner| !runner.identity.linux()) {
            let target = runner.identity.target();
            if !targets.contains(target) {
                targets.push(target.clone());
            }
        }
        targets
    }

    fn leave(&mut self, thing: Thing, why: Option<String>) {
        self.left_alone.push(LeftAlone { thing, why });
    }

    /// Without a word about metrics in the file, they stay as they are, also with `--prune`.
    fn metrics(&mut self, file: &File, machine: &Machine) {
        let Some(metrics) = file.metrics.filter(|wanted| *wanted != machine.metrics) else {
            return;
        };
        if let Metrics::At(listen) = metrics
            && let Err(invalid) = listen.check(machine.simulated)
        {
            return self.impossible.push(Impossible {
                thing: Thing::Metrics(metrics),
                why: invalid.why,
                next: invalid.next,
            });
        }
        self.changes.push(Change::ServeMetrics {
            metrics,
            instead_of: machine.metrics,
        });
    }

    fn account(&mut self, wanted: &Account, known: Option<&KnownAccount>) {
        let name = &wanted.name;
        let Some(known) = known else {
            return self.changes.push(Change::CreateAccount {
                account: wanted.clone(),
                begun: false,
                resets_path: false,
            });
        };
        if known.user != wanted.user {
            let words = |user: &User| match user {
                User::Managed => "a managed account".to_owned(),
                User::Existing(user) => format!("the user `{user}`"),
            };
            return self.impossible.push(Impossible {
                thing: Thing::Account(name.clone()),
                why: format!(
                    "it is {} on this machine and {} in the file, and an account cannot be turned \
                     into another one",
                    words(&known.user),
                    words(&wanted.user)
                ),
                next: format!(
                    "Change the file, or remove the runners that use the account and then the \
                     account, with `fartlek account rm {name}`, and apply the file again."
                ),
            });
        }
        if known.state != AccountState::Ready {
            self.changes.push(Change::CreateAccount {
                account: wanted.clone(),
                begun: true,
                resets_path: known.state == AccountState::Creating
                    && known.path.is_some()
                    && wanted.path.is_none(),
            });
        } else if known.path != wanted.path {
            self.changes.push(Change::SetPath {
                account: name.clone(),
                path: wanted.path.clone(),
            });
        }
    }

    /// Takes in a change to a runner, if its account and its target can be used.
    fn runner(&mut self, change: Change, runner: &Runner, unusable: &[Unusable]) {
        let account = Thing::Account(runner.identity.account().clone());
        let thing = change.thing();
        if self.impossible.iter().any(|one| one.thing == account) {
            let account = account.name();
            return self.impossible.push(Impossible {
                thing,
                why: format!("its account `{account}` cannot be as the file says"),
                next: format!("Put the account `{account}` right first."),
            });
        }
        let mut unusable = unusable.iter();
        let refused = change.registers().and_then(|runner| {
            unusable.find(|unusable| same_target(&unusable.target, runner.identity.target()))
        });
        if let Some(Unusable { why, next, .. }) = refused {
            return self.impossible.push(Impossible {
                thing,
                why: why.clone(),
                next: next.clone(),
            });
        }
        self.changes.push(change);
    }

    /// Gives up each change that would let a Linux runner have more than it may (LNX-4), or that would make
    /// one that cannot run here (LNX-64).
    fn give_up_what_is_too_much(&mut self, machine: &Machine) {
        let mut given_up = vec![];
        self.changes.retain(|change| {
            let wanted = match change {
                Change::ChangeRunner(change) => change.machine,
                change => {
                    let runner = change.registers();
                    let linux = runner.filter(|runner| runner.identity.linux());
                    linux.map(|runner| runner.settings.machine)
                }
            };
            let checked = wanted.map_or(Ok(()), |wanted| wanted.check_on(machine.mac));
            // One that is there already is blocked, and says so itself.
            let new = change.registers().and_then(|new| new.identity.arch());
            let can_run = new.map_or(Ok(()), |arch| arch.check_on(machine.has_translator));
            let checked = checked.and(can_run);
            let Err(invalid) = checked else {
                return true;
            };
            given_up.push(Impossible {
                thing: change.thing(),
                why: invalid.why,
                next: invalid.next,
            });
            false
        });
        self.impossible.extend(given_up);
    }

    /// Gives up each new runner whose name, or whose pool's name, stands for something that stays
    /// (CFG-3, CLI-30). One that is given up may stay itself, so this looks again.
    fn give_up_what_clashes(&mut self, machine: &Machine) {
        while let Some((index, name, by)) = self.clash(machine) {
            let thing = self.changes.remove(index).thing();
            self.impossible.push(Impossible {
                why: format!(
                    "`{name}` would then be the name of a runner and of several with a `count`, \
                     because `{by}` stays"
                ),
                next: format!(
                    "Remove that one with `fartlek rm {by}`, or with `--prune` if it is not in the \
                     file, or choose another name in the file."
                ),
                thing,
            });
        }
    }

    /// The first such runner, the name that would stand for two things, and the runner that stays.
    fn clash(&self, machine: &Machine) -> Option<(usize, String, RunnerName)> {
        let goes = |known: &&KnownRunner| {
            let name = known.identity.name();
            let mut changes = self.changes.iter();
            changes.any(|change| match change {
                Change::RemoveRunner(removed) => removed == name,
                Change::ReplaceRunner { runner, .. } => runner.identity.name() == name,
                _ => false,
            })
        };
        let stays: Vec<_> = machine
            .runners
            .iter()
            .filter(|known| !goes(known))
            .collect();
        let changes = self.changes.iter().enumerate();
        let mut new = changes.filter_map(|(index, change)| Some((index, change.registers()?)));
        new.find_map(|(index, runner)| {
            let (name, pool) = (runner.identity.name(), runner.identity.pool());
            stays.iter().find_map(|known| {
                let (other, other_pool) = (known.identity.name(), known.identity.pool());
                let is_pool = other_pool.is_some_and(|pool| pool.as_str() == name.as_str());
                let is_runner = pool.is_some_and(|pool| pool.as_str() == other.as_str());
                let clash = if is_runner { other } else { name };
                (is_pool || is_runner).then(|| (index, clash.to_string(), other.clone()))
            })
        })
    }

    /// The accounts that the file lacks. One that a runner still uses stays (ACC-14).
    fn other_accounts(&mut self, file: &File, machine: &Machine, prune: bool) {
        let is_listed = |known: &&KnownAccount| {
            let mut listed = file.accounts.iter();
            listed.any(|account| account.name == known.name)
        };
        for known in machine.accounts.iter().filter(|known| !is_listed(known)) {
            let thing = Thing::Account(known.name.clone());
            if !prune {
                self.leave(thing, None);
                continue;
            }
            // Those in the file, and those that stay as they are because they cannot be changed.
            let removed = |runner: &Identity| {
                let removal = Change::RemoveRunner(runner.name().clone());
                self.changes.contains(&removal)
            };
            let replaced = |runner: &Identity| {
                let mut new = self.changes.iter().filter_map(Change::registers);
                new.any(|new| new.identity.name() == runner.name())
            };
            let there = machine.runners.iter().map(|runner| &runner.identity);
            let there = there.filter(|runner| !removed(runner) && !replaced(runner));
            let mut users = there
                .chain(file.runners.iter().map(|runner| &runner.identity))
                .filter(|runner| *runner.account() == known.name);
            if let Some(user) = users.next() {
                let why = format!("the runner `{}` uses it", user.name());
                self.leave(thing, Some(why));
            } else {
                self.changes.push(Change::RemoveAccount {
                    account: known.name.clone(),
                    managed: known.user == User::Managed,
                });
            }
        }
    }
}

/// When it is its turn (CFG-31).
fn turn(change: &Change) -> u8 {
    match change {
        Change::ChooseStorage { .. } => 0,
        Change::ServeMetrics { .. } => 1,
        Change::CreateAccount { .. } | Change::SetPath { .. } => 2,
        Change::RemoveRunner(_) => 3,
        Change::ReplaceRunner { .. } => 4,
        Change::ChangeRunner(_) => 5,
        Change::CreateRunner(_) => 6,
        Change::RemoveAccount { .. } => 7,
    }
}

impl Machine {
    fn account(&self, name: &AccountName) -> Option<&KnownAccount> {
        self.accounts.iter().find(|known| known.name == *name)
    }

    fn runner(&self, name: &RunnerName) -> Option<&KnownRunner> {
        let mut runners = self.runners.iter();
        runners.find(|known| known.identity.name() == name)
    }
}

/// The change of the storage root, if the file wants another. It can be made only while nothing is in the
/// one there is (STO-14). Without that, nothing in the file can be done.
fn storage(file: &File, machine: &Machine) -> Result<Option<Change>, NoPlan> {
    let known = &machine.storage_root;
    let Some(root) = file.storage_root.as_ref().filter(|root| *root != known) else {
        return Ok(None);
    };
    let runners = machine.runners.iter();
    let runners: Vec<_> = runners.map(|r| r.identity.name().clone()).collect();
    let accounts = machine.accounts.iter().filter(|a| a.user == User::Managed);
    let accounts: Vec<_> = accounts.map(|account| account.name.clone()).collect();
    if runners.is_empty() && accounts.is_empty() {
        return Ok(Some(Change::ChooseStorage {
            root: root.clone(),
            instead_of: known.clone(),
        }));
    }
    let (wanted, known) = (root.path().display(), known.path().display());
    let (in_use, _) = storage::in_use(&runners, &accounts);
    Err(NoPlan::Storage {
        why: format!(
            "the file wants the storage root {wanted}, and this machine's is {known}. It can be \
             changed only while there is no runner and no managed account, and {in_use}"
        ),
        next: format!(
            "Write `root = {known:?}` in the file to keep it. To change it, remove every runner \
             with `fartlek rm --all` and every managed account with `fartlek account rm <name>`, \
             and then run the command again.",
            known = known.to_string()
        ),
    })
}

/// Each runner's account has to be in the file or on the machine.
fn every_account_is_somewhere(file: &File, machine: &Machine) -> Result<(), NoPlan> {
    let mut problems = vec![];
    for runner in &file.runners {
        // A Linux runner's is made with it.
        if runner.identity.linux() {
            continue;
        }
        let account = runner.identity.account();
        let in_file = file.accounts.iter().any(|known| known.name == *account);
        if !in_file && machine.account(account).is_none() {
            problems.push(Problem::new(
                runner.account_at.clone(),
                format!("there is no account `{account}` in this file or on this machine"),
                format!(
                    "Add it with `[accounts.{account}]`, or name another. `fartlek account ls` \
                     shows the ones of this machine."
                ),
            ));
        }
    }
    match problems.is_empty() {
        true => Ok(()),
        false => Err(file.refused(problems)),
    }
}

/// Each runner with a desktop has to have an account whose user can sign in (GUI-3).
fn every_desktop_can_be(file: &File, machine: &Machine) -> Result<(), NoPlan> {
    let mut problems = vec![];
    for runner in &file.runners {
        let Some(at) = &runner.gui_at else { continue };
        let account = runner.identity.account();
        let mut in_file = file.accounts.iter();
        let in_file = in_file.find(|known| known.name == *account);
        let user = in_file.map(|known| &known.user);
        let user = user.or(machine.account(account).map(|known| &known.user));
        if let Err(invalid) = check_desktop(account, user == Some(&User::Managed)) {
            problems.push(Problem::invalid(at.clone(), invalid));
        }
    }
    // The runners of one entry have one mistake.
    problems.dedup();
    match problems.is_empty() {
        true => Ok(()),
        false => Err(file.refused(problems)),
    }
}

/// What has to be done to a runner, if anything (CFG-22).
fn runner_change(wanted: &Runner, known: Option<&KnownRunner>) -> Option<Change> {
    let Some(known) = known else {
        return Some(Change::CreateRunner(wanted.clone()));
    };
    let (new, old) = (&wanted.identity, &known.identity);
    let mut because = vec![];
    if known.condition == Condition::Removing {
        because.push("it is being removed".to_owned());
    }
    if !same_target(new.target(), old.target()) {
        because.push(format!("for {} instead of {}", new.target(), old.target()));
    }
    if new.linux() != old.linux() {
        because.push(match new.linux() {
            true => format!(
                "{} instead of as the account `{}`",
                on_linux(new),
                old.account()
            ),
            false => format!(
                "as the account `{}` instead of {}",
                new.account(),
                on_linux(old)
            ),
        });
    } else if new.account() != old.account() {
        because.push(format!(
            "as the account `{}` instead of `{}`",
            new.account(),
            old.account()
        ));
    }
    if let (Some(new), Some(old)) = (new.arch(), old.arch())
        && new != old
    {
        because.push(format!("for {} instead of {}", new.name(), old.name()));
    }
    if new.group() != old.group() {
        let group = |identity: &Identity| match identity.group() {
            Some(group) => format!("the group `{group}`"),
            None => "the default group".to_owned(),
        };
        because.push(format!("in {} instead of {}", group(new), group(old)));
    }
    if new.gui() != old.gui() {
        because.push(match new.gui() {
            true => "with a desktop instead of without one".to_owned(),
            false => "without a desktop instead of with one".to_owned(),
        });
    }
    // That one of them was made alone, and the other with a `count`, makes no difference to it.
    if !because.is_empty() {
        return Some(Change::ReplaceRunner {
            runner: wanted.clone(),
            because,
        });
    }
    let change = in_place(wanted, known);
    (!change.details.is_empty()).then_some(Change::ChangeRunner(change))
}

fn in_place(wanted: &Runner, known: &KnownRunner) -> RunnerChange {
    let (new, old) = (&wanted.settings, &known.settings);
    let mut details = vec![];
    let labels = (new.labels != old.labels).then(|| {
        let labels = |settings: &Settings| match settings.labels.is_empty() {
            true => "none".to_owned(),
            false => listed(&settings.labels),
        };
        details.push(format!("labels {} instead of {}", labels(new), labels(old)));
        new.labels.clone()
    });
    let env = (new.env != old.env).then(|| {
        let set = new.env.iter();
        let set = set.filter(|(name, value)| old.env.get(name) != Some(value));
        let set: Vec<_> = set.map(|(name, _)| name).collect();
        let gone = old.env.keys().filter(|name| !new.env.contains_key(name));
        let gone: Vec<_> = gone.collect();
        for (verb, names) in [("set", set), ("take away", gone)] {
            if !names.is_empty() {
                details.push(format!("{verb} {}", listed(names)));
            }
        }
        new.env.clone()
    });
    let machine = (new.machine != old.machine).then(|| {
        details.push(format!(
            "each machine with {} instead of {}",
            machine_in_words(&new.machine),
            machine_in_words(&old.machine)
        ));
        new.machine
    });
    let repair = match &known.condition {
        Condition::Broken(why) => {
            details.push(format!("repair it, because {why}"));
            Some(why.clone())
        }
        _ => None,
    };
    let run = (new.run != old.run).then(|| {
        let verb = match new.run {
            Run::Running => "start it",
            Run::Stopped => "stop it",
        };
        details.push(verb.to_owned());
        new.run
    });
    RunnerChange {
        name: wanted.identity.name().clone(),
        linux: wanted.identity.linux(),
        labels,
        env,
        run,
        machine,
        repair,
        details,
    }
}

#[cfg(test)]
mod tests;
