//! A pretend GitHub that answers from memory (GH-40). Simulation mode and the tests use it.
//!
//! It is served on a Unix domain socket, so it opens no network port.
//!
//! To add a call: add it to [`Call`], and add its route in [`FakeGitHub::router`].
//!
//! GitHub's own runner talks to GitHub too. The pretend one does so by calling
//! [`FakeGitHub::register`].

use std::collections::{HashMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use axum::body::{Body, to_bytes};
use axum::extract::{Path, Query, Request, State};
use axum::http::header::{AUTHORIZATION, HOST, LINK, LOCATION, RETRY_AFTER, USER_AGENT};
use axum::http::{HeaderMap, HeaderName, StatusCode, Uri};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, delete, get, post, put};
use axum::{Json, Router};
use fartlek_core::Repository;
use fartlek_core::package::{MachineKind, RunnerVersion, Sha256};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::UnixListener;

use crate::refusal::{ACCEPTED_PERMISSIONS, SINGLE_SIGN_ON, TOKEN_SCOPES};

/// The only token the fake accepts. It is no secret: it opens nothing.
pub const PRETEND_TOKEN: &str = "pretend-token";

/// Who [`PRETEND_TOKEN`] belongs to.
pub const PRETEND_LOGIN: &str = "pretend-person";

/// The repositories there are from the start, and whether [`PRETEND_LOGIN`] administers them.
pub const PRETEND_REPOSITORIES: [(&str, bool); 3] = [
    ("pretend-person/app", true),
    ("pretend-org/website", true),
    ("someone-else/library", false),
];

/// The link that single sign-on is authorised with.
pub const PRETEND_SSO_LINK: &str =
    "https://github.com/orgs/pretend-org/sso?authorization_request=pretend";

/// How many calls it remembers for [`FakeGitHub::asked`].
const REMEMBERED: usize = 1000;

/// The version of GitHub's runner that is newest at the start. It is newer than any real one.
pub const PRETEND_VERSION: &str = "2.999.0";

/// The calls it answers, for choosing which one goes wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    WhoAmI,
    Repositories,
    Repository,
    RegistrationToken,
    RemovalToken,
    Runners,
    SetLabels,
    ForgetRunner,
    NewestRelease,
    Release,
    Download,
    /// Only GitHub's runner makes it. Here it is no HTTP call, but [`FakeGitHub::register`].
    RegisterRunner,
    /// The same, when it is told to take its registration back: [`FakeGitHub::unregister`].
    UnregisterRunner,
}

impl Call {
    pub const ALL: [Self; 13] = [
        Self::WhoAmI,
        Self::Repositories,
        Self::Repository,
        Self::RegistrationToken,
        Self::RemovalToken,
        Self::Runners,
        Self::SetLabels,
        Self::ForgetRunner,
        Self::NewestRelease,
        Self::Release,
        Self::Download,
        Self::RegisterRunner,
        Self::UnregisterRunner,
    ];

    /// Its name, as the GitHub spec writes it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::WhoAmI => "GET /user",
            Self::Repositories => "GET /user/repos",
            Self::Repository => "GET /repos/{owner}/{repo}",
            Self::RegistrationToken => {
                "POST /repos/{owner}/{repo}/actions/runners/registration-token"
            }
            Self::RemovalToken => "POST /repos/{owner}/{repo}/actions/runners/remove-token",
            Self::Runners => "GET /repos/{owner}/{repo}/actions/runners",
            Self::SetLabels => "PUT /repos/{owner}/{repo}/actions/runners/{id}/labels",
            Self::ForgetRunner => "DELETE /repos/{owner}/{repo}/actions/runners/{id}",
            Self::NewestRelease => "GET /repos/actions/runner/releases/latest",
            Self::Release => "GET /repos/actions/runner/releases/tags/{tag}",
            Self::Download => "GET /actions/runner/releases/download/{tag}/{name}",
            Self::RegisterRunner => "POST /actions/runner-registration",
            Self::UnregisterRunner => {
                "DELETE /repos/{owner}/{repo}/actions/runners/{id} from the runner itself"
            }
        }
    }

    /// Whether Fartlek makes it. GitHub's runner makes the others.
    pub const fn is_fartleks(self) -> bool {
        !matches!(self, Self::RegisterRunner | Self::UnregisterRunner)
    }

    /// Whether only someone who is signed in may make it.
    pub const fn needs_token(self) -> bool {
        self.is_fartleks() && !matches!(self, Self::NewestRelease | Self::Release | Self::Download)
    }

    /// What GitHub says that a fine-grained token needs for it.
    const fn accepted_permissions(self) -> &'static str {
        match self {
            Self::WhoAmI => "",
            Self::Repositories | Self::Repository => "metadata=read",
            Self::Runners => "administration=read",
            Self::RegistrationToken | Self::RemovalToken | Self::SetLabels | Self::ForgetRunner => {
                "administration=write"
            }
            Self::NewestRelease | Self::Release | Self::Download => "contents=read",
            // They take a runner's token, which has no permissions.
            Self::RegisterRunner | Self::UnregisterRunner => "",
        }
    }
}

