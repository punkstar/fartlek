//! What the shim does with what the runner prints.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use fartlek_core::runner::log::{
    Cutter, FILES, HEADER, LARGEST_FILE, LONGEST_RECORD, Piece, header,
};

use super::{number_of, open};

/// A log that is being written. There is one writer at a time, because a runner has one service.
///
/// Whatever goes wrong with a file, the writer takes what the runner prints: a runner that nobody
/// reads from would stop in the middle of its job.
pub struct Writer {
    cutter: Cutter,
    files: Files,
    /// Whether it has been said that something could not be written.
    complained: bool,
}

impl Writer {
    /// Goes on with the log in this directory. Its files have to be there.
    pub fn open(log: &Path) -> io::Result<Self> {
        Self::with_largest(log, LARGEST_FILE)
    }

    pub(super) fn with_largest(log: &Path, largest: u64) -> io::Result<Self> {
        let (files, open_line) = Files::open(log, largest)?;
        let cutter = match open_line {
            true => Cutter::after_open_line(),
            false => Cutter::default(),
        };
        let mut writer = Self {
            cutter,
            files,
            complained: false,
        };
        // Whoever printed the beginning of that line is gone.
        writer.finish(SystemTime::now());
        Ok(writer)
    }

    /// Takes in what the runner has printed.
    pub fn take(&mut self, printed: &[u8], now: SystemTime) {
        self.write(now, |cutter, keep| cutter.push(printed, keep));
    }

    /// Whether there is something of a line that has not ended, and that nobody can see yet.
    pub fn holds(&self) -> bool {
        self.cutter.holds()
    }

    /// The runner has printed nothing for a moment.
    pub fn pause(&mut self, now: SystemTime) {
        self.write(now, |cutter, keep| cutter.pause(keep));
    }

    /// The runner has ended.
    pub fn finish(&mut self, now: SystemTime) {
        self.write(now, |cutter, keep| cutter.finish(keep));
    }

    fn write(
        &mut self,
        now: SystemTime,
        cut: impl FnOnce(&mut Cutter, &mut dyn FnMut(bool, &[u8])),
    ) {
        let time = now.duration_since(UNIX_EPOCH).unwrap_or_default();
        let time = u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
        let mut result = Ok(());
        let files = &mut self.files;
        cut(&mut self.cutter, &mut |ends_line, text| {
            let piece = Piece {
                time,
                ends_line,
                text,
            };
            let added = files.add(&piece);
            if result.is_ok() {
                result = added;
            }
        });
        match result.and(self.files.flush()) {
            Ok(()) => self.complained = false,
            Err(error) if !self.complained => {
                self.complained = true;
                // There is nowhere left to say that this failed.
                let _ = writeln!(
                    io::stderr(),
                    "Some of what the runner prints is missing from its log: {error}"
                );
            }
            Err(_) => {}
        }
    }
}

struct Files {
    log: PathBuf,
    largest: u64,
    /// The one that is being written, and its number and length.
    file: File,
    number: u64,
    length: u64,
    /// What is to be written to it next.
    waiting: Vec<u8>,
    /// Whether it ends in the middle of a line.
    torn: bool,
}

impl Files {
    /// Also returns whether the last line that is in the log has no end.
    fn open(log: &Path, largest: u64) -> io::Result<(Self, bool)> {
        let mut newest = None;
        for place in 0..FILES {
            let file = open(log, place, OpenOptions::new().append(true))?;
            // One with a number that does not belong here was not written by a shim.
            let number = number_of(&file)?.filter(|number| number % FILES == place);
            if number > newest.as_ref().map(|(number, _)| *number) {
                newest = number.map(|number| (number, file));
            }
        }
        let (number, file) = match newest {
            Some(newest) => newest,
            None => (1, begin(log, 1)?),
        };
        let mut files = Self {
            log: log.to_owned(),
            largest,
            length: file.metadata()?.len(),
            file,
            number,
            waiting: vec![],
            torn: false,
        };
        let open_line = files.look_at_end()?;
        Ok((files, open_line))
    }

