//! The token in the keychain of whoever runs this program, which is the one in their home directory.
//!
//! macOS lets only the program that saved it read it without asking. To macOS, a Fartlek that was built
//! again is another program unless both are signed by the same developer. At the desktop it asks the
//! person, and elsewhere it refuses.

use fartlek_core::{Secret, parse_token};
use security_framework::base::Error as Refusal;
use security_framework::passwords::{
    PasswordOptions, delete_generic_password, generic_password, set_generic_password,
};

use crate::{Error, Result};

const SERVICE: &str = "fartlek";
const ACCOUNT: &str = "github.com";

// From `SecBase.h`.
const NOT_FOUND: i32 = -25300;
const CANCELED: i32 = -128;
/// What it says when it would have had to ask somebody and could not, depending on what it was about.
const COULD_NOT_ASK: [i32; 3] = [-25308, -25293, -25244];

pub fn load() -> Result<Option<Secret>> {
    let found = generic_password(PasswordOptions::new_generic_password(SERVICE, ACCOUNT));
    match found {
        // What is there is never quoted (GH-7).
        Ok(text) => parse_token(&text).map_err(|_| Error::Failed {
            what: "read the saved token".to_owned(),
            why: "what the keychain has is not a token".to_owned(),
        }),
        Err(refusal) if refusal.code() == NOT_FOUND => Ok(None),
        Err(refusal) => Err(failed("read the saved token from the keychain", refusal)),
    }
}

/// It takes the place of the one before in one step. Afterwards this program can read it, whichever
/// program saved the one before.
pub fn save(token: &Secret) -> Result<()> {
    let saved = set_generic_password(SERVICE, ACCOUNT, token.expose().as_bytes());
    saved.map_err(|refusal| failed("save the token in the keychain", refusal))
}

pub fn delete() -> Result<bool> {
    match delete_generic_password(SERVICE, ACCOUNT) {
        Ok(()) => Ok(true),
        Err(refusal) if refusal.code() == NOT_FOUND => Ok(false),
        Err(refusal) => Err(failed("delete the saved token from the keychain", refusal)),
    }
}

fn failed(what: &str, refusal: Refusal) -> Error {
    let why = match refusal.code() {
        CANCELED => "macOS asked for permission, and did not get it".to_owned(),
        code if COULD_NOT_ASK.contains(&code) => {
            "macOS wants to ask you for permission, and can do that only at the Mac's own desktop. \
             The keychain is locked, or another build of Fartlek saved the token"
                .to_owned()
        }
        code => match refusal.message() {
            Some(message) => format!("macOS said: {}", message.trim_end_matches('.')),
            None => format!("macOS said no, with the number {code}"),
        },
    };
    Error::Failed {
        what: what.to_owned(),
        why,
    }
}
