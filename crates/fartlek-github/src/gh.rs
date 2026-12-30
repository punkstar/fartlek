//! Asking GitHub's own `gh` tool for its token. Fartlek never needs it (GH-2), so whatever goes
//! wrong here means only that this source has no token.

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use fartlek_core::{Secret, parse_token};
use tokio::io::AsyncReadExt;
use tokio::process::Command;

const PATIENCE: Duration = Duration::from_secs(5);

/// More than a token has.
const MOST_READ: u64 = 64 * 1024;

/// All that `gh` gets of the environment: what it needs to find its settings and the system's
/// keychain, and to run what it is made of. The variables that can hold a token are not among
/// them, because they were looked at already.
const PASSED_ON: [&str; 13] = [
    "HOME",
    "PATH",
    "USER",
    "LOGNAME",
    "TMPDIR",
    "GH_CONFIG_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "DISPLAY",
];

pub async fn token(env: &dyn Fn(&str) -> Option<OsString>, note: &dyn Fn(&str)) -> Option<Secret> {
    let Some(program) = find(&env("PATH").unwrap_or_default()) else {
        note("The gh tool is not installed.");
        return None;
    };
    note(&format!(
        "Asking the gh tool at {} for its token.",
        program.display()
    ));
    match tokio::time::timeout(PATIENCE, ask(&program, env)).await {
        Ok(Ok(token)) => Some(token),
        Ok(Err(why)) => {
            note(why);
            None
        }
        Err(_) => {
            note("The gh tool took too long to answer.");
            None
        }
    }
}

/// The first `gh` on the `PATH`. An entry that is not absolute is left out, because it would
/// mean whatever directory the person is in.
fn find(path: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("gh"))
        .find(|program| {
            let file = program.metadata();
            file.is_ok_and(|file| file.is_file() && file.permissions().mode() & 0o111 != 0)
        })
}

/// What it says when it fails is not read, because nothing promises that there is no token in
/// it. If this is dropped, `gh` is killed.
async fn ask(
    program: &Path,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Secret, &'static str> {
    const DID_NOT_RUN: &str = "The gh tool could not be run.";
    let passed_on = PASSED_ON.iter().filter_map(|name| Some((name, env(name)?)));
    let mut gh = Command::new(program)
        // Without the host, `gh` may give the token of a company's own GitHub.
        .args(["auth", "token", "--hostname", "github.com"])
        .env_clear()
        .envs(passed_on)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| DID_NOT_RUN)?;
    let mut said = Vec::new();
    if let Some(stdout) = gh.stdout.take() {
        let read = stdout.take(MOST_READ).read_to_end(&mut said).await;
        read.map_err(|_| DID_NOT_RUN)?;
    }
    let ended = gh.wait().await.map_err(|_| DID_NOT_RUN)?;
    if !ended.success() {
        return Err("The gh tool is not signed in to github.com.");
    }
    match parse_token(&said) {
        Ok(Some(token)) => Ok(token),
        Ok(None) | Err(_) => Err("What the gh tool answered is not a token."),
    }
}
