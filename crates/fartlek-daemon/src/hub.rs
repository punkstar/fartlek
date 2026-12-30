use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fartlek_core::account::{Account, AccountName, SearchPath, UserStatus};
use fartlek_core::operation::Operation;
use fartlek_core::runner::{Runner, RunnerName};
use tokio::sync::{mpsc, oneshot};

use crate::storage::Found;

/// How many changes wait for a client that is not reading. One that lets more pile up is
/// dropped (DMN-51).
const QUEUE: usize = 1024;

/// The current state of what clients can watch, and where changes to it are announced.
///
/// The store is what counts, and this is a copy of it in memory: a change is announced only
/// once it is stored. Reads are answered from here, so they wait for nothing (DMN-34).
#[derive(Clone)]
pub struct Hub {
    state: Arc<Mutex<State>>,
    /// Held by whoever changes the record of a runner, from reading it to announcing it.
    changing_runner: Arc<tokio::sync::Mutex<()>>,
}

struct State {
    /// `None` until somebody has looked at it.
    storage: Option<Arc<Found>>,
    operations: BTreeMap<u64, Arc<Operation>>,
    accounts: BTreeMap<AccountName, Arc<KnownAccount>>,
    runners: BTreeMap<RunnerName, Arc<Runner>>,
    /// `None` once the daemon is stopping.
    clients: Option<Vec<Client>>,
}

/// An account, and what was last found out about its user. Only the account is stored, because
/// a daemon that starts looks again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KnownAccount {
    pub account: Account,
    pub status: UserStatus,
}

struct Client {
    queue: mpsc::Sender<Change>,
    end: oneshot::Sender<End>,
}

#[derive(Clone, Debug)]
pub enum Change {
    /// It is new, or it is not what it was.
    Operation(Arc<Operation>),
    /// It was kept long enough.
    OperationDeleted(u64),
    /// It is new, or it is not what it was.
    Runner(Arc<Runner>),
    RunnerDeleted(RunnerName),
    /// It is new, or it or its user is not what it was.
    Account(Arc<KnownAccount>),
    AccountDeleted(AccountName),
    /// The storage root is not what it was, or its volume is not.
    Storage(Arc<Found>),
}

/// Why a client gets no more changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    FellBehind,
    Stopping,
}

/// How things are now, and every change after that. None is missing or there twice.
pub struct Subscription {
    pub storage: Option<Arc<Found>>,
    pub operations: Vec<Arc<Operation>>,
    pub accounts: Vec<Arc<KnownAccount>>,
    pub runners: Vec<Arc<Runner>>,
    pub changes: mpsc::Receiver<Change>,
    /// Says why, as soon as there will be no more changes.
    pub end: oneshot::Receiver<End>,
}

impl Hub {
    /// Starts with the accounts and the runners in the store. The operations come once it is
    /// known what becomes of the ones that were not finished.
    pub fn new(accounts: Vec<Account>, runners: Vec<Runner>) -> Self {
        let accounts = accounts.into_iter().map(|account| {
            let known = KnownAccount {
                account,
                status: UserStatus::Unknown,
            };
            (known.account.name.clone(), Arc::new(known))
        });
        let runners = runners.into_iter();
        let state = State {
            storage: None,
            operations: BTreeMap::new(),
            accounts: accounts.collect(),
            runners: runners.map(|r| (r.name().clone(), Arc::new(r))).collect(),
            clients: Some(vec![]),
        };
        Self {
            state: Arc::new(Mutex::new(state)),
            changing_runner: Arc::default(),
        }
    }

    /// To be held while a runner's record is read, stored and announced. What a runner prints
    /// changes its record at any moment, also while an operation does, and neither may undo what
    /// the other did.
    pub async fn changing_runner(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.changing_runner.lock().await
    }

    /// Announces an operation as it is now, after it was stored.
    pub fn put(&self, operation: &Operation) {
        let operation = Arc::new(operation.clone());
        let mut state = self.state();
        state.operations.insert(operation.id, operation.clone());
        state.announce(&Change::Operation(operation));
    }

    /// Announces that operations are gone, after they were deleted from the store.
    pub fn delete(&self, ids: &[u64]) {
        let mut state = self.state();
        for id in ids {
            state.operations.remove(id);
            state.announce(&Change::OperationDeleted(*id));
        }
    }

    /// Announces a runner as it is now, after it was stored.
    pub fn put_runner(&self, runner: Runner) {
        let runner = Arc::new(runner);
        let mut state = self.state();
        state.runners.insert(runner.name().clone(), runner.clone());
        state.announce(&Change::Runner(runner));
    }

    /// Announces that a runner is gone, after it was deleted from the store.
    pub fn delete_runner(&self, name: &RunnerName) {
        let mut state = self.state();
        if state.runners.remove(name).is_some() {
            state.announce(&Change::RunnerDeleted(name.clone()));
        }
    }

    /// Announces how the storage root is now.
    pub fn put_storage(&self, found: Arc<Found>) {
        let mut state = self.state();
        state.storage = Some(found.clone());
        state.announce(&Change::Storage(found));
    }

    /// Announces a new account, after it was stored.
    pub fn put_account(&self, known: KnownAccount) {
        self.state().put_account(known);
    }