/// What goes wrong with a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// It is refused, because a fine-grained token lacks a permission.
    Refuse,
    /// It is refused, because a classic token lacks a scope.
    LackScope,
    /// It is refused, because the token is not authorised for single sign-on.
    NeedSingleSignOn,
    /// The token is one that GitHub does not know.
    BadToken,
    /// GitHub acts as if the thing did not exist.
    Hide,
    /// There were too many calls. GitHub asks to be left alone this long, in whole seconds.
    RateLimit(Duration),
    /// It is answered this much later.
    Slow(Duration),
    /// The connection breaks in the middle of the answer.
    BreakOff,
    /// GitHub itself is broken. It asks to be tried again right away, so that nobody waits.
    Fail,
}

/// A call that was made, without the token it had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub call: Call,
    pub user_agent: Option<String>,
    pub api_version: Option<String>,
    pub with_token: bool,
}

/// Why a runner was not registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotRegistered {
    /// GitHub answered with this status, such as 404 for a token it does not know.
    Refused(u16),
    /// It has a runner with that name, and was not asked to replace it.
    NameTaken,
}

/// The pretend GitHub. Clones are the same one, so a test keeps one to change things while
/// another is served.
#[derive(Clone)]
pub struct FakeGitHub {
    state: Arc<Mutex<World>>,
}

#[derive(Default)]
struct World {
    faults: HashMap<Call, Planned>,
    asked: VecDeque<Asked>,
    repositories: Vec<Known>,
    /// Old names, with the new ones.
    renamed: Vec<(Repository, Repository)>,
    /// Oldest first.
    releases: Vec<PretendRelease>,
    /// Which repository each registration token is for.
    registration_tokens: HashMap<String, Repository>,
    /// The same for the tokens that take a registration back.
    removal_tokens: HashMap<String, Repository>,
    /// How many runners and tokens it has made. Each gets the next number.
    made: u64,
}

/// A release of GitHub's runner that is only pretend. A test may change it in any way.
#[derive(Clone, Debug)]
pub struct PretendRelease {
    pub version: RunnerVersion,
    /// Has a checksum for each package, as the notes of a real one do.
    pub notes: String,
    pub packages: Vec<PretendPackage>,
}

#[derive(Clone, Debug)]
pub struct PretendPackage {
    pub name: String,
    /// Not a real archive. It is always the same for one version and kind of machine.
    pub content: Vec<u8>,
    /// How large GitHub says it is.
    pub size: u64,
    pub digest: Option<String>,
}

impl PretendRelease {
    fn new(version: RunnerVersion) -> Self {
        let mut notes = "## SHA-256 Checksums\n\n".to_owned();
        let packages = MachineKind::ALL.map(|kind| {
            let name = version.package(kind);
            // Long enough to arrive in more than one piece.
            let content = format!("This only pretends to be {name}.\n").repeat(5000);
            let content = content.into_bytes();
            let checksum = checksum(&content);
            let kind = kind.name();
            notes +=
                &format!("- {name} <!-- BEGIN SHA {kind} -->{checksum}<!-- END SHA {kind} -->\n");
            PretendPackage {
                name,
                size: content.len() as u64,
                content,
                digest: Some(format!("sha256:{checksum}")),
            }
        });
        Self {
            version,
            notes,
            packages: packages.into(),
        }
    }

    fn json(&self) -> Value {
        let file = |package: &PretendPackage| {
            json!({
                "name": package.name,
                "size": package.size,
                "digest": package.digest,
            })
        };
        let files: Vec<_> = self.packages.iter().map(file).collect();
        json!({ "tag_name": self.version.tag(), "body": self.notes, "assets": files })
    }
}

