use std::path::{Path, PathBuf};
use std::process::ExitStatus;

use fartlek_api::runners::v1::Runner;
use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
use fartlek_api::simulation::v1::{
    AddGithubRunnerRequest, AddPretendRunnerRequest, GithubFault, RemovePretendServiceRequest,
    RemovePretendUserRequest, SetGithubFaultRequest, SetPretendDesktopRulesRequest,
    SetPretendPaceRequest, SetPretendUserRequest, SetPretendVolumeConditionRequest,
    SetPretendVolumeRequest, TellPretendRunnerRequest, tell_pretend_runner_request::Order,
};
use fartlek_api::storage::v1::Volume;
use fartlek_github::GitHub;
use rustix::process::Signal;
use tempfile::TempDir;
use tonic::Status;
use tonic::transport::Channel;

use super::{Capture, Fartlek, LONGEST, Running, Shown, fartlek, read_log};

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

/// Waits for an answer, but not for ever.
async fn soon<T>(what: &str, answer: impl Future<Output = T>) -> T {
    let answer = tokio::time::timeout(LONGEST, answer).await;
    answer.unwrap_or_else(|_| panic!("waited for {what}"))
}

impl SimulatedDaemon {
    /// Starts one in a temporary directory of its own. It has no accounts and no runners.
    pub fn start() -> Self {
        Self::start_in_own_dir(&["--empty"])
    }

    /// The same, with the runners that a new pretend machine has.
    pub fn start_with_runners() -> Self {
        Self::start_in_own_dir(&[])
    }

    /// Starts one that has the account `ci` and no runners.
    pub fn start_with_account() -> Self {
        let daemon = Self::start();
        daemon.adopt_ci();
        daemon
    }

