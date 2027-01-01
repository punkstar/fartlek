//! Getting GitHub's runner: finding the newest version, downloading it, and keeping it for the
//! next runner (RUN-10 to RUN-13). It reads only what GitHub shows to anyone (RUN-15).
//!
//! Nothing is unpacked here. That is for a process that runs as the runner's account (RUN-14).
//!
//! ```text
//! <storage root>/cache/runner/
//!   .download-…                                      not finished, or not checked yet
//!   2.339.0/actions-runner-osx-arm64-2.339.0.tar.gz  checked
//! ```

use std::collections::HashMap;
use std::fmt;
use std::fs::{self, Permissions};
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Once, PoisonError, Weak};
use std::time::Duration;

use aws_lc_rs::digest::{Context, SHA256};
use fartlek_core::operation::{Failure, Reason};
use fartlek_core::package::{
    MachineKind, NoChecksum, RunnerVersion, Sha256, outdated, published_checksum,
};
use fartlek_core::storage::Unavailable;
use fartlek_github::{DownloadError, Limits, Release, Releases};
use tokio::fs::File;
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::Instant;

use crate::files::own_directory;
use crate::storage::{DIR_MODE, Storage};

/// How long the newest version is believed to be the newest (RUN-10).
const LOOK_UP_EVERY: Duration = Duration::from_secs(60 * 60);

/// The largest package that is downloaded, whatever GitHub says. Real ones are a few hundred
/// megabytes at most.
const LARGEST: u64 = 1024 * 1024 * 1024;
const SILENCE: Duration = Duration::from_secs(30);
const LONGEST_DOWNLOAD: Duration = Duration::from_secs(30 * 60);

const PACKAGE_MODE: u32 = 0o644;

pub(crate) const UNFINISHED: &str = ".download-";

/// The packages on this machine, and where more come from. Clones are the same ones.
#[derive(Clone)]
pub struct Packages(Arc<Inner>);

struct Inner {
    releases: Releases,
    machine: MachineKind,
    storage: Storage,
    known: AsyncMutex<Known>,
    in_use: Mutex<InUse>,
    /// Done once nothing of an earlier daemon is left.
    tidied: Once,
}

/// What GitHub said. Its answers are kept as they were, so that a release that cannot be used
/// is not asked for over and over either.
#[derive(Default)]
struct Known {
    newest: Option<(Instant, Release)>,
    others: HashMap<RunnerVersion, Release>,
}

/// The versions that somebody is getting or using. Whoever gets a version locks its `Turn`, so
/// that the others wait and then find it.
type InUse = HashMap<RunnerVersion, Weak<Turn>>;
type Turn = AsyncMutex<()>;

/// A package that was checked just now. It is not deleted for as long as this exists.
#[derive(Debug)]
pub struct Package {
    path: PathBuf,
    using: Using,
}

impl Package {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn version(&self) -> RunnerVersion {
        self.using.version
    }
}

/// Keeps a version from being deleted.
struct Using {
    version: RunnerVersion,
    /// `Some` until this is dropped.
    turn: Option<Arc<Turn>>,
    packages: Packages,
}

impl Drop for Using {
    fn drop(&mut self) {
        self.turn = None;
        self.packages.delete_outdated();
    }
}

impl fmt::Debug for Using {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.version, f)
    }
}

impl Packages {
    /// Creates nothing. If the storage root is there, this deletes what an earlier daemon did not
    /// finish. The caller holds the daemon's lock.
    pub fn new(releases: Releases, machine: MachineKind, storage: Storage) -> Self {
        let this = Self(Arc::new(Inner {
            releases,
            machine,
            storage,
            known: AsyncMutex::default(),
            in_use: Mutex::default(),
            tidied: Once::new(),
        }));
        if this.0.storage.is_there_now() {
            this.delete_unfinished();
            this.delete_outdated();
        }
        this
    }

    /// Deletes what an earlier daemon did not finish. It is done once, before this one downloads
    /// anything.
    fn delete_unfinished(&self) {
        self.0.tidied.call_once(|| {
            for path in entries(&self.cache()) {
                if file_name(&path).starts_with(UNFINISHED) {
                    log_failure(&path, fs::remove_file(&path));
                }
            }
        });
    }

