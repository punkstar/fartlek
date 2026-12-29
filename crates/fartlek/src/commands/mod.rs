//! One module per command. A command prints through [`Output`](crate::output::Output) and
//! fails by returning a [`Failure`](crate::failure::Failure).

pub mod completions;
pub mod follow;
pub mod pretend;
pub mod version;
pub mod whoami;
