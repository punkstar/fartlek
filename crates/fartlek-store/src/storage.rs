//! Which directory is the storage root (DMN-73, STO-11).

use fartlek_core::account::AccountName;
use fartlek_core::runner::RunnerName;
use fartlek_core::storage::{StorageId, StorageRecord, StorageRoot};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::values::{unknown, wrong};
use crate::{Result, Store, accounts};

impl Store {
    /// The storage root. `None` if there has never been one.
    pub async fn storage(&self) -> Result<Option<StorageRecord>> {
        self.read("read the storage root in Fartlek's database", find)
            .await
    }

    /// Keeps the first storage root there is. If there is one already, that one stays. Returns the one
    /// that there is now.
    pub async fn add_storage(&self, storage: &StorageRecord) -> Result<StorageRecord> {
        let storage = storage.clone();
        self.write("record the storage root in Fartlek's database", move |t| {
            if let Some(known) = find(t)? {
                return Ok(known);
            }
            save(t, &storage)?;
            Ok(storage)
        })
        .await
    }

    /// How often the storage root has gone (STO-24).
    pub async fn storage_losses(&self) -> Result<u32> {
        self.read("read the storage root in Fartlek's database", |t| {
            let losses = t.query_row("SELECT losses FROM storage", [], |row| row.get(0));
            Ok(losses.optional()?.unwrap_or(0))
        })
        .await
    }

    /// Keeps how often it has gone, also when another takes its place.
    pub async fn save_storage_losses(&self, losses: u32) -> Result<()> {
        self.write("record the storage root in Fartlek's database", move |t| {
            t.execute("UPDATE storage SET losses = ?1", [losses])?;
            Ok(())
        })
        .await
    }

    /// Keeps another storage root in place of the one there is. `None` only asks whether that could be
    /// done. That needs that no runner and no managed account is recorded, also half made ones,
    /// and none can be meanwhile (STO-14).
    pub async fn change_storage(&self, storage: Option<&StorageRecord>) -> Result<StorageChanged> {
        let storage = storage.cloned();
        self.write("record the storage root in Fartlek's database", move |t| {
            let runners = names(t, "SELECT name FROM runners ORDER BY name")?;
            let runners = runners.iter().map(|name| RunnerName::parse(name));
            let runners: Vec<_> = runners
                .collect::<std::result::Result<_, _>>()
                .map_err(|e| wrong(0, &e))?;
            let accounts = accounts::all(t)?.into_iter();
            let managed = accounts.filter(|account| account.managed().is_some());
            let accounts: Vec<_> = managed.map(|account| account.name).collect();
            if !runners.is_empty() || !accounts.is_empty() {
                return Ok(StorageChanged::InUse { runners, accounts });
            }
            if let Some(storage) = storage {
                save(t, &storage)?;
            }
            Ok(StorageChanged::Changed)
        })
        .await
    }
}

/// Whose files there are, and where.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Recorded {
    /// The names of all runners.
    pub runners: Vec<String>,
    /// The names of all accounts, also of half made ones.
    pub accounts: Vec<String>,
    pub storage: Option<StorageRecord>,
}

pub fn recorded(t: &Transaction<'_>) -> rusqlite::Result<Recorded> {
    Ok(Recorded {
        runners: names(t, "SELECT name FROM runners ORDER BY name")?,
        accounts: names(t, "SELECT name FROM accounts ORDER BY name")?,
        storage: find(t)?,
    })
}

/// What became of a storage root that was to take the place of another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StorageChanged {
    Changed,
    /// These have their files in the one there is. Nothing happened.
    InUse {
        runners: Vec<RunnerName>,
        accounts: Vec<AccountName>,
    },
}

fn names(t: &Transaction<'_>, sql: &str) -> rusqlite::Result<Vec<String>> {
    t.prepare(sql)?.query_map([], |row| row.get(0))?.collect()
}

