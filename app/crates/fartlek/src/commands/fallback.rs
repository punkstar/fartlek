//! `fartlek fallback token`: the token that the fallback action needs, as a secret of repositories
//! (GH-50 to GH-56). GitHub lets only a person make the token, in the browser. This does the rest.

use std::path::Path;

use clap::{Args, Subcommand};
use fartlek_core::{Organisation, Repository, Secret, Target, parse_token};
use fartlek_github::fake::check_token_for;
use fartlek_github::{CHECK_TOKEN_SECRET, EncryptionKey, Error};
use fartlek_tui::TokenPage;
use serde::Serialize;

use super::auth::token_from_stdin;
use crate::ask::{self, AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::Client;
use crate::failure::{Exit, Failure};
use crate::output::{Output, ResultArgs};
use crate::{browser, daemon, github};

const WHAT: &str = "save the fallback action's token";

/// How every fine-grained token begins. GitHub's other kinds cannot be held to one permission.
const FINE_GRAINED: &str = "github_pat_";

/// The longest that GitHub gives a token which ends by itself.
const DAYS: u32 = 366;

/// The longest name that GitHub takes for a token.
const LONGEST_NAME: usize = 40;

#[derive(Subcommand)]
pub enum FallbackCommand {
    /// Save the token that the fallback action needs as the secret `RUNNER_CHECK_TOKEN` of repositories.
    /// You make it in your browser, on a page that is filled in already, and paste it here.
    Token(TokenArgs),
}

#[derive(Args)]
pub struct TokenArgs {
    /// The repositories, written `owner/name`. They share the token, so they all need the same owner.
    #[arg(required = true, value_name = "OWNER/NAME", value_parser = repository)]
    repositories: Vec<Repository>,

    /// The runners belong to the organisation that owns the repositories, and not to each repository.
    #[arg(long)]
    org: bool,

    /// Read the token from standard input, and open no page.
    #[arg(long)]
    with_token: bool,

    /// Open no browser, and only say which page to open.
    #[arg(long, conflicts_with = "with_token")]
    no_browser: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    result: ResultArgs,
}

fn repository(text: &str) -> Result<Repository, String> {
    Repository::parse(text).map_err(|invalid| format!("{}. {}", invalid.why, invalid.next))
}

/// A repository that can get the secret.
struct Ready {
    repository: Repository,
    key: EncryptionKey,
    /// Whether it has one that would be replaced.
    has_one: bool,
}

#[derive(Serialize)]
struct Saved {
    secret: &'static str,
    repositories: Vec<SavedIn>,
}

#[derive(Serialize)]
struct SavedIn {
    repository: String,
    /// Whether there was one before.
    replaced: bool,
}

pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    command: &FallbackCommand,
) -> Result<(), Failure> {
    let FallbackCommand::Token(args) = command;
    token(output, socket, args).await
}

