//! Reads a log while the shim writes it.
//!
//! The reader keeps nothing open and nothing in memory but where it is, so any number of them, as
//! slow as they like, are no matter to the shim. It relies on two things that the writer does: a
//! file has all it will ever have before the next one is begun, and the number of a file is gone
//! before anything else in it is.

use std::fs::{File, OpenOptions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::FileExt;
use std::path::PathBuf;

use fartlek_core::runner::log::{FILES, HEADER, LARGEST_FILE, LONGEST_RECORD, Piece, Position};

use super::{number_of, open};

/// How much is read at once. A line of a file always fits, unless no shim wrote it.
pub const AT_ONCE: usize = 64 * 1024;
const _: () = assert!(AT_ONCE > LONGEST_RECORD);

/// What is behind this in a file was not written by a shim, and is not read. A job can make a file
/// of any size, with nothing in it, and nobody would ever get to its end.
const READ_UP_TO: u64 = LARGEST_FILE + LONGEST_RECORD as u64;

/// What came next in a log.
#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    /// These lines of a file, each with its line feed. The position is behind them.
    Lines(Vec<u8>),
    /// What came next was deleted. The position is at the oldest that is left.
    Missed,
    /// There is nothing yet.
    Nothing,
}

#[derive(Clone)]
pub struct Reader {
    log: PathBuf,
    /// What the shim does between two steps of the reader.
    #[cfg(test)]
    meanwhile: Option<tests::Meanwhile>,
}

impl Reader {
    /// There may be no log in this directory yet.
    pub fn new(log: PathBuf) -> Self {
        Self {
            log,
            #[cfg(test)]
            meanwhile: None,
        }
    }

    /// Stands wherever something that the shim does could make a difference. Only tests do
    /// anything here.
    fn meanwhile(&self) {
        #[cfg(test)]
        if let Some(meanwhile) = &self.meanwhile {
            meanwhile.lock().unwrap()();
        }
    }

    /// The beginning of the oldest that there is.
    pub fn oldest(&self) -> io::Result<Position> {
        let oldest = self.numbers()?.into_iter().min();
        Ok(Position::beginning_of(oldest.unwrap_or(1)))
    }

    /// Behind the last that there is.
    pub fn end(&self) -> io::Result<Position> {
        let Some(number) = self.numbers()?.into_iter().max() else {
            return Ok(Position::beginning_of(1));
        };
        let length = match self.file(number)? {
            Some(file) => file.metadata()?.len(),
            None => 0,
        };
        Ok(Position {
            number,
            offset: length.clamp(HEADER as u64, READ_UP_TO),
        })
    }

    /// Where to start, to get the lines from this time on, in milliseconds since 1970, and of those
    /// the last so many.
    pub fn start(&self, since: Option<u64>, lines: Option<u64>) -> io::Result<Position> {
        let oldest = self.oldest()?;
        let end = self.end()?;
        let from = match since {
            None => oldest,
            Some(since) => self.find(oldest, end, |time| time >= since)?.unwrap_or(end),
        };
        let Some(lines) = lines else {
            return Ok(from);
        };
        let mut all: u64 = 0;
        self.find(from, end, |_| {
            all += 1;
            false
        })?;
        let Some(mut skipped) = all.checked_sub(lines) else {
            return Ok(from);
        };
        let found = self.find(from, end, |_| {
            let is_first = skipped == 0;
            skipped = skipped.saturating_sub(1);
            is_first
        })?;
        Ok(found.unwrap_or(end))
    }

    /// Finds the first line between these two that is the one, by its time.
    fn find(
        &self,
        mut at: Position,
        end: Position,
        mut is_it: impl FnMut(u64) -> bool,
    ) -> io::Result<Option<Position>> {
        // Of a line whose beginning is deleted, the rest counts as one.
        let mut begins = true;
        while at < end {
            let lines = match self.next(&mut at)? {
                Next::Lines(lines) => lines,
                Next::Missed => {
                    begins = true;
                    continue;
                }
                Next::Nothing => break,
            };
            let mut here = Position {
                offset: at.offset - lines.len() as u64,
                ..at
            };
            for line in lines.split_inclusive(|c| *c == b'\n') {
                if let Some(piece) = piece(line) {
                    if begins && here < end && is_it(piece.time) {
                        return Ok(Some(here));
                    }
                    begins = piece.ends_line;
                }
                here.offset += line.len() as u64;
            }
        }
        Ok(None)
    }

