//! Reading the file. Every mistake is found, and not only the first one (CFG-6).

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use toml::Spanned;
use toml::de::{DeTable, DeValue};

use super::problem::{Problem, Refused, cover};
use super::{Account, File, Metrics, OFF, Runner, User, VERSION};
use crate::account::{AccountName, SearchPath, UserName};
use crate::metrics::{Listen, USUAL};
use crate::runner::{
    Arch, EnvName, GroupName, Identity, Label, Machine, Run, RunnerName, Settings, expand,
    parse_size,
};
use crate::storage::StorageRoot;
use crate::{Invalid, Organisation, Repository, Target, looks_like_token, parse_duration};

type Span = Range<usize>;
type Value<'a> = Spanned<DeValue<'a>>;

impl File {
    /// Reads the text of a file, or says all that is wrong with it.
    pub fn read(text: &str) -> Result<Self, Refused> {
        let (table, errors) = DeTable::parse_recoverable(text);
        let mut secrets = values_of_env(table.get_ref());
        let mut reader = Reader::default();
        let mut broken = vec![];
        for error in errors {
            let at = error.span().unwrap_or(0..0);
            secrets.extend(rest_of_env_line(text, at.start));
            broken.push(line_around(text, at.start));
            let at = if at.is_empty() {
                word_before(text, at.start)
            } else {
                at
            };
            let message = error.message().split_once(", expected ");
            let (why, expected) = message.unwrap_or((error.message(), ""));
            reader.problem(
                at,
                format!("this is not TOML: {why}"),
                match expected {
                    "" => "Correct it as TOML, <https://toml.io>, asks for it.".to_owned(),
                    expected => format!("Expected {expected}."),
                },
            );
        }
        let (syntax, table) = (reader.problems.len(), table.get_ref());
        let version_is_known = reader.version(table);
        let file = version_is_known.then(|| reader.file(table));

        let mut problems = reader.problems;
        if syntax > 0 {
            // Whatever else seems wrong with a line that could not be read may be right.
            let mut index = 0;
            problems.retain(|problem| {
                index += 1;
                let is_broken = |line: &Span| line.contains(&problem.at.start);
                index <= syntax || !broken.iter().any(is_broken)
            });
        } else {
            // Otherwise it may be on such a line.
            problems.extend(reader.missing);
        }
        let shown = cover(text, &secrets);
        match file {
            Some(file) if problems.is_empty() => Ok(Self { shown, ..file }),
            _ => Err(Refused::new(shown, problems)),
        }
    }
}

/// Where the line is that this is on, with its end.
fn line_around(text: &str, at: usize) -> Span {
    let before = text.get(..at).unwrap_or_default();
    let start = before.rfind('\n').map_or(0, |end| end + 1);
    let rest = text.get(at..).unwrap_or_default();
    start..at + rest.find('\n').unwrap_or(rest.len()) + 1
}

/// The word that ends here, for a mistake that is only that something else should follow.
fn word_before(text: &str, at: usize) -> Span {
    let line = line_around(text, at);
    let before = text.get(line.start..at).unwrap_or_default().trim_end();
    let word = before.rfind(char::is_whitespace);
    let word = word.map_or(before, |space| before[space..].trim_start());
    let end = line.start + before.len();
    end - word.len()..end
}

/// The values of all variables. They may be something that is not for everyone to see.
fn values_of_env(table: &DeTable) -> Vec<Span> {
    let get = |table: &DeTable, name: &str| -> Vec<Span> {
        let env = table.iter().filter(|(key, _)| *key.get_ref() == name);
        let values = env.flat_map(|(_, env)| match env.get_ref() {
            DeValue::Table(variables) => variables.values().map(Spanned::span).collect(),
            _ => vec![env.span()],
        });
        values.collect()
    };
    let runners = table.iter().filter(|(key, _)| *key.get_ref() == "runners");
    let mut values = get(table, "env");
    for (_, runners) in runners {
        match runners.get_ref() {
            DeValue::Array(runners) => {
                let runners = runners
                    .iter()
                    .filter_map(|runner| runner.get_ref().as_table());
                values.extend(runners.flat_map(|runner| get(runner, "env")));
            }
            DeValue::Table(runner) => values.extend(get(runner, "env")),
            _ => {}
        }
    }
    values
}