async fn token(output: &Output, socket: Option<&Path>, args: &TokenArgs) -> Result<(), Failure> {
    one_owner(&args.repositories)?;
    if !args.dry_run.dry_run && !args.with_token && !ask::is_terminal() {
        return Err(Failure {
            exit: Exit::Refused,
            what: WHAT.to_owned(),
            why: "the token has to be pasted, and there is nobody at a terminal to do it"
                .to_owned(),
            next: "Run it at a terminal, or pipe the token in with `--with-token`.".to_owned(),
        });
    }
    // Only a daemon that was named can be a simulated one, and nothing else is wanted of it.
    let client = match socket {
        Some(_) => Some(daemon::connect(output, socket).await?),
        None => None,
    };
    let simulated = client.as_ref().is_some_and(|client| client.info.simulated);
    let connection = github::connect(output, client.as_ref(), WHAT).await?;
    let ready = ready(&connection, &args.repositories).await?;
    // A repository may have moved to another owner.
    one_owner(ready.iter().map(|ready| &ready.repository))?;

    let changes: Vec<_> = ready.iter().map(change).collect();
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &changes);
    }
    if ready.iter().any(|ready| ready.has_one) {
        confirm_changes(output, &args.ask, WHAT, &changes)?;
    }
    let token = match args.with_token {
        true => token_from_stdin().map_err(|(exit, why)| Failure {
            exit,
            what: WHAT.to_owned(),
            why,
            next: "Pipe one in, such as from a file with `--with-token < file`.".to_owned(),
        })?,
        false => pasted(output, &ready, args, simulated).await?,
    };
    try_out(output, &connection, &ready, &token, args.org).await?;
    let count = ready.len();
    let (saved, failures) = save(&connection, &ready, &token).await;
    if !saved.is_empty() {
        let names: Vec<_> = saved.iter().map(|saved| &*saved.repository).collect();
        let text = format!(
            "The secret {CHECK_TOKEN_SECRET} is saved for {}. In a workflow, give it to the fallback \
             action as `github-token: ${{{{ secrets.{CHECK_TOKEN_SECRET} }}}}`.",
            names.join(", ")
        );
        let saved = Saved {
            secret: CHECK_TOKEN_SECRET,
            repositories: saved,
        };
        output.outcome(&args.result, &saved, &text)?;
    }
    ended(output, count, failures)
}

/// What the terminal interface shows before it takes a token (TUI-73).
pub async fn token_page(
    output: &Output,
    client: &Client,
    repositories: &[String],
    org: bool,
) -> Result<TokenPage, Failure> {
    let (_, ready) = ready_for(output, client, repositories).await?;
    let simulated = client.info.simulated;
    let names = |ready: &Ready| ready.repository.to_string();
    let owner = ready.first().map(|first| first.repository.owner());
    Ok(TokenPage {
        repositories: ready.iter().map(names).collect(),
        replaced: ready
            .iter()
            .filter(|ready| ready.has_one)
            .map(names)
            .collect(),
        address: page(&ready, org),
        can_open: !simulated && browser::is_here(),
        permission: permission(org),
        pretend: owner.filter(|_| simulated).map(check_token_for),
    })
}

/// Tries the token that was pasted into the terminal interface, and saves it for all of them.
pub async fn save_pasted(
    output: &Output,
    client: &Client,
    repositories: &[String],
    org: bool,
    token: &Secret,
) -> Result<(), Failure> {
    let (connection, ready) = ready_for(output, client, repositories).await?;
    try_out(output, &connection, &ready, token, org).await?;
    let (saved, mut failures) = save(&connection, &ready, token).await;
    if ready.len() == 1 {
        return failures.pop().map_or(Ok(()), Err);
    }
    let Some(first) = failures.first() else {
        return Ok(());
    };
    let saved = match &saved[..] {
        [] => "It is saved for none of them.".to_owned(),
        saved => {
            let names: Vec<_> = saved.iter().map(|saved| &*saved.repository).collect();
            format!("It is saved for {}.", names.join(", "))
        }
    };
    Err(Failure {
        exit: Exit::CommandFailed,
        what: format!(
            "save the token for {} of {} repositories",
            failures.len(),
            ready.len()
        ),
        why: first.why.clone(),
        next: format!("{saved} {}", first.next),
    })
}

async fn ready_for(
    output: &Output,
    client: &Client,
    repositories: &[String],
) -> Result<(github::Connection, Vec<Ready>), Failure> {
    let repositories = repositories.iter().map(|name| Repository::parse(name));
    let repositories: Vec<_> = repositories
        .collect::<Result<_, _>>()
        .map_err(|invalid| Failure::invalid(WHAT, invalid))?;
    let connection = github::connect(output, Some(client), WHAT).await?;
    let ready = ready(&connection, &repositories).await?;
    // A repository may have moved to another owner.
    one_owner(ready.iter().map(|ready| &ready.repository))?;
    Ok((connection, ready))
}

