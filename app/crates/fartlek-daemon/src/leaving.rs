//! Deleting Fartlek's own files once the daemon is not installed any more (DMN-15).
//!
//! This is the daemon's part of `fartlek daemon uninstall`. No daemon runs then, and this holds the
//! daemon's lock instead, so it is the only one that uses the store and the storage root.
//!
//! It runs as root, and nobody may lead it anywhere. So it knows by name everything that Fartlek keeps
//! for every runner, and deletes only that. It goes from directory to directory by what it has opened,
//! and not by a path, and follows no link. And it goes only into directories that belong to root and
//! that nobody else can write to: what is in one of those, root has put there, and it stays the same
//! while this looks at it. A runner's directory and an account's home are never among them.
//!
//! It looks at everything before it deletes anything. If one thing is not known to be Fartlek's own,
//! nothing is deleted at all.

use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, File};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use fartlek_core::account::AccountName;
use fartlek_core::package::{MachineKind, RunnerVersion};
use fartlek_core::runner::{Arch, RunnerName};
use fartlek_core::storage::{Marker, StorageRecord, StorageRoot};
use fartlek_platform::{Paths, ProcessIds};
pub use fartlek_store::Recorded;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags};
use rustix::io::Errno;

use crate::Error;
use crate::files::{LOCK, Lock, WRITABLE_BY_OTHERS};
use crate::images;
use crate::logs;
use crate::packages;
use crate::storage::{UNFINISHED_MARKER, read_marker_in};

/// Why nothing is deleted while a daemon runs that is not the service's.
pub const IN_USE: &str = "a daemon that was started by hand is using it";

/// What there is of Fartlek's own files, and what keeps them from being deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Files {
    /// `None` if it is not there.
    pub state_dir: Option<PathBuf>,
    /// The names of the runners in the store.
    pub runners: Vec<String>,
    /// The names of the accounts in the store.
    pub accounts: Vec<String>,
    /// What is where only Fartlek's own files should be, and is neither known to be one of them nor of a
    /// runner or an account in the store. It may be somebody's.
    pub others: Vec<PathBuf>,
    /// Why it is not known what there is. It completes "because …".
    pub unknown: Option<String>,
    /// The storage root, if somebody chose one that is not in the state directory.
    pub chosen: Option<Chosen>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub path: PathBuf,
    /// Whether it is there. Its volume may not be.
    pub is_there: bool,
}

impl Files {
    /// Whether something of somebody's is among them, or may be. Then all of them have to stay.
    pub fn stay(&self) -> bool {
        let Self {
            runners,
            accounts,
            others,
            unknown,
            ..
        } = self;
        !(runners.is_empty() && accounts.is_empty() && others.is_empty() && unknown.is_none())
    }
}

/// Looks at what there is, and changes nothing. `recorded` is what the store has, if a daemon that runs
/// has said so. Without it the store is read.
pub async fn look(paths: &Paths, recorded: Option<Recorded>) -> Files {
    let state_dir = &paths.state_dir;
    // Not `exists`, which would follow a link.
    if let Err(error) = fs::symlink_metadata(state_dir)
        && error.kind() == io::ErrorKind::NotFound
    {
        return Files::default();
    }
    let recorded = match recorded {
        Some(recorded) => Ok(recorded),
        None => fartlek_store::recorded(state_dir).await,
    };
    let mut files = Files {
        state_dir: Some(state_dir.clone()),
        ..Files::default()
    };
    let recorded = match recorded {
        Ok(recorded) => recorded,
        // Whatever is there may be a runner's then, so nothing else is said of it.
        Err(error) => {
            let why = part(&error.to_string());
            files.unknown = Some(format!("its database cannot be read: {why}"));
            return files;
        }
    };
    files.runners = recorded.runners;
    files.accounts = recorded.accounts;
    let default = paths.default_storage_root();
    let chosen = recorded
        .storage
        .filter(|record| record.root.path() != default);
    let services = paths.services();
    let paths = paths.clone();
    let looking = tokio::task::spawn_blocking(move || {
        let looked = go_through(&paths, chosen.as_ref(), false);
        (looked, chosen)
    });
    let Ok((looked, chosen)) = looking.await else {
        files.unknown = Some("of a mistake in Fartlek".to_owned());
        return files;
    };
    match looked {
        Ok(looked) => {
            files.others = looked.others;
            // What belongs to one that is recorded goes with it, and nobody should delete it by hand.
            let root = match &chosen {
                Some(record) => Some(record.root.clone()),
                None => StorageRoot::parse(&default.to_string_lossy()).ok(),
            };
            let known = root.map(|root| theirs(&root, &services, &files.runners, &files.accounts));
            let known = known.unwrap_or_default();
            files.others.retain(|path| !known.contains(path));
            files.chosen = chosen.map(|record| Chosen {
                path: record.root.path().to_owned(),
                is_there: looked.chosen_is_there,
            });
        }
        Err(error) => files.unknown = Some(part(&error.to_string())),
    }
    files
}

