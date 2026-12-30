use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::mpsc;

use tempfile::TempDir;

use super::*;

const ONE: &str = "CREATE TABLE fruit (name TEXT NOT NULL) STRICT;
                   INSERT INTO fruit VALUES ('apple');";
const TWO: &str = "INSERT INTO fruit VALUES ('banana');";
const THREE: &str = "INSERT INTO fruit VALUES ('cherry');";
const FOUR: &str = "INSERT INTO fruit VALUES ('damson');";
const FIVE: &str = "INSERT INTO fruit VALUES ('elderberry');";
const SIX: &str = "INSERT INTO fruit VALUES ('fig');";
const BROKEN: &str = "INSERT INTO fruit VALUES ('bad'); INSERT INTO nowhere VALUES (1);";

async fn fruit(store: &Store) -> Vec<String> {
    store.read("list the fruit", |t| names(t)).await.unwrap()
}

fn names(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    connection
        .prepare("SELECT name FROM fruit ORDER BY name")?
        .query_map([], |row| row.get(0))?
        .collect()
}

async fn add_fruit(store: &Store, name: &'static str) {
    store
        .write("add fruit", move |t| {
            t.execute("INSERT INTO fruit VALUES (?1)", [name])
        })
        .await
        .unwrap();
}

fn files(dir: &TempDir) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn copies(dir: &TempDir) -> Vec<String> {
    let mut names = files(dir);
    names.retain(|name| name.contains("copy"));
    names
}

/// Fails for a file that anyone but its owner can touch.
fn assert_private(dir: &TempDir) {
    for name in files(dir) {
        let mode = fs::metadata(dir.path().join(&name))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "{name}");
    }
}

#[tokio::test]
async fn dmn_70_the_store_is_one_database_in_the_state_directory() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    assert_eq!(
        store.schema_version().await.unwrap() as usize,
        schema::MIGRATIONS.len()
    );
    assert!(store.was_created());
    drop(store);
    assert_eq!(files(&dir), ["store.db"]);

    let again = Store::open(dir.path()).await.unwrap();
    assert!(!again.was_created());
    drop(again);
    assert_eq!(files(&dir), ["store.db"]);
}

#[tokio::test]
async fn dmn_12_every_file_is_readable_only_by_its_owner() {
    let dir = TempDir::new().unwrap();
    Store::open_with(dir.path(), &[ONE]).await.unwrap();
    // Somebody loosened it while the daemon was stopped.
    let database = dir.path().join("store.db");
    fs::set_permissions(&database, fs::Permissions::from_mode(0o644)).unwrap();

    let store = Store::open_with(dir.path(), &[ONE, TWO]).await.unwrap();
    add_fruit(&store, "cherry").await;
    assert_eq!(
        files(&dir),
        [
            "store.db",
            "store.db-shm",
            "store.db-wal",
            "store.db.copy-1-v1"
        ]
    );
    assert_private(&dir);
}

#[tokio::test]
async fn dmn_71_migrations_run_once_and_in_order() {
    let dir = TempDir::new().unwrap();
    let store = Store::open_with(dir.path(), &[ONE, TWO]).await.unwrap();
    assert_eq!(store.schema_version().await.unwrap(), 2);
    assert_eq!(fruit(&store).await, ["apple", "banana"]);
    drop(store);

    let store = Store::open_with(dir.path(), &[ONE, TWO, THREE])
        .await
        .unwrap();
    assert_eq!(store.schema_version().await.unwrap(), 3);
    assert_eq!(fruit(&store).await, ["apple", "banana", "cherry"]);
}

#[tokio::test]
async fn dmn_71_a_newer_schema_is_refused_and_left_alone() {
    let dir = TempDir::new().unwrap();
    Store::open_with(dir.path(), &[ONE, TWO]).await.unwrap();
    let database = dir.path().join("store.db");
    let before = fs::read(&database).unwrap();

    let error = Store::open_with(dir.path(), &[ONE]).await.err().unwrap();
    assert_eq!(
        error,
        Error::NewerSchema {
            path: database.clone(),
            found: 2,
            known: 1
        }
    );
    assert!(error.to_string().contains("Install the newest version"));
    assert_eq!(fs::read(&database).unwrap(), before);
    assert_eq!(files(&dir), ["store.db"]);
}

#[tokio::test]
async fn dmn_71_a_migration_that_fails_changes_nothing() {
    let dir = TempDir::new().unwrap();
    Store::open_with(dir.path(), &[ONE]).await.unwrap();
    let error = Store::open_with(dir.path(), &[ONE, TWO, BROKEN])
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("to format 3"), "{error}");

    // The one before it was kept, and a fixed version carries on from there.
    let store = Store::open_with(dir.path(), &[ONE, TWO]).await.unwrap();
    assert_eq!(fruit(&store).await, ["apple", "banana"]);
}

