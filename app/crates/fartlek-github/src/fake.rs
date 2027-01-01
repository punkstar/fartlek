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
use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use axum::body::{Body, to_bytes};
use axum::extract::{Path, Query, Request, State};
use axum::http::header::{AUTHORIZATION, HOST, LINK, LOCATION, RETRY_AFTER, USER_AGENT};
use axum::http::{HeaderMap, HeaderName, StatusCode, Uri};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, delete, get, post, put};
use axum::{Json, Router};
use base64::Engine;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use crypto_box::SecretKey;
use fartlek_core::package::{MachineKind, RunnerVersion, Sha256};
use fartlek_core::{Organisation, Repository, Target};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::UnixListener;

use crate::CHECK_TOKEN_SECRET;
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

/// The organisations there are from the start, and whether [`PRETEND_LOGIN`] owns them.
pub const PRETEND_ORGANISATIONS: [(&str, bool); 2] = [("pretend-org", true), ("other-org", false)];

/// The runner groups that each organisation has. The first is the default one, which is also where the
/// runners of a repository are.
pub const PRETEND_GROUPS: [&str; 2] = ["Default", "Mac minis"];

/// The name of the pretend App (D-020).
pub const PRETEND_APP: &str = "pretend-app";

/// The link that single sign-on is authorised with.
pub const PRETEND_SSO_LINK: &str =
    "https://github.com/orgs/pretend-org/sso?authorization_request=pretend";

const NOT_ADMINISTRATOR: &str = "Must have admin rights to Repository.";
const NOT_OWNER: &str = "You must be an org admin or have the runners and runner groups \
                         fine-grained permission.";

/// How many calls it remembers for [`FakeGitHub::asked`].
const REMEMBERED: usize = 1000;

/// The version of GitHub's runner that is newest at the start. It is newer than any real one.
pub const PRETEND_VERSION: &str = "2.999.0";

/// The calls it answers, for choosing which one goes wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    WhoAmI,
    Repositories,
    Organisations,
    Repository,
    RegistrationToken,
    Runners,
    SetLabels,
    ForgetRunner,
    Organisation,
    OrganisationRegistrationToken,
    OrganisationRunners,
    OrganisationSetLabels,
    OrganisationForgetRunner,
    NewestRelease,
    Release,
    Download,
    App,
    Installation,
    OrganisationInstallation,
    InstallationToken,
    RunnerGroups,
    JitConfig,
    OrganisationJitConfig,
    LinuxImage,
    Account,
    AppMade,
    SecretsKey,
    CheckToken,
    SaveCheckToken,
    /// Only GitHub's runner makes it. Here it is no HTTP call, but [`FakeGitHub::register`].
    RegisterRunner,
}

impl Call {
    pub const ALL: [Self; 30] = [
        Self::WhoAmI,
        Self::Repositories,
        Self::Organisations,
        Self::Repository,
        Self::RegistrationToken,
        Self::Runners,
        Self::SetLabels,
        Self::ForgetRunner,
        Self::Organisation,
        Self::OrganisationRegistrationToken,
        Self::OrganisationRunners,
        Self::OrganisationSetLabels,
        Self::OrganisationForgetRunner,
        Self::NewestRelease,
        Self::Release,
        Self::Download,
        Self::App,
        Self::Installation,
        Self::OrganisationInstallation,
        Self::InstallationToken,
        Self::RunnerGroups,
        Self::JitConfig,
        Self::OrganisationJitConfig,
        Self::LinuxImage,
        Self::Account,
        Self::AppMade,
        Self::SecretsKey,
        Self::CheckToken,
        Self::SaveCheckToken,
        Self::RegisterRunner,
    ];

