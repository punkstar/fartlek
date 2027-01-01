use std::path::Path;

use fartlek_core::package::RunnerVersion;
use fartlek_core::runner::{Mark, RunnerName};
use fartlek_core::{Host, Organisation, Repository, Secret, Target};
use reqwest::Method;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use tokio::fs::File;

use crate::fake::PRETEND_TOKEN;
use crate::refusal::About;
use crate::wire::{Call, DownloadError, Limits, Wire};
use crate::{Error, Result};

/// GitHub, as one person sees it.
pub struct GitHub {
    pub(crate) wire: Wire,
}

/// GitHub's releases of its runner, which anyone may see. It never has a token, so the daemon
/// can use it (D-007).
pub struct Releases {
    wire: Wire,
}

/// An account on GitHub, a person's or an organisation's.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct User {
    #[serde(deserialize_with = "printable")]
    pub login: String,
}

/// A repository that GitHub showed to the token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundRepository {
    /// In GitHub's own spelling.
    pub repository: Repository,
    pub administrator: bool,
}

/// A runner that GitHub knows.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Runner {
    pub id: u64,
    #[serde(deserialize_with = "printable")]
    pub name: String,
    pub labels: Vec<Label>,
}

/// Whose a runner is that GitHub lists under the name of one of Fartlek's (RUN-96).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Listed {
    /// It carries the mark, so it is that runner's registration. This is its number.
    Own(u64),
    /// Something else registered it.
    Another,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Label {
    #[serde(deserialize_with = "printable")]
    pub name: String,
    /// Whether a person chose it. GitHub's runner adds the others.
    #[serde(rename = "type", deserialize_with = "is_custom")]
    pub custom: bool,
}

/// A release of GitHub's runner.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Release {
    /// Such as `v2.330.0`.
    #[serde(rename = "tag_name", deserialize_with = "printable")]
    pub tag: String,
    /// What its authors wrote about it, exactly as it is. It is to be searched, not shown.
    #[serde(rename = "body", default)]
    pub notes: Option<String>,
    #[serde(rename = "assets")]
    pub files: Vec<ReleaseFile>,
}

/// Nothing here has been checked. Whoever downloads it does that.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ReleaseFile {
    #[serde(deserialize_with = "printable")]
    pub name: String,
    /// In bytes.
    pub size: u64,
    /// Such as `sha256:` and 64 digits, if GitHub gave one.
    #[serde(default)]
    pub digest: Option<String>,
}

impl Runner {
    /// Whether it is the registration that this mark is of.
    fn carries(&self, mark: &Mark) -> bool {
        let mut labels = self.labels.iter();
        labels.any(|label| label.custom && mark.is(&label.name))
    }
}

impl GitHub {
    pub(crate) fn with(wire: Wire) -> Self {
        Self { wire }
    }

    /// The real one, with this person's token.
    pub fn new(host: Host, token: Secret) -> Result<Self> {
        let wire = Wire::new(host, Some(token))?;
        Ok(Self { wire })
    }

    /// The fake GitHub that listens on this socket. The token is one that only the fake knows,
    /// so nobody's own is ever sent to it.
    pub fn fake(socket: &Path) -> Result<Self> {
        let token = Secret::new(PRETEND_TOKEN.to_owned());
        let wire = Wire::fake(socket, token)?;
        Ok(Self { wire })
    }

    /// Whose token this is.
    pub async fn who_am_i(&self) -> Result<User> {
        let call = call(Method::GET, "/user".to_owned(), About::default());
        self.wire.ask(&call).await
    }

    /// The organisations to choose a target from: the ones that the person is in. GitHub does not say
    /// here whether the person owns one, which managing its runners takes. [`check`](Self::check) finds
    /// that out.
    pub async fn organisations(&self) -> Result<Vec<Organisation>> {
        let path = "/user/orgs?per_page=100".to_owned();
        let call = call(Method::GET, path, About::default());
        let found = |page: Vec<User>| {
            // One whose name Fartlek cannot use cannot be a target either.
            let names = page.into_iter();
            names
                .filter_map(|found| Organisation::parse(&found.login).ok())
                .collect()
        };
        self.wire.list(&call, found).await
    }

    /// The repositories to choose a target from, the one that was last pushed to first.
    pub async fn repositories(&self) -> Result<Vec<FoundRepository>> {
        let path = "/user/repos?sort=pushed&per_page=100".to_owned();
        let call = call(Method::GET, path, About::default());
        let found = |page: Vec<RepositoryAnswer>| {
            // One whose name Fartlek cannot use cannot be a target either.
            page.into_iter()
                .filter_map(RepositoryAnswer::check)
                .collect()
        };
        self.wire.list(&call, found).await
    }