/// The part of a broken line that may be the value of a variable. The parser may not have seen that it
/// is one.
fn rest_of_env_line(text: &str, at: usize) -> Option<Span> {
    let line = line_around(text, at);
    let words = text.get(line.start..line.end.min(text.len()))?;
    let mut above = text.get(..line.start)?.lines().rev();
    let header = above.find(|line| line.trim_start().starts_with('['));
    let has_env = words.contains("env") || header.is_some_and(|header| header.contains("env"));
    // Without a `=`, it may be the second line of a value.
    let value = words.find('=').map_or(0, |equals| equals + 1);
    (has_env && !words.trim_start().starts_with('[')).then_some(line.start + value..line.end)
}

/// A table of the file, and what may be in it.
struct Part<'a> {
    table: &'a DeTable<'a>,
    /// What stands for it when something is missing.
    at: Span,
    /// Such as "a runner".
    what: &'static str,
}

#[derive(Default)]
struct Reader {
    problems: Vec<Problem>,
    /// The ones that are about something that is not there.
    missing: Vec<Problem>,
}

impl Reader {
    fn problem(&mut self, at: Span, why: impl Into<String>, expected: impl Into<String>) {
        self.problems.push(Problem::new(at, why, expected));
    }

    /// Something is not there that has to be.
    fn missing(&mut self, part: &Part, why: impl Into<String>, expected: impl Into<String>) {
        let missing = Problem::new(part.at.clone(), why, expected);
        self.missing.push(missing);
    }

    fn checked<T>(&mut self, at: Span, parsed: Result<T, Invalid>) -> Option<T> {
        let parsed = parsed.map_err(|invalid| self.problems.push(Problem::invalid(at, invalid)));
        parsed.ok()
    }

    /// Whether the file has the version that can be read. What is in another cannot be judged (CFG-1).
    fn version(&mut self, table: &DeTable) -> bool {
        let expected = format!("Start the file with `version = {VERSION}`.");
        let Some(version) = table.get("version") else {
            let why = "the file does not say which version it has";
            self.missing.push(Problem::new(0..0, why, expected));
            return true;
        };
        let at = version.span();
        match whole_number(version) {
            Some(number) if number == i128::from(VERSION) => true,
            Some(number) if number > i128::from(VERSION) => {
                let this = env!("CARGO_PKG_VERSION");
                self.problem(
                    at,
                    format!("version {number} of the file is newer than Fartlek {this}"),
                    format!(
                        "Fartlek {this} reads version {VERSION}. To read version {number}, upgrade \
                         to a Fartlek that came out with it or later."
                    ),
                );
                false
            }
            _ => {
                self.problem(at, "this is no version of the file", expected);
                true
            }
        }
    }

    fn file(&mut self, table: &DeTable) -> File {
        let part = Part {
            table,
            at: 0..0,
            what: "the file",
        };
        self.know(
            &part,
            &["version", "storage", "metrics", "accounts", "runners"],
        );
        let storage = self.table(&part, "storage", "`[storage]`");
        let storage_root = storage.and_then(|part| self.storage(&part));
        let metrics = self.table(&part, "metrics", "`[metrics]`");
        let metrics = metrics.and_then(|part| self.metrics(&part));
        let accounts = self.table(&part, "accounts", "`[accounts]`");
        let (accounts, only) = accounts
            .map(|part| self.accounts(&part))
            .unwrap_or_default();
        let runners = self.runners(&part, only.as_ref());
        File {
            storage_root,
            metrics,
            accounts,
            runners,
            shown: String::new(),
        }
    }

    fn storage(&mut self, part: &Part) -> Option<StorageRoot> {
        self.know(part, &["root"]);
        let Some((root, at)) = self.text(part, "root") else {
            if !part.table.contains_key("root") {
                self.missing(
                    part,
                    "`[storage]` does not say where the storage root is",
                    "Write `root = \"/a/whole/path\"` in it, or leave `[storage]` out.",
                );
            }
            return None;
        };
        self.checked(at, StorageRoot::parse(root))
    }

