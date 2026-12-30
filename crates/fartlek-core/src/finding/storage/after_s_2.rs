//! F-042b: THE ADVICE THAT WAITS FOR SPIKE S-2.
//!
//! What a person has to do about these on a Mac is not known: which setting mounts a volume without
//! anybody signing in, how ownership is turned on so that it stays on, which privacy permission is
//! needed and for which program. Nobody has tried any of it (`specs/spikes/S-2-storage-and-privacy.md`),
//! and advice that does not work is worse than none. So these say that Fartlek cannot say it yet.
//! Everything that S-2 finds out goes here, and nowhere else.

use crate::package::MachineKind;

/// S-2, question 10.
pub fn turn_ownership_on(machine: MachineKind) -> &'static str {
    match machine {
        MachineKind::MacArm64 | MachineKind::MacX64 => {
            "Have the volume mounted with ownership turned on. How to do that so that it lasts, \
             Fartlek cannot say yet."
        }
        MachineKind::LinuxArm64 | MachineKind::LinuxX64 => {
            "Mount it without the options that give every file one owner, such as `uid=`."
        }
    }
}

/// The same for a volume that runners' files are on already.
pub fn turn_ownership_on_under_runners(machine: MachineKind) -> String {
    let how = turn_ownership_on(machine);
    match machine {
        MachineKind::MacArm64 | MachineKind::MacX64 => {
            format!("{how} Until it is done, run only jobs that may see each other's files.")
        }
        MachineKind::LinuxArm64 | MachineKind::LinuxX64 => how.to_owned(),
    }
}

/// S-2, question 7.
pub const MOUNT_WITHOUT_SIGNING_IN: &str =
    "How to have it mounted without that, Fartlek cannot say yet.";

/// S-2, questions 1 to 6.
pub const GRANT_PERMISSION: &str = "Somebody has to allow it in the system's settings. Which \
                                    permission that takes, and for which program, Fartlek cannot say \
                                    yet.";

/// S-2, question 8.
pub const UNLOCK_WITHOUT_A_PERSON: &str =
    "How to have it unlocked without that, Fartlek cannot say yet.";
