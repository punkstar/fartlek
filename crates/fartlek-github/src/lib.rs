//! The GitHub client, and the fake GitHub that simulation mode and the tests use (GH-40).

mod client;
mod error;
pub mod fake;
mod refusal;
mod wire;

pub use client::{FoundRepository, GitHub, Label, Release, ReleaseFile, Releases, Runner, User};
pub use error::{Error, Result};
