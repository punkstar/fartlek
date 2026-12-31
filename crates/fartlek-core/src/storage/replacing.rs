//! Who could put another directory in the place of the storage root (STO-12). Whoever can change what
//! is in a directory above it can, and the daemon would then use what they put there, as root.

use std::path::Path;

use super::Unsuitable;
use crate::name::quoted;
use crate::package::MachineKind;

const GROUP_WRITES: u32 = 0o020;
const EVERYONE_WRITES: u32 = 0o002;
/// In such a directory, people can only replace what is their own.
const STICKY: u32 = 0o1000;

/// Who a Mac says owns what was made while a volume ignored ownership. It takes everybody for that user.
const NOBODY_IN_PARTICULAR: u32 = 99;

/// The ids of those who may be able to replace the storage root, because they can become root anyway.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trusted {
    pub users: Vec<u32>,
    /// Groups that have only such members.
    pub groups: Vec<u32>,
}

/// Whose a directory is, or a link on the way to one, and who may change it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rights {
    pub uid: u32,
    pub gid: u32,
    /// `None` for a link, whose own mode says nothing.
    pub mode: Option<u32>,
}

impl Trusted {
    /// Refuses a storage root below `above` if others than these can change what is in it.
    pub fn check(
        &self,
        above: &Path,
        rights: Rights,
        machine: MachineKind,
    ) -> Result<(), Unsuitable> {
        let Rights { uid, gid, mode } = rights;
        let is_mac = matches!(machine, MachineKind::MacArm64 | MachineKind::MacX64);
        let is_theirs = !self.users.contains(&uid);
        let mode = mode.filter(|mode| mode & STICKY == 0).unwrap_or(0);
        let by_everyone = mode & EVERYONE_WRITES != 0;
        let by_group = mode & GROUP_WRITES != 0 && !self.groups.contains(&gid);
        let who = if is_theirs && is_mac && uid == NOBODY_IN_PARTICULAR {
            format!(
                "{above:?} has no owner, as it was made while its volume ignored ownership, so every \
                 user of this machine counts as its owner"
            )
        } else if by_everyone {
            format!("every user of this machine can change what is in {above:?}")
        } else if is_theirs {
            format!("the user with the id {uid}, who is no administrator, owns {above:?}")
        } else if by_group {
            format!(
                "{above:?} can be changed by the group with the id {gid}, which is not only for \
                 administrators"
            )
        } else {
            return Ok(());
        };
        let path = quoted(&above.to_string_lossy());
        let mut commands = vec![];
        if is_theirs {
            commands.push(format!("`sudo chown root {path}`"));
        }
        if by_everyone || by_group {
            commands.push(format!("`sudo chmod go-w {path}`"));
        }
        Err(Unsuitable {
            why: format!("{who}, and could put something else in the place of the storage root"),
            next: format!(
                "Take that right away with {}, then run the command again. Or choose a directory \
                 that is somewhere else.",
                commands.join(" and ")
            ),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: MachineKind = MachineKind::MacArm64;

    fn check(uid: u32, gid: u32, mode: u32) -> Result<(), Unsuitable> {
        // Root and an administrator, `wheel` and `admin`.
        let trusted = Trusted {
            users: vec![0, 501],
            groups: vec![0, 80],
        };
        let rights = Rights {
            uid,
            gid,
            mode: Some(mode),
        };
        trusted.check(Path::new("/Volumes/My Data"), rights, MAC)
    }

    #[test]
    fn sto_12_only_root_and_administrators_may_be_able_to_replace_the_storage_root() {
        for (uid, gid, mode) in [
            (0, 0, 0o755),
            (0, 80, 0o775),
            (501, 20, 0o755),
            (0, 20, 0o1777),
        ] {
            assert_eq!(check(uid, gid, mode), Ok(()), "{uid} {gid} {mode:o}");
        }
        let (chown, chmod) = ("chown root", "chmod go-w");
        for (uid, gid, mode, who, commands) in [
            // As a person's new volume is: `staff` has every person of a Mac.
            (501, 20, 0o775, "group with the id 20", vec![chmod]),
            (0, 0, 0o777, "every user", vec![chmod]),
            (502, 20, 0o755, "id 502", vec![chown]),
            (99, 99, 0o755, "has no owner", vec![chown]),
            (99, 99, 0o775, "has no owner", vec![chown, chmod]),
            (502, 20, 0o1777, "id 502", vec![chown]),
        ] {
            let refused = check(uid, gid, mode).unwrap_err();
            assert!(refused.why.contains("/Volumes/My Data"), "{refused:?}");
            assert!(refused.why.contains(who), "{refused:?}");
            for command in [chown, chmod] {
                let whole = format!("`sudo {command} '/Volumes/My Data'`");
                let is_named = refused.next.contains(&whole);
                assert_eq!(is_named, commands.contains(&command), "{refused:?}");
            }
        }
    }

    #[test]
    fn sto_12_a_link_on_the_way_is_judged_by_its_owner() {
        let trusted = Trusted {
            users: vec![0],
            groups: vec![0],
        };
        let link = |uid| Rights {
            uid,
            gid: 20,
            mode: None,
        };
        let check = |uid| trusted.check(Path::new("/tmp"), link(uid), MachineKind::LinuxX64);
        assert_eq!(check(0), Ok(()));
        // It means nothing in particular on Linux.
        assert!(check(99).unwrap_err().why.contains("id 99"));
    }
}
