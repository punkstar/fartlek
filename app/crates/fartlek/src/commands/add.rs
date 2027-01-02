//! `fartlek add <target>`

use std::path::Path;

use clap::Args;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{
    Arch, CreateRunnerRequest, Run, RunnerIdentity, RunnerSettings, Secret, Target as ApiTarget,
};
use fartlek_core::account::AccountName;
use fartlek_core::finding::accounts::warn_of_sharing;
use fartlek_core::runner::{
    self, GroupName, PoolName, RunnerName, Settings, check_desktop, check_free, default_name,
    default_pool_name, expand, warn_of_one_desktop,
};
use fartlek_core::{Organisation, Repository, Target, looks_like_token};
use fartlek_tui::NewRunner;
use tonic::Status;

use super::linux;
use crate::accounts;
use crate::ask::{self, AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::findings;
use crate::github::{self, Connection};
use crate::machines::{self, MachineArgs};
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

    /// How many runners to add, which are alike in everything but their names. With `--name app` and a
    /// count of 3 they are `app-1`, `app-2` and `app-3`, and `app` stands for all of them.
    #[arg(long, value_name = "NUMBER", default_value_t = 1,
          value_parser = clap::value_parser!(u16).range(1..))]
    count: u16,

    /// The account that its jobs run as. It can be left out if there is only one.
    #[arg(long)]
    account: Option<String>,

    /// More labels, on top of the ones that GitHub's runner adds by itself.
    #[arg(long, value_delimiter = ',', value_name = "LABEL,…")]
    labels: Vec<String>,

    /// An environment variable for its jobs. Can be given more than once.
    #[arg(long, value_name = "NAME=VALUE")]
    env: Vec<String>,

    /// Give it the desktop of its account's user, for UI tests of Mac apps. It then runs only while that
    /// user is signed in. It cannot be changed later.
    #[arg(long)]
    gui: bool,

    /// Run each of its jobs in a new Linux virtual machine, which is deleted after the job. It cannot be
    /// changed later. For a Mac, with a GitHub App that `fartlek linux connect` connected.
    #[arg(long, conflicts_with_all = ["account", "gui", "replace"])]
    linux: bool,

    /// What the jobs of a Linux runner are built for. `x64` is for Intel: macOS translates its programs, so
    /// jobs take longer, most of all those that start many programs. It cannot be changed later. Without
    /// this it is `arm64`.
    #[arg(long, value_name = "ARCH", value_parser = ["arm64", "x64"], help_heading = "For Linux runners")]
    arch: Option<String>,

    #[command(flatten)]
    machine: MachineArgs,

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
    let what = match args.count {
        1 => format!("add a runner for {}", args.target),
        count => format!("add {count} runners for {}", args.target),
    };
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
    let expanded = |name: &RunnerName| {
        expand(name, args.count).map_err(|invalid| Failure::invalid(&what, invalid))
    };
    let named = name.as_ref().map(expanded).transpose()?;

    if !args.linux && (args.arch.is_some() || !args.machine.is_empty()) {
        return Err(Failure {
            exit: Exit::WrongCommandLine,
            what,
            why: "`--arch`, `--cpus`, `--memory`, `--disk` and `--time-limit` are for a Linux runner's machines"
                .to_owned(),
            next: "Add `--linux`, or leave them out.".to_owned(),
        });
    }

    let client = daemon::connect(output, socket).await?;
    if args.linux {
        // Only for the daemon of this machine, and only if somebody can answer (LNX-7).
        let can_ask = ask::is_terminal() && !args.ask.is_yes() && !args.dry_run.dry_run;
        if can_ask && socket.is_none() && !client.info.simulated {
            linux::offer(output, &target).await?;
        }
        return add_linux(output, &client, &what, args, target, group, settings, named).await;
    }
    let account = account(output, &client, &what, args).await?;
    let runners = runners::list(&client).await?;
    let mut taken: Vec<_> = runners.iter().map(|runner| runner.name.clone()).collect();
    // The daemon looks at this again. It comes first, so that GitHub is not asked for nothing.
    if let Some((names, pool)) = &named {
        let others = runners.iter();
        let others = others.map(|r| (&*r.name, r.pool.as_deref().unwrap_or_default()));
        let free = check_free(names, pool.as_ref(), &others.collect::<Vec<_>>());
        free.map_err(|invalid| Failure::invalid(&what, invalid))?;
    }

    storage::require(&client, &what).await?;

    let connection = github::connect(output, Some(&client), &what).await?;
    let failed = |error| connection.failure(&what, &error);
    let checked = connection.github.check(&target).await;
    // From here on it is the one that GitHub named, which may be another.
    let target = checked.map_err(failed)?;
    let (names, pool) = match named {
        Some(named) => named,
        None => {
            if !args.replace {
                taken.extend(names_on_github(&connection, &what, &target).await?);
            }
            // A pool's name stands for its runners, so no runner can have it.
            taken.extend(runners.iter().filter_map(|runner| runner.pool.clone()));
            let taken = taken.iter().map(String::as_str);
            expanded(&match args.count {
                1 => default_name(&target, taken),
                count => default_pool_name(&target, count, taken),
            })?
        }
    };
    let sharing = runners.iter().filter(|runner| runner.account == account);
    let sharing: Vec<_> = sharing
        .map(|runner| (&*runner.name, &*runner.target))
        .collect();
    if let Some(warning) = warn_of_sharing(&account, &target.to_string(), &sharing, args.gui) {
        output.warn(&warning);
    }
    if args.gui {
        let with_desktop = runners.iter().filter(|r| r.gui && r.account == account);
        let with_desktop = with_desktop.map(|runner| &*runner.name);
        let all: Vec<_> = with_desktop
            .chain(names.iter().map(RunnerName::as_str))
            .collect();
        if let Some(warning) = warn_of_one_desktop(&account, &all) {
            output.warn(&warning);
        }
    }
    let adding = Adding {
        client: &client,
        connection: Some(&connection),
        target: &target,
        identity: RunnerIdentity {
            name: String::new(),
            target: Some(api_target(&target)),
            account,
            group: group.as_ref().map(ToString::to_string).unwrap_or_default(),
            pool: pool.map(|pool| pool.to_string()).unwrap_or_default(),
            gui: args.gui,
            linux: false,
            arch: Arch::Unspecified.into(),
        },
        settings,
        replace: args.replace,
    };
    // Somebody loses the runner whose name is taken over, so that is asked about (CLI-20).
    if args.replace || args.dry_run.dry_run {
        // Nobody is asked about something that cannot be done.
        for name in &names {
            let mut service = RunnersServiceClient::new(client.channel.clone());
            let request = CreateRunnerRequest {
                dry_run: true,
                ..adding.request(name)
            };
            accounts::answer(&what, service.create_runner(request)).await?;
        }
        let on_github = names_on_github(&connection, &what, &target).await?;
        let is_taken = |name: &RunnerName| {
            let mut on_github = on_github.iter();
            on_github.any(|taken| taken.eq_ignore_ascii_case(name.as_str()))
        };
        let taken = names.iter().find(|name| is_taken(name));
        if let (Some(name), false) = (taken, args.replace) {
            return Err(Failure {
                exit: Exit::CommandFailed,
                what,
                why: format!("GitHub already has a runner called `{name}` for {target}"),
                next: "Choose another name, or take this one over with `--replace`.".to_owned(),
            });
        }
        let changes = names.iter().map(|name| {
            let (group, taken) = (group.as_ref(), is_taken(name));
            change(name.as_str(), &target, group, taken, args)
        });
        let changes: Vec<_> = changes.collect();
        if args.dry_run.dry_run {
            return show_changes(output, &args.result, &changes);
        }
        if taken.is_some() {
            confirm_changes(output, &args.ask, &what, &changes)?;
        }
    }
    let (wait, result) = (&args.wait, &args.result);
    let added = match &names[..] {
        [name] => {
            let request = adding.request_with_token(name, &what).await?;
            let start = adding.start(request);
            operation::run(output, &client, wait, result, &what, start).await
        }
        names => {
            let starts = names.iter().map(async |name| {
                let what = format!("add the runner `{name}`");
                let request = adding.request_with_token(name, &what).await?;
                operation::started(what, adding.start(request)).await
            });
            operation::run_each_with_token(output, &client, wait, result, "add", starts).await
        }
    };
    let several = names.len() > 1;
    if !several && added.is_err() {
        return added;
    }
    let names: Vec<_> = names.iter().map(ToString::to_string).collect();
    let warned = runners::warn_of_blocked(output, &client, &names).await;
    let warned = match args.gui {
        true => warned.and(findings::warn_of_ui_tests(output, &client).await),
        false => warned,
    };
    added.and(warned)
}