/// Makes sure that the token does what the fallback action needs, and is of a kind that can do no more
/// (GH-53).
async fn try_out(
    output: &Output,
    connection: &github::Connection,
    ready: &[Ready],
    token: &Secret,
    org: bool,
) -> Result<(), Failure> {
    if !token.expose().starts_with(FINE_GRAINED) {
        return Err(not_usable(
            "it is not a fine-grained token. Any other kind that can list runners can also change your \
             repositories, and whoever can change a workflow can use this secret",
            org,
        ));
    }
    let with_token = connection.github.with_token(token);
    let with_token = with_token.map_err(|error| github::failure(WHAT, &error))?;
    for target in targets(ready, org)? {
        output.detail(&format!("Trying the token on the runners of {target}."));
        let tried = with_token.can_list_runners(&target).await;
        tried.map_err(|error| refused(&target, &error, org))?;
    }
    Ok(())
}

/// A fine-grained token is for what one owner has.
fn one_owner<'a>(repositories: impl IntoIterator<Item = &'a Repository>) -> Result<(), Failure> {
    let mut repositories = repositories.into_iter();
    let Some(first) = repositories.next() else {
        return Ok(());
    };
    match repositories.find(|other| !other.owner().eq_ignore_ascii_case(first.owner())) {
        None => Ok(()),
        Some(other) => Err(Failure {
            exit: Exit::WrongCommandLine,
            what: WHAT.to_owned(),
            why: format!("{first} and {other} have different owners, and a token is for only one"),
            next: "Run the command once for each owner.".to_owned(),
        }),
    }
}

/// Finds out what GitHub would refuse, before anybody makes a token for nothing (GH-55).
async fn ready(
    connection: &github::Connection,
    repositories: &[Repository],
) -> Result<Vec<Ready>, Failure> {
    let github = &connection.github;
    let failed = |error: Error| connection.failure(WHAT, &error);
    let mut all: Vec<Ready> = vec![];
    for repository in repositories {
        let target = github.check(&repository.clone().into()).await;
        let Target::Repository(repository) = target.map_err(failed)? else {
            continue;
        };
        // One may be named twice, also by an old name.
        if all.iter().any(|ready| ready.repository == repository) {
            continue;
        }
        let key = github.encryption_key(&repository).await.map_err(failed)?;
        let has_one = github.has_check_token(&repository).await.map_err(failed)?;
        all.push(Ready {
            repository,
            key,
            has_one,
        });
    }
    Ok(all)
}

fn change(ready: &Ready) -> Change {
    let verb = if ready.has_one { "replace" } else { "save" };
    Change {
        what: format!(
            "{verb} the secret {CHECK_TOKEN_SECRET} of {}",
            ready.repository
        ),
        steps: vec![],
    }
}

/// What the token has to list the runners of.
fn targets(ready: &[Ready], org: bool) -> Result<Vec<Target>, Failure> {
    let repositories = ready.iter().map(|ready| &ready.repository);
    if !org {
        return Ok(repositories.cloned().map(Target::from).collect());
    }
    let owner = repositories.map(Repository::owner).next();
    let organisation = owner.map(Organisation::parse).transpose();
    let organisation = organisation.map_err(|invalid| Failure::invalid(WHAT, invalid))?;
    Ok(organisation.map(Target::from).into_iter().collect())
}

/// The permission that the token needs, as GitHub's settings show it.
const fn permission(org: bool) -> &'static str {
    match org {
        false => "“Administration” (read-only)",
        true => "the organisation's “Self-hosted runners” (read-only)",
    }
}

/// GitHub's page for a new token, with all filled in that can be (GH-51). The repositories cannot.
fn page(ready: &[Ready], org: bool) -> String {
    let first = ready.first().map(|ready| &ready.repository);
    let owner = first.map_or("", Repository::owner);
    let whose = match ready {
        [only] => only.repository.name(),
        _ => owner,
    };
    // All of it is made of letters, digits and `.`, `_`, `-`, so nothing has to be escaped.
    let mut name = format!("runner-check-{whose}");
    name.truncate(LONGEST_NAME);
    let permission = match org {
        false => "administration",
        true => "organization_self_hosted_runners",
    };
    format!(
        "https://github.com/settings/personal-access-tokens/new?name={name}&target_name={owner}\
         &expires_in={DAYS}&{permission}=read"
    )
}

