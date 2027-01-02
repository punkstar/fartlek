//! `fartlek.daemon.v1`, and turning the daemon's own types into the API's.

use std::sync::Arc;
use std::time::SystemTime;

use fartlek_api::API_VERSION;
use fartlek_api::daemon::v1 as api;
use fartlek_api::daemon::v1::daemon_service_server::DaemonService;
use fartlek_core::finding::acceptance::Acceptable;
use fartlek_core::operation::{
    Failure, Operation, OperationState, Reason, RequestedBy, Step, StepState, SubjectKind,
};
use fartlek_platform::OperatingSystem;
use tonic::{Request, Response, Status};

use crate::access::Caller;
use crate::findings::{self, Findings};
use crate::follow::{Messages, Tell, follow};
use crate::hub::{Change, Hub};
use crate::linux::Linux;
use crate::problem::Problem;
use crate::{accounts, runners, storage};

/// Answers for the daemon itself.
pub struct Api {
    pub simulated: bool,
    pub started_at: SystemTime,
    pub processor_cores: u32,
    pub memory: u64,
    pub linux: Linux,
    pub hub: Hub,
    pub findings: Arc<Findings>,
}

#[tonic::async_trait]
impl DaemonService for Api {
    async fn get_info(
        &self,
        _request: Request<api::GetInfoRequest>,
    ) -> Result<Response<api::GetInfoResponse>, Status> {
        let platform = match OperatingSystem::CURRENT {
            OperatingSystem::MacOs => api::Platform::Macos,
            OperatingSystem::Linux => api::Platform::Linux,
        };
        Ok(Response::new(api::GetInfoResponse {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            api_version: API_VERSION.to_owned(),
            platform: platform.into(),
            simulated: self.simulated,
            started_at: Some(self.started_at.into()),
            processor_cores: self.processor_cores,
            memory: self.memory,
            // It can come and go. One that nobody can find is none.
            has_translator: self.linux.has_translator().unwrap_or(false),
        }))
    }

    type WatchOperationStream = Messages<api::WatchOperationResponse>;

    async fn watch_operation(
        &self,
        request: Request<api::WatchOperationRequest>,
    ) -> Result<Response<Self::WatchOperationStream>, Status> {
        const WHAT: &str = "follow the operation";
        let peer = request.extensions().get().cloned();
        let id = request.into_inner().operation_id;
        let subscription = self.hub.subscribe();
        let now = subscription.operations.iter().find(|now| now.id == id);
        let now = now.ok_or_else(|| Problem::NoSuchOperation(id).status(WHAT))?;
        let tell = move |operation: Arc<Operation>| {
            let message = api::WatchOperationResponse {
                operation: Some(self::operation(&operation)),
            };
            if operation.id != id {
                Tell::Nothing
            } else if operation.state.is_finished() {
                Tell::Last(message)
            } else {
                Tell::This(message)
            }
        };
        let first = tell(now.clone());
        Ok(Response::new(follow(
            WHAT,
            peer,
            std::iter::once(first),
            subscription,
            move |change| match change {
                Change::Operation(operation) => tell(operation),
                Change::OperationDeleted(_)
                | Change::Runner(_)
                | Change::RunnerDeleted(_)
                | Change::Account(_)
                | Change::AccountDeleted(_)
                | Change::Storage(_) => Tell::Nothing,
            },
        )))
    }

    async fn list_findings(
        &self,
        _request: Request<api::ListFindingsRequest>,
    ) -> Result<Response<api::ListFindingsResponse>, Status> {
        let report = self.findings.look().await;
        Ok(Response::new(findings::to_api(report)))
    }

    async fn accept_finding(
        &self,
        request: Request<api::AcceptFindingRequest>,
    ) -> Result<Response<api::AcceptFindingResponse>, Status> {
        let requested_by = requested_by(&request);
        let api::AcceptFindingRequest {
            acceptable,
            dry_run,
        } = request.into_inner();
        let findings = self.findings.clone();
        let accepted = accounts::to_the_end(async move {
            let by = requested_by?;
            let seen = acceptable.unwrap_or_default();
            let seen = Acceptable::parse(&seen.rule, &seen.account, seen.covers)?;
            let changed = findings.accept(&seen, by.clone(), dry_run).await?;
            if changed && !dry_run {
                tracing::info!(
                    uid = by.uid,
                    user = by.name,
                    rule = seen.rule(),
                    account = %seen.account(),
                    "A finding was accepted."
                );
            }
            Ok(changed)
        });
        let changed = accepted.await;
        let changed = changed.map_err(|problem| problem.status("accept the finding"))?;
        Ok(Response::new(api::AcceptFindingResponse { changed }))
    }

    async fn take_back_acceptance(
        &self,
        request: Request<api::TakeBackAcceptanceRequest>,
    ) -> Result<Response<api::TakeBackAcceptanceResponse>, Status> {
        let requested_by = requested_by(&request);
        let api::TakeBackAcceptanceRequest {
            rule,
            account,
            dry_run,
        } = request.into_inner();
        let findings = self.findings.clone();
        let taken_back = accounts::to_the_end(async move {
            let by = requested_by?;
            let changed = findings.take_back(&rule, &account, dry_run).await?;
            if changed && !dry_run {
                tracing::info!(
                    uid = by.uid,
                    user = by.name,
                    rule,
                    account,
                    "A finding is not accepted any more."
                );
            }
            Ok(changed)
        });
        let changed = taken_back.await;
        let changed =
            changed.map_err(|problem| problem.status("take back that it was accepted"))?;
        Ok(Response::new(api::TakeBackAcceptanceResponse { changed }))
    }

