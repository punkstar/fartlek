//! The only code that touches SQLite, and its migrations.
//!
//! No SQL and no SQLite type leaves this crate. What the daemon needs to keep or to look up
//! is a method on [`Store`], built on `read` or `write`.
//!
//! The store holds no secrets (DMN-73). A method never takes one, so none can be written.

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

mod accepted;
mod accounts;
mod error;
mod files;
mod jobs;
mod metrics;
mod operations;
mod runners;
mod schema;
mod storage;
#[cfg(test)]
mod tests;
mod values;

pub use accounts::{AccountAdded, AccountRemoved};
pub use error::{Error, Result};
pub use files::{DATABASE, is_own_file};
pub use jobs::{Heard, JobsBefore, JobsWanted};
pub use runners::RunnerAdded;
pub use storage::{Recorded, StorageChanged};

/// The daemon's database. Cloning it is cheap, and every clone is the same database.
///
/// SQLite blocks, so each call does its work on tokio's threads for blocking work and the
/// caller waits without holding up anything else. Changes happen one at a time. Reads have
/// a connection of their own and see the last finished change, so they never wait for one
/// that is in progress (DMN-34).
///
/// Dropping a call's future does not stop its work: a change that has started still finishes.
#[derive(Clone)]
pub struct Store {
    /// First, so that it closes first. The last connection to close tidies up the write-ahead
    /// log, and this one cannot, because it is read-only.
    reader: Arc<Mutex<Connection>>,
    writer: Arc<Mutex<Connection>>,
    was_created: bool,
}

impl Store {
    /// Opens the database in the state directory, creating it if it is not there, and runs
    /// the migrations it has not had (DMN-71).
    ///
    /// The directory must exist, and only the daemon may be able to write to it. The caller
    /// makes sure that no other daemon is using it (DMN-5).
    pub async fn open(state_dir: &Path) -> Result<Self> {
        Self::open_with(state_dir, schema::MIGRATIONS).await
    }

    async fn open_with(state_dir: &Path, migrations: &'static [&'static str]) -> Result<Self> {
        let state_dir = state_dir.to_owned();
        blocking("open Fartlek's database", move || {
            open_blocking(&state_dir, migrations)
        })
        .await
    }

    /// Whether there was no database before this one was opened.
    pub fn was_created(&self) -> bool {
        self.was_created
    }

    /// The number of the last migration that ran, or 0 if there has been none.
    pub async fn schema_version(&self) -> Result<u32> {
        self.read("read the format of Fartlek's database", |transaction| {
            schema::version(transaction)
        })
        .await
    }

    /// Looks something up. Everything `work` reads is from the same moment.
    ///
    /// `what` completes "Could not …" for a person.
    async fn read<T: Send + 'static>(
        &self,
        what: &'static str,
        work: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T> {
        in_transaction(&self.reader, TransactionBehavior::Deferred, what, work).await
    }

    /// Changes something. Either all of `work` is kept or, if it fails, none of it. Once this
    /// returns, the change survives the daemon being killed.
    ///
    /// `what` completes "Could not …" for a person.
    async fn write<T: Send + 'static>(
        &self,
        what: &'static str,
        work: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T> + Send + 'static,
    ) -> Result<T> {
        in_transaction(&self.writer, TransactionBehavior::Immediate, what, work).await
    }
}

async fn in_transaction<T: Send + 'static>(
    connection: &Arc<Mutex<Connection>>,
    behavior: TransactionBehavior,
    what: &'static str,
    work: impl FnOnce(&Transaction<'_>) -> rusqlite::Result<T> + Send + 'static,
) -> Result<T> {
    let connection = connection.clone();
    blocking(what, move || {
        // A panic while the lock was held rolled its transaction back, so the connection is
        // still good.
        let mut connection = connection.lock().unwrap_or_else(PoisonError::into_inner);
        let run = || {
            let transaction = connection.transaction_with_behavior(behavior)?;
            let value = work(&transaction)?;
            transaction.commit()?;
            Ok(value)
        };
        run().map_err(|error: rusqlite::Error| Error::failed(what, error))
    })
    .await
}

async fn blocking<T: Send + 'static>(
    what: &str,
    work: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        Err(error) => match error.try_into_panic() {
            Ok(panic) => std::panic::resume_unwind(panic),
            Err(_) => Err(Error::failed(what, "the daemon is stopping")),
        },
    }
}

fn open_blocking(state_dir: &Path, migrations: &[&str]) -> Result<Store> {
    let path = files::database_path(state_dir);
    let what = format!("open Fartlek's database at {path:?}");
    let failed = |error: rusqlite::Error| Error::failed(&what, error);

    files::prepare_database(&path).map_err(|error| Error::failed(&what, error))?;
    let mut writer = connect(&path, OpenFlags::SQLITE_OPEN_READ_WRITE).map_err(failed)?;
    schema::refuse_newer(&writer, &path, migrations)?;

    let was_created = schema::version(&writer).map_err(failed)? == 0;
    configure(&writer).map_err(failed)?;
    schema::migrate(&mut writer, state_dir, migrations)?;
    writer
        .pragma_update(None, "foreign_keys", true)
        .map_err(failed)?;

    let reader = connect(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(failed)?;
    Ok(Store {
        reader: Arc::new(Mutex::new(reader)),
        writer: Arc::new(Mutex::new(writer)),
        was_created,
    })
}

/// What the store in this directory has a record of. For when no daemon runs. It runs no migrations and
/// changes nothing that is recorded. A store that was never made, or never finished, has nothing.
pub async fn recorded(state_dir: &Path) -> Result<Recorded> {
    let path = files::database_path(state_dir);
    blocking("read Fartlek's database", move || {
        let what = format!("read Fartlek's database at {path:?}");
        let failed = |error: rusqlite::Error| Error::failed(&what, error);
        if let Err(error) = std::fs::symlink_metadata(&path)
            && error.kind() == std::io::ErrorKind::NotFound
        {
            return Ok(Recorded::default());
        }
        let mut reader = connect(&path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(failed)?;
        schema::refuse_newer(&reader, &path, schema::MIGRATIONS)?;
        if schema::version(&reader).map_err(failed)? == 0 {
            return Ok(Recorded::default());
        }
        let mut read = || storage::recorded(&reader.transaction()?);
        read().map_err(failed)
    })
    .await
}

/// Opens a file that is already there. A path is never read as a URI, and each connection
/// has a lock of its own, so SQLite's are not needed.
fn connect(path: &Path, access: OpenFlags) -> rusqlite::Result<Connection> {
    Connection::open_with_flags(path, access | OpenFlags::SQLITE_OPEN_NO_MUTEX)
}

fn configure(writer: &Connection) -> rusqlite::Result<()> {
    // Lets reads go on during a change.
    writer.pragma_update_and_check(None, "journal_mode", "wal", |_| Ok(()))?;
    // A finished change is on the disk before the next step of an operation starts (DMN-42).
    writer.pragma_update(None, "synchronous", "full")?;
    writer.pragma_update(None, "foreign_keys", false)
}
