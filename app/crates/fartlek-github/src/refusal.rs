//! Reading GitHub's refusals (GH-30 to GH-34). GitHub says little in the answer itself
//! and more in its headers.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use fartlek_core::{Secret, Target};
use reqwest::header::{HeaderMap, RETRY_AFTER};
use reqwest::{StatusCode, Url};
use serde::Deserialize;

use crate::Error;

/// What a call accepts from a fine-grained token.
pub const ACCEPTED_PERMISSIONS: &str = "x-accepted-github-permissions";
/// What a classic token was given. GitHub sends it for no other kind of token.
pub const TOKEN_SCOPES: &str = "x-oauth-scopes";
pub const SINGLE_SIGN_ON: &str = "x-github-sso";
pub const CALLS_LEFT: &str = "x-ratelimit-remaining";
/// When there will be more, in seconds since 1970.
pub const CALLS_RESET: &str = "x-ratelimit-reset";

const LONGEST_SAID: usize = 200;

/// What a call was about.
#[derive(Clone, Debug, Default)]
pub struct About {
    pub target: Option<Target>,
    pub runner: Option<u64>,
}

pub fn read(
    status: StatusCode,
    headers: &HeaderMap,
    body: &[u8],
    about: &About,
    token: Option<&Secret>,
) -> Error {
    let target = about.target.clone();
    let said = said(body, token);
    let says = |words: &str| said.as_ref().is_some_and(|said| said.contains(words));

    if status == StatusCode::UNAUTHORIZED {
        return Error::BadToken;
    }
    if let Some(link) = single_sign_on(headers) {
        return Error::NeedsSingleSignOn { target, link };
    }
    let forbidden = status == StatusCode::FORBIDDEN;
    if status == StatusCode::TOO_MANY_REQUESTS
        || forbidden
            && (headers.contains_key(RETRY_AFTER)
                || text(headers, CALLS_LEFT) == Some("0")
                || says("rate limit"))
    {
        let wait = asked_wait(headers, SystemTime::now());
        return Error::RateLimited { wait };
    }
    match target {
        Some(target) if status == StatusCode::NOT_FOUND => {
            let runner = about.runner;
            return Error::NotFound { target, runner };
        }
        Some(target) if forbidden && lacks_scope(headers, &target) => {
            return Error::LacksScope { target };
        }
        // The second is what it says of an organisation.
        Some(target) if forbidden && (says("admin rights") || says("org admin")) => {
            return Error::NotAdministrator { target };
        }
        _ => {}
    }
    let permissions = permissions(headers, about);
    if forbidden && says("Resource not accessible") && !permissions.is_empty() {
        return Error::LacksPermission {
            target: about.target.clone(),
            permissions,
        };
    }
    Error::Refused {
        target: about.target.clone(),
        status: status.as_u16(),
        said,
    }
}

/// How long GitHub asks to be left alone.
pub fn asked_wait(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    if let Some(seconds) = number(headers, RETRY_AFTER.as_str()) {
        return Some(Duration::from_secs(seconds));
    }
    if text(headers, CALLS_LEFT) != Some("0") {
        return None;
    }
    let reset = UNIX_EPOCH.checked_add(Duration::from_secs(number(headers, CALLS_RESET)?))?;
    // A second more, because GitHub's time has no fractions.
    let left = reset.duration_since(now).unwrap_or_default();
    Some(left + Duration::from_secs(1))
}

/// `Some` if single sign-on is what is missing, with the link if it is one to github.com.
fn single_sign_on(headers: &HeaderMap) -> Option<Option<String>> {
    let mut parts = text(headers, SINGLE_SIGN_ON)?.split(';').map(str::trim);
    if parts.next() != Some("required") {
        return None;
    }
    let link = parts.find_map(|part| Url::parse(part.strip_prefix("url=")?).ok());
    let link =
        link.filter(|link| link.scheme() == "https" && link.host_str() == Some("github.com"));
    Some(link.map(String::from))
}

fn lacks_scope(headers: &HeaderMap, target: &Target) -> bool {
    text(headers, TOKEN_SCOPES).is_some_and(|scopes| {
        let mut scopes = scopes.split(',').map(str::trim);
        !scopes.any(|scope| scope == needed_scope(target))
    })
}

/// The scope that a classic token needs to manage the runners of a target.
pub const fn needed_scope(target: &Target) -> &'static str {
    match target {
        Target::Repository(_) => "repo",
        Target::Organisation(_) => "admin:org",
    }
}

