use crate::Secret;

/// More than any of GitHub's tokens needs.
const LONGEST: usize = 4096;

/// A text that cannot be a token of GitHub's. It does not carry the text, which may still be a
/// secret (GH-7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotAToken;

/// Reads a GitHub token out of what a person or a program gave. The space around it does not
/// count. `None` if there is nothing else.
///
/// GitHub does not say what a token looks like, so this only refuses what could not be sent.
pub fn parse_token(text: &[u8]) -> Result<Option<Secret>, NotAToken> {
    let text = text.trim_ascii();
    if text.len() > LONGEST || !text.iter().all(u8::is_ascii_graphic) {
        return Err(NotAToken);
    }
    let text = str::from_utf8(text).map_err(|_| NotAToken)?;
    Ok(Secret::new(text.to_owned()))
}

/// Whether a text looks like one of GitHub's tokens. For one that turns up where no token
/// belongs, such as on a command line, so that a message about it can leave it out (GH-7).
pub fn looks_like_token(text: &str) -> bool {
    const BEGINNINGS: [&str; 6] = ["ghp_", "gho_", "ghu_", "ghs_", "ghr_", "github_pat_"];
    // Old tokens are 40 letters and digits with nothing in front.
    let is_one_word = text.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
    BEGINNINGS.iter().any(|begin| text.starts_with(begin)) || text.len() >= 40 && is_one_word
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gh_3_a_token_is_one_word() {
        let token = parse_token(b" ghp_not_a_real_token\r\n").unwrap();
        assert_eq!(token.unwrap().expose(), "ghp_not_a_real_token");
        for nothing in ["", " \n"] {
            assert!(parse_token(nothing.as_bytes()).unwrap().is_none());
        }
        let long = "a".repeat(LONGEST + 1);
        for wrong in ["two words", "two\nlines", "\u{1b}[31m", "é", &long] {
            assert!(parse_token(wrong.as_bytes()).is_err(), "{wrong:?}");
        }
        assert!(parse_token(&[0xff]).is_err());
    }

    #[test]
    fn gh_7_a_token_can_be_told_from_other_words() {
        for token in ["ghp_not_a_real_token", "github_pat_x", &"0a".repeat(20)] {
            assert!(looks_like_token(token), "{token}");
        }
        for other in [
            "",
            "login",
            "--with-token",
            "/a/path/that/is/quite/a/bit/longer/than/that",
        ] {
            assert!(!looks_like_token(other), "{other}");
        }
    }
}
