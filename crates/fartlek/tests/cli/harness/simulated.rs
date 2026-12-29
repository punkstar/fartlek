use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use fartlek_api::runners::v1::Runner;
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
use fartlek_api::simulation::v1::{AddPretendRunnerRequest, GithubFault, SetGithubFaultRequest};
use rustix::process::Signal;
use tempfile::TempDir;
use tonic::Status;
use tonic::transport::Channel;

use super::{Fartlek, Running, Shown, fartlek};

/// `fartlek daemon run --simulate`, in a process of its own. It is killed when this is
/// dropped.
pub struct SimulatedDaemon {
    running: Running,
    dir: PathBuf,
    /// Last, so that it is deleted once the daemon has gone.
    own_dir: Option<TempDir>,
}

/// How a daemon ended, and everything it said.
pub struct Ended {
    pub status: ExitStatus,
    pub stdout: String,
    pub log: String,
}

impl SimulatedDaemon {
    /// Starts one in a temporary directory of its own. It has no runners.
    pub fn start() -> Self {
        Self::start_in_own_dir(&["--empty"])
    }

    /// The same, with the runners that a new pretend machine has.
    pub fn start_with_runners() -> Self {
        Self::start_in_own_dir(&[])
    }

    fn start_in_own_dir(more: &[&str]) -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let mut daemon = Self::start_with(dir.path(), more);
        daemon.own_dir = Some(dir);
        daemon
    }

    /// Starts one in a directory that outlives it, so that another can go on there.
    /// It has no runners unless the directory does.
    pub fn start_in(dir: &Path) -> Self {
        Self::start_with(dir, &["--empty"])
    }

    /// Starts one in a directory, with these arguments and no others.
    pub fn start_with(dir: &Path, more: &[&str]) -> Self {
        let dir_name = dir.to_str().expect("a path that is text");
        let command = ["daemon", "run", "--simulate", "--dir", dir_name];
        Self::listening(fartlek(&[&command[..], more].concat()), |_| dir.to_owned())
    }

    /// Starts one that makes its own directory, inside `parent`.
    pub fn start_without_dir(parent: &Path) -> Self {
        Self::start_without_dir_as(fartlek(&["daemon", "run", "--simulate"]), parent)
    }

    /// The same, with the command that starts it prepared by the test.
    pub fn start_without_dir_as(command: Fartlek, parent: &Path) -> Self {
        let command = command.env("TMPDIR", parent.to_str().expect("a path that is text"));
        Self::listening(command, |stdout| {
            let named = stdout.lines().next().expect("a line");
            let (_, dir) = named.split_once(" is running in ").expect("a directory");
            dir.into()
        })
    }

    fn listening(command: Fartlek, dir: impl FnOnce(&str) -> PathBuf) -> Self {
        let running = command.spawn();
        running.stderr.wait_for("The daemon is listening.");
        Self {
            dir: dir(&running.stdout.so_far()),
            running,
            own_dir: None,
        }
    }

    /// Runs a command on this daemon. This is what most tests need.
    pub fn run(&self, args: &[&str]) -> Shown {
        self.command(args).run()
    }

    /// Prepares a command on this daemon, for a test that needs a terminal, an environment or
    /// a Ctrl-C.
    pub fn command(&self, args: &[&str]) -> Fartlek {
        fartlek(args).socket(&self.socket())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.join("daemon.sock")
    }

    pub fn pid(&self) -> u32 {
        self.running.process.0.id()
    }

    /// Its log so far.
    pub fn log(&self) -> String {
        self.running.stderr.so_far()
    }

    /// What it printed on standard output so far.
    pub fn stdout(&self) -> String {
        self.running.stdout.so_far()
    }

    /// Connects to it without the CLI. Give the channel to a generated client's `new`.
    pub async fn connect(&self) -> Channel {
        let channel = fartlek_api::connect(&self.socket()).await;
        channel.expect("a connection")
    }

    /// Makes a call to its fake GitHub go wrong every time, such as `"GET /user"`.
    pub async fn break_github(&self, call: &str, fault: GithubFault) {
        let request = SetGithubFaultRequest {
            call: call.to_owned(),
            fault: fault.into(),
            slow_milliseconds: 0,
            always: true,
        };
        let mut client = SimulationServiceClient::new(self.connect().await);
        client.set_github_fault(request).await.expect("a fault set");
    }

    /// Records a runner, which does nothing. Returns it as the daemon has it.
    pub async fn add_runner(&self, request: AddPretendRunnerRequest) -> Result<Runner, Status> {
        let mut client = SimulationServiceClient::new(self.connect().await);
        let answer = client.add_pretend_runner(request).await?;
        Ok(answer.into_inner().runner.expect("the runner"))
    }

    /// Ends it as a power cut would: it gets to do nothing more.
    pub fn kill(self) -> Ended {
        self.end(Signal::KILL)
    }

    /// Sends it a signal and waits for its end.
    pub fn end(self, signal: Signal) -> Ended {
        self.running.signal(signal);
        let (status, stdout, log) = self.running.wait();
        Ended {
            status,
            stdout,
            log,
        }
    }
}
