//! Carrying out operations: work that takes more than a moment (DMN-40 to DMN-44).
//!
//! What happens next is always decided by the record, in `fartlek_core::operation`. Here the
//! record is stored, then acted on, then announced.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use fartlek_core::Secret;
use fartlek_core::operation::{
    KEPT_FOR, Next, Operation, OperationState, Reason, RequestedBy, SubjectKind,
};
use fartlek_core::runner::AT_ONCE;
use fartlek_platform::MountChanges;
use fartlek_store::Store;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc, watch};

mod claims;
#[cfg(test)]
mod tests;
mod work;

pub use claims::{Claim, Claims, Taken};
pub use work::{Kinds, Work};

use crate::hub::Hub;
use crate::problem::Problem;

/// How long the daemon waits before it tries again to store a record: at first, and at most.
const STORE_AGAIN_AFTER: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(30));

/// How often the daemon looks for operations that were kept long enough.
const DELETE_EVERY: Duration = Duration::from_secs(60 * 60);

/// Every operation of this daemon. Clones are the same ones.
#[derive(Clone)]
pub struct Operations(Arc<Inner>);

struct Inner {
    store: Store,
    hub: Hub,
    claims: Claims,
    /// Whoever does something to a runner holds one of these, unless it cannot wait (RUN-92).
    slots: Arc<Semaphore>,
    last_id: AtomicU64,
    stopping: watch::Sender<bool>,
    /// Everything that runs in the background holds a clone. `None` once the daemon is
    /// stopping, so that nothing more can start.
    alive: Mutex<Option<mpsc::Sender<()>>>,
    all_ended: tokio::sync::Mutex<mpsc::Receiver<()>>,
}

/// What an operation is carried out with.
struct Job {
    operation: Operation,
    work: Arc<dyn Work>,
    secret: Option<Secret>,
    claim: Claim,
}

impl Operations {
    /// Reads what the last daemon left, and goes on with what it had not finished (DMN-42).
    /// What it finds is announced through `hub`.
    pub async fn resume(
        store: Store,
        hub: Hub,
        kinds: &Kinds,
    ) -> Result<Self, fartlek_store::Error> {
        let now = SystemTime::now();
        store
            .delete_operations_finished_before(now - KEPT_FOR)
            .await?;
        let mut operations = store.operations().await?;
        let claims = Claims::default();
        let mut jobs = vec![];
        for operation in &mut operations {
            if operation.state.is_finished() {
                continue;
            }
            let restore = kinds.get(operation.kind.as_str());
            let work = restore.and_then(|restore| restore(&operation.request));
            match &work {
                Some(work) => {
                    operation.after_restart(now);
                    if let Some(failure) = &mut operation.failure
                        && failure.reason == Reason::SecretLost
                        && let Some(next) = work.after_lost_secret()
                    {
                        failure.next = next;
                    }
                }
                None => operation.abandon(now),
            }
            store.save_operation(operation).await?;
            log(operation, "Found an operation that was not finished.");
            // One that lost its secret and has nothing to undo is over. Nothing holds on to what it
            // was changing. Of the others, the store lets only one be in progress on each thing.
            if !operation.state.is_finished()
                && let Some(work) = work
                && let Ok(claim) = claims.take(&operation.subject, Some(operation.id))
            {
                jobs.push(Job {
                    operation: operation.clone(),
                    work,
                    secret: None,
                    claim,
                });
            }
        }

        for operation in &operations {
            hub.put(operation);
        }
        let (alive, all_ended) = mpsc::channel(1);
        let this = Self(Arc::new(Inner {
            hub,
            claims,
            slots: Arc::new(Semaphore::new(AT_ONCE)),
            last_id: AtomicU64::new(store.last_operation_id().await?),
            stopping: watch::Sender::new(false),
            alive: Mutex::new(Some(alive.clone())),
            all_ended: tokio::sync::Mutex::new(all_ended),
            store,
        }));
        for job in jobs {
            tokio::spawn(this.clone().carry_out(job, alive.clone()));
        }
        let deleting = this.clone();
        this.every(DELETE_EVERY, move || {
            let this = deleting.clone();
            async move { this.delete_old(SystemTime::now()).await }
        });
        Ok(this)
    }

