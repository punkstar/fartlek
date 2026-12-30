//! `fartlek add <target>`

use std::path::Path;

use clap::Args;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{
    CreateRunnerRequest, Run, RunnerIdentity, RunnerSettings, Secret, Target as ApiTarget,
};
use fartlek_core::finding::accounts::warn_of_sharing;
use fartlek_core::runner::{self, GroupName, RunnerName, Settings, default_name};
use fartlek_core::{Organisation, Repository, Target, looks_like_token};

use crate::accounts;
use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::github::{self, Connection};
use crate::operation::{self, WaitArgs};
use crate::output::{Output, ResultArgs};
use crate::runners;
use crate::storage;

#[derive(Args)]
pub struct AddArgs {
    /// Whose jobs it runs: a repository, written `owner/name`, or an organisation, written as its
    /// name.
    target: String,

    /// Take the target for an organisation, and refuse it if its name cannot be one's.
    #[arg(long, conflicts_with = "repo")]
    org: bool,

    /// Take the target for a repository, and refuse it if its name cannot be one's.
    #[arg(long)]
    repo: bool,

    /// The organisation's runner group that it is in. Without this it is in the default one. It
    /// cannot be changed later.
    #[arg(long)]
    group: Option<String>,

    /// What to call it, here and on GitHub. Without this it is called after the repository or the
    /// organisation, with a number if that name is taken.
    #[arg(long)]
    name: Option<String>,

    /// The account that its jobs run as. It can be left out if there is only one.
    #[arg(long)]
    account: Option<String>,

    /// More labels, on top of the ones that GitHub's runner adds by itself.
    #[arg(long, value_delimiter = ',', value_name = "LABEL,…")]
    labels: Vec<String>,

    /// An environment variable for its jobs. Can be given more than once.
    #[arg(long, value_name = "NAME=VALUE")]
    env: Vec<String>,

    /// Take the name over if GitHub already has a runner that is called this. It asks first.
    #[arg(long)]
    replace: bool,

    /// Do not start it.
    #[arg(long)]
    stopped: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &AddArgs) -> Result<(), Failure> {
    if looks_like_token(&args.target) {
        // It is not repeated (GH-7).
        return Err(Failure {
            exit: Exit::WrongCommandLine,
            what: "add a runner".to_owned(),
            why: "what was given looks like a token, and not like a target".to_owned(),
            next: "Name a repository, as `owner/name`, or an organisation. A token goes to `fartlek auth login \
                   --with-token`, and never on a command line."
                .to_owned(),
        });
    }
    let what = format!("add a runner for {}", args.target);
    // Everything that can be wrong with the command line comes first. GitHub is asked for a token
    // only when it will be used (GH-23).
    let target = match (args.org, args.repo) {
        (true, _) => Organisation::parse(&args.target).map(Target::from),
        (_, true) => Repository::parse(&args.target).map(Target::from),
        _ => Target::parse(&args.target),
    };
    let target = target.map_err(|invalid| Failure::invalid(&what, invalid))?;
    let group = args.group.as_deref().map(GroupName::parse).transpose();
    let group = group.and_then(|group| {
        group
            .as_ref()
            .map_or(Ok(()), |group| group.check(&target))?;
        Ok(group)
    });
    let group = group.map_err(|invalid| Failure::invalid(&what, invalid))?;
    let settings = settings(&what, args)?;
    let name = args.name.as_deref().map(RunnerName::parse).transpose();
    let name = name.map_err(|invalid| Failure::invalid(&what, invalid))?;

    let client = daemon::connect(output, socket).await?;
    let account = account(output, &client, &what, args.account.as_deref()).await?;
    let runners = runners::list(&client).await?;
    let mut taken: Vec<_> = runners.iter().map(|runner| runner.name.clone()).collect();
    if let Some(name) = name
        .as_ref()
        .filter(|name| taken.iter().any(|t| t == name.as_str()))
    {
        return Err(Failure::invalid(&what, name.taken()));
    }

    storage::require(&client, &what).await?;

    let connection = github::connect(output, Some(&client), &what).await?;
    let failed = |error| connection.failure(&what, &error);
    let checked = connection.github.check(&target).await;
    // From here on it is the one that GitHub named, which may be another.
    let target = checked.map_err(failed)?;
    let name = match name {
        Some(name) => name,
        None => {
            if !args.replace {
                taken.extend(names_on_github(&connection, &what, &target).await?);
            }
            default_name(&target, taken.iter().map(String::as_str))
        }
    };
    let sharing = runners.iter().filter(|runner| runner.account == account);
    let sharing: Vec<_> = sharing
        .map(|runner| (&*runner.name, &*runner.target))
        .collect();
    if let Some(warning) = warn_of_sharing(&account, &target.to_string(), &sharing) {
        output.warn(&warning);
    }
    let request = CreateRunnerRequest {
        identity: Some(RunnerIdentity {
            name: name.to_string(),
            target: Some(ApiTarget {
                host: target.host().name().to_owned(),
                kind: Some(match &target {
                    Target::Repository(repository) => Kind::Repository(repository.to_string()),
                    Target::Organisation(organisation) => {
                        Kind::Organisation(organisation.to_string())
                    }
                }),
            }),
            account,
            group: group.as_ref().map(ToString::to_string).unwrap_or_default(),
            ..Default::default()
        }),
        settings: Some(settings),
        replace: args.replace,
        registration_token: None,
        dry_run: true,
    };
    // Somebody loses the runner whose name is taken over, so that is asked about (CLI-20).
    if args.replace || args.dry_run.dry_run {
        // Nobody is asked about something that cannot be done.
        let mut service = RunnersServiceClient::new(client.channel.clone());
        accounts::answer(&what, service.create_runner(request.clone())).await?;
        let on_github = names_on_github(&connection, &what, &target).await?;
        let mut on_github = on_github.iter();
        let taken = on_github.any(|taken| taken.eq_ignore_ascii_case(name.as_str()));
        if taken && !args.replace {
            return Err(Failure {
                exit: Exit::CommandFailed,
                what,
                why: format!("GitHub already has a runner called `{name}` for {target}"),
                next: "Choose another name, or take this one over with `--replace`.".to_owned(),
            });
        }
        let changes = [change(
            name.as_str(),
            &target,
            group.as_ref(),
            taken,
            !args.stopped,
        )];
        if args.dry_run.dry_run {
            return show_changes(output, &args.result, &changes);
        }
        if taken {
            confirm_changes(output, &args.ask, &what, &changes)?;
        }
    }
    let token = connection.github.registration_token(&target).await;
    let token = token.map_err(failed)?;
    let request = CreateRunnerRequest {
        registration_token: Some(Secret {
            value: token.expose().to_owned(),
        }),
        dry_run: false,
        ..request
    };
    let mut service = RunnersServiceClient::new(client.channel.clone());
    let start = async {
        let answer = service.create_runner(request).await?;
        Ok(answer.into_inner().operation_id)
    };
    operation::run(output, &client, &args.wait, &args.result, &what, start).await?;
    runners::warn_of_blocked(output, &client, &[name.to_string()]).await
}

