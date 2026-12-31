//! Knowing whether the storage root is there (STO-20, STO-23, STO-25).
//!
//! What was seen last is kept, and whoever watches is told when it changes. It is looked at when the
//! daemon starts, before anything else is done, whenever a volume is mounted or unmounted, every
//! 10 seconds, and before anything is done that needs it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::Duration;

use fartlek_core::short_size;
use fartlek_core::storage::{Marker, StorageRecord, StorageRoot, Unavailable, Volume, if_lost};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout};

use super::{Inner, Losses, Storage, read_marker};
use crate::hub::Hub;
use crate::operations::Operations;
use crate::problem::Problem;

/// How often it is looked at, whatever the operating system tells (STO-23).
pub const LOOK_EVERY: Duration = Duration::from_secs(10);

/// How long the system gets to say how things are. A volume that is going away may never answer.
const PATIENCE: Duration = Duration::from_secs(2);

/// After how long the free space is told again, however little it has changed. The next look may come
/// [`LOOK_EVERY`] later, and that is still within a minute.
const MEASURED_ANEW: Duration = Duration::from_secs(45);

/// How the storage root was when somebody looked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub record: Arc<StorageRecord>,
    pub marker: Marker,
    /// `None` if there is nothing there, or if the system does not say.
    pub volume: Option<Volume>,
    /// How many bytes can still be written there, up to a minute ago. `None` while it is not available, or
    /// if the system does not say.
    pub free: Option<u64>,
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
            free: None,
        }
    }

    pub fn availability(&self) -> Result<(), Unavailable> {
        self.record.availability(&self.marker)
    }
}

impl Inner {
    fn losses(&self) -> MutexGuard<'_, Losses> {
        self.losses.lock().unwrap_or_else(PoisonError::into_inner)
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

    /// How often it has gone, as far as anybody has seen, also before this daemon started (STO-24).
    pub fn losses(&self) -> u32 {
        self.0.losses().count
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
            // Whoever ran before this daemon did may have been running when it went. One time too
            // many does no harm, because nothing was started without it.
            self.has_gone(true).await;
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
        let free = self.free_space(&record.root, None).await;
        self.store(Found {
            free,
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
        let mut found = Found {
            record: record.clone(),
            marker,
            volume,
            free: None,
        };
        if found.availability().is_ok() {
            found.free = self.free_space(&record.root, before.free).await;
        }
        // Written down before anybody can act on it, or find it there again.
        self.has_gone(before.availability().is_ok() && found.availability().is_err())
            .await;
        self.store(found)
    }

    /// Measures how many bytes are free there. Files are written all the time, and whoever watches is not to
    /// be told at every look. So this stays what it was `before` for as long as a person would see no
    /// difference, but not for longer than a minute (TUI-20).
    async fn free_space(&self, root: &StorageRoot, before: Option<u64>) -> Option<u64> {
        let measuring = self.0.volumes.free_space(root.path());
        // Why it does not say is told by the checks (STO-34).
        let free = timeout(PATIENCE, measuring).await.ok()?.ok()?;
        let measured = self.0.measured.lock();
        let mut measured = measured.unwrap_or_else(PoisonError::into_inner);
        let is_recent = measured.is_some_and(|then| then.elapsed() < MEASURED_ANEW);
        if let Some(before) = before
            && is_recent
            && short_size(before) == short_size(free)
        {
            return Some(before);
        }
        *measured = Some(Instant::now());
        Some(free)
    }

    /// Counts one time more that it has gone, if it `has`. What could not be stored is stored at the
    /// next look.
    async fn has_gone(&self, has: bool) {
        let Losses { count, is_stored } = {
            let mut losses = self.0.losses();
            if has {
                losses.count = losses.count.wrapping_add(1);
                losses.is_stored = false;
            }
            *losses
        };
        if is_stored {
            return;
        }
        match self.0.store.save_storage_losses(count).await {
            Ok(()) => {
                let mut losses = self.0.losses();
                losses.is_stored = losses.count == count;
            }
            Err(error) => tracing::error!("Could not write down that the storage went. {error}"),
        }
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