    /// Makes sure that the target exists and that the token can manage its runners (GH-11). Gives back
    /// the target in GitHub's spelling, and a repository that was renamed under its new name. Use that
    /// one from here on.
    ///
    /// A fine-grained token that may see the runners but not change them gets through. There
    /// is no way to find out but to ask for a registration token, which comes next.
    pub async fn check(&self, target: &Target) -> Result<Target> {
        let call = on(Method::GET, target, "");
        let target = match target {
            Target::Repository(_) => {
                let answer: RepositoryAnswer = self.wire.ask(&call).await?;
                let nonsense = Error::Nonsense("names a repository that cannot be one");
                let found = answer.check().ok_or(nonsense)?;
                let target = Target::from(found.repository);
                if !found.administrator {
                    return Err(Error::NotAdministrator { target });
                }
                target
            }
            Target::Organisation(_) => {
                let answer: User = self.wire.ask(&call).await?;
                let nonsense = |_| Error::Nonsense("names an organisation that cannot be one");
                Organisation::parse(&answer.login).map_err(nonsense)?.into()
            }
        };
        let call = on(Method::GET, &target, "/actions/runners?per_page=1");
        match self.wire.ask::<RunnersAnswer>(&call).await {
            Ok(_) => Ok(target),
            // The organisation is there, so it is its runners that the token may not see.
            Err(Error::NotFound { target, .. }) if matches!(target, Target::Organisation(_)) => {
                Err(Error::NotAdministrator { target })
            }
            Err(error) => Err(error),
        }
    }

    /// A new token that registers a runner. Ask for it right before it is used, and use it
    /// once (GH-23).
    pub async fn registration_token(&self, target: &Target) -> Result<Secret> {
        let path = "/actions/runners/registration-token";
        let call = on(Method::POST, target, path);
        // It has no `Debug`, so the token cannot be shown before it is a `Secret`.
        #[derive(Deserialize)]
        struct TokenAnswer {
            token: String,
        }
        let answer: TokenAnswer = self.wire.ask(&call).await?;
        Secret::new(answer.token).ok_or(Error::Nonsense("has no token in it"))
    }

    /// The runners registered with this target, on any machine.
    pub async fn runners(&self, target: &Target) -> Result<Vec<Runner>> {
        let call = on(Method::GET, target, "/actions/runners?per_page=100");
        let runners = |page: RunnersAnswer| page.runners;
        self.wire.list(&call, runners).await
    }

    /// Looks for what GitHub lists under a runner's name, and says whose it is (GH-24). `None` if it
    /// lists nothing.
    pub async fn registration(
        &self,
        target: &Target,
        name: &RunnerName,
        mark: &Mark,
    ) -> Result<Option<Listed>> {
        // A runner's name has nothing in it that would have to be escaped.
        let path = format!("/actions/runners?name={name}&per_page=100");
        let call = on(Method::GET, target, &path);
        let runners = |page: RunnersAnswer| page.runners;
        let mut named = self.wire.list(&call, runners).await?;
        // GitHub does not tell capital letters apart.
        named.retain(|runner| runner.name.eq_ignore_ascii_case(name.as_str()));
        let own = named.iter().find(|runner| runner.carries(mark));
        Ok(match own {
            Some(runner) => Some(Listed::Own(runner.id)),
            None => named.first().map(|_| Listed::Another),
        })
    }

    /// The registrations that carry a runner's mark, under whatever names. Each machine of a Linux runner
    /// has one of its own (LNX-16).
    pub async fn marked(&self, target: &Target, mark: &Mark) -> Result<Vec<u64>> {
        let runners = self.runners(target).await?;
        let own = runners.iter().filter(|runner| runner.carries(mark));
        Ok(own.map(|runner| runner.id).collect())
    }

    /// Replaces the labels that people chose for a runner. Gives back all it has now.
    pub async fn set_labels(
        &self,
        target: &Target,
        runner: u64,
        labels: &[String],
    ) -> Result<Vec<Label>> {
        #[derive(Deserialize)]
        struct LabelsAnswer {
            labels: Vec<Label>,
        }
        let mut call = on_runner(Method::PUT, target, runner, "/labels");
        call.body = Some(json!({ "labels": labels }));
        let answer: LabelsAnswer = self.wire.ask(&call).await?;
        Ok(answer.labels)
    }