    fn metrics(&mut self, part: &Part) -> Option<Metrics> {
        self.know(part, &["listen"]);
        let Some((listen, at)) = self.text(part, "listen") else {
            if !part.table.contains_key("listen") {
                self.missing(
                    part,
                    "`[metrics]` does not say where metrics are served",
                    format!(
                        "Write `listen = \"{USUAL}\"` or `listen = \"{OFF}\"` in it, or leave \
                         `[metrics]` out."
                    ),
                );
            }
            return None;
        };
        if listen == OFF {
            return Some(Metrics::Off);
        }
        // Which machine the file is for is not known here.
        self.checked(at, Listen::parse_for_any(listen))
            .map(Metrics::At)
    }

    /// Also returns the name of the only account that the file defines, if it is one (CFG-4).
    fn accounts(&mut self, part: &Part) -> (Vec<Account>, Option<AccountName>) {
        let mut accounts: Vec<Account> = vec![];
        let mut names = vec![];
        for (key, value) in part.table {
            let name = self.checked(key.span(), AccountName::parse_new(key.get_ref()));
            names.push(name.clone());
            let Some(account) = self.as_table(value, key.span(), "an account") else {
                continue;
            };
            self.know(&account, &["kind", "user", "path"]);
            let user = self.user(&account);
            let path = self.text(&account, "path");
            let path = path.and_then(|(path, at)| self.checked(at, SearchPath::parse(path)));
            let (Some(name), Some(user)) = (name, user) else {
                continue;
            };
            if let User::Existing(known) = &user {
                // The same check that the daemon makes when a user becomes an account (ACC-5).
                let is_same = |other: &&Account| match &other.user {
                    User::Managed => other.name.managed_user() == *known,
                    User::Existing(user) => user == known,
                };
                if let Some(other) = accounts.iter().find(is_same) {
                    let at = account.table.get("user").map_or(key.span(), Spanned::span);
                    self.problems
                        .push(Problem::invalid(at, known.taken(&other.name)));
                }
            }
            accounts.push(Account { name, user, path });
        }
        let only = match &names[..] {
            [only] => only.clone(),
            _ => None,
        };
        (accounts, only)
    }

    fn user(&mut self, part: &Part) -> Option<User> {
        const KINDS: &str = "Write `kind = \"managed\"` for a user that Fartlek makes, or `kind = \
                             \"existing\"` and `user` for one that is there already.";
        let user = self.text(part, "user");
        let Some((kind, at)) = self.text(part, "kind") else {
            if !part.table.contains_key("kind") {
                self.missing(part, "this account does not say of which kind it is", KINDS);
            }
            return None;
        };
        match (kind, user) {
            ("managed", None) => Some(User::Managed),
            ("managed", Some((_, at))) => {
                self.problem(
                    at,
                    "a managed account has a user that Fartlek names",
                    "Leave `user` out, or write `kind = \"existing\"`.",
                );
                None
            }
            ("existing", Some((user, at))) => {
                let user = self.checked(at, UserName::parse(user))?;
                Some(User::Existing(user))
            }
            ("existing", None) => {
                if !part.table.contains_key("user") {
                    self.missing(
                        part,
                        "this account does not say which user it is for",
                        "Write `user = \"<name>\"`, with the user's short name as `id -un` prints \
                         it for them.",
                    );
                }
                None
            }
            _ => {
                self.problem(at, format!("{kind:?} is no kind of account"), KINDS);
                None
            }
        }
    }

