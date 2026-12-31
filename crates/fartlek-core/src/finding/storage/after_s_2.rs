//! F-042c: THE ADVICE THAT WAITS FOR SPIKE S-2.
//!
//! What a person has to do about these on a Mac is not known: which setting mounts a volume without
//! anybody signing in, which privacy permission is needed and for which program. Nobody has tried any of
//! it (`specs/spikes/S-2-storage-and-privacy.md`), and advice that does not work is worse than none. So these say that Fartlek cannot say it yet.
//! Everything that S-2 finds out goes here, and nowhere else.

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
