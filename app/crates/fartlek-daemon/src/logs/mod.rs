//! Runners' logs (RUN-70 to RUN-73). `fartlek-core/src/runner/log.rs` says what one looks like.
//!
//! The shim writes a runner's log, so it goes on while no daemon runs (DMN-6). Jobs run as the
//! same account as the shim and can write to the files too. So root keeps the directory, where
//! nobody else can create, rename or delete anything, and only ever reads what is in the files.

use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fartlek_core::runner::RunnerName;
use fartlek_core::runner::log::{HEADER, file_name, file_names, read_header};
use fartlek_platform::Directories;
use rustix::fs::OFlags;

use crate::Error;
use crate::files::own_directory;

mod reader;
mod stream;
mod writer;

pub use reader::{AT_ONCE, Next, Reader, piece};
pub use stream::{Wanted, read_log};
pub use writer::Writer;

/// Accounts may pass through to the files that are theirs, and nothing more.
const MODE: u32 = 0o711;

/// Makes sure that the shim can write a log in this directory when it runs as this user, and that
/// neither it nor a job can do anything else there. What is in the log stays. The runner has no
/// service at the moment, and the directory that the logs are in has been made.
pub async fn prepare(directories: &dyn Directories, log: &Path, user: &str) -> Result<(), Error> {
    own_directory(log, MODE)?;
    for name in file_names() {
        directories.give_file(&log.join(name), user).await?;
    }
    Ok(())
}

/// The file for what the service manager catches: what the shim says when it cannot write the log. The
/// runner's own output never gets here. It is not with the log (STO-27).
pub fn caught(services: &Path, name: &RunnerName) -> PathBuf {
    services.join(format!("{name}.log"))
}

/// Makes sure that this file is there, and empty, for a service that runs as this user. It begins again
/// with every start, so that it never gets large. launchd opens it with the rights of the account, which
/// cannot make a file there.
pub async fn prepare_caught(
    directories: &dyn Directories,
    services: &Path,
    name: &RunnerName,
    user: &str,
) -> Result<(), Error> {
    own_directory(services, MODE)?;
    let caught = caught(services, name);
    remove_caught(services, name)
        .map_err(|error| Error::failed(format!("empty {caught:?}"), error))?;
    Ok(directories.give_file(&caught, user).await?)
}

/// Deletes it, if it is there. Only root can put anything into that directory.
pub fn remove_caught(services: &Path, name: &RunnerName) -> io::Result<()> {
    match fs::remove_file(caught(services, name)) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

/// Deletes a log that nothing writes to any more, if it is there. The account may write into its
/// files, but only root into the directory, so nothing here can be a link that somebody planted.
/// Even so, this deletes names in that one directory, and never looks at what they lead to.
pub fn remove(log: &Path) -> io::Result<()> {
    match fs::symlink_metadata(log) {
        Ok(found) if found.is_dir() => {}
        Ok(_) => return Err(io::Error::other("it is not a directory")),
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    for entry in fs::read_dir(log)? {
        fs::remove_file(entry?.path())?;
    }
    fs::remove_dir(log)
}

/// How a log writes down a moment. One before 1970 is as early as it gets.
pub fn milliseconds(moment: SystemTime) -> u64 {
    let since = moment.duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
}

/// Opens the file that this number belongs in, whatever is in it now. It is never created here,
/// and a link is not followed.
fn open(log: &Path, number: u64, options: &mut OpenOptions) -> io::Result<File> {
    // Without waiting for the other side of a pipe, if that is what it is.
    let flags = OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let options = options.read(true).custom_flags(flags.bits().cast_signed());
    let file = options.open(log.join(file_name(number)))?;
    if file.metadata()?.is_file() {
        Ok(file)
    } else {
        Err(io::Error::other("it is not a file"))
    }
}

/// The number that a file has now. `None` if it has not been used, or is being begun.
fn number_of(file: &File) -> io::Result<Option<u64>> {
    let mut start = [0; HEADER];
    match file.read_exact_at(&mut start, 0) {
        Ok(()) => Ok(read_header(&start)),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(None),
        Err(error) => Err(error),
    }
}