    type WatchStream = Messages<api::WatchResponse>;

    async fn watch(
        &self,
        request: Request<api::WatchRequest>,
    ) -> Result<Response<Self::WatchStream>, Status> {
        use api::watch_response::Event;
        let tell = |event| Tell::This(api::WatchResponse { event: Some(event) });
        let peer = request.extensions().get().cloned();
        let mut subscription = self.hub.subscribe();
        let storage = subscription.storage.take().into_iter();
        let operations = std::mem::take(&mut subscription.operations).into_iter();
        let accounts = std::mem::take(&mut subscription.accounts).into_iter();
        let runners = std::mem::take(&mut subscription.runners).into_iter();
        let snapshot = operations
            .map(|now| Event::Operation(operation(&now)))
            .chain(storage.map(|now| Event::Storage(storage::to_api(&now))))
            .chain(accounts.map(|now| Event::Account(accounts::to_api(&now))))
            .chain(runners.map(|now| Event::Runner(runners::to_api(&now))))
            .chain([Event::SnapshotComplete(api::SnapshotComplete {})]);
        Ok(Response::new(follow(
            "go on watching",
            peer,
            snapshot.map(tell),
            subscription,
            move |change| {
                tell(match change {
                    Change::Operation(now) => Event::Operation(operation(&now)),
                    Change::OperationDeleted(id) => Event::DeletedOperationId(id),
                    Change::Runner(now) => Event::Runner(runners::to_api(&now)),
                    Change::RunnerDeleted(name) => Event::DeletedRunner(name.to_string()),
                    Change::Account(now) => Event::Account(accounts::to_api(&now)),
                    Change::Storage(now) => Event::Storage(storage::to_api(&now)),
                    Change::AccountDeleted(name) => Event::DeletedAccount(name.to_string()),
                })
            },
        )))
    }
}

/// Who made a request, to be recorded with what it changes (DMN-23).
pub fn requested_by<T>(request: &Request<T>) -> Result<RequestedBy, Problem> {
    // The gate puts one in every request it lets through.
    let caller = request.extensions().get::<Caller>();
    let Caller { uid, name } = caller.ok_or(Problem::Mistake)?;
    Ok(RequestedBy {
        uid: *uid,
        name: name.clone(),
    })
}

pub fn operation(operation: &Operation) -> api::Operation {
    let state = match operation.state {
        OperationState::Running => api::OperationState::Running,
        OperationState::Undoing => api::OperationState::Undoing,
        OperationState::Succeeded => api::OperationState::Succeeded,
        OperationState::Failed => api::OperationState::Failed,
    };
    let subject_kind = match operation.subject.kind {
        SubjectKind::Pretend => api::SubjectKind::Pretend,
        SubjectKind::Account => api::SubjectKind::Account,
        SubjectKind::Runner => api::SubjectKind::Runner,
    };
    api::Operation {
        id: operation.id,
        what: operation.what.clone(),
        subject: Some(api::Subject {
            kind: subject_kind.into(),
            name: operation.subject.name.clone(),
        }),
        requested_by: Some(api::RequestedBy {
            uid: operation.requested_by.uid,
            name: operation.requested_by.name.clone(),
        }),
        state: state.into(),
        steps: operation.steps.iter().map(step).collect(),
        error: operation
            .failure
            .as_ref()
            .map(|failure| error(&operation.what, failure)),
        failed_step: operation.failed_step.clone().unwrap_or_default(),
        started_at: Some(operation.started_at.into()),
        finished_at: operation.finished_at.map(Into::into),
    }
}

fn step(step: &Step) -> api::Step {
    let state = match step.state {
        StepState::Pending => api::StepState::Pending,
        StepState::Running => api::StepState::Running,
        StepState::Done => api::StepState::Done,
        StepState::Failed => api::StepState::Failed,
        StepState::Undoing => api::StepState::Undoing,
        StepState::Undone => api::StepState::Undone,
    };
    api::Step {
        name: step.name.clone(),
        title: step.title.clone(),
        state: state.into(),
        started_at: step.started_at.map(Into::into),
        ended_at: step.ended_at.map(Into::into),
    }
}

fn error(what: &str, failure: &Failure) -> api::Error {
    let reason = match failure.reason {
        Reason::StepFailed => api::Reason::StepFailed,
        Reason::OutcomeUnknown => api::Reason::OutcomeUnknown,
        Reason::SecretLost => api::Reason::SecretLost,
        Reason::UnknownOperation => api::Reason::UnknownOperation,
        Reason::TimedOut => api::Reason::TimedOut,
        Reason::Replaced => api::Reason::Replaced,
        Reason::RunnerBusy => api::Reason::RunnerBusy,
        Reason::StorageUnavailable => api::Reason::StorageUnavailable,
        Reason::Internal => api::Reason::Internal,
    };
    api::Error {
        reason: reason.into(),
        what: what.to_owned(),
        why: failure.why.clone(),
        next: failure.next.clone(),
        field: String::new(),
        operation_id: 0,
    }
}