    /// Does something again and again for as long as the daemon runs, waiting this long before
    /// each time. The daemon does not stop in the middle of it.
    pub fn every<W>(&self, wait: Duration, work: impl Fn() -> W + Send + 'static)
    where
        W: Future<Output = ()> + Send,
    {
        self.repeat(wait, wait, None, work);
    }

    /// The same, but the first time is now. Nobody waits for that.
    pub fn now_and_every<W>(&self, wait: Duration, work: impl Fn() -> W + Send + 'static)
    where
        W: Future<Output = ()> + Send,
    {
        self.repeat(Duration::ZERO, wait, None, work);
    }

    /// The same, and also whenever mounts change.
    pub fn now_and_every_or_when<W>(
        &self,
        wait: Duration,
        changes: Option<MountChanges>,
        work: impl Fn() -> W + Send + 'static,
    ) where
        W: Future<Output = ()> + Send,
    {
        self.repeat(Duration::ZERO, wait, changes, work);
    }

    fn repeat<W>(
        &self,
        first: Duration,
        then: Duration,
        mut changes: Option<MountChanges>,
        work: impl Fn() -> W + Send + 'static,
    ) where
        W: Future<Output = ()> + Send,
    {
        let alive = self.0.alive.lock();
        let alive = alive.unwrap_or_else(PoisonError::into_inner).clone();
        let this = self.clone();
        tokio::spawn(async move {
            // Without one, the daemon is stopping already.
            let Some(_alive) = alive else { return };
            let mut wait = first;
            loop {
                // It ends when the wait is over, or before that when mounts change.
                let waiting = async {
                    match &mut changes {
                        Some(changes) => _ = tokio::time::timeout(wait, changes.next()).await,
                        None => tokio::time::sleep(wait).await,
                    }
                };
                if this.unless_stopping(waiting).await.is_none() {
                    return;
                }
                work().await;
                wait = then;
            }
        });
    }

    /// Deletes what finished more than 7 days ago (DMN-44).
    async fn delete_old(&self, now: SystemTime) {
        let store = &self.0.store;
        match store
            .delete_operations_finished_before(now - KEPT_FOR)
            .await
        {
            Ok(deleted) => self.0.hub.delete(&deleted),
            Err(error) => tracing::error!("{error} Trying again in an hour."),
        }
    }

    pub fn hub(&self) -> &Hub {
        &self.0.hub
    }

    /// Who is changing what. A change that is no operation takes a claim here too.
    pub fn claims(&self) -> &Claims {
        &self.0.claims
    }

    /// Starts an operation and returns its number at once (DMN-40). If something else is
    /// changing the same thing, nothing happens (DMN-41).
    pub async fn start(
        &self,
        work: Arc<dyn Work>,
        secret: Option<Secret>,
        requested_by: RequestedBy,
    ) -> Result<u64, Problem> {
        let store = self.0.store.clone();
        let save = async move |operation| Ok(store.save_operation(&operation).await?);
        self.start_with(work, secret, requested_by, save).await
    }

    /// The same for an operation whose record has to be stored together with something else.
    /// `save` stores both or neither. If it fails, nothing happens.
    pub async fn start_with<S>(
        &self,
        work: Arc<dyn Work>,
        secret: Option<Secret>,
        requested_by: RequestedBy,
        save: impl FnOnce(Operation) -> S + Send + 'static,
    ) -> Result<u64, Problem>
    where
        S: Future<Output = Result<(), Problem>> + Send,
    {
        let alive = self.0.alive.lock();
        let alive = alive.unwrap_or_else(PoisonError::into_inner).clone();
        let alive = alive.ok_or(Problem::Stopping)?;
        let this = self.clone();
        // In a task of its own, because this future is dropped when the caller hangs up. An
        // operation that was stored must also be carried out.
        let started = tokio::spawn(async move {
            let id = this.0.last_id.fetch_add(1, Ordering::Relaxed) + 1;
            let plan = work.plan();
            let claim = this.0.claims.take(&plan.subject, Some(id));
            let claim = claim.map_err(|Taken(holder)| Problem::Busy(holder))?;
            let operation = Operation::start(id, plan, requested_by, SystemTime::now());
            save(operation.clone()).await?;
            tracing::info!(
                operation = id,
                kind = operation.kind,
                subject = %operation.subject,
                uid = operation.requested_by.uid,
                user = operation.requested_by.name,
                "An operation started."
            );
            this.0.hub.put(&operation);
            let job = Job {
                operation,
                work,
                secret,
                claim,
            };
            tokio::spawn(this.clone().carry_out(job, alive));
            Ok(id)
        });
        // It fails only if it panicked or if the daemon is going away.
        started.await.unwrap_or(Err(Problem::Mistake))
    }

    /// Stops carrying out operations, wherever they are, and tells everyone who is watching.
    /// The next daemon goes on with them, as if this one had been killed. Returns once
    /// nothing uses the store any more.
    pub async fn stop(&self) {
        self.begin_to_stop();
        self.0.all_ended.lock().await.recv().await;
    }

    pub fn begin_to_stop(&self) {
        self.0
            .alive
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.0.stopping.send_replace(true);
        self.0.hub.close();
    }

    async fn carry_out(self, job: Job, _alive: mpsc::Sender<()>) {
        let Job {
            mut operation,
            work,
            mut secret,
            claim,
        } = job;
        let mut slot = None;
        loop {
            if let Next::Run(index) | Next::Undo(index) = operation.next()
                && operation.subject.kind == SubjectKind::Runner
                && !work.needs_no_place()
            {
                if work.only_waits(&operation.steps[index].name) {
                    slot = None;
                } else if slot.is_none() {
                    // Its record says that the step is in progress, although it waits for its turn.
                    let Some(turn) = self.unless_stopping(self.take_slot()).await else {
                        return;
                    };
                    slot = turn;
                }
            }
            match operation.next() {
                Next::Finished => break,
                Next::Run(index) => {
                    let step = &operation.steps[index];
                    let given = secret.as_ref().filter(|_| step.needs_secret);
                    let running = work::guarded(work.run(&step.name, given));
                    let Some(done) = self.unless_stopping(running).await else {
                        return;
                    };
                    match done.flatten() {
                        Ok(()) => operation.step_done(SystemTime::now()),
                        Err(mut failure) => {
                            // What it was told may repeat what it was given (DMN-35).
                            if let Some(secret) = &secret {
                                failure.why = secret.remove_from(&failure.why);
                                failure.next = secret.remove_from(&failure.next);
                            }
                            operation.step_failed(failure, SystemTime::now());
                        }
                    }
                }
                Next::Undo(index) => {
                    let Some(because) = &operation.failure else {
                        // Undoing starts with a failure.
                        operation.abandon(SystemTime::now());
                        continue;
                    };
                    let undoing = work::guarded(work.undo(&operation.steps[index].name, because));
                    let Some(done) = self.unless_stopping(undoing).await else {
                        return;
                    };
                    match done.map_err(|failure| failure.why).flatten() {
                        Ok(()) => operation.step_undone(SystemTime::now()),
                        Err(why) => operation.undo_failed(&why, SystemTime::now()),
                    }
                }
            }
            if !operation.still_needs_secret() {
                secret = None;
            }
            if self.record(&operation).await.is_none() {
                return;
            }
            if operation.state.is_finished() {
                break;
            }
            self.0.hub.put(&operation);
        }
        log(&operation, "An operation finished.");
        // First, so that whoever sees that it has finished can start the next one.
        drop((claim, slot));
        self.0.hub.put(&operation);
    }

    /// Waits until fewer than [`AT_ONCE`] others are at work on runners. It is the turn of whoever has
    /// waited longest.
    async fn take_slot(&self) -> Option<OwnedSemaphorePermit> {
        // It is never closed.
        self.0.slots.clone().acquire_owned().await.ok()
    }

    /// Stores a record, however long that takes: an operation cannot go on without it. `None`
    /// if the daemon is stopping before it worked.
    async fn record(&self, operation: &Operation) -> Option<()> {
        let (mut wait, longest) = STORE_AGAIN_AFTER;
        while let Err(error) = self.0.store.save_operation(operation).await {
            tracing::error!(operation = operation.id, "{error} Trying again.");
            self.unless_stopping(tokio::time::sleep(wait)).await?;
            wait = (wait * 2).min(longest);
        }
        Some(())
    }

    /// `None` if the daemon began to stop first.
    pub async fn unless_stopping<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let mut stopping = self.0.stopping.subscribe();
        tokio::select! {
            biased;
            _ = stopping.wait_for(|stopping| *stopping) => None,
            value = work => Some(value),
        }
    }
}

fn log(operation: &Operation, event: &str) {
    let (id, subject) = (operation.id, &operation.subject);
    match (&operation.failure, operation.state) {
        (Some(failure), _) => {
            tracing::warn!(operation = id, %subject, why = failure.why, "{event} It failed.");
        }
        (None, OperationState::Succeeded) => {
            tracing::info!(operation = id, %subject, "{event} It succeeded.");
        }
        (None, _) => tracing::info!(operation = id, %subject, "{event} Going on with it."),
    }
}
