//! What is done inside a directory that was given to an account: a runner's directory, or a home. All
//! of it is done by programs that do not run as root, because a job can have put anything in the
//! place of any file there.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fartlek_platform::{Command, Environment, Output, Platform, RunAs};

use crate::programs::{DELETE_ALL, FIND, UNLOCK_ALL};
use crate::runner_files::last_words;

/// The only directories in which these programs find others. What a runner's jobs get is another
/// matter.
const PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// How long unpacking and deleting may take.
pub const LONGEST_WRITING: Duration = Duration::from_secs(10 * 60);

/// What became of a program that was to run. Each text completes "because …".
pub enum Ended {
    Itself(Output),
    /// It did nothing.
    Never(String),
    /// Nobody knows what it did.
    Unknown(String),
}

/// Runs a program in this directory, with nothing in its environment but these variables and `PATH`.
pub async fn run(
    platform: &Platform,
    dir: &Path,
    user: RunAs,
    program: impl Into<PathBuf>,
    args: &[OsString],
    mut env: Environment,
    longest: Duration,
) -> Ended {
    env.set("PATH", PATH);
    let command = Command {
        user,
        program: program.into(),
        args: args.to_vec(),
        env,
        working_dir: dir.to_owned(),
    };
    match tokio::time::timeout(longest, platform.exec.run(command)).await {
        Ok(Ok(output)) => Ended::Itself(output),
        Ok(Err(error @ fartlek_platform::Error::Failed { .. })) => {
            tracing::error!(directory = %dir.display(), "{error}");
            Ended::Unknown("the operating system did not say how it ended".to_owned())
        }
        Ok(Err(error)) => {
            let why = error.to_string().trim_end_matches('.').to_owned();
            Ended::Never(format!("the daemon could not run it: {why}"))
        }
        Err(_) => Ended::Unknown(format!(
            "it was not done after {} minutes",
            longest.as_secs().div_ceil(60)
        )),
    }
}

/// Runs one of the system's programs under the id that the directory was given to, whoever has that
/// now (RUN-98). It gets neither a home nor a name, because there may be no such user. `what`
/// completes "because … failed", and so does the error complete "because …".
pub async fn run_tool(
    platform: &Platform,
    dir: &Path,
    uid: u32,
    what: &str,
    (program, args): (&str, &[&str]),
    longest: Duration,
) -> Result<Output, String> {
    let args: Vec<_> = args.iter().map(OsString::from).collect();
    let env = Environment::new();
    match run(platform, dir, RunAs::Id(uid), program, &args, env, longest).await {
        Ended::Itself(output) => Ok(output),
        Ended::Never(why) => Err(why),
        Ended::Unknown(why) => Err(format!("{what} failed: {why}")),
    }
}

/// Makes sure that a program that ended had done its work. The error completes "because …".
pub fn succeeded(what: &str, output: &Output) -> Result<(), String> {
    if output.success() {
        return Ok(());
    }
    let said = last_words(output, None).unwrap_or("it did not say why".to_owned());
    Err(format!("{what} failed: {said}"))
}

/// Removes a directory and all that is in it, if it is there. What is in it is deleted under the id
/// that it was given to, and root removes only the empty directory (RUN-64). The error completes
/// "because …".
pub async fn remove_directory(
    platform: &Platform,
    dir: &Path,
    uid: Option<u32>,
) -> Result<(), String> {
    let remove = async || {
        let removed = platform.directories.remove_empty(dir).await;
        removed.map_err(|error| error.to_string().trim_end_matches('.').to_owned())
    };
    if remove().await? {
        return Ok(());
    }
    let uid = uid.ok_or_else(|| nobody_s(dir))?;
    let find = async |what: &str, args: &[&str]| {
        run_tool(platform, dir, uid, what, (FIND, args), LONGEST_WRITING).await
    };
    // Jobs leave directories behind that not even their owner may change, as the module cache of Go
    // is. What this does not help with, the next one says.
    find("unlocking its files", &UNLOCK_ALL).await?;
    let what = "deleting its files";
    succeeded(what, &find(what, &DELETE_ALL).await?)?;
    match remove().await? {
        true => Ok(()),
        false => Err(format!("something is still in {dir:?}")),
    }
}

/// Why nothing can be deleted in a directory that is there although nobody wrote down whose it is.
/// Completes "because …".
pub fn nobody_s(dir: &Path) -> String {
    format!("nobody wrote down which user {dir:?} belongs to")
}
