//! The files of the daemon's own log (DMN-82).
//!
//! The system opens the log and hands it to the daemon as its standard output and standard error. So
//! the daemon alone can begin a new file: after a rename by anybody else it would go on writing to the
//! old one.
//!
//! Only root can change the directory that the log is in, which whoever installs the daemon makes sure
//! of.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind};
use std::os::fd::AsFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::stdio::{dup2_stderr, dup2_stdout};

/// How many files are kept, with the one that is being written.
const FILES: u32 = 5;

/// What the next file is called until it is in its place. One that is found was left by a daemon that
/// ended just then.
const UNFINISHED: &str = "new";

pub struct DaemonLog {
    path: PathBuf,
}

impl DaemonLog {
    /// The log at this place, if the system keeps the daemon's log in a file.
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Goes on in a new file if this process writes its standard error to the log and that has become
    /// this large. Returns whether it did. If it could not, this process goes on in the file that it has.
    ///
    /// Nothing that is written meanwhile is lost: it is in the old file or in the new one.
    pub fn rotate(&self, largest: u64) -> io::Result<bool> {
        let Some(current) = self.written_by(io::stderr())? else {
            return Ok(false);
        };
        if current.len() < largest {
            return Ok(false);
        }
        let has_stdout = self.written_by(io::stdout())?.is_some();
        let next = self.begin_next(current.permissions())?;
        // So that no line of this process is half in one file and half in the other.
        let _stderr = io::stderr().lock();
        dup2_stderr(&next)?;
        if has_stdout {
            dup2_stdout(&next)?;
        }
        Ok(true)
    }

    /// Deletes every file but the one that is being written.
    pub fn delete_older(&self) -> io::Result<()> {
        let older = (1..FILES).map(|age| self.older(age));
        for path in older.chain([self.named(UNFINISHED)]) {
            unless_missing(fs::remove_file(path))?;
        }
        Ok(())
    }

    /// What is known of the log, if this is where the stream goes.
    fn written_by(&self, stream: impl AsFd) -> io::Result<Option<fs::Metadata>> {
        // Not following a link, which is no log of the daemon's.
        let there = match fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            there => there?,
        };
        let stream = File::from(stream.as_fd().try_clone_to_owned()?).metadata()?;
        let is_same = (there.dev(), there.ino()) == (stream.dev(), stream.ino());
        Ok((is_same && there.is_file()).then_some(there))
    }

    /// Makes room, and puts a new file in the log's place. All that is likely to fail comes before
    /// anything is moved.
    fn begin_next(&self, permissions: Permissions) -> io::Result<File> {
        let unfinished = self.named(UNFINISHED);
        unless_missing(fs::remove_file(&unfinished))?;
        let mut options = OpenOptions::new();
        options.append(true).create_new(true).mode(0o600);
        let next = options.open(&unfinished)?;
        // The same people can read it.
        next.set_permissions(Permissions::from_mode(permissions.mode() & 0o777))?;
        for age in (1..FILES - 1).rev() {
            unless_missing(fs::rename(self.older(age), self.older(age + 1)))?;
        }
        fs::rename(&self.path, self.older(1))?;
        if let Err(error) = fs::rename(&unfinished, &self.path) {
            fs::rename(self.older(1), &self.path)?;
            return Err(error);
        }
        Ok(next)
    }

    fn older(&self, age: u32) -> PathBuf {
        self.named(&age.to_string())
    }

    fn named(&self, ending: &str) -> PathBuf {
        let mut path = OsString::from(&self.path);
        path.push(".");
        path.push(ending);
        path.into()
    }
}

