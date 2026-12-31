//! Making another directory the storage root (STO-10 to STO-14).
//!
//! A person makes the directory, and it can be theirs until this takes it over. So it is looked at,
//! made root's own, and looked at once more, because its owner could have put something into it
//! meanwhile. The marker comes before anything else. Whatever interrupts this after that leaves a
//! directory that can be chosen again.

use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, fchown};
use std::path::Path;
use std::sync::Arc;

use fartlek_core::Invalid;
use fartlek_core::package::MachineKind;
use fartlek_core::storage::{
    Marker, Rights, StorageId, StorageRecord, StorageRoot, Trusted, Unsuitable, Volume, privacy,
};
use fartlek_platform::{Platform, ProcessIds};
use fartlek_store::{StorageChanged, Store};
use rustix::fs::OFlags;

use super::{
    DIR_MODE, Storage, is_refused_by_privacy, make_inside, new_id, read_marker, write_marker,
};
use crate::Error;
use crate::problem::Problem;

/// Who may be able to replace the storage root, and what the advice is for.
#[derive(Clone)]
struct Keepers {
    trusted: Trusted,
    machine: MachineKind,
}

/// What comes of choosing a storage root.
#[derive(Debug)]
pub struct Choice {
    pub root: StorageRoot,
    /// `None` if it would get a new one.
    pub id: Option<StorageId>,
    pub volume: Volume,
    /// The one there was, if this is another.
    pub previous: Option<Arc<StorageRecord>>,
}

impl Storage {
    /// Makes this directory the storage root, unless `dry_run` only asks what would come of that. It
    /// has to run to its end.
    pub async fn choose(
        &self,
        store: &Store,
        platform: &Platform,
        path: &str,
        dry_run: bool,
    ) -> Result<Choice, Problem> {
        let root = StorageRoot::parse(path)?;
        // Nothing may begin to use the old one from here on.
        let _changing = match dry_run {
            true => None,
            false => Some(self.0.using.clone().write_owned().await),
        };
        // First, because a pretend machine refuses what is not its own here.
        let volume = volume_of(platform, &root).await?;
        let machine = platform.hardware.kind()?;
        volume.check(machine).map_err(Problem::UnsuitableVolume)?;
        let keepers = keepers(platform, machine).await?;
        let looking = keepers.clone();
        let there = blocking(&root, move |root| look_at(root, &looking)).await??;
        let now = self.record();
        let id = there.clone();
        let choice = |id, previous| Choice {
            root: root.clone(),
            id,
            volume: volume.clone(),
            previous,
        };
        if root == now.root && there.as_ref() == Some(&now.id) {
            return Ok(choice(id, None));
        }
        may_change(store.change_storage(None).await?)?;
        if dry_run {
            return Ok(choice(id, Some(now)));
        }
        let id = blocking(&root, move |root| take(root, &keepers)).await??;
        let record = StorageRecord {
            id: id.clone(),
            root: root.clone(),
            volume: volume.id.clone(),
        };
        may_change(store.change_storage(Some(&record)).await?)?;
        self.set(record, volume.clone()).await;
        Ok(choice(Some(id), Some(now)))
    }
}

/// Root and the administrators, and the daemon itself, which is not root on a pretend machine.
async fn keepers(platform: &Platform, machine: MachineKind) -> Result<Keepers, Problem> {
    let me = ProcessIds::current();
    let administrators = platform.accounts.administrators().await?;
    let control = platform.accounts.control_group().await?;
    let mut trusted = Trusted {
        users: vec![0, me.uid],
        groups: vec![0, me.gid],
    };
    trusted
        .users
        .extend(administrators.iter().map(|user| user.uid));
    trusted
        .groups
        .extend(control.makes_administrators.then_some(control.gid));
    Ok(Keepers { trusted, machine })
}

fn may_change(changed: StorageChanged) -> Result<(), Problem> {
    match changed {
        StorageChanged::Changed => Ok(()),
        StorageChanged::InUse { runners, accounts } => {
            Err(Problem::StorageInUse { runners, accounts })
        }
    }
}

async fn volume_of(platform: &Platform, root: &StorageRoot) -> Result<Volume, Problem> {
    let path = root.path();
    match platform.volumes.holding(path).await {
        Ok(Some(volume)) => Ok(volume),
        Ok(None) => Err(unusable(
            format!("there is nothing at {path:?}"),
            "Fartlek does not make it, so that nothing is put where a volume is not mounted. Mount \
             the volume if it is to be on one, make the directory with `mkdir`, then run the command \
             again.",
        )),
        Err(fartlek_platform::Error::Failed { why, .. }) => Err(unusable(
            format!("the operating system did not say which volume {path:?} is on: {why}"),
            "Choose another directory.",
        )),
        Err(error) => Err(error.into()),
    }
}

/// Looks at or changes a directory that may be on a slow volume.
async fn blocking<T: Send + 'static>(
    root: &StorageRoot,
    work: impl FnOnce(&StorageRoot) -> T + Send + 'static,
) -> Result<T, Problem> {
    let root = root.clone();
    let working = tokio::task::spawn_blocking(move || work(&root));
    working.await.map_err(|_| Problem::Mistake)
}

fn unusable(why: String, next: &str) -> Problem {
    Problem::Invalid(Invalid {
        field: "path",
        why,
        next: next.to_owned(),
    })
}

/// Choosing it names the permission too, because without that nobody gets as far as the checks (STO-33).
fn refused_by_privacy(root: &StorageRoot) -> Problem {
    let why = format!("{:?} cannot be used yet: {}", root.path(), privacy::REFUSED);
    let next = format!("{} Then run the command again.", privacy::allow());
    unusable(why, &next)
}

