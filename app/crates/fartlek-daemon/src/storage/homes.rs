//! Whether what jobs leave in a home lands on the storage volume (ACC-28).

use std::path::Path;

use fartlek_core::finding::storage::{Answer, NOT_THERE};

use super::Storage;
use super::checks::answer;

impl Storage {
    /// Whether this path is on the volume that the storage root is on. Nothing need be there yet: then
    /// it is on the volume of the closest directory above it that is.
    pub async fn shares_volume_with(&self, path: &Path) -> Answer<bool> {
        // Something else may be mounted at either place while the storage volume is not, or nothing.
        let there = self.check().await;
        there.map_err(|_| NOT_THERE.to_owned())?;
        let volumes = &self.0.volumes;
        let root = self.root();
        let of_storage = answer(volumes.holding(root.path())).await?;
        let of_storage = of_storage.ok_or_else(|| "The storage root is gone.".to_owned())?;
        for path in path.ancestors() {
            if let Some(volume) = answer(volumes.holding(path)).await? {
                return Ok(volume.id == of_storage.id);
            }
        }
        Err("The operating system says that there is nothing at all.".to_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use fartlek_core::storage::Volume;
    use fartlek_platform::fake::Call;

    use crate::adding::tests::{Machine, machine};

    fn mount(machine: &Machine, id: &str, at: PathBuf) {
        fs::create_dir_all(&at).unwrap();
        machine.fake.put_volume(Volume {
            id: id.to_owned(),
            mounted_at: at,
            filesystem: "apfs".to_owned(),
            is_network: false,
            ignores_ownership: false,
        });
    }

    #[tokio::test]
    async fn acc_28_a_home_is_on_the_storage_volume_if_the_system_says_that_it_is_the_same_one() {
        let machine = machine().await;
        let daemon = machine.daemon().await;
        let dir = machine.dir.path();
        // It need not be there.
        let home = dir.join("homes/ci");
        let same = async || daemon.storage.shares_volume_with(&home).await;
        assert_eq!(same().await, Ok(true));
        mount(&machine, "homes", dir.join("homes"));
        assert_eq!(same().await, Ok(false));
        fs::create_dir_all(&home).unwrap();
        assert_eq!(same().await, Ok(false));
        // One volume that is mounted at two places.
        mount(&machine, "homes", dir.join("data"));
        assert_eq!(same().await, Ok(true));
    }

    #[tokio::test]
    async fn acc_28_nobody_guesses_which_volume_a_home_is_on() {
        let machine = machine().await;
        let daemon = machine.daemon().await;
        let home = machine.dir.path().join("homes/ci");
        let doubt = async || daemon.storage.shares_volume_with(&home).await.unwrap_err();
        machine.fake.fail_next(Call::HoldingVolume);
        assert_eq!(doubt().await, "The operating system did not say.");
        machine.unplug();
        assert_eq!(doubt().await, "The storage root is not there now.");
    }
}
