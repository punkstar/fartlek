//! The findings that somebody accepted (ACC-51).

use fartlek_core::account::AccountName;
use fartlek_core::finding::acceptance::{Acceptable, Acceptance};
use fartlek_core::operation::RequestedBy;
use rusqlite::{Transaction, params};

use crate::values::{milliseconds, time, wrong};
use crate::{Result, Store, accounts};

impl Store {
    /// Everything that was accepted and not taken back.
    pub async fn accepted(&self) -> Result<Vec<Acceptance>> {
        self.read("read what was accepted in Fartlek's database", all)
            .await
    }

    /// Keeps that this was accepted, in place of what was accepted of its kind before. Returns `false` if
    /// there is no such account.
    pub async fn accept(&self, acceptance: &Acceptance) -> Result<bool> {
        let Acceptance { of, by, at } = acceptance.clone();
        self.write("record what was accepted in Fartlek's database", move |t| {
            if accounts::find(t, of.account())?.is_none() {
                return Ok(false);
            }
            let (rule, account) = (of.rule(), of.account().as_str());
            delete(t, rule, account)?;
            t.execute(
                "INSERT INTO accepted (rule, account, uid, user, at) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![rule, account, by.uid, by.name, milliseconds(at)],
            )?;
            for covers in of.covers() {
                t.execute(
                    "INSERT INTO accepted_covers (rule, account, covers) VALUES (?1, ?2, ?3)",
                    params![rule, account, covers],
                )?;
            }
            Ok(true)
        })
        .await
    }

    /// Forgets that it was accepted. Returns `false` if it was not.
    pub async fn take_back_acceptance(
        &self,
        rule: &'static str,
        account: &AccountName,
    ) -> Result<bool> {
        let account = account.clone();
        self.write("forget what was accepted in Fartlek's database", move |t| {
            delete(t, rule, account.as_str())
        })
        .await
    }
}

fn delete(t: &Transaction<'_>, rule: &str, account: &str) -> rusqlite::Result<bool> {
    let sql = "DELETE FROM accepted WHERE rule = ?1 AND account = ?2";
    Ok(t.execute(sql, [rule, account])? > 0)
}

fn all(t: &Transaction<'_>) -> rusqlite::Result<Vec<Acceptance>> {
    let mut covers =
        t.prepare("SELECT covers FROM accepted_covers WHERE rule = ?1 AND account = ?2")?;
    t.prepare("SELECT rule, account, uid, user, at FROM accepted ORDER BY rule, account")?
        .query_map([], |row| {
            let (rule, account): (String, String) = (row.get(0)?, row.get(1)?);
            let covers = covers.query_map([&rule, &account], |row| row.get(0))?;
            let covers: Vec<String> = covers.collect::<rusqlite::Result<_>>()?;
            Ok(Acceptance {
                of: Acceptable::parse(&rule, &account, covers).map_err(|e| wrong(0, &e))?,
                by: RequestedBy {
                    uid: row.get(2)?,
                    name: row.get(3)?,
                },
                at: time(row.get(4)?),
            })
        })?
        .collect()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use fartlek_core::account::{Account, AccountKind, UserName};
    use tempfile::TempDir;

    use super::*;

    fn acceptance(rule: &str, covers: &[&str]) -> Acceptance {
        let covers = covers.iter().map(|covers| (*covers).to_owned());
        Acceptance {
            of: Acceptable::parse(rule, "ci", covers).unwrap(),
            by: RequestedBy {
                uid: 501,
                name: "nick".to_owned(),
            },
            at: SystemTime::UNIX_EPOCH + Duration::from_millis(1_234),
        }
    }

    #[tokio::test]
    async fn acc_51_what_was_accepted_survives_the_daemon_and_goes_with_the_account() {
        let dir = TempDir::new().unwrap();
        let store = Store::open(dir.path()).await.unwrap();
        let shared = acceptance("ACC-44", &["acme/api", "acme/web"]);
        assert_eq!(store.accept(&shared).await, Ok(false), "no such account");
        let ci = Account {
            name: AccountName::parse("ci").unwrap(),
            kind: AccountKind::Existing,
            user: UserName::parse("ci").unwrap(),
            path: None,
        };
        store.add_account(&ci, false).await.unwrap();
        let home = acceptance("ACC-28", &["/Users/ci"]);
        for acceptance in [&acceptance("ACC-44", &["acme/old"]), &shared, &home] {
            assert_eq!(store.accept(acceptance).await, Ok(true));
        }
        drop(store);
        let store = Store::open(dir.path()).await.unwrap();
        let both = [home.clone(), shared.clone()];
        assert_eq!(store.accepted().await.unwrap(), both);

        for expected in [Ok(true), Ok(false)] {
            let taken_back = store.take_back_acceptance("ACC-28", &ci.name).await;
            assert_eq!(taken_back, expected);
        }
        assert_eq!(store.accepted().await.unwrap(), [shared]);
        store.remove_account(&ci.name, false).await.unwrap();
        store.add_account(&ci, false).await.unwrap();
        assert_eq!(store.accepted().await, Ok(vec![]), "it is another one");
    }
}
