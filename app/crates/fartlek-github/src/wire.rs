//! One call to GitHub: its headers, its limits, and trying again (GH-20 to GH-22).

use std::io;
use std::path::Path;
use std::time::{Duration, SystemTime};

use fartlek_core::{Host, Secret};
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderName, HeaderValue, LINK, LOCATION};
use reqwest::{ClientBuilder, Method, Response, Url, redirect, retry};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::fs::File;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::time::timeout;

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
    /// Where files are downloaded from.
    site: Url,
    token: Option<Secret>,
}

/// How much a download may take of the machine it runs on.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// In bytes.
    pub size: u64,
    /// How long GitHub may send nothing.
    pub silence: Duration,
    /// How long it may take altogether, with every time it is tried again.
    pub time: Duration,
}

#[derive(Debug)]
pub enum DownloadError {
    GitHub(Error),
    /// The file could not be written.
    Save(io::Error),
}

impl From<Error> for DownloadError {
    fn from(error: Error) -> Self {
        Self::GitHub(error)
    }
}

impl From<io::Error> for DownloadError {
    fn from(error: io::Error) -> Self {
        Self::Save(error)
    }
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
        let (base, site) = match host {
            Host::GitHubCom => ("https://api.github.com", "https://github.com"),
        };
        let http = reqwest::Client::builder().https_only(true);
        Self::build(http, base, site, token)
    }

    /// The fake GitHub that listens on this socket.
    ///
    /// Every connection goes to the socket, whatever the address says, and the address is one
    /// that can never exist. No certificate is ever needed, so the system's are not read.
    pub fn fake(socket: &Path, token: Option<Secret>) -> Result<Self> {
        let http = reqwest::Client::builder()
            .unix_socket(socket)
            .tls_certs_only([]);
        let base = "http://github.invalid";
        Self::build(http, base, base, token)
    }

    /// The same GitHub, for another token.
    pub fn with_token(&self, token: Secret) -> Result<Self> {
        let wire = Self {
            http: self.http.clone(),
            base: self.base.clone(),
            site: self.site.clone(),
            token: Some(token),
        };
        wire.authorization()?;
        Ok(wire)
    }

    fn build(http: ClientBuilder, base: &str, site: &str, token: Option<Secret>) -> Result<Self> {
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
        let parse = |url| Url::parse(url).map_err(|error| Error::Failed(error.to_string()));
        let (base, site) = (parse(base)?, parse(site)?);
        let wire = Self {
            http,
            base,
            site,
            token,
        };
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
            wait_or_give_up(trouble, &mut tries).await?;
        }
    }

    /// Downloads a file that anyone may have, into `to`. The person's token is not sent.
    pub async fn download(
        &self,
        path: &str,
        limits: &Limits,
        to: &mut File,
    ) -> std::result::Result<(), DownloadError> {
        let address = self.site.join(path);
        let address = address.map_err(|_| Error::Nonsense("leads nowhere"))?;
        let download = async {
            let mut tries = 0;
            loop {
                // What an earlier try wrote is no use.
                to.set_len(0).await?;
                to.rewind().await?;
                match self.download_once(address.clone(), limits, to).await? {
                    Ok(()) => return Ok(()),
                    Err(trouble) => wait_or_give_up(trouble, &mut tries).await?,
                }
            }
        };
        let in_time = timeout(limits.time, download).await;
        in_time.unwrap_or(Err(Error::TookTooLong.into()))
    }

    /// The outer error is about the file here, and the inner one about GitHub.
    async fn download_once(
        &self,
        address: Url,
        limits: &Limits,
        to: &mut File,
    ) -> io::Result<std::result::Result<(), Trouble>> {
        let mut response = match self.open_download(address, limits).await {
            Ok(response) => response,
            Err(trouble) => return Ok(Err(trouble)),
        };
        let mut size = 0;
        loop {
            let chunk = match timeout(limits.silence, response.chunk()).await {
                Ok(Ok(Some(chunk))) => chunk,
                Ok(Ok(None)) => break,
                Ok(Err(error)) => return Ok(Err(Error::from(error).into())),
                Err(_) => return Ok(Err(Error::TookTooLong.into())),
            };
            size += chunk.len() as u64;
            if size > limits.size {
                return Ok(Err(Error::Nonsense("is too long").into()));
            }
            to.write_all(&chunk).await?;
        }
        to.flush().await?;
        Ok(Ok(()))
    }

    /// Follows redirects to wherever GitHub keeps its files, which is on other hosts than its
    /// own. That is safe because no token is sent, and because whoever uses the file first
    /// checks what is in it. The real client goes nowhere without TLS.
    async fn open_download(
        &self,
        mut address: Url,
        limits: &Limits,
    ) -> std::result::Result<Response, Trouble> {
        for _ in 0..=MOST_REDIRECTS {
            let request = self
                .http
                .get(address.clone())
                .header(ACCEPT, "application/octet-stream")
                .timeout(limits.time);
            let mut response = timeout(limits.silence, request.send())
                .await
                .map_err(|_| Error::TookTooLong)?
                .map_err(Error::from)?;
            let status = response.status();
            if status.is_success() {
                return Ok(response);
            }
            let redirect = response.headers().get(LOCATION);
            if let Some(to) = redirect.filter(|_| status.is_redirection()) {
                let to = to.to_str().ok().and_then(|to| address.join(to).ok());
                address = to.ok_or(Error::Nonsense("leads nowhere"))?;
                continue;
            }
            let body = timeout(limits.silence, read(&mut response))
                .await
                .map_err(|_| Error::TookTooLong)??;
            return Err(self.refused(&About::default(), &response, &body));
        }
        Err(Error::Nonsense("sends the call round in circles").into())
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
        if !response.status().is_success() {
            return Err(self.refused(&call.about, response, &body));
        }
        let link = response.headers().get(LINK);
        let next_page = link.and_then(|link| next_page(link.to_str().ok()?));
        Ok(Answer { next_page, body })
    }

    fn refused(&self, about: &About, response: &Response, body: &[u8]) -> Trouble {
        let status = response.status();
        let headers = response.headers();
        let error = if status.is_server_error() {
            Error::Broken {
                status: status.as_u16(),
            }
        } else {
            refusal::read(status, headers, body, about, self.token.as_ref())
        };
        let wait = refusal::asked_wait(headers, SystemTime::now());
        Trouble { error, wait }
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

/// Waits until it is time to try again. The error is the trouble itself, if it is not worth it.
async fn wait_or_give_up(trouble: Trouble, tries: &mut u32) -> Result<()> {
    let Some(wait) = wait_before_retry(&trouble, *tries) else {
        return Err(trouble.error);
    };
    tokio::time::sleep(wait).await;
    *tries += 1;
    Ok(())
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
        let (https, plain) = (format!("https://{address}"), format!("http://{address}"));
        let http = || reqwest::Client::builder().no_proxy().https_only(true);
        let wire = Wire::build(http(), &https, &https, token()).unwrap();
        let call = get("/user");
        let tried = wire.try_once(&call, wire.address("/user").unwrap()).await;
        assert!(matches!(tried.err().unwrap().error, Error::Failed(_)));
        // A TLS connection starts with a handshake record, and this one got no further.
        let heard = listening.await.unwrap();
        assert_eq!(heard[0], 0x16);

        let wire = Wire::build(http(), &plain, &plain, token()).unwrap();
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
            assert_eq!(wait(error(), Some(60), 0), Some(60));
            assert_eq!(wait(error(), Some(61), 0), None);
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

    const LIMITS: Limits = Limits {
        size: 10,
        silence: Duration::from_millis(200),
        time: Duration::from_secs(20),
    };

    /// Downloads from a script, and gives back what is then in the file, whatever happened.
    async fn downloaded(
        script: Vec<Vec<u8>>,
        limits: &Limits,
    ) -> (std::result::Result<(), DownloadError>, String) {
        let (dir, wire) = scripted(script);
        let path = dir.path().join("file");
        std::fs::write(&path, "something longer that was there before").unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path);
        let mut file = File::from_std(file.unwrap());
        let result = wire.download("/file", limits, &mut file).await;
        (result, std::fs::read_to_string(&path).unwrap())
    }

    fn sent(length: usize, body: &str) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}")
            .into_bytes()
    }

    #[tokio::test]
    async fn a_download_follows_github_to_another_host() {
        let away = "HTTP/1.1 302 Found\r\nlocation: http://files.invalid/x\r\n\
                    connection: close\r\n\r\n";
        let (result, file) = downloaded(vec![away.into(), sent(5, "whole")], &LIMITS).await;
        result.unwrap();
        assert_eq!(file, "whole");

        let (result, _) = downloaded(vec![away.into(); 4], &LIMITS).await;
        let circles = Error::Nonsense("sends the call round in circles");
        assert!(matches!(result, Err(DownloadError::GitHub(error)) if error == circles));
    }

    #[tokio::test]
    async fn gh_22_a_download_that_breaks_off_starts_again() {
        let script = vec![sent(9, "half of"), sent(5, "whole")];
        let (result, file) = downloaded(script, &LIMITS).await;
        result.unwrap();
        assert_eq!(file, "whole");
    }

    #[tokio::test]
    async fn a_download_is_given_up_when_it_is_too_large_or_too_slow() {
        let (result, file) = downloaded(vec![sent(11, "eleven char")], &LIMITS).await;
        let long = Error::Nonsense("is too long");
        assert!(matches!(result, Err(DownloadError::GitHub(error)) if error == long));
        assert!(file.len() <= 10);

        let time = Duration::from_millis(100);
        let limits = Limits { time, ..LIMITS };
        // Nobody answers the second try.
        let (result, _) = downloaded(vec![Vec::new()], &limits).await;
        let slow = Error::TookTooLong;
        assert!(matches!(result, Err(DownloadError::GitHub(error)) if error == slow));
    }

    #[tokio::test]
    async fn gh_7_an_answer_that_makes_no_sense_is_not_quoted() {
        let answer = b"HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n\"ghs_not_a_real_token\"";
        let (_dir, wire) = scripted(vec![answer.to_vec()]);
        let error = error_of(wire.ask::<u32>(&get("/")).await);
        assert!(!format!("{error} {error:?}").contains("ghs_"));
    }
}
