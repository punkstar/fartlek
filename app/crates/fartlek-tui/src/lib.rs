//! The terminal interface.
//!
//! Three things are kept apart, so that everything on screen can be tested without a terminal:
//!
//! - [`App`] is all there is to know: what the daemon said, which views are open, what time it is.
//!   A [`Message`] changes it, and nothing else does. It reads no clock and waits for nothing.
//! - A [`View`](view::View) is one screen. It says which keys it has, what they do, and how it is
//!   drawn from the state.
//! - Everything outside sends messages: the keyboard, the daemon, the clock.
//!
//! `testing.rs` drives an [`App`] with keys and messages and shows the frame as text.

mod accepting;
mod acts;
mod adding;
mod app;
mod asking;
mod away;
mod checkup;
mod dashboard;
mod doctor;
mod fallback;
mod field;
mod footer;
mod header;
mod help;
mod keys;
mod labelling;
mod list;
mod machine;
mod orders;
mod outside;
mod palette;
mod prose;
mod removing;
mod repairing;
mod run;
mod runner;
mod runner_view;
mod scroll;
mod stopping;
mod table;
mod terminal;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
mod theme;
mod view;
mod wishes;

pub use adding::{Checked, Targets};
pub use app::{App, Message};
pub use checkup::{Accepted, Finding, Findings, Unchecked};
pub use fallback::TokenPage;
pub use machine::{SignIn, Trouble};
pub use orders::{Begun, Deed, Errand, NewRunner, Pasted};
pub use outside::{Outside, Reached};
pub use run::{Options, run};
pub use runner::account_and_desktop;
