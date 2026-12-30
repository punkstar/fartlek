//! `fartlek daemon run`: this program as the daemon itself.

use std::path::Path;
use std::process::ExitCode;

use fartlek_daemon::LogFormat;
use tempfile::TempDir;

use crate::failure::{Exit, Failure};
use crate::output::Output;

/// Which machine the daemon manages.
pub enum Mode<'a> {
    /// This one.
    Real,
    /// A pretend one, kept in this directory.
    Simulated { dir: &'a Path, empty: bool },
    /// A pretend one, in a directory that exists for as long as the daemon runs.
    SimulatedInNewDirectory { empty: bool },
}

/// The daemon writes a log, on standard error. Only a pretend machine in a new directory also
/// prints something: how to reach it, which nobody could guess.
pub fn run(output: &Output, mode: Mode<'_>, format: LogFormat) -> ExitCode {
    let simulated = |dir: &Path, empty| fartlek_daemon::Mode::Simulated {
        dir: dir.to_owned(),
        empty,
    };
    match mode {
        Mode::Real => fartlek_daemon::run(fartlek_daemon::Mode::Real, format, |_| {}),
        Mode::Simulated { dir, empty } => {
            fartlek_daemon::run(simulated(dir, empty), format, |_| {})
        }
        Mode::SimulatedInNewDirectory { empty } => {
            let dir = match new_directory() {
                Ok(dir) => dir,
                Err(failure) => return output.fail(&failure).into(),
            };
            let ended = fartlek_daemon::run(simulated(dir.path(), empty), format, |socket| {
                if let Err(failure) = output.document(&how_to_reach(dir.path(), socket)) {
                    // The log says where the socket is too.
                    output.fail(&failure);
                }
            });
            let path = dir.path().display().to_string();
            if let Err(error) = dir.close() {
                output.warn(&format!(
                    "Could not delete {path}: {error}. Delete it yourself."
                ));
            }
            ended
        }
    }
}

fn new_directory() -> Result<TempDir, Failure> {
    let dir = tempfile::Builder::new().prefix("fartlek-").tempdir();
    dir.map_err(|error| Failure {
        exit: Exit::CommandFailed,
        what: "make a directory for the pretend machine".to_owned(),
        why: error.to_string(),
        next: "Name one that exists with `fartlek daemon run --simulate --dir <directory>`."
            .to_owned(),
    })
}

fn how_to_reach(dir: &Path, socket: &Path) -> String {
    format!(
        "A pretend machine is running in {}\n\
         It is deleted when the daemon stops. Stop it with Ctrl-C.\n\
         \n\
         To use it, put this in front of a command in another terminal:\n\
         \n  \
         FARTLEK_SOCKET={} fartlek ls\n\
         \n",
        dir.display(),
        for_a_shell(&socket.to_string_lossy()),
    )
}

/// Quotes a path, or another word, if a shell would not read it as one word.
pub fn for_a_shell(path: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+".contains(c);
    if !path.is_empty() && path.chars().all(plain) {
        path.to_owned()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_one_word_to_a_shell() {
        for path in [
            "/tmp/fartlek-a1/daemon.sock",
            "/it's a dir/$HOME/`x`/a.sock",
            "",
        ] {
            let echo = format!("printf %s {}", for_a_shell(path));
            let output = std::process::Command::new("sh")
                .args(["-c", &echo])
                .output();
            assert_eq!(output.unwrap().stdout, path.as_bytes());
        }
        assert_eq!(for_a_shell("/tmp/a.sock"), "/tmp/a.sock");
    }
}
