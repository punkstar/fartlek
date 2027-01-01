//! What an account is, and which users of the operating system may be one.
//!
//! An account is a name for a user that runners run their jobs as. Every runner has one
//! (ACC-3, ACC-4), and nothing here or above it stands for "no account".

use std::path::Path;

use crate::Invalid;
use crate::name::{plain_name, some_of, text};
use crate::runner::{Mark, RunnerName};

/// The longest name a user can have on macOS. Linux allows less.
const LONGEST_USER: usize = 255;

/// Fartlek's name for an account. Runners name their account by it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AccountName(String);

/// The operating system's name for a user. It is safe as a file's name, as an argument of a
/// program and in a service's description.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UserName(String);

/// The `PATH` that an account's runners start with (ACC-30): absolute directories with colons
/// between them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPath(String);

text!(AccountName, UserName, SearchPath);

impl SearchPath {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let invalid = |why| {
            let next = "Give whole paths with `:` between them, such as \
                        `/opt/homebrew/bin:/usr/bin:/bin`.";
            Err(Invalid {
                field: "path",
                why,
                next: next.to_owned(),
            })
        };
        if text.chars().any(char::is_control) {
            return invalid("the path holds a control character".to_owned());
        }
        // Anything else would mean another directory in each step of a job. A shell takes nothing
        // between two colons for the directory it is in, and only a shell knows what `~` is.
        match text.split(':').find(|dir| !dir.starts_with('/')) {
            None => Ok(Self(text.to_owned())),
            Some("") => invalid("the path has an empty part".to_owned()),
            Some(dir) => invalid(format!("{dir:?} does not start with `/`")),
        }
    }
}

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

    /// What to say when a runner is to use an account that Fartlek made for a Linux runner (LNX-2).
    pub fn of_linux_runner(&self) -> Invalid {
        Invalid {
            field: "account",
            why: format!("the account `{self}` belongs to a Linux runner, which alone can use it"),
            next: "Choose another one. `fartlek account ls` shows them.".to_owned(),
        }
    }

    /// The user that Fartlek makes for a managed account with this name (ACC-21).
    pub fn managed_user(&self) -> UserName {
        // Whatever can be an account's name can also be the rest of a user's.
        UserName(format!("_fartlek-{self}"))
    }

    /// What to say when there is no account with this name, and yet there is something where the home
    /// of a managed one would be. Deleting the account would delete that too.
    pub fn home_taken(&self, home: &Path) -> Invalid {
        Invalid {
            field: "name",
            why: format!("{home:?} is there already, and belongs to no account"),
            next: "Move or delete it first, then run the command again, or choose another name."
                .to_owned(),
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountKind {
    /// Somebody else created the user. Fartlek uses it, and never changes or deletes it
    /// (ACC-2).
    Existing,
    /// Fartlek creates the user, and deletes it (ACC-1).
    Managed(Managed),
}

/// What there is to know about a managed account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Managed {
    pub state: ManagedState,
    /// What its user carries, by which it is known to be the one that Fartlek made (ACC-21). Chosen
    /// at random before there is a user.
    pub mark: Mark,
    /// The user's id. It is written down before the home is given to it, so that the home can be
    /// deleted also when the user is gone (ACC-25). `None` until there is a user.
    pub uid: Option<u32>,
}

/// How far a managed account has come. It is written down before anything is done, so an account that
/// was half created or half deleted is known to be that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManagedState {
    /// Its user or its home may be missing.
    Creating,
    /// It has both.
    Ready,
    /// Part of it may be deleted. Nothing leads back.
    Deleting,
}

impl ManagedState {
    const ALL: [Self; 3] = [Self::Creating, Self::Ready, Self::Deleting];

    /// Its name in the store. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Creating => "creating",
            Self::Ready => "ready",
            Self::Deleting => "deleting",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|state| state.name() == name)
    }
}

/// The record of an account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub name: AccountName,
    pub kind: AccountKind,
    pub user: UserName,
    /// The `PATH` of its runners. `None` is the default one (RUN-34). A change takes effect the next
    /// time a runner starts.
    pub path: Option<SearchPath>,
}

