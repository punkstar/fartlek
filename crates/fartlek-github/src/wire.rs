//! One call to GitHub: its headers, its limits, and trying again (GH-20 to GH-22).

use std::path::Path;
use std::time::{Duration, SystemTime};

use fartlek_core::{Host, Secret};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderName, HeaderValue, LINK, LOCATION};
use reqwest::{ClientBuilder, Method, Response, Url, redirect, retry};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::refusal::{self, About};
use crate::{Error, Result};

const API_VERSION: (HeaderName, HeaderValue) = (
    HeaderName::from_static("x-github-api-version"),
    HeaderValue::from_static("2026-03-10"),
);
const USER_AGENT: &str = concat!("fartlek/", env!("CARGO_PKG_VERSION"));

/// How long one try may take.
const PATIENCE: Duration = Duration::from_secs(10);
/// How often a call is tried again.
const RETRIES: u32 = 3;
/// The longest that a command waits before it tries again. If GitHub asks for more, the
/// person is told how long instead.
const LONGEST_WAIT: Duration = Duration::from_secs(60);
/// How long GitHub wants to be left alone when it says that there were too many calls, but not
/// for how long.
const LIMITED_WAIT: Duration = Duration::from_secs(60);

/// The most that is read of one answer. A full page of repositories is under a megabyte.
const LARGEST_ANSWER: usize = 8 * 1024 * 1024;
/// More pages than any real list has.
const MOST_PAGES: usize = 1000;
const MOST_REDIRECTS: usize = 3;

pub struct Wire {
    http: reqwest::Client,
    base: Url,
    token: Option<Secret>,
}

pub struct Call {
    pub method: Method,
    /// Starts with `/`. Whoever makes one puts only checked names and numbers in it.
    pub path: String,
    pub body: Option<Value>,
    pub about: About,
}

struct Answer {
    next_page: Option<String>,
    body: Vec<u8>,
}

/// A try that failed, and how long GitHub asks to wait.
struct Trouble {
    error: Error,
    wait: Option<Duration>,
}

impl From<Error> for Trouble {
    fn from(error: Error) -> Self {
        Self { error, wait: None }
    }
}

impl Wire {
    /// The real GitHub, over TLS only.
    pub fn new(host: Host, token: Option<Secret>) -> Result<Self> {
        let base = match host {
            Host::GitHubCom => "https://api.github.com",
        };
        Self::build(reqwest::Client::builder().https_only(true), base, token)
    }

    /// The fake GitHub that listens on this socket.
    ///
    /// Every connection goes to the socket, whatever the address says, and the address is one
    /// that can never exist. No certificate is ever needed, so the system's are not read.
    pub fn fake(socket: &Path, token: Option<Secret>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .unix_socket(socket)
            .tls_certs_only([]);
        Self::build(http, "http://github.invalid", token)
    }

    fn build(http: ClientBuilder, base: &str, token: Option<Secret>) -> Result<Self> {
        // Redirects and retries are followed here, where the rules for them are.
        let http = http
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .timeout(PATIENCE)
            .user_agent(USER_AGENT)
            .default_headers(HeaderMap::from_iter([
                API_VERSION,
                (
                    ACCEPT,
                    HeaderValue::from_static("application/vnd.github+json"),
                ),
            ]))
            .build()?;
        let base = Url::parse(base).map_err(|error| Error::Failed(error.to_string()))?;
        let wire = Self { http, base, token };
        wire.authorization()?;
        Ok(wire)
    }

    /// Makes a call whose answer has nothing in it.
    pub async fn tell(&self, call: &Call) -> Result<()> {
        self.send(call, self.address(&call.path)?).await?;
        Ok(())
    }

    /// Makes a call that has one answer.
    pub async fn ask<T: DeserializeOwned>(&self, call: &Call) -> Result<T> {
        let answer = self.send(call, self.address(&call.path)?).await?;
        understand(&answer.body)
    }

    /// Follows a list to its last page (GH-21). `items` takes them out of one page.
    pub async fn list<P: DeserializeOwned, T>(
        &self,
        call: &Call,
        items: impl Fn(P) -> Vec<T>,
    ) -> Result<Vec<T>> {
        let mut found = Vec::new();
        let mut address = self.address(&call.path)?;
        for _ in 0..MOST_PAGES {
            let answer = self.send(call, address).await?;
            found.extend(items(understand(&answer.body)?));
            match answer.next_page {
                Some(next) => address = self.address(&next)?,
                None => return Ok(found),
            }
        }
        Err(Error::Nonsense("has no last page"))
    }

    /// A path of ours, or an address that GitHub gave. The token goes with every call, so an
    /// address anywhere else is not used.
    fn address(&self, address: &str) -> Result<Url> {
        let address = self.base.join(address).ok();
        address
            .filter(|address| address.origin() == self.base.origin())
            .ok_or(Error::Nonsense("leads away from GitHub"))
    }

