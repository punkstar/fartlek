//! The files the store keeps in the state directory.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rusqlite::backup::{Backup, StepResult};
use rusqlite::{Connection, ffi};

use crate::error::{Error, Result};

/// The database itself.
pub const DATABASE: &str = "store.db";
const UNFINISHED_COPY: &str = "store.db.copying";
const COPIES_KEPT: usize = 3;

/// Readable and writable by the owner, which is root, and by nobody else (DMN-12).
const PRIVATE: u32 = 0o600;

pub fn database_path(state_dir: &Path) -> PathBuf {
    state_dir.join(DATABASE)
}

/// Whether the store makes a file of this name beside its database: the database, a copy of it, or what
/// SQLite adds to one of them.
pub fn is_own_file(name: &str) -> bool {
    let suffixes = ["", "-journal", "-wal", "-shm"];
    let whole = suffixes.iter().any(|suffix| {
        let name = name.strip_suffix(suffix);
        name.is_some_and(|name| name == DATABASE || name == UNFINISHED_COPY)
    });
    whole || parse_copy_name(name).is_some()
}

/// Makes sure the database's file exists and is private, before anything is written to it.
/// SQLite gives the files it adds beside a database the same mode.
pub fn prepare_database(path: &Path) -> io::Result<()> {
    match create_private(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        result => return result,
    }
    for suffix in ["", "-wal", "-shm"] {
        match fs::set_permissions(with_suffix(path, suffix), Permissions::from_mode(PRIVATE)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    Ok(())
}

/// Copies the database beside itself, then deletes the copies that are no longer kept
/// (DMN-72).
///
/// A copy is named `store.db.copy-<number>-v<schema>`. The number only goes up, so the
/// newest copy is known without trusting the clock.
pub fn copy_database(state_dir: &Path, database: &Connection, schema: u32) -> Result<()> {
    let failed = |why: &dyn std::fmt::Display| {
        Error::failed(
            format!("copy Fartlek's database in {state_dir:?} before updating it"),
            why,
        )
    };

    // Written under another name first, so that a copy with its final name is always whole.
    let unfinished = state_dir.join(UNFINISHED_COPY);
    remove_unfinished(&unfinished).map_err(|error| failed(&error))?;
    create_private(&unfinished).map_err(|error| failed(&error))?;
    write_copy(database, &unfinished).map_err(|error| failed(&error))?;
    keep_copy(state_dir, &unfinished, schema).map_err(|error| failed(&error))
}

fn write_copy(database: &Connection, to: &Path) -> rusqlite::Result<()> {
    const EVERY_PAGE: std::ffi::c_int = -1;
    let mut copy = Connection::open(to)?;
    if Backup::new(database, &mut copy)?.step(EVERY_PAGE)? != StepResult::Done {
        // Something else has the database locked. The daemon does not wait for it for ever.
        let busy = ffi::Error::new(ffi::SQLITE_BUSY);
        return Err(rusqlite::Error::SqliteFailure(busy, None));
    }
    copy.close().map_err(|(_, error)| error)
}

fn keep_copy(state_dir: &Path, unfinished: &Path, schema: u32) -> io::Result<()> {
    let mut copies = copies_in(state_dir)?;
    let number = copies.last().map_or(1, |copy| copy.number + 1);

    File::open(unfinished)?.sync_all()?;
    fs::rename(
        unfinished,
        state_dir.join(format!("{DATABASE}.copy-{number}-v{schema}")),
    )?;
    File::open(state_dir)?.sync_all()?;

    // An upgrade that keeps failing takes the same copy at every start. Without this, those
    // would push out the older ones.
    let (same, mut older): (Vec<_>, Vec<_>) =
        copies.drain(..).partition(|copy| copy.schema == schema);
    older.truncate(older.len().saturating_sub(COPIES_KEPT - 1));
    for copy in same.iter().chain(&older) {
        fs::remove_file(&copy.path)?;
    }
    Ok(())
}

fn remove_unfinished(path: &Path) -> io::Result<()> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        match fs::remove_file(with_suffix(path, suffix)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            result => result?,
        }
    }
    Ok(())
}

struct Copy {
    number: u64,
    schema: u32,
    path: PathBuf,
}

/// The copies in a directory, oldest first. Files with any other name are left out, so
/// they are never deleted.
fn copies_in(state_dir: &Path) -> io::Result<Vec<Copy>> {
    let mut copies = Vec::new();
    for entry in fs::read_dir(state_dir)? {
        let entry = entry?;
        if let Some((number, schema)) = entry.file_name().to_str().and_then(parse_copy_name) {
            copies.push(Copy {
                number,
                schema,
                path: entry.path(),
            });
        }
    }
    copies.sort_by_key(|copy| copy.number);
    Ok(copies)
}

fn parse_copy_name(name: &str) -> Option<(u64, u32)> {
    let (number, schema) = name
        .strip_prefix(DATABASE)?
        .strip_prefix(".copy-")?
        .split_once("-v")?;
    Some((number.parse().ok()?, schema.parse().ok()?))
}

fn create_private(path: &Path) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE)
        .open(path)
        .map(drop)
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}