    /// Announces the `PATH` that an account's runners start with now, after it was stored. Returns the
    /// account, if it is there.
    pub fn set_account_path(
        &self,
        name: &AccountName,
        path: Option<SearchPath>,
    ) -> Option<KnownAccount> {
        let mut state = self.state();
        let mut known = KnownAccount::clone(state.accounts.get(name)?);
        known.account.path = path;
        state.put_account(known.clone());
        Some(known)
    }

    /// Announces what is known of an account's user now. Returns `false` if that is nothing new,
    /// or if the account is not there any more.
    pub fn update_account(&self, account: &Account, status: UserStatus) -> bool {
        let mut state = self.state();
        let known = state.accounts.get(&account.name);
        let news = known.is_some_and(|known| known.account == *account && known.status != status);
        if news {
            let account = account.clone();
            state.put_account(KnownAccount { account, status });
        }
        news
    }

    /// Announces that an account is gone, after it was deleted from the store.
    pub fn delete_account(&self, name: &AccountName) {
        let mut state = self.state();
        state.accounts.remove(name);
        state.announce(&Change::AccountDeleted(name.clone()));
    }

    /// Every account, ordered by name.
    pub fn accounts(&self) -> Vec<Arc<KnownAccount>> {
        self.state().accounts.values().cloned().collect()
    }

    pub fn account(&self, name: &AccountName) -> Option<Arc<KnownAccount>> {
        self.state().accounts.get(name).cloned()
    }

    /// Every runner, ordered by name.
    pub fn runners(&self) -> Vec<Arc<Runner>> {
        self.state().runners.values().cloned().collect()
    }

    pub fn runner(&self, name: &str) -> Option<Arc<Runner>> {
        let name = RunnerName::parse(name).ok()?;
        self.state().runners.get(&name).cloned()
    }

    pub fn subscribe(&self) -> Subscription {
        let (queue, changes) = mpsc::channel(QUEUE);
        let (end, has_ended) = oneshot::channel();
        let mut state = self.state();
        match &mut state.clients {
            Some(clients) => clients.push(Client { queue, end }),
            // The receiver is there, so this arrives.
            None => _ = end.send(End::Stopping),
        }
        Subscription {
            storage: state.storage.clone(),
            operations: state.operations.values().cloned().collect(),
            accounts: state.accounts.values().cloned().collect(),
            runners: state.runners.values().cloned().collect(),
            changes,
            end: has_ended,
        }
    }

    /// Ends every subscription, and every one there will be.
    pub fn close(&self) {
        for client in self.state().clients.take().unwrap_or_default() {
            let _ = client.end.send(End::Stopping);
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn put_account(&mut self, known: KnownAccount) {
        let known = Arc::new(known);
        self.accounts
            .insert(known.account.name.clone(), known.clone());
        self.announce(&Change::Account(known));
    }

    /// Never waits for a client.
    fn announce(&mut self, change: &Change) {
        let Some(clients) = &mut self.clients else {
            return;
        };
        for index in (0..clients.len()).rev() {
            match clients[index].queue.try_send(change.clone()) {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(_)) => {
                    let _ = clients.swap_remove(index).end.send(End::FellBehind);
                }
                Err(mpsc::error::TrySendError::Closed(_)) => drop(clients.swap_remove(index)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fartlek_core::operation::{Plan, RequestedBy, Subject, SubjectKind};
    use std::time::SystemTime;

    fn operation(id: u64) -> Operation {
        let plan = Plan {
            kind: "test",
            request: String::new(),
            what: "test".to_owned(),
            subject: Subject {
                kind: SubjectKind::Pretend,
                name: id.to_string(),
            },
            steps: vec![],
        };
        let nick = RequestedBy {
            uid: 501,
            name: "nick".to_owned(),
        };
        Operation::start(id, plan, nick, SystemTime::UNIX_EPOCH)
    }

    #[tokio::test]
    async fn dmn_50_a_change_is_in_the_snapshot_or_after_it_and_never_both() {
        let hub = Hub::new(vec![], vec![]);
        hub.put(&operation(1));
        hub.put(&operation(2));
        let mut subscription = hub.subscribe();
        hub.put(&operation(3));
        hub.delete(&[1]);

        let ids = |hub: &Subscription| hub.operations.iter().map(|o| o.id).collect::<Vec<_>>();
        assert_eq!(ids(&subscription), [1, 2]);
        let change = subscription.changes.recv().await;
        assert!(matches!(change, Some(Change::Operation(new)) if new.id == 3));
        let change = subscription.changes.recv().await;
        assert!(matches!(change, Some(Change::OperationDeleted(1))));
        assert!(subscription.changes.try_recv().is_err());
        assert_eq!(ids(&hub.subscribe()), [2, 3]);
    }

    #[tokio::test]
    async fn dmn_51_only_the_client_that_does_not_read_is_dropped() {
        let hub = Hub::new(vec![], vec![]);
        let slow = hub.subscribe();
        let mut quick = hub.subscribe();
        // Nothing here waits, whatever the slow one does.
        for id in 1..=QUEUE as u64 + 1 {
            hub.put(&operation(id));
            assert!(quick.changes.recv().await.is_some());
        }
        assert_eq!(slow.end.await, Ok(End::FellBehind));
        assert_eq!(slow.changes.len(), QUEUE);
        assert!(quick.end.try_recv().is_err());
    }
}