/// Where the files of these runners and accounts are.
fn theirs(
    root: &StorageRoot,
    services: &Path,
    runners: &[String],
    accounts: &[String],
) -> Vec<PathBuf> {
    let runners = runners
        .iter()
        .filter_map(|name| RunnerName::parse(name).ok());
    let runners = runners.flat_map(|name| {
        let caught = logs::caught(services, &name);
        [root.runner(&name), root.log(&name), caught]
    });
    let accounts = accounts
        .iter()
        .filter_map(|name| AccountName::parse(name).ok());
    runners
        .chain(accounts.map(|name| root.home(&name)))
        .collect()
}

/// Deletes everything that Fartlek keeps for itself, unless something has to [stay](Files::stay).
/// Returns what there was. The service has to be gone, and with it the daemon.
///
/// Of a storage root that somebody chose, the directory itself stays. Whatever interrupts this, doing it
/// again finishes it. The error completes "because …".
pub async fn delete(paths: &Paths) -> Result<Files, String> {
    // The first look only makes sure that the lock is taken in a directory that is Fartlek's.
    let files = look(paths, None).await;
    if files.stay() || files.state_dir.is_none() {
        return Ok(files);
    }
    let _lock = match Lock::take(&paths.state_dir) {
        Ok(lock) => lock,
        Err(Error::AlreadyRunning { .. }) => {
            let unknown = Some(IN_USE.to_owned());
            return Ok(Files { unknown, ..files });
        }
        Err(error) => return Err(error.because().0),
    };
    let files = look(paths, None).await;
    if files.stay() {
        return Ok(files);
    }
    let recorded = fartlek_store::recorded(&paths.state_dir).await;
    let recorded = recorded.map_err(|error| part(&error.to_string()))?;
    let default = paths.default_storage_root();
    let chosen = recorded
        .storage
        .filter(|record| record.root.path() != default);
    let paths = paths.clone();
    let deleting = tokio::task::spawn_blocking(move || {
        go_through(&paths, chosen.as_ref(), true)?;
        // Only if it is empty. The directory that it is in is one that only root can change.
        fs::remove_dir(&paths.state_dir)
    });
    match deleting.await {
        Ok(Ok(())) => Ok(files),
        Ok(Err(error)) => Err(part(&error.to_string())),
        Err(_) => Err("of a mistake in Fartlek".to_owned()),
    }
}

/// An error's text as a part of a sentence.
fn part(error: &str) -> String {
    error.trim_end_matches('.').to_owned()
}

struct Looked {
    others: Vec<PathBuf>,
    chosen_is_there: bool,
}

/// Looks at the storage root that somebody chose and at the state directory, or deletes what is in
/// them. The store goes last, because it says where the other one is.
fn go_through(paths: &Paths, chosen: Option<&StorageRecord>, delete: bool) -> io::Result<Looked> {
    let mut others = vec![];
    let mut chosen_is_there = false;
    if let Some(StorageRecord { id, root, .. }) = chosen
        && let Some(dir) = open_top(root.path())?
        && read_marker_in(&dir, root) == Marker::Id(id.clone())
    {
        chosen_is_there = true;
        let mut walk = Walk {
            root,
            services: paths.services(),
            delete,
            others,
        };
        walk.enter(dir, root.path(), Place::Storage)?;
        others = walk.others;
    }
    let default = paths.default_storage_root();
    let text = default.to_string_lossy();
    let default = StorageRoot::parse(&text).map_err(|invalid| io::Error::other(invalid.why))?;
    let mut walk = Walk {
        root: &default,
        services: paths.services(),
        delete,
        others,
    };
    match open_top(&paths.state_dir)? {
        Some(dir) => _ = walk.enter(dir, &paths.state_dir, Place::State)?,
        None => walk.others.push(paths.state_dir.clone()),
    }
    Ok(Looked {
        others: walk.others,
        chosen_is_there,
    })
}

/// A directory that is Fartlek's own.
#[derive(Clone, Copy)]
enum Place {
    State,
    Storage,
    /// The one that holds the runners' directories, the homes, the logs or what services print. When there are no runners and
    /// no accounts, nothing of Fartlek's is in it.
    OfOthers,
    Cache,
    Images,
    Image,
    Packages,
    Version(RunnerVersion),
}

/// What Fartlek keeps under a name.
enum Own {
    File,
    Dir(Place),
}

struct Walk<'a> {
    /// The storage root that this goes into.
    root: &'a StorageRoot,
    services: PathBuf,
    delete: bool,
    others: Vec<PathBuf>,
}