fn checksum(content: &[u8]) -> Sha256 {
    let mut bytes = [0; 32];
    bytes.copy_from_slice(digest(&SHA256, content).as_ref());
    Sha256(bytes)
}

struct Planned {
    fault: Fault,
    /// How many more times, or for ever.
    times: Option<u32>,
}

struct Known {
    repository: Repository,
    administrator: bool,
    runners: Vec<KnownRunner>,
}

struct KnownRunner {
    id: u64,
    name: String,
    /// The ones that a person chose.
    labels: Vec<String>,
}

impl Default for FakeGitHub {
    fn default() -> Self {
        let fake = Self {
            state: Arc::default(),
        };
        for (name, administrator) in PRETEND_REPOSITORIES {
            // They are all names, and a test looks each of them up.
            if let Ok(repository) = Repository::parse(name) {
                fake.add_repository(repository, administrator);
            }
        }
        if let Some(version) = RunnerVersion::parse(PRETEND_VERSION) {
            fake.publish(version);
        }
        fake
    }
}

impl FakeGitHub {
    /// Makes the next `call` go wrong. Later ones work.
    pub fn fault_next(&self, call: Call, fault: Fault) {
        self.fault_times(call, fault, 1);
    }

    /// Makes the next `times` of `call` go wrong.
    pub fn fault_times(&self, call: Call, fault: Fault, times: u32) {
        let times = Some(times);
        self.world().faults.insert(call, Planned { fault, times });
    }

    /// Makes every `call` go wrong, until [`recover`](Self::recover).
    pub fn fault_always(&self, call: Call, fault: Fault) {
        let times = None;
        self.world().faults.insert(call, Planned { fault, times });
    }

    /// Makes `call` work again.
    pub fn recover(&self, call: Call) {
        self.world().faults.remove(&call);
    }

    /// The calls that were made, oldest first. It forgets the oldest after a thousand.
    pub fn asked(&self) -> Vec<Asked> {
        self.world().asked.iter().cloned().collect()
    }

    /// Adds a repository that the pretend person can see.
    pub fn add_repository(&self, repository: Repository, administrator: bool) {
        self.world().repositories.push(Known {
            repository,
            administrator,
            runners: Vec::new(),
        });
    }

    /// Gives a repository another name. The old one leads to the new one.
    pub fn rename_repository(&self, old: &Repository, new: Repository) {
        let mut world = self.world();
        if let Some(known) = world.known(old) {
            known.repository = new.clone();
            world.renamed.push((old.clone(), new));
        }
    }

    /// Adds a runner, as if one had registered itself, and gives back its id. `None` if there
    /// is no such repository.
    pub fn add_runner(&self, to: &Repository, name: &str, labels: &[&str]) -> Option<u64> {
        let mut world = self.world();
        let id = world.next_number();
        world.known(to)?.runners.push(KnownRunner {
            id,
            name: name.to_owned(),
            labels: labels.iter().map(|&label| label.to_owned()).collect(),
        });
        Some(id)
    }

    /// Registers a runner, as GitHub's runner does when it is configured. The token has to be a
    /// registration token for this very repository.
    pub async fn register(
        &self,
        to: &Repository,
        token: &str,
        name: &str,
        labels: &[&str],
        replace: bool,
    ) -> Result<u64, NotRegistered> {
        match self.take_fault(Call::RegisterRunner) {
            None => {}
            Some(Fault::Slow(time)) => tokio::time::sleep(time).await,
            Some(Fault::BadToken) => return Err(NotRegistered::Refused(401)),
            Some(Fault::Hide) => return Err(NotRegistered::Refused(404)),
            Some(Fault::RateLimit(_)) => return Err(NotRegistered::Refused(429)),
            Some(Fault::BreakOff | Fault::Fail) => return Err(NotRegistered::Refused(503)),
            Some(Fault::Refuse | Fault::LackScope | Fault::NeedSingleSignOn) => {
                return Err(NotRegistered::Refused(403));
            }
        }
        let refused = NotRegistered::Refused(404);
        let mut world = self.world();
        if world.registration_tokens.get(token) != Some(to) {
            return Err(refused);
        }
        let id = world.next_number();
        let runners = &mut world.known(to).ok_or(refused)?.runners;
        let labels = labels.iter().map(|&label| label.to_owned()).collect();
        if let Some(taken) = runners.iter_mut().find(|runner| runner.name == name) {
            if !replace {
                return Err(NotRegistered::NameTaken);
            }
            taken.labels = labels;
            return Ok(taken.id);
        }
        let name = name.to_owned();
        runners.push(KnownRunner { id, name, labels });
        Ok(id)
    }

