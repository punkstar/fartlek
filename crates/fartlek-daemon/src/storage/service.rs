//! `fartlek.storage.v1`.

use fartlek_api::storage::v1 as api;
use fartlek_api::storage::v1::storage_service_server::StorageService;
use fartlek_core::finding::Finding;
use fartlek_core::finding::storage::{Check, Outcome};
use fartlek_core::storage::{Marker, StorageId, Unavailable, Volume, privacy};
use fartlek_platform::Platform;
use fartlek_store::Store;
use tonic::{Request, Response, Status};

use super::choosing::Choice;
use super::{Checks, Found, Storage};
use crate::accounts::to_the_end;
use crate::api::requested_by;
use crate::hub::Hub;
use crate::problem::Problem;

/// What clients can ask of storage.
pub struct Service {
    pub storage: Storage,
    pub store: Store,
    pub platform: Platform,
    pub hub: Hub,
}

impl Service {
    pub fn checks(&self) -> Checks {
        Checks {
            storage: self.storage.clone(),
            platform: self.platform.clone(),
            hub: self.hub.clone(),
        }
    }
}

#[tonic::async_trait]
impl StorageService for Service {
    async fn get_storage(
        &self,
        _request: Request<api::GetStorageRequest>,
    ) -> Result<Response<api::GetStorageResponse>, Status> {
        let found = self.storage.look().await;
        Ok(Response::new(api::GetStorageResponse {
            storage: Some(to_api(&found)),
        }))
    }

    async fn check_storage(
        &self,
        _request: Request<api::CheckStorageRequest>,
    ) -> Result<Response<api::CheckStorageResponse>, Status> {
        let checks = self.checks().look().await;
        let checks =
            checks.map_err(|error| Problem::from(error).status("check the storage root"))?;
        Ok(Response::new(api::CheckStorageResponse {
            checks: checks.into_iter().map(check_to_api).collect(),
        }))
    }

    async fn init_storage(
        &self,
        request: Request<api::InitStorageRequest>,
    ) -> Result<Response<api::InitStorageResponse>, Status> {
        let requested_by = requested_by(&request);
        let api::InitStorageRequest { path, dry_run } = request.into_inner();
        let what = format!("make {path:?} the storage root");
        let (storage, store) = (self.storage.clone(), self.store.clone());
        let platform = self.platform.clone();
        let chosen = to_the_end(async move {
            let requested_by = requested_by?;
            let choice = storage.choose(&store, &platform, &path, dry_run).await?;
            if !dry_run && choice.previous.is_some() {
                tracing::info!(
                    path = &*choice.root.path().to_string_lossy(),
                    uid = requested_by.uid,
                    user = requested_by.name,
                    "Another storage root was chosen."
                );
            }
            Ok(choice)
        });
        let choice = chosen.await.map_err(|problem| problem.status(&what))?;
        Ok(Response::new(choice_to_api(choice)))
    }
}

fn check_to_api(check: Check) -> api::StorageCheck {
    let result = match check.outcome() {
        Outcome::Passed => api::CheckResult::Passed,
        Outcome::Failed => api::CheckResult::Failed,
        Outcome::NotChecked => api::CheckResult::NotChecked,
    };
    let problem = |finding: Finding| api::StorageProblem {
        what: finding.what,
        why: finding.why,
        next: finding.next,
    };
    let unchecked = check.report.unchecked.into_iter();
    api::StorageCheck {
        rule: check.rule.to_owned(),
        title: check.title.to_owned(),
        result: result.into(),
        answer: check.answer,
        problems: check.report.findings.into_iter().map(problem).collect(),
        unchecked: unchecked.map(|unchecked| unchecked.why).collect(),
    }
}

fn choice_to_api(choice: Choice) -> api::InitStorageResponse {
    let Choice {
        root,
        id,
        volume,
        previous,
    } = choice;
    let marker = match (&id, &previous) {
        // It would only get one.
        (None, _) => api::MarkerState::Missing,
        _ => api::MarkerState::Matches,
    };
    let path =
        |root: &fartlek_core::storage::StorageRoot| root.path().to_string_lossy().into_owned();
    api::InitStorageResponse {
        // One that is in use already is nothing to be asked about.
        warnings: match previous {
            Some(_) => root.warn_of_space().into_iter().collect(),
            None => vec![],
        },
        changed: previous.is_some(),
        previous_path: previous.map_or_else(String::new, |was| path(&was.root)),
        storage: Some(api::Storage {
            path: path(&root),
            id: id.as_ref().map_or("", StorageId::as_str).to_owned(),
            recorded_volume_id: volume.id.clone(),
            marker: marker.into(),
            marker_why: String::new(),
            volume: Some(volume_to_api(volume)),
            unavailable_why: String::new(),
            unavailable_next: String::new(),
            free_bytes: None,
        }),
    }
}

/// How the storage root is.
pub fn to_api(found: &Found) -> api::Storage {
    let Found {
        record,
        marker,
        volume,
        free,
    } = found;
    let (marker, why) = match marker {
        Marker::Id(id) if *id == record.id => (api::MarkerState::Matches, String::new()),
        Marker::Id(_) => (api::MarkerState::Another, String::new()),
        Marker::Absent => (api::MarkerState::Missing, String::new()),
        Marker::RefusedByPrivacy => (api::MarkerState::Unreadable, privacy::REFUSED.to_owned()),
        Marker::Wrong(why) => (api::MarkerState::Unreadable, why.clone()),
    };
    let (unavailable_why, unavailable_next) = match found.availability() {
        Ok(()) => (String::new(), String::new()),
        Err(Unavailable { why, next }) => (why, next),
    };
    api::Storage {
        path: record.root.path().to_string_lossy().into_owned(),
        id: record.id.to_string(),
        recorded_volume_id: record.volume.clone(),
        marker: marker.into(),
        marker_why: why,
        volume: volume.clone().map(volume_to_api),
        unavailable_why,
        unavailable_next,
        free_bytes: *free,
    }
}

fn volume_to_api(volume: Volume) -> api::Volume {
    api::Volume {
        id: volume.id,
        mounted_at: volume.mounted_at.to_string_lossy().into_owned(),
        filesystem: volume.filesystem,
        is_network: volume.is_network,
        ignores_ownership: volume.ignores_ownership,
    }
}
