//! What is wrong with accounts: what weakens the separation that they are for (ACC-43 to ACC-46), and a
//! home that fills another disk than the one that was chosen for runners (ACC-28). What they say to do can
//! also be done for a runner with a desktop (ACC-47).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::acceptance::Acceptable;
use super::storage::Answer;
use super::{About, Finding, Home, Mode, Report, Unchecked};
use crate::account::{Account, AccountName, Rights, UserName, excess_rights};
use crate::name::{quoted, some_of};
use crate::runner::{Runner, Work};

/// Others may list what is in a directory.
const EVERYONE_CAN_READ: u32 = 0o004;

/// What there is to know about accounts.
#[derive(Clone, Debug, Default)]
pub struct Facts<'a> {
    pub accounts: Vec<(&'a Account, UserFound)>,
    pub runners: Vec<&'a Runner>,
    /// The homes of the machine's administrators, root's included. `None` if the system did not say
    /// who they are.
    pub administrators_homes: Option<Vec<Home>>,
    /// The homes of the accounts whose users somebody else made.
    pub homes: Vec<AccountHome<'a>>,
}

/// The home of an account's user.
#[derive(Clone, Debug)]
pub struct AccountHome<'a> {
    pub account: &'a Account,
    pub path: PathBuf,
    pub is_on_storage_volume: Answer<bool>,
}

/// What the operating system says now about an account's user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserFound {
    /// It did not say.
    Unknown,
    /// There is none. That blocks the account's runners, and is no finding (ACC-13).
    Missing,
    Present {
        uid: u32,
        rights: Rights,
    },
}

/// Judges all of it. The findings are in the order of the rules.
pub fn judge(facts: &Facts<'_>) -> Report {
    let mut report = Report::default();
    for home in &facts.homes {
        let runners = facts.runners_of(home.account);
        // Without runners, nothing fills it.
        if !runners.is_empty() {
            home_elsewhere(home, &runners, &mut report);
        }
    }
    for (account, found) in &facts.accounts {
        match found {
            UserFound::Present { rights, .. } => {
                let runners = facts.runners_of(account);
                report
                    .findings
                    .extend(rights_of(account, *rights, &runners));
            }
            UserFound::Unknown => report.unchecked.push(Unchecked {
                rules: vec!["ACC-43", "ACC-45", "ACC-46"],
                about: vec![About::Account(account.name.clone())],
                why: format!(
                    "The operating system did not say who the user `{}` is.",
                    account.user
                ),
            }),
            UserFound::Missing => {}
        }
    }
    match &facts.administrators_homes {
        Some(homes) => homes.iter().for_each(|home| open_home(home, &mut report)),
        None => report.unchecked.push(Unchecked {
            rules: vec!["ACC-43"],
            about: vec![],
            why: "The operating system did not say who its administrators are.".to_owned(),
        }),
    }
    let accounts = || facts.accounts.iter();
    let shared = accounts().filter_map(|(account, _)| shared(account, &facts.runners_of(account)));
    report.findings.extend(shared);
    for (account, found) in accounts() {
        if let UserFound::Present { uid, .. } = found {
            let runners = facts.runners_of(account).into_iter();
            let strange =
                runners.filter_map(|runner| strange_directory(runner, &account.user, *uid));
            report.findings.extend(strange);
        }
    }
    report.findings.extend(facts.same_ids());
    report
}