    /// Makes GitHub forget a runner, whatever its machine thinks. One that GitHub does not have any
    /// more is forgotten too (GH-25).
    pub async fn forget_runner(&self, target: &Target, runner: u64) -> Result<()> {
        let call = on_runner(Method::DELETE, target, runner, "");
        match self.wire.tell(&call).await {
            // GitHub says the same when the token may not see it (GH-34), and then it is still there.
            Err(error @ Error::NotFound { .. }) => {
                let known = self.runners(target).await?;
                match known.iter().any(|known| known.id == runner) {
                    true => Err(error),
                    false => Ok(()),
                }
            }
            told => told,
        }
    }
}

impl Releases {
    pub fn github_com() -> Result<Self> {
        let wire = Wire::new(Host::GitHubCom, None)?;
        Ok(Self { wire })
    }

    /// The fake GitHub that listens on this socket.
    pub fn fake(socket: &Path) -> Result<Self> {
        let wire = Wire::fake(socket, None)?;
        Ok(Self { wire })
    }

    pub async fn newest(&self) -> Result<Release> {
        let path = "/repos/actions/runner/releases/latest".to_owned();
        self.wire
            .ask(&call(Method::GET, path, About::default()))
            .await
    }

    /// The release of one version. `None` if there is none.
    pub async fn of(&self, version: RunnerVersion) -> Result<Option<Release>> {
        let path = format!("/repos/actions/runner/releases/tags/{}", version.tag());
        let call = call(Method::GET, path, About::default());
        match self.wire.ask(&call).await {
            Ok(release) => Ok(Some(release)),
            Err(Error::Refused { status: 404, .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Writes one file of a release into `to`, in place of all that is in it. Nothing is
    /// checked but the limits. If this fails, any part of the file may have been written.
    pub async fn download(
        &self,
        version: RunnerVersion,
        name: &str,
        limits: &Limits,
        to: &mut File,
    ) -> std::result::Result<(), DownloadError> {
        let tag = version.tag();
        let path = format!("/actions/runner/releases/download/{tag}/{name}");
        self.wire.download(&path, limits, to).await
    }

    /// Writes one of the files that Linux machines start from, or what says which is the newest, into
    /// `to`. Fartlek's own workflow publishes them, always under the same tag. The same holds as for
    /// [`download`](Self::download).
    pub async fn linux_image(
        &self,
        name: &str,
        limits: &Limits,
        to: &mut File,
    ) -> std::result::Result<(), DownloadError> {
        let path = format!("/punkstar/fartlek/releases/download/linux-image/{name}");
        self.wire.download(&path, limits, to).await
    }
}

pub(crate) fn call(method: Method, path: String, about: About) -> Call {
    Call {
        method,
        path,
        body: None,
        about,
    }
}

/// A call about a target.
pub(crate) fn on(method: Method, target: &Target, rest: &str) -> Call {
    let about = About {
        target: Some(target.clone()),
        runner: None,
    };
    // Both are made of checked names.
    let path = match target {
        Target::Repository(repository) => format!("/repos/{repository}{rest}"),
        Target::Organisation(organisation) => format!("/orgs/{organisation}{rest}"),
    };
    call(method, path, about)
}

fn on_runner(method: Method, target: &Target, runner: u64, rest: &str) -> Call {
    let rest = format!("/actions/runners/{runner}{rest}");
    let mut call = on(method, target, &rest);
    call.about.runner = Some(runner);
    call
}

#[derive(Deserialize)]
struct RepositoryAnswer {
    full_name: String,
    #[serde(default)]
    permissions: Permissions,
}

#[derive(Default, Deserialize)]
struct Permissions {
    #[serde(default)]
    admin: bool,
}

impl RepositoryAnswer {
    fn check(self) -> Option<FoundRepository> {
        Some(FoundRepository {
            repository: Repository::parse(&self.full_name).ok()?,
            administrator: self.permissions.admin,
        })
    }
}

#[derive(Deserialize)]
struct RunnersAnswer {
    runners: Vec<Runner>,
}

/// Reads text without what could change how a terminal behaves. Such text can then no longer
/// be mistaken for a name of ours, which never has any.
pub(crate) fn printable<'de, D: Deserializer<'de>>(
    from: D,
) -> std::result::Result<String, D::Error> {
    Ok(String::deserialize(from)?.replace(char::is_control, "\u{fffd}"))
}

fn is_custom<'de, D: Deserializer<'de>>(from: D) -> std::result::Result<bool, D::Error> {
    Ok(Value::deserialize(from)? == "custom")
}
