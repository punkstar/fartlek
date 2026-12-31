//! Which volumes can hold the storage root (STO-12).

use std::path::PathBuf;

use crate::name::quoted;
use crate::package::MachineKind;

/// The filesystems that keep neither whose a file is nor who may open it, by the names that macOS and
/// Linux have for them.
const WITHOUT_OWNERS: [&str; 7] = ["msdos", "vfat", "fat", "exfat", "ntfs", "ntfs3", "ufsd"];

/// What the operating system says about the volume that a directory is on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// What it is known by when it is unplugged and plugged in again, wherever it is mounted then.
    pub id: String,
    /// Where it is mounted.
    pub mounted_at: PathBuf,
    /// The operating system's name for the kind of filesystem, such as `apfs`.
    pub filesystem: String,
    /// Whether the files are on another machine.
    pub is_network: bool,
    /// Whether it is mounted so that the system pays no attention to whose a file is.
    pub ignores_ownership: bool,
}

/// Whether a volume keeps whose a file is, and who may open it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ownership {
    Kept,
    /// Its filesystem has no place for that.
    NoneOnThisFilesystem,
    /// It could, and is mounted so that nobody pays attention to it.
    Ignored,
}

/// What came of trying to read and write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    Works,
    /// The system's privacy protection refuses it, which goes by programs and not by users. On a Mac it
    /// can refuse even root.
    RefusedByPrivacy,
    /// Something else refuses it: what the system said.
    Refused(String),
}

/// Why a volume cannot hold the storage root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unsuitable {
    /// Completes "because …".
    pub why: String,
    /// Whole sentences.
    pub next: String,
}

impl Volume {
    pub fn ownership(&self) -> Ownership {
        let name = self.filesystem.to_ascii_lowercase();
        if WITHOUT_OWNERS.contains(&&*name) {
            Ownership::NoneOnThisFilesystem
        } else if self.ignores_ownership {
            Ownership::Ignored
        } else {
            Ownership::Kept
        }
    }

    /// What has it pay attention to whose a file is, in a whole sentence. On a Mac that lasts (spike S-2).
    pub fn turn_ownership_on(&self, machine: MachineKind) -> String {
        let mounted_at = quoted(&self.mounted_at.to_string_lossy());
        match machine {
            MachineKind::MacArm64 | MachineKind::MacX64 => {
                format!("Turn ownership on with `sudo diskutil enableOwnership {mounted_at}`.")
            }
            MachineKind::LinuxArm64 | MachineKind::LinuxX64 => {
                "Mount it without the options that give every file one owner, such as `uid=`."
                    .to_owned()
            }
        }
    }

    /// Refuses a volume on which nothing would keep one account from another's files (STO-12).
    /// `machine` is what the advice is for.
    pub fn check(&self, machine: MachineKind) -> Result<(), Unsuitable> {
        let mounted_at = self.mounted_at.to_string_lossy();
        let refuse = |why: String, next: String| Err(Unsuitable { why, next });
        if self.is_network {
            return refuse(
                format!(
                    "{mounted_at} is a network share ({}), and runners need a disk of this machine",
                    self.filesystem
                ),
                "Choose a directory on a disk of this machine.".to_owned(),
            );
        }
        let is_mac = matches!(machine, MachineKind::MacArm64 | MachineKind::MacX64);
        let ownership = self.ownership();
        if ownership == Ownership::NoneOnThisFilesystem {
            let good = if is_mac { "APFS" } else { "ext4" };
            return refuse(
                format!(
                    "the filesystem of {mounted_at} is {}, which does not keep whose a file is and \
                     who may open it",
                    self.filesystem
                ),
                format!(
                    "Choose a directory on another volume, or format this one as {good}, which \
                     deletes everything on it."
                ),
            );
        }
        if ownership == Ownership::Ignored {
            return refuse(
                format!(
                    "{mounted_at} is mounted so that ownership is ignored, and every account could \
                     read the files of every other"
                ),
                format!(
                    "{} Once that is so, run the command again. Or choose a directory on another \
                     volume.",
                    self.turn_ownership_on(machine)
                ),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn volume() -> Volume {
        Volume {
            id: "1".to_owned(),
            mounted_at: "/Volumes/My Data".into(),
            filesystem: "apfs".to_owned(),
            is_network: false,
            ignores_ownership: false,
        }
    }

    fn refused(volume: &Volume, machine: MachineKind) -> Unsuitable {
        let refused = volume.check(machine).expect_err("a refusal");
        assert!(refused.why.contains("/Volumes/My Data"), "{refused:?}");
        refused
    }

    #[test]
    fn sto_12_a_volume_that_keeps_owners_will_do() {
        for filesystem in ["apfs", "hfs", "ext4", "btrfs", "xfs"] {
            let volume = Volume {
                filesystem: filesystem.to_owned(),
                ..volume()
            };
            for machine in MachineKind::ALL {
                assert_eq!(volume.check(machine), Ok(()), "{filesystem}");
            }
        }
    }

    #[test]
    fn sto_12_a_filesystem_without_owners_is_refused() {
        for filesystem in ["msdos", "vfat", "exfat", "ExFAT", "ntfs", "NTFS", "ntfs3"] {
            let volume = Volume {
                filesystem: filesystem.to_owned(),
                // It says so too, and turning that off would not help.
                ignores_ownership: true,
                ..volume()
            };
            let on_a_mac = refused(&volume, MachineKind::MacArm64);
            assert!(on_a_mac.why.contains(filesystem), "{on_a_mac:?}");
            assert!(on_a_mac.next.contains("APFS"), "{on_a_mac:?}");
            let on_linux = refused(&volume, MachineKind::LinuxX64);
            assert!(on_linux.next.contains("ext4"), "{on_linux:?}");
        }
    }

    #[test]
    fn sto_12_a_network_share_is_refused_whatever_it_says_about_owners() {
        for filesystem in ["smbfs", "nfs", "apfs"] {
            let volume = Volume {
                filesystem: filesystem.to_owned(),
                is_network: true,
                ..volume()
            };
            let refused = refused(&volume, MachineKind::MacX64);
            assert!(refused.why.contains("network share"), "{refused:?}");
        }
    }

    #[test]
    fn sto_12_a_volume_that_ignores_ownership_is_refused_with_what_turns_it_on() {
        let volume = Volume {
            ignores_ownership: true,
            ..volume()
        };
        let on_a_mac = refused(&volume, MachineKind::MacArm64);
        let command = "`sudo diskutil enableOwnership '/Volumes/My Data'`";
        assert!(on_a_mac.next.contains(command), "{on_a_mac:?}");
        assert!(on_a_mac.next.contains("another volume"), "{on_a_mac:?}");
        let on_linux = refused(&volume, MachineKind::LinuxArm64);
        assert!(on_linux.next.contains("`uid=`"), "{on_linux:?}");
    }
}
