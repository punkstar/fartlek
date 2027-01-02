//! The generated client and server agree with each other, without a socket between them.

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::daemon_service_server::{DaemonService, DaemonServiceServer};
use fartlek_api::daemon::v1::{
    AcceptFindingRequest, AcceptFindingResponse, GetInfoRequest, GetInfoResponse,
    ListFindingsRequest, ListFindingsResponse, Platform, TakeBackAcceptanceRequest,
    TakeBackAcceptanceResponse, WatchOperationRequest, WatchOperationResponse, WatchRequest,
    WatchResponse,
};
use prost_types::Timestamp;
use tokio_stream::Empty;
use tonic::{Request, Response, Status};

struct Daemon(GetInfoResponse);

#[tonic::async_trait]
impl DaemonService for Daemon {
    async fn get_info(
        &self,
        _request: Request<GetInfoRequest>,
    ) -> Result<Response<GetInfoResponse>, Status> {
        Ok(Response::new(self.0.clone()))
    }

    type WatchOperationStream = Empty<Result<WatchOperationResponse, Status>>;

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

    async fn accept_finding(
        &self,
        _request: Request<AcceptFindingRequest>,
    ) -> Result<Response<AcceptFindingResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn take_back_acceptance(
        &self,
        _request: Request<TakeBackAcceptanceRequest>,
    ) -> Result<Response<TakeBackAcceptanceResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    type WatchStream = Empty<Result<WatchResponse, Status>>;

    async fn watch(
        &self,
        _request: Request<WatchRequest>,
    ) -> Result<Response<Self::WatchStream>, Status> {
        Err(Status::unimplemented(""))
    }
}

#[tokio::test]
async fn dmn_30_get_info_is_answered_over_grpc() {
    let info = GetInfoResponse {
        version: "0.1.0".to_owned(),
        api_version: "v1".to_owned(),
        platform: Platform::Macos.into(),
        simulated: true,
        started_at: Some(Timestamp {
            seconds: 1_800_000_000,
            nanos: 0,
        }),
        processor_cores: 8,
        memory: 24 << 30,
        has_translator: true,
    };
    let mut client = DaemonServiceClient::new(DaemonServiceServer::new(Daemon(info.clone())));

    let answer = client.get_info(GetInfoRequest {}).await.unwrap();

    assert_eq!(answer.into_inner(), info);
}
