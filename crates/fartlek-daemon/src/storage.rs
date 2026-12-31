//! The storage root of this machine (STO-1 to STO-4, STO-11). This is the only place that makes one,
//! or one of the directories directly inside it. `fartlek_core::storage` says what they are called.
//!
//! The storage root that is there from the start is inside the state directory, and is made once,
//! together with that. No other is ever made here, and neither is any directory above one (STO-21).
//! What is directly inside is made only in a directory whose marker says that it is the storage root,
//! so that nothing is put where a volume is not mounted.

mod checks;
mod choosing;
mod homes;
mod looking;
mod service;

pub use checks::Checks;
pub use looking::Found;
#[cfg(test)]
pub use looking::LOOK_EVERY;
pub use service::{Service, to_api};

use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use fartlek_core::operation::{Failure, Reason};
use fartlek_core::storage::{Marker, StorageId, StorageRecord, StorageRoot, privacy};
use fartlek_platform::Volumes;
use fartlek_store::Store;
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use tokio::sync::{OwnedRwLockReadGuard, RwLock};
use tokio::time::Instant;

use crate::Error;
use crate::files::own_directory;
use crate::hub::Hub;
use looking::Reading;

/// Everyone may look at the storage root, at the names of the runners and at the packages, and only
/// the daemon may change them.
pub const DIR_MODE: u32 = 0o755;

/// Accounts may pass through to what is theirs, and not see what there is of others.
const PASSAGE_MODE: u32 = 0o711;

const MARKER_MODE: u32 = 0o644;

/// What the name of a marker begins with until it is whole.
pub const UNFINISHED_MARKER: &str = ".fartlek-";

/// More than any marker has.
const LONGEST_MARKER: u64 = 4096;

/// Where runner data goes. Clones are the same one.
#[derive(Clone)]
pub struct Storage(Arc<Inner>);

struct Inner {
    /// As it was when somebody looked last.
    now: Mutex<Arc<Found>>,
    /// Held by whoever looks, so that nobody takes in what is older than what another has seen.
    looking: tokio::sync::Mutex<Option<Reading>>,
    /// When the free space was last measured that is in `now`.
    measured: Mutex<Option<Instant>>,
    volumes: Arc<dyn Volumes>,
    store: Store,
    losses: Mutex<Losses>,
    /// Whom to tell when it is not what it was.
    hub: OnceLock<Hub>,
    /// Held to be read by whatever begins to put something into the storage root, until there is a
    /// record that says so, and to be written by whoever chooses another one (STO-14).
    using: Arc<RwLock<()>>,
}

/// How often the storage root has gone. A process that ran at such a moment has lost what it had open,
/// also once the storage root is back (STO-24).
#[derive(Clone, Copy, Debug)]
struct Losses {
    count: u32,
    /// Whether the store has that too, for the next daemon.
    is_stored: bool,
}

impl Storage {
    /// Finds the storage root that is recorded, and whether it is there. It need not be: a volume can
    /// be mounted later (STO-25). Only a machine that never had one gets the default one now. The
    /// state directory that this is in is there already, and is root's.
    pub async fn open(
        store: &Store,
        volumes: &Arc<dyn Volumes>,
        default: &Path,
    ) -> Result<Self, Error> {
        let known = store.storage().await?;
        let record = match known {
            Some(record) => record,
            None => {
                let record = make_default(&**volumes, default).await?;
                store.add_storage(&record).await?
            }
        };
        let this = Self(Arc::new(Inner {
            now: Mutex::new(Arc::new(Found::nothing(record))),
            looking: tokio::sync::Mutex::default(),
            measured: Mutex::default(),
            volumes: volumes.clone(),
            store: store.clone(),
            losses: Mutex::new(Losses {
                count: store.storage_losses().await?,
                is_stored: true,
            }),
            hub: OnceLock::new(),
            using: Arc::default(),
        }));
        this.look_first().await;
        Ok(this)
    }

    /// What is recorded of it.
    pub fn record(&self) -> Arc<StorageRecord> {
        self.last_seen().record.clone()
    }

    /// Keeps the storage root the one it is for as long as what this returns exists. Once a runner or a
    /// managed account is recorded, it stays that anyway.
    pub async fn stays(&self) -> OwnedRwLockReadGuard<()> {
        self.0.using.clone().read_owned().await
    }

    /// Where it is, and everything in it. It may not be there at the moment.
    pub fn root(&self) -> StorageRoot {
        self.record().root.clone()
    }

    /// Makes sure that the directories directly inside the storage root are there and are root's own
    /// (STO-2). To be called before anything is put into one. If this is not the storage root, because
    /// its volume is not mounted for example, nothing is made and this fails.
    pub fn prepare(&self) -> Result<StorageRoot, Error> {
        let record = self.record();
        let root = &record.root;
        record.availability(&read_marker(root))?;
        make_inside(root)?;
        Ok(root.clone())
    }
}