/// Has the person make the token, and takes it from them.
async fn pasted(
    output: &Output,
    ready: &[Ready],
    args: &TokenArgs,
    simulated: bool,
) -> Result<Secret, Failure> {
    let address = page(ready, args.org);
    let opened = !args.no_browser && !simulated && browser::open(&address).await;
    let start = match opened {
        true => {
            format!("GitHub opens in your browser. If it does not, open this page:\n  {address}")
        }
        false => format!("Open this page in your browser:\n  {address}"),
    };
    let names: Vec<_> = ready
        .iter()
        .map(|ready| ready.repository.to_string())
        .collect();
    let choose = match args.org {
        false => format!(
            "Under “Repository access”, press “Only select repositories” and choose {}. ",
            names.join(", ")
        ),
        true => String::new(),
    };
    let pretend = match (simulated, ready.first()) {
        (true, Some(first)) => format!(
            "This is a simulation, so you can paste `{}` instead.\n",
            check_token_for(first.repository.owner())
        ),
        _ => String::new(),
    };
    let question = format!(
        "{start}\n{choose}Its one permission is {}. Press “Generate token”, then copy the token.\n\
         {pretend}Paste it here, where it is not shown: ",
        permission(args.org)
    );
    let line = ask::hidden_line(output, &question).map_err(|error| Failure {
        exit: Exit::CommandFailed,
        what: WHAT.to_owned(),
        why: format!("the terminal cannot hide what is typed: {error}"),
        next: "Pipe the token in with `--with-token` instead.".to_owned(),
    })?;
    let line = line.ok_or_else(|| Failure {
        exit: Exit::Interrupted,
        what: WHAT.to_owned(),
        why: "it was interrupted".to_owned(),
        next: "Nothing was saved. Run the command again when you have the token.".to_owned(),
    })?;
    let token = parse_token(&line).ok().flatten();
    token.ok_or_else(|| Failure {
        exit: Exit::SignIn,
        what: WHAT.to_owned(),
        why: "what was pasted is not a token".to_owned(),
        next: "Nothing was saved. Run the command again and paste the whole token.".to_owned(),
    })
}

fn not_usable(why: &str, org: bool) -> Failure {
    Failure {
        exit: Exit::SignIn,
        what: WHAT.to_owned(),
        why: why.to_owned(),
        next: format!(
            "Nothing was saved. Make a fine-grained token with {} on GitHub's page, and try again with \
             that one.",
            permission(org)
        ),
    }
}

/// What is wrong with the token that was given. The person's own token is not the one that GitHub
/// refused, so its messages do not fit.
fn refused(target: &Target, error: &Error, org: bool) -> Failure {
    let why = match error {
        Error::BadToken => "GitHub does not accept that token".to_owned(),
        Error::LacksPermission { .. }
        | Error::LacksScope { .. }
        | Error::NotAdministrator { .. }
        | Error::NotFound { .. }
        | Error::Refused { .. } => format!("that token may not list the runners of {target}"),
        // These are not about the token, or say themselves what to do with it.
        error => return github::failure(WHAT, error),
    };
    not_usable(&why, org)
}

/// Saves the token for each repository. One that fails does not keep it from the others (CLI-15).
async fn save(
    connection: &github::Connection,
    ready: &[Ready],
    token: &Secret,
) -> (Vec<SavedIn>, Vec<Failure>) {
    let (mut saved, mut failures) = (vec![], vec![]);
    for Ready {
        repository,
        key,
        has_one,
    } in ready
    {
        match connection
            .github
            .save_check_token(repository, key, token)
            .await
        {
            Ok(()) => saved.push(SavedIn {
                repository: repository.to_string(),
                replaced: *has_one,
            }),
            Err(error) => {
                let what = format!("save the secret {CHECK_TOKEN_SECRET} of {repository}");
                failures.push(connection.failure(&what, &error));
            }
        }
    }
    (saved, failures)
}