    /// Takes a runner's registration back, as GitHub's runner does when it is told to. The token
    /// has to be a removal token for this very repository. The error is the status that GitHub
    /// answers with, which is 404 if it does not know the runner.
    pub async fn unregister(&self, from: &Repository, token: &str, id: u64) -> Result<(), u16> {
        match self.take_fault(Call::UnregisterRunner) {
            None => {}
            Some(Fault::Slow(time)) => tokio::time::sleep(time).await,
            Some(Fault::BadToken) => return Err(401),
            Some(Fault::Hide) => return Err(404),
            Some(Fault::RateLimit(_)) => return Err(429),
            Some(Fault::BreakOff | Fault::Fail) => return Err(503),
            Some(Fault::Refuse | Fault::LackScope | Fault::NeedSingleSignOn) => return Err(403),
        }
        let mut world = self.world();
        if world.removal_tokens.get(token) != Some(from) {
            return Err(401);
        }
        let runners = &mut world.known(from).ok_or(404_u16)?.runners;
        let index = runners.iter().position(|runner| runner.id == id);
        runners.remove(index.ok_or(404_u16)?);
        Ok(())
    }

    /// Makes GitHub forget a runner by itself, as it does with one that was not connected for long.
    /// Returns whether it had one with this name.
    pub fn lose_runner(&self, of: &Repository, name: &str) -> bool {
        let mut world = self.world();
        let Some(known) = world.known(of) else {
            return false;
        };
        let before = known.runners.len();
        known.runners.retain(|runner| runner.name != name);
        known.runners.len() < before
    }

    /// The names of the runners that a repository has.
    pub fn runner_names(&self, of: &Repository) -> Vec<String> {
        let mut world = self.world();
        let runners = world.known(of).map(|known| &known.runners);
        let names = runners.into_iter().flatten();
        names.map(|runner| runner.name.clone()).collect()
    }

    /// Makes a registration token, as if somebody had asked for one.
    pub fn make_registration_token(&self, to: &Repository) -> String {
        self.world().registration_token(to)
    }

    /// Makes a removal token, as if somebody had asked for one.
    pub fn make_removal_token(&self, from: &Repository) -> String {
        self.world().removal_token(from)
    }

    /// Publishes another version of GitHub's runner. It is the newest from now on.
    pub fn publish(&self, version: RunnerVersion) {
        self.world().releases.push(PretendRelease::new(version));
    }

    /// Changes something about a release that was published. Nothing else about it changes, so
    /// a package whose content is changed no longer matches its checksum.
    pub fn edit_release(&self, version: RunnerVersion, edit: impl FnOnce(&mut PretendRelease)) {
        let mut world = self.world();
        let mut releases = world.releases.iter_mut();
        if let Some(release) = releases.find(|release| release.version == version) {
            edit(release);
        }
    }

    /// Answers whoever connects, until it is dropped.
    pub async fn serve(self, listener: UnixListener) -> io::Result<()> {
        axum::serve(listener, self.router()).await
    }

    fn router(&self) -> Router {
        let on = |call, answer: MethodRouter<Self>| {
            answer.layer(from_fn_with_state((self.clone(), call), before))
        };
        let runners = "/repos/{owner}/{repo}/actions/runners";
        Router::new()
            .route("/user", on(Call::WhoAmI, get(who_am_i)))
            .route("/user/repos", on(Call::Repositories, get(repositories)))
            .route(
                "/repos/{owner}/{repo}",
                on(Call::Repository, get(repository)),
            )
            .route(
                &format!("{runners}/registration-token"),
                on(Call::RegistrationToken, post(registration_token)),
            )
            .route(
                &format!("{runners}/remove-token"),
                on(Call::RemovalToken, post(removal_token)),
            )
            .route(runners, on(Call::Runners, get(list_runners)))
            .route(
                &format!("{runners}/{{id}}/labels"),
                on(Call::SetLabels, put(set_labels)),
            )
            .route(
                &format!("{runners}/{{id}}"),
                on(Call::ForgetRunner, delete(forget_runner)),
            )
            .route(
                "/repos/actions/runner/releases/latest",
                on(Call::NewestRelease, get(newest_release)),
            )
            .route(
                "/repos/actions/runner/releases/tags/{tag}",
                on(Call::Release, get(release)),
            )
            .route(
                "/actions/runner/releases/download/{tag}/{name}",
                on(Call::Download, get(download)),
            )
            .fallback(|| async { not_found() })
            .with_state(self.clone())
    }