impl<'a> Facts<'a> {
    fn runners_of(&self, account: &Account) -> Vec<&'a Runner> {
        let runners = self.runners.iter().copied();
        runners
            .filter(|runner| *runner.identity().account() == account.name)
            .collect()
    }

    /// ACC-46.
    fn same_ids(&self) -> Vec<Finding> {
        let mut by_id: BTreeMap<u32, Vec<&Account>> = BTreeMap::new();
        for (account, found) in &self.accounts {
            if let UserFound::Present { uid, .. } = found {
                by_id.entry(*uid).or_default().push(account);
            }
        }
        let same = by_id.into_iter().filter(|(_, accounts)| accounts.len() > 1);
        same.map(|(uid, accounts)| self.same_id(uid, &accounts))
            .collect()
    }

    fn same_id(&self, uid: u32, accounts: &[&Account]) -> Finding {
        let names: Vec<_> = accounts.iter().map(|a| a.name.as_str()).collect();
        // Deleting a managed account deletes its user and ends all that runs under its id, and the
        // other account's jobs do too. So it is the one to keep, if there is another.
        let others = accounts.iter().rev();
        let spare = others.clone().find(|account| account.managed().is_none());
        let spare = spare.or(others.clone().next());
        let (next, command) = spare.map_or_else(Default::default, |spare| self.give_up(spare));
        Finding {
            rule: "ACC-46",
            about: accounts
                .iter()
                .map(|a| About::Account(a.name.clone()))
                .collect(),
            what: format!(
                "The accounts {} stand for users that have the same id, which is {uid}.",
                some_of(&names)
            ),
            why: "To the operating system they are one user, so nothing keeps the runners of one \
                  apart from those of the other."
                .to_owned(),
            next,
            command,
            accept: None,
        }
    }

    /// How a person gets rid of an account.
    fn give_up(&self, account: &Account) -> (String, Option<String>) {
        let name = &account.name;
        let remove = format!("fartlek account rm {name}");
        let runners = self.runners_of(account);
        if runners.is_empty() {
            let next =
                format!("Remove the account `{name}`, which no runner uses, with `{remove}`.");
            return (next, Some(remove));
        }
        let names: Vec<_> = runners
            .iter()
            .map(|runner| runner.name().as_str())
            .collect();
        let next = format!(
            "Remove the runners of `{name}` with `fartlek rm {}`, and then the account with \
             `{remove}`. Add the runners again with an account of their own, which `fartlek account \
             create <name>` makes.{}",
            names.join(" "),
            or_another_user(&runners)
        );
        (next, None)
    }
}

/// What has to be said after an account that `fartlek account create` makes was proposed for these runners: it
/// cannot have a desktop (GUI-3, ACC-47). Empty if none of them has one.
fn without_desktop(runners: &[&Runner]) -> String {
    let with = runners.iter().filter(|runner| runner.identity().gui());
    let with: Vec<_> = with.map(|runner| runner.name().as_str()).collect();
    let have = match with.len() {
        0 => return String::new(),
        1 => "has",
        _ => "have",
    };
    format!(
        " An account that Fartlek makes has no desktop, which {} {have} now. {WHO_NEEDS_A_DESKTOP}",
        some_of(&with)
    )
}

const WHO_NEEDS_A_DESKTOP: &str =
    "UI tests of Mac apps need a desktop. Builds, and tests in the iOS simulator, do not.";

/// The same, with what to do for a runner that needs its desktop.
fn or_another_user(runners: &[&Runner]) -> String {
    match without_desktop(runners) {
        none if none.is_empty() => none,
        without => format!(
            "{without} For a runner that needs one, make another user on this Mac, make that an account with \
             `fartlek account adopt <name> --user <user>`, and add the runner there with `--gui`. That user has \
             to stay signed in too."
        ),
    }
}

/// An account, and then its runners.
fn account_and_runners(account: &AccountName, runners: &[&Runner]) -> Vec<About> {
    let runners = runners
        .iter()
        .map(|runner| About::Runner(runner.name().clone()));
    [About::Account(account.clone())]
        .into_iter()
        .chain(runners)
        .collect()
}

