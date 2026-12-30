//! Operations, on a simulated daemon in a process of its own that can really be killed.

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use fartlek_api::daemon::v1::daemon_service_client::DaemonServiceClient;
use fartlek_api::daemon::v1::{
    Error, GetInfoRequest, Operation, OperationState, Reason, Secret, StepState,
    WatchOperationRequest, WatchOperationResponse, WatchRequest, WatchResponse,
    watch_response::Event,
};
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
use fartlek_api::simulation::v1::{Hold, Moment, StartPretendOperationRequest};
use rustix::process::{Pid, Signal, kill_process};
use tempfile::TempDir;
use tonic::transport::Channel;
use tonic::{Code, Status, Streaming};

const SECRET: &str = "ghs_not_a_real_token";
const STEPS: [&str; 4] = ["prepare", "register", "configure", "finish"];

struct Daemon {
    process: Child,
    channel: Channel,
}

impl Daemon {
    async fn start(dir: &TempDir) -> Self {
        let log = dir.path().join("log");
        let log = File::options()
            .create(true)
            .append(true)
            .open(log)
            .expect("a log");
        let mut process = Command::new(env!("CARGO_BIN_EXE_fartlek"))
            .args(["daemon", "run", "--simulate", "--dir"])
            .arg(dir.path())
            .stderr(log)
            .stdout(Stdio::null())
            .spawn()
            .expect("a daemon");
        let channel = loop {
            // The socket may still be the one that a killed daemon left.
            match fartlek_api::connect(&dir.path().join("daemon.sock")).await {
                Ok(channel) => break channel,
                Err(_) => assert!(
                    process.try_wait().expect("a process").is_none(),
                    "it stopped"
                ),
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        };
        Self { process, channel }
    }

    /// Ends it as a power cut would: it gets to do nothing more.
    fn kill(mut self) {
        self.process.kill().expect("a process");
        self.process.wait().expect("an exit");
    }

    fn stop(mut self) {
        kill_process(Pid::from_child(&self.process), Signal::TERM).expect("a signal");
        assert!(self.process.wait().expect("an exit").success());
    }

    async fn pretend(&self, request: StartPretendOperationRequest) -> Result<u64, Status> {
        let mut client = SimulationServiceClient::new(self.channel.clone());
        let answer = client.start_pretend_operation(request).await?;
        Ok(answer.into_inner().operation_id)
    }

    async fn watch(&self, operation_id: u64) -> Streaming<WatchOperationResponse> {
        let request = WatchOperationRequest { operation_id };
        let mut client = DaemonServiceClient::new(self.channel.clone());
        client
            .watch_operation(request)
            .await
            .expect("a stream")
            .into_inner()
    }

    async fn watch_all(&self) -> Streaming<WatchResponse> {
        let mut client = DaemonServiceClient::new(self.channel.clone());
        let stream = client.watch(WatchRequest {}).await;
        stream.expect("a stream").into_inner()
    }

    /// Every answer about an operation, to its end.
    async fn follow(&self, id: u64) -> Vec<Operation> {
        let mut stream = self.watch(id).await;
        let mut seen = vec![];
        while let Some(answer) = stream.message().await.expect("no error") {
            seen.push(answer.operation.expect("one"));
        }
        seen
    }

    async fn result(&self, id: u64) -> Operation {
        let ends = tokio::time::timeout(Duration::from_secs(20), self.follow(id));
        ends.await.expect("it is stuck").pop().expect("a result")
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

fn pretend(name: &str) -> StartPretendOperationRequest {
    StartPretendOperationRequest {
        name: name.to_owned(),
        ..Default::default()
    }
}

fn hold(step: &str, moment: Moment) -> Option<Hold> {
    Some(Hold {
        step: step.to_owned(),
        moment: moment.into(),
    })
}

fn effects(dir: &TempDir, name: &str) -> PathBuf {
    dir.path().join("state/pretend").join(name)
}

/// The steps whose effect is there.
fn done(dir: &TempDir, name: &str) -> Vec<&'static str> {
    let effects = effects(dir, name);
    let exists = |step: &&str| effects.join(format!("done-{step}")).exists();
    STEPS.into_iter().filter(exists).collect()
}

/// Waits until the operation has got to where it holds.
async fn held(dir: &TempDir, name: &str) {
    let given_up = Instant::now() + Duration::from_secs(20);
    let there = |entry: fs::DirEntry| entry.file_name().to_string_lossy().starts_with("held-");
    let mut waiting = true;
    while waiting {
        assert!(Instant::now() < given_up, "it never got there");
        tokio::time::sleep(Duration::from_millis(2)).await;
        let entries = fs::read_dir(effects(dir, name));
        waiting =
            !entries.is_ok_and(|mut entries| entries.any(|entry| there(entry.expect("a file"))));
    }
}

fn reason(status: &Status) -> Reason {
    Error::from_status(status).expect("a reason").reason()
}

async fn next_event(stream: &mut Streaming<WatchResponse>) -> Event {
    let answer = tokio::time::timeout(Duration::from_secs(20), stream.message()).await;
    let answer = answer.expect("nothing came").expect("no error");
    answer.expect("more").event.expect("one that is known")
}

/// Kills the daemon while an operation holds, starts another and returns how it ended.
async fn end_after_kill(dir: &TempDir, request: StartPretendOperationRequest) -> Operation {
    let name = request.name.clone();
    let daemon = Daemon::start(dir).await;
    let id = daemon.pretend(request).await.expect("a start");
    held(dir, &name).await;
    daemon.kill();

    let daemon = Daemon::start(dir).await;
    let result = daemon.result(id).await;
    // Whatever happened, the thing can be changed again.
    let again = daemon.pretend(pretend(&name)).await.expect("a start");
    assert_eq!(
        daemon.result(again).await.state(),
        OperationState::Succeeded
    );
    result
}

#[tokio::test]
async fn dmn_40_an_operation_is_followed_to_its_end() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(&dir).await;
    let request = StartPretendOperationRequest {
        step_milliseconds: 100,
        ..pretend("a")
    };
    let asked = Instant::now();
    let id = daemon.pretend(request).await.unwrap();
    assert!(asked.elapsed() < Duration::from_millis(400), "at once");

    let seen = daemon.follow(id).await;

    use StepState::{Done, Pending, Running};
    let states = |operation: &Operation| -> Vec<StepState> {
        operation.steps.iter().map(|step| step.state()).collect()
    };
    assert_eq!(
        seen.iter().map(states).collect::<Vec<_>>(),
        [
            [Running, Pending, Pending, Pending],
            [Done, Running, Pending, Pending],
            [Done, Done, Running, Pending],
            [Done, Done, Done, Running],
            [Done, Done, Done, Done],
        ]
    );
    let last = seen.last().unwrap();
    assert_eq!(last.state(), OperationState::Succeeded);
    assert!(last.finished_at.is_some());
    assert_eq!(last.error, None);
    assert_eq!(done(&dir, "a"), STEPS);
    // One that has finished can still be asked about, also after a restart.
    assert_eq!(daemon.follow(id).await, seen[4..]);
    daemon.stop();
    let daemon = Daemon::start(&dir).await;
    let kept = daemon.result(id).await;
    assert_eq!((kept.id, kept.state()), (id, OperationState::Succeeded));
}

#[tokio::test]
async fn dmn_23_an_operation_says_who_asked_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(&dir).await;
    let id = daemon.pretend(pretend("a")).await.unwrap();
    let requested_by = daemon.result(id).await.requested_by.unwrap();
    assert_eq!(requested_by.uid, rustix::process::geteuid().as_raw());
    assert!(!requested_by.name.is_empty());
}

