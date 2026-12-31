//! What a runner's log looks like on disk (RUN-70), and how what a runner prints is cut into it.
//!
//! The shim writes the log and the daemon reads it, at the same time and without telling each
//! other anything. A log is [`FILES`] files that are always there. The runner's account can write
//! to them, and only root can create, rename or delete one, so nobody can put a link in the place
//! of one. That is why a file is not renamed when it is full. Instead the oldest one is emptied and
//! used again.
//!
//! A file begins with its number, which goes up by one with each file that is begun. The rest is
//! one [`Piece`] per line of the file:
//!
//! ```text
//! fartlek-log 00000000000000000007
//! 1798564680123 F 2026-12-29 17:18:00Z: Listening for Jobs
//! ```
//!
//! The first word is when the shim read it, in milliseconds since 1970. After `F` a line of the
//! runner's is finished, and after `P` it goes on in the next piece. The rest is what the runner
//! printed, byte for byte.
//!
//! Jobs run as the same account as the shim, so what is in a file may be anything, and is checked.

/// How many files are kept, with the one that is being written (RUN-70).
pub const FILES: u64 = 5;

/// How large a file gets, in bytes (RUN-70).
pub const LARGEST_FILE: u64 = 10_000_000;

/// The most that is kept in one piece. A longer line is several, so nobody who reads or writes a
/// log has to hold a whole line of any length.
pub const LONGEST_PIECE: usize = 8 * 1024;

/// The most that one line of a file has, with its line feed.
pub const LONGEST_RECORD: usize = LONGEST_PIECE + 15 + 4;

/// How long the first line of a file is, with its line feed.
pub const HEADER: usize = MAGIC.len() + DIGITS + 1;

const MAGIC: &str = "fartlek-log ";
const DIGITS: usize = 20;

/// Far more files than there can ever be. A number above it was made up.
const HIGHEST: u64 = u64::MAX / 2;

/// The end of the year 9999, in milliseconds since 1970. A time after it was made up, and cannot be
/// written down as a date.
pub const LATEST: u64 = 253_402_300_799_999;

/// Tells the shim in which directory the log is. The runner does not get it, and nobody can set a
/// variable that is called this (RUN-4).
pub const LOG_IN: &str = "RUNNER_FARTLEK_LOG";

/// Tells the shim in which directory the runner is, which is not where its service starts (STO-27).
/// Kept from the runner and from people as [`LOG_IN`] is.
pub const RUNNER_IN: &str = "RUNNER_FARTLEK_DIR";

/// The name of the file with this number, in the log's directory.
pub fn file_name(number: u64) -> String {
    format!("runner.{}.log", number % FILES)
}

/// The names of all the files there are.
pub fn file_names() -> impl Iterator<Item = String> {
    (0..FILES).map(file_name)
}

pub fn header(number: u64) -> String {
    format!("{MAGIC}{number:0DIGITS$}\n")
}

/// The number of the file that begins like this. `None` if it is empty, or is no log.
pub fn read_header(start: &[u8]) -> Option<u64> {
    let start = std::str::from_utf8(start.get(..HEADER)?).ok()?;
    let digits = start.strip_prefix(MAGIC)?.strip_suffix('\n')?;
    let number = number(digits)?;
    (1..=HIGHEST).contains(&number).then_some(number)
}

/// Not only `parse`, which would accept a sign.
fn number(digits: &str) -> Option<u64> {
    let plain = digits.bytes().all(|c| c.is_ascii_digit());
    plain.then(|| digits.parse().ok()).flatten()
}

/// A place in a log, between two pieces. Later ones are greater.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Position {
    /// Of the file.
    pub number: u64,
    /// In bytes, from the beginning of the file.
    pub offset: u64,
}

impl Position {
    /// Before the first piece of the file with this number.
    pub fn beginning_of(number: u64) -> Self {
        Self {
            number,
            offset: HEADER as u64,
        }
    }
}

/// Something that a runner printed: a line, or a part of one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece<'a> {
    /// When it was read from the runner, in milliseconds since 1970.
    pub time: u64,
    /// Whether the line ends here. If not, it goes on in the next piece.
    pub ends_line: bool,
    /// Any bytes but a line feed.
    pub text: &'a [u8],
}

impl<'a> Piece<'a> {
    /// Adds it to `file` as one line.
    pub fn write(&self, file: &mut Vec<u8>) {
        let ends = if self.ends_line { 'F' } else { 'P' };
        file.extend_from_slice(format!("{} {ends} ", self.time).as_bytes());
        file.extend_from_slice(self.text);
        file.push(b'\n');
    }

    /// Reads one line of a file, without its line feed. `None` if the shim did not write it like
    /// this.
    pub fn read(line: &'a [u8]) -> Option<Self> {
        let mut words = line.splitn(3, |c| *c == b' ');
        let time = number(std::str::from_utf8(words.next()?).ok()?)?;
        let ends_line = match words.next()? {
            b"F" => true,
            b"P" => false,
            _ => return None,
        };
        let text = words.next()?;
        (text.len() <= LONGEST_PIECE && time <= LATEST).then_some(Self {
            time,
            ends_line,
            text,
        })
    }
}

