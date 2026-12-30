//! The rules: types, validation, state machines and planning. No I/O, no async, no clock.

mod duration;
mod invalid;
pub mod operation;
pub mod package;
pub mod pretend;
pub mod runner;
mod secret;
mod target;
mod token;

pub use duration::short_duration;
pub use invalid::Invalid;
pub use secret::Secret;
pub use target::{Host, Organisation, Repository, Target};
pub use token::{NotAToken, looks_like_token, parse_token};