/// Adds Linux runners. Nobody has to be signed in to GitHub for that: the key keeper registers each
/// machine, and refuses a target that it may not have (LNX-6, LNX-32).
#[allow(clippy::too_many_arguments)]
async fn add_linux(
    output: &Output,
    client: &Client,
    what: &str,
    args: &AddArgs,
    target: Target,
    group: Option<GroupName>,
    settings: RunnerSettings,
    named: Option<(Vec<RunnerName>, Option<PoolName>)>,
) -> Result<(), Failure> {
    let arch = args.arch.as_deref().map(runner::Arch::parse).transpose();
    let arch = arch.map_err(|invalid| Failure::invalid(what, invalid))?;
    let arch = arch.unwrap_or_default();
    if let Some(warning) = arch.warning() {
        output.warn(warning);
    }
    let runners = runners::list(client).await?;
    let (names, pool) = match named {
        Some(named) => named,
        None => {
            // A pool's name stands for its runners, so no runner can have it.
            let taken = runners
                .iter()
                .flat_map(|runner| [Some(&runner.name), runner.pool.as_ref()]);
            let taken = taken.flatten().map(String::as_str);
            let name = match args.count {
                1 => default_name(&target, taken),
                count => default_pool_name(&target, count, taken),
            };
            expand(&name, args.count).map_err(|invalid| Failure::invalid(what, invalid))?
        }
    };
    let adding = Adding {
        client,
        connection: None,
        target: &target,
        identity: RunnerIdentity {
            target: Some(api_target(&target)),
            group: group.as_ref().map(ToString::to_string).unwrap_or_default(),
            pool: pool.map(|pool| pool.to_string()).unwrap_or_default(),
            linux: true,
            arch: api_arch(Some(arch)).into(),
            ..Default::default()
        },
        settings,
        replace: false,
    };
    if args.dry_run.dry_run {
        for name in &names {
            let mut service = RunnersServiceClient::new(client.channel.clone());
            let request = CreateRunnerRequest {
                dry_run: true,
                ..adding.request(name)
            };
            accounts::answer(what, service.create_runner(request)).await?;
        }
        let machine = args.machine.wanted(runner::Machine::default());
        let machine = machine.map_err(|invalid| Failure::invalid(what, invalid))?;
        let change = |name: &RunnerName| {
            let mut steps = vec![
                format!("make a hidden user for the Linux machines of `{name}` alone"),
                format!("let them register with {}", place(&target, group.as_ref())),
                format!(
                    "give each job a new machine for {} with {}",
                    arch.name(),
                    machines::in_words(machine, client)
                ),
            ];
            if !args.stopped {
                steps.push("start it".to_owned());
            }
            Change {
                what: format!("add the Linux runner `{name}`"),
                steps,
            }
        };
        let changes: Vec<_> = names.iter().map(change).collect();
        return show_changes(output, &args.result, &changes);
    }
    let (wait, result) = (&args.wait, &args.result);
    let added = match &names[..] {
        [name] => {
            let start = adding.start(adding.request(name));
            operation::run(output, client, wait, result, what, start).await
        }
        names => {
            let starts = names.iter().map(async |name| {
                let what = format!("add the runner `{name}`");
                operation::started(what, adding.start(adding.request(name))).await
            });
            operation::run_each(output, client, wait, result, "add", starts).await
        }
    };
    if names.len() == 1 && added.is_err() {
        return added;
    }
    let names: Vec<_> = names.iter().map(ToString::to_string).collect();
    let warned = runners::warn_of_blocked(output, client, &names).await;
    added.and(warned)
}

