//! The storage root: the one directory that holds what runners produce, how it is known, and which
//! volumes it can be on.

mod root;
mod volume;

pub use root::{StorageId, StorageRecord, StorageRoot, in_use};
pub use volume::{Unsuitable, Volume};