#[tokio::test]
async fn dmn_41_a_second_operation_on_one_thing_is_refused_and_others_run() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(&dir).await;
    let request = StartPretendOperationRequest {
        hold: hold("register", Moment::Before),
        ..pretend("a")
    };
    let first = daemon.pretend(request).await.unwrap();

    let refused = daemon.pretend(pretend("a")).await.unwrap_err();
    assert_eq!(refused.code(), Code::FailedPrecondition);
    let error = Error::from_status(&refused).unwrap();
    assert_eq!(error.reason(), Reason::OperationInProgress);
    assert_eq!(error.operation_id, first);

    let other = daemon.pretend(pretend("b")).await.unwrap();
    assert_eq!(
        daemon.result(other).await.state(),
        OperationState::Succeeded
    );
}

#[tokio::test]
async fn dmn_34_reading_does_not_wait_for_a_change_in_progress() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(&dir).await;
    let request = StartPretendOperationRequest {
        hold: hold("prepare", Moment::Before),
        ..pretend("a")
    };
    let id = daemon.pretend(request).await.unwrap();
    held(&dir, "a").await;

    let reads = async {
        let mut client = DaemonServiceClient::new(daemon.channel.clone());
        client.get_info(GetInfoRequest {}).await.unwrap();
        let now = daemon.watch(id).await.message().await.unwrap().unwrap();
        assert_eq!(now.operation.unwrap().state(), OperationState::Running);
    };
    let reads = tokio::time::timeout(Duration::from_secs(2), reads);
    reads.await.expect("reading waited for the operation");
}

