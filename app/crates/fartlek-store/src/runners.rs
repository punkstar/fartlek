//! Runners (DMN-73).

use std::time::{Duration, SystemTime};

use fartlek_core::account::{Account, AccountName};
use fartlek_core::operation::Operation;
use fartlek_core::runner::{
    Arch, GroupName, Identity, JobResult, Machine, Mark, Output, PoolName, Run, Runner, RunnerName,
    Settings, State,
};
use fartlek_core::{Host, Organisation, Repository, Target};
use rusqlite::{Row, Transaction, params};

use crate::values::{milliseconds, time, unknown, wrong};
use crate::{AccountAdded, Result, Store, accounts, operations};

/// What became of a runner that was to be kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunnerAdded {
    Added,
    /// There is one with its name (RUN-1). Nothing happened.
    NameTaken,
    /// There are runners of a pool with its name, which stands for them (CLI-30). Nothing happened.
    NameOfPool,
    /// There is a runner with the name of its pool. Nothing happened.
    PoolOfRunner,
    /// There is no account with the name it gives (ACC-3). Nothing happened.
    NoSuchAccount,
    /// The account belongs to a Linux runner alone. Or this is one, and there is an account already where
    /// its own would be (LNX-2). Nothing happened.
    AccountTaken,
    /// The account is not created to the end, or it is being deleted (ACC-14, ACC-25). Nothing
    /// happened.
    AccountNotReady,
}

impl Store {
    /// Every runner, ordered by name.
    pub async fn runners(&self) -> Result<Vec<Runner>> {
        self.read("read the runners in Fartlek's database", all)
            .await
    }

    /// Keeps a new runner.
    pub async fn add_runner(&self, runner: &Runner) -> Result<RunnerAdded> {
        self.add(runner, None, None).await
    }

    /// Keeps a new runner together with the operation that adds it, or neither. So there is
    /// never a runner that is being added by nothing.
    pub async fn start_adding_runner(
        &self,
        runner: &Runner,
        operation: &Operation,
    ) -> Result<RunnerAdded> {
        self.add(runner, None, Some(operation.clone())).await
    }

    /// The same for a Linux runner, whose own account is kept with it (LNX-2). It need not be ready.
    pub async fn start_adding_linux_runner(
        &self,
        runner: &Runner,
        account: &Account,
        operation: &Operation,
    ) -> Result<RunnerAdded> {
        let (account, operation) = (account.clone(), operation.clone());
        self.add(runner, Some(account), Some(operation)).await
    }

    async fn add(
        &self,
        runner: &Runner,
        account: Option<Account>,
        operation: Option<Operation>,
    ) -> Result<RunnerAdded> {
        let runner = runner.clone();
        self.write("record a runner in Fartlek's database", move |t| {
            // Before anything is written, because nothing is undone here.
            if let Some(clash) = clash(t, &runner)? {
                return Ok(clash);
            }
            if let Some(account) = &account
                && accounts::add(t, account, false)? != AccountAdded::Added
            {
                return Ok(RunnerAdded::AccountTaken);
            }
            match accounts::find(t, runner.identity().account())? {
                None => return Ok(RunnerAdded::NoSuchAccount),
                Some(found) if account.is_none() && found.check_ready().is_err() => {
                    return Ok(RunnerAdded::AccountNotReady);
                }
                Some(_) => {}
            }
            if is_taken(t, runner.identity().account())? {
                return Ok(RunnerAdded::AccountTaken);
            }
            if !insert(t, &runner)? {
                return Ok(RunnerAdded::NameTaken);
            }
            update(t, &runner)?;
            insert_settings(t, &runner)?;
            if let Some(operation) = &operation {
                operations::save(t, operation)?;
            }
            Ok(RunnerAdded::Added)
        })
        .await
    }

    /// Keeps a runner's settings, state and registrations as they are now. Everything else
    /// about it never changes (RUN-2). Returns `false` if there is no runner with its name.
    pub async fn save_runner(&self, runner: &Runner) -> Result<bool> {
        self.save(runner, None).await
    }

    /// The same together with the operation that changes the runner, or neither.
    pub async fn start_changing_runner(
        &self,
        runner: &Runner,
        operation: &Operation,
    ) -> Result<bool> {
        self.save(runner, Some(operation.clone())).await
    }

