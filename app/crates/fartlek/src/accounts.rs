//! What the daemon knows of accounts, as commands show it.

use std::time::Duration;

use anstyle::{AnsiColor, Style};
use fartlek_api::accounts::v1::accounts_service_client::AccountsServiceClient;
use fartlek_api::accounts::v1::{
    Account, AccountKind, AccountState, ListAccountsRequest, ListAccountsResponse, UserState,
};
use fartlek_core::account::{Rights, warn_of_rights};
use serde::Serialize;
use tonic::transport::Channel;
use tonic::{Code, Response, Status};

use crate::daemon::{self, Client};
use crate::failure::Failure;
use crate::output::Output;
use crate::runners;

/// How long the daemon gets for a call about accounts.
const PATIENCE: Duration = Duration::from_secs(10);

/// An account. The fields are what `--json` prints, so they are only ever added to (CLI-2).
#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    /// `existing`, `managed`, or `unknown` if only a newer Fartlek knows.
    pub kind: &'static str,
    /// `ready`, or `creating` or `deleting` for a managed one that is not whole. `unknown` if only a
    /// newer Fartlek knows.
    pub state: &'static str,
    /// The user that jobs run as.
    pub user: String,
    /// `present`, `missing`, or `unknown` if the system did not say.
    pub user_state: &'static str,
    /// Whether the user is an administrator. `null` unless the user is present.
    pub administrator: Option<bool>,
    /// Whether the user may use the daemon. `null` unless the user is present.
    pub controls_daemon: Option<bool>,
    /// The `PATH` that its runners start with. `null` for the default one.
    pub path: Option<String>,
}

impl Entry {
    pub fn new(account: Account) -> Self {
        let present = account.user_state() == UserState::Present;
        Self {
            kind: match account.kind() {
                AccountKind::Existing => "existing",
                AccountKind::Managed => "managed",
                AccountKind::Unspecified => "unknown",
            },
            state: match AccountState::try_from(account.state) {
                // An older daemon has only ready ones, and does not say so.
                Ok(AccountState::Ready | AccountState::Unspecified) => "ready",
                Ok(AccountState::Creating) => "creating",
                Ok(AccountState::Deleting) => "deleting",
                Err(_) => "unknown",
            },
            user_state: match account.user_state() {
                UserState::Present => "present",
                UserState::Missing => "missing",
                UserState::Unspecified => "unknown",
            },
            administrator: present.then_some(account.administrator),
            controls_daemon: present.then_some(account.controls_daemon),
            path: Some(account.path).filter(|path| !path.is_empty()),
            name: account.name,
            user: account.user,
        }
    }

    /// What there is to know about it and its user, in a word or two.
    pub fn status(&self) -> (&'static str, Style) {
        let bad = AnsiColor::Yellow.on_default();
        match self.state {
            "creating" => return ("not finished", bad),
            "deleting" => return ("being deleted", bad),
            _ => {}
        }
        match self.user_state {
            "missing" => ("user missing", bad),
            "present" if self.controls_daemon == Some(true) => ("controls the daemon", bad),
            "present" if self.administrator == Some(true) => ("administrator", bad),
            "present" => ("ready", AnsiColor::Green.on_default()),
            _ => ("unknown", Style::new()),
        }
    }

    /// The warning that goes with these runners, if they are this account's and it has too many
    /// rights (ACC-11).
    pub fn warning(&self, runners: &[&str]) -> Option<String> {
        let rights = Rights {
            root: false,
            administrator: self.administrator == Some(true),
            in_control_group: self.controls_daemon == Some(true),
        };
        warn_of_rights(&self.user, rights, runners)
    }
}

/// A client for calls about accounts. There can be any number, and so an answer of any size.
pub fn service(client: &Client) -> AccountsServiceClient<Channel> {
    AccountsServiceClient::new(client.channel.clone()).max_decoding_message_size(usize::MAX)
}

/// Waits for the daemon's answer, but not for ever.
pub async fn answer<T>(
    what: &str,
    call: impl Future<Output = Result<Response<T>, Status>>,
) -> Result<T, Failure> {
    answer_within(PATIENCE, what, call).await
}

/// The same for a call that may take longer.
pub async fn answer_within<T>(
    patience: Duration,
    what: &str,
    call: impl Future<Output = Result<Response<T>, Status>>,
) -> Result<T, Failure> {
    let answer = tokio::time::timeout(patience, call).await;
    let answer = answer.map_err(|_| daemon::no_answer(what, patience))?;
    let answer = answer.map_err(|status| daemon::failure(what, &status))?;
    Ok(answer.into_inner())
}

/// Asks the daemon for every account, ordered by name.
pub async fn list(client: &Client) -> Result<Vec<Entry>, Failure> {
    Ok(list_with_default_path(client).await?.0)
}

/// The same, and the `PATH` that runners start with whose account has none of its own. That is `None`
/// if the daemon is too old to say.
pub async fn list_with_default_path(
    client: &Client,
) -> Result<(Vec<Entry>, Option<String>), Failure> {
    let mut service = service(client);
    let listed = answer(
        "list the accounts",
        service.list_accounts(ListAccountsRequest {}),
    );
    let ListAccountsResponse {
        accounts,
        default_path,
    } = listed.await?;
    let default_path = Some(default_path).filter(|path| !path.is_empty());
    let accounts = accounts.into_iter().map(Entry::new).collect();
    Ok((accounts, default_path))
}

/// The accounts that a new runner can be given. Nobody else's gets the one of a Linux runner (LNX-2).
pub async fn to_choose_from(client: &Client) -> Result<Vec<Entry>, Failure> {
    let mut accounts = list(client).await?;
    let runners = runners::list(client).await?;
    accounts.retain(|account| !runners.iter().any(|r| r.linux && r.account == account.name));
    Ok(accounts)
}

/// Finds the accounts of these runners, and says at each which kind it is.
pub async fn of_runners(
    client: &Client,
    listed: &mut [runners::Entry],
) -> Result<Vec<Entry>, Failure> {
    if listed.is_empty() {
        return Ok(vec![]);
    }
    let mut service = service(client);
    let call = async {
        match service.list_accounts(ListAccountsRequest {}).await {
            // An older daemon knows no accounts, and can still list runners (DMN-61).
            Err(status) if status.code() == Code::Unimplemented => {
                Ok(Response::new(ListAccountsResponse::default()))
            }
            answer => answer,
        }
    };
    let accounts = answer("list the accounts", call).await?.accounts;
    let accounts: Vec<_> = accounts.into_iter().map(Entry::new).collect();
    for runner in listed {
        let account = accounts.iter().find(|a| a.name == runner.account);
        runner.account_kind = account.map(|account| account.kind);
    }
    Ok(accounts)
}

/// Warns of the runners in a list whose jobs run as someone with too many rights (ACC-11). Returns
/// whether it did.
pub fn warn_of_runners<'a>(
    output: &Output,
    accounts: &[Entry],
    listed: impl IntoIterator<Item = &'a runners::Entry>,
) -> bool {
    let mut warned = false;
    let listed: Vec<_> = listed.into_iter().collect();
    for account in accounts {
        let runners = listed.iter().filter(|r| r.account == account.name);
        let runners: Vec<_> = runners.map(|runner| runner.name.as_str()).collect();
        if let Some(warning) = account.warning(&runners) {
            output.warn(&warning);
            warned = true;
        }
    }
    warned
}
