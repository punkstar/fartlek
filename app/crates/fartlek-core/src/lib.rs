//! The rules: types, validation, state machines and planning. No I/O, no async, no clock.

pub mod account;
pub mod config;
mod duration;
pub mod finding;
mod invalid;
pub mod metrics;
mod name;
pub mod operation;
pub mod package;
pub mod pretend;
pub mod runner;
mod secret;
mod size;
pub mod storage;
mod target;
mod token;

pub use duration::{duration_in_words, exact_duration, parse_duration, short_duration};
pub use invalid::Invalid;
pub use secret::Secret;
pub use size::short_size;
pub use target::{Host, Organisation, Repository, Target};
pub use token::{NotAToken, looks_like_token, parse_token};
