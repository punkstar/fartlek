use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fartlek_core::operation::Operation;
use fartlek_core::runner::{Runner, RunnerName};
use tokio::sync::{mpsc, oneshot};

/// How many changes wait for a client that is not reading. One that lets more pile up is
/// dropped (DMN-51).
const QUEUE: usize = 1024;

/// The current state of what clients can watch, and where changes to it are announced.
///
/// The store is what counts, and this is a copy of it in memory: a change is announced only
/// once it is stored. Reads are answered from here, so they wait for nothing (DMN-34).
#[derive(Clone)]
pub struct Hub(Arc<Mutex<State>>);

struct State {
    operations: BTreeMap<u64, Arc<Operation>>,
    runners: BTreeMap<RunnerName, Arc<Runner>>,
    /// `None` once the daemon is stopping.
    clients: Option<Vec<Client>>,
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
}

/// Why a client gets no more changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    FellBehind,
    Stopping,
}

/// How things are now, and every change after that. None is missing or there twice.
pub struct Subscription {
    pub operations: Vec<Arc<Operation>>,
    pub runners: Vec<Arc<Runner>>,
    pub changes: mpsc::Receiver<Change>,
    /// Says why, as soon as there will be no more changes.
    pub end: oneshot::Receiver<End>,
}

impl Hub {
    /// Starts with the runners in the store. The operations come once it is known what becomes
    /// of the ones that were not finished.
    pub fn new(runners: Vec<Runner>) -> Self {
        let runners = runners.into_iter();
        Self(Arc::new(Mutex::new(State {
            operations: BTreeMap::new(),
            runners: runners.map(|r| (r.name().clone(), Arc::new(r))).collect(),
            clients: Some(vec![]),
        })))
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
            operations: state.operations.values().cloned().collect(),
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
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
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
        let hub = Hub::new(vec![]);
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
        let hub = Hub::new(vec![]);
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
