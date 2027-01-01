//! `fartlek.toml`: what it may say (CFG-1 to CFG-7), and what has to change to make a machine as it says
//! (CFG-20 to CFG-23). Also the other way round: the file that describes a machine (CFG-40).
//!
//! Text goes in and a [`File`] comes out, or everything that is wrong with the text at once. Whoever
//! calls this has read the file, and shows what is wrong with it.

mod plan;
mod problem;
mod read;
mod write;

pub use plan::{
    AccountState, Change, Condition, Impossible, Kind, KnownAccount, KnownRunner, LeftAlone,
    Machine, NoPlan, Plan, RunnerChange, Thing, Unusable,
};
pub use problem::{Problem, Refused};

use std::fmt;
use std::ops::Range;

use crate::account::{AccountName, SearchPath, UserName};
use crate::metrics::Listen;
use crate::runner::{Identity, Settings};
use crate::storage::StorageRoot;

/// The version of the file that this Fartlek reads (CFG-1).
pub const VERSION: u32 = 1;

/// What the file says instead of an address when metrics are off.
const OFF: &str = "off";

/// A `fartlek.toml` in which nothing is wrong. Each `count` in it has been taken apart (CFG-3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// `None` if it does not say where the storage root is.
    pub storage_root: Option<StorageRoot>,
    /// `None` if it does not say whether metrics are served.
    pub metrics: Option<Metrics>,
    /// Ordered by name.
    pub accounts: Vec<Account>,
    /// In the order of the file.
    pub runners: Vec<Runner>,
    /// Its text, safe to show.
    shown: String,
}

/// Whether Prometheus can read metrics, and where (MET-6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metrics {
    Off,
    At(Listen),
}

/// An account that the machine should have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub name: AccountName,
    pub user: User,
    /// `None` is the default one (ACC-30).
    pub path: Option<SearchPath>,
}

/// Whose user an account is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum User {
    /// The one that Fartlek makes for it (ACC-1).
    Managed,
    /// One that somebody else made (ACC-2).
    Existing(UserName),
}

/// A runner that the machine should have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Runner {
    pub identity: Identity,
    pub settings: Settings,
    /// Where the file says which account it has. The account may be one that only the machine has, so
    /// that it is there is not known yet.
    account_at: Range<usize>,
    /// Where the file says that it has a desktop, if it does.
    gui_at: Option<Range<usize>>,
}

impl fmt::Display for Metrics {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Off => f.write_str(OFF),
            Self::At(listen) => listen.fmt(f),
        }
    }
}