#[tokio::test]
async fn dmn_31_dmn_33_a_request_that_is_not_valid_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(&dir).await;

    let refused = daemon.pretend(pretend("../a")).await.unwrap_err();

    assert_eq!(refused.code(), Code::InvalidArgument);
    let error = Error::from_status(&refused).unwrap();
    assert_eq!(error.reason(), Reason::InvalidField);
    assert_eq!(error.field, "name");
    assert_eq!(
        refused.message(),
        "Could not start a pretend operation, because \"../a\" cannot be a name. Use 1 to 64 \
         lower-case letters, digits, `-`, `_` and `.`, starting with a letter or a digit."
    );
    assert!(!dir.path().join("state/pretend").exists());
    // It did not even use up a number.
    assert_eq!(daemon.pretend(pretend("a")).await.unwrap(), 1);

    let request = WatchOperationRequest { operation_id: 99 };
    let mut client = DaemonServiceClient::new(daemon.channel.clone());
    let refused = client.watch_operation(request).await.unwrap_err();
    assert_eq!(refused.code(), Code::NotFound);
    assert_eq!(reason(&refused), Reason::NoSuchOperation);
}

#[tokio::test]
async fn dmn_42_killed_at_any_step_the_operation_is_finished_by_the_next_daemon() {
    for step in STEPS {
        for moment in [Moment::Before, Moment::After] {
            let dir = tempfile::tempdir().unwrap();
            let request = StartPretendOperationRequest {
                hold: hold(step, moment),
                ..pretend("a")
            };
            let result = end_after_kill(&dir, request).await;
            assert_eq!(
                result.state(),
                OperationState::Succeeded,
                "{step} {moment:?}"
            );
            assert_eq!(done(&dir, "a"), STEPS);
        }
    }
}

/// Runs an operation that fails at its last step, and kills the daemon while each step is
/// being undone.
#[tokio::test]
async fn dmn_42_killed_while_undoing_the_operation_is_undone_by_the_next_daemon() {
    for step in STEPS {
        for moment in [Moment::BeforeUndo, Moment::AfterUndo] {
            let dir = tempfile::tempdir().unwrap();
            let request = StartPretendOperationRequest {
                fail_at: "finish".to_owned(),
                hold: hold(step, moment),
                ..pretend("a")
            };
            let daemon = Daemon::start(&dir).await;
            let id = daemon.pretend(request).await.unwrap();
            held(&dir, "a").await;
            daemon.kill();

            let result = Daemon::start(&dir).await.result(id).await;

            assert_eq!(result.state(), OperationState::Failed, "{step} {moment:?}");
            assert_eq!(result.failed_step, "finish");
            assert_eq!(result.error.unwrap().reason(), Reason::StepFailed);
            assert_eq!(done(&dir, "a"), [""; 0], "{step} {moment:?}");
        }
    }
}