    /// Its name, as the GitHub spec writes it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::WhoAmI => "GET /user",
            Self::Repositories => "GET /user/repos",
            Self::Organisations => "GET /user/orgs",
            Self::Repository => "GET /repos/{owner}/{repo}",
            Self::RegistrationToken => {
                "POST /repos/{owner}/{repo}/actions/runners/registration-token"
            }
            Self::Runners => "GET /repos/{owner}/{repo}/actions/runners",
            Self::SetLabels => "PUT /repos/{owner}/{repo}/actions/runners/{id}/labels",
            Self::ForgetRunner => "DELETE /repos/{owner}/{repo}/actions/runners/{id}",
            Self::Organisation => "GET /orgs/{org}",
            Self::OrganisationRegistrationToken => {
                "POST /orgs/{org}/actions/runners/registration-token"
            }
            Self::OrganisationRunners => "GET /orgs/{org}/actions/runners",
            Self::OrganisationSetLabels => "PUT /orgs/{org}/actions/runners/{id}/labels",
            Self::OrganisationForgetRunner => "DELETE /orgs/{org}/actions/runners/{id}",
            Self::NewestRelease => "GET /repos/actions/runner/releases/latest",
            Self::Release => "GET /repos/actions/runner/releases/tags/{tag}",
            Self::Download => "GET /actions/runner/releases/download/{tag}/{name}",
            Self::App => "GET /app",
            Self::Installation => "GET /repos/{owner}/{repo}/installation",
            Self::OrganisationInstallation => "GET /orgs/{org}/installation",
            Self::InstallationToken => "POST /app/installations/{id}/access_tokens",
            Self::RunnerGroups => "GET /orgs/{org}/actions/runner-groups",
            Self::JitConfig => "POST /repos/{owner}/{repo}/actions/runners/generate-jitconfig",
            Self::OrganisationJitConfig => "POST /orgs/{org}/actions/runners/generate-jitconfig",
            Self::LinuxImage => "GET /punkstar/fartlek/releases/download/linux-image/{name}",
            Self::Account => "GET /users/{owner}",
            Self::AppMade => "POST /app-manifests/{code}/conversions",
            Self::SecretsKey => "GET /repos/{owner}/{repo}/actions/secrets/public-key",
            Self::CheckToken => "GET /repos/{owner}/{repo}/actions/secrets/RUNNER_CHECK_TOKEN",
            Self::SaveCheckToken => "PUT /repos/{owner}/{repo}/actions/secrets/RUNNER_CHECK_TOKEN",
            Self::RegisterRunner => "POST /actions/runner-registration",
        }
    }

    /// Whether Fartlek makes it. GitHub's runner makes the other one.
    pub const fn is_fartleks(self) -> bool {
        !matches!(self, Self::RegisterRunner)
    }

    const fn is_about_an_organisation(self) -> bool {
        matches!(
            self,
            Self::Organisation
                | Self::OrganisationRegistrationToken
                | Self::OrganisationRunners
                | Self::OrganisationSetLabels
                | Self::OrganisationForgetRunner
                | Self::OrganisationInstallation
                | Self::RunnerGroups
                | Self::OrganisationJitConfig
        )
    }

    /// Whether only someone who is signed in may make it.
    pub const fn needs_token(self) -> bool {
        self.is_fartleks()
            && !matches!(
                self,
                Self::NewestRelease
                    | Self::Release
                    | Self::Download
                    | Self::LinuxImage
                    | Self::Account
                    | Self::AppMade
            )
    }

    /// Whether Fartlek makes it as an App, for Linux runners (D-020).
    pub const fn is_an_apps(self) -> bool {
        self.needs_proof()
            || matches!(
                self,
                Self::RunnerGroups | Self::JitConfig | Self::OrganisationJitConfig
            )
    }

    /// Whether an App makes it as itself, with a proof in the place of a token.
    const fn needs_proof(self) -> bool {
        matches!(
            self,
            Self::App
                | Self::Installation
                | Self::OrganisationInstallation
                | Self::InstallationToken
        )
    }

    /// What GitHub says that a fine-grained token needs for it.
    const fn accepted_permissions(self) -> &'static str {
        match self {
            // Anyone may see that there is an organisation.
            Self::WhoAmI | Self::Organisation => "",
            // An App needs nothing for what is its own.
            Self::App
            | Self::Installation
            | Self::OrganisationInstallation
            | Self::InstallationToken => "",
            Self::Organisations => "members=read",
            Self::Repositories | Self::Repository => "metadata=read",
            Self::Runners => "administration=read",
            Self::RegistrationToken | Self::SetLabels | Self::ForgetRunner | Self::JitConfig => {
                "administration=write"
            }
            Self::OrganisationRunners | Self::RunnerGroups => {
                "organization_self_hosted_runners=read"
            }
            Self::OrganisationRegistrationToken
            | Self::OrganisationSetLabels
            | Self::OrganisationForgetRunner
            | Self::OrganisationJitConfig => "organization_self_hosted_runners=write",
            Self::NewestRelease | Self::Release | Self::Download | Self::LinuxImage => {
                "contents=read"
            }
            Self::SecretsKey | Self::CheckToken => "secrets=read",
            Self::SaveCheckToken => "secrets=write",
            // Anybody may ask.
            Self::Account | Self::AppMade => "",
            // It takes a registration token, which has no permissions.
            Self::RegisterRunner => "",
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
    /// GitHub understands the call and will not do it.
    Unprocessable,
    /// There were too many calls. GitHub asks to be left alone this long, in whole seconds.
    RateLimit(Duration),
    /// It is answered this much later.
    Slow(Duration),
    /// It waits until something else is said about the call. Only for
    /// [`fault_always`](FakeGitHub::fault_always).
    Hold,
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
    /// The target has no runner group with that name.
    NoSuchGroup,
    /// It has a runner with that name, and was not asked to replace it.
    NameTaken,
}

