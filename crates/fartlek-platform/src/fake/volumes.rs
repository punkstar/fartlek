//! The pretend machine's volumes: which there are, and unplugging one.
//!
//! What is on a volume is really in the directory that it is mounted at. A volume that is taken away
//! is moved, with all that is on it, to the same place inside `unplugged` in the machine's directory.
//! Nothing is left where it was mounted, as on a Mac. A program that uses it goes on as long as it
//! can with what it has open. Because the files say where the volume is, a machine that is started
//! again without one can be given it back.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use fartlek_core::storage::Volume;

use super::{Call, FakePlatform, Machine};
use crate::error::require_absolute;
use crate::{Error, MountChanges, Result, Volumes};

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

    /// Unplugs the volume that is mounted here, with everything on it. Any directory in the machine's
    /// own will do.
    pub fn take_volume_away(&self, at: &Path) -> Result<()> {
        let away = self.unplugged(at)?;
        self.move_volume(at, &away, "take away")
    }

    /// Plugs a volume in again that was taken away from here. If there is something else here by now,
    /// the volume cannot be mounted, and this fails.
    pub fn bring_volume_back(&self, at: &Path) -> Result<()> {
        let away = self.unplugged(at)?;
        self.move_volume(&away, at, "bring back")
    }

    fn unplugged(&self, at: &Path) -> Result<PathBuf> {
        self.require_inside(at)?;
        // It is inside.
        let inside = at.strip_prefix(&self.dir).unwrap_or(at);
        Ok(self.dir.join(UNPLUGGED).join(inside))
    }

    fn move_volume(&self, from: &Path, to: &Path, verb: &str) -> Result<()> {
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
            why: error.to_string(),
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

    fn changes(&self) -> Result<MountChanges> {
        self.now(Call::MountChanges, |machine| {
            MountChanges::new(machine.mounts.subscribe())
        })
    }
}