/// Begins to add one runner, with a token that is asked for right before (GH-23, CFG-35). Returns the
/// operation's number. A Linux runner needs no connection.
pub async fn begin(
    client: &Client,
    connection: Option<&Connection>,
    identity: &runner::Identity,
    settings: Settings,
) -> Result<u64, Failure> {
    let what = format!("add the runner `{}`", identity.name());
    let text = |text: Option<String>| text.unwrap_or_default();
    let adding = Adding {
        client,
        connection,
        target: identity.target(),
        identity: RunnerIdentity {
            name: String::new(),
            target: Some(api_target(identity.target())),
            account: identity.account().to_string(),
            group: text(identity.group().map(ToString::to_string)),
            pool: text(identity.pool().map(ToString::to_string)),
            gui: identity.gui(),
            linux: identity.linux(),
            arch: api_arch(identity.arch()).into(),
        },
        settings: api_settings(settings),
        replace: false,
    };
    let request = adding.request_with_token(identity.name(), &what).await?;
    operation::started(what, adding.start(request)).await
}

fn api_target(target: &Target) -> ApiTarget {
    ApiTarget {
        host: target.host().name().to_owned(),
        kind: Some(match target {
            Target::Repository(repository) => Kind::Repository(repository.to_string()),
            Target::Organisation(organisation) => Kind::Organisation(organisation.to_string()),
        }),
    }
}