    /// Gives this version, or the newest, downloading it if it is not here yet.
    ///
    /// Dropping the future at any point is safe. Whoever waits for the same version then
    /// downloads it instead.
    pub async fn get(&self, version: Option<RunnerVersion>) -> Result<Package, Error> {
        self.0.storage.check().await.map_err(Error::Storage)?;
        let (version, release) = self.release(version).await?;
        // In this order, so that however this ends, `using` is dropped last. It then finds out
        // whether anybody else still needs the version.
        let (using, turn) = self.start_using(version);
        let _turn = turn.lock().await;

        let name = version.package(self.0.machine);
        let path = self.cache().join(version.to_string()).join(&name);
        let mut files = release.files.iter();
        let file = files.find(|file| file.name == name);
        let file = file.ok_or(Error::NoPackage(name.clone()))?;
        let notes = release.notes.as_deref().unwrap_or_default();
        let published = match published_checksum(notes, file.digest.as_deref(), self.0.machine) {
            Ok(checksum) => checksum,
            Err(why) => {
                delete(&path);
                return Err(Error::NoChecksum { name, why });
            }
        };

        if path.try_exists().map_err(failed("look for", &path))? {
            let found = checksum_of(&path).await?;
            if found != published {
                delete(&path);
                return Err(mismatch(name, published, found));
            }
        } else {
            self.download(version, &name, file.size, published, &path)
                .await?;
            self.delete_outdated();
        }
        Ok(Package { path, using })
    }

    /// What GitHub says about a version, or about the newest.
    async fn release(
        &self,
        version: Option<RunnerVersion>,
    ) -> Result<(RunnerVersion, Release), Error> {
        // Held while GitHub is asked, so that two at once ask once.
        let mut known = self.0.known.lock().await;
        let Known { newest, others } = &mut *known;
        let nonsense = fartlek_github::Error::Nonsense("names a version that cannot be one");
        let Some(version) = version else {
            let release = match newest {
                Some((asked, release)) if asked.elapsed() < LOOK_UP_EVERY => release.clone(),
                _ => {
                    let release = self.0.releases.newest().await?;
                    newest.insert((Instant::now(), release)).1.clone()
                }
            };
            let version = RunnerVersion::from_tag(&release.tag);
            return Ok((version.ok_or(nonsense)?, release));
        };
        let tag = version.tag();
        if let Some((_, release)) = newest.as_ref().filter(|(_, newest)| newest.tag == tag) {
            return Ok((version, release.clone()));
        }
        if let Some(release) = others.get(&version) {
            return Ok((version, release.clone()));
        }
        let release = self.0.releases.of(version).await?;
        let release = release.ok_or(Error::NoSuchVersion(version))?;
        if release.tag != tag {
            return Err(nonsense.into());
        }
        others.insert(version, release.clone());
        Ok((version, release))
    }

    async fn download(
        &self,
        version: RunnerVersion,
        name: &str,
        size: u64,
        published: Sha256,
        to: &Path,
    ) -> Result<(), Error> {
        if size > LARGEST {
            return Err(Error::TooLarge {
                name: name.to_owned(),
                size,
            });
        }
        let root = self.0.storage.prepare().map_err(|error| match error {
            crate::Error::StorageUnavailable(unavailable) => Error::Storage(unavailable),
            error => Error::Directory(error),
        })?;
        self.delete_unfinished();
        let cache = root.packages();
        let failed_here = || failed("write to", &cache);
        // Deleted when it is dropped, however this ends. Until it was checked, only root can
        // read it.
        let unfinished = tempfile::Builder::new()
            .prefix(UNFINISHED)
            .tempfile_in(&cache)
            .map_err(failed_here())?;
        let mut file = File::from_std(unfinished.reopen().map_err(failed_here())?);
        let limits = Limits {
            size,
            silence: SILENCE,
            time: LONGEST_DOWNLOAD,
        };
        tracing::info!(package = name, bytes = size, "Downloading GitHub's runner.");
        let releases = &self.0.releases;
        let downloaded = releases.download(version, name, &limits, &mut file).await;
        downloaded.map_err(|error| match error {
            DownloadError::GitHub(error) => Error::GitHub(error),
            DownloadError::Save(error) => failed_here()(error),
        })?;
        file.sync_all().await.map_err(failed_here())?;

        // Of the file, and not of what arrived.
        let found = checksum_of(unfinished.path()).await?;
        if found != published {
            let path = unfinished.path().to_owned();
            log_failure(&path, unfinished.close());
            return Err(mismatch(name.to_owned(), published, found));
        }
        let mode = Permissions::from_mode(PACKAGE_MODE);
        let made_readable = unfinished.as_file().set_permissions(mode);
        made_readable.map_err(failed_here())?;
        if let Some(dir) = to.parent() {
            own_directory(dir, DIR_MODE).map_err(Error::Directory)?;
        }
        let kept = unfinished.persist(to).map_err(|error| error.error);
        kept.map_err(failed("create", to))?;
        tracing::info!(package = name, "Downloaded GitHub's runner and checked it.");
        Ok(())
    }

