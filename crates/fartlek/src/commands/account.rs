//! `fartlek account ls`, `create`, `adopt`, `path` and `rm`

use std::path::Path;
use std::time::Duration;

use clap::{Args, Subcommand};
use fartlek_api::accounts::v1::{
    AdoptAccountRequest, CheckAccountDeletionRequest, CheckAccountPathRequest,
    CreateAccountRequest, DeleteAccountRequest, RemoveAccountRequest, SetAccountPathRequest,
};
use fartlek_core::account::{AccountName, SearchPath};
use fartlek_core::config::{self, User};
use fartlek_core::finding::accounts::warn_of_home;
use fartlek_core::short_size;
use serde::Serialize;

use super::rm::{leave, left_data};
use crate::accounts::{self, Entry, answer, answer_within};
use crate::ask::{AskArgs, Change, DryRunArgs, confirm, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::Failure;
use crate::operation::{self, WaitArgs};
use crate::output::{Output, Report, ResultArgs};
use crate::runners;
use crate::table::{Cell, Column, Table, printable};
use crate::watch::{WatchArgs, watch};

const NO_ACCOUNTS: &str = "This machine has no accounts yet. Create one with \
                           `fartlek account create <name>`, or make a user that exists one with \
                           `fartlek account adopt <name> --user <user>`.";

/// How long the daemon gets to count what is in a home. It gives up by itself before that.
const COUNTING: Duration = Duration::from_secs(90);

#[derive(Subcommand)]
pub enum AccountCommand {
    /// List the accounts that runners can run as.
    Ls(LsArgs),
    /// Create an account, with a user of its own that nobody can sign in as.
    Create(CreateArgs),
    /// Make a user that already exists an account. The user itself is not changed.
    Adopt(AdoptArgs),
    /// Show or set the `PATH` that an account's runners start with.
    Path(PathArgs),
    /// Remove an account that no runner uses. If Fartlek created its user, that is deleted together
    /// with its home. Any other user is not changed.
    Rm(RmArgs),
}

#[derive(Args)]
pub struct LsArgs {
    #[command(flatten)]
    watch: WatchArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args, Default)]
pub struct CreateArgs {
    /// What to call the account.
    name: String,

    /// The `PATH` that its runners start with: whole paths with `:` between them.
    #[arg(long)]
    path: Option<String>,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args, Default)]
pub struct AdoptArgs {
    /// What to call the account.
    name: String,

    /// The user that its runners' jobs run as.
    #[arg(long)]
    user: String,

    /// Take the user even if it is an administrator. This does not help on a Mac, where every
    /// administrator can control the daemon.
    #[arg(long)]
    allow_admin: bool,

    /// The `PATH` that its runners start with: whole paths with `:` between them.
    #[arg(long)]
    path: Option<String>,

    /// Only check whether it would work.
    #[arg(long)]
    dry_run: bool,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args, Default)]
pub struct PathArgs {
    /// The account.
    name: String,

    /// The new `PATH`: whole paths with `:` between them. Without this, shows the one it has.
    #[arg(conflicts_with = "default")]
    path: Option<String>,

    /// Go back to the default one.
    #[arg(long)]
    default: bool,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args, Default)]
pub struct RmArgs {
    /// The account to remove.
    name: String,

    /// Leave its home where it is. This is for a volume that is lost for good, and works only while the
    /// storage root is not there, and for an account whose user Fartlek created.
    #[arg(long)]
    leave_data: bool,

    /// Only show what it would do.
    #[arg(long)]
    dry_run: bool,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    command: &AccountCommand,
) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    match command {
        AccountCommand::Ls(args) => ls(output, &client, args).await,
        AccountCommand::Create(args) => create(output, &client, args).await,
        AccountCommand::Adopt(args) => adopt(output, &client, args).await,
        AccountCommand::Path(args) => path(output, &client, args).await,
        AccountCommand::Rm(args) => rm(output, &client, args).await,
    }
}