/// Cuts what a runner prints into pieces.
#[derive(Default)]
pub struct Cutter {
    /// The beginning of a line whose end has not come. Less than [`LONGEST_PIECE`].
    held: Vec<u8>,
    /// Whether the last piece did not end its line.
    open: bool,
}

impl Cutter {
    /// Goes on with a log whose last line has no end.
    pub fn after_open_line() -> Self {
        Self {
            held: vec![],
            open: true,
        }
    }

    /// Takes in what was printed, and gives `keep` every line that is finished, and what there is
    /// of one that gets too long for one piece. `keep` is told whether the piece ends its line.
    pub fn push(&mut self, printed: &[u8], mut keep: impl FnMut(bool, &[u8])) {
        for part in printed.split_inclusive(|c| *c == b'\n') {
            let (mut part, ends) = match part.strip_suffix(b"\n") {
                Some(line) => (line, true),
                None => (part, false),
            };
            while self.held.len() + part.len() > LONGEST_PIECE {
                let (now, later) = part.split_at(LONGEST_PIECE - self.held.len());
                self.held.extend_from_slice(now);
                part = later;
                self.keep_held(&mut keep);
            }
            self.held.extend_from_slice(part);
            if ends {
                keep(true, &self.held);
                self.held.clear();
                self.open = false;
            }
        }
    }

    /// Whether something waits for the end of its line.
    pub fn holds(&self) -> bool {
        whole_characters(&self.held) > 0
    }

    /// Nothing more has come for a while, so what there is of a line should be seen.
    pub fn pause(&mut self, mut keep: impl FnMut(bool, &[u8])) {
        if self.holds() {
            self.keep_held(&mut keep);
        }
    }

    /// Nothing more will come. A line without an end ends here.
    pub fn finish(&mut self, mut keep: impl FnMut(bool, &[u8])) {
        if self.open || !self.held.is_empty() {
            keep(true, &self.held);
            self.held.clear();
            self.open = false;
        }
    }

    /// Leaves a character that is not complete, so that no piece ends within one.
    fn keep_held(&mut self, keep: &mut impl FnMut(bool, &[u8])) {
        let whole = whole_characters(&self.held);
        keep(false, &self.held[..whole]);
        self.held.drain(..whole);
        self.open = true;
    }
}

/// Whether a terminal would do something else with it than show it. The last ones change the order
/// in which text is shown, so that it reads as something that it is not (RUN-76).
pub fn is_active(c: char) -> bool {
    c.is_control() && c != '\t' || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// What a runner printed, as text that is safe to show on a terminal (RUN-76). What would do something
/// there, and what is no text, is spelled out. A tab stays a tab.
pub fn spelled_out(text: &[u8], ends_line: bool) -> String {
    let text = match text.strip_suffix(b"\r") {
        // Only how some programs end their lines.
        Some(line) if ends_line => line,
        _ => text,
    };
    let mut shown = String::with_capacity(text.len());
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            if is_active(c) {
                shown.extend(c.escape_default());
            } else {
                shown.push(c);
            }
        }
        for byte in chunk.invalid() {
            shown.push_str(&format!("\\x{byte:02x}"));
        }
    }
    shown
}