    async fn send(&self, call: &Call, address: Url) -> Result<Answer> {
        let mut tries = 0;
        loop {
            let trouble = match self.try_once(call, address.clone()).await {
                Ok(answer) => return Ok(answer),
                Err(trouble) => trouble,
            };
            let Some(wait) = wait_before_retry(&trouble, tries) else {
                return Err(trouble.error);
            };
            tokio::time::sleep(wait).await;
            tries += 1;
        }
    }

    async fn try_once(
        &self,
        call: &Call,
        mut address: Url,
    ) -> std::result::Result<Answer, Trouble> {
        for _ in 0..=MOST_REDIRECTS {
            let mut request = self.http.request(call.method.clone(), address);
            if let Some(token) = self.authorization()? {
                request = request.header(AUTHORIZATION, token);
            }
            if let Some(body) = &call.body {
                request = request.json(body);
            }
            let mut response = request.send().await.map_err(Error::from)?;
            // GitHub redirects calls about a repository that was renamed or moved.
            let redirect = response.headers().get(LOCATION);
            if let Some(to) = redirect.filter(|_| response.status().is_redirection()) {
                let to = to.to_str().map_err(|_| Error::Nonsense("leads nowhere"))?;
                address = self.address(to)?;
                continue;
            }
            let body = read(&mut response).await?;
            return self.judge(call, &response, body);
        }
        Err(Error::Nonsense("sends the call round in circles").into())
    }

    fn judge(
        &self,
        call: &Call,
        response: &Response,
        body: Vec<u8>,
    ) -> std::result::Result<Answer, Trouble> {
        let status = response.status();
        let headers = response.headers();
        if status.is_success() {
            let next_page = headers
                .get(LINK)
                .and_then(|link| next_page(link.to_str().ok()?));
            return Ok(Answer { next_page, body });
        }
        let error = if status.is_server_error() {
            Error::Broken {
                status: status.as_u16(),
            }
        } else {
            refusal::read(status, headers, &body, &call.about, self.token.as_ref())
        };
        let wait = refusal::asked_wait(headers, SystemTime::now());
        Err(Trouble { error, wait })
    }

    fn authorization(&self) -> Result<Option<HeaderValue>> {
        let Some(token) = &self.token else {
            return Ok(None);
        };
        // What cannot be in a header cannot be a token either.
        let mut value = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
            .map_err(|_| Error::BadToken)?;
        value.set_sensitive(true);
        Ok(Some(value))
    }
}

/// How long to wait before trying again, or `None` to give up (GH-22). `tries` is how often it
/// was tried again already.
fn wait_before_retry(trouble: &Trouble, tries: u32) -> Option<Duration> {
    let unasked = match trouble.error {
        Error::RateLimited { .. } => LIMITED_WAIT,
        Error::Broken { .. } | Error::TookTooLong | Error::Failed(_) => Duration::from_secs(1),
        _ => return None,
    };
    let wait = trouble.wait.unwrap_or(unasked * 2_u32.pow(tries));
    (tries < RETRIES && wait <= LONGEST_WAIT).then_some(wait)
}

