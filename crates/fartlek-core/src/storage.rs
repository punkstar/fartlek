//! The storage root: the one directory that holds what runners produce, how it is known, and which
//! volumes it can be on.

mod availability;
pub mod privacy;
mod replacing;
mod root;
mod volume;

pub use availability::{Marker, Unavailable, if_lost};
pub use replacing::{Rights, Trusted};
pub use root::{StorageId, StorageRecord, StorageRoot, in_use};
pub use volume::{Access, Ownership, Unsuitable, Volume};
