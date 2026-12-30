//! The GitHub client, and the fake GitHub that simulation mode and the tests use (GH-40).

mod client;
mod error;
pub mod fake;

pub use client::{GitHub, User};
pub use error::{Error, Result};