#[tokio::test]
async fn dmn_71_a_migration_cannot_leave_rows_that_point_at_nothing() {
    const PARENT: &str = "CREATE TABLE parent (id INTEGER PRIMARY KEY) STRICT;
        CREATE TABLE child (parent INTEGER NOT NULL REFERENCES parent (id)) STRICT;
        INSERT INTO parent VALUES (1);
        INSERT INTO child VALUES (1);";
    const ORPHAN: &str = "DELETE FROM parent;";
    const REBUILD: &str = "CREATE TABLE rebuilt (id INTEGER PRIMARY KEY, name TEXT) STRICT;
        INSERT INTO rebuilt (id) SELECT id FROM parent;
        DROP TABLE parent;
        ALTER TABLE rebuilt RENAME TO parent;";

    let dir = TempDir::new().unwrap();
    let error = Store::open_with(dir.path(), &[PARENT, ORPHAN])
        .await
        .err()
        .unwrap();
    assert!(error.to_string().contains("1 rows would point"), "{error}");

    // Rebuilding a table that others point at is how SQLite changes a column.
    let store = Store::open_with(dir.path(), &[PARENT, REBUILD])
        .await
        .unwrap();
    assert_eq!(store.schema_version().await.unwrap(), 2);
    let orphan = store
        .write("add a child", |t| {
            t.execute("INSERT INTO child VALUES (9)", [])
        })
        .await;
    assert!(orphan.is_err(), "foreign keys are off after migrating");
}

#[tokio::test]
async fn dmn_72_one_copy_is_taken_before_each_upgrade_and_three_are_kept() {
    let dir = TempDir::new().unwrap();
    // A database that is being created has nothing to copy.
    let store = Store::open_with(dir.path(), &[ONE]).await.unwrap();
    assert_eq!(copies(&dir), [""; 0]);
    // While the store is open this is only in the write-ahead log, as it is after a crash.
    // The copy must have it.
    add_fruit(&store, "zucchini").await;
    Store::open_with(dir.path(), &[ONE, TWO]).await.unwrap();
    drop(store);
    assert_eq!(copies(&dir), ["store.db.copy-1-v1"]);
    let copy = Connection::open(dir.path().join("store.db.copy-1-v1")).unwrap();
    assert_eq!(names(&copy).unwrap(), ["apple", "zucchini"]);
    assert_eq!(schema::version(&copy).unwrap(), 1);
    drop(copy);

    // No migration, no copy.
    Store::open_with(dir.path(), &[ONE, TWO]).await.unwrap();
    assert_eq!(copies(&dir), ["store.db.copy-1-v1"]);

    // Several migrations in one start are one upgrade: one copy, from before the first.
    Store::open_with(dir.path(), &[ONE, TWO, THREE, FOUR])
        .await
        .unwrap();
    assert_eq!(copies(&dir), ["store.db.copy-1-v1", "store.db.copy-2-v2"]);
    let copy = Connection::open(dir.path().join("store.db.copy-2-v2")).unwrap();
    assert_eq!(names(&copy).unwrap(), ["apple", "banana", "zucchini"]);
    drop(copy);

    Store::open_with(dir.path(), &[ONE, TWO, THREE, FOUR, FIVE])
        .await
        .unwrap();
    Store::open_with(dir.path(), &[ONE, TWO, THREE, FOUR, FIVE, SIX])
        .await
        .unwrap();
    assert_eq!(
        copies(&dir),
        [
            "store.db.copy-2-v2",
            "store.db.copy-3-v4",
            "store.db.copy-4-v5"
        ]
    );
}

#[tokio::test]
async fn dmn_72_an_upgrade_that_keeps_failing_does_not_push_out_older_copies() {
    let dir = TempDir::new().unwrap();
    Store::open_with(dir.path(), &[ONE]).await.unwrap();
    Store::open_with(dir.path(), &[ONE, TWO]).await.unwrap();
    // The first of these starts gets as far as THREE. The rest begin from there.
    for _ in 0..5 {
        let result = Store::open_with(dir.path(), &[ONE, TWO, THREE, BROKEN]).await;
        assert!(result.is_err());
    }
    assert_eq!(
        copies(&dir),
        [
            "store.db.copy-1-v1",
            "store.db.copy-2-v2",
            "store.db.copy-6-v3"
        ]
    );
}