#[tokio::test]
async fn dmn_43_an_operation_that_lost_its_secret_is_undone_and_says_to_run_it_again() {
    for (step, needed) in [
        ("prepare", true),
        ("register", true),
        ("configure", false),
        ("finish", false),
    ] {
        for moment in [Moment::Before, Moment::After] {
            let dir = tempfile::tempdir().unwrap();
            let request = StartPretendOperationRequest {
                hold: hold(step, moment),
                secret: Some(Secret {
                    value: SECRET.to_owned(),
                }),
                ..pretend("a")
            };
            let daemon = Daemon::start(&dir).await;
            let id = daemon.pretend(request).await.unwrap();
            held(&dir, "a").await;
            daemon.kill();

            let result = Daemon::start(&dir).await.result(id).await;

            if needed {
                assert_eq!(result.state(), OperationState::Failed, "{step} {moment:?}");
                let error = result.error.unwrap();
                assert_eq!(error.reason(), Reason::SecretLost);
                assert_eq!(error.next, "Run the command again.");
                assert_eq!(done(&dir, "a"), [""; 0]);
            } else {
                assert_eq!(
                    result.state(),
                    OperationState::Succeeded,
                    "{step} {moment:?}"
                );
                assert_eq!(done(&dir, "a"), STEPS);
            }
        }
    }
}

/// Every file under a directory, and what is in it.
fn files_in(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut found = vec![];
    for entry in fs::read_dir(dir).expect("a directory") {
        let entry = entry.expect("a file");
        if entry.file_type().expect("a type").is_dir() {
            found.extend(files_in(&entry.path()));
        } else if entry.file_type().expect("a type").is_file() {
            found.push((entry.path(), fs::read(entry.path()).expect("its content")));
        }
    }
    found
}

/// Looks for the secret in everything the daemon writes or says: the store and the log, while
/// the operation holds the secret and after, and every answer and error.
#[tokio::test]
async fn dmn_35_a_secret_is_in_no_file_no_log_and_no_error() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(&dir).await;
    let with_secret = |name: &str| StartPretendOperationRequest {
        secret: Some(Secret {
            value: SECRET.to_owned(),
        }),
        ..pretend(name)
    };
    let not_written = |when: &str| {
        let files = files_in(dir.path());
        assert!(files.iter().any(|(path, _)| path.ends_with("log")));
        assert!(files.iter().any(|(path, _)| path.ends_with("store.db-wal")));
        for (path, content) in files {
            let found = content
                .windows(SECRET.len())
                .any(|w| w == SECRET.as_bytes());
            assert!(!found, "{when}, it is in {path:?}");
        }
    };

    // The step fails with a message that repeats the secret it was given.
    let fails = StartPretendOperationRequest {
        fail_at: "register".to_owned(),
        ..with_secret("fails")
    };
    let id = daemon.pretend(fails).await.unwrap();
    let answers = format!("{:?}", daemon.follow(id).await);
    assert!(answers.contains("it was given [secret]"), "{answers}");
    assert!(!answers.contains(SECRET), "{answers}");

    let holds = StartPretendOperationRequest {
        hold: hold("register", Moment::Before),
        ..with_secret("holds")
    };
    daemon.pretend(holds.clone()).await.unwrap();
    held(&dir, "holds").await;
    not_written("while it is needed");

    let invalid = StartPretendOperationRequest {
        fail_at: "nothing".to_owned(),
        ..with_secret("invalid")
    };
    for refused in [holds, invalid] {
        let refused = daemon.pretend(refused).await.unwrap_err();
        assert!(!format!("{refused:?}").contains(SECRET), "{refused:?}");
    }

    daemon.kill();
    let daemon = Daemon::start(&dir).await;
    let again = daemon.pretend(with_secret("again")).await.unwrap();
    daemon.result(again).await;
    not_written("after a restart");
}