    fn cache(&self) -> PathBuf {
        self.0.storage.root().packages()
    }

    fn start_using(&self, version: RunnerVersion) -> (Using, Arc<Turn>) {
        let mut in_use = self.in_use();
        let turn = in_use.get(&version).and_then(Weak::upgrade);
        let turn = turn.unwrap_or_default();
        in_use.insert(version, Arc::downgrade(&turn));
        let using = Using {
            version,
            turn: Some(turn.clone()),
            packages: self.clone(),
        };
        (using, turn)
    }

    /// Deletes all but the two newest versions (RUN-13). One that is in use is deleted when it
    /// no longer is.
    fn delete_outdated(&self) {
        // What is at its path otherwise is not for this to change (STO-22).
        if !self.0.storage.is_there_now() {
            return;
        }
        // Held to the end, so that nobody starts to use what is being deleted.
        let mut in_use = self.in_use();
        in_use.retain(|_, turn| turn.strong_count() > 0);
        let mut here = Vec::new();
        for path in entries(&self.cache()) {
            // Anything with another name is not ours to delete.
            let Some(version) = RunnerVersion::parse(&file_name(&path)) else {
                continue;
            };
            if path.join(version.package(self.0.machine)).exists() {
                here.push(version);
            } else if !in_use.contains_key(&version) {
                log_failure(&path, fs::remove_dir_all(&path));
            }
        }
        for version in outdated(here) {
            if !in_use.contains_key(&version) {
                let path = self.cache().join(version.to_string());
                tracing::info!(%version, "Deleting a version of GitHub's runner that is outdated.");
                log_failure(&path, fs::remove_dir_all(&path));
            }
        }
    }

    fn in_use(&self) -> MutexGuard<'_, InUse> {
        self.0.in_use.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What is in a directory. Nothing if it is not there.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let read = fs::read_dir(dir).and_then(|entries| {
        entries
            .map(|entry| Ok(entry?.path()))
            .collect::<io::Result<_>>()
    });
    read.unwrap_or_else(|error| {
        if error.kind() != io::ErrorKind::NotFound {
            tracing::error!("Could not look in {dir:?}: {error}.");
        }
        Vec::new()
    })
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default();
    name.to_string_lossy().into_owned()
}

/// Deletes a package that may not be used, if it is there.
fn delete(package: &Path) {
    match fs::remove_file(package) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        result => log_failure(package, result),
    }
}

fn log_failure(path: &Path, deleted: io::Result<()>) {
    if let Err(error) = deleted {
        tracing::error!("Could not delete {path:?}: {error}.");
    }
}

