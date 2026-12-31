use std::fmt;

/// Something only one operation may know, such as a registration token (DMN-35).
///
/// It cannot be printed: it has no `Display`, and its debug output does not show it. It
/// cannot be stored either: it does not implement serde's traits, so a type that holds one
/// cannot derive them. It cannot be cloned, so it is gone when its one owner is.
pub struct Secret(String);

const HIDDEN: &str = "[secret]";

impl Secret {
    /// `None` for an empty text, which is how the API says that there is no secret.
    pub fn new(value: String) -> Option<Self> {
        (!value.is_empty()).then_some(Self(value))
    }

    /// The secret itself. Give it only to what needs it. Never put it in a command line, a
    /// log, an error, the store or a file.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// The text with this secret taken out. For text that came from something that was given
    /// the secret, such as a program's complaint.
    pub fn remove_from(&self, text: &str) -> String {
        text.replace(&self.0, HIDDEN)
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(HIDDEN)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dmn_35_a_secret_does_not_show_itself() {
        let secret = Secret::new("ghs_not_a_real_token".to_owned()).unwrap();
        assert_eq!(
            format!("{secret:?} {:#?}", Some(&secret))
                .matches("ghs")
                .count(),
            0
        );
        assert_eq!(
            secret.remove_from("bad token 'ghs_not_a_real_token'"),
            "bad token '[secret]'"
        );
        assert!(Secret::new(String::new()).is_none());
    }
}