/// What GitHub's runner says about itself when it registers.
#[derive(Clone, Copy, Debug, Default)]
pub struct Registering<'a> {
    pub name: &'a str,
    pub labels: &'a [&'a str],
    /// Without one it goes to the default group.
    pub group: Option<&'a str>,
    pub replace: bool,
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
    targets: Vec<Known>,
    /// Old names, with the new ones.
    renamed: Vec<(Target, Target)>,
    /// Oldest first.
    releases: Vec<PretendRelease>,
    /// What each registration token is for.
    registration_tokens: HashMap<String, Target>,
    /// What an App asked for with each of its tokens, oldest first.
    app_tokens: Vec<(String, Value)>,
    /// What is open to everybody: repositories, and runner groups that take public ones.
    public: Vec<String>,
    /// Whose each App is, by its client id. Any other one is [`PRETEND_LOGIN`]'s.
    app_owners: HashMap<String, String>,
    /// What each repository's secret for the fallback action is, once it was decrypted.
    check_tokens: HashMap<String, String>,
    /// What was published for Linux machines, by name.
    linux_images: HashMap<String, Vec<u8>>,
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
    target: Target,
    /// Whether the pretend person may manage its runners.
    administrator: bool,
    runners: Vec<KnownRunner>,
}

struct KnownRunner {
    id: u64,
    name: String,
    /// The ones that a person chose.
    labels: Vec<String>,
    group: String,
    busy: bool,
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
        for (name, owner) in PRETEND_ORGANISATIONS {
            if let Ok(organisation) = Organisation::parse(name) {
                fake.add_target(organisation.into(), owner);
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
        self.add_target(repository.into(), administrator);
    }

    fn add_target(&self, target: Target, administrator: bool) {
        self.world().targets.push(Known {
            target,
            administrator,
            runners: Vec::new(),
        });
    }

    /// Makes a repository public, or opens a runner group of that name to public repositories.
    pub fn open_to_all(&self, name: &str) {
        self.world().public.push(name.to_owned());
    }

    /// What an App asked for when it got its tokens, oldest first.
    pub fn app_tokens(&self) -> Vec<Value> {
        let world = self.world();
        world
            .app_tokens
            .iter()
            .map(|(_, asked)| asked.clone())
            .collect()
    }

    /// Gives an App to somebody else.
    pub fn give_app(&self, id: &str, owner: &str) {
        let mut world = self.world();
        world.app_owners.insert(id.to_owned(), owner.to_owned());
    }

    /// The fallback action's token that a repository has as a secret, as GitHub gives it to a workflow.
    pub fn check_token_of(&self, repository: &Repository) -> Option<String> {
        let world = self.world();
        world.check_tokens.get(&repository.to_string()).cloned()
    }

    /// Publishes a file for Linux machines, in place of one with this name.
    pub fn publish_linux_image(&self, name: &str, content: Vec<u8>) {
        self.world().linux_images.insert(name.to_owned(), content);
    }

    /// Gives a repository another name. The old one leads to the new one.
    pub fn rename_repository(&self, old: &Repository, new: Repository) {
        let (old, new) = (Target::from(old.clone()), Target::from(new));
        let mut world = self.world();
        if let Some(known) = world.known(&old) {
            known.target = new.clone();
            world.renamed.push((old, new));
        }
    }

    /// Adds a runner, as if one had registered itself, and gives back its id. `None` if there
    /// is no such target.
    pub fn add_runner(&self, to: &Target, name: &str, labels: &[&str]) -> Option<u64> {
        let mut world = self.world();
        let id = world.next_number();
        world.known(to)?.runners.push(KnownRunner {
            id,
            name: name.to_owned(),
            labels: labels.iter().map(|&label| label.to_owned()).collect(),
            group: PRETEND_GROUPS[0].to_owned(),
            busy: false,
        });
        Some(id)
    }

    /// Registers a runner, as GitHub's runner does when it is configured. The token has to be a
    /// registration token for this very target.
    pub async fn register(
        &self,
        to: &Target,
        token: &str,
        runner: Registering<'_>,
    ) -> Result<u64, NotRegistered> {
        let Registering {
            name,
            labels,
            group,
            replace,
        } = runner;
        match self.take_fault(Call::RegisterRunner) {
            None => {}
            Some(Fault::Slow(time)) => tokio::time::sleep(time).await,
            Some(Fault::Hold) => self.released(Call::RegisterRunner).await,
            Some(Fault::BadToken) => return Err(NotRegistered::Refused(401)),
            Some(Fault::Hide) => return Err(NotRegistered::Refused(404)),
            Some(Fault::Unprocessable) => return Err(NotRegistered::Refused(422)),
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
        // Like GitHub, it does not tell capital letters apart.
        let group = group.unwrap_or(PRETEND_GROUPS[0]);
        let groups = match to {
            Target::Repository(_) => &PRETEND_GROUPS[..1],
            Target::Organisation(_) => &PRETEND_GROUPS[..],
        };
        let mut groups = groups.iter();
        let group = groups.find(|known| known.eq_ignore_ascii_case(group));
        let group = (*group.ok_or(NotRegistered::NoSuchGroup)?).to_owned();
        let id = world.next_number();
        let runners = &mut world.known(to).ok_or(refused)?.runners;
        let labels = labels.iter().map(|&label| label.to_owned()).collect();
        if let Some(taken) = runners.iter_mut().find(|runner| runner.name == name) {
            if !replace {
                return Err(NotRegistered::NameTaken);
            }
            (taken.labels, taken.group) = (labels, group);
            return Ok(taken.id);
        }
        let name = name.to_owned();
        runners.push(KnownRunner {
            id,
            name,
            labels,
            group,
            busy: false,
        });
        Ok(id)
    }

    /// Makes GitHub forget a runner by itself, as it does with one that was not connected for long.
    /// Returns whether it had one with this name.
    pub fn lose_runner(&self, of: &Target, name: &str) -> bool {
        let mut world = self.world();
        let Some(known) = world.known(of) else {
            return false;
        };
        let before = known.runners.len();
        known.runners.retain(|runner| runner.name != name);
        known.runners.len() < before
    }

    /// Gives every runner of a target a job, or takes it away.
    pub fn give_jobs(&self, of: &Target, busy: bool) {
        if let Some(known) = self.world().known(of) {
            for runner in &mut known.runners {
                runner.busy = busy;
            }
        }
    }

    /// The names of the runners that a target has.
    pub fn runner_names(&self, of: &Target) -> Vec<String> {
        let mut world = self.world();
        let runners = world.known(of).map(|known| &known.runners);
        let names = runners.into_iter().flatten();
        names.map(|runner| runner.name.clone()).collect()
    }

    /// The runner group that a runner of this target is in.
    pub fn group_of(&self, target: &Target, name: &str) -> Option<String> {
        let mut world = self.world();
        let mut runners = world.known(target)?.runners.iter();
        let runner = runners.find(|runner| runner.name == name)?;
        Some(runner.group.clone())
    }

    /// Makes a registration token, as if somebody had asked for one.
    pub fn make_registration_token(&self, to: &Target) -> String {
        self.world().registration_token(to)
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
        // Both kinds of target have the same calls, and the same answers.
        let runners = |of: &str, calls: [Call; 4]| {
            let runners = format!("{of}/actions/runners");
            let [token, list, labels, forget] = calls;
            Router::new()
                .route(
                    &format!("{runners}/registration-token"),
                    on(token, post(registration_token)),
                )
                .route(&runners, on(list, get(list_runners)))
                .route(
                    &format!("{runners}/{{id}}/labels"),
                    on(labels, put(set_labels)),
                )
                .route(
                    &format!("{runners}/{{id}}"),
                    on(forget, delete(forget_runner)),
                )
        };
        let of_repositories = [
            Call::RegistrationToken,
            Call::Runners,
            Call::SetLabels,
            Call::ForgetRunner,
        ];
        let of_organisations = [
            Call::OrganisationRegistrationToken,
            Call::OrganisationRunners,
            Call::OrganisationSetLabels,
            Call::OrganisationForgetRunner,
        ];
        Router::new()
            .route("/user", on(Call::WhoAmI, get(who_am_i)))
            .route("/user/repos", on(Call::Repositories, get(repositories)))
            .route("/user/orgs", on(Call::Organisations, get(organisations)))
            .route("/repos/{owner}/{repo}", on(Call::Repository, get(target)))
            .route("/orgs/{org}", on(Call::Organisation, get(target)))
            .route(
                "/repos/{owner}/{repo}/actions/secrets/public-key",
                on(Call::SecretsKey, get(secrets_key)),
            )
            .route(
                "/repos/{owner}/{repo}/actions/secrets/RUNNER_CHECK_TOKEN",
                on(Call::CheckToken, get(check_token))
                    .merge(on(Call::SaveCheckToken, put(save_check_token))),
            )
            .route("/app", on(Call::App, get(app)))
            .route("/users/{owner}", on(Call::Account, get(account)))
            .route(
                "/app-manifests/{code}/conversions",
                on(Call::AppMade, post(app_made)),
            )
            .route(
                "/app/installations/{id}/access_tokens",
                on(Call::InstallationToken, post(app_token)),
            )
            .route(
                "/repos/{owner}/{repo}/installation",
                on(Call::Installation, get(installation)),
            )
            .route(
                "/orgs/{org}/installation",
                on(Call::OrganisationInstallation, get(installation)),
            )
            .route(
                "/orgs/{org}/actions/runner-groups",
                on(Call::RunnerGroups, get(runner_groups)),
            )
            .route(
                "/repos/{owner}/{repo}/actions/runners/generate-jitconfig",
                on(Call::JitConfig, post(jit_config)),
            )
            .route(
                "/orgs/{org}/actions/runners/generate-jitconfig",
                on(Call::OrganisationJitConfig, post(jit_config)),
            )
            .merge(runners("/repos/{owner}/{repo}", of_repositories))
            .merge(runners("/orgs/{org}", of_organisations))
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
            .route(
                "/punkstar/fartlek/releases/download/linux-image/{name}",
                on(Call::LinuxImage, get(linux_image)),
            )
            .fallback(|| async { not_found() })
            .with_state(self.clone())
    }

    /// Returns once a call is not held any more.
    async fn released(&self, call: Call) {
        let is_held = || {
            let world = self.world();
            let planned = world.faults.get(&call);
            planned.is_some_and(|planned| planned.fault == Fault::Hold)
        };
        while is_held() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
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

    /// Finds the target for a call that only its administrators may make, or its owners.
    fn administer<T>(
        &self,
        place: &Place,
        uri: &Uri,
        then: impl FnOnce(&mut World, usize) -> T,
    ) -> Result<T, Response> {
        let mut world = self.world();
        let index = world.find(place, uri)?;
        if !world.targets[index].administrator {
            let message = match world.targets[index].target {
                Target::Repository(_) => NOT_ADMINISTRATOR,
                Target::Organisation(_) => NOT_OWNER,
            };
            return Err(refusal(StatusCode::FORBIDDEN, message));
        }
        Ok(then(&mut world, index))
    }

    fn is_app_token(&self, token: &str) -> bool {
        let world = self.world();
        world.app_tokens.iter().any(|(known, _)| known == token)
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

    fn registration_token(&mut self, to: &Target) -> String {
        let token = format!("pretend-registration-token-{}", self.next_number());
        self.registration_tokens.insert(token.clone(), to.clone());
        token
    }

    fn known(&mut self, target: &Target) -> Option<&mut Known> {
        let mut known = self.targets.iter_mut();
        known.find(|known| known.target == *target)
    }

    fn release(&self, tag: &str) -> Result<&PretendRelease, Response> {
        let mut releases = self.releases.iter();
        let release = releases.find(|release| release.version.tag() == tag);
        release.ok_or_else(not_found)
    }

    /// Where a target is in the list. The error is GitHub's answer when it is not there,
    /// or is there under another name. Like GitHub, it ignores case.
    fn find(&self, place: &Place, uri: &Uri) -> Result<usize, Response> {
        // Only a repository's has a `/`.
        let asked = match place {
            Place { org: Some(org), .. } => org.clone(),
            Place { owner, repo, .. } => format!("{owner}/{repo}"),
        };
        let is_asked = |target: &Target| target.to_string().eq_ignore_ascii_case(&asked);
        let mut known = self.targets.iter();
        if let Some(index) = known.position(|known| is_asked(&known.target)) {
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
            Fault::Hold => fake.released(call).await,
            Fault::BreakOff => return break_off(next.run(request).await).await,
            other => return faulty(call, other),
        }
    }
    if let Some(owner) = check_token_owner(request.headers()) {
        let path = request.uri().path();
        let mut parts = path.split('/').skip(2);
        let is_its = parts
            .next()
            .is_some_and(|of| of.eq_ignore_ascii_case(&owner));
        return match call {
            Call::Runners | Call::OrganisationRunners if is_its => next.run(request).await,
            _ => faulty(call, Fault::Refuse),
        };
    }
    let token = request.headers().get(AUTHORIZATION);
    let signed_in = token.is_some_and(|value| {
        let token = value.to_str().ok();
        let token = token.and_then(|token| token.strip_prefix("Bearer "));
        token.is_some_and(|token| match call.needs_proof() {
            // Whether the proof is right, only the real GitHub knows.
            true => token.starts_with("eyJ") && token.split('.').count() == 3,
            false => token == PRETEND_TOKEN || fake.is_app_token(token),
        })
    });
    if !signed_in && (call.needs_token() || token.is_some()) {
        return refusal(StatusCode::UNAUTHORIZED, "Bad credentials");
    }
    next.run(request).await
}

/// A fine-grained token that may list the runners of what this owner has, and do nothing else. It is no
/// secret: only the pretend GitHub knows it.
pub fn check_token_for(owner: &str) -> String {
    format!("{CHECK_TOKEN}{owner}")
}

const CHECK_TOKEN: &str = "github_pat_pretend_for_";

fn check_token_owner(headers: &HeaderMap) -> Option<String> {
    let token = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let token = token.strip_prefix("Bearer ")?;
    Some(token.strip_prefix(CHECK_TOKEN)?.to_owned())
}

/// Opens the secrets that are saved here. It is always the same one, and no secret itself.
fn secrets_opener() -> SecretKey {
    SecretKey::from([7; 32])
}

const SECRETS_KEY_ID: &str = "pretend-key";

async fn secrets_key(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    let key = BASE64_STANDARD.encode(secrets_opener().public_key().as_bytes());
    fake.administer(&place, &uri, |_, _| {
        Json(json!({ "key_id": SECRETS_KEY_ID, "key": key }))
    })
}

async fn check_token(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    let has = fake.administer(&place, &uri, |world, index| {
        let repository = world.targets[index].target.to_string();
        world.check_tokens.contains_key(&repository)
    })?;
    match has {
        true => Ok(Json(json!({ "name": CHECK_TOKEN_SECRET }))),
        false => Err(not_found()),
    }
}

#[derive(Deserialize)]
struct Encrypted {
    encrypted_value: String,
    key_id: String,
}

/// Like GitHub, it takes only what its own key opens.
async fn save_check_token(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
    Json(asked): Json<Encrypted>,
) -> Result<StatusCode, Response> {
    let sealed = BASE64_STANDARD.decode(&asked.encrypted_value).ok();
    let sealed = sealed.filter(|_| asked.key_id == SECRETS_KEY_ID);
    let opened = sealed.and_then(|sealed| secrets_opener().unseal(&sealed).ok());
    let opened = opened.and_then(|opened| String::from_utf8(opened).ok());
    let opened = opened.ok_or_else(|| faulty(Call::SaveCheckToken, Fault::Unprocessable))?;
    fake.administer(&place, &uri, |world, index| {
        let repository = world.targets[index].target.to_string();
        match world.check_tokens.insert(repository, opened) {
            Some(_) => StatusCode::NO_CONTENT,
            None => StatusCode::CREATED,
        }
    })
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
            let message = match call.is_about_an_organisation() {
                true => NOT_OWNER,
                false => NOT_ADMINISTRATOR,
            };
            // What the `gh` tool asks for is no more than this.
            let scopes = match call.is_about_an_organisation() {
                true => "gist, read:org, repo",
                false => "gist, public_repo",
            };
            let header = [(TOKEN_SCOPES, scopes)];
            (header, refusal(StatusCode::FORBIDDEN, message)).into_response()
        }
        Fault::NeedSingleSignOn => {
            let message = "Resource protected by organization SAML enforcement.";
            let header = [(SINGLE_SIGN_ON, format!("required; url={PRETEND_SSO_LINK}"))];
            (header, refusal(StatusCode::FORBIDDEN, message)).into_response()
        }
        Fault::BadToken => refusal(StatusCode::UNAUTHORIZED, "Bad credentials"),
        Fault::Hide => not_found(),
        Fault::Unprocessable => refusal(StatusCode::UNPROCESSABLE_ENTITY, "Validation Failed"),
        Fault::RateLimit(wait) => {
            let message = "You have exceeded a secondary rate limit.";
            let header = [(RETRY_AFTER, wait.as_secs().to_string())];
            (header, refusal(StatusCode::FORBIDDEN, message)).into_response()
        }
        Fault::Slow(_) | Fault::Hold | Fault::BreakOff | Fault::Fail => {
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

/// The parts of a path: an organisation, or an owner and a repository. A call without a runner's id
/// has 0.
#[derive(Deserialize)]
struct Place {
    org: Option<String>,
    #[serde(default)]
    owner: String,
    #[serde(default)]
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
    let world = fake.world();
    let repositories = world.targets.iter();
    let repositories = repositories.filter(|known| matches!(known.target, Target::Repository(_)));
    let all: Vec<_> = repositories.map(Known::json).collect();
    let (link, items) = page.of(&all, &uri, &headers);
    (link, Json(items))
}

/// The ones that the pretend person is in. GitHub does not say here which of them it owns.
async fn organisations(
    State(fake): State<FakeGitHub>,
    Query(page): Query<Page>,
    uri: Uri,
    headers: HeaderMap,
) -> impl IntoResponse {
    let world = fake.world();
    let organisations = world.targets.iter();
    let organisations =
        organisations.filter(|known| matches!(known.target, Target::Organisation(_)));
    let all: Vec<_> = organisations.map(Known::json).collect();
    let (link, items) = page.of(&all, &uri, &headers);
    (link, Json(items))
}

async fn target(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    let world = fake.world();
    let index = world.find(&place, &uri)?;
    let mut answer = world.targets[index].json();
    if let Target::Repository(repository) = &world.targets[index].target {
        answer["private"] = json!(!world.public.contains(&repository.to_string()));
    }
    Ok(Json(answer))
}

async fn app(State(fake): State<FakeGitHub>, headers: HeaderMap) -> Json<Value> {
    let world = fake.world();
    let owner = issuer(&headers).and_then(|app| world.app_owners.get(&app).cloned());
    Json(json!({
        "id": 1,
        "name": PRETEND_APP,
        "owner": { "login": owner.as_deref().unwrap_or(PRETEND_LOGIN) },
        "installations_count": 1,
    }))
}

/// A person or an organisation. Whoever has a repository and is no organisation is a person.
async fn account(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
) -> Result<Json<Value>, Response> {
    let world = fake.world();
    let is_asked = |known: &&Known| known.target.owner().eq_ignore_ascii_case(&place.owner);
    let found: Vec<_> = world.targets.iter().filter(is_asked).collect();
    let first = found.first().ok_or_else(not_found)?;
    let is_organisation = PRETEND_ORGANISATIONS
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case(&place.owner));
    let kind = if is_organisation {
        "Organization"
    } else {
        "User"
    };
    Ok(Json(json!({ "login": first.target.owner(), "type": kind })))
}

/// The code that the pretend GitHub gives for a new App of this owner.
pub fn code_for(owner: &str) -> String {
    format!("{CODE}{owner}")
}

const CODE: &str = "pretend-code-";

/// Makes an App, with a key that nobody had before.
async fn app_made(
    State(fake): State<FakeGitHub>,
    Path(code): Path<String>,
) -> Result<impl IntoResponse, Response> {
    let owner = code.strip_prefix(CODE).ok_or_else(not_found)?;
    let key = KeyPair::generate(KeySize::Rsa2048).ok();
    let key = key.and_then(|key| {
        key.as_der()
            .ok()
            .map(|der| BASE64_STANDARD.encode(der.as_ref()))
    });
    let key = key.ok_or_else(|| refusal(StatusCode::SERVICE_UNAVAILABLE, "No key"))?;
    let id = format!("Iv23pretend{}", fake.world().next_number());
    fake.give_app(&id, owner);
    let answer = json!({
        "client_id": id,
        "slug": PRETEND_APP,
        "name": PRETEND_APP,
        "owner": { "login": owner },
        "pem": format!("-----BEGIN PRIVATE KEY-----\n{key}\n-----END PRIVATE KEY-----\n"),
    });
    Ok((StatusCode::CREATED, Json(answer)))
}

/// The client id of the App that a proof is from.
fn issuer(headers: &HeaderMap) -> Option<String> {
    let proof = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let claims = BASE64_URL_SAFE_NO_PAD.decode(proof.split('.').nth(1)?);
    let claims: Value = serde_json::from_slice(&claims.ok()?).ok()?;
    Some(claims["iss"].as_str()?.to_owned())
}

/// The pretend App is installed for everything that the pretend person administers.
async fn installation(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    let id = fake.administer(&place, &uri, |_, index| index + 1);
    Ok(Json(json!({ "id": id.map_err(|_| not_found())? })))
}

async fn app_token(State(fake): State<FakeGitHub>, Json(asked): Json<Value>) -> impl IntoResponse {
    let mut world = fake.world();
    let token = format!("pretend-installation-token-{}", world.next_number());
    world.app_tokens.push((token.clone(), asked));
    let answer = json!({ "token": token, "expires_at": "2099-01-01T00:00:00Z" });
    (StatusCode::CREATED, Json(answer))
}

async fn runner_groups(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<Json<Value>, Response> {
    fake.administer(&place, &uri, |world, _| {
        let groups = (1..).zip(PRETEND_GROUPS).map(|(id, name)| {
            json!({
                "id": id,
                "name": name,
                "default": id == 1,
                "allows_public_repositories": world.public.iter().any(|public| public == name),
            })
        });
        let groups: Vec<_> = groups.collect();
        Json(json!({ "total_count": groups.len(), "runner_groups": groups }))
    })
}

#[derive(Deserialize)]
struct JitConfig {
    name: String,
    runner_group_id: usize,
    labels: Vec<String>,
}

/// Registers a runner for one job.
async fn jit_config(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
    Json(asked): Json<JitConfig>,
) -> Result<impl IntoResponse, Response> {
    let JitConfig {
        name,
        runner_group_id,
        labels,
    } = asked;
    fake.administer(&place, &uri, |world, index| {
        let id = world.next_number();
        let runners = &mut world.targets[index].runners;
        if runners.iter().any(|runner| runner.name == name) {
            return Err(refusal(StatusCode::CONFLICT, "Already exists"));
        }
        let group = PRETEND_GROUPS.get(runner_group_id.wrapping_sub(1));
        let group = (*group.ok_or_else(not_found)?).to_owned();
        runners.push(KnownRunner {
            id,
            name,
            labels,
            group,
            busy: false,
        });
        let answer = json!({ "encoded_jit_config": format!("cHJldGVuZA{id}==") });
        Ok((StatusCode::CREATED, Json(answer)))
    })?
}

/// No two tokens are the same, so a test can see that none is used twice.
async fn registration_token(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    uri: Uri,
) -> Result<impl IntoResponse, Response> {
    let token = fake.administer(&place, &uri, |world, index| {
        let to = world.targets[index].target.clone();
        world.registration_token(&to)
    })?;
    let answer = json!({ "token": token, "expires_at": "2099-01-01T00:00:00Z" });
    Ok((StatusCode::CREATED, Json(answer)))
}

/// Which runners are wanted. All of them without a name.
#[derive(Deserialize)]
struct Named {
    name: Option<String>,
}

async fn list_runners(
    State(fake): State<FakeGitHub>,
    Path(place): Path<Place>,
    Query(page): Query<Page>,
    Query(named): Query<Named>,
    uri: Uri,
    headers: HeaderMap,
) -> Result<impl IntoResponse, Response> {
    let all: Vec<_> = fake.administer(&place, &uri, |world, index| {
        let runners = &world.targets[index].runners;
        let wanted = |runner: &&KnownRunner| match &named.name {
            Some(name) => runner.name == *name,
            None => true,
        };
        runners
            .iter()
            .filter(wanted)
            .map(KnownRunner::json)
            .collect()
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
        let mut runners = world.targets[index].runners.iter_mut();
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
        let runners = &mut world.targets[index].runners;
        let found = runners.iter().position(|runner| runner.id == place.id)?;
        let busy = runners[found].busy;
        if !busy {
            runners.remove(found);
        }
        Some(!busy)
    })?;
    match forgotten {
        Some(true) => Ok(StatusCode::NO_CONTENT),
        Some(false) => Err(refusal(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Runner is currently running a job and cannot be deleted.",
        )),
        None => Err(not_found()),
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

async fn linux_image(
    State(fake): State<FakeGitHub>,
    Path(name): Path<String>,
) -> Result<Vec<u8>, Response> {
    let world = fake.world();
    Ok(world.linux_images.get(&name).ok_or_else(not_found)?.clone())
}

impl Known {
    fn json(&self) -> Value {
        match &self.target {
            Target::Repository(repository) => json!({
                "full_name": repository.to_string(),
                "permissions": { "admin": self.administrator, "push": true, "pull": true },
            }),
            // It does not say who may do what.
            Target::Organisation(organisation) => {
                json!({ "login": organisation.login(), "type": "Organization" })
            }
        }
    }
}

impl KnownRunner {
    fn json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "os": "macOS",
            "status": "online",
            "busy": self.busy,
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
