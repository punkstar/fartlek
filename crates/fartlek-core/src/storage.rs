//! The storage root: the one directory that holds what runners produce, and which volumes it can be
//! on.

mod volume;

pub use volume::{Unsuitable, Volume};