    /// Reads on from here, and moves on.
    pub fn next(&self, at: &mut Position) -> io::Result<Next> {
        loop {
            // Asked first. If it was finished before it is read, nothing comes after what is read.
            let is_finished = self.file(at.number + 1)?.is_some();
            self.meanwhile();
            let Some(mut read) = self.read(*at)? else {
                self.meanwhile();
                return Ok(match self.after(at.number)? {
                    Some(oldest) => {
                        *at = Position::beginning_of(oldest);
                        Next::Missed
                    }
                    None => Next::Nothing,
                });
            };
            if let Some(last) = read.iter().rposition(|c| *c == b'\n') {
                read.truncate(last + 1);
                at.offset += read.len() as u64;
                return Ok(Next::Lines(read));
            }
            if read.len() == AT_ONCE {
                // No shim wrote this.
                at.offset += AT_ONCE as u64;
            } else if is_finished {
                *at = Position::beginning_of(at.number + 1);
            } else {
                self.meanwhile();
                // The shim leaves no number out. If one is missing, a job has made up a number, and
                // the shim went on from that.
                return Ok(match self.after(at.number)? {
                    Some(next) if next > at.number + 1 => {
                        *at = Position::beginning_of(next);
                        Next::Missed
                    }
                    // If this is part of a line, the rest is being written.
                    _ => Next::Nothing,
                });
            }
        }
    }

    /// The number of the oldest file that is newer than this one.
    fn after(&self, number: u64) -> io::Result<Option<u64>> {
        let numbers = self.numbers()?.into_iter();
        Ok(numbers.filter(|found| *found > number).min())
    }

