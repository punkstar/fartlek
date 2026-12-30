use std::fmt;
use std::time::Duration;

use fartlek_core::Target;

use crate::refusal::needed_scope;

pub type Result<T> = std::result::Result<T, Error>;

/// Why a call to GitHub did not give an answer that can be used. None of these carries a
/// token (GH-7).
///
/// `Display` completes "because …". [`next_step`](Error::next_step) says what to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// GitHub does not know the token.
    BadToken,
    /// The token has not been authorised for an organisation's single sign-on (GH-33).
    NeedsSingleSignOn {
        target: Option<Target>,
        /// Where to authorise it. It works for an hour.
        link: Option<String>,
    },
    /// A fine-grained token was not given these permissions (GH-30).
    LacksPermission {
        target: Option<Target>,
        /// As GitHub's settings show them, such as `“Administration” (read and write)`.
        permissions: Vec<String>,
    },
    /// A classic token was not given the scope that the target needs: `repo` for a repository, and
    /// `admin:org` for an organisation (GH-30, GH-31).
    LacksScope {
        target: Target,
    },
    /// The token is for someone who cannot administer the repository, or is no owner of the
    /// organisation (GH-31, GH-32).
    NotAdministrator {
        target: Target,
    },
    /// It does not exist, or the token cannot see it (GH-34).
    NotFound {
        target: Target,
        /// The runner that was not found there, if the call was about one.
        runner: Option<u64>,
    },
    /// GitHub wants fewer calls.
    RateLimited {
        /// How long GitHub asks to wait, if it said.
        wait: Option<Duration>,
    },
    /// GitHub said no for another reason.
    Refused {
        target: Option<Target>,
        status: u16,
        /// GitHub's own words, made safe to print.
        said: Option<String>,
    },
    /// GitHub answered that something is wrong on its side.
    Broken {
        status: u16,
    },
    TookTooLong,
    /// There was no answer.
    Failed(String),
    /// There was an answer that cannot be used. Completes "GitHub's answer …".
    Nonsense(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadToken => {
                f.write_str("GitHub does not accept the token, which may have expired")
            }
            Self::NeedsSingleSignOn { target, .. } => {
                let owner = target.as_ref().map_or("the organisation", |t| t.owner());
                write!(
                    f,
                    "{owner} requires single sign-on, and the token is not authorised for it"
                )
            }
            Self::LacksPermission {
                target,
                permissions,
            } => {
                let permissions = permissions.join(" and ");
                write!(f, "the token lacks the permission {permissions}")?;
                match target {
                    Some(target) => write!(f, " for {target}"),
                    None => Ok(()),
                }
            }
            Self::LacksScope { target } => write!(
                f,
                "the token lacks the `{}` scope, which managing the runners of {target} needs",
                needed_scope(target)
            ),
            Self::NotAdministrator { target } => match target {
                Target::Repository(_) => {
                    write!(f, "the token has no administrator access to {target}")
                }
                Target::Organisation(_) => {
                    write!(f, "the token may not manage the runners of {target}")
                }
            },
            Self::NotFound {
                target,
                runner: None,
            } => {
                write!(f, "GitHub shows this token no {} {target}", target.kind())
            }
            Self::NotFound {
                target,
                runner: Some(id),
            } => write!(f, "GitHub shows this token no runner {id} in {target}"),
            Self::RateLimited { .. } => f.write_str("GitHub has had too many calls for now"),
            Self::Refused { status, said, .. } => match said {
                Some(said) => write!(f, "GitHub refused with status {status}, “{said}”"),
                None => write!(f, "GitHub refused with status {status}"),
            },
            Self::Broken { status } => write!(f, "GitHub is having trouble: status {status}"),
            Self::TookTooLong => f.write_str("GitHub took too long to answer"),
            Self::Failed(why) => write!(f, "GitHub could not be asked: {why}"),
            Self::Nonsense(why) => write!(f, "GitHub's answer {why}"),
        }
    }
}

const ADMINISTRATOR: &str =
    "Managing a repository's runners needs administrator access to the repository.";
const OWNER: &str = "Managing an organisation's runners needs an owner of the organisation.";
const OWNER_AND_SCOPE: &str = "Managing an organisation's runners needs an owner of the \
                               organisation, and a classic token needs the `admin:org` scope.";

/// What managing the runners of a target needs, in a whole sentence (GH-31, GH-32).
const fn needs(target: &Target) -> &'static str {
    match target {
        Target::Repository(_) => ADMINISTRATOR,
        Target::Organisation(_) => OWNER_AND_SCOPE,
    }
}

