//! `fartlek.metrics.v1`.

use fartlek_api::metrics::v1 as api;
use fartlek_api::metrics::v1::metrics_service_server::MetricsService;
use fartlek_core::metrics::Listen;
use tonic::{Request, Response, Status};

use super::{Metrics, Now};
use crate::accounts::to_the_end;
use crate::api::requested_by;

/// What clients can ask of metrics.
pub struct Service(pub Metrics);

#[tonic::async_trait]
impl MetricsService for Service {
    async fn get_metrics(
        &self,
        _request: Request<api::GetMetricsRequest>,
    ) -> Result<Response<api::GetMetricsResponse>, Status> {
        Ok(Response::new(api::GetMetricsResponse {
            metrics: Some(to_api(self.0.now())),
        }))
    }

    async fn turn_metrics_on(
        &self,
        request: Request<api::TurnMetricsOnRequest>,
    ) -> Result<Response<api::TurnMetricsOnResponse>, Status> {
        let requested_by = requested_by(&request);
        let api::TurnMetricsOnRequest { listen, dry_run } = request.into_inner();
        let metrics = self.0.clone();
        let turned = to_the_end(async move {
            let requested_by = requested_by?;
            let (now, changed) = metrics.turn_on(&listen, dry_run).await?;
            if changed && !dry_run {
                tracing::info!(
                    uid = requested_by.uid,
                    user = requested_by.name,
                    "Metrics were turned on."
                );
            }
            Ok((now, changed))
        });
        let turned = turned.await;
        let (now, changed) = turned.map_err(|problem| problem.status("turn metrics on"))?;
        Ok(Response::new(api::TurnMetricsOnResponse {
            metrics: Some(to_api(now)),
            changed,
        }))
    }

    async fn turn_metrics_off(
        &self,
        request: Request<api::TurnMetricsOffRequest>,
    ) -> Result<Response<api::TurnMetricsOffResponse>, Status> {
        let requested_by = requested_by(&request);
        let dry_run = request.into_inner().dry_run;
        let metrics = self.0.clone();
        let turned = to_the_end(async move {
            let requested_by = requested_by?;
            let changed = metrics.turn_off(dry_run).await?;
            if changed && !dry_run {
                tracing::info!(
                    uid = requested_by.uid,
                    user = requested_by.name,
                    "Metrics were turned off."
                );
            }
            Ok(changed)
        });
        let turned = turned.await;
        let changed = turned.map_err(|problem| problem.status("turn metrics off"))?;
        Ok(Response::new(api::TurnMetricsOffResponse { changed }))
    }
}

fn to_api(now: Now) -> api::Metrics {
    let (listening, why_not) = match now.listening {
        Some(Ok(address)) => (address.to_string(), String::new()),
        Some(Err(why)) => (String::new(), why),
        None => (String::new(), String::new()),
    };
    api::Metrics {
        reachable_by_others: now.listen.is_some_and(Listen::is_reachable_by_others),
        listen: now
            .listen
            .map_or_else(String::new, |listen| listen.to_string()),
        listening,
        why_not,
    }
}