    /// Makes the user `ci` the account `ci`, which runners of tests use.
    pub fn adopt_ci(&self) {
        let shown = self.run(&["account", "adopt", "ci", "--user", "ci"]);
        assert_eq!(shown.code, 0, "{shown}");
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

    /// Starts one in a directory, with the command that starts it prepared by the test.
    pub fn start_as(command: Fartlek, dir: &Path) -> Self {
        Self::listening(command, |_| dir.to_owned())
    }

    /// Starts one that makes its own directory, inside `parent`.
    pub fn start_without_dir(parent: &Path) -> Self {
        Self::start_without_dir_as(fartlek(&["daemon", "run", "--simulate"]), parent)
    }

    /// The same, with the command that starts it prepared by the test.
    pub fn start_without_dir_as(command: Fartlek, parent: &Path) -> Self {
        let command = command.env("TMPDIR", parent.to_str().expect("a path that is text"));
        Self::listening(command, |stdout| {
            // The last thing it prints. It is read apart from the log, so it may come later.
            stdout.wait_for(" fartlek ls\n");
            let stdout = stdout.so_far();
            let named = stdout.lines().next().expect("a line");
            let (_, dir) = named.split_once(" is running in ").expect("a directory");
            dir.into()
        })
    }

    fn listening(command: Fartlek, dir: impl FnOnce(&Capture) -> PathBuf) -> Self {
        let running = command.spawn();
        running.stderr.wait_for("The daemon is listening.");
        Self {
            dir: dir(&running.stdout),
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

    /// Waits until its log has a line with this in it, and returns the whole line. The log comes
    /// through a pipe, so it may come later than the answer to the call that it is about.
    pub fn logged(&self, text: &str) -> String {
        self.running.stderr.wait_for_line(text)
    }

    /// What it printed on standard output so far.
    pub fn stdout(&self) -> String {
        self.running.stdout.so_far()
    }

    /// Connects to it without the CLI. Give the channel to a generated client's `new`.
    pub async fn connect(&self) -> Channel {
        let socket = self.socket();
        let channel = soon("the daemon to answer", fartlek_api::connect(&socket)).await;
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
        let set = soon("a fault to be set", client.set_github_fault(request));
        set.await.expect("a fault set");
    }

    /// Makes a call to its fake GitHub take this long every time.
    pub async fn slow_github(&self, call: &str, milliseconds: u32) {
        let request = SetGithubFaultRequest {
            call: call.to_owned(),
            fault: GithubFault::Slow.into(),
            slow_milliseconds: milliseconds,
            always: true,
        };
        let mut client = SimulationServiceClient::new(self.connect().await);
        let set = soon("a fault to be set", client.set_github_fault(request));
        set.await.expect("a fault set");
    }

    /// Gives its fake GitHub a runner that is on no machine here.
    pub async fn add_github_runner(&self, repository: &str, name: &str) {
        let request = AddGithubRunnerRequest {
            repository: repository.to_owned(),
            name: name.to_owned(),
        };
        let mut client = SimulationServiceClient::new(self.connect().await);
        client.add_github_runner(request).await.expect("a runner");
    }

    /// Its fake GitHub, as its clients use it.
    pub fn github(&self) -> GitHub {
        GitHub::fake(&self.dir.join("github.sock")).expect("a GitHub")
    }

    /// Makes a user on its machine, or changes one.
    pub async fn set_user(&self, name: &str, administrator: bool, in_control_group: bool) {
        let request = SetPretendUserRequest {
            name: name.to_owned(),
            administrator,
            in_control_group,
        };
        let mut client = SimulationServiceClient::new(self.connect().await);
        client.set_pretend_user(request).await.expect("a user set");
    }

    pub async fn remove_user(&self, name: &str) {
        let name = name.to_owned();
        let mut client = SimulationServiceClient::new(self.connect().await);
        let removed = client.remove_pretend_user(RemovePretendUserRequest { name });
        removed.await.expect("a user removed");
    }

    /// Changes what its machine says about UI tests and about who signs in after a restart.
    pub async fn set_desktop_rules(&self, rules: SetPretendDesktopRulesRequest) {
        let mut client = SimulationServiceClient::new(self.connect().await);
        let set = client.set_pretend_desktop_rules(rules);
        set.await.expect("rules set");
    }

    /// Removes a runner's service behind its back.
    pub async fn remove_service(&self, runner: &str) {
        let name = runner.to_owned();
        let mut client = SimulationServiceClient::new(self.connect().await);
        let removed = client.remove_pretend_service(RemovePretendServiceRequest { name });
        removed.await.expect("a service removed");
    }

    /// Makes its service manager wait this many milliseconds before it starts a runner again that
    /// has died, and before it kills one that does not stop.
    pub async fn set_pace(&self, restart_after: u32, stop_grace: u32) {
        let request = SetPretendPaceRequest {
            restart_after_milliseconds: Some(restart_after),
            stop_grace_milliseconds: Some(stop_grace),
        };
        let mut client = SimulationServiceClient::new(self.connect().await);
        client.set_pretend_pace(request).await.expect("a pace set");
    }

    /// Has a directory of its machine be on this volume. It forgets that when it stops.
    pub async fn set_volume(&self, volume: Volume) {
        let volume = Some(volume);
        let mut client = SimulationServiceClient::new(self.connect().await);
        let set = client.set_pretend_volume(SetPretendVolumeRequest { volume });
        set.await.expect("a volume set");
    }

    /// Changes what its machine says about volumes when storage is checked.
    pub async fn set_volume_condition(&self, condition: SetPretendVolumeConditionRequest) {
        let mut client = SimulationServiceClient::new(self.connect().await);
        let set = client.set_pretend_volume_condition(condition);
        set.await.expect("a condition set");
    }

    /// Unplugs the volume that its storage root is on, or plugs it in again. The daemon may not be done
    /// with every runner when this returns, so wait for the state that the test needs.
    pub fn plug(&self, to: &str) {
        let shown = self.run(&["pretend-volume", to]);
        assert_eq!(shown.code, 0, "{shown}");
    }

    /// Makes something happen to a runner that is running, and waits until it has.
    pub async fn tell(&self, runner: &str, order: Order) {
        let request = TellPretendRunnerRequest {
            name: runner.to_owned(),
            order: Some(order),
        };
        let mut client = SimulationServiceClient::new(self.connect().await);
        let told = client.tell_pretend_runner(request);
        soon("a runner to obey", told).await.expect("obeyed");
    }

    /// Everything that a runner has printed.
    pub fn runner_log(&self, runner: &str) -> String {
        read_log(&self.dir.join("state/data/logs").join(runner))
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
