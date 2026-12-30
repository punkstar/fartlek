//! `fartlek account ls`, `adopt` and `rm`

use std::path::Path;

use clap::{Args, Subcommand};
use fartlek_api::accounts::v1::{AdoptAccountRequest, RemoveAccountRequest};
use serde::Serialize;

use crate::accounts::{self, Entry, answer};
use crate::ask::{AskArgs, confirm};
use crate::daemon::{self, Client};
use crate::failure::Failure;
use crate::output::{Output, Report, ResultArgs};
use crate::table::{Cell, Column, Table};

const NO_ACCOUNTS: &str = "This machine has no accounts yet. Make a user one with \
                           `fartlek account adopt <name> --user <user>`.";

#[derive(Subcommand)]
pub enum AccountCommand {
    /// List the accounts that runners can run as.
    Ls(LsArgs),
    /// Make a user that already exists an account. The user itself is not changed.
    Adopt(AdoptArgs),
    /// Remove an account that no runner uses. The user itself is not changed.
    Rm(RmArgs),
}

#[derive(Args)]
pub struct LsArgs {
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

    /// Only show what it would do.
    #[arg(long)]
    dry_run: bool,

    #[command(flatten)]
    ask: AskArgs,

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