    async fn save(&self, runner: &Runner, operation: Option<Operation>) -> Result<bool> {
        let runner = runner.clone();
        self.write("record a runner in Fartlek's database", move |t| {
            let saved = update(t, &runner)?;
            if saved {
                if let Some(operation) = &operation {
                    operations::save(t, operation)?;
                }
                let name = runner.name().as_str();
                t.execute("DELETE FROM runner_labels WHERE runner = ?1", [name])?;
                t.execute("DELETE FROM runner_env WHERE runner = ?1", [name])?;
                insert_settings(t, &runner)?;
            }
            Ok(saved)
        })
        .await
    }

    /// Deletes a runner's record, and what goes with it. The history of its jobs stays, and none of
    /// them runs any more (RUN-94, RUN-83). It is no failure if there is no such runner.
    pub async fn remove_runner(&self, name: &RunnerName, now: SystemTime) -> Result<()> {
        let name = name.clone();
        self.write("delete a runner in Fartlek's database", move |t| {
            t.execute(
                "UPDATE jobs SET ended_at = max(started_at, ?2), result = ?3
                 WHERE runner = ?1 AND ended_at IS NULL",
                params![name.as_str(), milliseconds(now), JobResult::Unknown.name()],
            )?;
            t.execute("DELETE FROM runners WHERE name = ?1", [name.as_str()])?;
            Ok(())
        })
        .await
    }
}

/// Whether a name would stand for a runner and for a pool.
fn clash(t: &Transaction<'_>, runner: &Runner) -> rusqlite::Result<Option<RunnerAdded>> {
    let name = runner.name().as_str();
    let has = |column: &str, value: &str| {
        let query = format!("SELECT EXISTS (SELECT 1 FROM runners WHERE {column} = ?1)");
        t.query_row(&query, [value], |row| row.get::<_, bool>(0))
    };
    if has("name", name)? {
        return Ok(Some(RunnerAdded::NameTaken));
    }
    if has("pool", name)? {
        return Ok(Some(RunnerAdded::NameOfPool));
    }
    Ok(match runner.identity().pool() {
        Some(pool) if has("name", pool.as_str())? => Some(RunnerAdded::PoolOfRunner),
        _ => None,
    })
}

/// Whether an account belongs to a Linux runner (LNX-2).
fn is_taken(t: &Transaction<'_>, account: &AccountName) -> rusqlite::Result<bool> {
    let query = "SELECT EXISTS (SELECT 1 FROM runners WHERE account = ?1 AND linux = 1)";
    t.query_row(query, [account.as_str()], |row| row.get(0))
}

fn insert(t: &Transaction<'_>, runner: &Runner) -> rusqlite::Result<bool> {
    let identity = runner.identity();
    let (target_kind, host) = match identity.target() {
        Target::Repository(repository) => ("repository", repository.host()),
        Target::Organisation(organisation) => ("organisation", organisation.host()),
    };
    let state = runner.state();
    let added = t.execute(
        "INSERT INTO runners (name, host, target_kind, target, account, runner_group, pool, run,
                              state, reason, why, job, since, registrations, mark, gui, linux,
                              arch)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
         ON CONFLICT (name) DO NOTHING",
        params![
            identity.name().as_str(),
            host.name(),
            target_kind,
            identity.target().to_string(),
            identity.account().as_str(),
            identity.group().map(GroupName::as_str),
            identity.pool().map(PoolName::as_str),
            runner.settings.run.name(),
            state.name(),
            state.reason(),
            state.why(),
            state.job(),
            milliseconds(runner.since()),
            runner.registrations,
            runner.mark().as_str(),
            identity.gui(),
            identity.linux(),
            identity.arch().unwrap_or_default().name(),
        ],
    )?;
    Ok(added > 0)
}