    fn take_fault(&self, call: Call) -> Option<Fault> {
        let mut world = self.world();
        let planned = world.faults.get_mut(&call)?;
        let fault = planned.fault;
        if let Some(times) = &mut planned.times {
            *times = times.saturating_sub(1);
            if *times == 0 {
                world.faults.remove(&call);
            }
        }
        Some(fault)
    }

    fn remember(&self, call: Call, headers: &HeaderMap) {
        let text = |name: HeaderName| Some(headers.get(name)?.to_str().ok()?.to_owned());
        let asked = Asked {
            call,
            user_agent: text(USER_AGENT),
            api_version: text(HeaderName::from_static("x-github-api-version")),
            with_token: headers.contains_key(AUTHORIZATION),
        };
        let mut world = self.world();
        if world.asked.len() == REMEMBERED {
            world.asked.pop_front();
        }
        world.asked.push_back(asked);
    }

    /// Finds the repository for a call that only its administrators may make.
    fn administer<T>(
        &self,
        Place { owner, repo, .. }: &Place,
        uri: &Uri,
        then: impl FnOnce(&mut World, usize) -> T,
    ) -> Result<T, Response> {
        let mut world = self.world();
        let index = world.find(owner, repo, uri)?;
        if !world.repositories[index].administrator {
            let message = "Must have admin rights to Repository.";
            return Err(refusal(StatusCode::FORBIDDEN, message));
        }
        Ok(then(&mut world, index))
    }

    fn world(&self) -> MutexGuard<'_, World> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl World {
    fn next_number(&mut self) -> u64 {
        self.made += 1;
        self.made
    }

    fn runner_token(&mut self, kind: &str) -> String {
        format!("pretend-{kind}-token-{}", self.next_number())
    }

    fn registration_token(&mut self, to: &Repository) -> String {
        let token = self.runner_token("registration");
        self.registration_tokens.insert(token.clone(), to.clone());
        token
    }

    fn removal_token(&mut self, from: &Repository) -> String {
        let token = self.runner_token("removal");
        self.removal_tokens.insert(token.clone(), from.clone());
        token
    }

    fn known(&mut self, repository: &Repository) -> Option<&mut Known> {
        let mut known = self.repositories.iter_mut();
        known.find(|known| known.repository == *repository)
    }

    fn release(&self, tag: &str) -> Result<&PretendRelease, Response> {
        let mut releases = self.releases.iter();
        let release = releases.find(|release| release.version.tag() == tag);
        release.ok_or_else(not_found)
    }

    /// Where a repository is in the list. The error is GitHub's answer when it is not there,
    /// or is there under another name. Like GitHub, it ignores case.
    fn find(&self, owner: &str, repo: &str, uri: &Uri) -> Result<usize, Response> {
        let asked = format!("{owner}/{repo}");
        let is_asked =
            |repository: &Repository| repository.to_string().eq_ignore_ascii_case(&asked);
        let mut known = self.repositories.iter();
        if let Some(index) = known.position(|known| is_asked(&known.repository)) {
            return Ok(index);
        }
        let mut renamed = self.renamed.iter();
        let (_, new) = renamed
            .find(|(old, _)| is_asked(old))
            .ok_or_else(not_found)?;
        let path = uri.path_and_query().map_or("", |path| path.as_str());
        let path = path.replacen(&asked, &new.to_string(), 1);
        Err((StatusCode::TEMPORARY_REDIRECT, [(LOCATION, path)]).into_response())
    }
}

