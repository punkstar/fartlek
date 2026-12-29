//! Runners (DMN-73).

use fartlek_core::runner::{
    AccountName, GroupName, Identity, PoolName, Run, Runner, RunnerName, Settings, State,
};
use fartlek_core::{Host, Invalid, Organisation, Repository, Target};
use rusqlite::types::Type;
use rusqlite::{Row, Transaction, params};

use crate::values::{milliseconds, time, unknown};
use crate::{Result, Store};

impl Store {
    /// Every runner, ordered by name.
    pub async fn runners(&self) -> Result<Vec<Runner>> {
        self.read("read the runners in Fartlek's database", all)
            .await
    }

    /// Keeps a new runner. If there is one with its name, nothing happens and this returns
    /// `false` (RUN-1).
    pub async fn add_runner(&self, runner: &Runner) -> Result<bool> {
        let runner = runner.clone();
        self.write("record a runner in Fartlek's database", move |t| {
            let added = insert(t, &runner)?;
            if added {
                insert_settings(t, &runner)?;
            }
            Ok(added)
        })
        .await
    }

    /// Keeps a runner's settings, state and registrations as they are now. Everything else
    /// about it never changes (RUN-2). Returns `false` if there is no runner with its name.
    pub async fn save_runner(&self, runner: &Runner) -> Result<bool> {
        let runner = runner.clone();
        self.write("record a runner in Fartlek's database", move |t| {
            let saved = update(t, &runner)?;
            if saved {
                let name = runner.name().as_str();
                t.execute("DELETE FROM runner_labels WHERE runner = ?1", [name])?;
                t.execute("DELETE FROM runner_env WHERE runner = ?1", [name])?;
                insert_settings(t, &runner)?;
            }
            Ok(saved)
        })
        .await
    }
}

fn insert(t: &Transaction<'_>, runner: &Runner) -> rusqlite::Result<bool> {
    let identity = runner.identity();
    let (target_kind, host) = match identity.target() {
        Target::Repository(repository) => ("repository", repository.host()),
        Target::Organisation(organisation) => ("organisation", organisation.host()),
    };
    let state = runner.state();
    let added = t.execute(
        "INSERT INTO runners VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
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
        ],
    )?;
    Ok(added > 0)
}

fn update(t: &Transaction<'_>, runner: &Runner) -> rusqlite::Result<bool> {
    let state = runner.state();
    let saved = t.execute(
        "UPDATE runners SET run = ?2, state = ?3, reason = ?4, why = ?5, job = ?6, since = ?7,
                            registrations = ?8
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
        ],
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
                reason, why, job, since, registrations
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
    let identity = Identity::new(
        RunnerName::parse(&text(0)?).map_err(|error| wrong(0, &error))?,
        target.map_err(|error| wrong(3, &error))?,
        AccountName::parse(&text(4)?).map_err(|error| wrong(4, &error))?,
        group.map_err(|error| wrong(5, &error))?,
        pool.map_err(|error| wrong(6, &error))?,
    );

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
    Ok(Runner::new(
        identity.map_err(|error| wrong(5, &error))?,
        Settings::new(labels, env, run).map_err(|error| wrong(0, &error))?,
        state?,
        time(row.get(12)?),
        row.get(13)?,
    ))
}

/// What is in the store was checked before it got there, so this is a broken store or one that
/// an older Fartlek with other rules wrote.
fn wrong(column: usize, invalid: &Invalid) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, Type::Text, invalid.why.clone().into())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use fartlek_core::runner::{Blocked, Failed};
    use tempfile::TempDir;

    use super::*;

    fn runner(name: &str, target: &str, state: State) -> Runner {
        let target = Target::parse(target).unwrap();
        let group = matches!(target, Target::Organisation(_)).then_some("Mac minis");
        let identity = Identity::new(
            RunnerName::parse(name).unwrap(),
            target,
            AccountName::parse("ci").unwrap(),
            group.map(|group| GroupName::parse(group).unwrap()),
            Some(PoolName::parse("web").unwrap()),
        );
        let settings = Settings::new(["xcode", "gpu"], [("A", "1"), ("B", "")], Run::Running);
        let since = SystemTime::UNIX_EPOCH + Duration::from_millis(1_234);
        Runner::new(identity.unwrap(), settings.unwrap(), state, since, 3)
    }

    async fn store(dir: &TempDir) -> Store {
        Store::open(dir.path()).await.unwrap()
    }

    #[tokio::test]
    async fn run_5_run_68_a_runner_in_any_state_survives_the_daemon() {
        let job = || "build / test".to_owned();
        let mut states = vec![
            State::Installing,
            State::Registering,
            State::Stopped,
            State::Starting,
            State::Idle,
            State::Busy { job: job() },
            State::Draining { job: job() },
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
        let before = store(&dir).await;
        for runner in &runners {
            assert_eq!(before.add_runner(runner).await, Ok(true));
        }
        drop(before);
        assert_eq!(store(&dir).await.runners().await.unwrap(), runners);
    }

    #[tokio::test]
    async fn run_1_a_name_is_used_once_whatever_the_target() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir).await;
        let first = runner("web", "acme/web", State::Idle);
        assert_eq!(store.add_runner(&first).await, Ok(true));
        let second = runner("web", "acme/api", State::Stopped);
        assert_eq!(store.add_runner(&second).await, Ok(false));
        assert_eq!(store.runners().await.unwrap(), [first]);
    }

    #[tokio::test]
    async fn run_3_settings_and_state_can_change() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir).await;
        let mut web = runner("web", "acme/web", State::Idle);
        assert_eq!(store.save_runner(&web).await, Ok(false), "it is not there");
        store.add_runner(&web).await.unwrap();
        let other = runner("other", "acme/web", State::Idle);
        store.add_runner(&other).await.unwrap();

        web.settings = Settings::new(["gpu", "new"], [("B", "2")], Run::Stopped).unwrap();
        web.enter(State::Stopped, SystemTime::UNIX_EPOCH);
        web.registrations += 1;
        assert_eq!(store.save_runner(&web).await, Ok(true));
        assert_eq!(store.runners().await.unwrap(), [other, web]);
    }

    #[tokio::test]
    async fn run_2_the_store_refuses_to_change_what_a_runner_is() {
        let dir = TempDir::new().unwrap();
        let store = store(&dir).await;
        let web = runner("web", "acme/web", State::Idle);
        store.add_runner(&web).await.unwrap();

        // Saving one that is something else keeps what this one is.
        store
            .save_runner(&runner("web", "acme/api", State::Idle))
            .await
            .unwrap();
        assert_eq!(store.runners().await.unwrap(), std::slice::from_ref(&web));

        for column in ["name", "target", "account", "runner_group", "pool"] {
            let change = format!("UPDATE runners SET {column} = 'x'");
            let changed = store.write("change it", move |t| t.execute(&change, []));
            let error = changed.await.unwrap_err().to_string();
            assert!(error.contains("cannot change"), "{column}: {error}");
        }
        assert_eq!(store.runners().await.unwrap(), [web]);
    }
}