    fn runners(&mut self, part: &Part, only: Option<&AccountName>) -> Vec<Runner> {
        let Some(value) = part.table.get("runners") else {
            return vec![];
        };
        let Some(entries) = value.get_ref().as_array() else {
            let key = part.table.get_key_value("runners");
            self.problem(
                key.map_or(value.span(), |(key, _)| key.span()),
                "`runners` is not a list of runners",
                "Start each runner with `[[runners]]`, with two brackets.",
            );
            return vec![];
        };
        let mut runners = vec![];
        let mut names = Names::default();
        for entry in entries.iter() {
            if let Some(part) = self.as_table(entry, entry.span(), "a runner") {
                runners.extend(self.runner(&part, only, &mut names));
            }
        }
        for (at, pool, runner) in names.clashes() {
            self.problem(
                at,
                format!("`{pool}` is the name of a runner and of several with a `count`"),
                format!("Give one of them another name. `{runner}` is one of the several."),
            );
        }
        runners
    }

    fn runner(
        &mut self,
        part: &Part,
        only: Option<&AccountName>,
        names: &mut Names,
    ) -> Vec<Runner> {
        self.know(
            part,
            &[
                "name",
                "repo",
                "org",
                "account",
                "group",
                "gui",
                "linux",
                "arch",
                "cpus",
                "memory",
                "disk",
                "time-limit",
                "labels",
                "env",
                "run",
                "count",
            ],
        );
        let expanded = self.names(part);
        if let Some((all, pool, at)) = &expanded
            && let Some(name) = names.add(all, pool.as_ref().map(ToString::to_string), at)
        {
            self.problem(
                at.clone(),
                format!("another runner in this file is called `{name}` already"),
                "Give each its own name. With a `count` there is a number after it.",
            );
        }
        let target = self.target(part);
        let linux = self.linux(part);
        let arch = self.arch(part, linux);
        let account = match linux {
            true => self.no_account(part),
            false => self
                .account(part, only)
                .map(|(account, at)| (Some(account), at)),
        };
        let group = self.text(part, "group").and_then(|(group, at)| {
            let group = self.checked(at.clone(), GroupName::parse(group))?;
            if let Some(target) = &target {
                self.checked(at, group.check(target))?;
            }
            Some(group)
        });
        let gui_at = self.gui(part);
        let settings = Settings {
            machine: self.machine(part, linux),
            labels: self.labels(part),
            env: self.env(part),
            run: self.run(part),
        };
        let (Some((names, pool, at)), Some(target), Some((account, account_at))) =
            (expanded, target, account)
        else {
            return vec![];
        };
        let runners = names.into_iter().filter_map(|name| {
            let (target, group, pool) = (target.clone(), group.clone(), pool.clone());
            let identity = match account.clone() {
                Some(account) => Identity::new(name, target, account, group, pool),
                None => Identity::new_linux(name, target, group, pool)
                    .and_then(|linux| linux.for_arch(arch)),
            };
            let identity = self.checked(at.clone(), identity)?;
            Some(Runner {
                identity: identity.with_gui(gui_at.is_some()),
                settings: settings.clone(),
                account_at: account_at.clone(),
                gui_at: gui_at.clone(),
            })
        });
        runners.collect()
    }

    /// The names of all runners that an entry stands for (CFG-3), and where the one it gives is.
    fn names(&mut self, part: &Part) -> Option<Expanded> {
        let count = part.table.get("count").and_then(|value| {
            let count = whole_number(value).and_then(|count| u16::try_from(count).ok());
            if count.is_none() {
                self.problem(
                    value.span(),
                    "this cannot be a `count`",
                    format!("Write a whole number from 1 to {}.", u16::MAX),
                );
            }
            count.map(|count| (count, value.span()))
        });
        let Some((name, at)) = self.text(part, "name") else {
            if !part.table.contains_key("name") {
                self.missing(
                    part,
                    "this runner has no name",
                    "Write `name = \"<name>\"`. GitHub shows it by that name too.",
                );
            }
            return None;
        };
        let name = self.checked(at.clone(), RunnerName::parse(name))?;
        let (count, count_at) = count.unwrap_or((1, at.clone()));
        match expand(&name, count) {
            Ok((names, pool)) => Some((names, pool, at)),
            Err(invalid) => {
                let at = if invalid.field == "count" {
                    count_at
                } else {
                    at
                };
                self.problems.push(Problem::invalid(at, invalid));
                None
            }
        }
    }