/// What an operation fails with when the storage root cannot be [prepared](Storage::prepare). `again`
/// says how to go on, in whole sentences.
pub fn not_prepared(error: Error, again: &str) -> Failure {
    match error {
        Error::StorageUnavailable(unavailable) => unavailable.failure(again),
        error => {
            tracing::error!("{error}");
            let (why, next) = error.because();
            Failure {
                reason: Reason::StepFailed,
                why,
                next: format!("{next} {again}"),
            }
        }
    }
}

/// Makes the storage root that a machine has until somebody chooses another (STO-1).
async fn make_default(volumes: &dyn Volumes, path: &Path) -> Result<StorageRecord, Error> {
    let failed = |why: &str| Error::failed(format!("make the storage root {path:?}"), why);
    let text = path.to_str().ok_or_else(|| failed("it is not text"))?;
    let root = StorageRoot::parse(text).map_err(|invalid| failed(&invalid.why))?;
    own_directory(root.path(), DIR_MODE)?;
    let id = match read_marker(&root) {
        // A daemon that made it was stopped before it could write that down.
        Marker::Id(id) => id,
        Marker::Absent => {
            let id = new_id()?;
            write_marker(&root, &id)
                .map_err(|error| Error::failed(format!("mark {path:?}"), error))?;
            id
        }
        Marker::RefusedByPrivacy => return Err(failed(privacy::REFUSED)),
        Marker::Wrong(why) => return Err(failed(&why)),
    };
    make_inside(&root)?;
    let volume = volumes.holding(root.path()).await?;
    let volume = volume.ok_or_else(|| failed("it is gone again"))?.id;
    Ok(StorageRecord { id, root, volume })
}

fn new_id() -> Result<StorageId, Error> {
    let random = getrandom::u64();
    let random = random.map_err(|error| Error::failed("choose a random number", error))?;
    Ok(StorageId::new(random))
}

fn make_inside(root: &StorageRoot) -> Result<(), Error> {
    for (dir, mode) in inside(root) {
        own_directory(&dir, mode)?;
    }
    Ok(())
}

/// The directories that belong to root, each after the one that it is in.
fn inside(root: &StorageRoot) -> [(PathBuf, u32); 5] {
    [
        // GitHub's runner refuses to start unless it can list every directory above its own.
        (root.runners(), DIR_MODE),
        (root.homes(), PASSAGE_MODE),
        (root.logs(), PASSAGE_MODE),
        (root.cache(), DIR_MODE),
        (root.packages(), DIR_MODE),
    ]
}

/// In one piece, so that a marker is never half there.
fn write_marker(root: &StorageRoot, id: &StorageId) -> io::Result<()> {
    let mut file = tempfile::Builder::new()
        .prefix(UNFINISHED_MARKER)
        .tempfile_in(root.path())?;
    file.write_all(id.marker().as_bytes())?;
    let mode = Permissions::from_mode(MARKER_MODE);
    file.as_file().set_permissions(mode)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(root.marker())?;
    // So that the name lasts too.
    fs::File::open(root.path())?.sync_all()
}

/// Without waiting for the other side of a pipe, if that is what is in the marker's place, and without
/// following a link there.
const MARKER_FLAGS: OFlags = OFlags::NOFOLLOW.union(OFlags::NONBLOCK);

pub fn read_marker(root: &StorageRoot) -> Marker {
    let path = root.marker();
    read_marker_from(&path, || {
        let mut options = OpenOptions::new();
        let options = options.read(true);
        let options = options.custom_flags(MARKER_FLAGS.bits().cast_signed());
        options.open(&path)
    })
}

/// The same of a directory that was opened, whatever is at its path by now.
pub fn read_marker_in(dir: &fs::File, root: &StorageRoot) -> Marker {
    let path = root.marker();
    read_marker_from(&path, || {
        let name = path.file_name().unwrap_or_default();
        let flags = MARKER_FLAGS | OFlags::RDONLY | OFlags::CLOEXEC;
        let file = rustix::fs::openat(dir, name, flags, Mode::empty())?;
        Ok(file.into())
    })
}

fn read_marker_from(path: &Path, open: impl FnOnce() -> io::Result<fs::File>) -> Marker {
    let read = || {
        let file = open()?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::other("it is not a file"));
        }
        let mut text = String::new();
        file.take(LONGEST_MARKER).read_to_string(&mut text)?;
        Ok(text)
    };
    match read() {
        Ok(text) => match StorageId::from_marker(&text) {
            Some(id) => Marker::Id(id),
            None => Marker::Wrong(format!("{path:?} does not say which storage root this is")),
        },
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Marker::Absent
        }
        Err(error) if is_refused_by_privacy(&error) => Marker::RefusedByPrivacy,
        Err(error) => Marker::Wrong(format!("{path:?} cannot be read: {error}")),
    }
}

/// Whether reading failed because of the system's privacy protection. That answers `EPERM`, and rights
/// that are missing are `EACCES` (spike S-2).
fn is_refused_by_privacy(error: &io::Error) -> bool {
    error.raw_os_error() == Some(Errno::PERM.raw_os_error())
}

#[cfg(test)]
mod tests;
