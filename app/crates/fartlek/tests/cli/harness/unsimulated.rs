//! A simulated daemon that does not say that it is one.

use std::convert::Infallible;
use std::path::PathBuf;
use std::task::{Context, Poll};

use fartlek_api::accounts::v1::accounts_service_server::AccountsServiceServer;
use fartlek_api::daemon::v1::GetInfoRequest;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::daemon_service_server::DaemonServiceServer;
use fartlek_api::metrics::v1::metrics_service_server::MetricsServiceServer;
use fartlek_api::runners::v1::runners_service_server::RunnersServiceServer;
use fartlek_api::storage::v1::storage_service_server::StorageServiceServer;
use tempfile::TempDir;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::body::Body;
use tonic::codegen::{BoxFuture, Service, http};
use tonic::server::NamedService;
use tonic::transport::{Channel, Server};

use super::SimulatedDaemon;
use super::scripted::Script;

/// Stands in front of a simulated daemon and passes everything on, except that `GetInfo` says that
/// the daemon is a real one. So a command looks for the person's own token, as it does on a real
/// machine, and everything it has done happens on the pretend one.
///
/// Such a command would also go to the real GitHub. Prepare it with `DotCom::command`, for which
/// github.com is a pretend one.
pub struct UnsimulatedDaemon {
    dir: TempDir,
    _runtime: tokio::runtime::Runtime,
}

/// The calls of the service `S`.
struct PassedOn<S> {
    daemon: Channel,
    info: DaemonServiceServer<Script>,
    service: std::marker::PhantomData<fn() -> S>,
}

impl<S> Clone for PassedOn<S> {
    fn clone(&self) -> Self {
        Self::new(&self.daemon, &self.info)
    }
}

impl<S> PassedOn<S> {
    fn new(daemon: &Channel, info: &DaemonServiceServer<Script>) -> Self {
        Self {
            daemon: daemon.clone(),
            info: info.clone(),
            service: std::marker::PhantomData,
        }
    }
}

impl<S: NamedService> NamedService for PassedOn<S> {
    const NAME: &'static str = S::NAME;
}

impl<S> Service<http::Request<Body>> for PassedOn<S> {
    type Response = http::Response<Body>;
    type Error = Infallible;
    type Future = BoxFuture<Self::Response, Self::Error>;

    fn poll_ready(&mut self, _context: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        Poll::Ready(Ok(()))
    }

    fn call(&mut self, request: http::Request<Body>) -> Self::Future {
        if request.uri().path().ends_with("/GetInfo") {
            return self.info.call(request);
        }
        let mut daemon = self.daemon.clone();
        Box::pin(async move {
            std::future::poll_fn(|context| daemon.poll_ready(context))
                .await
                .expect("the daemon");
            Ok(daemon.call(request).await.expect("an answer"))
        })
    }
}

impl UnsimulatedDaemon {
    pub fn in_front_of(daemon: &SimulatedDaemon) -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let (listener, channel, info) = runtime.block_on(async {
            let channel = daemon.connect().await;
            let mut client = DaemonServiceClient::new(channel.clone());
            let info = client.get_info(GetInfoRequest {}).await;
            let mut info = info.expect("an answer").into_inner();
            assert!(info.simulated);
            info.simulated = false;
            let listener = tokio::net::UnixListener::bind(dir.path().join("daemon.sock"));
            (listener.expect("a socket"), channel, info)
        });
        let info = DaemonServiceServer::new(Script(Ok(info)));
        runtime.spawn(
            Server::builder()
                .add_service(PassedOn::<DaemonServiceServer<()>>::new(&channel, &info))
                .add_service(PassedOn::<AccountsServiceServer<()>>::new(&channel, &info))
                .add_service(PassedOn::<MetricsServiceServer<()>>::new(&channel, &info))
                .add_service(PassedOn::<RunnersServiceServer<()>>::new(&channel, &info))
                .add_service(PassedOn::<StorageServiceServer<()>>::new(&channel, &info))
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