    /// CFG-2.
    fn target(&mut self, part: &Part) -> Option<Target> {
        const EXPECTED: &str = "Write either `repo = \"<owner>/<name>\"` or `org = \"<name>\"`.";
        let has = |key| part.table.contains_key(key);
        match (has("repo"), has("org")) {
            (true, true) => {
                let org = part.table.get_key_value("org");
                let at = org.map_or(part.at.clone(), |(key, _)| key.span());
                self.problem(at, "this runner has both a `repo` and an `org`", EXPECTED);
                None
            }
            (false, false) => {
                self.missing(
                    part,
                    "this runner has neither a `repo` nor an `org`",
                    EXPECTED,
                );
                None
            }
            (true, false) => {
                let (repo, at) = self.text(part, "repo")?;
                self.checked(at, Repository::parse(repo).map(Target::from))
            }
            (false, true) => {
                let (org, at) = self.text(part, "org")?;
                self.checked(at, Organisation::parse(org).map(Target::from))
            }
        }
    }

    /// The account, and what says so in the file (CFG-4).
    fn account(&mut self, part: &Part, only: Option<&AccountName>) -> Option<(AccountName, Span)> {
        if let Some((account, at)) = self.text(part, "account") {
            let account = self.checked(at.clone(), AccountName::parse(account))?;
            return Some((account, at));
        }
        if part.table.contains_key("account") {
            return None;
        }
        if let Some(only) = only {
            return Some((only.clone(), part.at.clone()));
        }
        self.missing(
            part,
            "this runner does not say which account it runs as",
            "Write `account = \"<name>\"`. It can be left out only if the file defines exactly one \
             account.",
        );
        None
    }

    /// What says that the runner has a desktop, if anything does (GUI-1).
    fn gui(&mut self, part: &Part) -> Option<Span> {
        const EXPECTED: &str =
            "Write `gui = true` for a runner that needs a desktop, and leave it out for any other.";
        self.is_true(part, "gui", EXPECTED)
    }

    /// Whether its jobs run in Linux machines (LNX-1).
    fn linux(&mut self, part: &Part) -> bool {
        const EXPECTED: &str = "Write `linux = true` for a runner whose jobs each get a Linux machine, and \
                                leave it out for any other.";
        self.is_true(part, "linux", EXPECTED).is_some()
    }

    /// What a Linux runner's jobs are built for (LNX-60).
    fn arch(&mut self, part: &Part, linux: bool) -> Arch {
        if !linux && let Some((name, _)) = part.table.get_key_value("arch") {
            self.problem(
                name.span(),
                "`arch` is for a Linux runner",
                "Write `linux = true` too, or leave it out.",
            );
            return Arch::default();
        }
        let arch = self.text(part, "arch");
        let arch = arch.and_then(|(text, at)| self.checked(at, Arch::parse(text)));
        arch.unwrap_or_default()
    }

    /// Where it says `true` for this.
    fn is_true(&mut self, part: &Part, key: &str, expected: &str) -> Option<Span> {
        let value = part.table.get(key)?;
        let is = value.get_ref().as_bool();
        if is.is_none() {
            let why = format!("`{key}` is {}, and not `true` or `false`", kind(value));
            self.problem(value.span(), why, expected);
        }
        is?.then(|| value.span())
    }

    /// A Linux runner has neither an account to choose nor a desktop (LNX-2).
    fn no_account(&mut self, part: &Part) -> Option<(Option<AccountName>, Span)> {
        for (key, why) in [
            (
                "account",
                "a Linux runner has an account of its own, which Fartlek makes for it",
            ),
            ("gui", "a Linux runner has no desktop"),
        ] {
            if let Some((key, value)) = part.table.get_key_value(key)
                && value.get_ref().as_bool() != Some(false)
            {
                let expected = format!("Leave out `{key}` or `linux`.", key = key.get_ref());
                self.problem(key.span(), why, expected);
            }
        }
        Some((None, part.at.clone()))
    }

