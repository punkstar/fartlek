use std::fmt;

use crate::Invalid;

const LONGEST_LOGIN: usize = 39;
const LONGEST_NAME: usize = 100;

/// Where a target is (GH-12). There is only one for now. It is part of every target, so that
/// what stores and sends targets need not change when there are more.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Host {
    #[default]
    GitHubCom,
}

impl Host {
    pub const fn name(self) -> &'static str {
        match self {
            Self::GitHubCom => "github.com",
        }
    }

    pub fn named(name: &str) -> Result<Self, Invalid> {
        if name == Self::GitHubCom.name() {
            return Ok(Self::GitHubCom);
        }
        Err(Invalid {
            field: "host",
            why: format!("Fartlek cannot use {name:?}"),
            next: "Only github.com works for now.".to_owned(),
        })
    }
}

/// What a runner is registered with (GH-10).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    Repository(Repository),
    Organisation(Organisation),
}

/// A repository on GitHub. Its parts are checked when it is made, so they are safe in the
/// path of an address.
///
/// GitHub ignores case in names and this does not. The client's check of a target gives back
/// GitHub's own spelling, which is the one to keep.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Repository {
    host: Host,
    owner: String,
    name: String,
}

/// An organisation on GitHub.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Organisation {
    host: Host,
    login: String,
}

impl Target {
    /// Reads `owner/name` as a repository and a bare name as an organisation. Where someone
    /// said which it is, use [`Repository::parse`] or [`Organisation::parse`].
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        if text.contains('/') {
            Repository::parse(text).map(Self::Repository)
        } else {
            Organisation::parse(text).map(Self::Organisation)
        }
    }

    pub fn host(&self) -> Host {
        match self {
            Self::Repository(repository) => repository.host(),
            Self::Organisation(organisation) => organisation.host(),
        }
    }

    /// What it is, in a word.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Repository(_) => "repository",
            Self::Organisation(_) => "organisation",
        }
    }

    /// Who it belongs to on GitHub. An organisation belongs to itself.
    pub fn owner(&self) -> &str {
        match self {
            Self::Repository(repository) => repository.owner(),
            Self::Organisation(organisation) => organisation.login(),
        }
    }

    /// The address of its page on GitHub.
    pub fn page(&self) -> String {
        format!("https://{}/{self}", self.host().name())
    }
}

impl Repository {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let parts = text.split_once('/');
        let parts = parts.filter(|(owner, name)| is_login(owner) && is_repository_name(name));
        let (owner, name) = parts.ok_or_else(|| Invalid {
            field: "target",
            why: format!("{text:?} does not name a repository"),
            next: "Write a repository as `owner/name`.".to_owned(),
        })?;
        Ok(Self {
            host: Host::default(),
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    pub fn host(&self) -> Host {
        self.host
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Organisation {
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        if !is_login(text) {
            return Err(Invalid {
                field: "target",
                why: format!("{text:?} does not name an organisation"),
                next: "Write an organisation as its name alone, and a repository as `owner/name`."
                    .to_owned(),
            });
        }
        Ok(Self {
            host: Host::default(),
            login: text.to_owned(),
        })
    }

    pub fn host(&self) -> Host {
        self.host
    }

    pub fn login(&self) -> &str {
        &self.login
    }
}

impl From<Repository> for Target {
    fn from(repository: Repository) -> Self {
        Self::Repository(repository)
    }
}

impl From<Organisation> for Target {
    fn from(organisation: Organisation) -> Self {
        Self::Organisation(organisation)
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Repository(repository) => repository.fmt(f),
            Self::Organisation(organisation) => organisation.fmt(f),
        }
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

impl fmt::Display for Organisation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.login)
    }
}

/// Accounts that a company manages have a `_` in their names.
fn is_login(text: &str) -> bool {
    text.len() <= LONGEST_LOGIN
        && text.starts_with(|c: char| c.is_ascii_alphanumeric())
        && has_only(text, "-_")
}

fn is_repository_name(text: &str) -> bool {
    (1..=LONGEST_NAME).contains(&text.len())
        && has_only(text, "-_.")
        && ![".", ".."].contains(&text)
}

fn has_only(text: &str, punctuation: &str) -> bool {
    text.chars()
        .all(|c| c.is_ascii_alphanumeric() || punctuation.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_6_a_target_has_a_page() {
        let page = |text| Target::parse(text).unwrap().page();
        assert_eq!(page("acme/web"), "https://github.com/acme/web");
        assert_eq!(page("example-org"), "https://github.com/example-org");
    }

    #[test]
    fn gh_10_a_name_with_an_owner_is_a_repository_and_a_bare_one_an_organisation() {
        let Ok(Target::Repository(repository)) = Target::parse("acme/ios-app_2.0") else {
            panic!("not a repository");
        };
        assert_eq!(repository.owner(), "acme");
        assert_eq!(repository.name(), "ios-app_2.0");
        assert_eq!(repository.to_string(), "acme/ios-app_2.0");

        let Ok(Target::Organisation(organisation)) = Target::parse("acme") else {
            panic!("not an organisation");
        };
        assert_eq!(organisation.login(), "acme");
        assert_eq!(organisation.to_string(), "acme");
    }

    #[test]
    fn gh_10_someone_who_says_which_it_is_is_held_to_it() {
        assert!(Repository::parse("acme/ios-app").is_ok());
        assert!(Repository::parse("acme").is_err());
        assert!(Organisation::parse("acme").is_ok());
        assert!(Organisation::parse("acme/ios-app").is_err());
    }

    #[test]
    fn gh_10_nothing_else_is_a_target() {
        let long_login = "a".repeat(40);
        let long_name = format!("acme/{}", "a".repeat(101));
        for text in [
            "",
            "/",
            "acme/",
            "/app",
            "acme/app/x",
            "acme/.",
            "acme/..",
            "../app",
            "-acme/app",
            "ac me/app",
            "acme/app?x",
            "acme/app#x",
            "acme/app%2f",
            "acme/app\n",
            "acmé",
            "https://github.com/acme/app",
            &long_login,
            &long_name,
        ] {
            let invalid = Target::parse(text).unwrap_err();
            assert_eq!(invalid.field, "target", "{text:?}");
            assert!(invalid.next.contains("`owner/name`"), "{text:?}");
        }
    }

    #[test]
    fn gh_12_every_target_has_a_host_and_only_github_com_works() {
        assert_eq!(Host::named("github.com"), Ok(Host::GitHubCom));
        assert_eq!(Host::named("github.acme.com").unwrap_err().field, "host");
        let repository = Repository::parse("acme/app").unwrap();
        assert_eq!(repository.host().name(), "github.com");
        let organisation = Organisation::parse("acme").unwrap();
        assert_eq!(organisation.host().name(), "github.com");
    }
}