impl Error {
    /// What the person can do about it, in whole sentences.
    pub fn next_step(&self) -> String {
        match self {
            Self::BadToken => {
                "Make a new token at https://github.com/settings/tokens and pipe it into \
                 `fartlek auth login --with-token`."
                    .to_owned()
            }
            Self::NeedsSingleSignOn {
                link: Some(link), ..
            } => format!("Open {link} within an hour to authorise the token, then try again."),
            Self::NeedsSingleSignOn { link: None, .. } => {
                "Open https://github.com/settings/tokens, choose “Configure SSO” beside the \
                 token and authorise it, then try again."
                    .to_owned()
            }
            Self::LacksPermission {
                target,
                permissions,
            } => {
                let give = format!(
                    "Open https://github.com/settings/personal-access-tokens, edit the token \
                     and give it {}",
                    permissions.join(" and ")
                );
                match target {
                    Some(Target::Repository(_)) => {
                        format!("{give} under “Repository permissions”. {ADMINISTRATOR}")
                    }
                    Some(target @ Target::Organisation(_)) => format!(
                        "{give} under “Organization permissions”. If it has no such list, make a new \
                         one with {target} as its resource owner. {OWNER}"
                    ),
                    None => format!("{give}."),
                }
            }
            Self::LacksScope { target } => {
                let needs = match target {
                    Target::Repository(_) => ADMINISTRATOR,
                    Target::Organisation(_) => OWNER,
                };
                format!(
                    "Open https://github.com/settings/tokens, edit the token and tick `{}`. {needs}",
                    needed_scope(target)
                )
            }
            Self::NotAdministrator { target } => match target {
                Target::Repository(_) => format!(
                    "{ADMINISTRATOR} Ask an administrator of {target} to give you the Admin role, \
                     or use the token of someone who has it."
                ),
                Target::Organisation(_) => format!(
                    "{OWNER_AND_SCOPE} Ask an owner of {target} to make you one, or use the token \
                     of someone who is."
                ),
            },
            Self::NotFound {
                target: Target::Organisation(_),
                runner: None,
            } => format!(
                "Either it does not exist or the token cannot see it. Check the spelling. A \
                 person's account has no runners of its own, so if it is one, name one of its \
                 repositories, as `owner/name`. {OWNER_AND_SCOPE}"
            ),
            Self::NotFound { runner: None, .. } => {
                "Either it does not exist or the token cannot see it. Check the spelling. If it \
                 is right, give the token access: a classic token needs the `repo` scope, and a \
                 fine-grained one has to include the repository."
                    .to_owned()
            }
            Self::NotFound {
                runner: Some(_), ..
            } => "Either it is no longer registered or the token cannot see it.".to_owned(),
            Self::RateLimited { wait: Some(wait) } => match wait.as_secs().div_ceil(60) {
                0 | 1 => "Try again in a minute.".to_owned(),
                minutes => format!("Try again in {minutes} minutes."),
            },
            Self::RateLimited { wait: None } => "Try again in a few minutes.".to_owned(),
            // GitHub understood the call and knows who asks.
            Self::Refused { status: 422, .. } => {
                "This is not about the token. Try again in a few minutes.".to_owned()
            }
            Self::Refused {
                target: Some(target),
                ..
            } => format!("Check that the token may do this. {}", needs(target)),
            Self::Refused { target: None, .. } => "Check that the token may do this.".to_owned(),
            Self::Broken { .. } => {
                "Try again in a moment. https://www.githubstatus.com says how GitHub is doing."
                    .to_owned()
            }
            Self::TookTooLong | Self::Failed(_) => {
                "Check the network connection and try again.".to_owned()
            }
            Self::Nonsense(_) => "Try again in a moment.".to_owned(),
        }
    }
}

impl Error {
    /// The same for a token that came from the `gh` tool, which can be given a scope with a command
    /// (GH-31). By itself `gh` asks for one that may only see organisations.
    pub fn next_step_with_gh(&self) -> String {
        const ADD: &str = "`gh auth refresh --hostname github.com --scopes admin:org`";
        let next = self.next_step();
        match self {
            Self::LacksScope {
                target: Target::Organisation(_),
            } => format!("Run {ADD}, which adds it, then try again. {OWNER}"),
            // It is not about the token.
            Self::Refused { status: 422, .. } => next,
            // The scope may be what is missing, and GitHub did not say.
            Self::NotAdministrator {
                target: Target::Organisation(_),
            }
            | Self::NotFound {
                target: Target::Organisation(_),
                runner: None,
            }
            | Self::Refused {
                target: Some(Target::Organisation(_)),
                ..
            } => format!("{next} The token is from the gh tool, and {ADD} adds the scope to it."),
            _ => next,
        }
    }
}

impl std::error::Error for Error {}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            return Self::TookTooLong;
        }
        // reqwest's own text leaves out the reason, which is further in.
        let mut cause: &dyn std::error::Error = &error;
        while let Some(next) = cause.source() {
            cause = next;
        }
        Self::Failed(cause.to_string())
    }
}
