//! Finding the person's token (GH-1). This is for the CLI and the TUI. The daemon has no use
//! for it (D-007).

use std::ffi::OsString;
use std::fmt;
use std::os::unix::ffi::OsStrExt;

use fartlek_core::{Secret, parse_token};
use fartlek_platform::{Keychain, Place};

use crate::gh;

/// The environment variables that can hold a token. The first that does wins.
pub const TOKEN_VARIABLES: [&str; 3] = ["FARTLEK_GITHUB_TOKEN", "GH_TOKEN", "GITHUB_TOKEN"];

/// Where a token came from. `Display` completes "the token from …".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Variable(&'static str),
    /// `fartlek auth login` saved it here.
    Saved(Place),
    /// The `gh` tool.
    Gh,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Variable(name) => write!(f, "the {name} environment variable"),
            Self::Saved(place) => place.fmt(f),
            Self::Gh => f.write_str("the gh tool"),
        }
    }
}

/// A token, and where it came from. Its debug form does not show the token.
#[derive(Debug)]
pub struct Found {
    pub token: Secret,
    pub source: Source,
}

/// Why the search stopped before it found a token that can be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FindError {
    /// This has something in it that cannot be a token. The sources after it are not tried,
    /// because the person meant this one to be used.
    NotAToken(Source),
    Keychain(fartlek_platform::Error),
}

/// Looks for a token in the order of GH-1 and stops at the first there is.
///
/// `env` looks up an environment variable. `note` is told what was looked at and why, never
/// with a token in it.
pub async fn find_token(
    env: &dyn Fn(&str) -> Option<OsString>,
    keychain: &dyn Keychain,
    note: &dyn Fn(&str),
) -> Result<Option<Found>, FindError> {
    if let Some(name) = variable_in_use(env) {
        let source = Source::Variable(name);
        let text = env(name).unwrap_or_default();
        return match parse_token(text.as_bytes()) {
            Ok(token) => Ok(token.map(|token| Found { token, source })),
            Err(_) => Err(FindError::NotAToken(source)),
        };
    }
    note(&format!("No token is in {}.", TOKEN_VARIABLES.join(", ")));

    match saved(keychain).map_err(FindError::Keychain)? {
        Some(found) => return Ok(Some(found)),
        None => note("No token was saved with `fartlek auth login`."),
    }

    let token = gh::token(env, note).await;
    Ok(token.map(|token| Found {
        token,
        source: Source::Gh,
    }))
}

/// The environment variable that a token is taken from, before anything else is looked at. One
/// that is set to nothing does not count.
pub fn variable_in_use(env: &dyn Fn(&str) -> Option<OsString>) -> Option<&'static str> {
    let is_set =
        |name: &str| env(name).is_some_and(|text| !text.as_bytes().trim_ascii().is_empty());
    TOKEN_VARIABLES.into_iter().find(|name| is_set(name))
}

fn saved(keychain: &dyn Keychain) -> fartlek_platform::Result<Option<Found>> {
    let place = match keychain.place() {
        // Where nothing can be saved, nothing was.
        Err(fartlek_platform::Error::NotImplemented { .. }) => return Ok(None),
        place => place?,
    };
    let token = keychain.load()?;
    Ok(token.map(|token| Found {
        token,
        source: Source::Saved(place),
    }))
}