fn api_arch(arch: Option<runner::Arch>) -> Arch {
    match arch {
        None => Arch::Unspecified,
        Some(runner::Arch::Arm64) => Arch::Arm64,
        Some(runner::Arch::X64) => Arch::X64,
    }
}

fn api_settings(settings: Settings) -> RunnerSettings {
    let env = settings.env.into_iter();
    let run = match settings.run {
        runner::Run::Running => Run::Running,
        runner::Run::Stopped => Run::Stopped,
    };
    RunnerSettings {
        labels: settings.labels.iter().map(ToString::to_string).collect(),
        env: env.map(|(name, value)| (name.to_string(), value)).collect(),
        run: run.into(),
        machine: machines::for_daemon(settings.machine),
    }
}

/// What the runners that are being added have in common.
struct Adding<'a> {
    client: &'a Client,
    /// `None` for Linux runners, which need no token.
    connection: Option<&'a Connection>,
    target: &'a Target,
    /// All of it but the name.
    identity: RunnerIdentity,
    settings: RunnerSettings,
    replace: bool,
}

impl Adding<'_> {
    fn request(&self, name: &RunnerName) -> CreateRunnerRequest {
        CreateRunnerRequest {
            identity: Some(RunnerIdentity {
                name: name.to_string(),
                ..self.identity.clone()
            }),
            settings: Some(self.settings.clone()),
            replace: self.replace,
            registration_token: None,
            dry_run: false,
        }
    }

    /// Asks GitHub for a token, which is for this runner alone and used right after (GH-23). A Linux
    /// runner needs none.
    async fn request_with_token(
        &self,
        name: &RunnerName,
        what: &str,
    ) -> Result<CreateRunnerRequest, Failure> {
        let Some(connection) = self.connection else {
            return Ok(self.request(name));
        };
        let token = connection.github.registration_token(self.target).await;
        let token = token.map_err(|error| connection.failure(what, &error))?;
        Ok(CreateRunnerRequest {
            registration_token: Some(Secret {
                value: token.expose().to_owned(),
            }),
            ..self.request(name)
        })
    }

    async fn start(&self, request: CreateRunnerRequest) -> Result<u64, Status> {
        let mut service = RunnersServiceClient::new(self.client.channel.clone());
        let answer = service.create_runner(request).await?;
        Ok(answer.into_inner().operation_id)
    }
}

/// Where runners are registered, in words.
fn place(target: &Target, group: Option<&GroupName>) -> String {
    match (target, group) {
        (_, Some(group)) => format!("{target}, in its runner group `{group}`"),
        (Target::Organisation(_), None) => format!("{target}, in its default runner group"),
        (Target::Repository(_), None) => target.to_string(),
    }
}