    /// What is in the file from here on, but not more than [`AT_ONCE`]. `None` if the file is not
    /// there any more, or not yet.
    fn read(&self, at: Position) -> io::Result<Option<Vec<u8>>> {
        let Some(file) = self.file(at.number)? else {
            return Ok(None);
        };
        self.meanwhile();
        let most = READ_UP_TO.saturating_sub(at.offset).min(AT_ONCE as u64);
        let mut read = vec![0; most as usize];
        let mut length = 0;
        while length < read.len() {
            match file.read_at(&mut read[length..], at.offset + length as u64) {
                Ok(0) => break,
                Ok(more) => length += more,
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        read.truncate(length);
        self.meanwhile();
        // While it was read, the shim may have begun another in its place.
        let is_same = number_of(&file)? == Some(at.number);
        Ok(is_same.then_some(read))
    }

    /// The file with this number, if there is one.
    fn file(&self, number: u64) -> io::Result<Option<File>> {
        match open(&self.log, number, &mut OpenOptions::new()) {
            Ok(file) => Ok((number_of(&file)? == Some(number)).then_some(file)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The numbers of the files there are.
    fn numbers(&self) -> io::Result<Vec<u64>> {
        let mut numbers = vec![];
        for place in 0..FILES {
            let file = match open(&self.log, place, &mut OpenOptions::new()) {
                Ok(file) => file,
                Err(error) if error.kind() == ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            // One with a number that does not belong here was not written by a shim.
            numbers.extend(number_of(&file)?.filter(|number| number % FILES == place));
        }
        Ok(numbers)
    }
}

/// Reads one line of a file, with its line feed. What no shim wrote is left out.
pub fn piece(line: &[u8]) -> Option<Piece<'_>> {
    Piece::read(line.strip_suffix(b"\n")?)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, UNIX_EPOCH};

    use fartlek_core::runner::log::{file_name, file_names, header};
    use tempfile::TempDir;

    use super::super::Writer;
    use super::*;

    pub type Meanwhile = Arc<Mutex<dyn FnMut() + Send>>;

    struct Log {
        dir: TempDir,
        writer: Writer,
        reader: Reader,
    }

    /// One whose files are full after three lines like `line01`, if its time has two digits at most.
    fn log() -> Log {
        let dir = tempfile::tempdir().unwrap();
        for name in file_names() {
            fs::write(dir.path().join(name), "").unwrap();
        }
        let writer = Writer::with_largest(dir.path(), HEADER as u64 + 36).unwrap();
        let reader = Reader::new(dir.path().to_owned());
        Log {
            dir,
            writer,
            reader,
        }
    }

    impl Log {
        /// Writes lines, each at the time that is its number.
        fn write(&mut self, lines: std::ops::Range<u64>) {
            for line in lines {
                let time = UNIX_EPOCH + Duration::from_millis(line);
                self.writer
                    .take(format!("line{line:02}\n").as_bytes(), time);
            }
        }

        /// The numbers of the lines from here on, and how often something was missing.
        fn read(&self, at: &mut Position) -> (Vec<u64>, usize) {
            let (mut lines, mut missed) = (vec![], 0);
            loop {
                match self.reader.next(at).unwrap() {
                    Next::Lines(read) => {
                        let read = read.split_inclusive(|c| *c == b'\n');
                        lines.extend(read.map(|line| piece(line).unwrap().time));
                    }
                    Next::Missed => missed += 1,
                    Next::Nothing => return (lines, missed),
                }
            }
        }

        fn from(&self, since: Option<u64>, lines: Option<u64>) -> Vec<u64> {
            let mut at = self.reader.start(since, lines).unwrap();
            self.read(&mut at).0
        }
    }

    #[test]
    fn run_71_a_reader_that_keeps_up_gets_every_line_once_across_files() {
        let mut log = log();
        let mut at = log.reader.oldest().unwrap();
        assert_eq!(log.read(&mut at), (vec![], 0));
        let mut got = vec![];
        // In steps that end in the middle of a file, at its end, and after it.
        for line in (0..99).step_by(7) {
            log.write(line..line + 7);
            let (lines, missed) = log.read(&mut at);
            assert_eq!(missed, 0);
            got.extend(lines);
        }
        assert_eq!(got, (0..105).collect::<Vec<_>>());
    }

    #[test]
    fn run_71_run_77_dmn_51_a_reader_that_falls_behind_is_told_and_goes_on_with_the_oldest() {
        let mut log = log();
        log.write(0..2);
        let mut at = log.reader.oldest().unwrap();
        assert_eq!(log.read(&mut at), (vec![0, 1], 0));
        log.write(2..30);
        // Ten files were begun, and the last five are there.
        assert_eq!(log.read(&mut at), ((15..30).collect(), 1));
        // One that has not begun to read starts with the oldest, and nothing is missing for it.
        let mut at = log.reader.oldest().unwrap();
        assert_eq!(log.read(&mut at).1, 0);
    }

    #[test]
    fn run_71_since_and_lines_choose_where_to_start() {
        let mut log = log();
        assert!(log.from(Some(3), Some(3)).is_empty());
        log.write(0..13);
        let all: Vec<_> = (0..13).collect();
        assert_eq!(log.from(None, None), all);
        for since in 0..=13 {
            assert_eq!(log.from(Some(since), None), all[since as usize..]);
            for lines in 0..=14 {
                let first = since.max(13_u64.saturating_sub(lines)) as usize;
                let from = log.from(Some(since), Some(lines));
                assert_eq!(from, all[first..], "since {since}, {lines} lines");
            }
        }
        assert_eq!(log.from(None, Some(u64::MAX)), all);
        // What comes later is there for one that starts at the end.
        let mut at = log.reader.start(None, Some(0)).unwrap();
        log.write(13..15);
        assert_eq!(log.read(&mut at).0, [13, 14]);
    }

    #[test]
    fn run_71_a_line_in_pieces_is_one_line() {
        let mut log = log();
        let time = |time| UNIX_EPOCH + Duration::from_millis(time);
        log.writer.take(b"a\nb", time(1));
        log.writer.pause(time(2));
        log.writer.take(b"b", time(3));
        log.writer.pause(time(3));
        log.writer.take(b"b\nc\nd", time(4));
        log.writer.pause(time(5));
        assert_eq!(log.from(None, Some(3)), [2, 3, 4, 4, 5]);
        assert_eq!(log.from(None, Some(1)), [5]);
        // It does not start in the middle of one.
        assert_eq!(log.from(Some(3), None), [4, 5]);
    }

    /// The shim writes any number of lines at any moment, so files are finished, begun and emptied
    /// between any two steps of the reader. With more steps between two writes, the reader is at the
    /// end of what there is when the next one comes.
    #[test]
    fn run_71_nothing_is_lost_or_mixed_up_while_the_log_is_written() {
        for lines in [1, 2, 4, 14, 16] {
            for every in [1, 5, 8] {
                for first in 0..12 {
                    read_meanwhile(lines, every, first);
                }
            }
        }
    }

    /// Reads a log to which so many lines are added at every so many steps, from the first of them.
    fn read_meanwhile(at_once: u64, every: usize, first: usize) {
        const LINES: u64 = 99;
        let how = format!("{at_once} lines every {every} steps from {first}");
        let mut log = log();
        log.write(0..3);
        let mut at = log.reader.oldest().unwrap();
        let mut reader = log.reader.clone();
        let (mut steps, mut written) = (0, 3);
        let meanwhile = move || {
            if steps >= first && (steps - first).is_multiple_of(every) {
                let until = (written + at_once).min(LINES);
                log.write(written..until);
                written = until;
            }
            steps += 1;
        };
        reader.meanwhile = Some(Arc::new(Mutex::new(meanwhile)));

        let mut expected = 0;
        let mut missed = false;
        while expected < LINES {
            let lines = match reader.next(&mut at).unwrap() {
                Next::Lines(lines) => lines,
                Next::Missed => {
                    missed = true;
                    continue;
                }
                Next::Nothing => continue,
            };
            for line in lines.split_inclusive(|c| *c == b'\n') {
                let piece = piece(line).expect("a whole piece");
                let number = piece.time;
                assert_eq!(piece.text, format!("line{number:02}").as_bytes(), "{how}");
                assert!(number >= expected, "{how}: {number} came twice");
                assert!(number == expected || missed, "{how}: {expected} is missing");
                missed = false;
                expected = number + 1;
            }
        }
    }

    #[test]
    fn run_70_nobody_reads_for_ever_in_a_file_that_a_job_made_huge() {
        let mut log = log();
        log.write(0..1);
        let mut at = log.reader.oldest().unwrap();
        let file = fs::OpenOptions::new()
            .append(true)
            .open(log.dir.path().join(file_name(1)));
        file.unwrap().set_len(1 << 40).unwrap();
        let end = log.reader.end().unwrap();
        assert_eq!(end.offset, READ_UP_TO);
        assert_eq!(log.read(&mut at), (vec![0], 0));
        assert!(at <= end);
    }

    /// The daemon reads as root, so a link could show anyone anything.
    #[test]
    fn run_70_a_link_or_a_pipe_in_the_place_of_a_file_is_not_read() {
        let secret = tempfile::NamedTempFile::new().unwrap();
        fs::write(&secret, format!("{}1 F secret\n", header(5))).unwrap();
        let log = log();
        let file = log.dir.path().join(file_name(5));
        fs::remove_file(&file).unwrap();
        symlink(&secret, &file).unwrap();
        let mut at = Position::beginning_of(5);
        assert!(log.reader.next(&mut at).is_err());
        assert!(log.reader.oldest().is_err());
        assert!(log.reader.end().is_err());

        fs::remove_file(&file).unwrap();
        let mode = rustix::fs::Mode::from_raw_mode(0o600);
        rustix::fs::mkfifoat(rustix::fs::CWD, &file, mode).unwrap();
        // It does not wait for somebody to write into it either.
        assert!(log.reader.next(&mut at).is_err());
    }

    /// A job may write anything into the files of its own runner's log.
    #[test]
    fn run_72_what_no_shim_wrote_is_left_out_and_holds_up_nothing() {
        let mut log = log();
        log.write(0..2);
        let file = log.dir.path().join(file_name(1));
        let long = "x".repeat(AT_ONCE * 2 + 5);
        let mut nonsense = fs::read(&file).unwrap();
        nonsense.extend_from_slice(format!("nonsense\n\n{long}\n9 F good\n").as_bytes());
        fs::write(&file, nonsense).unwrap();
        fs::write(log.dir.path().join(file_name(4)), header(u64::MAX / 2)).unwrap();
        let mut at = log.reader.oldest().unwrap();
        let mut times = vec![];
        while let Next::Lines(lines) = log.reader.next(&mut at).unwrap() {
            let lines = lines.split_inclusive(|c| *c == b'\n');
            times.extend(lines.filter_map(piece).map(|piece| piece.time));
        }
        assert_eq!(times, [0, 1, 9]);
    }
}
