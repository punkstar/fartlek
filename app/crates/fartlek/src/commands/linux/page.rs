//! The page that hands GitHub what an App is to be, and gets the code for it back (LNX-36, LNX-38).
//!
//! It is served on this machine's own address only. Another user of this machine, such as the one that
//! jobs run as, can reach that too. So every address has a part that cannot be guessed, and what comes
//! back has to carry a second one, which only the page and GitHub were given.

use std::io;
use std::net::Ipv4Addr;
use std::time::Duration;

use fartlek_github::is_code;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

/// A browser sends its question at once, and takes the answer at once.
const PATIENCE: Duration = Duration::from_secs(10);
/// More than a browser needs to ask for one of these.
const LONGEST_HEAD: usize = 16 * 1024;

const HOMEPAGE: &str = "https://fartlek.nickjones.app";

/// Whom the App is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Whose {
    /// A person, who is the one that is signed in to GitHub in the browser.
    Person,
    /// This organisation.
    Organisation(String),
}

/// What the App is to be.
#[derive(Clone, Debug)]
pub struct Plan {
    pub whose: Whose,
    /// Whether it is for runners of a whole organisation, and not for those of repositories.
    pub whole_organisation: bool,
}

impl Plan {
    /// Where GitHub takes it.
    fn form(&self) -> String {
        match &self.whose {
            Whose::Person => "https://github.com/settings/apps/new".to_owned(),
            Whose::Organisation(name) => {
                format!("https://github.com/organizations/{name}/settings/apps/new")
            }
        }
    }

    /// The name of its one permission.
    pub const fn permission(&self) -> &'static str {
        match self.whole_organisation {
            true => "Self-hosted runners",
            false => "Administration",
        }
    }

    /// What GitHub reads. `number` makes the name one that nobody has, as GitHub wants it.
    fn manifest(&self, back: &str, number: &str) -> Value {
        let permission = match self.whole_organisation {
            true => "organization_self_hosted_runners",
            false => "administration",
        };
        json!({
            "name": format!("Fartlek Linux {number}"),
            "url": HOMEPAGE,
            // GitHub wants an address even for one that is turned off.
            "hook_attributes": { "url": HOMEPAGE, "active": false },
            "redirect_url": back,
            "public": false,
            "default_permissions": { permission: "write" },
        })
    }
}

/// A browser that is back from GitHub with a code, and waits for where to go next.
pub struct Back {
    pub code: String,
    answer: oneshot::Sender<Answer>,
}

impl Back {
    /// Sends the browser on.
    pub fn go_to(self, address: &str) {
        let _ = self.answer.send(Answer::go_to(address));
    }

    /// Tells the person something. It is one sentence or more.
    pub fn say(self, title: &str, text: &str) {
        let _ = self.answer.send(Answer::page(title, text));
    }
}

/// The page, for as long as this is there.
pub struct Page {
    address: String,
    port: u16,
    back: mpsc::Receiver<Back>,
    serving: tokio::task::JoinHandle<()>,
}

impl Drop for Page {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

/// What answers need to know.
struct Site {
    plan: Plan,
    host: String,
    secret: String,
    state: String,
    number: String,
    /// The code that the pretend GitHub gives, on a pretend machine. Then nobody goes to the real one.
    pretend_code: Option<String>,
}

/// 16 random bytes, in letters and digits.
fn unguessable() -> io::Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Page {
    pub async fn serve(plan: Plan, pretend_code: Option<String>) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let port = listener.local_addr()?.port();
        let site = Site {
            plan,
            host: format!("127.0.0.1:{port}"),
            secret: unguessable()?,
            state: unguessable()?,
            number: unguessable()?[..6].to_owned(),
            pretend_code,
        };
        let address = site.address("");
        let (send, back) = mpsc::channel(1);
        let serving = tokio::spawn(answer_all(listener, std::sync::Arc::new(site), send));
        Ok(Self {
            address,
            port,
            back,
            serving,
        })
    }

    /// What to open in a browser.
    pub fn address(&self) -> &str {
        &self.address
    }

    pub const fn port(&self) -> u16 {
        self.port
    }

    /// Waits for a browser that comes back from GitHub. `None` if none can come any more.
    pub async fn next(&mut self) -> Option<Back> {
        self.back.recv().await
    }
}