/// How much of this is left without a character at its end that has only begun.
fn whole_characters(text: &[u8]) -> usize {
    let last = text.iter().rev().take(4).position(|c| c & 0xc0 != 0x80);
    let Some(after) = last else {
        return text.len();
    };
    let start = text.len() - after - 1;
    let length = match text[start] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => 1,
    };
    if start + length > text.len() {
        start
    } else {
        text.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Kept = Vec<(bool, Vec<u8>)>;

    fn push(cutter: &mut Cutter, printed: &[u8]) -> Kept {
        let mut kept = vec![];
        cutter.push(printed, |ends, text| kept.push((ends, text.to_vec())));
        kept
    }

    fn finish(cutter: &mut Cutter) -> Kept {
        let mut kept = vec![];
        cutter.finish(|ends, text| kept.push((ends, text.to_vec())));
        kept
    }

    fn pause(cutter: &mut Cutter) -> Kept {
        let mut kept = vec![];
        cutter.pause(|ends, text| kept.push((ends, text.to_vec())));
        kept
    }

    #[test]
    fn run_70_the_numbers_are_the_ones_in_the_spec() {
        let spec = include_str!("../../../../../specs/runners/spec.md");
        let spec = spec.split_whitespace().collect::<Vec<_>>().join(" ");
        let megabytes = LARGEST_FILE / 1_000_000;
        let rule = format!("rotate at {megabytes} MB and the {FILES} newest are kept");
        assert!(spec.contains(&rule), "{rule}");
    }

    #[test]
    fn run_70_a_file_says_which_one_it_is() {
        for number in [1, 7, HIGHEST] {
            let header = header(number);
            assert_eq!(header.len(), HEADER);
            assert_eq!(read_header(header.as_bytes()), Some(number));
            assert_eq!(read_header(&header.as_bytes()[..HEADER - 1]), None);
        }
        for wrong in [header(0), header(u64::MAX), header(1).replace("00", "+0")] {
            assert_eq!(read_header(wrong.as_bytes()), None, "{wrong}");
        }
        assert_eq!(file_names().count(), 5);
        assert_eq!(file_name(7), file_name(12));
    }

    #[test]
    fn run_72_a_piece_is_read_back_as_it_was_written() {
        for text in [&b""[..], b" a  b ", b"\x1b[2J\x00\xff\r", b"5 F 6"] {
            for ends_line in [true, false] {
                let piece = Piece {
                    time: 1_798_564_680_123,
                    ends_line,
                    text,
                };
                let mut file = vec![];
                piece.write(&mut file);
                let line = file.strip_suffix(b"\n").unwrap();
                assert!(!line.contains(&b'\n'));
                assert_eq!(Piece::read(line), Some(piece));
            }
        }
        let long = [b"1 F ".to_vec(), vec![b'a'; LONGEST_PIECE + 1]].concat();
        for wrong in [
            &b""[..],
            b"1",
            b"1 F",
            b"1 X a",
            b"+1 F a",
            b" F a",
            b"253402300800000 F a",
            &long,
        ] {
            assert_eq!(Piece::read(wrong), None);
        }
        let mut longest = vec![];
        let piece = Piece {
            time: LATEST,
            ends_line: true,
            text: &long[4..4 + LONGEST_PIECE],
        };
        piece.write(&mut longest);
        assert_eq!(longest.len(), LONGEST_RECORD);
    }

    #[test]
    fn run_72_lines_are_the_same_however_they_arrive() {
        let printed = "one\n\ntwo √ 日本\r\nthree".as_bytes();
        let expected: Kept = ["one", "", "two √ 日本\r", "three"]
            .map(|line| (true, line.as_bytes().to_vec()))
            .into();
        for size in 1..=printed.len() {
            let mut cutter = Cutter::default();
            let mut kept: Kept = vec![];
            for part in printed.chunks(size) {
                kept.extend(push(&mut cutter, part));
            }
            kept.extend(finish(&mut cutter));
            assert_eq!(kept, expected, "{size} bytes at a time");
            assert!(finish(&mut cutter).is_empty());
        }
    }

    #[test]
    fn run_72_a_long_line_is_cut_and_nothing_of_it_is_lost() {
        // Three bytes each, so a piece would end within one.
        let line = "日".repeat(LONGEST_PIECE);
        let mut cutter = Cutter::default();
        let mut kept = push(&mut cutter, line.as_bytes());
        kept.extend(push(&mut cutter, b"\nnext\n"));
        let (last, long) = kept.split_last().unwrap();
        assert_eq!(*last, (true, b"next".to_vec()));
        let ends: Vec<_> = long.iter().map(|(ends, _)| *ends).collect();
        assert_eq!(ends, [false, false, false, true]);
        for (_, text) in long {
            assert!(text.len() <= LONGEST_PIECE);
            assert!(std::str::from_utf8(text).is_ok());
        }
        let whole: Vec<u8> = long.iter().flat_map(|(_, text)| text.clone()).collect();
        assert_eq!(whole, line.as_bytes());

        // Exactly one piece, and no empty one after it.
        let full = vec![b'a'; LONGEST_PIECE];
        assert!(push(&mut cutter, &full).is_empty());
        assert_eq!(push(&mut cutter, b"\n"), [(true, full)]);
        // Bytes that are no text at all are cut as well.
        let kept = push(&mut cutter, &[0xbf; LONGEST_PIECE * 2 + 1]);
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn run_72_the_beginning_of_a_line_can_be_kept_before_its_end_comes() {
        let mut cutter = Cutter::default();
        assert!(pause(&mut cutter).is_empty());
        // The last one is the beginning of a character.
        assert!(push(&mut cutter, b"50%\xe2").is_empty());
        assert_eq!(pause(&mut cutter), [(false, b"50%".to_vec())]);
        assert!(!cutter.holds(), "nothing that could be shown");
        assert!(pause(&mut cutter).is_empty());
        let end = push(&mut cutter, b"\x88\x9a\n");
        assert_eq!(end, [(true, "√".as_bytes().to_vec())]);

        push(&mut cutter, b"a");
        pause(&mut cutter);
        assert_eq!(finish(&mut cutter), [(true, vec![])], "it ends its line");
        assert_eq!(finish(&mut Cutter::after_open_line()), [(true, vec![])]);
    }
}