    /// What its machines may use (LNX-3).
    fn machine(&mut self, part: &Part, linux: bool) -> Machine {
        const KEYS: [&str; 4] = ["cpus", "memory", "disk", "time-limit"];
        let mut machine = Machine::default();
        for key in KEYS {
            let Some((name, value)) = part.table.get_key_value(key) else {
                continue;
            };
            if !linux {
                let why = format!("`{key}` is for the machines of a Linux runner");
                self.problem(
                    name.span(),
                    why,
                    "Write `linux = true` too, or leave it out.",
                );
                continue;
            }
            let mut one = Machine::default();
            if key == "cpus" {
                let cpus = whole_number(value).and_then(|cpus| u32::try_from(cpus).ok());
                if cpus.is_none() {
                    let expected = "Write a whole number, such as `cpus = 4`.";
                    self.problem(
                        value.span(),
                        "this is no number of processor cores",
                        expected,
                    );
                }
                one.cpus = cpus;
            } else {
                let Some((text, at)) = self.text(part, key) else {
                    continue;
                };
                match key {
                    "memory" => one.memory = self.checked(at, parse_size("memory", text)),
                    "disk" => one.disk = self.checked(at, parse_size("disk", text)),
                    _ => {
                        one.time_limit = parse_duration(text);
                        if one.time_limit.is_none() {
                            let why = format!("{text:?} is not a length of time");
                            self.problem(at, why, "Write it like `6h` or `90m`.");
                        }
                    }
                }
            }
            if self.checked(value.span(), one.check()).is_some() {
                machine = Machine {
                    cpus: one.cpus.or(machine.cpus),
                    memory: one.memory.or(machine.memory),
                    disk: one.disk.or(machine.disk),
                    time_limit: one.time_limit.or(machine.time_limit),
                };
            }
        }
        machine
    }

    fn labels(&mut self, part: &Part) -> BTreeSet<Label> {
        const EXPECTED: &str = "Write a list of texts, such as `labels = [\"xcode\", \"gpu\"]`.";
        let Some(value) = part.table.get("labels") else {
            return BTreeSet::new();
        };
        let Some(list) = value.get_ref().as_array() else {
            let why = format!("`labels` is {}, and not a list", kind(value));
            self.problem(value.span(), why, EXPECTED);
            return BTreeSet::new();
        };
        let mut labels = BTreeSet::new();
        for label in list.iter() {
            match label.get_ref().as_str() {
                Some(text) => labels.extend(self.checked(label.span(), Label::parse(text))),
                None => {
                    let why = format!("this label is {}, and not text", kind(label));
                    self.problem(label.span(), why, EXPECTED);
                }
            }
        }
        labels
    }

    /// No problem with a variable says what is in it.
    fn env(&mut self, part: &Part) -> BTreeMap<EnvName, String> {
        let mut env = BTreeMap::new();
        let Some(variables) = self.table(part, "env", "`env`") else {
            return env;
        };
        for (key, value) in variables.table {
            let name = self.checked(key.span(), EnvName::parse(key.get_ref()));
            let Some(text) = value.get_ref().as_str() else {
                self.problem(
                    key.span(),
                    format!(
                        "the value of this variable is {}, and not text",
                        kind(value)
                    ),
                    "Put it between quotation marks.",
                );
                continue;
            };
            let Some(name) = name else { continue };
            let one = Settings::new([], [(name.as_str(), text)], Run::Stopped);
            if self.checked(key.span(), one).is_some() {
                env.insert(name, text.to_owned());
            }
        }
        env
    }

    fn run(&mut self, part: &Part) -> Run {
        let Some((run, at)) = self.text(part, "run") else {
            return Run::Running;
        };
        Run::from_name(run).unwrap_or_else(|| {
            self.problem(
                at,
                format!("{run:?} is nothing that a runner can be told"),
                "Write `run = \"running\"` or `run = \"stopped\"`. Without it, it runs.",
            );
            Run::Running
        })
    }

