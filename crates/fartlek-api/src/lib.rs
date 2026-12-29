//! Rust generated from `proto/`, and the client that connects to the daemon's socket.
//!
//! Everything in `generated/` is written by `cargo xtask gen`. Never edit it by hand.

mod client;
mod error;
#[rustfmt::skip]
mod generated;
mod secret_debug;

pub use client::{ConnectError, connect};
pub use generated::fartlek::*;

/// The version of the API in this crate: the last part of its packages' names.
pub const API_VERSION: &str = "v1";
