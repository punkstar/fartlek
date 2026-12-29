use std::time::SystemTime;

use fartlek_api::API_VERSION;
use fartlek_api::daemon::v1::daemon_service_server::DaemonService;
use fartlek_api::daemon::v1::{GetInfoRequest, GetInfoResponse, Platform};
use fartlek_platform::OperatingSystem;
use tonic::{Request, Response, Status};

/// Answers for the daemon itself.
pub struct Info {
    pub simulated: bool,
    pub started_at: SystemTime,
}

#[tonic::async_trait]
impl DaemonService for Info {
    async fn get_info(
        &self,
        _request: Request<GetInfoRequest>,
    ) -> Result<Response<GetInfoResponse>, Status> {
        let platform = match OperatingSystem::CURRENT {
            OperatingSystem::MacOs => Platform::Macos,
            OperatingSystem::Linux => Platform::Linux,
        };
        Ok(Response::new(GetInfoResponse {
            version: env!("CARGO_PKG_VERSION").to_owned(),
            api_version: API_VERSION.to_owned(),
            platform: platform.into(),
            simulated: self.simulated,
            started_at: Some(self.started_at.into()),
        }))
    }
}