async fn answer_all(listener: TcpListener, site: std::sync::Arc<Site>, back: mpsc::Sender<Back>) {
    loop {
        let Ok((connection, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let (site, back) = (site.clone(), back.clone());
        // A browser also opens connections on which it asks nothing, so none waits for another.
        tokio::spawn(async move {
            // Whoever hangs up gets no answer.
            let _ = site.talk(connection, back).await;
        });
    }
}

struct Answer {
    status: &'static str,
    headers: String,
    body: String,
}

impl Answer {
    fn nothing() -> Self {
        Self {
            status: "404 Not Found",
            headers: String::new(),
            body: String::new(),
        }
    }

    fn go_to(address: &str) -> Self {
        Self {
            status: "303 See Other",
            headers: format!("Location: {address}\r\n"),
            body: String::new(),
        }
    }

    fn page(title: &str, text: &str) -> Self {
        Self::html(title, &format!("<p>{}</p>", escaped(text)), "")
    }

    /// `more` is HTML already. `nonce` is what its script carries, if it has one.
    fn html(title: &str, more: &str, nonce: &str) -> Self {
        let title = escaped(title);
        let script = match nonce {
            "" => String::new(),
            nonce => format!("script-src 'nonce-{nonce}'; "),
        };
        Self {
            status: "200 OK",
            headers: format!(
                "Content-Type: text/html; charset=utf-8\r\nContent-Security-Policy: default-src \
                 'none'; {script}style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors \
                 'none'\r\n"
            ),
            body: format!(
                "<!doctype html>\n<html lang=\"en\">\n<meta name=\"viewport\" \
                 content=\"width=device-width\">\n<meta name=\"color-scheme\" content=\"light \
                 dark\">\n<title>{title}</title>\n<style>body {{ font: 1rem/1.5 system-ui, \
                 sans-serif; max-width: 34rem; margin: 15vh auto; padding: 0 1rem }} button {{ \
                 font: inherit; padding: .5rem 1rem }}</style>\n<h1>{title}</h1>\n{more}\n</html>\n"
            ),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let Self {
            status,
            headers,
            body,
        } = self;
        let length = body.len();
        format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {length}\r\nCache-Control: no-store\r\n\
             X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{body}"
        )
        .into_bytes()
    }
}

/// For a place between tags, or in an attribute with quotes around it.
fn escaped(text: &str) -> String {
    let mut escaped = String::new();
    for c in text.chars() {
        match c {
            '&' => escaped += "&amp;",
            '<' => escaped += "&lt;",
            '>' => escaped += "&gt;",
            '"' => escaped += "&quot;",
            '\'' => escaped += "&#39;",
            c => escaped.push(c),
        }
    }
    escaped
}

/// What a browser asks for.
struct Asked {
    method: String,
    /// Without the question mark and what is after it.
    path: String,
    query: String,
    host: String,
}

impl Asked {
    fn read(head: &str) -> Option<Self> {
        let mut lines = head.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let (method, address) = (first.next()?, first.next()?);
        let (path, query) = address.split_once('?').unwrap_or((address, ""));
        let mut headers = lines.filter_map(|line| line.split_once(':'));
        let (_, host) = headers.find(|(name, _)| name.eq_ignore_ascii_case("host"))?;
        Some(Self {
            method: method.to_owned(),
            path: path.to_owned(),
            query: query.to_owned(),
            host: host.trim().to_owned(),
        })
    }

    fn parameter(&self, name: &str) -> Option<&str> {
        let mut pairs = self
            .query
            .split('&')
            .filter_map(|pair| pair.split_once('='));
        pairs
            .find(|(found, _)| *found == name)
            .map(|(_, value)| value)
    }
}

/// Reads up to the empty line. `None` if there is none.
async fn head(connection: &mut TcpStream) -> io::Result<Option<String>> {
    let mut read = vec![];
    let mut piece = [0; 4096];
    while read.len() < LONGEST_HEAD {
        let length = connection.read(&mut piece).await?;
        if length == 0 {
            break;
        }
        read.extend_from_slice(&piece[..length]);
        if let Some(end) = read.windows(4).position(|four| four == b"\r\n\r\n") {
            return Ok(String::from_utf8(read[..end].to_vec()).ok());
        }
    }
    Ok(None)
}

impl Site {
    fn address(&self, rest: &str) -> String {
        format!("http://{}/{}{rest}", self.host, self.secret)
    }

    async fn talk(&self, mut connection: TcpStream, back: mpsc::Sender<Back>) -> io::Result<()> {
        let head = timeout(PATIENCE, head(&mut connection)).await??;
        let asked = head.as_deref().and_then(Asked::read);
        let answer = match asked {
            Some(asked) => self.answer(&asked, back).await,
            None => Answer::nothing(),
        };
        timeout(PATIENCE, async {
            connection.write_all(&answer.bytes()).await?;
            connection.shutdown().await?;
            // What it still sends is read, or it might not get to read the answer.
            tokio::io::copy(&mut connection.take(1 << 20), &mut tokio::io::sink()).await
        })
        .await??;
        Ok(())
    }

    async fn answer(&self, asked: &Asked, back: mpsc::Sender<Back>) -> Answer {
        // With another name for this machine, it is a website that asks (DNS rebinding).
        if asked.host != self.host {
            return Answer::nothing();
        }
        let path = asked.path.strip_prefix('/').unwrap_or_default();
        let Some(rest) = path.strip_prefix(self.secret.as_str()) else {
            return Answer::nothing();
        };
        match (&*asked.method, rest) {
            ("GET", "") => self.start(),
            ("POST", "/github") => self.pretend_github(asked),
            ("GET", "/made") => self.made(asked, back).await,
            _ => Answer::nothing(),
        }
    }

    /// The page that hands GitHub the plan. It goes on by itself, and the button is for a browser that
    /// runs no scripts.
    fn start(&self) -> Answer {
        let Ok(nonce) = unguessable() else {
            return Answer::nothing();
        };
        let form = match self.pretend_code {
            Some(_) => self.address("/github"),
            None => self.plan.form(),
        };
        let manifest = self.plan.manifest(&self.address("/made"), &self.number);
        let more = format!(
            "<p>GitHub opens next. Press “Create GitHub App” there, and then choose the \
             repositories that get Linux runners.</p>\n<form method=\"post\" \
             action=\"{form}?state={}\">\n<input type=\"hidden\" name=\"manifest\" \
             value=\"{}\">\n<button>Go on to GitHub</button>\n</form>\n<script \
             nonce=\"{nonce}\">document.forms[0].submit()</script>",
            self.state,
            escaped(&manifest.to_string()),
        );
        Answer::html("Connect GitHub to Fartlek", &more, &nonce)
    }

    /// What GitHub does once the person has pressed "Create".
    fn pretend_github(&self, asked: &Asked) -> Answer {
        match (&self.pretend_code, asked.parameter("state")) {
            (Some(code), Some(state)) => {
                let back = self.address("/made");
                Answer::go_to(&format!("{back}?code={code}&state={state}"))
            }
            _ => Answer::nothing(),
        }
    }

    async fn made(&self, asked: &Asked, back: mpsc::Sender<Back>) -> Answer {
        let code = asked.parameter("code").filter(|code| is_code(code));
        let (Some(code), Some(state)) = (code, asked.parameter("state")) else {
            return Answer::nothing();
        };
        if state != self.state {
            return Answer::nothing();
        }
        let (answer, answered) = oneshot::channel();
        let code = code.to_owned();
        let sent = back.send(Back { code, answer }).await;
        let answered = match sent {
            Ok(()) => answered.await.ok(),
            Err(_) => None,
        };
        answered.unwrap_or_else(|| {
            Answer::page(
                "Fartlek has stopped",
                "Look at the terminal for what happened.",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn ask(port: u16, text: &str) -> String {
        let mut connection = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await;
        let connection = connection.as_mut().expect("it listens");
        connection.write_all(text.as_bytes()).await.expect("sent");
        let mut answer = String::new();
        let read = connection.read_to_string(&mut answer);
        read.await.expect("an answer");
        answer
    }

    async fn get(port: u16, path: &str) -> String {
        let host = format!("127.0.0.1:{port}");
        ask(
            port,
            &format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n"),
        )
        .await
    }

    fn person() -> Plan {
        Plan {
            whose: Whose::Person,
            whole_organisation: false,
        }
    }

    fn path_of(page: &Page) -> String {
        let (_, path) = page.address().rsplit_once('/').expect("a path");
        format!("/{path}")
    }

    /// What is in an attribute of the page.
    fn between<'a>(text: &'a str, before: &str, after: &str) -> &'a str {
        let (_, rest) = text.split_once(before).expect(before);
        rest.split_once(after).expect(after).0
    }

    #[test]
    fn lnx_36_the_app_is_private_and_gets_one_permission() {
        let organisation = Plan {
            whose: Whose::Organisation("pretend-org".to_owned()),
            whole_organisation: true,
        };
        let form = organisation.form();
        assert_eq!(
            form,
            "https://github.com/organizations/pretend-org/settings/apps/new"
        );
        for (plan, permission) in [
            (person(), "administration"),
            (organisation, "organization_self_hosted_runners"),
        ] {
            let manifest = plan.manifest("http://127.0.0.1:1/a/made", "0a1b2c");
            assert_eq!(manifest["public"], false);
            assert_eq!(manifest["hook_attributes"]["active"], false);
            assert_eq!(
                manifest["default_permissions"],
                json!({ permission: "write" })
            );
            let name = manifest["name"].as_str().expect("a name");
            assert!(name.len() <= 34, "GitHub takes no longer one");
        }
    }

    #[tokio::test]
    async fn lnx_38_only_who_has_the_address_gets_the_page() {
        let page = Page::serve(person(), None).await.expect("a page");
        let (port, path) = (page.port(), path_of(&page));
        let start = get(port, &path).await;
        assert!(start.starts_with("HTTP/1.1 200"), "{start}");
        assert!(start.contains("action=\"https://github.com/settings/apps/new?state="));
        for other in ["/", "/made", "/favicon.ico", &path[..20]] {
            let answer = get(port, other).await;
            assert!(answer.starts_with("HTTP/1.1 404"), "{other}: {answer}");
        }
        let by_another_name = format!("GET {path} HTTP/1.1\r\nHost: evil.example:{port}\r\n\r\n");
        for odd in [&*by_another_name, "\r\n\r\n", "GET\r\n\r\n"] {
            let answer = ask(port, odd).await;
            assert!(answer.starts_with("HTTP/1.1 404"), "{odd}: {answer}");
        }
        // There is no pretend GitHub on a real machine.
        let host = format!("127.0.0.1:{port}");
        let post = format!("POST {path}/github?state=a HTTP/1.1\r\nHost: {host}\r\n\r\n");
        assert!(ask(port, &post).await.starts_with("HTTP/1.1 404"));
    }

    #[tokio::test]
    async fn lnx_38_a_code_counts_only_with_the_state() {
        let mut page = Page::serve(person(), None).await.expect("a page");
        let (port, path) = (page.port(), path_of(&page));
        let start = get(port, &path).await;
        let state = between(&start, "?state=", "\"").to_owned();
        for wrong in [
            "code=abc".to_owned(),
            "code=abc&state=".to_owned(),
            format!("code=abc&state={}", &path[1..]),
            format!("code=a/b&state={state}"),
            format!("state={state}"),
        ] {
            let answer = get(port, &format!("{path}/made?{wrong}")).await;
            assert!(answer.starts_with("HTTP/1.1 404"), "{wrong}: {answer}");
        }
        assert!(page.back.try_recv().is_err());

        let right = format!("{path}/made?code=abc&state={state}");
        let (answer, ()) = tokio::join!(get(port, &right), async {
            let back = page.next().await.expect("it is back");
            assert_eq!(back.code, "abc");
            back.go_to("https://github.com/apps/it/installations/new");
        });
        assert!(answer.starts_with("HTTP/1.1 303"), "{answer}");
        assert!(answer.contains("\r\nLocation: https://github.com/apps/it/installations/new\r\n"));
    }

    #[test]
    fn lnx_38_what_is_put_in_the_page_stays_text() {
        assert_eq!(escaped("<a b='\"&'>"), "&lt;a b=&#39;&quot;&amp;&#39;&gt;");
    }
}