/// What every call has in common: its planned fault, and knowing who is calling.
async fn before(
    State((fake, call)): State<(FakeGitHub, Call)>,
    request: Request,
    next: Next,
) -> Response {
    fake.remember(call, request.headers());
    if let Some(fault) = fake.take_fault(call) {
        match fault {
            Fault::Slow(time) => tokio::time::sleep(time).await,
            Fault::BreakOff => return break_off(next.run(request).await).await,
            other => return faulty(call, other),
        }
    }
    let token = request.headers().get(AUTHORIZATION);
    let signed_in = token.is_some_and(|value| {
        let token = value.to_str().ok();
        token.and_then(|token| token.strip_prefix("Bearer ")) == Some(PRETEND_TOKEN)
    });
    if !signed_in && (call.needs_token() || token.is_some()) {
        return refusal(StatusCode::UNAUTHORIZED, "Bad credentials");
    }
    next.run(request).await
}

/// Sends the first half of an answer and then hangs up.
async fn break_off(answer: Response) -> Response {
    let (parts, body) = answer.into_parts();
    let mut half = to_bytes(body, usize::MAX).await.unwrap_or_default();
    half.truncate(half.len() / 2);
    let pieces = [Ok(half), Err(io::Error::other("told to break off here"))];
    Response::from_parts(parts, Body::from_stream(tokio_stream::iter(pieces)))
}

fn faulty(call: Call, fault: Fault) -> Response {
    match fault {
        Fault::Refuse => {
            let message = "Resource not accessible by personal access token";
            let header = [(ACCEPTED_PERMISSIONS, call.accepted_permissions())];
            (header, refusal(StatusCode::FORBIDDEN, message)).into_response()
        }
        Fault::LackScope => {
            let message = "Must have admin rights to Repository.";
            let header = [(TOKEN_SCOPES, "gist, public_repo")];
            (header, refusal(StatusCode::FORBIDDEN, message)).into_response()
        }
        Fault::NeedSingleSignOn => {
            let message = "Resource protected by organization SAML enforcement.";
            let header = [(SINGLE_SIGN_ON, format!("required; url={PRETEND_SSO_LINK}"))];
            (header, refusal(StatusCode::FORBIDDEN, message)).into_response()
        }
        Fault::BadToken => refusal(StatusCode::UNAUTHORIZED, "Bad credentials"),
        Fault::Hide => not_found(),
        Fault::RateLimit(wait) => {
            let message = "You have exceeded a secondary rate limit.";
            let header = [(RETRY_AFTER, wait.as_secs().to_string())];
            (header, refusal(StatusCode::FORBIDDEN, message)).into_response()
        }
        Fault::Slow(_) | Fault::BreakOff | Fault::Fail => {
            let answer = refusal(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
            ([(RETRY_AFTER, "0")], answer).into_response()
        }
    }
}

fn refusal(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "message": message }))).into_response()
}

fn not_found() -> Response {
    refusal(StatusCode::NOT_FOUND, "Not Found")
}

/// The parts of a path. A call without a runner's id has 0.
#[derive(Deserialize)]
struct Place {
    owner: String,
    repo: String,
    #[serde(default)]
    id: u64,
}

#[derive(Deserialize)]
struct Page {
    #[serde(default = "Page::first")]
    page: usize,
    #[serde(default = "Page::size")]
    per_page: usize,
}

impl Page {
    const fn first() -> usize {
        1
    }

    const fn size() -> usize {
        30
    }

    /// One page of a list, and the link to the next if there is one.
    fn of(&self, all: &[Value], uri: &Uri, headers: &HeaderMap) -> (HeaderMap, Vec<Value>) {
        let size = self.per_page.clamp(1, 100);
        let mut pages = all.chunks(size).skip(self.page.saturating_sub(1));
        let items = pages.next().unwrap_or_default().to_vec();
        let mut link = HeaderMap::new();
        if pages.next().is_some() {
            let host = headers.get(HOST).and_then(|host| host.to_str().ok());
            let address = format!("http://{}{}", host.unwrap_or_default(), uri.path());
            let page = |page| format!("<{address}?per_page={size}&page={page}>");
            let last = all.len().div_ceil(size);
            let (next, last) = (page(self.page + 1), page(last));
            let text = format!("{next}; rel=\"next\", {last}; rel=\"last\"");
            link.extend(text.parse().ok().map(|text| (LINK, text)));
        }
        (link, items)
    }
}

async fn who_am_i() -> Json<Value> {
    Json(json!({ "login": PRETEND_LOGIN, "id": 1, "type": "User" }))
}