/// The permissions that the call accepts, as GitHub's settings show them. If GitHub offers a
/// choice, this is the first.
fn permissions(headers: &HeaderMap, about: &About) -> Vec<String> {
    let accepted = text(headers, ACCEPTED_PERMISSIONS).unwrap_or_default();
    let choice = accepted.split(';').next().unwrap_or_default();
    let named: Vec<_> = choice.split(',').filter_map(permission).collect();
    if !named.is_empty() {
        return named;
    }
    // Every call about the runners of one needs this.
    let needed = about.target.as_ref().and_then(|target| match target {
        Target::Repository(_) => permission("administration=write"),
        Target::Organisation(_) => permission("organization_self_hosted_runners=write"),
    });
    needed.into_iter().collect()
}

/// Turns `administration=write` into `“Administration” (read and write)`.
fn permission(accepted: &str) -> Option<String> {
    let (name, level) = accepted.trim().split_once('=')?;
    // The settings show those of organisations in a list of their own.
    let name = name.strip_prefix("organization_").unwrap_or(name);
    let words = name.replace('_', " ");
    let mut letters = words.chars();
    let first = letters.next()?.to_ascii_uppercase();
    if !words.chars().all(|c| c.is_ascii_lowercase() || c == ' ') {
        return None;
    }
    // Listing runners needs only to read, but nobody lists them without managing them too, and nobody
    // looks for a secret without saving one. A
    // person told to allow reading would be back here at the next call.
    let level = match (name, level) {
        ("administration" | "self_hosted_runners" | "secrets", _) | (_, "write") => {
            "read and write"
        }
        (_, "read") => "read-only",
        _ => return None,
    };
    let rest = letters.as_str().replace("elf hosted", "elf-hosted");
    Some(format!("“{first}{rest}” ({level})"))
}

/// GitHub's own words, on one line and without the token.
fn said(body: &[u8], token: Option<&Secret>) -> Option<String> {
    #[derive(Deserialize)]
    struct Refusal {
        message: String,
    }
    let refusal: Refusal = serde_json::from_slice(body).ok()?;
    let said = match token {
        Some(token) => token.remove_from(&refusal.message),
        None => refusal.message,
    };
    let said = said.replace(char::is_control, " ");
    let said: String = said.trim().chars().take(LONGEST_SAID).collect();
    (!said.is_empty()).then_some(said)
}

fn text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

