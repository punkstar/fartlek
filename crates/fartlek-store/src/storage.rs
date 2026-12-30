//! Which directory is the storage root (DMN-73, STO-11).

use fartlek_core::storage::{StorageId, StorageRecord, StorageRoot};
use rusqlite::{OptionalExtension, Transaction, params};

use crate::values::{unknown, wrong};
use crate::{Result, Store};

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
        "INSERT OR REPLACE INTO storage (one, id, path, volume) VALUES (1, ?1, ?2, ?3)",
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
}