async fn read(response: &mut Response) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > LARGEST_ANSWER {
            return Err(Error::Nonsense("is too long"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// The parser's own complaint may quote the answer, which may hold a token, so it is dropped.
fn understand<T: DeserializeOwned>(body: &[u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|_| Error::Nonsense("makes no sense"))
}

/// Finds the address in `<https://…>; rel="next", <https://…>; rel="last"`.
fn next_page(link: &str) -> Option<String> {
    link.split(',').find_map(|link| {
        let (address, about) = link.trim().strip_prefix('<')?.split_once('>')?;
        about.contains("rel=\"next\"").then(|| address.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, UnixListener};

    use super::*;

    fn token() -> Option<Secret> {
        Secret::new("ghp_not_a_real_token".to_owned())
    }

    fn get(path: &str) -> Call {
        Call {
            method: Method::GET,
            path: path.to_owned(),
            body: None,
            about: About::default(),
        }
    }

    fn error_of<T>(result: Result<T>) -> Error {
        result.err().expect("it worked")
    }

    #[test]
    fn gh_12_the_real_one_is_github_com_over_tls() {
        let wire = Wire::new(Host::GitHubCom, token()).unwrap();
        assert_eq!(wire.base.as_str(), "https://api.github.com/");
    }

    #[tokio::test]
    async fn gh_7_the_token_is_sent_only_inside_tls() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let listening = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut heard = vec![0; 4096];
            let length = stream.read(&mut heard).await.unwrap();
            heard.truncate(length);
            heard
        });
        let http = || reqwest::Client::builder().no_proxy().https_only(true);
        let wire = Wire::build(http(), &format!("https://{address}"), token()).unwrap();
        let call = get("/user");
        let tried = wire.try_once(&call, wire.address("/user").unwrap()).await;
        assert!(matches!(tried.err().unwrap().error, Error::Failed(_)));
        // A TLS connection starts with a handshake record, and this one got no further.
        let heard = listening.await.unwrap();
        assert_eq!(heard[0], 0x16);

        let wire = Wire::build(http(), &format!("http://{address}"), token()).unwrap();
        let tried = wire.try_once(&call, wire.address("/user").unwrap()).await;
        assert!(matches!(tried.err().unwrap().error, Error::Failed(_)));
    }

    #[test]
    fn gh_7_the_token_goes_nowhere_but_github() {
        let wire = Wire::new(Host::GitHubCom, token()).unwrap();
        assert!(wire.address("/user/repos?page=2").is_ok());
        assert!(
            wire.address("https://api.github.com/user/repos?page=2")
                .is_ok()
        );
        for elsewhere in [
            "http://api.github.com/user",
            "https://api.github.com:444/user",
            "https://github.com/user",
            "//example.com/user",
            "https://api.github.com@example.com/user",
        ] {
            assert!(wire.address(elsewhere).is_err(), "{elsewhere}");
        }
    }

    #[test]
    fn a_token_that_cannot_be_one_is_refused_without_showing_it() {
        let token = Secret::new("ghp_not\na_real_token".to_owned());
        assert_eq!(error_of(Wire::new(Host::GitHubCom, token)), Error::BadToken);
    }

    #[test]
    fn gh_21_the_next_page_is_found_among_the_links() {
        let next = "<https://api.github.com/user/repos?page=2>; rel=\"next\"";
        let last = "<https://api.github.com/user/repos?page=9>; rel=\"last\"";
        let expected = Some("https://api.github.com/user/repos?page=2".to_owned());
        assert_eq!(next_page(&format!("{next}, {last}")), expected);
        assert_eq!(next_page(&format!("{last}, {next}")), expected);
        assert_eq!(next_page(last), None);
        assert_eq!(next_page(""), None);
    }

    #[test]
    fn gh_22_it_waits_as_long_as_github_asks_and_gives_up_after_three_more_tries() {
        let wait = |error, seconds: Option<u64>, tries| {
            let wait = seconds.map(Duration::from_secs);
            let trouble = Trouble { error, wait };
            wait_before_retry(&trouble, tries).map(|wait| wait.as_secs())
        };
        let broken = || Error::Broken { status: 502 };
        let limited = || Error::RateLimited { wait: None };
        for error in [
            broken,
            || Error::TookTooLong,
            || Error::Failed(String::new()),
        ] {
            let waits = [0, 1, 2, 3].map(|tries| wait(error(), None, tries));
            assert_eq!(waits, [Some(1), Some(2), Some(4), None]);
        }
        for error in [broken, limited] {
            assert_eq!(wait(error(), Some(30), 2), Some(30));
            assert_eq!(wait(error(), Some(30), 3), None);
            // Never sooner than it was asked to. Then it is for the person to try again.
            assert_eq!(wait(error(), Some(3600), 0), None);
        }
        assert_eq!(wait(limited(), None, 0), Some(60));
        assert_eq!(wait(limited(), None, 1), None);
        assert_eq!(wait(Error::BadToken, Some(0), 0), None);
    }

    /// Serves these answers on a socket, one for each connection. An empty one hangs up.
    fn scripted(answers: Vec<Vec<u8>>) -> (tempfile::TempDir, Wire) {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("github.sock");
        let listener = UnixListener::bind(&socket).unwrap();
        tokio::spawn(async move {
            for answer in answers {
                let (mut stream, _) = listener.accept().await.unwrap();
                let _ = stream.read(&mut [0; 4096]).await;
                let _ = stream.write_all(&answer).await;
            }
        });
        let wire = Wire::fake(&socket, None).unwrap();
        (dir, wire)
    }

    #[tokio::test]
    async fn gh_22_a_connection_that_breaks_is_tried_again() {
        let good = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n7".to_vec();
        let (_dir, wire) = scripted(vec![Vec::new(), good]);
        assert_eq!(wire.ask::<u32>(&get("/")).await, Ok(7));
    }

    #[tokio::test]
    async fn an_answer_that_is_too_long_is_not_read_to_its_end() {
        let mut long = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n".to_vec();
        long.resize(LARGEST_ANSWER + 1024, b' ');
        let (_dir, wire) = scripted(vec![long]);
        let error = error_of(wire.ask::<u32>(&get("/")).await);
        assert_eq!(error, Error::Nonsense("is too long"));
    }

    #[tokio::test]
    async fn gh_7_an_answer_that_makes_no_sense_is_not_quoted() {
        let answer = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n\"ghs_not_a_real_token\"";
        let (_dir, wire) = scripted(vec![answer.to_vec()]);
        let error = error_of(wire.ask::<u32>(&get("/")).await);
        assert!(!format!("{error} {error:?}").contains("ghs_"));
    }
}