fn find(t: &Transaction<'_>) -> rusqlite::Result<Option<StorageRecord>> {
    t.query_row("SELECT id, path, volume FROM storage", [], |row| {
        let id: String = row.get(0)?;
        Ok(StorageRecord {
            id: StorageId::parse(&id).ok_or_else(|| unknown(0, &id))?,
            root: StorageRoot::parse(&row.get::<_, String>(1)?).map_err(|e| wrong(1, &e))?,
            volume: row.get(2)?,
        })
    })
    .optional()
}

fn save(t: &Transaction<'_>, storage: &StorageRecord) -> rusqlite::Result<()> {
    t.execute(
        "INSERT INTO storage (one, id, path, volume) VALUES (1, ?1, ?2, ?3)
         ON CONFLICT (one) DO UPDATE SET id = ?1, path = ?2, volume = ?3",
        params![
            storage.id.as_str(),
            storage.root.path().to_string_lossy(),
            storage.volume,
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn record(random: u64, path: &str) -> StorageRecord {
        StorageRecord {
            id: StorageId::new(random),
            root: StorageRoot::parse(path).unwrap(),
            volume: "disk".to_owned(),
        }
    }

    #[tokio::test]
    async fn sto_1_sto_11_there_is_one_storage_root_and_it_survives_the_daemon() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        assert_eq!(store.storage().await, Ok(None));
        let first = record(1, "/Volumes/My Data/fartlek");
        assert_eq!(store.add_storage(&first).await, Ok(first.clone()));
        let second = record(2, "/data");
        assert_eq!(store.add_storage(&second).await, Ok(first.clone()));
        drop(store);
        let store = Store::open(dir.path()).await.unwrap();
        assert_eq!(store.storage().await, Ok(Some(first)));
    }

    #[tokio::test]
    async fn dmn_15_what_is_recorded_can_be_read_without_changing_anything() {
        let dir = TempDir::new().unwrap();
        assert_eq!(crate::recorded(dir.path()).await, Ok(Recorded::default()));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);

        let store = Store::open(dir.path()).await.unwrap();
        let storage = record(1, "/data");
        store.add_storage(&storage).await.unwrap();
        let ci = fartlek_core::account::Account {
            name: AccountName::parse("ci").unwrap(),
            kind: fartlek_core::account::AccountKind::Existing,
            user: fartlek_core::account::UserName::parse("ci").unwrap(),
            path: None,
        };
        store.add_account(&ci, false).await.unwrap();
        let expected = Recorded {
            runners: vec![],
            accounts: vec!["ci".to_owned()],
            storage: Some(storage),
        };
        // While a daemon has it open, and after that.
        assert_eq!(crate::recorded(dir.path()).await, Ok(expected.clone()));
        drop(store);
        assert_eq!(crate::recorded(dir.path()).await, Ok(expected));
        for entry in std::fs::read_dir(dir.path()).unwrap() {
            let name = entry.unwrap().file_name().into_string().unwrap();
            assert!(crate::is_own_file(&name), "{name}");
        }
        for (name, own) in [
            ("store.db.copying-journal", true),
            ("store.db.copy-3-v12", true),
            ("store.db.old", false),
            ("notes", false),
        ] {
            assert_eq!(crate::is_own_file(name), own, "{name}");
        }
    }

    #[tokio::test]
    async fn sto_24_how_often_the_storage_went_survives_the_daemon_and_another_storage_root() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        assert_eq!(store.storage_losses().await, Ok(0));
        store.add_storage(&record(1, "/first")).await.unwrap();
        store.save_storage_losses(3).await.unwrap();
        let other = record(2, "/second");
        let changed = store.change_storage(Some(&other)).await;
        assert_eq!(changed, Ok(StorageChanged::Changed));
        drop(store);
        let store = Store::open(dir.path()).await.unwrap();
        assert_eq!(store.storage().await, Ok(Some(other)));
        assert_eq!(store.storage_losses().await, Ok(3));
    }
}