impl Walk<'_> {
    /// Goes into a directory if only root can change what is in it. Returns whether it did.
    fn enter(&mut self, dir: File, path: &Path, place: Place) -> io::Result<bool> {
        if !is_only_ours(&dir)? {
            self.others.push(path.to_owned());
            return Ok(false);
        }
        let mut inside: Vec<_> = names(&dir)?
            .into_iter()
            .map(|name| (path.join(OsStr::from_bytes(name.to_bytes())), name))
            .collect();
        inside.sort();
        inside.sort_by_key(|(path, _)| self.goes_after(path));
        for (path, name) in inside {
            self.see(&dir, &name, path, place)?;
        }
        Ok(true)
    }

    fn see(&mut self, dir: &File, name: &CStr, path: PathBuf, place: Place) -> io::Result<()> {
        match self.own(&path, place) {
            Some(Own::File) if is_our_file(dir, name)? => {
                if self.delete {
                    rustix::fs::unlinkat(dir, name, AtFlags::empty())?;
                }
            }
            Some(Own::Dir(inner)) => match open_dir(dir, name)? {
                Some(inside) => {
                    if self.enter(inside, &path, inner)? && self.delete {
                        // It fails if something is in it.
                        rustix::fs::unlinkat(dir, name, AtFlags::REMOVEDIR)?;
                    }
                }
                None => self.others.push(path),
            },
            _ => self.others.push(path),
        }
        Ok(())
    }

    /// What Fartlek keeps here under this name, if it keeps anything.
    fn own(&self, path: &Path, place: Place) -> Option<Own> {
        let name = path.file_name()?.to_str()?;
        let root = self.root;
        match place {
            Place::State if path == root.path() => Some(Own::Dir(Place::Storage)),
            Place::State if path == self.services => Some(Own::Dir(Place::OfOthers)),
            Place::State => (name == LOCK || fartlek_store::is_own_file(name)).then_some(Own::File),
            Place::Storage => {
                if path == root.marker() || name.starts_with(UNFINISHED_MARKER) {
                    Some(Own::File)
                } else if path == root.cache() {
                    Some(Own::Dir(Place::Cache))
                } else {
                    [root.runners(), root.homes(), root.logs()]
                        .contains(&path.to_owned())
                        .then_some(Own::Dir(Place::OfOthers))
                }
            }
            Place::OfOthers => None,
            Place::Cache if Arch::ALL.iter().any(|arch| path == root.images(*arch)) => {
                Some(Own::Dir(Place::Images))
            }
            Place::Cache => (path == root.packages()).then_some(Own::Dir(Place::Packages)),
            // It may be a file or a directory. The latter goes when a daemon looks next.
            Place::Images if name == images::CURRENT || name.starts_with(images::UNPACKING) => {
                Some(Own::File)
            }
            Place::Images => images::version(name).map(|_| Own::Dir(Place::Image)),
            Place::Image => images::FILES.contains(&name).then_some(Own::File),
            Place::Packages if name.starts_with(packages::UNFINISHED) => Some(Own::File),
            Place::Packages => {
                RunnerVersion::parse(name).map(|version| Own::Dir(Place::Version(version)))
            }
            Place::Version(version) => {
                let is_package = |kind| version.package(kind) == name;
                MachineKind::ALL
                    .into_iter()
                    .any(is_package)
                    .then_some(Own::File)
            }
        }
    }

    /// What says where everything is goes last, so that whoever does this again after it was interrupted
    /// still knows that.
    fn goes_after(&self, path: &Path) -> u8 {
        let name = path.file_name().unwrap_or_default();
        if name == LOCK {
            3
        } else if name == fartlek_store::DATABASE {
            2
        } else if path == self.root.marker() {
            1
        } else {
            0
        }
    }
}

const INTO: OFlags = OFlags::DIRECTORY
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Opens a directory by its path. `None` if there is none, or a link.
fn open_top(path: &Path) -> io::Result<Option<File>> {
    opened(rustix::fs::open(path, INTO, Mode::empty()))
}

fn open_dir(dir: &File, name: &CStr) -> io::Result<Option<File>> {
    opened(rustix::fs::openat(dir, name, INTO, Mode::empty()))
}

fn opened(opened: rustix::io::Result<OwnedFd>) -> io::Result<Option<File>> {
    match opened {
        Ok(dir) => Ok(Some(dir.into())),
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn names(dir: &File) -> io::Result<Vec<CString>> {
    let mut names = vec![];
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name != c"." && name != c".." {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

fn is_our_file(dir: &File, name: &CStr) -> io::Result<bool> {
    let found = rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
    let is_file = FileType::from_raw_mode(found.st_mode) == FileType::RegularFile;
    Ok(is_file && found.st_uid == ProcessIds::current().uid)
}

/// Whether nobody else can put anything into this directory. In simulation the daemon's user stands for
/// root.
fn is_only_ours(dir: &File) -> io::Result<bool> {
    let found = dir.metadata()?;
    Ok(found.uid() == ProcessIds::current().uid && found.mode() & WRITABLE_BY_OTHERS == 0)
}

#[cfg(test)]
mod tests;
