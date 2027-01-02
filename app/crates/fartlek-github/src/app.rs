//! Fartlek as a GitHub App (D-020), which gets registrations for Linux runners. Only the key keeper
//! uses this.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::KeyPair;
use aws_lc_rs::signature::RSA_PKCS1_SHA256;
use base64::Engine;
use base64::prelude::{BASE64_STANDARD, BASE64_URL_SAFE_NO_PAD};
use fartlek_core::runner::{Arch, Mark};
use fartlek_core::{Host, Organisation, Secret, Target};
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use crate::client::{GitHub, User, call, on, printable};
use crate::refusal::About;
use crate::wire::Wire;
use crate::{Error, Result};

/// GitHub's clock and this one may differ, so a proof is made a minute old.
const EARLIER: Duration = Duration::from_secs(60);
/// GitHub takes none that lasts longer than ten minutes.
const LASTS: Duration = Duration::from_secs(8 * 60);

/// The labels that every Linux runner has. GitHub adds none by itself to such a registration (LNX-5).
pub fn linux_labels(arch: Arch) -> [&'static str; 3] {
    ["self-hosted", "linux", arch.name()]
}

/// An App's private key. It is never shown, and there is no way to get it out again.
pub struct AppKey(KeyPair);

impl fmt::Debug for AppKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AppKey(…)")
    }
}

impl AppKey {
    /// Reads the file that GitHub gives out. The error completes "because …", and never quotes it.
    pub fn from_pem(pem: &str) -> std::result::Result<Self, &'static str> {
        const KINDS: [(&str, &str, bool); 2] = [
            (
                "-----BEGIN RSA PRIVATE KEY-----",
                "-----END RSA PRIVATE KEY-----",
                false,
            ),
            (
                "-----BEGIN PRIVATE KEY-----",
                "-----END PRIVATE KEY-----",
                true,
            ),
        ];
        for (begin, end, wrapped) in KINDS {
            let Some((_, rest)) = pem.split_once(begin) else {
                continue;
            };
            let (text, _) = rest.split_once(end).ok_or("its end is missing")?;
            let text: String = text.split_ascii_whitespace().collect();
            let bytes = BASE64_STANDARD.decode(text).map_err(|_| "it is damaged")?;
            let key = match wrapped {
                true => KeyPair::from_pkcs8(&bytes),
                false => KeyPair::from_der(&bytes),
            };
            return key
                .map(Self)
                .map_err(|_| "it is not an RSA key that can be used");
        }
        Err("it is not a private key in the form of the .pem file that GitHub gives out")
    }

    /// The proof that whoever asks is this App, which GitHub accepts for a few minutes.
    fn proof(&self, app: &str, now: SystemTime) -> Option<Secret> {
        let now = now.duration_since(UNIX_EPOCH).ok()?;
        let header = json!({ "alg": "RS256", "typ": "JWT" });
        let claims = json!({
            "iat": now.saturating_sub(EARLIER).as_secs(),
            "exp": (now + LASTS).as_secs(),
            "iss": app,
        });
        let encoded = |value: &[u8]| BASE64_URL_SAFE_NO_PAD.encode(value);
        let signed = format!(
            "{}.{}",
            encoded(header.to_string().as_bytes()),
            encoded(claims.to_string().as_bytes())
        );
        let mut signature = vec![0; self.0.public_modulus_len()];
        let random = SystemRandom::new();
        self.0
            .sign(
                &RSA_PKCS1_SHA256,
                &random,
                signed.as_bytes(),
                &mut signature,
            )
            .ok()?;
        Secret::new(format!("{signed}.{}", encoded(&signature)))
    }
}

