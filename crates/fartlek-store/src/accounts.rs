//! Accounts (DMN-73).

use fartlek_core::account::{Account, AccountKind, AccountName, UserName};
use fartlek_core::runner::RunnerName;
use rusqlite::{OptionalExtension, Transaction};

use crate::values::{unknown, wrong};
use crate::{Result, Store};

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
            let accounts = all(t)?;
            if accounts.iter().any(|other| other.name == account.name) {
                return Ok(AccountAdded::NameTaken);
            }
            if let Some(other) = accounts.into_iter().find(|a| a.user == account.user) {
                return Ok(AccountAdded::UserTaken(other.name));
            }
            if !dry_run {
                let Account { name, kind, user } = &account;
                t.execute(
                    "INSERT INTO accounts VALUES (?1, ?2, ?3)",
                    [name.as_str(), kind.name(), user.as_str()],
                )?;
            }
            Ok(AccountAdded::Added)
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
            if !exists(t, &name)? {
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

pub fn exists(t: &Transaction<'_>, name: &AccountName) -> rusqlite::Result<bool> {
    let sql = "SELECT 1 FROM accounts WHERE name = ?1";
    let found = t.query_row(sql, [name.as_str()], |_| Ok(())).optional()?;
    Ok(found.is_some())
}

/// The runners that use an account, ordered by name.
fn users(t: &Transaction<'_>, name: &AccountName) -> rusqlite::Result<Vec<RunnerName>> {
    t.prepare("SELECT name FROM runners WHERE account = ?1 ORDER BY name")?
        .query_map([name.as_str()], |row| {
            RunnerName::parse(&row.get::<_, String>(0)?).map_err(|error| wrong(0, &error))
        })?
        .collect()
}

fn all(t: &Transaction<'_>) -> rusqlite::Result<Vec<Account>> {
    t.prepare("SELECT name, kind, user FROM accounts ORDER BY name")?
        .query_map([], |row| {
            let kind: String = row.get(1)?;
            Ok(Account {
                name: AccountName::parse(&row.get::<_, String>(0)?).map_err(|e| wrong(0, &e))?,
                kind: AccountKind::from_name(&kind).ok_or_else(|| unknown(1, &kind))?,
                user: UserName::parse(&row.get::<_, String>(2)?).map_err(|e| wrong(2, &e))?,
            })
        })?
        .collect()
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
}
