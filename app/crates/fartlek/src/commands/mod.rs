//! One module per command. A command prints through [`Output`](crate::output::Output) and
//! fails by returning a [`Failure`](crate::failure::Failure).

pub mod accepting;
pub mod account;
pub mod add;
pub mod apply;
pub mod auth;
pub mod completions;
pub mod doctor;
pub mod env;
pub mod export;
pub mod fallback;
pub mod follow;
pub mod jobs;
pub mod label;
pub mod linux;
pub mod logs;
pub mod ls;
pub mod metrics;
pub mod plan;
pub mod pretend;
pub mod pretend_session;
pub mod pretend_volume;
pub mod repair;
pub mod rm;
pub mod running;
pub mod service;
pub mod set;
pub mod setup;
pub mod status;
pub mod storage;
pub mod version;
