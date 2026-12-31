//! Who is served, over a real socket and with real peer credentials.

use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

use fartlek_api::daemon::v1::GetInfoRequest;
use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_daemon::{Daemon, Error, Stopped};
use fartlek_platform::ProcessIds;
use fartlek_platform::fake::FakePlatform;
use tempfile::TempDir;
use tokio::sync::oneshot;
use tonic::codegen::http::uri::PathAndQuery;
use tonic::{Code, Request, Status};

/// Root is always served, so a test of refusals cannot run as root. When it does, this runs
/// it again as an ordinary user and returns false. `65534` is `nobody`.
fn is_ordinary_user(test: &str) -> bool {
    if !ProcessIds::current().is_root() {
        return true;
    }
    let status = Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", test, "--nocapture"])
        .uid(65534)
        .gid(65534)
        .status()
        .expect("the test again");
    assert!(status.success(), "{test} failed as an ordinary user");
    false
}

struct Running {
    dir: TempDir,
    stop: oneshot::Sender<()>,
    daemon: tokio::task::JoinHandle<Result<Stopped, Error>>,
}

async fn start(prepare: impl FnOnce(&FakePlatform)) -> Running {
    let dir = tempfile::tempdir().expect("a directory");
    let fake = FakePlatform::new(dir.path()).expect("a machine");
    fake.set_control_gid(ProcessIds::current().gid);
    prepare(&fake);
    let daemon = Daemon::start(fake.platform(), Some(fake.clone()))
        .await
        .expect("a daemon");
    let (stop, stopped) = oneshot::channel::<()>();
    let daemon = tokio::spawn(daemon.serve(async {
        let _ = stopped.await;
    }));
    Running { dir, stop, daemon }
}

impl Running {
    async fn channel(&self) -> tonic::transport::Channel {
        let socket = self.dir.path().join("daemon.sock");
        fartlek_api::connect(&socket).await.expect("a connection")
    }

    async fn stop(self) {
        self.stop.send(()).expect("a running daemon");
        self.daemon.await.expect("no panic").expect("a clean stop");
    }
}

fn assert_refused(status: &Status) {
    assert_eq!(status.code(), Code::PermissionDenied);
    assert_eq!(status.message(), "");
    assert!(status.details().is_empty());
    let sent = status.metadata().clone().into_headers();
    let unexpected: Vec<_> = sent
        .keys()
        .filter(|name| !["content-type", "date"].contains(&name.as_str()))
        .collect();
    assert!(unexpected.is_empty(), "{unexpected:?}");
}

#[tokio::test]
async fn dmn_22_a_caller_outside_the_control_group_is_refused() {
    if !is_ordinary_user("dmn_22_a_caller_outside_the_control_group_is_refused") {
        return;
    }
    let me = ProcessIds::current();
    // Once as a user the machine does not know, and once as an administrator it does.
    for known in [false, true] {
        let running = start(|fake| {
            if known {
                let mut user = fake.add_user("runner");
                user.uid = me.uid;
                user.administrator = true;
                fake.put_user(user);
            }
        })
        .await;
        let channel = running.channel().await;

        // Saying that you are root does not make you root.
        let mut request = Request::new(GetInfoRequest {});
        for key in ["uid", "x-uid", "authorization", "x-forwarded-user"] {
            request.metadata_mut().insert(key, "0".parse().unwrap());
        }
        let mut client = DaemonServiceClient::new(channel.clone());
        assert_refused(&client.get_info(request).await.unwrap_err());

        // Nor does the refusal tell apart what exists from what does not.
        let mut raw = tonic::client::Grpc::new(channel);
        raw.ready().await.unwrap();
        let nowhere = PathAndQuery::from_static("/fartlek.nothing.v1.Nothing/Get");
        let codec = tonic_prost::ProstCodec::<GetInfoRequest, GetInfoRequest>::new();
        let answer = raw
            .unary(Request::new(GetInfoRequest {}), nowhere, codec)
            .await;
        assert_refused(&answer.unwrap_err());

        running.stop().await;
    }
}

#[tokio::test]
async fn dmn_22_a_member_of_the_control_group_is_served() {
    if !is_ordinary_user("dmn_22_a_member_of_the_control_group_is_served") {
        return;
    }
    let running = start(FakePlatform::add_person_running_this).await;

    let mut client = DaemonServiceClient::new(running.channel().await);
    client.get_info(GetInfoRequest {}).await.unwrap();

    running.stop().await;
}

#[tokio::test]
async fn dmn_3_without_root_nothing_is_created_outside_simulation() {
    if !is_ordinary_user("dmn_3_without_root_nothing_is_created_outside_simulation") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let fake = FakePlatform::new(dir.path()).unwrap();

    let result = Daemon::start(fake.platform(), None).await;

    assert!(matches!(result, Err(Error::NotRoot)));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn dmn_1_a_client_that_stays_connected_does_not_keep_the_daemon_alive() {
    let running = start(FakePlatform::add_person_running_this).await;
    // One that speaks the protocol and one that never says anything.
    let mut client = DaemonServiceClient::new(running.channel().await);
    client.get_info(GetInfoRequest {}).await.unwrap();
    let silent = UnixStream::connect(running.dir.path().join("daemon.sock")).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let asked = Instant::now();
    running.stop().await;
    assert!(asked.elapsed() < Duration::from_secs(8));

    drop((client, silent));
}