/// Changes what [`Store::save_runner`] does, except the settings that are lists.
pub fn update(t: &Transaction<'_>, runner: &Runner) -> rusqlite::Result<bool> {
    let state = runner.state();
    let machine = &runner.settings.machine;
    // No size that is accepted is too large for the database.
    let number = |number: u64| i64::try_from(number).unwrap_or(i64::MAX);
    let saved = t.execute(
        "UPDATE runners SET run = ?2, state = ?3, reason = ?4, why = ?5, job = ?6, since = ?7,
                            registrations = ?8, on_github = ?9, uid = ?10,
                            unsure_since = ?11, storage_losses = ?12,
                            machine_cpus = ?13, machine_memory = ?14, machine_disk = ?15,
                            machine_time_limit = ?16
         WHERE name = ?1",
        params![
            runner.name().as_str(),
            runner.settings.run.name(),
            state.name(),
            state.reason(),
            state.why(),
            state.job(),
            milliseconds(runner.since()),
            runner.registrations,
            runner.on_github,
            runner.uid,
            runner.unsure_since().map(milliseconds),
            runner.storage_losses,
            machine.cpus,
            machine.memory.map(number),
            machine.disk.map(number),
            machine.time_limit.map(|limit| number(limit.as_secs())),
        ],
    )?;
    // Without a row nothing was read, and so nothing seen.
    t.execute(
        "UPDATE runner_output SET seen = ?2 WHERE runner = ?1",
        [runner.name().as_str(), runner.output.name()],
    )?;
    Ok(saved > 0)
}

fn insert_settings(t: &Transaction<'_>, runner: &Runner) -> rusqlite::Result<()> {
    let name = runner.name().as_str();
    let mut statement = t.prepare("INSERT INTO runner_labels VALUES (?1, ?2)")?;
    for label in &runner.settings.labels {
        statement.execute([name, label.as_str()])?;
    }
    let mut statement = t.prepare("INSERT INTO runner_env VALUES (?1, ?2, ?3)")?;
    for (variable, value) in &runner.settings.env {
        statement.execute([name, variable.as_str(), value])?;
    }
    Ok(())
}