/// Why there is no registration. Each completes "because …".
#[derive(Debug, PartialEq, Eq)]
pub enum NoRegistration {
    /// Anybody could have their code run on this Mac (LNX-6).
    Public(Target),
    /// The organisation's runner group is open to public repositories.
    GroupTakesPublic {
        target: Target,
        group: String,
    },
    NoSuchGroup {
        target: Target,
        group: String,
    },
    /// The App is not installed there, or not for this repository.
    NotInstalled(Target),
    /// The App was not given what registering needs.
    NotAllowed(Target),
    GitHub(Error),
}

impl From<Error> for NoRegistration {
    fn from(error: Error) -> Self {
        Self::GitHub(error)
    }
}

impl fmt::Display for NoRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Public(target) => write!(
                f,
                "{target} is public, so anybody could have their code run on this Mac"
            ),
            Self::GroupTakesPublic { target, group } => write!(
                f,
                "the runner group “{group}” of {target} is open to public repositories, so anybody \
                 could have their code run on this Mac"
            ),
            Self::NoSuchGroup { target, group } => {
                write!(
                    f,
                    "{target} has no runner group “{group}” that the GitHub App can see"
                )
            }
            Self::NotInstalled(target) => {
                write!(f, "the GitHub App is not installed for {target}")
            }
            Self::NotAllowed(target) => write!(
                f,
                "the GitHub App lacks the permission {} for {target}",
                permission(target).1
            ),
            Self::GitHub(Error::BadToken) => f.write_str(
                "GitHub does not accept the GitHub App's key, which may have been deleted",
            ),
            Self::GitHub(error) => error.fmt(f),
        }
    }
}

/// The one permission that registering a runner needs, as the API and as GitHub's settings name it
/// (LNX-34).
const fn permission(target: &Target) -> (&'static str, &'static str) {
    match target {
        Target::Repository(_) => ("administration", "“Administration” (read and write)"),
        Target::Organisation(_) => (
            "organization_self_hosted_runners",
            "“Self-hosted runners” (read and write)",
        ),
    }
}

/// What GitHub says about an App.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    /// Whom it belongs to, a person's account or an organisation. It can be installed only there.
    pub owner: String,
    /// Whether it is installed there.
    pub installed: bool,
}

/// An account's name, if it can be one.
pub(crate) fn login(text: &str) -> Result<String> {
    match Organisation::parse(text) {
        Ok(_) => Ok(text.to_owned()),
        Err(_) => Err(Error::Nonsense("has an owner that cannot be one")),
    }
}

enum At {
    Host(Host),
    Fake(PathBuf),
}

/// GitHub, as the App sees it.
pub struct App {
    at: At,
    id: String,
    key: AppKey,
}

/// What a registration is asked for.
#[derive(Clone, Debug)]
pub struct Wanted<'a> {
    pub target: &'a Target,
    /// The organisation's runner group. Empty for the default one, and for a repository.
    pub group: &'a str,
    /// What GitHub will list it as.
    pub name: &'a str,
    pub mark: &'a Mark,
    pub arch: Arch,
    /// The ones that a person chose.
    pub labels: &'a [String],
}

impl App {
    /// `id` is the App's client id.
    pub fn new(host: Host, id: String, key: AppKey) -> Self {
        Self {
            at: At::Host(host),
            id,
            key,
        }
    }

    /// The App at the fake GitHub that listens on this socket.
    pub fn fake(socket: &Path, id: String, key: AppKey) -> Self {
        Self {
            at: At::Fake(socket.to_owned()),
            id,
            key,
        }
    }

    fn with(&self, token: Secret) -> Result<Wire> {
        match &self.at {
            At::Host(host) => Wire::new(*host, Some(token)),
            At::Fake(socket) => Wire::fake(socket, Some(token)),
        }
    }

    /// GitHub, for whoever can prove to be the App.
    fn itself(&self) -> Result<Wire> {
        let proof = self.key.proof(&self.id, SystemTime::now());
        let proof = proof.ok_or_else(|| Error::Failed("the key could not sign".to_owned()))?;
        self.with(proof)
    }

