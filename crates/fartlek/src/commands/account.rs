//! `fartlek account ls`, `create`, `adopt` and `rm`

use std::path::Path;
use std::time::Duration;

use clap::{Args, Subcommand};
use fartlek_api::accounts::v1::{
    AdoptAccountRequest, CheckAccountDeletionRequest, CreateAccountRequest, DeleteAccountRequest,
    RemoveAccountRequest,
};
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
use crate::table::{Cell, Column, Table};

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
    /// Remove an account that no runner uses. If Fartlek created its user, that is deleted together
    /// with its home. Any other user is not changed.
    Rm(RmArgs),
}

#[derive(Args)]
pub struct LsArgs {
    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct CreateArgs {
    /// What to call the account.
    name: String,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    wait: WaitArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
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

    /// Only check whether it would work.
    #[arg(long)]
    dry_run: bool,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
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
        AccountCommand::Rm(args) => rm(output, &client, args).await,
    }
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
    let accounts = accounts::list(client).await?;
    let listing = Listing { accounts };
    if listing.accounts.is_empty() {
        return output.outcome(&args.result, &listing, NO_ACCOUNTS);
    }
    output.result(&args.result, &listing)
}

async fn create(output: &Output, client: &Client, args: &CreateArgs) -> Result<(), Failure> {
    let what = format!("create the account `{}`", args.name);
    let mut service = accounts::service(client);
    let request = |dry_run| CreateAccountRequest {
        name: args.name.clone(),
        dry_run,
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

async fn adopt(output: &Output, client: &Client, args: &AdoptArgs) -> Result<(), Failure> {
    let request = AdoptAccountRequest {
        name: args.name.clone(),
        user: args.user.clone(),
        allow_administrator: args.allow_admin,
        dry_run: args.dry_run,
    };
    let what = format!("adopt the user `{}` as an account", args.user);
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

async fn rm(output: &Output, client: &Client, args: &RmArgs) -> Result<(), Failure> {
    let what = format!("remove the account `{}`", args.name);
    let mut accounts = accounts::list(client).await?;
    let Some(index) = accounts.iter().position(|known| known.name == args.name) else {
        let known = accounts.iter().map(|known| known.name.as_str());
        let list = "fartlek account ls";
        return Err(Failure::no_such("account", &args.name, known, list));
    };
    let account = accounts.swap_remove(index);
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
