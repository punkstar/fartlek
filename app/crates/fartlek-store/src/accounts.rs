//! Accounts (DMN-73).

use fartlek_core::account::{
    Account, AccountKind, AccountName, Managed, ManagedState, SearchPath, UserName,
};
use fartlek_core::operation::Operation;
use fartlek_core::runner::{Mark, RunnerName};
use rusqlite::{Row, Transaction, params};

use crate::values::{unknown, wrong};
use crate::{Result, Store, operations};

/// The kinds of account, as they are stored. They never change.
const EXISTING: &str = "existing";
const MANAGED: &str = "managed";

/// What became of an account that was to be kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountAdded {
    Added,
    /// There is one with its name. Nothing happened.
    NameTaken,
    /// This account has the same user. Nothing happened.
    UserTaken(AccountName),
}

/// What became of an account that was to be deleted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountRemoved {
    Removed,
    NoSuchAccount,
    /// These runners use it. Nothing happened (ACC-14).
    InUse(Vec<RunnerName>),
}

impl Store {
    /// Every account, ordered by name.
    pub async fn accounts(&self) -> Result<Vec<Account>> {
        self.read("read the accounts in Fartlek's database", all)
            .await
    }

    /// Keeps a new account, unless `dry_run` only asks what would become of it.
    pub async fn add_account(&self, account: &Account, dry_run: bool) -> Result<AccountAdded> {
        let account = account.clone();
        self.write("record an account in Fartlek's database", move |t| {
            add(t, &account, dry_run)
        })
        .await
    }

    /// Keeps a new account together with the operation that creates it, or neither. So there is never
    /// one that nobody ever began to create.
    pub async fn start_adding_account(
        &self,
        account: &Account,
        operation: &Operation,
    ) -> Result<AccountAdded> {
        let (account, operation) = (account.clone(), operation.clone());
        self.write("record an account in Fartlek's database", move |t| {
            let added = add(t, &account, false)?;
            if added == AccountAdded::Added {
                operations::save(t, &operation)?;
            }
            Ok(added)
        })
        .await
    }

    /// Keeps how far a managed account has come, and its user's id, and nothing else of it. Returns
    /// `false` if there is no such account.
    pub async fn save_account(&self, account: &Account) -> Result<bool> {
        let account = account.clone();
        self.write("record an account in Fartlek's database", move |t| {
            update(t, &account)
        })
        .await
    }

    /// Keeps the `PATH` that an account's runners start with. Returns `false` if there is no such
    /// account.
    pub async fn set_account_path(
        &self,
        name: &AccountName,
        path: Option<&SearchPath>,
    ) -> Result<bool> {
        let (name, path) = (name.clone(), path.cloned());
        self.write("record an account in Fartlek's database", move |t| {
            let path = path.as_ref().map(SearchPath::as_str);
            let updated = t.execute(
                "UPDATE accounts SET path = ?2 WHERE name = ?1",
                params![name.as_str(), path],
            )?;
            Ok(updated > 0)
        })
        .await
    }

    /// The same as `save_account` for an account that is to be deleted, together with the operation that deletes it, or
    /// neither. From then on no runner can start to use it.
    pub async fn start_deleting_account(
        &self,
        account: &Account,
        operation: &Operation,
    ) -> Result<AccountRemoved> {
        let (account, operation) = (account.clone(), operation.clone());
        self.write("record an account in Fartlek's database", move |t| {
            let runners = users(t, &account.name)?;
            if !runners.is_empty() {
                return Ok(AccountRemoved::InUse(runners));
            }
            if !update(t, &account)? {
                return Ok(AccountRemoved::NoSuchAccount);
            }
            operations::save(t, &operation)?;
            Ok(AccountRemoved::Removed)
        })
        .await
    }

    /// Deletes an account that no runner uses, unless `dry_run` only asks what would become of
    /// it. No runner can start to use it meanwhile.
    pub async fn remove_account(
        &self,
        name: &AccountName,
        dry_run: bool,
    ) -> Result<AccountRemoved> {
        let name = name.clone();
        self.write("delete an account from Fartlek's database", move |t| {
            if find(t, &name)?.is_none() {
                return Ok(AccountRemoved::NoSuchAccount);
            }
            let runners = users(t, &name)?;
            if !runners.is_empty() {
                return Ok(AccountRemoved::InUse(runners));
            }
            if !dry_run {
                t.execute("DELETE FROM accounts WHERE name = ?1", [name.as_str()])?;
            }
            Ok(AccountRemoved::Removed)
        })
        .await
    }
}