/// What there is to agree to.
fn change(
    name: &str,
    target: &Target,
    group: Option<&GroupName>,
    taken: bool,
    start: bool,
) -> Change {
    let with = match (target, group) {
        (_, Some(group)) => format!("{target}, in its runner group `{group}`"),
        (Target::Organisation(_), None) => format!("{target}, in its default runner group"),
        (Target::Repository(_), None) => target.to_string(),
    };
    let mut steps = vec!["install GitHub's runner on this machine".to_owned()];
    steps.push(match taken {
        true => format!(
            "register it with {with}, in place of the runner that GitHub has by this name, \
             which stops working"
        ),
        false => format!("register it with {with}"),
    });
    if start {
        steps.push("start it".to_owned());
    }
    Change {
        what: format!("add the runner `{name}`"),
        steps,
    }
}

/// Checks the labels and variables as the daemon will.
fn settings(what: &str, args: &AddArgs) -> Result<RunnerSettings, Failure> {
    let mut env = vec![];
    for variable in &args.env {
        // What was given is not repeated, because it may be meant for nobody's eyes.
        env.push(variable.split_once('=').ok_or_else(|| Failure {
            exit: Exit::WrongCommandLine,
            what: what.to_owned(),
            why: "an `--env` does not say what the variable's value is".to_owned(),
            next: "Write it as `--env NAME=VALUE`.".to_owned(),
        })?);
    }
    let labels = args.labels.iter().map(String::as_str);
    let (wanted, run) = match args.stopped {
        true => (runner::Run::Stopped, Run::Stopped),
        false => (runner::Run::Running, Run::Running),
    };
    let settings = Settings::new(labels, env, wanted);
    let settings = settings.map_err(|invalid| Failure::invalid(what, invalid))?;
    let env = settings.env.into_iter();
    Ok(RunnerSettings {
        labels: settings.labels.iter().map(ToString::to_string).collect(),
        env: env.map(|(name, value)| (name.to_string(), value)).collect(),
        run: run.into(),
    })
}

/// The account that was named, or the only one there is. With more than one, nobody is guessed
/// (ACC-4).
async fn account(
    output: &Output,
    client: &Client,
    what: &str,
    named: Option<&str>,
) -> Result<String, Failure> {
    let accounts = accounts::list(client).await?;
    let mut names = accounts.iter().map(|account| account.name.as_str());
    if let Some(named) = named {
        return match names.clone().any(|name| name == named) {
            true => Ok(named.to_owned()),
            false => Err(Failure::no_such(
                "account",
                named,
                names,
                "fartlek account ls",
            )),
        };
    }
    match (names.next(), names.next()) {
        (Some(only), None) => {
            output.detail(&format!(
                "Using the account `{only}`, because there is no other."
            ));
            Ok(only.to_owned())
        }
        (None, _) => Err(Failure {
            exit: Exit::NoSuchThing,
            what: what.to_owned(),
            why: "this machine has no account for its jobs to run as".to_owned(),
            next: "Create one with `fartlek account create <name>`, then run the command again."
                .to_owned(),
        }),
        (Some(_), Some(_)) => Err(Failure {
            exit: Exit::WrongCommandLine,
            what: what.to_owned(),
            why: "this machine has more than one account".to_owned(),
            next: "Say which one its jobs run as with `--account <name>`. `fartlek account ls` \
                   shows them."
                .to_owned(),
        }),
    }
}

/// The names that runners of this target have on other machines, or had here.
async fn names_on_github(
    connection: &Connection,
    what: &str,
    target: &Target,
) -> Result<Vec<String>, Failure> {
    let runners = connection.github.runners(target).await;
    let runners = runners.map_err(|error| connection.failure(what, &error))?;
    Ok(runners.into_iter().map(|runner| runner.name).collect())
}
