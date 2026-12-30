//! What an account is, and which users of the operating system may be one.
//!
//! An account is a name for a user that runners run their jobs as. Every runner has one
//! (ACC-3, ACC-4), and nothing here or above it stands for "no account".

use crate::Invalid;
use crate::name::{plain_name, some_of, text};
use crate::runner::RunnerName;

/// The longest name a user can have on macOS. Linux allows less.
const LONGEST_USER: usize = 255;

/// Fartlek's name for an account. Runners name their account by it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountName(String);

/// The operating system's name for a user. It is safe as a file's name, as an argument of a
/// program and in a service's description.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UserName(String);

text!(AccountName, UserName);

impl AccountName {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        // There is no default to fall back on (ACC-4).
        if text.is_empty() {
            return Err(Invalid {
                field: "account",
                why: "no account was named".to_owned(),
                next: "Name one. `fartlek account ls` shows the accounts of this machine."
                    .to_owned(),
            });
        }
        plain_name("account", "an account's name", text).map(Self)
    }

    /// Checks the name that somebody chose for a new account.
    pub fn parse_new(text: &str) -> Result<Self, Invalid> {
        plain_name("name", "an account's name", text).map(Self)
    }

    /// What to say when this machine already has an account with this name.
    pub fn taken(&self) -> Invalid {
        Invalid {
            field: "name",
            why: format!("this machine already has an account called `{self}`"),
            next: "Choose another name. `fartlek account ls` shows the ones in use.".to_owned(),
        }
    }
}

impl UserName {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let usable = text.len() <= LONGEST_USER
            && text.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            && text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
            // A service manager would take it for a user's id.
            && !text.chars().all(|c| c.is_ascii_digit());
        if usable {
            return Ok(Self(text.to_owned()));
        }
        Err(Invalid {
            field: "user",
            why: format!("{text:?} cannot be the name of a user"),
            next: "Give the user's short name, as `id -un` prints it for them.".to_owned(),
        })
    }

    /// What to say when this user is an account already. Two accounts for one user would look
    /// as if they kept runners apart, and would not (ACC-3).
    pub fn taken(&self, by: &AccountName) -> Invalid {
        Invalid {
            field: "user",
            why: format!("the account `{by}` already stands for the user `{self}`"),
            next: format!(
                "Use the account `{by}`. Any number of runners can share it. To keep runners \
                 apart, give them accounts with different users."
            ),
        }
    }
}

/// What to say when a user has the same id as the user of an account. To the operating system they
/// are one user with two names (ACC-5).
pub fn same_user(user: &UserName, account: &Account) -> Invalid {
    let Account {
        name, user: known, ..
    } = account;
    Invalid {
        why: format!(
            "`{user}` and `{known}` are two names for one user id, and the account `{name}` \
             already stands for `{known}`"
        ),
        ..user.taken(name)
    }
}

/// Where an account's user comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountKind {
    /// Somebody else created the user. Fartlek uses it, and never changes or deletes it
    /// (ACC-2).
    Existing,
}

impl AccountKind {
    const ALL: [Self; 1] = [Self::Existing];

    /// Its name in the store and for programs. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Existing => "existing",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
}

/// The record of an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub name: AccountName,
    pub kind: AccountKind,
    pub user: UserName,
}

/// What a user may do, as far as it matters here.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rights {
    pub root: bool,
    pub administrator: bool,
    pub in_control_group: bool,
}

/// What was last found out about an account's user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserStatus {
    /// The operating system did not say.
    Unknown,
    /// There is no such user any more (ACC-13).
    Missing,
    Present(Rights),
}

/// The group whose members may use the daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ControlGroup {
    pub name: String,
    /// Whether being in it is also what makes someone an administrator, as on macOS.
    pub makes_administrators: bool,
}

/// Why a user cannot be an account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// ACC-10.
    Root,
    /// ACC-11. The only one that a person can override.
    Administrator,
    /// ACC-12.
    ControlsDaemon,
}

/// A user was refused as an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub reason: Refused,
    /// Completes "because …".
    pub why: String,
    /// Whole sentences that say what to do instead.
    pub next: String,
}

