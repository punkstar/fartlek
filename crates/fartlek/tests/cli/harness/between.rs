//! Something between a command and its daemon, which passes on what either says. With it a test
//! decides when a call arrives, and not the machine.

use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::Request;
use axum::response::Response;
use tempfile::TempDir;
use tokio::sync::Barrier;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::Status;
use tonic::codegen::Service;
use tonic::service::Routes;

use super::SimulatedDaemon;

pub struct Between {
    dir: TempDir,
    _runtime: tokio::runtime::Runtime,
}

/// What it does with the calls that a test is about.
#[derive(Clone)]
enum Does {
    /// Passes them on once this many are there.
    Gathers(Arc<Barrier>),
    /// Answers them as a daemon does that does not know them.
    KnowsNone,
}

impl Between {
    /// Holds each of these calls until this many have been made. Then all of them reach the daemon,
    /// and nobody who made one has seen what another does.
    pub fn gathering(daemon: &SimulatedDaemon, call: &'static str, count: usize) -> Self {
        let barrier = Arc::new(Barrier::new(count));
        Self::start(daemon, vec![call], Does::Gathers(barrier))
    }

    /// Makes the daemon look like one that is older than these calls.
    pub fn without(daemon: &SimulatedDaemon, calls: &[&'static str]) -> Self {
        Self::start(daemon, calls.to_vec(), Does::KnowsNone)
    }

    fn start(daemon: &SimulatedDaemon, calls: Vec<&'static str>, does: Does) -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let listener = {
            let _inside = runtime.enter();
            tokio::net::UnixListener::bind(dir.path().join("daemon.sock")).expect("a socket")
        };
        let behind = daemon.socket();
        let pass_on = move |request: Request| {
            let (does, behind) = (does.clone(), behind.clone());
            let path = request.uri().path();
            let is_meant = calls.iter().any(|call| path.ends_with(&format!("/{call}")));
            async move {
                match does {
                    Does::KnowsNone if is_meant => {
                        return Status::unimplemented("").into_http::<Body>();
                    }
                    Does::Gathers(barrier) if is_meant => _ = barrier.wait().await,
                    _ => {}
                }
                let mut daemon = fartlek_api::connect(&behind).await.expect("the daemon");
                std::future::poll_fn(|context| daemon.poll_ready(context))
                    .await
                    .expect("a daemon that is ready");
                let answer = daemon.call(request.map(tonic::body::Body::new)).await;
                let answer: Response<tonic::body::Body> = answer.expect("its answer");
                answer.map(Body::new)
            }
        };
        let routes = Routes::from(Router::new().fallback(pass_on));
        runtime.spawn(
            tonic::transport::Server::builder()
                .add_routes(routes)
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