    /// Makes sure that GitHub takes the key for this App, and says what the App is.
    pub async fn check(&self) -> Result<Found> {
        #[derive(Deserialize)]
        struct AppAnswer {
            #[serde(deserialize_with = "printable")]
            name: String,
            owner: User,
            #[serde(default)]
            installations_count: u64,
        }
        let call = call(Method::GET, "/app".to_owned(), About::default());
        let answer: AppAnswer = self.itself()?.ask(&call).await?;
        Ok(Found {
            name: answer.name,
            owner: login(&answer.owner.login)?,
            installed: answer.installations_count > 0,
        })
    }

    /// Gets a registration for one job: what GitHub's runner takes as `--jitconfig` (LNX-10).
    pub async fn register(
        &self,
        wanted: &Wanted<'_>,
    ) -> std::result::Result<Secret, NoRegistration> {
        let wire = self.with(self.token(wanted.target).await?)?;
        let group = self.may_serve(&wire, wanted).await?;
        let own = linux_labels(wanted.arch).map(str::to_owned);
        let labels: Vec<_> = own
            .into_iter()
            .chain([wanted.mark.to_string()])
            .chain(wanted.labels.iter().cloned())
            .collect();
        #[derive(Deserialize)]
        struct Answer {
            encoded_jit_config: String,
        }
        let mut call = on(
            Method::POST,
            wanted.target,
            "/actions/runners/generate-jitconfig",
        );
        call.body = Some(json!({
            "name": wanted.name,
            "runner_group_id": group,
            "labels": labels,
        }));
        let answer: Answer = wire.ask(&call).await?;
        let is_plain = |c: u8| c.is_ascii_alphanumeric() || b"+/=-_".contains(&c);
        if !answer.encoded_jit_config.bytes().all(is_plain) {
            return Err(Error::Nonsense("has a registration that cannot be one").into());
        }
        Secret::new(answer.encoded_jit_config)
            .ok_or_else(|| Error::Nonsense("has no registration in it").into())
    }

    /// Has GitHub forget every registration with this mark, unless one has a job (LNX-9). Returns whether none
    /// is left.
    pub async fn leave(
        &self,
        target: &Target,
        mark: &Mark,
    ) -> std::result::Result<bool, NoRegistration> {
        let wire = self.with(self.token(target).await?)?;
        let github = GitHub::with(wire);
        for runner in github.marked(target, mark).await? {
            match github.forget_runner(target, runner).await {
                // That is what GitHub says of one that runs a job.
                Err(Error::Refused { status: 422, .. }) => return Ok(false),
                forgotten => forgotten?,
            }
        }
        Ok(true)
    }

    /// A token for an hour, for this target and for registering runners only (LNX-34).
    async fn token(&self, target: &Target) -> std::result::Result<Secret, NoRegistration> {
        #[derive(Deserialize)]
        struct Installation {
            id: u64,
        }
        #[derive(Deserialize)]
        struct Token {
            token: String,
        }
        let wire = self.itself()?;
        let installation = wire.ask(&on(Method::GET, target, "/installation")).await;
        let Installation { id } = match installation {
            Err(Error::NotFound { target, .. }) => {
                return Err(NoRegistration::NotInstalled(target));
            }
            found => found?,
        };
        let mut call = call(
            Method::POST,
            format!("/app/installations/{id}/access_tokens"),
            About::default(),
        );
        let permissions = json!({ permission(target).0: "write" });
        call.body = Some(match target {
            Target::Repository(repository) => json!({
                "repositories": [repository.name()],
                "permissions": permissions,
            }),
            Target::Organisation(_) => json!({ "permissions": permissions }),
        });
        let token: Token = match wire.ask(&call).await {
            // It has asked for more than the App was given.
            Err(Error::Refused { status: 422, .. }) => {
                return Err(NoRegistration::NotAllowed(target.clone()));
            }
            made => made?,
        };
        Ok(Secret::new(token.token).ok_or(Error::Nonsense("has no token in it"))?)
    }