fn number(headers: &HeaderMap, name: &str) -> Option<u64> {
    text(headers, name)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use reqwest::header::{HeaderName, HeaderValue};

    use super::*;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let pair = |(name, value): &(&'static str, &str)| {
            let value = HeaderValue::from_str(value).unwrap();
            (HeaderName::from_static(name), value)
        };
        pairs.iter().map(pair).collect()
    }

    fn forbidden(pairs: &[(&'static str, &str)], message: &str) -> Error {
        forbidden_at("acme/app", pairs, message)
    }

    fn forbidden_at(target: &str, pairs: &[(&'static str, &str)], message: &str) -> Error {
        let about = About {
            target: Some(Target::parse(target).unwrap()),
            runner: None,
        };
        let body = serde_json::json!({ "message": message }).to_string();
        let token = Secret::new("ghp_not_a_real_token".to_owned());
        read(
            StatusCode::FORBIDDEN,
            &headers(pairs),
            body.as_bytes(),
            &about,
            token.as_ref(),
        )
    }

    fn missing(accepted: &str) -> Vec<String> {
        let pairs = [(ACCEPTED_PERMISSIONS, accepted)];
        match forbidden(&pairs, "Resource not accessible by personal access token") {
            Error::LacksPermission { permissions, .. } => permissions,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn gh_30_the_permissions_come_from_github_s_header() {
        let administration = "“Administration” (read and write)";
        assert_eq!(missing("administration=write"), [administration]);
        assert_eq!(missing("administration=read"), [administration]);
        assert_eq!(
            missing("pull_requests=read,contents=write; issues=read"),
            ["“Pull requests” (read-only)", "“Contents” (read and write)"]
        );
        // Without a header that makes sense, it says what every such call needs.
        for nonsense in ["", "=", "administration", "A[=read", "x=admin"] {
            assert_eq!(missing(nonsense), [administration], "{nonsense:?}");
        }
    }

    #[test]
    fn gh_31_an_organisation_has_a_permission_and_a_scope_of_its_own() {
        let runners = "“Self-hosted runners” (read and write)";
        for accepted in [
            "organization_self_hosted_runners=read",
            "organization_self_hosted_runners=write",
            "",
        ] {
            let pairs = [(ACCEPTED_PERMISSIONS, accepted)];
            let words = "Resource not accessible by personal access token";
            let Error::LacksPermission { permissions, .. } = forbidden_at("acme", &pairs, words)
            else {
                panic!("{accepted:?}");
            };
            assert_eq!(permissions, [runners], "{accepted:?}");
        }
        let words = "You must be an org admin.";
        let target = Target::parse("acme").unwrap();
        for scopes in ["", "repo, read:org, gist"] {
            let refused = forbidden_at("acme", &[(TOKEN_SCOPES, scopes)], words);
            let target = target.clone();
            assert_eq!(refused, Error::LacksScope { target }, "{scopes:?}");
        }
        // Somebody whose token could do it, and who is no owner.
        let refused = forbidden_at("acme", &[(TOKEN_SCOPES, "repo, admin:org")], words);
        assert_eq!(refused, Error::NotAdministrator { target });
    }

    #[test]
    fn gh_30_a_refusal_for_another_reason_is_not_called_a_missing_permission() {
        let pairs = [
            (ACCEPTED_PERMISSIONS, "administration=write"),
            (TOKEN_SCOPES, "repo, workflow"),
        ];
        let words = "`acme` forbids access via a personal access token (classic).";
        let Error::Refused { said, .. } = forbidden(&pairs, words) else {
            panic!("it was given a reason of its own");
        };
        assert_eq!(said.as_deref(), Some(words));
    }

    #[test]
    fn gh_33_only_a_link_to_github_is_passed_on() {
        let link = |value: &str| match forbidden(&[(SINGLE_SIGN_ON, value)], "") {
            Error::NeedsSingleSignOn { link, .. } => link,
            other => panic!("{other:?}"),
        };
        let sso = "https://github.com/orgs/acme/sso?authorization_request=A1";
        assert_eq!(link(&format!("required; url={sso}")).as_deref(), Some(sso));
        for wrong in [
            "required",
            "required; url=",
            "required; url=http://github.com/orgs/acme/sso",
            "required; url=https://github.com.example.com/sso",
            "required; url=https://github.com@example.com/sso",
        ] {
            assert_eq!(link(wrong), None, "{wrong}");
        }
        // This one comes with answers that were given.
        let partial = [(SINGLE_SIGN_ON, "partial-results; organizations=1")];
        assert!(matches!(forbidden(&partial, "No"), Error::Refused { .. }));
    }

    #[test]
    fn gh_22_the_wait_is_the_one_github_asks_for() {
        let now = UNIX_EPOCH + Duration::from_secs(1000);
        let wait = |pairs: &[_]| asked_wait(&headers(pairs), now).map(|wait| wait.as_secs());
        assert_eq!(wait(&[("retry-after", "7")]), Some(7));
        assert_eq!(wait(&[(CALLS_LEFT, "0"), (CALLS_RESET, "1030")]), Some(31));
        assert_eq!(wait(&[(CALLS_LEFT, "0"), (CALLS_RESET, "900")]), Some(1));
        assert_eq!(wait(&[(CALLS_LEFT, "5"), (CALLS_RESET, "1030")]), None);
        let far = u64::MAX.to_string();
        assert_eq!(wait(&[(CALLS_LEFT, "0"), (CALLS_RESET, &far)]), None);
        assert_eq!(wait(&[("retry-after", "soon")]), None);

        let limited =
            |pairs: &[_], words| matches!(forbidden(pairs, words), Error::RateLimited { .. });
        assert!(limited(&[("retry-after", "7")], ""));
        assert!(limited(&[(CALLS_LEFT, "0")], ""));
        assert!(limited(&[], "You have exceeded a secondary rate limit."));
        assert!(!limited(&[(CALLS_LEFT, "5")], "No"));
    }

    #[test]
    fn gh_7_github_s_words_are_printed_without_the_token_and_on_one_line() {
        let words = "no\n\u{1b}[31m ghp_not_a_real_token";
        let Error::Refused { said, .. } = forbidden(&[], words) else {
            panic!("not refused");
        };
        assert_eq!(said.as_deref(), Some("no  [31m [secret]"));
    }
}