/// Creates or adopts an account that a file describes, as the commands do that a person would type.
pub async fn make(
    output: &Output,
    client: &Client,
    wanted: &config::Account,
) -> Result<(), Failure> {
    let name = wanted.name.to_string();
    let path = wanted.path.as_ref().map(ToString::to_string);
    let User::Existing(user) = &wanted.user else {
        let args = CreateArgs {
            name,
            path,
            ..Default::default()
        };
        return create(output, client, &args).await;
    };
    let args = AdoptArgs {
        name,
        user: user.to_string(),
        path,
        ..Default::default()
    };
    let adopted = adopt(output, client, &args).await;
    adopted.map_err(|mut failure| {
        // The file cannot say it. Whoever wants that has to do it, and see the warning.
        failure.next = failure.next.replace(
            "add `--allow-admin`",
            &format!(
                "run `fartlek account adopt {} --user {user} --allow-admin`",
                wanted.name
            ),
        );
        failure
    })
}

/// Sets the `PATH` of an account, or goes back to the default one.
pub async fn set_path(
    output: &Output,
    client: &Client,
    name: &AccountName,
    to: Option<&SearchPath>,
) -> Result<(), Failure> {
    let args = PathArgs {
        name: name.to_string(),
        path: to.map(ToString::to_string),
        default: to.is_none(),
        ..Default::default()
    };
    path(output, client, &args).await
}

/// Removes an account, for a command that has asked already.
pub async fn remove(output: &Output, client: &Client, name: &AccountName) -> Result<(), Failure> {
    let args = RmArgs {
        name: name.to_string(),
        ask: AskArgs::yes(),
        ..Default::default()
    };
    rm(output, client, &args).await
}

#[derive(Serialize)]
struct Listing {
    accounts: Vec<Entry>,
}

impl Report<4> for Listing {
    fn table(&self) -> Table<4> {
        let row = |account: &Entry| {
            let (status, style) = account.status();
            [
                Cell::new(&account.name),
                Cell::new(&account.user),
                Cell::new(account.kind),
                Cell::new(status).style(style),
            ]
        };
        Table {
            columns: [
                Column::new("NAME", 4),
                Column::new("USER", 3),
                Column::new("KIND", 1),
                Column::new("STATUS", 2),
            ],
            rows: self.accounts.iter().map(row).collect(),
        }
    }
}

async fn ls(output: &Output, client: &Client, args: &LsArgs) -> Result<(), Failure> {
    let fetch = async || {
        let accounts = accounts::list(client).await?;
        Ok(Listing { accounts })
    };
    if args.watch.watch {
        let page = |listing: &Listing, stream| match &listing.accounts[..] {
            [] => format!("{NO_ACCOUNTS}\n"),
            _ => listing.table().render(stream),
        };
        return watch(output, client, "accounts", fetch, page).await;
    }
    let listing = fetch().await?;
    if listing.accounts.is_empty() {
        return output.outcome(&args.result, &listing, NO_ACCOUNTS);
    }
    output.result(&args.result, &listing)
}

async fn create(output: &Output, client: &Client, args: &CreateArgs) -> Result<(), Failure> {
    let what = format!("create the account `{}`", args.name);
    let path = new_path(&what, args.path.as_deref())?;
    let mut service = accounts::service(client);
    let request = |dry_run| CreateAccountRequest {
        name: args.name.clone(),
        dry_run,
        path: path.clone(),
    };
    if args.dry_run.dry_run {
        let would = answer(&what, service.create_account(request(true))).await?;
        let Entry { user, state, .. } = Entry::new(would.account.unwrap_or_default());
        let mut steps = vec![
            format!("create the user `{user}`, who is hidden, has no password and cannot sign in"),
            format!(
                "make its home {}, which nobody else can look into",
                would.home
            ),
        ];
        match state {
            "ready" => {
                steps = vec!["leave what there is of it, and make what is missing".to_owned()]
            }
            "deleting" => steps.insert(0, "delete the rest of the one that was here".to_owned()),
            _ => {}
        }
        if !path.is_empty() {
            steps.push(format!("have its runners start with the `PATH` {path}"));
        }
        return show_changes(output, &args.result, &[Change { what, steps }]);
    }
    let start = async {
        let started = service.create_account(request(false)).await?;
        Ok(started.into_inner().operation_id)
    };
    operation::run(output, client, &args.wait, &args.result, &what, start).await
}