fn unless_missing(done: io::Result<()>) -> io::Result<()> {
    match done {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};

    use tempfile::TempDir;

    use super::*;

    /// Tells the process that a test starts which log is its own.
    const LOG: &str = "FARTLEK_TEST_DAEMON_LOG";
    const LINES: usize = 2000;
    const WRITERS: usize = 4;

    fn log() -> (TempDir, DaemonLog) {
        let dir = tempfile::tempdir().unwrap();
        let log = DaemonLog::at(dir.path().join("daemon.log"));
        (dir, log)
    }

    /// Runs one of these tests again, as a process of its own whose standard error is this file: the
    /// process that runs the tests has only one, and all of them share it.
    fn run_again(test: &str, log: &DaemonLog, stderr: &Path) {
        let mut options = OpenOptions::new();
        let stderr = options.append(true).create(true).open(stderr).unwrap();
        let ended = Command::new(std::env::current_exe().unwrap())
            .args([&format!("daemon_log::tests::{test}"), "--exact"])
            .env(LOG, log.path())
            .stdout(Stdio::null())
            .stderr(stderr)
            .status();
        assert!(ended.unwrap().success());
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    fn names(dir: &TempDir) -> Vec<String> {
        let names = fs::read_dir(dir.path()).unwrap();
        let mut names: Vec<_> = names
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn dmn_82_no_line_is_lost_or_split_while_the_files_change() {
        if let Some(path) = std::env::var_os(LOG) {
            let log = DaemonLog::at(path.into());
            return std::thread::scope(|scope| {
                let writers: Vec<_> = (0..WRITERS)
                    .map(|writer| {
                        scope.spawn(move || {
                            for line in 0..LINES {
                                let text = format!("{writer} {line} is whole\n");
                                io::stderr().write_all(text.as_bytes()).unwrap();
                            }
                        })
                    })
                    .collect();
                // As many as there are older files, so that none is deleted here.
                let mut rotated = 0;
                while rotated < FILES - 1 {
                    let all_written = writers.iter().all(|writer| writer.is_finished());
                    rotated += u32::from(log.rotate(1).unwrap());
                    if all_written {
                        // It has nothing in it any more, unless these end before the first change.
                        break;
                    }
                }
                assert!(rotated > 0);
            });
        }
        let (dir, log) = log();
        run_again(
            "dmn_82_no_line_is_lost_or_split_while_the_files_change",
            &log,
            log.path(),
        );
        let files = (1..FILES).rev().map(|age| log.older(age));
        let all: String = files.map(|path| read(&path)).collect();
        assert_ne!(all, "", "{:?}", names(&dir));
        let all = all + &read(log.path());
        for writer in 0..WRITERS {
            let start = format!("{writer} ");
            let found: Vec<_> = all
                .lines()
                .filter(|line| line.starts_with(&start))
                .collect();
            let expected: Vec<_> = (0..LINES)
                .map(|line| format!("{writer} {line} is whole"))
                .collect();
            assert_eq!(found, expected);
        }
        assert_eq!(all.lines().count(), WRITERS * LINES);
    }

    #[test]
    fn dmn_82_the_five_newest_files_are_kept_and_the_same_people_can_read_them() {
        if let Some(path) = std::env::var_os(LOG) {
            let log = DaemonLog::at(path.into());
            for number in 1..=7 {
                io::stderr()
                    .write_all(format!("{number}\n").as_bytes())
                    .unwrap();
                // Not before it is as large as this.
                assert!(!log.rotate(3).unwrap());
                assert!(log.rotate(2).unwrap());
            }
            io::stderr().write_all(b"8\n").unwrap();
            return;
        }
        let (dir, log) = log();
        fs::write(log.path(), "").unwrap();
        fs::set_permissions(log.path(), Permissions::from_mode(0o640)).unwrap();
        // One that a daemon has left that ended in the middle of this.
        fs::write(log.named(UNFINISHED), "left").unwrap();
        run_again(
            "dmn_82_the_five_newest_files_are_kept_and_the_same_people_can_read_them",
            &log,
            log.path(),
        );
        let files = [
            ("daemon.log", "8\n"),
            ("daemon.log.1", "7\n"),
            ("daemon.log.2", "6\n"),
            ("daemon.log.3", "5\n"),
            ("daemon.log.4", "4\n"),
        ];
        assert_eq!(names(&dir), files.map(|(name, _)| name));
        for (name, text) in files {
            let path = dir.path().join(name);
            assert_eq!(read(&path), text);
            assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o640);
        }
        log.delete_older().unwrap();
        assert_eq!(names(&dir), ["daemon.log"]);
        log.delete_older().unwrap();
    }

    #[test]
    fn dmn_82_a_file_that_somebody_sent_the_output_to_is_left_alone() {
        if let Some(path) = std::env::var_os(LOG) {
            let log = DaemonLog::at(path.into());
            io::stderr().write_all(b"mine\n").unwrap();
            assert!(!log.rotate(1).unwrap());
            return;
        }
        let test = "dmn_82_a_file_that_somebody_sent_the_output_to_is_left_alone";
        let (dir, log) = log();
        let mine = dir.path().join("mine");
        run_again(test, &log, &mine);
        assert_eq!(names(&dir), ["mine"]);
        // Also beside the log of a service, and with a link to it in the log's place.
        fs::write(log.path(), "theirs\n").unwrap();
        run_again(test, &log, &mine);
        fs::remove_file(log.path()).unwrap();
        std::os::unix::fs::symlink(&mine, log.path()).unwrap();
        run_again(test, &log, &mine);
        assert_eq!(names(&dir), ["daemon.log", "mine"]);
        assert_eq!(read(&mine), "mine\n".repeat(3));
    }

    #[test]
    fn dmn_82_if_it_cannot_be_done_the_daemon_goes_on_in_the_file_it_has() {
        if let Some(path) = std::env::var_os(LOG) {
            let log = DaemonLog::at(path.into());
            log.rotate(0).unwrap_err();
            io::stderr().write_all(b"goes on\n").unwrap();
            return;
        }
        let (dir, log) = log();
        // Root can do anything to a directory, but not remove one as if it were a file.
        fs::create_dir(log.named(UNFINISHED)).unwrap();
        run_again(
            "dmn_82_if_it_cannot_be_done_the_daemon_goes_on_in_the_file_it_has",
            &log,
            log.path(),
        );
        assert_eq!(names(&dir), ["daemon.log", "daemon.log.new"]);
        assert_eq!(read(log.path()), "goes on\n");
    }
}