/// Checks whether a user may be an account (ACC-10 to ACC-12).
///
/// The control group comes before administrators. On macOS they are the same people, so
/// there `allow_administrator` never helps, and offering it would lead nowhere.
pub fn check_user(
    user: &UserName,
    rights: Rights,
    control_group: &ControlGroup,
    allow_administrator: bool,
) -> Result<(), Refusal> {
    const CREATE: &str = "let Fartlek make one with `fartlek account create <name>`";
    let refuse = |reason, why, next| Err(Refusal { reason, why, next });
    if rights.root {
        return refuse(
            Refused::Root,
            "a job that runs as root can do anything to this machine".to_owned(),
            format!("Name an ordinary user, or {CREATE}."),
        );
    }
    if rights.in_control_group {
        let group = &control_group.name;
        let next = if control_group.makes_administrators {
            format!(
                "The same group makes `{user}` an administrator of this machine, so \
                 `--allow-admin` does not help here. Name a user who is not an administrator, \
                 or {CREATE}."
            )
        } else {
            format!("Nothing overrides this. Name a user who is not in that group, or {CREATE}.")
        };
        return refuse(
            Refused::ControlsDaemon,
            format!(
                "`{user}` is in the group `{group}`, whose members control Fartlek's daemon, \
                 and so would every job that runs as `{user}`"
            ),
            next,
        );
    }
    if rights.administrator && !allow_administrator {
        return refuse(
            Refused::Administrator,
            format!(
                "`{user}` is an administrator, and a job that runs as an administrator can \
                 change anything on this machine"
            ),
            format!(
                "Name a user who is not an administrator, or {CREATE}. To use this one \
                 anyway, add `--allow-admin`."
            ),
        );
    }
    Ok(())
}

/// The warning that goes with a list of runners whose jobs run as someone with too many
/// rights (ACC-11). It says so too of a user who got into the control group only after it
/// became an account (ACC-12).
pub fn warn_of_rights(user: &str, rights: Rights, runners: &[&str]) -> Option<String> {
    let (who, so) = if rights.in_control_group {
        (
            "who may use Fartlek's daemon",
            "they can control it and every runner",
        )
    } else if rights.administrator || rights.root {
        (
            "who is an administrator",
            "they can change anything on this machine",
        )
    } else {
        return None;
    };
    (!runners.is_empty()).then(|| {
        format!(
            "Jobs of {} run as `{user}`, {who}, so {so}. It is safer to remove these runners \
             and add them again with another account.",
            some_of(runners)
        )
    })
}