/// ACC-28: a home that is not on the storage volume.
fn home_elsewhere(home: &AccountHome<'_>, runners: &[&Runner], report: &mut Report) {
    let Account { name, user, .. } = home.account;
    let about = account_and_runners(name, runners);
    let names: Vec<_> = runners
        .iter()
        .map(|runner| runner.name().as_str())
        .collect();
    match &home.is_on_storage_volume {
        Ok(true) => {}
        Ok(false) => {
            let home_now = home.path.to_string_lossy().into_owned();
            let accept = Acceptable::new("ACC-28", name, [home_now]);
            report.findings.push(Finding {
            rule: "ACC-28",
            about,
            what: is_elsewhere(user.as_str(), &home.path),
            why: format!(
                "Jobs of {} run as `{user}`, so what they cache in that home fills another disk than \
                 the one that was chosen for runners.",
                some_of(&names)
            ),
            next: format!(
                "If they need not run as `{user}`, remove these runners with `fartlek rm {}`, and add \
                 them again with an account that `fartlek account create <name>` makes. Its home is in \
                 the storage root.{} Otherwise, see to it that the other disk has room. {}",
                names.join(" "),
                without_desktop(runners),
                accept.sentence()
            ),
            command: None,
            accept: Some(accept),
        })
        }
        Err(why) => report.unchecked.push(Unchecked {
            rules: vec!["ACC-28"],
            about,
            why: format!(
                "Nobody knows whether the home of `{user}` is on the volume with the storage root. {why}"
            ),
        }),
    }
}

fn is_elsewhere(user: &str, home: &Path) -> String {
    format!("The home of `{user}`, {home:?}, is not on the volume with the storage root.")
}

/// The warning that goes with a user that becomes an account, if its home is not on the storage volume
/// (ACC-28).
pub fn warn_of_home(user: &str, home: &Path) -> String {
    format!(
        "{} What jobs cache there will fill that other disk. `fartlek account create <name>` makes an \
         account whose home is in the storage root, and which has no desktop.",
        is_elsewhere(user, home)
    )
}

/// ACC-43: a runner's account that may do too much.
fn rights_of(account: &Account, rights: Rights, runners: &[&Runner]) -> Option<Finding> {
    let excess = excess_rights(rights)?;
    let names: Vec<_> = runners
        .iter()
        .map(|runner| runner.name().as_str())
        .collect();
    (!runners.is_empty()).then(|| Finding {
        rule: "ACC-43",
        about: account_and_runners(&account.name, runners),
        what: format!(
            "Jobs of {} run as `{}`, {}.",
            some_of(&names),
            account.user,
            excess.who
        ),
        why: format!("So {}, and no account keeps anything from them.", excess.so),
        next: format!(
            "Remove these runners with `fartlek rm {}`, and add them again with another account. \
             `fartlek account create <name>` makes one.{}",
            names.join(" "),
            or_another_user(runners)
        ),
        command: None,
        accept: None,
    })
}

/// ACC-43: an administrator's home that every user can read.
fn open_home(home: &Home, report: &mut Report) {
    let Home { user, path, mode } = home;
    let about = vec![About::User(user.clone())];
    match mode {
        Mode::Is(mode) if mode & EVERYONE_CAN_READ != 0 => {
            let command = format!("chmod o-rwx {}", quoted(&path.to_string_lossy()));
            report.findings.push(Finding {
                rule: "ACC-43",
                about,
                what: format!(
                    "Every user of this machine can read the home of `{user}`, who is an \
                     administrator. It is {path:?}."
                ),
                why: "So can every job, whichever account it runs as.".to_owned(),
                next: format!("As `{user}`, run `{command}`, which closes it to everybody else."),
                command: Some(command),
                accept: None,
            });
        }
        Mode::Is(_) | Mode::Absent => {}
        Mode::Unknown(why) => report.unchecked.push(Unchecked {
            rules: vec!["ACC-43"],
            about,
            why: format!("Nobody knows who can read the home of `{user}`, because {why}."),
        }),
    }
}

