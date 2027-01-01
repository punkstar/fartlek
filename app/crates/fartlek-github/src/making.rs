//! Having GitHub make an App out of what a page in the browser says (LNX-36). Nobody is signed in for
//! these calls.

use std::fmt;
use std::path::Path;

use fartlek_core::{Host, Organisation, Secret};
use reqwest::Method;
use serde::Deserialize;

use crate::app::login;
use crate::client::{User, call};
use crate::refusal::About;
use crate::wire::Wire;
use crate::{Error, Result};

/// More than GitHub's codes have.
const LONGEST_CODE: usize = 200;

/// GitHub, as anybody sees it.
pub struct Anybody {
    wire: Wire,
}

/// What kind of account a name belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Person,
    Organisation,
}

/// An App that GitHub has just made.
pub struct Made {
    /// Its client id.
    pub id: String,
    /// Its name in the addresses of its pages.
    pub slug: String,
    /// Whom it belongs to.
    pub owner: String,
    /// Its private key, which GitHub gives out only this once.
    pub pem: Secret,
}

impl fmt::Debug for Made {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Made({} of {})", self.id, self.owner)
    }
}

/// Whether this can be a code for an App that was made. It becomes part of an address.
pub fn is_code(text: &str) -> bool {
    let plain = |c: u8| c.is_ascii_alphanumeric() || c == b'-' || c == b'_';
    !text.is_empty() && text.len() <= LONGEST_CODE && text.bytes().all(plain)
}

impl Anybody {
    pub fn new(host: Host) -> Result<Self> {
        let wire = Wire::new(host, None)?;
        Ok(Self { wire })
    }

    /// At the fake GitHub that listens on this socket.
    pub fn fake(socket: &Path) -> Result<Self> {
        let wire = Wire::fake(socket, None)?;
        Ok(Self { wire })
    }

    /// Whether this is a person's account or an organisation. `None` if there is no such account.
    pub async fn kind(&self, owner: &str) -> Result<Option<Kind>> {
        #[derive(Deserialize)]
        struct Account {
            #[serde(rename = "type")]
            kind: String,
        }
        let owner = login(owner)?;
        let about = About {
            target: Organisation::parse(&owner).ok().map(Into::into),
            runner: None,
        };
        let call = call(Method::GET, format!("/users/{owner}"), about);
        match self.wire.ask::<Account>(&call).await {
            Ok(Account { kind }) if kind == "Organization" => Ok(Some(Kind::Organisation)),
            Ok(_) => Ok(Some(Kind::Person)),
            Err(Error::NotFound { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Gets the App that GitHub gave this code for. It works once, and for an hour.
    pub async fn made(&self, code: &str) -> Result<Made> {
        #[derive(Deserialize)]
        struct Answer {
            client_id: String,
            slug: String,
            owner: User,
            pem: String,
        }
        if !is_code(code) {
            return Err(Error::Failed("the code cannot be one".to_owned()));
        }
        let path = format!("/app-manifests/{code}/conversions");
        let call = call(Method::POST, path, About::default());
        let answer: Answer = self.wire.ask(&call).await?;
        // Both become part of something else: a command line, and an address.
        let plain = |text: &str, more: &[u8]| {
            let plain = |c: u8| c.is_ascii_alphanumeric() || more.contains(&c);
            !text.is_empty() && text.len() <= 100 && text.bytes().all(plain)
        };
        if !plain(&answer.client_id, b"._") || !plain(&answer.slug, b"-_") {
            return Err(Error::Nonsense("has an App that cannot be one"));
        }
        Ok(Made {
            id: answer.client_id,
            slug: answer.slug,
            owner: login(&answer.owner.login)?,
            pem: Secret::new(answer.pem).ok_or(Error::Nonsense("has no key in it"))?,
        })
    }
}
