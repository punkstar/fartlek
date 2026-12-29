use super::*;
use fartlek_core::operation::{Failure, Plan, Reason, StepPlan, StepState, Subject, SubjectKind};
use tempfile::TempDir;
use tokio::sync::Semaphore;

/// An operation whose one step does as its request says.
struct Test {
    request: String,
    may_go_on: Arc<Semaphore>,
}

#[tonic::async_trait]
impl Work for Test {
    fn plan(&self) -> Plan {
        Plan {
            kind: "test",
            request: self.request.clone(),
            what: "test".to_owned(),
            subject: subject(),
            steps: vec![StepPlan {
                name: "only",
                title: "Only".to_owned(),
                needs_secret: false,
                can_undo: true,
            }],
        }
    }

    async fn run(&self, _step: &str, _secret: Option<&Secret>) -> Result<(), Failure> {
        let _ = self.may_go_on.acquire().await;
        assert_ne!(self.request, "panic", "a mistake, as this test wants");
        Ok(())
    }

    async fn undo(&self, _step: &str, _because: &Failure) -> Result<(), String> {
        Ok(())
    }
}

fn subject() -> Subject {
    Subject {
        kind: SubjectKind::Pretend,
        name: "thing".to_owned(),
    }
}

fn work(request: &str, may_go_on: &Arc<Semaphore>) -> Arc<dyn Work> {
    Arc::new(Test {
        request: request.to_owned(),
        may_go_on: may_go_on.clone(),
    })
}

fn nick() -> RequestedBy {
    RequestedBy {
        uid: 501,
        name: "nick".to_owned(),
    }
}

fn kinds() -> Kinds {
    let restore = |request: &str| Some(work(request, &Arc::new(Semaphore::new(1))));
    Kinds::from([("test", Box::new(restore) as _)])
}

async fn open(dir: &TempDir, kinds: &Kinds) -> Operations {
    let store = Store::open(dir.path()).await.unwrap();
    Operations::resume(store, kinds).await.unwrap()
}

async fn finished(operations: &Operations, id: u64) -> Operation {
    let mut subscription = operations.hub().subscribe();
    let now = subscription.operations.iter().find(|now| now.id == id);
    let mut now = now.unwrap().clone();
    while !now.state.is_finished() {
        let Change::Operation(changed) = subscription.changes.recv().await.unwrap();
        if changed.id == id {
            now = changed;
        }
    }
    Operation::clone(&now)
}

#[tokio::test]
async fn dmn_42_a_step_that_panics_does_not_leave_the_operation_stuck() {
    let dir = TempDir::new().unwrap();
    let operations = open(&dir, &kinds()).await;
    let go = Arc::new(Semaphore::new(1));

    let id = operations.start(work("panic", &go), None, nick()).await;
    let id = id.unwrap();
    let ended = finished(&operations, id).await;

    assert_eq!(ended.failure.unwrap().reason, Reason::Internal);
    assert_eq!(ended.steps[0].state, StepState::Undone);
    // The thing it was changing is free again.
    operations.start(work("", &go), None, nick()).await.unwrap();
    operations.stop().await;
}

#[tokio::test]
async fn dmn_42_an_operation_whose_caller_hung_up_is_carried_out() {
    let dir = TempDir::new().unwrap();
    let operations = open(&dir, &kinds()).await;
    let go = Arc::new(Semaphore::new(1));

    let mut call = Box::pin(operations.start(work("", &go), None, nick()));
    std::future::poll_fn(|context| {
        assert!(call.as_mut().poll(context).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    drop(call);

    while operations.hub().subscribe().operations.is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let ended = finished(&operations, 1).await;
    assert_eq!(ended.state, OperationState::Succeeded);
    operations.stop().await;
}

/// How the reconciler will use claims (RUN-45).
#[tokio::test]
async fn dmn_41_the_daemon_s_own_upkeep_counts_as_an_operation() {
    let dir = TempDir::new().unwrap();
    let operations = open(&dir, &kinds()).await;
    let go = Arc::new(Semaphore::new(0));
    let upkeep = operations.0.claims.take(&subject(), None).unwrap();
    let refused = operations.start(work("", &go), None, nick()).await;
    assert!(matches!(refused, Err(Problem::Busy(None))), "{refused:?}");

    drop(upkeep);
    let id = operations.start(work("", &go), None, nick()).await;
    let id = id.unwrap();
    let taken = operations.0.claims.take(&subject(), None).err();
    assert_eq!(taken, Some(Taken(Some(id))));
    operations.stop().await;
}

/// A daemon that manages a real machine knows no pretend operation, for example.
#[tokio::test]
async fn dmn_42_an_operation_nobody_knows_is_ended() {
    let dir = TempDir::new().unwrap();
    let operations = open(&dir, &kinds()).await;
    let go = Arc::new(Semaphore::new(0));
    let id = operations.start(work("", &go), None, nick()).await;
    let id = id.unwrap();
    operations.stop().await;
    drop(operations);

    let operations = open(&dir, &Kinds::new()).await;

    let ended = finished(&operations, id).await;
    assert_eq!(ended.failure.unwrap().reason, Reason::UnknownOperation);
    drop(operations.0.claims.take(&subject(), None).ok().unwrap());
    operations.stop().await;
}

#[tokio::test]
async fn once_the_daemon_is_stopping_nothing_starts() {
    let dir = TempDir::new().unwrap();
    let operations = open(&dir, &kinds()).await;
    operations.stop().await;
    let go = Arc::new(Semaphore::new(1));
    let refused = operations.start(work("", &go), None, nick()).await;
    assert!(matches!(refused, Err(Problem::Stopping)), "{refused:?}");
}