/// ACC-44: runners for different targets that share an account.
fn shared(account: &Account, runners: &[&Runner]) -> Option<Finding> {
    let mut targets: Vec<String> = vec![];
    for runner in runners {
        let target = runner.identity().target().to_string();
        if !targets.iter().any(|known| same_target(known, &target)) {
            targets.push(target);
        }
    }
    if targets.len() < 2 {
        return None;
    }
    let covers = targets.iter().map(|target| target.to_ascii_lowercase());
    let accept = Acceptable::new("ACC-44", &account.name, covers);
    Some(Finding {
        rule: "ACC-44",
        about: account_and_runners(&account.name, runners),
        what: format!(
            "The account `{}` is shared by runners for {} targets: {}.",
            account.name,
            targets.len(),
            some_of(&targets.iter().map(String::as_str).collect::<Vec<_>>())
        ),
        why: "Runners that share an account are not kept apart at all. A job for one target can \
              read and change what belongs to the runners of the others, and can get hold of the \
              token that one of them is registered with."
            .to_owned(),
        next: format!(
            "Give each target an account of its own. `fartlek account create <name>` makes one. To \
             move a runner there, remove it with `fartlek rm <name>`, then run `fartlek add \
             <target> --account <account>`.{} {}",
            or_another_user(runners),
            accept.sentence()
        ),
        command: None,
        accept: Some(accept),
    })
}

/// The warning that goes with a new runner for `target`, if its account has a runner for another one
/// already (ACC-44). `runners` are the names and the targets of the account's runners. With `gui`, the new one
/// gets a desktop, and needs another kind of account (ACC-47).
pub fn warn_of_sharing(
    account: &str,
    target: &str,
    runners: &[(&str, &str)],
    gui: bool,
) -> Option<String> {
    let others = runners
        .iter()
        .filter(|(_, other)| !same_target(target, other));
    let others: Vec<_> = others.map(|(runner, _)| *runner).collect();
    let has = match others.len() {
        0 => return None,
        1 => "a runner that is",
        _ => "runners that are",
    };
    let which = match gui {
        false => "`fartlek account create <name>` makes one.".to_owned(),
        true => format!(
            "For a runner with a desktop, make another user on this Mac, and make that an account with `fartlek \
             account adopt <name> --user <user>`. That user has to stay signed in too. {WHO_NEEDS_A_DESKTOP} \
             For those leave the desktop out, and `fartlek account create <name>` makes an account."
        ),
    };
    Some(format!(
        "The account `{account}` already has {has} not for {target}: {}. Runners that share an account \
         are not kept apart at all, so a job of one can read and change what belongs to another. To \
         keep them apart, name an account for this target alone with `--account <name>`. {which}",
        some_of(&others)
    ))
}

/// GitHub does not tell capital letters apart. A repository's name has a `/` and an organisation's
/// has none, so the two are never the same.
fn same_target(one: &str, other: &str) -> bool {
    one.eq_ignore_ascii_case(other)
}

/// ACC-45: a runner whose directory was given to somebody else than who runs it now.
fn strange_directory(runner: &Runner, user: &UserName, uid: u32) -> Option<Finding> {
    let given_to = runner.stranger(uid)?;
    let name = runner.name();
    let repair = format!("fartlek repair {name}");
    // The command has to work as things are now (RUN-49).
    let (command, next) = match runner.state().work() {
        None => {
            let next = format!("Run `{repair}`, which makes the directory anew.");
            (repair, next)
        }
        Some(Work { why, end, .. }) => {
            let now = format!("{repair} --now");
            let next = format!(
                "A repair without `--now` is refused, because {why}. To {end} and make the \
                 directory anew, run `{now}`. Or wait until it runs no job, and run `{repair}`."
            );
            (now, next)
        }
    };
    Some(Finding {
        rule: "ACC-45",
        about: vec![
            About::Runner(name.clone()),
            About::Account(runner.identity().account().clone()),
        ],
        what: format!(
            "The directory of the runner `{name}` belongs to the user id {given_to}, and its jobs \
             run as `{user}`, whose id is {uid}."
        ),
        why: "The runner cannot enter its own directory, so it keeps dying. This happens when a \
              user is deleted and made again."
            .to_owned(),
        next,
        command: Some(command),
        accept: None,
    })
}

#[cfg(test)]
mod tests;
