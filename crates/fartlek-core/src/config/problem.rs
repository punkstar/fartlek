//! What is wrong with a file (CFG-6), without anything that is not for everyone to see (CFG-7).

use std::ops::Range;

use crate::{Invalid, looks_like_token};

/// Something in a file that cannot be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// Where the offending text is, in bytes. It is empty if nothing in the file stands for what is
    /// missing, and never goes over the end of a line.
    pub at: Range<usize>,
    /// What is wrong, as a sentence without its full stop.
    pub why: String,
    /// Whole sentences that say what was expected.
    pub expected: String,
}

/// A file with something wrong in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    /// The file's text, for quoting from. Each byte is where it was, but whatever should not be shown is
    /// covered: values of variables, tokens, and what a terminal would take for an instruction.
    pub shown: String,
    /// All that is wrong, in the order of the file. At least one.
    pub problems: Vec<Problem>,
}

impl Problem {
    pub(super) fn new(
        at: Range<usize>,
        why: impl Into<String>,
        expected: impl Into<String>,
    ) -> Self {
        Self {
            at,
            why: why.into(),
            expected: expected.into(),
        }
    }

    pub(super) fn invalid(at: Range<usize>, invalid: Invalid) -> Self {
        Self::new(at, invalid.why, invalid.next)
    }
}

impl Refused {
    /// `shown` is what [`cover`] made of the text.
    pub(super) fn new(shown: String, mut problems: Vec<Problem>) -> Self {
        for Problem { at, why, expected } in &mut problems {
            *at = on_one_line(&shown, at);
            *why = without_tokens(why);
            *expected = without_tokens(expected);
        }
        problems.sort_by_key(|problem| (problem.at.start, problem.at.end));
        problems.dedup();
        Self { shown, problems }
    }
}

/// The part of a range that is on the line on which it starts.
fn on_one_line(text: &str, at: &Range<usize>) -> Range<usize> {
    let start = at.start.min(text.len());
    let end = at.end.clamp(start, text.len());
    let line = text.get(start..end).unwrap_or_default();
    let line = line.split('\n').next().unwrap_or_default();
    start..start + line.trim_end().len()
}

/// Covers these parts of a text and whatever else in it should not be shown. Everything stays where it
/// was.
pub(super) fn cover(text: &str, secrets: &[Range<usize>]) -> String {
    let mut shown = String::with_capacity(text.len());
    for (at, c) in text.char_indices() {
        let secret = secrets.iter().any(|secret| secret.contains(&at));
        match c {
            '\n' | '\t' => shown.push(c),
            _ if secret => shown.extend(std::iter::repeat_n('*', c.len_utf8())),
            _ if is_instruction(c) => shown.extend(std::iter::repeat_n('?', c.len_utf8())),
            _ => shown.push(c),
        }
    }
    replace_words(&shown, |word| "*".repeat(word.len()))
}

/// Whether a terminal would do something else with it than show it.
fn is_instruction(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn without_tokens(text: &str) -> String {
    replace_words(text, |_| "[secret]".to_owned())
}

/// Puts something else in the place of each word that looks like a token.
fn replace_words(text: &str, other: impl Fn(&str) -> String) -> String {
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut replaced = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find(is_word) {
        let (before, from) = rest.split_at(start);
        let length = from.find(|c| !is_word(c)).unwrap_or(from.len());
        let (word, after) = from.split_at(length);
        replaced += before;
        match looks_like_token(word) {
            true => replaced += &other(word),
            false => replaced += word,
        }
        rest = after;
    }
    replaced + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfg_6_cfg_7_what_is_covered_stays_where_it_was() {
        let text = "a = 'é\u{1b}'\nb = \"ghp_not_a_real_token\"\nc = '\u{202e}x' # ok\n";
        let secret = |c: char| text.find(c).map(|at| at..at + c.len_utf8()).unwrap();
        let shown = cover(text, &[secret('é'), secret('x')]);
        assert_eq!(
            shown,
            "a = '**?'\nb = \"********************\"\nc = '???*' # ok\n"
        );
        assert_eq!(shown.len(), text.len());
    }

    #[test]
    fn cfg_6_problems_are_in_the_order_of_the_file_each_once_and_on_one_line() {
        let problem = |at| Problem::new(at, "`ghp_not_a_real_token` is wrong", "Another.");
        let refused = Refused::new(
            "ab\ncd\n".to_owned(),
            vec![problem(3..9), problem(0..5), problem(3..9)],
        );
        let at: Vec<_> = refused.problems.iter().map(|p| p.at.clone()).collect();
        assert_eq!(at, [0..2, 3..5]);
        assert_eq!(refused.problems[0].why, "`[secret]` is wrong");
    }
}
