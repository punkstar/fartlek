use super::Label;

/// How every mark begins. A person's own label never does (RUN-26).
const START: &str = "fartlek-";
const DIGITS: usize = 16;

/// What Fartlek tells its own registrations on GitHub by (RUN-26): a label that every one of a
/// runner's registrations carries, and nothing else's. A runner that GitHub lists by the same name
/// without it is somebody else's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark(String);

crate::name::text!(Mark);

impl Mark {
    /// The mark that these random bits make. They are chosen when the runner is created, and
    /// never again.
    pub fn new(random: u64) -> Self {
        Self(format!("{START}{random:0DIGITS$x}"))
    }

    /// Reads one that was kept.
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.strip_prefix(START)?;
        let is_digit = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
        let whole = digits.len() == DIGITS && digits.chars().all(is_digit);
        whole.then(|| Self(text.to_owned()))
    }

    /// Whether a label on GitHub is this mark. GitHub does not tell capital letters apart.
    pub fn is(&self, label: &str) -> bool {
        self.0.eq_ignore_ascii_case(label)
    }
}

impl Label {
    /// Whether it could be taken for a mark.
    pub(super) fn is_reserved(text: &str) -> bool {
        let start = text.get(..START.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(START))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_26_a_mark_is_fartlek_and_16_digits_whatever_the_bits_are() {
        for (random, mark) in [
            (0, "fartlek-0000000000000000"),
            (0xab_cdef, "fartlek-0000000000abcdef"),
            (u64::MAX, "fartlek-ffffffffffffffff"),
        ] {
            assert_eq!(Mark::new(random).as_str(), mark);
            assert_eq!(Mark::parse(mark), Some(Mark::new(random)));
        }
        for wrong in [
            "",
            "fartlek-",
            "fartlek-000000000000000",
            "fartlek-00000000000000000",
            "fartlek-000000000000000A",
            "fartlek-000000000000000g",
            "0000000000000000",
        ] {
            assert_eq!(Mark::parse(wrong), None, "{wrong:?}");
        }
    }

    #[test]
    fn run_26_only_the_whole_mark_is_the_mark() {
        let mark = Mark::new(0xabc);
        assert!(mark.is("fartlek-0000000000000abc"));
        assert!(mark.is("Fartlek-0000000000000ABC"));
        for other in ["fartlek-0000000000000abd", "fartlek-", "abc", ""] {
            assert!(!mark.is(other), "{other:?}");
        }
    }
}
