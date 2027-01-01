//! The programs of the operating system that the daemon runs as an account. macOS and Linux
//! have each of them here, and they do the same on both.

/// Unpacks a package into the directory it runs in, in place of what is already there.
pub const TAR: &str = "/usr/bin/tar";

/// Answers with its exit code: 0 for yes and 1 for no.
pub const TEST: &str = "/bin/test";

pub const TOUCH: &str = "/usr/bin/touch";

/// Deletes what is in the directory it runs in. It does not follow links.
pub const FIND: &str = "/usr/bin/find";

/// Deletes everything in the directory that [`FIND`] runs in, and not the directory.
pub const DELETE_ALL: [&str; 4] = [".", "-mindepth", "1", "-delete"];

/// Lets the owner of each directory below the one that [`FIND`] runs in change what is in it, if
/// that was taken away. It has to come before [`DELETE_ALL`], and it does not follow links either.
pub const UNLOCK_ALL: [&str; 11] = [
    ".",
    "-type",
    "d",
    "!",
    "-perm",
    "-700",
    "-exec",
    "/bin/chmod",
    "700",
    "{}",
    ";",
];

/// Says how much is in the directory it runs in.
pub const DU: &str = "/usr/bin/du";

/// Has [`DU`] print one number, in blocks of 1024 bytes, and then the directory.
pub const COUNT_ALL: [&str; 2] = ["-sk", "."];

pub const KILL: &str = "/bin/kill";

/// Has [`KILL`] end every process that it may: all that run under the id that it runs under itself,
/// if that is not root. It fails if there are none.
pub const KILL_ALL: [&str; 2] = ["-KILL", "-1"];

/// What GitHub's runner is configured with, and the directory it was unpacked into.
pub const CONFIGURE: &str = "config.sh";

/// What GitHub's runner is started with, from the same directory. It goes on for as long as the
/// runner does, also while the runner updates itself.
pub const RUN: &str = "run.sh";

/// The runner's settings and its credentials: its registration on this machine. Its
/// configuration script writes the credentials first, right after GitHub has registered it.
pub const LOCAL_REGISTRATION: [&str; 2] = [".credentials", ".runner"];
