//! The rules: types, validation, state machines and planning. No I/O, no async, no clock.

pub mod operation;
mod secret;

pub use secret::Secret;
