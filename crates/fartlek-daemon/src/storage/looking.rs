//! Knowing whether the storage root is there (STO-20, STO-23, STO-25).
//!
//! What was seen last is kept, and whoever watches is told when it changes. It is looked at when the
//! daemon starts, before anything else is done, whenever a volume is mounted or unmounted, every
//! 10 seconds, and before anything is done that needs it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use fartlek_core::storage::{Marker, StorageRecord, StorageRoot, Unavailable, Volume, if_lost};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::{Storage, read_marker};
use crate::hub::Hub;
use crate::operations::Operations;
use crate::problem::Problem;

/// How often it is looked at, whatever the operating system tells (STO-23).
pub const LOOK_EVERY: Duration = Duration::from_secs(10);

/// How long the system gets to say how things are. A volume that is going away may never answer.
const PATIENCE: Duration = Duration::from_secs(2);

/// How the storage root was when somebody looked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub record: Arc<StorageRecord>,
    pub marker: Marker,
    /// `None` if there is nothing there, or if the system does not say.
    pub volume: Option<Volume>,
}

/// A marker that is being read, and where. One that never comes to an end is not begun again and
/// again.
pub struct Reading {
    root: StorageRoot,
    marker: JoinHandle<Marker>,
}

impl Found {
    /// Before anybody has looked.
    pub(super) fn nothing(record: StorageRecord) -> Self {
        Self {
            record: Arc::new(record),
            marker: Marker::Absent,
            volume: None,
        }
    }

    pub fn availability(&self) -> Result<(), Unavailable> {
        self.record.availability(&self.marker)
    }
}

impl Storage {
    /// How it was the last time that somebody looked.
    pub fn last_seen(&self) -> Arc<Found> {
        let now = self.0.now.lock();
        now.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Whether it is there, as far as anybody has seen. It asks nobody.
    pub fn is_available(&self) -> bool {
        self.last_seen().availability().is_ok()
    }

    /// Whether it is there now, for what cannot wait. Nobody is told what comes of it.
    pub fn is_there_now(&self) -> bool {
        let record = self.record();
        record.availability(&read_marker(&record.root)).is_ok()
    }

    /// Has the hub know how the storage root is from now on.
    pub fn announce_to(&self, hub: &Hub) {
        // The first one stays.
        let hub = self.0.hub.get_or_init(|| hub.clone());
        hub.put_storage(self.last_seen());
    }

    /// Looks whether it is there. The volume is asked about only if that has changed.
    pub async fn check(&self) -> Result<(), Unavailable> {
        let mut looking = self.0.looking.lock().await;
        let before = self.last_seen();
        let marker = marker_of(&before.record.root, &mut looking).await;
        if marker == before.marker {
            return before.availability();
        }
        self.take_in(&before.record, marker).await.availability()
    }

    /// Makes sure that `remove`, a command that removes something, can go on now: with the storage root
    /// if it deletes `files` there, and only without it if it is to leave them (STO-26).
    pub async fn check_removal(
        &self,
        leave_data: bool,
        remove: &str,
        files: &str,
    ) -> Result<(), Problem> {
        match (self.check().await, leave_data) {
            (Ok(()), false) | (Err(_), true) => Ok(()),
            (Ok(()), true) => Err(Problem::StorageAvailable(remove.to_owned())),
            (Err(unavailable), false) => {
                Err(Problem::from(unavailable).or_if_lost(&if_lost(remove, files)))
            }
        }
    }

    /// Looks at the storage root, and at its volume. It changes nothing there.
    pub async fn look(&self) -> Arc<Found> {
        let mut looking = self.0.looking.lock().await;
        let record = self.record();
        let marker = marker_of(&record.root, &mut looking).await;
        self.take_in(&record, marker).await
    }

    /// Looks for the first time.
    pub(super) async fn look_first(&self) {
        if let Err(Unavailable { why, next }) = self.look().await.availability() {
            // It is no error, and no warning either: a volume can take its time (STO-25).
            tracing::info!(why, "Waiting for the storage root. {next}");
        }
    }

    /// Goes on looking for as long as the daemon runs. `news` comes each time that the storage root is
    /// there and was not when this looked before, or the other way round.
    pub fn keep_looking<W>(&self, operations: &Operations, news: impl Fn() -> W + Send + 'static)
    where
        W: Future<Output = ()> + Send,
    {
        let changes = self.0.volumes.changes();
        let changes = changes.inspect_err(|error| {
            let every = LOOK_EVERY.as_secs();
            tracing::warn!("Only looking for the storage root every {every} seconds. {error}");
        });
        let this = self.clone();
        let before = Arc::new(AtomicBool::new(self.is_available()));
        operations.now_and_every_or_when(LOOK_EVERY, changes.ok(), move || {
            let (this, before, news) = (this.clone(), before.clone(), news());
            async move {
                let is_there = this.look().await.availability().is_ok();
                if before.swap(is_there, Ordering::Relaxed) != is_there {
                    news.await;
                }
            }
        });
    }

    /// Another storage root was chosen, and this is how it is.
    pub(super) async fn set(&self, record: StorageRecord, volume: Volume) {
        // Nobody is to find the old one gone after this.
        let _looking = self.0.looking.lock().await;
        self.store(Found {
            marker: Marker::Id(record.id.clone()),
            record: Arc::new(record),
            volume: Some(volume),
        });
    }

    async fn take_in(&self, record: &Arc<StorageRecord>, marker: Marker) -> Arc<Found> {
        let before = self.last_seen();
        let asking = self.0.volumes.holding(record.root.path());
        let volume = match timeout(PATIENCE, asking).await {
            Ok(Ok(volume)) => volume,
            Ok(Err(error)) => {
                // Said once, and not at every look.
                if before.volume.is_some() || before.marker != marker {
                    tracing::warn!(
                        "Could not find out which volume runners' files are on: {error}"
                    );
                }
                None
            }
            Err(_) => None,
        };
        self.store(Found {
            record: record.clone(),
            marker,
            volume,
        })
    }

    fn store(&self, found: Found) -> Arc<Found> {
        let found = Arc::new(found);
        let before = {
            let now = self.0.now.lock();
            let mut now = now.unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *now, found.clone())
        };
        if before == found {
            return found;
        }
        // Before there is a hub, nobody has been told anything yet.
        if let Some(hub) = self.0.hub.get() {
            match (before.availability(), found.availability()) {
                (Ok(()), Err(Unavailable { why, .. })) => {
                    tracing::warn!(why, "The storage root is not available any more.");
                }
                (Err(_), Ok(())) => tracing::info!("The storage root is available."),
                _ => {}
            }
            hub.put_storage(found.clone());
        }
        found
    }
}

/// Reads a marker that may be on a volume that does not answer.
async fn marker_of(root: &StorageRoot, reading: &mut Option<Reading>) -> Marker {
    let silent = || Marker::Wrong("the operating system did not answer".to_owned());
    if let Some(mut earlier) = reading.take_if(|earlier| earlier.root == *root)
        && timeout(PATIENCE, &mut earlier.marker).await.is_err()
    {
        *reading = Some(earlier);
        return silent();
    }
    // What an earlier one has found may not be so any more.
    let at = root.clone();
    let mut marker = tokio::task::spawn_blocking(move || read_marker(&at));
    match timeout(PATIENCE, &mut marker).await {
        Ok(read) => read.unwrap_or_else(|_| silent()),
        Err(_) => {
            let root = root.clone();
            *reading = Some(Reading { root, marker });
            silent()
        }
    }
}

#[cfg(test)]
mod tests;