impl Account {
    /// A managed account of which nothing exists yet.
    pub fn new_managed(name: AccountName, mark: Mark) -> Self {
        Self {
            user: name.managed_user(),
            name,
            kind: AccountKind::Managed(Managed {
                state: ManagedState::Creating,
                mark,
                uid: None,
            }),
            path: None,
        }
    }

    pub fn managed(&self) -> Option<&Managed> {
        match &self.kind {
            AccountKind::Existing => None,
            AccountKind::Managed(managed) => Some(managed),
        }
    }

    /// Whether runners can use it. If not, why, and what to do.
    pub fn check_ready(&self) -> Result<(), (String, String)> {
        let name = &self.name;
        match self.managed().map(|managed| managed.state) {
            None | Some(ManagedState::Ready) => Ok(()),
            Some(ManagedState::Creating) => Err((
                format!("the account `{name}` is not created to the end"),
                format!(
                    "If nothing is creating it now, run `fartlek account create {name}`, which \
                     finishes it."
                ),
            )),
            Some(ManagedState::Deleting) => Err((
                format!("the account `{name}` is being deleted"),
                "Use another account. `fartlek account ls` shows them all.".to_owned(),
            )),
        }
    }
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

/// More than an account's user should be allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Excess {
    /// Goes on after the user's name.
    pub who: &'static str,
    /// What its jobs can therefore do. Completes "so …".
    pub so: &'static str,
}

/// Which rights a user has that make an account of it useless for keeping jobs apart from the rest
/// of the machine (ACC-11, ACC-12, ACC-43).
pub fn excess_rights(rights: Rights) -> Option<Excess> {
    if rights.in_control_group {
        Some(Excess {
            who: "who may use Fartlek's daemon",
            so: "they can control it and every runner",
        })
    } else if rights.administrator || rights.root {
        Some(Excess {
            who: "who is an administrator",
            so: "they can change anything on this machine",
        })
    } else {
        None
    }
}

/// The warning that goes with a list of runners whose jobs run as someone with too many
/// rights (ACC-11). It says so too of a user who got into the control group only after it
/// became an account (ACC-12).
pub fn warn_of_rights(user: &str, rights: Rights, runners: &[&str]) -> Option<String> {
    let Excess { who, so } = excess_rights(rights)?;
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
    fn acc_30_a_path_holds_whole_paths_and_nothing_else() {
        for path in ["/bin", "/opt/my tools/bin:/usr/bin:/bin"] {
            assert_eq!(SearchPath::parse(path).unwrap().as_str(), path);
        }
        for path in [
            "",
            ":/bin",
            "/bin:",
            "/a::/b",
            "bin",
            "~/bin:/bin",
            "$HOME/bin",
            "./a",
            "/a\n",
            "/a\0",
        ] {
            let invalid = SearchPath::parse(path).unwrap_err();
            assert_eq!(invalid.field, "path", "{path:?}");
        }
    }

    #[test]
    fn acc_21_the_user_of_a_managed_account_is_named_after_it() {
        let longest = "a".repeat(63);
        for name in ["ci", "a.b_c-1", &longest] {
            let user = AccountName::parse(name).unwrap().managed_user();
            assert_eq!(user.as_str(), format!("_fartlek-{name}"));
            assert_eq!(UserName::parse(user.as_str()), Ok(user));
        }
    }

    #[test]
    fn acc_25_only_a_whole_account_is_ready() {
        let mut ci = Account::new_managed(AccountName::parse("ci").unwrap(), Mark::new(1));
        let mut check = |state| {
            if let AccountKind::Managed(managed) = &mut ci.kind {
                managed.state = state;
            }
            ci.check_ready()
        };
        let (_, next) = check(ManagedState::Creating).unwrap_err();
        assert!(next.contains("`fartlek account create ci`"), "{next}");
        check(ManagedState::Deleting).unwrap_err();
        assert_eq!(check(ManagedState::Ready), Ok(()));
        for state in ManagedState::ALL {
            assert_eq!(ManagedState::from_name(state.name()), Some(state));
        }
    }
}