/// Why an account cannot be removed while these runners use it (ACC-14), and what to do.
pub fn in_use(runners: &[RunnerName]) -> (String, String) {
    let names: Vec<_> = runners.iter().map(RunnerName::as_str).collect();
    let who = some_of(&names);
    let (why, them) = match names.len() {
        1 => (format!("the runner {who} uses it"), "it"),
        _ => (format!("the runners {who} use it"), "them"),
    };
    let next = format!("Remove {them} first with `fartlek rm <name>`, then run the command again.");
    (why, next)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORDINARY: Rights = Rights {
        root: false,
        administrator: false,
        in_control_group: false,
    };
    const ADMINISTRATOR: Rights = Rights {
        administrator: true,
        ..ORDINARY
    };

    fn check(rights: Rights, macos: bool, allow: bool) -> Result<(), Refusal> {
        let group = ControlGroup {
            name: if macos { "admin" } else { "fartlek" }.to_owned(),
            makes_administrators: macos,
        };
        check_user(&UserName::parse("nick").unwrap(), rights, &group, allow)
    }

    #[test]
    fn acc_4_no_account_is_a_mistake_and_not_a_default() {
        let invalid = AccountName::parse("").unwrap_err();
        assert_eq!(invalid.field, "account");
        assert!(invalid.why.contains("no account"), "{}", invalid.why);
    }

    #[test]
    fn acc_10_root_is_refused_whatever_else_is_said() {
        let everything = Rights {
            root: true,
            administrator: true,
            in_control_group: true,
        };
        let only_root = Rights {
            root: true,
            ..ORDINARY
        };
        for rights in [everything, only_root] {
            for allow in [false, true] {
                let refusal = check(rights, true, allow).unwrap_err();
                assert_eq!(refusal.reason, Refused::Root);
                assert!(!refusal.next.contains("--allow-admin"), "{refusal:?}");
            }
        }
    }

    #[test]
    fn acc_11_an_administrator_is_refused_unless_that_is_allowed() {
        let refusal = check(ADMINISTRATOR, false, false).unwrap_err();
        assert_eq!(refusal.reason, Refused::Administrator);
        assert!(refusal.next.contains("`--allow-admin`"), "{refusal:?}");
        assert_eq!(check(ADMINISTRATOR, false, true), Ok(()));
        for allow in [false, true] {
            assert_eq!(check(ORDINARY, false, allow), Ok(()));
        }
    }

    #[test]
    fn acc_11_runners_of_an_administrator_get_a_warning() {
        let warning = warn_of_rights("nick", ADMINISTRATOR, &["api", "web"]).unwrap();
        assert!(
            warning.starts_with("Jobs of `api` and `web` run as `nick`, who is an administrator"),
            "{warning}"
        );
        assert_eq!(warn_of_rights("ci", ORDINARY, &["web"]), None);
        assert_eq!(warn_of_rights("nick", ADMINISTRATOR, &[]), None);
    }

    #[test]
    fn acc_12_the_control_group_is_refused_and_nothing_overrides_that() {
        for administrator in [false, true] {
            let rights = Rights {
                administrator,
                in_control_group: true,
                ..ORDINARY
            };
            for allow in [false, true] {
                let refusal = check(rights, false, allow).unwrap_err();
                assert_eq!(refusal.reason, Refused::ControlsDaemon);
                assert!(refusal.why.contains("`fartlek`"), "{refusal:?}");
                assert!(!refusal.next.contains("--allow-admin"), "{refusal:?}");
            }
            // It may get there later.
            let warning = warn_of_rights("nick", rights, &["web"]).unwrap();
            assert!(warning.contains("Fartlek's daemon"), "{warning}");
        }
    }

    /// On macOS the group `admin` is both, so every administrator is refused, and the flag
    /// that would help elsewhere is said not to.
    #[test]
    fn acc_11_acc_12_on_macos_an_administrator_cannot_be_allowed() {
        let rights = Rights {
            in_control_group: true,
            ..ADMINISTRATOR
        };
        for allow in [false, true] {
            let refusal = check(rights, true, allow).unwrap_err();
            assert_eq!(refusal.reason, Refused::ControlsDaemon);
            assert!(refusal.why.contains("`admin`"), "{refusal:?}");
            let no_help = "`--allow-admin` does not help here";
            assert!(refusal.next.contains(no_help), "{refusal:?}");
        }
    }

    #[test]
    fn acc_14_the_runners_in_the_way_are_named() {
        let names = ["api", "web"].map(|name| RunnerName::parse(name).unwrap());
        let (why, next) = in_use(&names);
        assert_eq!(why, "the runners `api` and `web` use it");
        assert!(next.contains("`fartlek rm <name>`"), "{next}");
        assert_eq!(in_use(&names[..1]).0, "the runner `api` uses it");
    }

    #[test]
    fn acc_26_names_are_checked_before_anything_is_looked_up() {
        for name in ["ci", "desktop-2"] {
            assert_eq!(AccountName::parse_new(name).unwrap().as_str(), name);
        }
        for name in ["", "CI", "../ci", "a b"] {
            assert_eq!(AccountName::parse_new(name).unwrap_err().field, "name");
        }
        let longest = "a".repeat(255);
        for user in ["nick", "_www", "Nick.Jones", "7up", longest.as_str()] {
            assert_eq!(UserName::parse(user).unwrap().as_str(), user);
        }
        let too_long = "a".repeat(256);
        for user in [
            "", "0", "501", "-nick", ".nick", "a/b", "a b", "a:b", "a\n", "é", "a\\b", &too_long,
        ] {
            let invalid = UserName::parse(user).unwrap_err();
            assert_eq!(invalid.field, "user", "{user:?}");
        }
    }

    #[test]
    fn names_in_the_store_can_be_read_back() {
        for kind in AccountKind::ALL {
            assert_eq!(AccountKind::from_name(kind.name()), Some(kind));
        }
    }
}