/// What there is to agree to.
fn change(
    name: &str,
    target: &Target,
    group: Option<&GroupName>,
    taken: bool,
    args: &AddArgs,
) -> Change {
    let with = place(target, group);
    let mut steps = vec!["install GitHub's runner on this machine".to_owned()];
    steps.push(match taken {
        true => format!(
            "register it with {with}, in place of the runner that GitHub has by this name, \
             which stops working"
        ),
        false => format!("register it with {with}"),
    });
    if args.gui {
        steps.push("give it the desktop of its account's user".to_owned());
    }
    if !args.stopped {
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
    let run = match args.stopped {
        true => runner::Run::Stopped,
        false => runner::Run::Running,
    };
    let settings = Settings::new(labels, env, run);
    let mut settings = settings.map_err(|invalid| Failure::invalid(what, invalid))?;
    let machine = args.machine.wanted(runner::Machine::default());
    settings.machine = machine.map_err(|invalid| Failure::invalid(what, invalid))?;
    Ok(api_settings(settings))
}

/// Begins to add one runner that the terminal interface was asked for, and returns the operation's number.
/// The person has chosen its target from the ones that they can manage.
pub async fn start_one(
    output: &Output,
    client: &Client,
    name: &str,
    new: &NewRunner,
) -> Result<u64, Failure> {
    let what = format!("add the runner `{name}`");
    let invalid = |invalid| Failure::invalid(&what, invalid);
    let target = Target::parse(&new.target).map_err(invalid)?;
    let name = RunnerName::parse(name).map_err(invalid)?;
    let labels = new.labels.iter().map(String::as_str);
    let mut settings = Settings::new(labels, [], runner::Run::Running).map_err(invalid)?;
    settings.machine = new.linux.unwrap_or_default();
    // The key keeper registers the machines of a Linux runner.
    let connection = match new.linux {
        Some(_) => None,
        None => Some(github::connect(output, Some(client), &what).await?),
    };
    let adding = Adding {
        client,
        connection: connection.as_ref(),
        target: &target,
        identity: RunnerIdentity {
            target: Some(api_target(&target)),
            account: new.account.clone(),
            linux: new.linux.is_some(),
            arch: api_arch(new.linux.map(|_| new.arch)).into(),
            pool: new.pool.clone().unwrap_or_default(),
            gui: new.gui,
            ..Default::default()
        },
        settings: api_settings(settings),
        replace: false,
    };
    let request = match new.linux {
        Some(_) => adding.request(&name),
        None => adding.request_with_token(&name, &what).await?,
    };
    operation::started(what, adding.start(request)).await
}

/// Asks the daemon whether it can have Linux runners for this target (LNX-7). Nothing is added.
pub async fn check_linux(client: &Client, target: &Target) -> Result<(), Failure> {
    let what = format!("add a Linux runner for {target}");
    let runners = runners::list(client).await?;
    let taken = runners
        .iter()
        .flat_map(|runner| [Some(&runner.name), runner.pool.as_ref()]);
    let name = default_name(target, taken.flatten().map(String::as_str));
    let settings = Settings::new([], [], runner::Run::Running);
    let adding = Adding {
        client,
        connection: None,
        target,
        identity: RunnerIdentity {
            target: Some(api_target(target)),
            linux: true,
            ..Default::default()
        },
        settings: api_settings(settings.map_err(|invalid| Failure::invalid(&what, invalid))?),
        replace: false,
    };
    let request = CreateRunnerRequest {
        dry_run: true,
        ..adding.request(&name)
    };
    let mut service = RunnersServiceClient::new(client.channel.clone());
    accounts::answer(&what, service.create_runner(request)).await?;
    Ok(())
}

/// The account that was named, or the only one there is. With more than one, nobody is guessed
/// (ACC-4).
async fn account(
    output: &Output,
    client: &Client,
    what: &str,
    args: &AddArgs,
) -> Result<String, Failure> {
    let accounts = accounts::to_choose_from(client).await?;
    let name = choose(output, what, &accounts, args.account.as_deref())?;
    let chosen = accounts.iter().find(|account| account.name == name);
    if let (true, Some(chosen)) = (args.gui, chosen) {
        let parsed = AccountName::parse(&name);
        let checked = parsed.and_then(|name| check_desktop(&name, chosen.kind == "managed"));
        checked.map_err(|invalid| Failure::invalid(what, invalid))?;
    }
    Ok(name)
}

fn choose(
    output: &Output,
    what: &str,
    accounts: &[accounts::Entry],
    named: Option<&str>,
) -> Result<String, Failure> {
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
pub async fn names_on_github(
    connection: &Connection,
    what: &str,
    target: &Target,
) -> Result<Vec<String>, Failure> {
    let runners = connection.github.runners(target).await;
    let runners = runners.map_err(|error| connection.failure(what, &error))?;
    Ok(runners.into_iter().map(|runner| runner.name).collect())
}
