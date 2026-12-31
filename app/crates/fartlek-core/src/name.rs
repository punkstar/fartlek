//! What the names that people give to things have in common.

use crate::Invalid;

pub const LONGEST: usize = 63;

/// Gives a type that holds checked text its two ways of being read.
macro_rules! text {
    ($($name:ident),+) => {$(
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }
    )+};
}

pub(crate) use text;

/// Lower-case letters, digits, `.`, `_` and `-`, starting with a letter or a digit.
pub fn plain_name(field: &'static str, what: &str, text: &str) -> Result<String, Invalid> {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let usable = text.len() <= LONGEST
        && text.starts_with(plain)
        && text.chars().all(|c| plain(c) || "._-".contains(c));
    if usable {
        return Ok(text.to_owned());
    }
    Err(Invalid {
        field,
        why: format!("{text:?} cannot be {what}"),
        next: format!(
            "Use 1 to {LONGEST} lower-case letters, digits, `.`, `_` and `-`, starting \
             with a letter or a digit."
        ),
    })
}

/// Text as a shell takes it for one word.
pub fn quoted(text: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    match text.chars().all(plain) {
        true => text.to_owned(),
        false => format!("'{}'", text.replace('\'', r"'\''")),
    }
}

/// Names a few of many things in a sentence: "`a`, `b`, `c` and 4 more".
pub fn some_of(names: &[&str]) -> String {
    const SHOWN: usize = 3;
    let listed = |names: &[&str]| {
        let names: Vec<_> = names.iter().map(|name| format!("`{name}`")).collect();
        names.join(", ")
    };
    match names {
        [first @ .., last] if !first.is_empty() && names.len() <= SHOWN => {
            format!("{} and `{last}`", listed(first))
        }
        _ if names.len() <= SHOWN => listed(names),
        _ => format!(
            "{} and {} more",
            listed(&names[..SHOWN]),
            names.len() - SHOWN
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sentence_names_only_a_few_of_many() {
        assert_eq!(some_of(&["a"]), "`a`");
        assert_eq!(some_of(&["a", "b"]), "`a` and `b`");
        assert_eq!(some_of(&["a", "b", "c"]), "`a`, `b` and `c`");
        assert_eq!(
            some_of(&["a", "b", "c", "d", "e"]),
            "`a`, `b`, `c` and 2 more"
        );
    }
}