    /// Finds the runner group's number, and refuses to serve strangers (LNX-6).
    async fn may_serve(
        &self,
        wire: &Wire,
        wanted: &Wanted<'_>,
    ) -> std::result::Result<u64, NoRegistration> {
        #[derive(Deserialize)]
        struct Repository {
            private: bool,
        }
        #[derive(Deserialize)]
        struct Group {
            id: u64,
            name: String,
            default: bool,
            allows_public_repositories: bool,
        }
        #[derive(Deserialize)]
        struct Groups {
            runner_groups: Vec<Group>,
        }
        let target = wanted.target;
        if let Target::Repository(_) = target {
            let Repository { private } = wire.ask(&on(Method::GET, target, "")).await?;
            // All of a repository's runners are in the default group, which has this number.
            return match private {
                true => Ok(1),
                false => Err(NoRegistration::Public(target.clone())),
            };
        }
        let call = on(Method::GET, target, "/actions/runner-groups?per_page=100");
        let groups = wire.list(&call, |page: Groups| page.runner_groups).await?;
        let is_it = |group: &Group| match wanted.group {
            "" => group.default,
            name => group.name.eq_ignore_ascii_case(name),
        };
        let name = match wanted.group {
            "" => "Default",
            name => name,
        };
        match groups.into_iter().find(is_it) {
            None => Err(NoRegistration::NoSuchGroup {
                target: target.clone(),
                group: name.to_owned(),
            }),
            Some(group) if group.allows_public_repositories => {
                Err(NoRegistration::GroupTakesPublic {
                    target: target.clone(),
                    group: name.to_owned(),
                })
            }
            Some(group) => Ok(group.id),
        }
    }
}

#[cfg(test)]
mod tests {
    use aws_lc_rs::encoding::AsDer;
    use aws_lc_rs::rsa::KeySize;
    use aws_lc_rs::signature::{KeyPair as _, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
    use serde_json::Value;

    use super::*;

    #[test]
    fn lnx_30_it_proves_to_be_the_app_with_githubs_own_kind_of_file() {
        let key = KeyPair::generate(KeySize::Rsa2048).expect("a key");
        let der = key.as_der().expect("its bytes");
        let pem = format!(
            "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
            BASE64_STANDARD.encode(der.as_ref())
        );
        let read = AppKey::from_pem(&pem).expect("the same key");
        assert_eq!(format!("{read:?}"), "AppKey(…)");
        let now = UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        let proof = read.proof("Iv1", now).expect("a proof");
        let (signed, signature) = proof.expose().rsplit_once('.').expect("three parts");
        let signature = BASE64_URL_SAFE_NO_PAD.decode(signature).expect("base64");
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public_key().as_ref())
            .verify(signed.as_bytes(), &signature)
            .expect("the key's signature");
        let claims = signed.split_once('.').expect("two parts").1;
        let claims = BASE64_URL_SAFE_NO_PAD.decode(claims).expect("base64");
        let claims: Value = serde_json::from_slice(&claims).expect("JSON");
        assert_eq!(
            claims,
            json!({ "iat": 1_799_999_940, "exp": 1_800_000_480, "iss": "Iv1" })
        );
    }

    #[test]
    fn lnx_30_what_is_no_key_is_refused_and_not_quoted() {
        for (text, why) in [
            ("", "not a private key"),
            ("ghp_abc", "not a private key"),
            ("-----BEGIN RSA PRIVATE KEY-----\nAAAA", "end is missing"),
            (
                "-----BEGIN RSA PRIVATE KEY-----\n?\n-----END RSA PRIVATE KEY-----",
                "damaged",
            ),
            (
                "-----BEGIN RSA PRIVATE KEY-----\nAAAA\n-----END RSA PRIVATE KEY-----",
                "not an RSA key",
            ),
        ] {
            let refused = AppKey::from_pem(text).expect_err("no key");
            assert!(refused.contains(why), "{refused}");
        }
    }
}
