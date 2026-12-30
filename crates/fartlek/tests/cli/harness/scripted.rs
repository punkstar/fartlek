//! A daemon that says what the real one never would.

use std::path::PathBuf;

use fartlek_api::daemon::v1::daemon_service_server::{DaemonService, DaemonServiceServer};
use fartlek_api::daemon::v1::{
    GetInfoRequest, GetInfoResponse, ListFindingsRequest, ListFindingsResponse,
    WatchOperationRequest, WatchOperationResponse, WatchRequest, WatchResponse,
};
use tempfile::TempDir;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Request, Response, Status};

/// A stand-in that gives one fixed answer to `GetInfo`, for what a real daemon of this
/// version never says.
pub struct ScriptedDaemon {
    dir: TempDir,
    _runtime: tokio::runtime::Runtime,
}

pub(super) struct Script(pub(super) Result<GetInfoResponse, Status>);

#[tonic::async_trait]
impl DaemonService for Script {
    async fn get_info(
        &self,
        _request: Request<GetInfoRequest>,
    ) -> Result<Response<GetInfoResponse>, Status> {
        self.0.clone().map(Response::new)
    }

    type WatchOperationStream = tokio_stream::Empty<Result<WatchOperationResponse, Status>>;

    async fn watch_operation(
        &self,
        _request: Request<WatchOperationRequest>,
    ) -> Result<Response<Self::WatchOperationStream>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn list_findings(
        &self,
        _request: Request<ListFindingsRequest>,
    ) -> Result<Response<ListFindingsResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    type WatchStream = tokio_stream::Empty<Result<WatchResponse, Status>>;

    async fn watch(
        &self,
        _request: Request<WatchRequest>,
    ) -> Result<Response<Self::WatchStream>, Status> {
        Err(Status::unimplemented(""))
    }
}

impl ScriptedDaemon {
    pub fn with_version(version: &str) -> Self {
        Self::answering(Ok(GetInfoResponse {
            version: version.to_owned(),
            api_version: "v1".to_owned(),
            ..GetInfoResponse::default()
        }))
    }

    pub fn answering(answer: Result<GetInfoResponse, Status>) -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let listener = {
            let _inside = runtime.enter();
            tokio::net::UnixListener::bind(dir.path().join("daemon.sock")).expect("a socket")
        };
        runtime.spawn(
            tonic::transport::Server::builder()
                .add_service(DaemonServiceServer::new(Script(answer)))
                .serve_with_incoming(UnixListenerStream::new(listener)),
        );
        Self {
            dir,
            _runtime: runtime,
        }
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.path().join("daemon.sock")
    }
}