/// What a command did to an account, or would do.
#[derive(Serialize)]
struct Changed {
    account: Entry,
    /// Whether nothing was changed, because that was asked for.
    dry_run: bool,
}

/// Checks a `PATH` that was given, as the daemon will. An empty one is none, and nobody can give that.
fn new_path(what: &str, path: Option<&str>) -> Result<String, Failure> {
    let path = path.map(SearchPath::parse).transpose();
    let path = path.map_err(|invalid| Failure::invalid(what, invalid))?;
    Ok(path.map(|path| path.to_string()).unwrap_or_default())
}

async fn adopt(output: &Output, client: &Client, args: &AdoptArgs) -> Result<(), Failure> {
    let what = format!("adopt the user `{}` as an account", args.user);
    let request = AdoptAccountRequest {
        name: args.name.clone(),
        user: args.user.clone(),
        allow_administrator: args.allow_admin,
        dry_run: args.dry_run,
        path: new_path(&what, args.path.as_deref())?,
    };
    let mut service = accounts::service(client);
    let adopted = answer(&what, service.adopt_account(request)).await?;
    let account = Entry::new(adopted.account.unwrap_or_default());
    match adopted.home_is_on_storage_volume {
        Some(true) => {}
        Some(false) => output.warn(&warn_of_home(&account.user, Path::new(&adopted.home))),
        None => {
            output.detail("Nobody knows whether its home is on the volume with the storage root.")
        }
    }
    if account.administrator == Some(true) {
        output.warn(&format!(
            "`{}` is an administrator, so jobs that run as this account can change anything on \
             this machine.",
            account.user
        ));
    }
    let Entry { name, user, .. } = &account;
    let done = if args.dry_run {
        format!("This would make the user `{user}` the account `{name}`. Nothing was changed.")
    } else {
        format!(
            "The user `{user}` is now the account `{name}`. Jobs of runners that use it run as \
             `{user}`."
        )
    };
    let changed = Changed {
        account,
        dry_run: args.dry_run,
    };
    output.outcome(&args.result, &changed, &done)
}

/// The account with this name.
fn named(mut accounts: Vec<Entry>, name: &str) -> Result<Entry, Failure> {
    let Some(index) = accounts.iter().position(|known| known.name == name) else {
        let known = accounts.iter().map(|known| known.name.as_str());
        let list = "fartlek account ls";
        return Err(Failure::no_such("account", name, known, list));
    };
    Ok(accounts.swap_remove(index))
}

/// The `PATH` that an account's runners start with.
#[derive(Serialize)]
struct StartsWith<'a> {
    account: &'a str,
    /// `null` if it is the default one, and the daemon did not say what that is.
    path: Option<&'a str>,
    /// Whether it is the default one, because the account has none of its own.
    default: bool,
}

async fn path(output: &Output, client: &Client, args: &PathArgs) -> Result<(), Failure> {
    let what = format!("set the `PATH` of the account `{}`", args.name);
    let new = new_path(&what, args.path.as_deref())?;
    let (all, default) = accounts::list_with_default_path(client).await?;
    let account = named(all, &args.name)?;
    let default = default.as_deref();
    if new.is_empty() && !args.default {
        let shown = StartsWith {
            account: &account.name,
            path: account.path.as_deref().or(default),
            default: account.path.is_none(),
        };
        if shown.default {
            output.detail("This is the default one, because the account has none of its own.");
        }
        let text = shown.path.unwrap_or("the default one");
        return output.answer(&args.result, &shown, &printable(text));
    }
    let shown = match &*new {
        "" => match default {
            Some(default) => format!("the default `PATH` {default}"),
            None => "the default `PATH`".to_owned(),
        },
        new => format!("the `PATH` {new}"),
    };
    if args.dry_run.dry_run {
        let request = CheckAccountPathRequest {
            name: args.name.clone(),
            path: new,
        };
        let mut service = accounts::service(client);
        answer(&what, service.check_account_path(request)).await?;
        let steps = vec![format!("have its runners start with {shown}")];
        return show_changes(output, &args.result, &[Change { what, steps }]);
    }
    let request = SetAccountPathRequest {
        name: args.name.clone(),
        path: new,
    };
    let mut service = accounts::service(client);
    let set = answer(&what, service.set_account_path(request)).await?;
    let runners = runners::list(client).await?;
    let runners = runners.iter().filter(|r| r.account == account.name);
    let changed = Changed {
        account: Entry::new(set.account.unwrap_or_default()),
        dry_run: false,
    };
    let done = format!(
        "Runners that use the account `{}` start with {shown}. {}",
        args.name,
        runners::applies_at_start(runners)
    );
    output.outcome(&args.result, &changed, &done)
}