#[tokio::test]
async fn dmn_72_a_copy_cut_short_is_replaced_and_other_files_are_left_alone() {
    let dir = TempDir::new().unwrap();
    Store::open_with(dir.path(), &[ONE]).await.unwrap();
    for name in [
        "store.db.copying",
        "store.db.copying-journal",
        "store.db.copy-mine",
    ] {
        fs::write(dir.path().join(name), "half a copy").unwrap();
    }
    Store::open_with(dir.path(), &[ONE, TWO]).await.unwrap();
    assert_eq!(
        files(&dir),
        ["store.db", "store.db.copy-1-v1", "store.db.copy-mine"]
    );
}

#[tokio::test]
async fn dmn_72_without_a_copy_the_migration_does_not_run() {
    let dir = TempDir::new().unwrap();
    Store::open_with(dir.path(), &[ONE]).await.unwrap();
    // A directory in the way of the copy, which removing a file does not clear.
    fs::create_dir(dir.path().join("store.db.copying")).unwrap();
    let error = Store::open_with(dir.path(), &[ONE, TWO])
        .await
        .err()
        .unwrap();
    assert!(error.to_string().starts_with("Could not copy"), "{error}");

    let store = Store::open_with(dir.path(), &[ONE]).await.unwrap();
    assert_eq!(fruit(&store).await, ["apple"]);
}

/// Columns whose name says they hold a secret.
fn secret_columns(connection: &Connection) -> Vec<String> {
    let mut statement = connection
        .prepare(
            "SELECT t.name || '.' || c.name FROM sqlite_schema t, pragma_table_xinfo(t.name) c
             WHERE t.type = 'table'",
        )
        .unwrap();
    let columns = statement.query_map([], |row| row.get(0)).unwrap();
    columns
        .map(|column| column.unwrap())
        .filter(|column: &String| {
            let column = column.to_lowercase();
            ["token", "secret", "password", "credential", "private_key"]
                .iter()
                .any(|word| column.contains(word))
        })
        .collect()
}

#[tokio::test]
async fn dmn_73_no_column_is_named_for_a_secret() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).await.unwrap();
    assert_eq!(secret_columns(&store.writer.lock().unwrap()), [""; 0]);

    // The search does find one.
    let planted = Connection::open_in_memory().unwrap();
    planted
        .execute_batch("CREATE TABLE runner (name TEXT, registration_token TEXT)")
        .unwrap();
    assert_eq!(secret_columns(&planted), ["runner.registration_token"]);
}

#[tokio::test]
async fn a_read_does_not_wait_for_a_change_in_progress() {
    let dir = TempDir::new().unwrap();
    let store = Store::open_with(dir.path(), &[ONE]).await.unwrap();
    let (started, has_started) = tokio::sync::oneshot::channel();
    let (finish, may_finish) = mpsc::channel();

    let writer = store.clone();
    let change = tokio::spawn(async move {
        writer
            .write("add fruit", move |t| {
                t.execute(TWO, [])?;
                started.send(()).unwrap();
                may_finish.recv().unwrap();
                Ok(())
            })
            .await
    });
    has_started.await.unwrap();
    assert_eq!(fruit(&store).await, ["apple"]);
    finish.send(()).unwrap();
    change.await.unwrap().unwrap();
    assert_eq!(fruit(&store).await, ["apple", "banana"]);
}

#[tokio::test]
async fn a_change_that_fails_or_panics_is_undone_and_the_store_still_works() {
    let dir = TempDir::new().unwrap();
    let store = Store::open_with(dir.path(), &[ONE]).await.unwrap();
    let failed = store
        .write("add fruit", |t| {
            t.execute(TWO, [])?;
            t.execute("INSERT INTO nowhere VALUES (1)", [])
        })
        .await;
    assert!(
        failed
            .unwrap_err()
            .to_string()
            .starts_with("Could not add fruit: ")
    );

    let writer = store.clone();
    let panicked = tokio::spawn(async move {
        writer
            .write("add fruit", |t| -> rusqlite::Result<()> {
                t.execute(TWO, [])?;
                panic!("a bug");
            })
            .await
    });
    assert!(panicked.await.unwrap_err().is_panic());

    add_fruit(&store, "cherry").await;
    assert_eq!(fruit(&store).await, ["apple", "cherry"]);
}

#[tokio::test]
async fn a_file_that_is_not_a_database_is_refused() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("store.db"),
        "not a database, just some text",
    )
    .unwrap();
    let error = Store::open(dir.path()).await.err().unwrap();
    assert!(error.to_string().starts_with("Could not read"), "{error}");
}