fn all(t: &Transaction<'_>) -> rusqlite::Result<Vec<Runner>> {
    let mut labels = t.prepare("SELECT label FROM runner_labels WHERE runner = ?1")?;
    let mut env = t.prepare("SELECT name, value FROM runner_env WHERE runner = ?1")?;
    t.prepare(
        "SELECT name, host, target_kind, target, account, runner_group, pool, run, state,
                reason, why, job, since, registrations,
                (SELECT seen FROM runner_output WHERE runner = runners.name), on_github, mark, uid,
                unsure_since, storage_losses, gui, linux, machine_cpus, machine_memory,
                machine_disk, machine_time_limit, arch
         FROM runners ORDER BY name",
    )?
    .query_map([], |row| {
        let name: String = row.get(0)?;
        let labels = labels.query_map([&name], |row| row.get(0))?;
        let labels = labels.collect::<rusqlite::Result<Vec<String>>>()?;
        let env = env.query_map([&name], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let env = env.collect::<rusqlite::Result<Vec<(String, String)>>>()?;
        read(row, &labels, &env)
    })?
    .collect()
}

fn read(row: &Row<'_>, labels: &[String], env: &[(String, String)]) -> rusqlite::Result<Runner> {
    let text = |column| row.get::<_, String>(column);
    let maybe = |column| row.get::<_, Option<String>>(column);

    Host::named(&text(1)?).map_err(|error| wrong(1, &error))?;
    let (kind, target) = (text(2)?, text(3)?);
    let target = match kind.as_str() {
        "repository" => Repository::parse(&target).map(Target::Repository),
        "organisation" => Organisation::parse(&target).map(Target::Organisation),
        kind => return Err(unknown(2, kind)),
    };
    let group = maybe(5)?.map(|group| GroupName::parse(&group)).transpose();
    let pool = maybe(6)?.map(|pool| PoolName::parse(&pool)).transpose();
    let name = RunnerName::parse(&text(0)?).map_err(|error| wrong(0, &error))?;
    let target = target.map_err(|error| wrong(3, &error))?;
    let account = AccountName::parse(&text(4)?).map_err(|error| wrong(4, &error))?;
    let group = group.map_err(|error| wrong(5, &error))?;
    let pool = pool.map_err(|error| wrong(6, &error))?;
    let identity = match row.get(21)? {
        true => {
            let arch = text(26)?;
            let arch = Arch::from_name(&arch).ok_or_else(|| unknown(26, &arch))?;
            Identity::new_linux(name, target, group, pool).and_then(|made| made.for_arch(arch))
        }
        false => Identity::new(name, target, account.clone(), group, pool),
    };
    let identity = identity.map_err(|error| wrong(5, &error))?;
    if *identity.account() != account {
        return Err(unknown(4, account.as_str()));
    }

    let run = text(7)?;
    let run = Run::from_name(&run).ok_or_else(|| unknown(7, &run))?;
    let labels = labels.iter().map(String::as_str);
    let env = env.iter().map(|(name, value)| (&**name, &**value));
    let (state, reason) = (text(8)?, maybe(9)?);
    let known = State::from_parts(&state, reason.as_deref(), maybe(11)?, maybe(10)?);
    let state = known.ok_or_else(|| {
        let reason = reason.unwrap_or_default();
        unknown(8, format!("{state} {reason}").trim_end())
    });
    let mark = text(16)?;
    let mut settings = Settings::new(labels, env, run).map_err(|error| wrong(0, &error))?;
    settings.machine = Machine {
        cpus: row.get(22)?,
        memory: row.get::<_, Option<i64>>(23)?.map(i64::cast_unsigned),
        disk: row.get::<_, Option<i64>>(24)?.map(i64::cast_unsigned),
        time_limit: row
            .get::<_, Option<i64>>(25)?
            .map(|seconds| Duration::from_secs(seconds.cast_unsigned())),
    };
    let mut runner = Runner::new(
        identity.with_gui(row.get(20)?),
        Mark::parse(&mark).ok_or_else(|| unknown(16, &mark))?,
        settings,
        state?,
        time(row.get(12)?),
        row.get(13)?,
    );
    runner.on_github = row.get(15)?;
    runner.uid = row.get(17)?;
    runner.storage_losses = row.get(19)?;
    if let Some(output) = maybe(14)? {
        runner.output = Output::from_name(&output).ok_or_else(|| unknown(14, &output))?;
    }
    let unsure_since: Option<i64> = row.get(18)?;
    Ok(runner.with_unsure_since(unsure_since.map(time)))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use fartlek_core::account::{Account, AccountKind, UserName};
    use fartlek_core::operation::{Plan, RequestedBy, StepPlan, Subject, SubjectKind};
    use fartlek_core::runner::log::Position;
    use fartlek_core::runner::{Blocked, Failed, Job};
    use tempfile::TempDir;

    use super::*;
    use crate::{AccountRemoved, Heard, JobsWanted};

    fn runner(name: &str, target: &str, state: State) -> Runner {
        runner_of("pool", name, target, state)
    }

    fn runner_of(pool: &str, name: &str, target: &str, state: State) -> Runner {
        let target = Target::parse(target).unwrap();
        let group = matches!(target, Target::Organisation(_)).then_some("Mac minis");
        let identity = Identity::new(
            RunnerName::parse(name).unwrap(),
            target,
            AccountName::parse("ci").unwrap(),
            group.map(|group| GroupName::parse(group).unwrap()),
            Some(PoolName::parse(pool).unwrap()),
        );
        let settings = Settings::new(["xcode", "gpu"], [("A", "1"), ("B", "")], Run::Running);
        let since = SystemTime::UNIX_EPOCH + Duration::from_millis(1_234);
        // Each has its own.
        let mark = Mark::new(
            name.bytes()
                .fold(0, |mark, byte| mark << 8 | u64::from(byte)),
        );
        Runner::new(identity.unwrap(), mark, settings.unwrap(), state, since, 3)
    }

    /// Keeps one as it was done before runners had a mark.
    fn insert_old(t: &Transaction<'_>, runner: &Runner) -> rusqlite::Result<()> {
        let (identity, state) = (runner.identity(), runner.state());
        let text = |text: Option<&str>| text.map(str::to_owned);
        t.execute(
            "INSERT INTO runners (name, host, target_kind, target, account, runner_group, pool,
                                  run, state, reason, why, since, registrations)
             VALUES (?1, 'github.com', 'repository', ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                runner.name().as_str(),
                identity.target().to_string(),
                identity.account().as_str(),
                text(identity.group().map(GroupName::as_str)),
                text(identity.pool().map(PoolName::as_str)),
                runner.settings.run.name(),
                state.name(),
                state.reason(),
                state.why(),
                milliseconds(runner.since()),
                runner.registrations,
            ],
        )?;
        Ok(())
    }

    async fn store(dir: &TempDir) -> Store {
        Store::open(dir.path()).await.unwrap()
    }

    /// A store that has the account `ci`.
    async fn store_with_account(dir: &TempDir) -> Store {
        let store = store(dir).await;
        let ci = Account {
            name: AccountName::parse("ci").unwrap(),
            kind: AccountKind::Existing,
            user: UserName::parse("ci").unwrap(),
            path: None,
        };
        store.add_account(&ci, false).await.unwrap();
        store
    }

    #[tokio::test]
    async fn acc_3_acc_4_a_runner_names_an_account_that_exists() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir).await;
        let web = runner("web", "acme/web", State::Idle);
        assert_eq!(store.add_runner(&web).await, Ok(RunnerAdded::NoSuchAccount));
        assert_eq!(store.runners().await, Ok(vec![]));
        // A mistake in the code would not get past the database either.
        let insert = store.write("insert it", move |t| insert(t, &web));
        let error = insert.await.unwrap_err().to_string();
        assert!(error.contains("FOREIGN KEY"), "{error}");
    }

    #[tokio::test]
    async fn acc_14_an_account_stays_while_a_runner_uses_it() {
        let dir = TempDir::new().unwrap();
        let store = store_with_account(&dir).await;
        for name in ["web", "api"] {
            let runner = runner(name, "acme/web", State::Stopped);
            store.add_runner(&runner).await.unwrap();
        }
        let ci = AccountName::parse("ci").unwrap();
        let users = ["api", "web"].map(|name| RunnerName::parse(name).unwrap());
        for dry_run in [true, false] {
            let removed = store.remove_account(&ci, dry_run).await;
            assert_eq!(removed, Ok(AccountRemoved::InUse(users.to_vec())));
        }
        assert_eq!(store.accounts().await.unwrap().len(), 1);
        let delete = store.write("delete it", |t| t.execute("DELETE FROM accounts", []));
        let error = delete.await.unwrap_err().to_string();
        assert!(error.contains("FOREIGN KEY"), "{error}");
    }

    /// A pretend machine that was made before there were accounts.
    #[tokio::test]
    async fn dmn_71_runners_from_before_there_were_accounts_keep_what_they_have() {
        let dir = TempDir::new().unwrap();
        let before = &crate::schema::MIGRATIONS[..2];
        let store = Store::open_with(dir.path(), before).await.unwrap();
        let web = runner("web", "acme/web", State::Idle);
        let old = web.clone();
        let insert = store.write("insert it", move |t| {
            insert_old(t, &old)?;
            insert_settings(t, &old)
        });
        insert.await.unwrap();
        drop(store);

        let store = self::store(&dir).await;
        let kept = store.runners().await.unwrap();
        let now = &kept[0];
        assert_eq!(
            (now.identity(), &now.settings),
            (web.identity(), &web.settings)
        );
        assert_eq!((now.state(), now.since()), (web.state(), web.since()));
        assert_eq!(now.registrations, web.registrations);
        let accounts = store.accounts().await.unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].name.as_str(), "ci");
        assert_eq!(accounts[0].user.as_str(), "ci");
    }

    #[tokio::test]
    async fn run_5_run_68_a_runner_in_any_state_survives_the_daemon() {
        let job = || Some("build / test".to_owned());
        let mut states = vec![
            State::Installing,
            State::Registering,
            State::Stopped,
            State::Starting,
            State::Idle,
            State::Busy { job: job() },
            State::Draining { job: job() },
            State::Busy { job: None },
            State::Removing,
        ];
        states.extend(Blocked::ALL.map(State::Blocked));
        states.extend(Failed::ALL.map(|reason| State::Failed {
            reason,
            why: "it broke".to_owned(),
        }));
        let runners = states.into_iter().enumerate().map(|(number, state)| {
            let target = ["acme/web", "acme"][number % 2];
            runner(&format!("web-{number:02}"), target, state)
        });
        let runners: Vec<_> = runners.collect();

        let dir = TempDir::new().unwrap();
        let before = store_with_account(&dir).await;
        for runner in &runners {
            assert_eq!(before.add_runner(runner).await, Ok(RunnerAdded::Added));
        }
        drop(before);
        assert_eq!(store(&dir).await.runners().await.unwrap(), runners);
    }

    #[tokio::test]
    async fn run_99_what_nobody_knows_of_a_runner_is_still_unknown_to_the_next_daemon() {
        let dir = TempDir::new().unwrap();
        let store = store_with_account(&dir).await;
        let mut web = runner("web", "acme/web", State::Idle);
        store.add_runner(&web).await.unwrap();
        let later = web.since() + Duration::from_secs(5);
        web.missed(later, false);
        web.storage_losses = 2;
        assert_eq!(store.save_runner(&web).await, Ok(true));
        drop(store);
        let store = self::store(&dir).await;
        let kept = store.runners().await.unwrap();
        assert_eq!(kept[0].unsure_since(), Some(later));
        assert_eq!(kept, [web.clone()]);
        web.enter(State::Idle, later);
        assert_eq!(store.save_runner(&web).await, Ok(true));
        assert_eq!(store.runners().await.unwrap(), [web]);
    }

    #[tokio::test]
    async fn run_1_a_name_is_used_once_whatever_the_target() {
        let dir = TempDir::new().unwrap();
        let store = store_with_account(&dir).await;
        let first = runner("web", "acme/web", State::Idle);
        assert_eq!(store.add_runner(&first).await, Ok(RunnerAdded::Added));
        let second = runner("web", "acme/api", State::Stopped);
        assert_eq!(store.add_runner(&second).await, Ok(RunnerAdded::NameTaken));
        assert_eq!(store.runners().await.unwrap(), [first]);
    }

    #[tokio::test]
    async fn cfg_3_cli_30_no_name_stands_for_a_runner_and_for_a_pool() {
        let dir = TempDir::new().unwrap();
        let store = store_with_account(&dir).await;
        for (pool, name, expected) in [
            ("web", "web-1", RunnerAdded::Added),
            ("web", "web-2", RunnerAdded::Added),
            ("other", "web", RunnerAdded::NameOfPool),
            ("web-2", "web-2-1", RunnerAdded::PoolOfRunner),
            ("web", "web-1", RunnerAdded::NameTaken),
        ] {
            let runner = runner_of(pool, name, "acme/web", State::Idle);
            assert_eq!(store.add_runner(&runner).await, Ok(expected), "{name}");
        }
        assert_eq!(store.runners().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn dmn_42_a_runner_and_the_operation_that_adds_it_are_kept_together_or_not_at_all() {
        let dir = TempDir::new().unwrap();
        let store = store_with_account(&dir).await;
        let operation = |id, name: &str| {
            let plan = Plan {
                kind: "test",
                request: String::new(),
                what: "test".to_owned(),
                subject: Subject {
                    kind: SubjectKind::Runner,
                    name: name.to_owned(),
                },
                steps: vec![StepPlan {
                    name: "only",
                    title: "Only".to_owned(),
                    needs_secret: true,
                    can_undo: true,
                    settles: false,
                }],
            };
            let nick = RequestedBy {
                uid: 501,
                name: "nick".to_owned(),
            };
            Operation::start(id, plan, nick, SystemTime::UNIX_EPOCH)
        };
        let web = runner("web", "acme/web", State::Installing);
        let first = operation(1, "web");
        let added = store.start_adding_runner(&web, &first).await;
        assert_eq!(added, Ok(RunnerAdded::Added));
        // The name is taken, so the operation is not kept either.
        let added = store.start_adding_runner(&web, &operation(2, "x")).await;
        assert_eq!(added, Ok(RunnerAdded::NameTaken));
        // The operation is refused, so the runner is not kept either.
        let api = runner("api", "acme/web", State::Installing);
        let added = store.start_adding_runner(&api, &operation(3, "web")).await;
        added.unwrap_err();

        assert_eq!(store.runners().await.unwrap(), std::slice::from_ref(&web));
        assert_eq!(
            store.operations().await.unwrap(),
            std::slice::from_ref(&first)
        );
        // The same goes for changing one that is there.
        let mut changed = web.clone();
        changed.enter(State::Registering, SystemTime::UNIX_EPOCH);
        let second = operation(4, "web");
        let refused = store.start_changing_runner(&changed, &second).await;
        refused.unwrap_err();
        assert_eq!(store.runners().await.unwrap(), [web]);
        let saved = store.start_changing_runner(&changed, &first).await;
        assert_eq!(saved, Ok(true));
        assert_eq!(store.runners().await.unwrap(), [changed]);
        let absent = operation(5, "api");
        let saved = store.start_changing_runner(&api, &absent).await;
        assert_eq!(saved, Ok(false));
        assert_eq!(store.operations().await.unwrap(), [first]);
    }

    #[tokio::test]
    async fn run_3_run_98_settings_and_state_can_change() {
        let dir = TempDir::new().unwrap();
        let store = store_with_account(&dir).await;
        let mut web = runner("web", "acme/web", State::Idle);
        assert_eq!(store.save_runner(&web).await, Ok(false), "it is not there");
        store.add_runner(&web).await.unwrap();
        let other = runner("other", "acme/web", State::Idle);
        store.add_runner(&other).await.unwrap();

        web.settings = Settings::new(["gpu", "new"], [("B", "2")], Run::Stopped).unwrap();
        web.enter(State::Stopped, SystemTime::UNIX_EPOCH);
        web.registrations += 1;
        web.uid = Some(u32::MAX);
        assert_eq!(store.save_runner(&web).await, Ok(true));
        assert_eq!(store.runners().await.unwrap(), [other, web]);
    }

    #[tokio::test]
    async fn run_83_run_94_a_record_goes_with_all_that_is_its_own_and_the_history_stays() {
        let dir = TempDir::new().unwrap();
        let store = store_with_account(&dir).await;
        let at = |seconds| SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
        let mut web = runner("web", "acme/web", State::Removing);
        web.on_github = false;
        let other = runner("other", "acme/web", State::Idle);
        for runner in [&web, &other] {
            store.add_runner(runner).await.unwrap();
        }
        assert_eq!(store.runners().await.unwrap(), [other.clone(), web.clone()]);
        // One that was running when somebody made the log unreadable.
        let running = Job {
            name: "build".to_owned(),
            started_at: at(10),
            ended: None,
        };
        let heard = Heard {
            position: Position::beginning_of(1),
            job: Some(running),
        };
        store.save_heard(&web, vec![], heard).await.unwrap();

        for _ in 0..2 {
            store.remove_runner(web.name(), at(20)).await.unwrap();
            assert_eq!(store.runners().await.unwrap(), std::slice::from_ref(&other));
        }
        assert_eq!(store.heard(web.name()).await.unwrap(), None);
        let jobs = store.jobs(JobsWanted::default(), None, 10).await.unwrap();
        let ended = jobs[0].2.ended.unwrap();
        assert_eq!((ended.at, ended.result), (at(20), JobResult::Unknown));
        // Its name is free, and nothing of it is left in another one with the same name.
        let again = runner("web", "acme/api", State::Installing);
        assert_eq!(store.add_runner(&again).await, Ok(RunnerAdded::Added));
        assert_eq!(store.runners().await.unwrap(), [other, again]);
    }

    /// What was recorded before a runner could be repaired or removed.
    #[tokio::test]
    async fn run_95_dmn_71_a_refused_runner_from_before_is_not_on_github() {
        let dir = TempDir::new().unwrap();
        let before = &crate::schema::MIGRATIONS[..5];
        let store = Store::open_with(dir.path(), before).await.unwrap();
        let failed = |reason| State::Failed {
            reason,
            why: "it broke".to_owned(),
        };
        let old = [
            runner("a", "acme/web", State::Idle),
            runner("b", "acme/web", failed(Failed::RegistrationRefused)),
            runner("c", "acme/web", failed(Failed::RegistrationInterrupted)),
        ];
        let insert = store.write("insert them", move |t| {
            t.execute("INSERT INTO accounts VALUES ('ci', 'existing', 'ci')", [])?;
            old.iter().try_for_each(|old| insert_old(t, old))
        });
        insert.await.unwrap();
        drop(store);
        let runners = self::store(&dir).await.runners().await.unwrap();
        let on_github: Vec<_> = runners.iter().map(|runner| runner.on_github).collect();
        assert_eq!(on_github, [true, false, true]);
    }

    /// Runners from before there were marks get one each, and labels that could be taken for a mark
    /// go.
    #[tokio::test]
    async fn run_26_dmn_71_runners_from_before_there_were_marks_get_one_each() {
        let dir = TempDir::new().unwrap();
        let before = &crate::schema::MIGRATIONS[..6];
        let store = Store::open_with(dir.path(), before).await.unwrap();
        let old = ["a", "b"].map(|name| runner(name, "acme/web", State::Idle));
        let insert = store.write("insert them", move |t| {
            t.execute("INSERT INTO accounts VALUES ('ci', 'existing', 'ci')", [])?;
            old.iter().try_for_each(|old| insert_old(t, old))?;
            t.execute(
                "INSERT INTO runner_labels VALUES ('a', 'Fartlek-mini'), ('a', 'fartlek')",
                [],
            )
        });
        insert.await.unwrap();
        drop(store);
        let store = self::store(&dir).await;
        let runners = store.runners().await.unwrap();
        assert_ne!(runners[0].mark(), runners[1].mark());
        let labels: Vec<_> = runners[0].settings.labels.iter().collect();
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].as_str(), "fartlek");
        drop(store);
        // They keep it.
        assert_eq!(self::store(&dir).await.runners().await.unwrap(), runners);
    }

    #[tokio::test]
    async fn gui_1_dmn_71_a_runner_from_before_there_were_desktops_has_none() {
        let dir = TempDir::new().unwrap();
        let before = &crate::schema::MIGRATIONS[..6];
        let store = Store::open_with(dir.path(), before).await.unwrap();
        let old = runner("a", "acme/web", State::Idle);
        let insert = store.write("insert it", move |t| {
            t.execute("INSERT INTO accounts VALUES ('ci', 'existing', 'ci')", [])?;
            insert_old(t, &old)
        });
        insert.await.unwrap();
        drop(store);
        let store = self::store(&dir).await;
        let plain = runner("b", "acme/web", State::Idle);
        let new = Runner::new(
            plain.identity().clone().with_gui(true),
            plain.mark().clone(),
            plain.settings.clone(),
            State::Idle,
            plain.since(),
            0,
        );
        assert_eq!(store.add_runner(&new).await, Ok(RunnerAdded::Added));
        drop(store);
        let runners = self::store(&dir).await.runners().await.unwrap();
        let gui: Vec<_> = runners
            .iter()
            .map(|runner| runner.identity().gui())
            .collect();
        assert_eq!(gui, [false, true]);
    }

    #[tokio::test]
    async fn lnx_60_dmn_71_a_linux_runner_from_before_there_was_x64_is_for_arm64() {
        let dir = TempDir::new().unwrap();
        let before = &crate::schema::MIGRATIONS[..16];
        let store = Store::open_with(dir.path(), before).await.unwrap();
        let insert = store.write("insert it", move |t| {
            t.execute("INSERT INTO accounts (name, kind, user) VALUES ('linux-a', 'managed', 'x')", [])?;
            t.execute(
                "INSERT INTO runners (name, host, target_kind, target, account, run, state, since,
                                      registrations, mark, linux)
                 VALUES ('a', 'github.com', 'repository', 'acme/web', 'linux-a', 'running', 'idle', 0,
                         0, 'fartlek-0123456789abcdef', 1)",
                [],
            )
        });
        insert.await.unwrap();
        drop(store);
        let runners = self::store(&dir).await.runners().await.unwrap();
        assert_eq!(runners[0].identity().arch(), Some(Arch::Arm64));
    }

    #[tokio::test]
    async fn run_2_run_26_the_store_refuses_to_change_what_a_runner_is() {
        let dir = TempDir::new().unwrap();
        let store = store_with_account(&dir).await;
        let web = runner("web", "acme/web", State::Idle);
        store.add_runner(&web).await.unwrap();

        // Saving one that is something else keeps what this one is.
        store
            .save_runner(&runner("web", "acme/api", State::Idle))
            .await
            .unwrap();
        assert_eq!(store.runners().await.unwrap(), std::slice::from_ref(&web));

        for column in ["name", "target", "account", "runner_group", "pool", "mark"] {
            let change = format!("UPDATE runners SET {column} = 'x'");
            let changed = store.write("change it", move |t| t.execute(&change, []));
            let error = changed.await.unwrap_err().to_string();
            assert!(error.contains("cannot change"), "{column}: {error}");
        }
        assert_eq!(store.runners().await.unwrap(), [web]);
    }
}