pub fn find(t: &Transaction<'_>, name: &AccountName) -> rusqlite::Result<Option<Account>> {
    Ok(all(t)?.into_iter().find(|account| account.name == *name))
}

pub fn add(
    t: &Transaction<'_>,
    account: &Account,
    dry_run: bool,
) -> rusqlite::Result<AccountAdded> {
    let accounts = all(t)?;
    if accounts.iter().any(|other| other.name == account.name) {
        return Ok(AccountAdded::NameTaken);
    }
    if let Some(other) = accounts.into_iter().find(|a| a.user == account.user) {
        return Ok(AccountAdded::UserTaken(other.name));
    }
    if !dry_run {
        let managed = account.managed();
        t.execute(
            "INSERT INTO accounts (name, kind, user, state, mark, uid, path)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                account.name.as_str(),
                match account.kind {
                    AccountKind::Existing => EXISTING,
                    AccountKind::Managed(_) => MANAGED,
                },
                account.user.as_str(),
                managed.map(|managed| managed.state.name()),
                managed.map(|managed| managed.mark.as_str()),
                managed.and_then(|managed| managed.uid),
                account.path.as_ref().map(SearchPath::as_str),
            ],
        )?;
    }
    Ok(AccountAdded::Added)
}

fn update(t: &Transaction<'_>, account: &Account) -> rusqlite::Result<bool> {
    let Some(managed) = account.managed() else {
        return Ok(false);
    };
    let updated = t.execute(
        "UPDATE accounts SET state = ?3, uid = ?4 WHERE name = ?1 AND mark = ?2",
        params![
            account.name.as_str(),
            managed.mark.as_str(),
            managed.state.name(),
            managed.uid,
        ],
    )?;
    Ok(updated > 0)
}

/// The runners that use an account, ordered by name.
fn users(t: &Transaction<'_>, name: &AccountName) -> rusqlite::Result<Vec<RunnerName>> {
    t.prepare("SELECT name FROM runners WHERE account = ?1 ORDER BY name")?
        .query_map([name.as_str()], |row| {
            RunnerName::parse(&row.get::<_, String>(0)?).map_err(|error| wrong(0, &error))
        })?
        .collect()
}

pub fn all(t: &Transaction<'_>) -> rusqlite::Result<Vec<Account>> {
    t.prepare("SELECT name, kind, user, state, mark, uid, path FROM accounts ORDER BY name")?
        .query_map([], |row| {
            let path = row.get::<_, Option<String>>(6)?;
            let path = path.map(|path| SearchPath::parse(&path)).transpose();
            Ok(Account {
                name: AccountName::parse(&row.get::<_, String>(0)?).map_err(|e| wrong(0, &e))?,
                kind: kind(row)?,
                user: UserName::parse(&row.get::<_, String>(2)?).map_err(|e| wrong(2, &e))?,
                path: path.map_err(|e| wrong(6, &e))?,
            })
        })?
        .collect()
}