/// Without a marker, listing the directory is the first that the privacy protection refuses.
fn not_listed(root: &StorageRoot) -> impl FnOnce(io::Error) -> Problem {
    move |error| match is_refused_by_privacy(&error) {
        true => refused_by_privacy(root),
        false => failed("look into", root)(error),
    }
}

fn failed(what: &str, root: &StorageRoot) -> impl FnOnce(io::Error) -> Problem {
    let what = format!("{what} {:?}", root.path());
    move |error| {
        Problem::Files(Error::Failed {
            what,
            why: error.to_string(),
            next: "Put that right, then run the command again.".to_owned(),
        })
    }
}

/// Makes sure that a directory can be the storage root (STO-10). Returns its id if it is one of
/// Fartlek's already, and `None` if it is empty. It changes nothing.
fn look_at(root: &StorageRoot, keepers: &Keepers) -> Result<Option<StorageId>, Problem> {
    let path = root.path();
    let found = fs::symlink_metadata(path).map_err(failed("look at", root))?;
    if found.is_symlink() {
        let why = format!("{path:?} is a link, which could lead somewhere else tomorrow");
        return Err(unusable(why, "Name the directory that it leads to."));
    }
    if !found.is_dir() {
        let why = format!("{path:?} is not a directory");
        return Err(unusable(why, "Choose a directory."));
    }
    require_kept(root, keepers)?;
    match read_marker(root) {
        Marker::Id(id) => return Ok(Some(id)),
        Marker::Wrong(why) => {
            return Err(unusable(why, "Choose another directory."));
        }
        Marker::RefusedByPrivacy => return Err(refused_by_privacy(root)),
        Marker::Absent => {}
    }
    let entries = fs::read_dir(path).map_err(not_listed(root))?;
    let names = entries.map(|entry| Ok(entry?.file_name()));
    let names = names.collect::<io::Result<Vec<_>>>();
    // Systems list a directory in an order of their own, and the same one is named every time.
    let Some(first) = names.map_err(not_listed(root))?.into_iter().min() else {
        return Ok(None);
    };
    Err(unusable(
        format!("{path:?} is not empty, and is no storage root of Fartlek's: it holds {first:?}"),
        "Choose an empty directory. If you meant to use the whole volume, make a directory on it.",
    ))
}

/// Refuses a directory that somebody who is no administrator could put something else in the place of. A
/// job is such a user, and root would follow the path. That holds for the way that the path says, and for
/// where it leads.
fn require_kept(root: &StorageRoot, keepers: &Keepers) -> Result<(), Problem> {
    let real = fs::canonicalize(root.path()).map_err(failed("look at", root))?;
    let ways = [root.path(), &real];
    for above in ways.iter().flat_map(|way| way.ancestors().skip(1)) {
        let look = || Ok((fs::symlink_metadata(above)?, fs::metadata(above)?));
        let (itself, leads_to) = look().map_err(failed("look above", root))?;
        let rights = |found: &fs::Metadata| Rights {
            uid: found.uid(),
            gid: found.gid(),
            mode: (!found.is_symlink()).then(|| found.mode()),
        };
        for found in [&itself, &leads_to] {
            let Keepers { trusted, machine } = keepers;
            let kept = trusted.check(above, rights(found), *machine);
            kept.map_err(|Unsuitable { why, next }| unusable(why, &next))?;
        }
    }
    Ok(())
}

/// Makes this directory root's own and a storage root. Returns its id.
fn take(root: &StorageRoot, keepers: &Keepers) -> Result<StorageId, Problem> {
    let before = own(root.path()).map_err(failed("make root's own", root))?;
    // Nobody else can change it any more, so this is how it stays.
    let there = match look_at(root, keepers) {
        Ok(there) => there,
        Err(problem) => {
            before.restore();
            return Err(problem);
        }
    };
    let id = match there {
        Some(id) => id,
        None => {
            let id = new_id().map_err(Problem::Files)?;
            write_marker(root, &id).map_err(failed("mark", root))?;
            id
        }
    };
    make_inside(root).map_err(Problem::Files)?;
    Ok(id)
}

/// A directory, and whose it was.
struct Before {
    dir: fs::File,
    uid: u32,
    gid: u32,
    mode: u32,
}

impl Before {
    fn restore(&self) {
        let restored = fchown(&self.dir, Some(self.uid), Some(self.gid));
        let mode = Permissions::from_mode(self.mode);
        if let Err(error) = restored.and_then(|()| self.dir.set_permissions(mode)) {
            tracing::error!("Could not give a directory back: {error}.");
        }
    }
}

/// Goes by the directory itself and not by its name, so that nothing else can be in its place.
fn own(path: &Path) -> io::Result<Before> {
    let flags = OFlags::NOFOLLOW | OFlags::DIRECTORY;
    let mut options = OpenOptions::new();
    let options = options.read(true).custom_flags(flags.bits().cast_signed());
    let dir = options.open(path)?;
    let found = dir.metadata()?;
    let before = Before {
        uid: found.uid(),
        gid: found.gid(),
        mode: found.mode() & 0o7777,
        dir,
    };
    let me = ProcessIds::current();
    if before.uid != me.uid {
        fchown(&before.dir, Some(me.uid), Some(me.gid)).map_err(|error| match error.kind() {
            ErrorKind::PermissionDenied => io::Error::other("it belongs to another user"),
            _ => error,
        })?;
    }
    before
        .dir
        .set_permissions(Permissions::from_mode(DIR_MODE))?;
    Ok(before)
}

#[cfg(test)]
mod tests;
