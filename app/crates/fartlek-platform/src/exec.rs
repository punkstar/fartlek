use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use async_trait::async_trait;

use crate::Result;
use crate::error::require_absolute;

/// How much of each of a program's two output streams is kept, in bytes. The program can write
/// more, and only the end is kept, so that a job's account cannot fill the daemon's memory.
pub const MOST_OUTPUT: usize = 64 * 1024;

/// Runs programs as an account, or as whoever an account's user was.
#[async_trait]
pub trait Exec: Send + Sync {
    /// Runs a program to its end, with nothing on its standard input.
    ///
    /// A program that ran and failed is an [`Output`] with a non-zero code, not an error.
    /// [`Error::Failed`](crate::Error::Failed) means that nobody knows whether it ran, or how
    /// far it got. Any other error means that it never ran. It is refused if the user is root.
    ///
    /// Dropping the future kills the program and whatever it started, so a caller limits
    /// the time with a timeout.
    async fn run(&self, command: Command) -> Result<Output>;
}

/// Whose rights a program gets. It never is root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunAs {
    /// The user with this name, who has to exist, with that user's groups and no others.
    User(String),
    /// Whoever has this number, whether or not there is a user with it (RUN-98). It can do no more
    /// than use what belongs to that number: it has no other groups, and its one group is the
    /// system's group for nobody, which nothing belongs to.
    Id(u32),
}

impl fmt::Display for RunAs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::User(name) => f.write_str(name),
            Self::Id(uid) => write!(f, "user id {uid}"),
        }
    }
}

/// One program to run. There is no shell and no joined-up command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Command {
    pub user: RunAs,
    /// An absolute path. `PATH` is never searched.
    pub program: PathBuf,
    /// Visible to every user of the machine while the program runs. Never a secret.
    pub args: Vec<OsString>,
    /// All of the program's environment. Nothing is added to it.
    pub env: Environment,
    /// An absolute path to a directory that exists. The user enters it, not root.
    pub working_dir: PathBuf,
}

impl Command {
    pub(crate) fn check(&self) -> Result<()> {
        require_absolute(&self.program)?;
        require_absolute(&self.working_dir)
    }
}

/// A complete environment. It starts empty and never picks anything up from the process
/// that builds it. Its debug form shows names only, because values can be secrets.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Environment(BTreeMap<String, String>);

impl Environment {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, name: impl Into<String>, value: impl Into<String>) {
        self.0.insert(name.into(), value.into());
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// The variables, ordered by name.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0.iter().map(|(name, value)| (&**name, &**value))
    }
}

impl fmt::Debug for Environment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Environment")?;
        f.debug_set().entries(self.0.keys()).finish()
    }
}

/// What a program left behind. Its debug form leaves out what the program printed, which
/// is not ours to log.
#[derive(Clone, PartialEq, Eq)]
pub struct Output {
    /// `None` when a signal ended the program.
    pub code: Option<i32>,
    /// The last [`MOST_OUTPUT`] bytes, as are those of `stderr`.
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Output {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

impl fmt::Debug for Output {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Output")
            .field("code", &self.code)
            .field("stdout_bytes", &self.stdout.len())
            .field("stderr_bytes", &self.stderr.len())
            .finish()
    }
}
