use std::path::Path;
use std::time::Duration;

use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use reqwest::redirect;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::fake::PRETEND_TOKEN;
use crate::{Error, Result};

/// How long one call may take.
const PATIENCE: Duration = Duration::from_secs(10);

/// GitHub, as one person sees it.
///
/// For now it can only be the fake one. F-010 adds github.com.
pub struct GitHub {
    http: reqwest::Client,
    /// What comes before the path of a call.
    base: &'static str,
}

/// An account on GitHub.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct User {
    pub login: String,
}

impl GitHub {
    /// The fake GitHub that listens on this socket.
    ///
    /// Every connection goes to the socket, whatever the address says, and the address is one
    /// that can never exist. The token is one that only the fake knows, so nobody's own is
    /// ever sent to it.
    pub fn fake(socket: &Path) -> Result<Self> {
        let mut token = HeaderValue::from_str(&format!("Bearer {PRETEND_TOKEN}"))
            .map_err(|error| Error::Failed(error.to_string()))?;
        token.set_sensitive(true);
        let http = reqwest::Client::builder()
            .unix_socket(socket)
            .redirect(redirect::Policy::none())
            .timeout(PATIENCE)
            .user_agent(concat!("fartlek/", env!("CARGO_PKG_VERSION")))
            .default_headers(HeaderMap::from_iter([(AUTHORIZATION, token)]))
            .build()?;
        Ok(Self {
            http,
            base: "http://github.invalid",
        })
    }

    /// Whose token this is.
    pub async fn who_am_i(&self) -> Result<User> {
        self.get("/user").await
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let answer = self.http.get(format!("{}{path}", self.base)).send().await?;
        let status = answer.status();
        if status.is_success() {
            Ok(answer.json().await?)
        } else if status.is_server_error() {
            Err(Error::Broken {
                status: status.as_u16(),
            })
        } else {
            Err(Error::Refused {
                status: status.as_u16(),
            })
        }
    }
}