pub(crate) async fn checksum_of(path: &Path) -> Result<Sha256, Error> {
    let file = path.to_owned();
    let reading = tokio::task::spawn_blocking(move || {
        let mut file = fs::File::open(file)?;
        let mut context = Context::new(&SHA256);
        let mut buffer = vec![0; 1024 * 1024];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(length) => context.update(&buffer[..length]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        let mut bytes = [0; 32];
        bytes.copy_from_slice(context.finish().as_ref());
        Ok(Sha256(bytes))
    });
    let read = reading.await.unwrap_or_else(|error| Err(error.into()));
    read.map_err(failed("read", path))
}

fn mismatch(name: String, published: Sha256, found: Sha256) -> Error {
    tracing::error!(package = name, %published, %found, "Deleted a package that is not the one GitHub published.");
    Error::Mismatch {
        name,
        published,
        found,
    }
}

fn failed(what: &'static str, path: &Path) -> impl FnOnce(io::Error) -> Error {
    let path = path.to_owned();
    move |error| Error::Disk { what, path, error }
}

/// Why there is no package to use. `Display` completes "because …".
#[derive(Debug)]
pub enum Error {
    GitHub(fartlek_github::Error),
    NoSuchVersion(RunnerVersion),
    /// The release has no package for this machine.
    NoPackage(String),
    NoChecksum {
        name: String,
        why: NoChecksum,
    },
    /// The package is not the one GitHub published. It has been deleted.
    Mismatch {
        name: String,
        published: Sha256,
        found: Sha256,
    },
    TooLarge {
        name: String,
        size: u64,
    },
    /// The storage root that the cache is in is not there now.
    Storage(Unavailable),
    /// A directory of the cache cannot be used.
    Directory(crate::Error),
    Disk {
        /// Completes "the daemon could not …".
        what: &'static str,
        path: PathBuf,
        error: io::Error,
    },
}

impl From<fartlek_github::Error> for Error {
    fn from(error: fartlek_github::Error) -> Self {
        Self::GitHub(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GitHub(error) => error.fmt(f),
            Self::NoSuchVersion(version) => {
                write!(f, "GitHub has no version {version} of its runner")
            }
            Self::NoPackage(name) => write!(f, "GitHub's release does not have {name}"),
            Self::NoChecksum { name, why } => write!(f, "{name} cannot be checked: {why}"),
            Self::Mismatch {
                name,
                published,
                found,
            } => write!(
                f,
                "{name} is not the file that GitHub published, so it was deleted. Its SHA-256 is \
                 {found}, and it should be {published}"
            ),
            Self::TooLarge { name, size } => write!(
                f,
                "GitHub says that {name} has {size} bytes, and Fartlek downloads at most {LARGEST}"
            ),
            Self::Directory(crate::Error::Failed { what, why, .. }) => {
                write!(f, "the daemon could not {what}: {why}")
            }
            Self::Storage(unavailable) => f.write_str(&unavailable.why),
            Self::Directory(error) => error.fmt(f),
            Self::Disk { what, path, error } => {
                write!(f, "the daemon could not {what} {path:?}: {error}")
            }
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// What the person can do about it, in whole sentences.
    pub fn next_step(&self) -> String {
        const OTHER_VERSION: &str = "Choose another version, or look at \
             https://github.com/actions/runner/releases to see whether GitHub has corrected it.";
        match self {
            Self::GitHub(
                error @ (fartlek_github::Error::RateLimited { .. }
                | fartlek_github::Error::Broken { .. }
                | fartlek_github::Error::TookTooLong
                | fartlek_github::Error::Failed(_)),
            ) => error.next_step(),
            // The usual advice for the rest is about a token, and none was sent.
            Self::GitHub(_) => "Try again in a moment.".into(),
            Self::NoSuchVersion(_) => {
                "Choose one from https://github.com/actions/runner/releases.".into()
            }
            Self::NoPackage(_) | Self::NoChecksum { .. } | Self::TooLarge { .. } => {
                OTHER_VERSION.into()
            }
            Self::Mismatch { .. } => "Trying again downloads it afresh. If it \
                 happens again, something between this machine and GitHub is changing the file, \
                 or GitHub published it wrongly. Do not install it by hand."
                .into(),
            Self::Directory(crate::Error::Failed { next, .. }) => next.clone(),
            Self::Storage(unavailable) => unavailable.next.clone(),
            Self::Directory(_) => "Try again.".into(),
            Self::Disk { .. } => "Check that the disk works and has space, then try again.".into(),
        }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self {
            reason: match error {
                Error::Storage(_) => Reason::StorageUnavailable,
                _ => Reason::StepFailed,
            },
            why: error.to_string(),
            next: error.next_step(),
        }
    }
}
