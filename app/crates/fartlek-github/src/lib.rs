//! Signing in to GitHub, the GitHub client, and the fake GitHub that simulation mode and the tests use (GH-40).

mod app;
mod client;
mod error;
pub mod fake;
mod gh;
mod making;
mod refusal;
mod secrets;
mod sign_in;
mod wire;

pub use app::{App, AppKey, Found as FoundApp, LINUX_LABELS, NoRegistration, Wanted};
pub use client::{
    FoundRepository, GitHub, Label, Listed, Release, ReleaseFile, Releases, Runner, User,
};
pub use error::{Error, Result};
pub use making::{Anybody, Kind, Made, is_code};
pub use secrets::{CHECK_TOKEN_SECRET, EncryptionKey};
pub use sign_in::{FindError, Found, Source, TOKEN_VARIABLES, find_token, variable_in_use};
pub use wire::{DownloadError, Limits};