    /// Finds out how the last writer left the file.
    fn look_at_end(&mut self) -> io::Result<bool> {
        let start = self.length.saturating_sub(LONGEST_RECORD as u64);
        let start = start.max(HEADER as u64);
        let mut end = vec![0; self.length.saturating_sub(start) as usize];
        self.file.read_exact_at(&mut end, start)?;
        let Some((last, before)) = end.split_last() else {
            return Ok(false);
        };
        if *last != b'\n' {
            self.torn = true;
            return Ok(false);
        }
        let line = before.rsplit(|c| *c == b'\n').next().and_then(Piece::read);
        Ok(line.is_some_and(|piece| !piece.ends_line))
    }

    fn add(&mut self, piece: &Piece<'_>) -> io::Result<()> {
        let before = self.waiting.len();
        piece.write(&mut self.waiting);
        if self.length + self.waiting.len() as u64 <= self.largest {
            return Ok(());
        }
        // This one goes into the next file.
        let piece = self.waiting.split_off(before);
        let flushed = self.flush();
        self.begin_next()?;
        self.waiting = piece;
        flushed
    }

    /// Everything that is waiting is written at once. If that does not work it is lost.
    fn flush(&mut self) -> io::Result<()> {
        if self.waiting.is_empty() {
            return Ok(());
        }
        let mut waiting = std::mem::take(&mut self.waiting);
        if self.torn {
            waiting.insert(0, b'\n');
        }
        let written = self.file.write_all(&waiting);
        match written {
            Ok(()) => {
                self.length += waiting.len() as u64;
                self.torn = false;
            }
            Err(_) => {
                self.length = self.file.metadata()?.len();
                self.torn = true;
            }
        }
        waiting.clear();
        self.waiting = waiting;
        written
    }

    /// Only once everything is in the current file: whoever reads this one's number knows that
    /// nothing more comes in the one before.
    fn begin_next(&mut self) -> io::Result<()> {
        let number = self.number + 1;
        self.file = begin(&self.log, number)?;
        self.number = number;
        self.length = HEADER as u64;
        self.torn = false;
        Ok(())
    }
}