fn ended(output: &Output, count: usize, mut failures: Vec<Failure>) -> Result<(), Failure> {
    let failed = failures.len();
    if count == 1 {
        return failures.pop().map_or(Ok(()), Err);
    }
    for failure in &failures {
        output.fail(failure);
    }
    let exit = match failed {
        0 => return Ok(()),
        _ if failed < count => Exit::SomeFailed,
        _ => Exit::CommandFailed,
    };
    Err(Failure {
        exit,
        what: format!("save the token for {failed} of {count} repositories"),
        why: "of what is said above".to_owned(),
        next: "Put that right, then run the command again for those.".to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use fartlek_github::GitHub;
    use fartlek_github::fake::{Call, FakeGitHub, Fault};
    use tempfile::TempDir;

    use super::*;
    use crate::output::Volume;
    use crate::terminal::When;

    async fn pretend(names: &[&str]) -> (TempDir, FakeGitHub, github::Connection, Vec<Ready>) {
        let dir = tempfile::tempdir().unwrap();
        let socket: PathBuf = dir.path().join("github.sock");
        let fake = FakeGitHub::default();
        let listener = tokio::net::UnixListener::bind(&socket).unwrap();
        tokio::spawn(fake.clone().serve(listener));
        let named: Vec<_> = names
            .iter()
            .map(|name| Repository::parse(name).unwrap())
            .collect();
        for repository in &named {
            fake.add_repository(repository.clone(), true);
        }
        let connection = github::Connection {
            github: GitHub::fake(&socket).unwrap(),
            source: None,
        };
        let ready = ready(&connection, &named).await.unwrap();
        (dir, fake, connection, ready)
    }

    #[tokio::test]
    async fn gh_50_cli_15_one_repository_that_fails_does_not_keep_the_token_from_the_others() {
        let (_dir, fake, connection, ready) = pretend(&["acme/app", "acme/web", "acme/app"]).await;
        assert_eq!(ready.len(), 2, "one that is named twice counts once");
        let token = Secret::new("github_pat_new".to_owned()).unwrap();
        let output = Output::new(When::Never, Volume::Quiet);

        fake.fault_next(Call::SaveCheckToken, Fault::Refuse);
        let (saved, failures) = save(&connection, &ready, &token).await;
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].repository, "acme/web");
        let of = |ready: &Ready| fake.check_token_of(&ready.repository);
        assert_eq!(
            ready.iter().map(of).collect::<Vec<_>>(),
            [None, Some("github_pat_new".to_owned())]
        );
        assert_eq!(
            ended(&output, 2, failures).unwrap_err().exit,
            Exit::SomeFailed
        );

        fake.fault_always(Call::SaveCheckToken, Fault::Refuse);
        let (_, failures) = save(&connection, &ready, &token).await;
        assert_eq!(
            ended(&output, 2, failures).unwrap_err().exit,
            Exit::CommandFailed
        );
        fake.recover(Call::SaveCheckToken);
        let (saved, failures) = save(&connection, &ready, &token).await;
        assert_eq!(saved.len(), 2);
        assert!(ended(&output, 2, failures).is_ok());
    }

    #[tokio::test]
    async fn gh_51_the_page_is_filled_in() {
        let long = format!("acme/{}", "a".repeat(100));
        let (_dir, _, _, mut ready) = pretend(&["acme/app", &long]).await;
        let start = "https://github.com/settings/personal-access-tokens/new?name=runner-check-";
        let rest = "&target_name=acme&expires_in=366&";
        assert_eq!(
            page(&ready, false),
            format!("{start}acme{rest}administration=read")
        );
        let only = ready.split_off(1);
        let cut = "a".repeat(LONGEST_NAME - "runner-check-".len());
        let runners = "organization_self_hosted_runners=read";
        assert_eq!(page(&only, true), format!("{start}{cut}{rest}{runners}"));
    }
}