async fn rm(output: &Output, client: &Client, args: &RmArgs) -> Result<(), Failure> {
    let what = format!("remove the account `{}`", args.name);
    let account = named(accounts::list(client).await?, &args.name)?;
    // The daemon says why there is nothing to leave of any other.
    if account.kind == "managed" || args.leave_data {
        return delete(output, client, args, &account).await;
    }
    let mut service = accounts::service(client);
    let request = |dry_run| RemoveAccountRequest {
        name: args.name.clone(),
        dry_run,
    };
    // Nobody is asked about something that cannot be done.
    answer(&what, service.remove_account(request(true))).await?;

    let Entry { name, user, .. } = &account;
    let kept = format!("The user `{user}`, its files and its groups stay as they are.");
    let done = if args.dry_run {
        format!("This would remove the account `{name}`. {kept} Nothing was changed.")
    } else {
        let will_do = format!("This removes the account `{name}` from Fartlek. {kept}");
        confirm(output, &args.ask, &what, &will_do)?;
        answer(&what, service.remove_account(request(false))).await?;
        format!("Removed the account `{name}`. {kept}")
    };
    let changed = Changed {
        account,
        dry_run: args.dry_run,
    };
    output.outcome(&args.result, &changed, &done)
}

/// Deletes an account whose user Fartlek created: the user, and its home (ACC-24).
async fn delete(
    output: &Output,
    client: &Client,
    args: &RmArgs,
    account: &Entry,
) -> Result<(), Failure> {
    let Entry { name, user, .. } = account;
    let what = format!("delete the account `{name}`");
    let mut service = accounts::service(client);
    let leave_data = args.leave_data;
    if !leave_data {
        output.detail("Looking how much is in its home.");
    }
    let request = CheckAccountDeletionRequest {
        name: name.clone(),
        leave_data,
    };
    // Nobody is asked about something that cannot be done.
    let checked = service.check_account_deletion(request);
    let checked = answer_within(COUNTING, &what, checked).await?;
    let home = checked.home;
    let left = [home.clone()];
    let size = match checked.home_bytes {
        Some(0) => "with nothing in it".to_owned(),
        Some(bytes) => format!("with {} in it", short_size(bytes)),
        None => "with all that is in it, which could not be counted".to_owned(),
    };
    let change = Change {
        what: what.clone(),
        steps: vec![
            format!("end whatever still runs as `{user}`"),
            match leave_data {
                true => leave(&left),
                false => format!("delete its home {home}, {size}"),
            },
            format!("delete the user `{user}`"),
        ],
    };
    if args.dry_run {
        return show_changes(output, &args.result, &[change]);
    }
    confirm_changes(output, &args.ask, &what, &[change])?;
    let start = async {
        let request = DeleteAccountRequest {
            name: name.clone(),
            leave_data,
        };
        let started = service.delete_account(request).await?;
        if leave_data {
            // Said before anything can keep this from being said.
            output.warn(&left_data(&left));
        }
        Ok(started.into_inner().operation_id)
    };
    operation::run(output, client, &args.wait, &args.result, &what, start).await
}