fn kind(row: &Row<'_>) -> rusqlite::Result<AccountKind> {
    match &*row.get::<_, String>(1)? {
        EXISTING => Ok(AccountKind::Existing),
        MANAGED => {
            let (state, mark): (String, String) = (row.get(3)?, row.get(4)?);
            Ok(AccountKind::Managed(Managed {
                state: ManagedState::from_name(&state).ok_or_else(|| unknown(3, &state))?,
                mark: Mark::parse(&mark).ok_or_else(|| unknown(4, &mark))?,
                uid: row.get(5)?,
            }))
        }
        kind => Err(unknown(1, kind)),
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn account(name: &str, user: &str) -> Account {
        Account {
            name: AccountName::parse(name).unwrap(),
            kind: AccountKind::Existing,
            user: UserName::parse(user).unwrap(),
            path: None,
        }
    }

    #[tokio::test]
    async fn acc_5_acc_26_accounts_survive_the_daemon_and_stand_for_one_user_each() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let ci = account("ci", "_ci");
        let desktop = account("desktop", "nick");
        assert_eq!(store.add_account(&ci, true).await, Ok(AccountAdded::Added));
        assert_eq!(store.accounts().await, Ok(vec![]), "it was only a question");
        for account in [&desktop, &ci] {
            let added = store.add_account(account, false).await;
            assert_eq!(added, Ok(AccountAdded::Added));
        }
        for dry_run in [true, false] {
            let added = store.add_account(&account("ci", "other"), dry_run).await;
            assert_eq!(added, Ok(AccountAdded::NameTaken));
            let added = store.add_account(&account("other", "nick"), dry_run).await;
            assert_eq!(added, Ok(AccountAdded::UserTaken(desktop.name.clone())));
        }
        drop(store);
        let store = Store::open(dir.path()).await.unwrap();
        assert_eq!(store.accounts().await.unwrap(), [ci, desktop]);
    }

    #[tokio::test]
    async fn acc_30_an_account_s_path_survives_the_daemon_and_can_be_taken_back() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let path = SearchPath::parse("/opt/tools:/bin").unwrap();
        let mut ci = Account::new_managed(AccountName::parse("ci").unwrap(), Mark::new(1));
        let absent = store.set_account_path(&ci.name, Some(&path)).await;
        assert_eq!(absent, Ok(false));
        ci.path = Some(path.clone());
        let mut desktop = account("desktop", "nick");
        for account in [&ci, &desktop] {
            store.add_account(account, false).await.unwrap();
        }
        assert_eq!(
            store.accounts().await.unwrap(),
            [ci.clone(), desktop.clone()]
        );
        // How far an account has come does not touch it.
        ci.path = None;
        assert_eq!(store.save_account(&ci).await, Ok(true));
        assert_eq!(store.accounts().await.unwrap()[0].path, Some(path.clone()));

        for (account, path) in [(&mut ci, None), (&mut desktop, Some(path))] {
            let set = store.set_account_path(&account.name, path.as_ref()).await;
            assert_eq!(set, Ok(true));
            account.path = path;
        }
        drop(store);
        let store = Store::open(dir.path()).await.unwrap();
        assert_eq!(store.accounts().await.unwrap(), [ci, desktop]);
    }

    #[tokio::test]
    async fn acc_27_an_account_that_nothing_uses_can_be_deleted() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let ci = account("ci", "ci");
        let removed = store.remove_account(&ci.name, false).await;
        assert_eq!(removed, Ok(AccountRemoved::NoSuchAccount));
        store.add_account(&ci, false).await.unwrap();
        for dry_run in [true, false] {
            assert_eq!(store.accounts().await.unwrap(), std::slice::from_ref(&ci));
            let removed = store.remove_account(&ci.name, dry_run).await;
            assert_eq!(removed, Ok(AccountRemoved::Removed));
        }
        assert_eq!(store.accounts().await, Ok(vec![]));
    }

    #[tokio::test]
    async fn acc_21_acc_25_how_far_a_managed_account_has_come_survives_the_daemon() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let name = AccountName::parse("ci").unwrap();
        let mut ci = Account::new_managed(name.clone(), Mark::new(1));
        assert_eq!(store.save_account(&ci).await, Ok(false));
        assert_eq!(store.accounts().await, Ok(vec![]));
        let added = store.add_account(&ci, false).await;
        assert_eq!(added, Ok(AccountAdded::Added));
        for (state, uid) in [
            (ManagedState::Creating, Some(301)),
            (ManagedState::Ready, Some(301)),
            (ManagedState::Deleting, Some(301)),
            (ManagedState::Creating, None),
        ] {
            ci.kind = AccountKind::Managed(Managed {
                state,
                uid,
                mark: Mark::new(1),
            });
            assert_eq!(store.save_account(&ci).await, Ok(true));
            let again = Store::open(dir.path()).await.unwrap();
            assert_eq!(again.accounts().await.unwrap(), [ci.clone()]);
        }
        // Neither another account by its name nor one that somebody else's user stands behind.
        let other = Account::new_managed(name, Mark::new(2));
        assert_eq!(store.save_account(&other).await, Ok(false));
        assert_eq!(store.save_account(&account("ci", "ci")).await, Ok(false));
        assert_eq!(store.accounts().await.unwrap(), [ci]);
    }
}