#[tokio::test]
async fn a_daemon_that_stops_ends_what_is_watched_and_the_next_one_goes_on() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(&dir).await;
    let request = StartPretendOperationRequest {
        hold: hold("configure", Moment::After),
        ..pretend("a")
    };
    let id = daemon.pretend(request).await.unwrap();
    held(&dir, "a").await;
    let mut stream = daemon.watch(id).await;
    stream.message().await.unwrap().unwrap();

    let asked = Instant::now();
    let stopped = tokio::task::spawn_blocking(|| daemon.stop());
    let end = stream.message().await.unwrap_err();
    stopped.await.unwrap();

    assert_eq!(reason(&end), Reason::DaemonStopping);
    assert!(
        asked.elapsed() < Duration::from_secs(3),
        "stopping waited for the one who was watching"
    );
    let result = Daemon::start(&dir).await.result(id).await;
    assert_eq!(result.state(), OperationState::Succeeded);
}

#[tokio::test]
async fn dmn_50_watching_gives_how_things_are_and_then_every_change() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(&dir).await;
    let finished = daemon.pretend(pretend("a")).await.unwrap();
    let finished = daemon.result(finished).await;
    let request = StartPretendOperationRequest {
        hold: hold("register", Moment::Before),
        ..pretend("b")
    };
    let holding = daemon.pretend(request).await.unwrap();
    held(&dir, "b").await;

    let mut stream = daemon.watch_all().await;

    assert_eq!(next_event(&mut stream).await, Event::Operation(finished));
    let Event::Operation(now) = next_event(&mut stream).await else {
        panic!("the operation in progress is missing");
    };
    assert_eq!((now.id, now.state()), (holding, OperationState::Running));
    let complete = next_event(&mut stream).await;
    assert!(matches!(complete, Event::SnapshotComplete(_)));

    let new = daemon.pretend(pretend("c")).await.unwrap();
    let expected = daemon.follow(new).await.pop().unwrap();
    let mut changes = 0;
    loop {
        let Event::Operation(now) = next_event(&mut stream).await else {
            panic!("only operations change here");
        };
        assert_eq!(now.id, new);
        changes += 1;
        if now.state() != OperationState::Running {
            assert_eq!(now, expected);
            break;
        }
    }
    assert_eq!(changes, 5, "one for its start and one for each step");
}

/// A client that asks to watch and then does not read. It stays connected: only the stream
/// is not read.
#[tokio::test]
async fn dmn_51_a_client_that_stops_reading_is_disconnected_and_nobody_else_notices() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = Daemon::start(&dir).await;
    let socket = dir.path().join("daemon.sock");
    let slow = tonic::transport::Endpoint::from_shared(format!("unix://{}", socket.display()))
        .unwrap()
        // Little fits on the way, so that it falls behind sooner.
        .initial_stream_window_size(1024)
        .connect()
        .await
        .unwrap();
    let mut slow = DaemonServiceClient::new(slow);
    let mut unread = slow.watch(WatchRequest {}).await.unwrap().into_inner();
    let mut quick = daemon.watch_all().await;
    let log = || fs::read_to_string(dir.path().join("log")).unwrap();

    let given_up = Instant::now() + Duration::from_secs(90);
    let mut last = 0;
    while !log().contains("Disconnected a client that stopped reading.") {
        assert!(Instant::now() < given_up, "it is still connected");
        let asked = Instant::now();
        for name in ["a", "b", "c", "d"] {
            last = daemon.pretend(pretend(name)).await.unwrap();
        }
        assert!(asked.elapsed() < Duration::from_secs(5), "it held us up");
        // The one that reads sees everything.
        let mut ended = 0;
        while ended < 4 {
            if let Event::Operation(now) = next_event(&mut quick).await
                && now.state() == OperationState::Succeeded
            {
                ended += 1;
            }
        }
    }

    // What was on its way still arrives, and then the connection is gone.
    let end = loop {
        match unread.message().await {
            Ok(message) => assert!(message.is_some(), "it ended as if all were well"),
            Err(end) => break end,
        }
    };
    assert_ne!(end.code(), Code::Ok);
    // It can connect again and gets how things are now.
    let mut again = slow.watch(WatchRequest {}).await.unwrap().into_inner();
    let mut newest = 0;
    while let Event::Operation(now) = next_event(&mut again).await {
        newest = now.id;
    }
    assert_eq!(newest, last);
}
