//! The rules: types, validation, state machines and planning. No I/O, no async, no clock.

mod invalid;
pub mod operation;
pub mod pretend;
mod secret;

pub use invalid::Invalid;
pub use secret::Secret;