/// Empties the oldest file, and makes it the one with this number.
fn begin(log: &Path, number: u64) -> io::Result<File> {
    let mut file = open(log, number, OpenOptions::new().append(true))?;
    file.set_len(0)?;
    file.write_all(header(number).as_bytes())?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::time::Duration;

    use fartlek_core::runner::log::{file_name, file_names, read_header};

    use super::*;

    fn log() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for name in file_names() {
            fs::write(dir.path().join(name), "").unwrap();
        }
        dir
    }

    fn now() -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(7)
    }

    /// The number of each file, and its other lines, oldest first.
    fn files(log: &Path) -> Vec<(u64, Vec<String>)> {
        let read = |name| fs::read(log.join(name)).unwrap();
        let mut files: Vec<_> = file_names()
            .map(read)
            .filter(|file| !file.is_empty())
            .map(|file| {
                let lines = String::from_utf8_lossy(&file[HEADER..]);
                let lines = lines.lines().map(str::to_owned).collect();
                (read_header(&file).unwrap(), lines)
            })
            .collect();
        files.sort();
        files
    }

    #[test]
    fn run_70_the_newest_files_are_kept_and_none_is_too_large() {
        let log = log();
        let largest = HEADER as u64 + 33;
        let mut writer = Writer::with_largest(log.path(), largest).unwrap();
        // Three lines of eleven bytes fit in a file.
        for line in 0..20 {
            writer.take(format!("line{line:02}\n").as_bytes(), now());
            for name in file_names() {
                assert!(fs::metadata(log.path().join(name)).unwrap().len() <= largest);
            }
        }
        let files = files(log.path());
        let numbers: Vec<_> = files.iter().map(|(number, _)| *number).collect();
        assert_eq!(numbers, [3, 4, 5, 6, 7]);
        let lines: Vec<_> = files.into_iter().flat_map(|(_, lines)| lines).collect();
        // Nothing is missing between the oldest and the newest.
        let expected: Vec<_> = (6..20).map(|line| format!("7 F line{line:02}")).collect();
        assert_eq!(lines, expected);
    }

    #[test]
    fn run_70_many_lines_at_once_are_in_files_as_they_would_be_one_by_one() {
        let printed: String = (0..200).map(|line| format!("{line}\n")).collect();
        let [at_once, one_by_one] = [log(), log()];
        let largest = HEADER as u64 + 500;
        let mut writer = Writer::with_largest(at_once.path(), largest).unwrap();
        writer.take(printed.as_bytes(), now());
        let mut writer = Writer::with_largest(one_by_one.path(), largest).unwrap();
        for byte in printed.as_bytes() {
            writer.take(&[*byte], now());
        }
        assert_eq!(files(at_once.path()), files(one_by_one.path()));
        assert!(files(at_once.path()).len() > 2);
    }

    #[test]
    fn run_70_the_next_writer_goes_on_where_the_last_one_was() {
        let log = log();
        let write = |printed: &[u8]| {
            let mut writer = Writer::open(log.path()).unwrap();
            writer.take(printed, now());
            writer.pause(now());
        };
        write(b"one\ntwo");
        write(b"three\n");
        let (number, lines) = files(log.path()).pop().unwrap();
        assert_eq!(number, 1);
        // The line that was never finished is not glued to the next one.
        assert_eq!(lines[..2], ["7 F one", "7 P two"]);
        assert!(lines[2].ends_with(" F "), "{lines:?}");
        assert_eq!(lines[3..], ["7 F three"]);
        // One that was killed, or ran out of space, in the middle of writing.
        let file = log.path().join(file_name(1));
        let whole = fs::read(&file).unwrap();
        fs::write(&file, &whole[..whole.len() - 4]).unwrap();
        write(b"four\n");
        let (_, lines) = files(log.path()).pop().unwrap();
        assert_eq!(lines[3..], ["7 F th", "7 F four"]);
    }

    /// Nobody can put a link here, because the directory is root's. If one is here all the same,
    /// it leads nowhere.
    #[test]
    fn run_70_a_link_in_the_place_of_a_file_is_not_followed() {
        let log = log();
        let victim = log.path().join("victim");
        fs::write(&victim, "precious").unwrap();
        for number in 0..FILES {
            let file = log.path().join(file_name(number));
            fs::remove_file(&file).unwrap();
            symlink(&victim, &file).unwrap();
            assert!(Writer::open(log.path()).is_err());
            fs::remove_file(&file).unwrap();
            assert!(Writer::open(log.path()).is_err(), "it creates no file");
            fs::write(&file, "").unwrap();
        }
        assert_eq!(fs::read(&victim).unwrap(), b"precious");
    }

    #[test]
    fn run_70_what_no_shim_wrote_does_not_keep_one_from_writing() {
        let log = log();
        fs::write(log.path().join(file_name(0)), "nonsense".repeat(100)).unwrap();
        // It is not the place of this number.
        fs::write(log.path().join(file_name(2)), header(9)).unwrap();
        let mut writer = Writer::open(log.path()).unwrap();
        writer.take(b"a\n", now());
        let file = fs::read_to_string(log.path().join(file_name(1))).unwrap();
        assert_eq!(file, format!("{}7 F a\n", header(1)));
    }

    /// `/dev/full` takes nothing, as a full disk.
    #[cfg(target_os = "linux")]
    #[test]
    fn run_70_a_full_disk_does_not_stop_the_runner_and_the_log_goes_on_after_it() {
        let log = log();
        let mut writer = Writer::open(log.path()).unwrap();
        writer.take(b"before\n", now());
        let full = OpenOptions::new().write(true).open("/dev/full").unwrap();
        let good = std::mem::replace(&mut writer.files.file, full);
        writer.take(b"lost\n", now());
        assert!(writer.complained);
        writer.files.file = good;
        writer.take(b"after\n", now());
        assert!(!writer.complained);
        let (_, lines) = files(log.path()).pop().unwrap();
        assert_eq!(lines, ["7 F before", "", "7 F after"]);
    }
}
