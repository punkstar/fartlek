use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Mutex;

use fartlek_api::daemon::v1::daemon_service_server::{DaemonService, DaemonServiceServer};
use fartlek_api::daemon::v1::{
    AcceptFindingRequest, AcceptFindingResponse, GetInfoRequest, ListFindingsRequest,
    ListFindingsResponse, SnapshotComplete, TakeBackAcceptanceRequest, TakeBackAcceptanceResponse,
    WatchOperationRequest, WatchOperationResponse, WatchResponse,
};
use tokio::net::UnixListener;
use tokio::sync::{Notify, mpsc};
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
    /// An errand comes back when this says so.
    come_back: Rc<Notify>,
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

    async fn run_errand(&self, _daemon: &Reached, errand: &Errand) -> Result<Begun, Trouble> {
        self.come_back.notified().await;
        Ok(Begun::Operation(errand.number + 100))
    }

    async fn look_at_removal(
        &self,
        _daemon: &Reached,
        _runners: &[String],
    ) -> Result<Vec<Vec<String>>, Trouble> {
        Err(Trouble::default())
    }

    async fn look_at_repair(
        &self,
        _daemon: &Reached,
        _runners: &[String],
    ) -> Result<Vec<Vec<String>>, Trouble> {
        Err(Trouble::default())
    }

    async fn targets(&self, _daemon: &Reached) -> Result<Targets, Trouble> {
        Err(Trouble::default())
    }

    async fn check_target(&self, _daemon: &Reached, _target: &str) -> Result<Checked, Trouble> {
        Err(Trouble::default())
    }

    async fn token_page(
        &self,
        _daemon: &Reached,
        _repositories: &[String],
        _org: bool,
    ) -> Result<TokenPage, Trouble> {
        Err(Trouble::default())
    }

    async fn open(&self, _address: &str) -> bool {
        false
    }

    async fn check_machine(&self, _daemon: &Reached) -> Result<Findings, Trouble> {
        Ok(Findings::default())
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

/// With a daemon that keeps to the script.
async fn surroundings(script: VecDeque<Answers>) -> Surroundings {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let service = DaemonServiceServer::new(Script(Mutex::new(script)));
    let server = tonic::transport::Server::builder().add_service(service);
    tokio::spawn(server.serve_with_incoming(UnixListenerStream::new(listener)));
    Surroundings {
        channel: fartlek_api::connect(&socket).await.unwrap(),
        tried: Mutex::new(0),
        come_back: Rc::default(),
    }
}

/// Half of it may have happened, so that nobody but the errand can say how it ended.
#[tokio::test]
async fn tui_52_an_errand_comes_back_although_the_daemon_went_away() {
    let script = VecDeque::from([vec![everything(), ended(Reason::DaemonStopping)]]);
    let outside = surroundings(script).await;
    let come_back = outside.come_back.clone();
    let (tell, mut told) = mpsc::channel(1);
    let (_wish, wishes) = watch::channel(Wishes::default());
    let (_want, checkup) = watch::channel(Some(7));
    let wanted = Wanted { wishes, checkup };
    let (send, errands) = mpsc::unbounded_channel();
    let following = LocalSet::new();
    following.spawn_local(async move { follow(&outside, tell, wanted, errands).await });
    let mut is_sent = false;
    loop {
        match following.run_until(told.recv()).await.unwrap() {
            Message::Reached { .. } if !is_sent => {
                // More than are on their way at once.
                for number in 1..=6 {
                    let (runner, deed) = ("web".to_owned(), crate::Deed::Start);
                    let errand = Errand {
                        number,
                        runner,
                        deed,
                    };
                    send.send(errand).unwrap();
                }
                is_sent = true;
            }
            Message::Lost => break,
            Message::CameBack { .. } => panic!("it is still out"),
            _ => {}
        }
    }
    let mut back = vec![];
    while back.len() < 6 {
        come_back.notify_one();
        if let Message::CameBack { errand, answer } =
            following.run_until(told.recv()).await.unwrap()
        {
            assert_eq!(answer, Ok(Begun::Operation(errand + 100)));
            back.push(errand);
        }
    }
    back.sort_unstable();
    assert_eq!(back, [1, 2, 3, 4, 5, 6]);
}

#[tokio::test]
async fn dmn_51_tui_25_it_starts_over_when_it_fell_behind_and_looks_for_a_daemon_that_went() {
    let script = VecDeque::from([
        vec![everything(), ended(Reason::FellBehind)],
        vec![everything(), ended(Reason::DaemonStopping)],
    ]);
    let outside = surroundings(script).await;
    let (tell, mut told) = mpsc::channel(1);
    let following = LocalSet::new();
    let (_wish, wishes) = watch::channel(Wishes::default());
    let (_want, checkup) = watch::channel(Some(7));
    let wanted = Wanted { wishes, checkup };
    let (_send, errands) = mpsc::unbounded_channel();
    following.spawn_local(async move { follow(&outside, tell, wanted, errands).await });
    let mut heard = vec![];
    let (mut sign_ins, mut checkups) = (0, 0);
    while heard.len() < 8 {
        heard.push(match following.run_until(told.recv()).await.unwrap() {
            Message::Unreachable(trouble) => trouble.why,
            Message::SignIn(sign_in) => {
                assert_eq!(sign_in, SignIn::As("octocat".to_owned()));
                sign_ins += 1;
                continue;
            }
            Message::Found { turn, found } => {
                assert_eq!((turn, found), (7, Ok(Findings::default())));
                checkups += 1;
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
    // One that is wanted is run once for each daemon, and not again and again.
    assert!((1..=2).contains(&checkups), "{checkups}");
}
