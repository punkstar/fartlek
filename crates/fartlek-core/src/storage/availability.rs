//! Whether the storage root is there (STO-20).

use super::{StorageId, StorageRecord, privacy};
use crate::operation::{Failure, Reason};

/// What there is in the place of a directory's marker file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Marker {
    Id(StorageId),
    /// There is none, or no such directory.
    Absent,
    /// The system's privacy protection does not let Fartlek look.
    RefusedByPrivacy,
    /// There is something, and nobody can tell which storage root it is the marker of. Completes
    /// "because …".
    Wrong(String),
}

/// The storage root is not there. That is no error: a volume can be mounted late, or be unplugged
/// (STO-25).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unavailable {
    /// Completes "because …".
    pub why: String,
    /// Whole sentences: what to do, and what happens then.
    pub next: String,
}

impl Unavailable {
    /// What an operation fails with that needs the storage root. `again` says how to go on once it is
    /// back, in whole sentences.
    pub fn failure(self, again: &str) -> Failure {
        Failure {
            reason: Reason::StorageUnavailable,
            why: self.why,
            next: format!("{} {again}", self.next),
        }
    }

    /// The same for one that has failed already, in a way that can only be explained by this. Whether it
    /// is known what became of the step stays as it was.
    pub fn explains(self, failure: Failure, again: &str) -> Failure {
        match failure.reason {
            Reason::OutcomeUnknown => Failure {
                reason: failure.reason,
                ..self.failure(&failure.next)
            },
            _ => self.failure(again),
        }
    }
}

/// The way out for a volume that never comes back (STO-26), as whole sentences to go after others.
/// `remove` is the command that needs the storage root, and `files` what it leaves when it does not.
pub fn if_lost(remove: &str, files: &str) -> String {
    format!(
        "If that volume is lost for good, run `{remove} --leave-data`, which leaves {files} where it \
         is."
    )
}

impl StorageRecord {
    /// Whether the storage root is available, when this is the marker at its path. Whatever else is
    /// there does not matter.
    pub fn availability(&self, marker: &Marker) -> Result<(), Unavailable> {
        let path = self.root.path();
        let why = match marker {
            Marker::Id(id) if *id == self.id => return Ok(()),
            Marker::Id(_) => {
                format!("what is at {path:?} is another storage root than the one Fartlek uses")
            }
            Marker::Absent => format!("Fartlek's storage root, {path:?}, is not there now"),
            Marker::RefusedByPrivacy => {
                return Err(Unavailable {
                    why: format!(
                        "nobody can tell whether {path:?} is Fartlek's storage root: {}",
                        privacy::REFUSED
                    ),
                    next: format!(
                        "{} The runners that wait for it then start by themselves.",
                        privacy::allow()
                    ),
                });
            }
            Marker::Wrong(why) => {
                format!("nobody can tell whether {path:?} is Fartlek's storage root: {why}")
            }
        };
        Err(Unavailable {
            why,
            next: "If it is on a volume of its own, connect that volume, so that it is mounted \
                   where it was. The runners that wait for it then start by themselves. \
                   `fartlek storage status` shows whether it is there."
                .to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::StorageRoot;

    #[test]
    fn sto_20_only_the_marker_with_the_recorded_id_makes_it_available() {
        let record = StorageRecord {
            id: StorageId::new(1),
            root: StorageRoot::parse("/Volumes/Data/fartlek").unwrap(),
            volume: "5E1F".to_owned(),
        };
        assert_eq!(record.availability(&Marker::Id(StorageId::new(1))), Ok(()));
        for (marker, says) in [
            (Marker::Absent, "not there now"),
            (Marker::Id(StorageId::new(2)), "another storage root"),
            (Marker::Wrong("it is torn".to_owned()), "it is torn"),
        ] {
            let Unavailable { why, next } = record.availability(&marker).unwrap_err();
            assert!(why.contains(says), "{why}");
            assert!(why.contains("/Volumes/Data/fartlek"), "{why}");
            assert!(next.contains("connect that volume"), "{next}");
            assert!(next.contains("start by themselves"), "{next}");
        }
    }

    /// The volume is there, so nobody is told to connect it.
    #[test]
    fn sto_33_sto_20_a_marker_that_the_privacy_protection_hides_says_what_to_allow() {
        let record = StorageRecord {
            id: StorageId::new(1),
            root: StorageRoot::parse("/Volumes/Data/fartlek").unwrap(),
            volume: "5E1F".to_owned(),
        };
        let hidden = record.availability(&Marker::RefusedByPrivacy);
        let Unavailable { why, next } = hidden.unwrap_err();
        assert!(why.contains("/Volumes/Data/fartlek"), "{why}");
        assert!(why.contains("privacy protection"), "{why}");
        for says in [
            "Full Disk Access",
            "`/Library/Application Support/Fartlek/fartlek`",
            "`sudo fartlek daemon restart`",
            "start by themselves",
        ] {
            assert!(next.contains(says), "{next}");
        }
        assert!(!next.contains("connect"), "{next}");
    }
}
