//! The pretend machine's volumes: which there are, and unplugging one.
//!
//! What is on a volume is really in the directory that it is mounted at. A volume that is taken away
//! is moved, with all that is on it, into `unplugged` in the machine's directory, under a name that
//! says where it was mounted. Nothing is left there, as on a Mac. A program that uses it goes on as
//! long as it can with what it has open. A machine that is started again without a volume can be given
//! it back.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use fartlek_core::storage::{Access, Volume};

use super::{Call, FakePlatform, Machine};
use crate::error::require_absolute;
use crate::{Error, MountChanges, Result, Volumes};

/// What the pretend machine says about its volumes, all of them alike.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    /// In bytes. The real disk under it does not matter.
    pub free: u64,
    pub mounts_by_itself: bool,
    pub needs_unlocking: bool,
    /// Who cannot read and write there, and why. The daemon has no name. Everybody else can.
    pub refused: BTreeMap<Option<String>, Access>,
}

impl Condition {
    /// The calls that it answers.
    pub const CALLS: [Call; 4] = [
        Call::FreeSpace,
        Call::MountsByItself,
        Call::NeedsUnlocking,
        Call::Access,
    ];
}

impl Default for Condition {
    /// All is well.
    fn default() -> Self {
        Self {
            free: 412_000_000_000,
            mounts_by_itself: true,
            needs_unlocking: false,
            refused: BTreeMap::new(),
        }
    }
}

/// Where the volumes are that are not plugged in.
const UNPLUGGED: &str = "unplugged";

impl FakePlatform {
    /// Has this directory and everything in it be on this volume, which is mounted there, whatever it
    /// really is on. Nothing is created or hidden. The machine forgets it when it is started again.
    pub fn put_volume(&self, volume: Volume) {
        let at = volume.mounted_at.clone();
        let mut machine = self.machine();
        machine.volumes.insert(at, volume);
        machine.mounts.send_replace(());
    }

    /// Changes what it says about its volumes.
    pub fn set_condition(&self, condition: Condition) {
        self.machine().condition = condition;
    }

    /// Says something about the volume that this path is on.
    async fn say<T>(
        &self,
        call: Call,
        path: &Path,
        say: impl FnOnce(&Condition) -> T,
    ) -> Result<T> {
        self.make_on(call, |machine| {
            require_absolute(path)?;
            self.require_inside(path)?;
            if !path.exists() {
                return Err(Error::Failed {
                    what: format!("look at {path:?}"),
                    why: "there is nothing".to_owned(),
                });
            }
            Ok(say(&machine.condition))
        })
        .await
    }

    /// Unplugs the volume that is mounted here, with everything on it. Any directory in the machine's
    /// own will do.
    pub fn take_volume_away(&self, at: &Path) -> Result<()> {
        let away = self.unplugged(at)?;
        self.move_volume(at, &away, "take away", "nothing is mounted there")
    }

    /// Plugs a volume in again that was taken away from here. If there is something else here by now,
    /// the volume cannot be mounted, and this fails.
    pub fn bring_volume_back(&self, at: &Path) -> Result<()> {
        let away = self.unplugged(at)?;
        self.move_volume(&away, at, "bring back", "it is not unplugged")
    }

    /// Where the volume that a path is on is mounted, or was before it was taken away. A directory of
    /// the machine's own disk counts as a volume by itself.
    pub fn mount_point_of(&self, path: &Path) -> PathBuf {
        let is_volume = |at: &Path| {
            let away = self.unplugged(at).is_ok_and(|away| away.exists());
            away || self.machine().volumes.contains_key(at)
        };
        let found = path.ancestors().find(|at| is_volume(at));
        found.unwrap_or(path).to_owned()
    }

    fn unplugged(&self, at: &Path) -> Result<PathBuf> {
        self.require_inside(at)?;
        // It is inside.
        let inside = at.strip_prefix(&self.dir).unwrap_or(at).to_string_lossy();
        let name = inside.replace('%', "%25").replace('/', "%2F");
        Ok(self.dir.join(UNPLUGGED).join(name))
    }

    fn move_volume(&self, from: &Path, to: &Path, verb: &str, missing: &str) -> Result<()> {
        let moved = || {
            if !fs::symlink_metadata(from)?.is_dir() {
                return Err(io::Error::other("it is not a directory"));
            }
            if let Some(above) = to.parent() {
                fs::create_dir_all(above)?;
            }
            // In one piece. It takes the place of an empty directory, and of nothing else.
            fs::rename(from, to)
        };
        moved().map_err(|error| Error::Failed {
            what: format!("{verb} the pretend volume in {from:?}"),
            why: match error.kind() {
                ErrorKind::NotFound => missing.to_owned(),
                _ => error.to_string(),
            },
        })?;
        self.machine().mounts.send_replace(());
        Ok(())
    }
}

impl Machine {
    /// The volume that a path is on, which is the one that is mounted closest above it.
    fn volume_of(&self, path: &Path) -> Volume {
        let mut above = path.ancestors();
        let found = above.find_map(|dir| self.volumes.get(dir)).cloned();
        // A Mac's own disk.
        found.unwrap_or_else(|| Volume {
            id: "pretend-disk".to_owned(),
            mounted_at: "/".into(),
            filesystem: "apfs".to_owned(),
            is_network: false,
            ignores_ownership: false,
        })
    }
}

#[async_trait]
impl Volumes for FakePlatform {
    async fn holding(&self, path: &Path) -> Result<Option<Volume>> {
        self.make_on(Call::HoldingVolume, |machine| {
            require_absolute(path)?;
            self.require_inside(path)?;
            let there = path.try_exists().map_err(|error| Error::Failed {
                what: format!("look at {path:?}"),
                why: error.to_string(),
            })?;
            Ok(there.then(|| machine.volume_of(path)))
        })
        .await
    }

    async fn free_space(&self, path: &Path) -> Result<u64> {
        self.say(Call::FreeSpace, path, |now| now.free).await
    }

    async fn mounts_by_itself(&self, path: &Path) -> Result<bool> {
        let say = |now: &Condition| now.mounts_by_itself;
        self.say(Call::MountsByItself, path, say).await
    }

    async fn needs_unlocking(&self, path: &Path) -> Result<bool> {
        let say = |now: &Condition| now.needs_unlocking;
        self.say(Call::NeedsUnlocking, path, say).await
    }

    async fn access(&self, dir: &Path, user: Option<&str>) -> Result<Access> {
        let user = user.map(str::to_owned);
        let say = |now: &Condition| now.refused.get(&user).cloned().unwrap_or(Access::Works);
        self.say(Call::Access, dir, say).await
    }

    fn changes(&self) -> Result<MountChanges> {
        self.now(Call::MountChanges, |machine| {
            MountChanges::new(machine.mounts.subscribe())
        })
    }
}