async fn repositories(
    State(fake): State<FakeGitHub>,
    Query(page): Query<Page>,
    uri: Uri,
    headers: HeaderMap,
) -> impl IntoResponse {
    let all: Vec<_> = fake.world().repositories.iter().map(Known::json).collect();
    let (link, items) = page.of(&all, &uri, &headers);
    (link, Json(items))
}

async fn repository(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    let world = fake.world();
    let index = world.find(&place.owner, &place.repo, &uri)?;
    Ok(Json(world.repositories[index].json()))
}

/// No two tokens are the same, so a test can see that none is used twice.
async fn registration_token(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<impl IntoResponse, Response> {
    let token = fake.administer(&place, &uri, |world, index| {
        let to = world.repositories[index].repository.clone();
        world.registration_token(&to)
    })?;
    Ok(runner_token(&token))
}

async fn removal_token(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<impl IntoResponse, Response> {
    let token = fake.administer(&place, &uri, |world, index| {
        let from = world.repositories[index].repository.clone();
        world.removal_token(&from)
    })?;
    Ok(runner_token(&token))
}

fn runner_token(token: &str) -> (StatusCode, Json<Value>) {
    let answer = json!({ "token": token, "expires_at": "2099-01-01T00:00:00Z" });
    (StatusCode::CREATED, Json(answer))
}

async fn list_runners(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    Query(page): Query<Page>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<impl IntoResponse, Response> {
    let all: Vec<_> = fake.administer(&place, &uri, |world, index| {
        let runners = &world.repositories[index].runners;
        runners.iter().map(KnownRunner::json).collect()
    })?;
    let (link, items) = page.of(&all, &uri, &headers);
    let answer = json!({ "total_count": all.len(), "runners": items });
    Ok((link, Json(answer)))
}

#[derive(Deserialize)]
struct Labels {
    labels: Vec<String>,
}

async fn set_labels(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
    Json(Labels { labels }): Json<Labels>,
) -> Result<Json<Value>, Response> {
    let labels = fake.administer(&place, &uri, |world, index| {
        let mut runners = world.repositories[index].runners.iter_mut();
        let runner = runners.find(|runner| runner.id == place.id)?;
        runner.labels = labels;
        Some(runner.labels())
    })?;
    let labels = labels.ok_or_else(not_found)?;
    Ok(Json(
        json!({ "total_count": labels.len(), "labels": labels }),
    ))
}

async fn forget_runner(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<StatusCode, Response> {
    let forgotten = fake.administer(&place, &uri, |world, index| {
        let runners = &mut world.repositories[index].runners;
        let before = runners.len();
        runners.retain(|runner| runner.id != place.id);
        runners.len() < before
    })?;
    if forgotten {
        Ok(StatusCode::NO_CONTENT)
    } else {
        Err(not_found())
    }
}

async fn newest_release(State(fake): State<FakeGitHub>) -> Result<Json<Value>, Response> {
    let world = fake.world();
    let newest = world.releases.last().ok_or_else(not_found)?;
    Ok(Json(newest.json()))
}

async fn release(
    State(fake): State<FakeGitHub>,
    Path(tag): Path<String>,
) -> Result<Json<Value>, Response> {
    let world = fake.world();
    Ok(Json(world.release(&tag)?.json()))
}

async fn download(
    State(fake): State<FakeGitHub>,
    Path((tag, name)): Path<(String, String)>,
) -> Result<Vec<u8>, Response> {
    let world = fake.world();
    let mut packages = world.release(&tag)?.packages.iter();
    let package = packages.find(|package| package.name == name);
    Ok(package.ok_or_else(not_found)?.content.clone())
}

impl Known {
    fn json(&self) -> Value {
        json!({
            "full_name": self.repository.to_string(),
            "permissions": { "admin": self.administrator, "push": true, "pull": true },
        })
    }
}

impl KnownRunner {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "os": "macOS",
            "status": "online",
            "busy": false,
            "labels": self.labels(),
        })
    }

    fn labels(&self) -> Vec<Value> {
        let own = ["self-hosted", "macOS", "ARM64"].map(|label| (label, "read-only"));
        let chosen = self.labels.iter().map(|label| (label.as_str(), "custom"));
        own.into_iter()
            .chain(chosen)
            .map(|(name, kind)| json!({ "name": name, "type": kind }))
            .collect()
    }
}