    /// Refuses every key but these (CFG-5).
    fn know(&mut self, part: &Part, known: &[&str]) {
        for (key, value) in part.table {
            let name = key.get_ref();
            if known.contains(&&**name) {
                continue;
            }
            let secret = ["token", "secret", "password"];
            let named = name.to_ascii_lowercase();
            let is_secret = secret.iter().any(|word| named.contains(word))
                || value.get_ref().as_str().is_some_and(looks_like_token);
            let known: Vec<_> = known.iter().map(|key| format!("`{key}`")).collect();
            let expected = match is_secret {
                // CFG-7.
                true => "No token goes into this file. Delete it here, and sign in with `gh auth \
                         login` or `fartlek auth login --with-token`."
                    .to_owned(),
                false => format!("What can be here is {}.", known.join(", ")),
            };
            let name = name.escape_debug();
            let why = format!("Fartlek does not know `{name}` in {}", part.what);
            self.problem(key.span(), why, expected);
        }
    }

    /// A text that may be there, and where it is.
    fn text<'a>(&mut self, part: &Part<'a>, key: &str) -> Option<(&'a str, Span)> {
        let value = part.table.get(key)?;
        let text = value.get_ref().as_str();
        if text.is_none() {
            self.problem(
                value.span(),
                format!("`{key}` is {}, and not text", kind(value)),
                format!("Write it between quotation marks, as in `{key} = \"…\"`."),
            );
        }
        text.map(|text| (text, value.span()))
    }

    /// A table that may be there.
    fn table<'a>(&mut self, part: &Part<'a>, key: &str, what: &'static str) -> Option<Part<'a>> {
        let (key, value) = part.table.get_key_value(key)?;
        self.as_table(value, key.span(), what)
    }

    fn as_table<'a>(
        &mut self,
        value: &'a Value<'a>,
        at: Span,
        what: &'static str,
    ) -> Option<Part<'a>> {
        let table = value.get_ref().as_table();
        if table.is_none() {
            self.problem(
                at.clone(),
                format!("{what} is {}, and not a table", kind(value)),
                "Give it a header in brackets, and its keys on the lines after that.",
            );
        }
        table.map(|table| Part { table, at, what })
    }
}

type Expanded = (Vec<RunnerName>, Option<crate::runner::PoolName>, Span);

/// The names that the entries so far stand for.
#[derive(Default)]
struct Names {
    /// Each with where it is from.
    runners: BTreeMap<String, Span>,
    /// The same, and the first runner of it.
    pools: BTreeMap<String, (Span, String)>,
}

impl Names {
    /// Returns the first name that was there already.
    fn add(&mut self, names: &[RunnerName], pool: Option<String>, at: &Span) -> Option<String> {
        if let (Some(pool), Some(first)) = (pool, names.first()) {
            self.pools
                .entry(pool)
                .or_insert((at.clone(), first.to_string()));
        }
        let mut taken = None;
        for name in names {
            if self.runners.contains_key(name.as_str()) {
                taken.get_or_insert(name.to_string());
            } else {
                self.runners.insert(name.to_string(), at.clone());
            }
        }
        taken
    }

    /// The names that stand for a runner and for a pool (CFG-3, CLI-30): where the later one of the two
    /// is, the name, and a runner of the pool.
    fn clashes(self) -> impl Iterator<Item = (Span, String, String)> {
        let Self { runners, pools } = self;
        pools.into_iter().filter_map(move |(name, (at, first))| {
            let runner = runners.get(&name)?;
            let later = if runner.start > at.start {
                runner.clone()
            } else {
                at
            };
            Some((later, name, first))
        })
    }
}

fn whole_number(value: &Value) -> Option<i128> {
    let number = value.get_ref().as_integer()?;
    i128::from_str_radix(number.as_str(), number.radix()).ok()
}

/// What a value is, with its article.
fn kind(value: &Value) -> &'static str {
    match value.get_ref() {
        DeValue::String(_) => "text",
        DeValue::Integer(_) | DeValue::Float(_) => "a number",
        DeValue::Boolean(_) => "`true` or `false`",
        DeValue::Datetime(_) => "a date or a time",
        DeValue::Array(_) => "a list",
        DeValue::Table(_) => "a table",
    }
}

#[cfg(test)]
mod tests;
