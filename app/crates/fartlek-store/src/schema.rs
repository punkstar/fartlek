//! The migrations, and running them.

use std::path::Path;

use rusqlite::{Connection, TransactionBehavior};

use crate::error::{Error, Result};
use crate::files;

/// Every change to the schema, oldest first. The first is number 1. SQLite's `user_version`
/// holds the number of the last one that ran.
///
/// To change the schema, add `migrations/<number>_<name>.sql` and list it here with
/// `include_str!`. One that has been released is never edited, moved or removed. A migration
/// runs inside a transaction, so it holds no `BEGIN` or `COMMIT`.
pub const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_operations.sql"),
    include_str!("../migrations/0002_runners.sql"),
    include_str!("../migrations/0003_accounts.sql"),
    include_str!("../migrations/0004_settled_steps.sql"),
    include_str!("../migrations/0005_jobs.sql"),
    include_str!("../migrations/0006_on_github.sql"),
    include_str!("../migrations/0007_mark.sql"),
    include_str!("../migrations/0008_uid.sql"),
    include_str!("../migrations/0009_managed_accounts.sql"),
    include_str!("../migrations/0010_account_path.sql"),
    include_str!("../migrations/0011_storage.sql"),
    include_str!("../migrations/0012_missed_output.sql"),
    include_str!("../migrations/0013_storage_losses.sql"),
    include_str!("../migrations/0014_gui.sql"),
    include_str!("../migrations/0015_linux.sql"),
    include_str!("../migrations/0016_metrics.sql"),
    include_str!("../migrations/0017_accepted.sql"),
    include_str!("../migrations/0018_arch.sql"),
];

pub fn version(connection: &Connection) -> rusqlite::Result<u32> {
    connection.pragma_query_value(None, "user_version", |row| row.get(0))
}

/// Refuses a database that a newer Fartlek wrote (DMN-71). It changes nothing.
pub fn refuse_newer(connection: &Connection, path: &Path, migrations: &[&str]) -> Result<()> {
    let found = version(connection)
        .map_err(|error| Error::failed(format!("read Fartlek's database at {path:?}"), error))?;
    let known = migrations.len() as u32;
    if found > known {
        return Err(Error::NewerSchema {
            path: path.to_owned(),
            found,
            known,
        });
    }
    Ok(())
}

/// Runs the migrations that have not run yet, each in a transaction of its own (DMN-71). If
/// there are any, the database is copied once, before the first of them (DMN-72).
///
/// Foreign keys must be off. SQLite cannot turn them off inside a transaction, and a
/// migration that rebuilds a table needs them off. They are checked before each commit.
pub fn migrate(connection: &mut Connection, state_dir: &Path, migrations: &[&str]) -> Result<()> {
    let unreadable =
        |error| Error::failed(format!("read Fartlek's database in {state_dir:?}"), error);
    let failed = |number: u32, why: &dyn std::fmt::Display| {
        let from = number - 1;
        Error::failed(
            format!(
                "update Fartlek's database in {state_dir:?} from format {from} to format {number}"
            ),
            why,
        )
    };

    let current = version(connection).map_err(unreadable)?;
    // A database that is only now being created has nothing in it to copy.
    let new = current == 0 && is_empty(connection).map_err(unreadable)?;

    if !new && current < migrations.len() as u32 {
        files::copy_database(state_dir, connection, current)?;
    }
    for (number, sql) in (1..).zip(migrations).skip(current as usize) {
        let broken_links = run(connection, number, sql).map_err(|error| failed(number, &error))?;
        if broken_links > 0 {
            let why = format!("{broken_links} rows would point at rows that do not exist");
            return Err(failed(number, &why));
        }
    }
    Ok(())
}

/// Runs one migration and commits it, unless it leaves rows that point at nothing. Returns
/// how many there are.
fn run(connection: &mut Connection, number: u32, sql: &str) -> rusqlite::Result<u32> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    transaction.execute_batch(sql)?;
    let broken_links =
        transaction.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })?;
    if broken_links == 0 {
        transaction.pragma_update(None, "user_version", number)?;
        transaction.commit()?;
    }
    Ok(broken_links)
}

fn is_empty(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row("SELECT count(*) = 0 FROM sqlite_schema", [], |row| {
        row.get(0)
    })
}
