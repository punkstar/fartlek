use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use fartlek_core::operation::Operation;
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
    pub changes: mpsc::Receiver<Change>,
    /// Says why, as soon as there will be no more changes.
    pub end: oneshot::Receiver<End>,
}

impl Hub {
    pub fn new(operations: &[Operation]) -> Self {
        let operations = operations.iter().cloned();
        Self(Arc::new(Mutex::new(State {
            operations: operations.map(|o| (o.id, Arc::new(o))).collect(),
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
