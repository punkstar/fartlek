use std::collections::VecDeque;
use std::sync::Mutex;

use fartlek_api::daemon::v1::daemon_service_server::{DaemonService, DaemonServiceServer};
use fartlek_api::daemon::v1::{
    GetInfoRequest, ListFindingsRequest, ListFindingsResponse, SnapshotComplete,
    WatchOperationRequest, WatchOperationResponse, WatchResponse,
};
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tokio::task::LocalSet;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Code, Request, Response};

use super::*;

type Answers = Vec<Result<WatchResponse, Status>>;

/// A daemon that answers each call to `Watch` with what comes next, and then the way it was told to.
struct Script(Mutex<VecDeque<Answers>>);

#[tonic::async_trait]
impl DaemonService for Script {
    async fn get_info(
        &self,
        _request: Request<GetInfoRequest>,
    ) -> Result<Response<GetInfoResponse>, Status> {
        Err(Status::unimplemented(""))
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

    type WatchStream = tokio_stream::Iter<std::vec::IntoIter<Result<WatchResponse, Status>>>;

    async fn watch(
        &self,
        _request: Request<WatchRequest>,
    ) -> Result<Response<Self::WatchStream>, Status> {
        let next = self.0.lock().unwrap().pop_front();
        let next = next.ok_or_else(|| Status::unimplemented("the script is over"))?;
        Ok(Response::new(tokio_stream::iter(next)))
    }
}

/// Reaches the scripted daemon, except the first time.
struct Surroundings {
    channel: Channel,
    tried: Mutex<u32>,
}

#[tonic::async_trait(?Send)]
impl Outside for Surroundings {
    async fn reach(&self) -> Result<Reached, Trouble> {
        let mut tried = self.tried.lock().unwrap();
        *tried += 1;
        match *tried {
            1 => Err(trouble("it is not there yet")),
            _ => Ok(Reached {
                info: GetInfoResponse::default(),
                channel: self.channel.clone(),
                update: None,
            }),
        }
    }

    async fn sign_in(&self, _daemon: &Reached) -> SignIn {
        SignIn::As("octocat".to_owned())
    }

    fn explain(&self, _what: &str, status: &Status) -> Trouble {
        trouble(status.message())
    }
}

fn trouble(why: &str) -> Trouble {
    Trouble {
        why: why.to_owned(),
        ..Default::default()
    }
}

fn ended(reason: Reason) -> Result<WatchResponse, Status> {
    let error = Error {
        reason: reason.into(),
        ..Default::default()
    };
    Err(error.into_status(Code::Aborted))
}

fn everything() -> Result<WatchResponse, Status> {
    Ok(WatchResponse {
        event: Some(Event::SnapshotComplete(SnapshotComplete {})),
    })
}

#[tokio::test]
async fn dmn_51_tui_25_it_starts_over_when_it_fell_behind_and_looks_for_a_daemon_that_went() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let script = VecDeque::from([
        vec![everything(), ended(Reason::FellBehind)],
        vec![everything(), ended(Reason::DaemonStopping)],
    ]);
    let service = DaemonServiceServer::new(Script(Mutex::new(script)));
    let server = tonic::transport::Server::builder().add_service(service);
    tokio::spawn(server.serve_with_incoming(UnixListenerStream::new(listener)));

    let outside = Surroundings {
        channel: fartlek_api::connect(&socket).await.unwrap(),
        tried: Mutex::new(0),
    };
    let (tell, mut told) = mpsc::channel(1);
    let following = LocalSet::new();
    let (_wish, wishes) = watch::channel(Wishes::default());
    following.spawn_local(async move { follow(&outside, tell, wishes).await });
    let mut heard = vec![];
    let mut sign_ins = 0;
    while heard.len() < 8 {
        heard.push(match following.run_until(told.recv()).await.unwrap() {
            Message::Unreachable(trouble) => trouble.why,
            Message::SignIn(sign_in) => {
                assert_eq!(sign_in, SignIn::As("octocat".to_owned()));
                sign_ins += 1;
                continue;
            }
            Message::Reached { .. } => "reached".to_owned(),
            Message::Heard(_) => "everything".to_owned(),
            Message::FellBehind => "fell behind".to_owned(),
            Message::Lost => "lost".to_owned(),
            other => panic!("nobody did this: {other:?}"),
        });
    }
    assert_eq!(
        heard,
        [
            "it is not there yet",
            "reached",
            "everything",
            "fell behind",
            "everything",
            "lost",
            "reached",
            "the script is over",
        ]
    );
    // Each time it reached the daemon, because that may be another one.
    assert!((1..=2).contains(&sign_ins), "{sign_ins}");
}
