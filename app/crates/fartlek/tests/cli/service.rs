//! `fartlek daemon install`, `uninstall`, `status` and `restart`, on a pretend machine.

use std::fs::{self, OpenOptions, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use insta::assert_snapshot;
use rustix::process::{Pid, Signal, geteuid, kill_process, test_kill_process};
use serde_json::Value;
use tempfile::TempDir;

use crate::harness::{Fartlek, Shown, SimulatedDaemon, fartlek};

/// A pretend machine on which nothing has been installed yet.
pub struct Machine {
    pub dir: TempDir,
}

/// Leaves no daemon behind, however the test ended. Runners end when the directory is deleted.
impl Drop for Machine {
    fn drop(&mut self) {
        // The daemon is not uninstalled while a runner has a service (DMN-14).
        let running = self.running();
        if !running.is_empty() {
            let names = running.iter().map(String::as_str);
            let stop: Vec<_> = ["stop", "--now"].into_iter().chain(names).collect();
            fartlek(&stop).socket(&self.socket()).run();
        }
        self.command(&["uninstall", "--yes"]).run();
    }
}

impl Machine {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        Self { dir }
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.path().join("daemon.sock")
    }

    /// Prepares `fartlek daemon …` for this machine.
    pub fn command(&self, args: &[&str]) -> Fartlek {
        let dir = self.dir.path().to_str().expect("text");
        let machine = ["--simulate", "--dir", dir];
        fartlek(&[&["daemon"], args, &machine].concat())
    }

    /// Runs `fartlek daemon …`, which has to work.
    pub fn does(&self, args: &[&str]) -> Shown {
        let shown = self.command(args).run();
        assert_eq!(shown.code, 0, "{shown}");
        shown
    }

    /// Runs another command on this machine's daemon, which has to work.
    pub fn run(&self, args: &[&str]) -> Shown {
        let shown = fartlek(args).socket(&self.socket()).run();
        assert_eq!(shown.code, 0, "{shown}");
        shown
    }

    /// Has somebody choose another storage root, and returns it.
    fn choose_storage(&self) -> String {
        let chosen = self.dir.path().join("Volumes/Data/fartlek");
        fs::create_dir_all(&chosen).expect("a directory");
        let chosen = chosen.to_str().expect("text").to_owned();
        self.run(&["storage", "init", &chosen, "--yes"]);
        chosen
    }

    /// The runners that have a service.
    fn running(&self) -> Vec<String> {
        let records = fs::read_dir(self.dir.path().join("services"));
        let files = records.into_iter().flatten().flatten();
        let names = files.filter_map(|file| file.file_name().into_string().ok());
        let names = names.filter_map(|name| Some(name.strip_suffix(".json")?.to_owned()));
        names.collect()
    }

    fn process(&self, record: &str) -> Pid {
        let record = fs::read(self.dir.path().join(record)).expect("a record");
        let record: Value = serde_json::from_slice(&record).expect("JSON");
        let process = record["process"].as_i64().expect("a process");
        Pid::from_raw(process.try_into().expect("a number")).expect("a process")
    }

    /// The program that the daemon's service runs.
    pub fn copy(&self) -> PathBuf {
        self.dir.path().join("program/fartlek")
    }

    pub fn daemon(&self) -> Pid {
        self.process("daemon-service.json")
    }

    /// Whatever differs from one machine to the next gets a name.
    pub fn named(&self, shown: &Shown) -> String {
        let program = fs::canonicalize(env!("CARGO_BIN_EXE_fartlek")).expect("the program");
        shown
            .to_string()
            .replace(&*program.to_string_lossy(), "[PROGRAM]")
            .replace(&*self.dir.path().to_string_lossy(), "[DIR]")
    }

    /// A machine without a daemon, accounts and runners. One that is all new gets pretend runners from
    /// its first daemon (DMN-9), so this one has had a daemon, which left nothing but its own files.
    pub fn with_nothing() -> Self {
        let machine = Self::new();
        SimulatedDaemon::start_in(machine.dir.path()).end(Signal::TERM);
        machine
    }

    /// A machine whose daemon is installed, with the account `ci` and no runners.
    pub fn installed_with_account() -> Self {
        let machine = Self::new();
        // The service's daemon adds nothing to a machine that is already there.
        let first = SimulatedDaemon::start_in(machine.dir.path());
        first.adopt_ci();
        first.end(Signal::TERM);
        machine.does(&["install"]);
        machine
    }
}

/// Prepares a command that is about the real machine, or would be if a check were missing. Root
/// becomes nobody first, so that no test can ever change it.
fn without_root(args: &[&str]) -> Fartlek {
    let command = fartlek(args);
    match geteuid().is_root() {
        true => command.uid(65534),
        false => command,
    }
}

fn json(shown: &Shown) -> Value {
    serde_json::from_str(&shown.stdout).expect("one JSON document")
}

#[test]
fn cli_57_dmn_2_dmn_13_a_daemon_is_installed_looked_at_restarted_and_removed() {
    let machine = Machine::new();
    let absent = machine.command(&["status"]).run();
    assert_eq!(absent.code, 3, "{absent}");
    let mut story = machine.named(&absent);
    let nothing = fs::read_dir(machine.dir.path()).unwrap().count();
    assert_eq!(nothing, 0, "looking changed something");
    for command in [
        &["install", "--dry-run"][..],
        &["install"],
        &["status"],
        &["install"],
        &["restart", "--dry-run"],
        &["restart"],
        &["uninstall", "--dry-run"],
        &["uninstall", "--yes"],
        &["uninstall"],
    ] {
        story += "\n";
        story += &machine.named(&machine.does(command));
    }
    assert_snapshot!(story);
    let gone = machine.command(&["status", "--json"]).run();
    assert_eq!(gone.code, 3, "{gone}");
    assert_eq!(json(&gone)["service"]["installed"], false);
    assert!(!machine.copy().parent().unwrap().exists());
    let absent = machine.command(&["restart"]).run();
    assert_eq!(absent.code, 1, "{absent}");
    assert!(absent.stderr.contains("it is not installed"), "{absent}");
}

/// A log that is over the limit, without anything written to the disk.
fn fill(log: &Path) {
    let log = OpenOptions::new().append(true).open(log).expect("a log");
    log.set_len(10_000_000).expect("a large log");
}

#[test]
fn dmn_82_the_log_of_an_installed_daemon_goes_on_in_a_new_file() {
    let machine = Machine::new();
    machine.does(&["install"]);
    let log = machine.dir.path().join("daemon.log");
    let older = |age: u32| machine.dir.path().join(format!("daemon.log.{age}"));
    let read = |path: &Path| fs::read_to_string(path).unwrap_or_default();
    assert!(!older(1).exists());

    let mut before = read(&log);
    for _ in 0..5 {
        machine.does(&["restart"]);
        // Its last words were in the old file, which is not large enough yet.
        assert!(read(&log).starts_with(&before));
        fill(&log);
        machine.does(&["restart"]);
        before = read(&log);
        let first = before.lines().next().expect("a line");
        assert!(first.ends_with("goes on in a new file."), "{before}");
        assert!(before.contains("The daemon is listening."), "{before}");
        // The last words of the daemon before are in the file that was full.
        assert!(read(&older(1)).ends_with("The daemon has stopped.\n"));
    }
    assert!(older(4).exists() && !older(5).exists());

    // It is said once, and the daemon works.
    fs::create_dir(machine.dir.path().join("daemon.log.new")).unwrap();
    fill(&log);
    machine.does(&["restart"]);
    let shown = read(&log);
    assert_eq!(shown.matches("Could not begin a new file").count(), 1);
    machine.run(&["ls"]);
    fs::remove_dir(machine.dir.path().join("daemon.log.new")).unwrap();

    machine.does(&["uninstall", "--yes"]);
    for age in 1..=5 {
        assert!(!older(age).exists());
    }
}

#[test]
fn cli_2_each_prints_one_json_document() {
    let machine = Machine::new();
    let installed = json(&machine.does(&["install", "--json"]));
    assert_eq!(installed["changed"], true);
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(installed["version"], version);
    let program = fs::canonicalize(env!("CARGO_BIN_EXE_fartlek")).unwrap();
    assert_eq!(installed["copied_from"], &*program.to_string_lossy());
    assert_eq!(installed["program"], &*machine.copy().to_string_lossy());

    let status = json(&machine.does(&["status", "--json"]));
    assert_eq!(status["client"]["version"], version);
    assert_eq!(status["daemon"]["version"], version);
    assert_eq!(status["daemon"]["simulated"], true);
    let service = &status["service"];
    assert_eq!(
        (&service["installed"], &service["running"]),
        (&true.into(), &true.into())
    );
    assert_eq!(service["program"], installed["program"]);
    assert_eq!(service["version"], version);
    assert_eq!(status["socket"], &*machine.socket().to_string_lossy());

    assert_eq!(json(&machine.does(&["restart", "--json"]))["changed"], true);
    let removed = json(&machine.does(&["uninstall", "--yes", "--json"]));
    assert_eq!(removed["changed"], true);
    let left = ["api", "ios-app-1", "ios-app-2", "mac-app", "shared", "web"];
    assert_eq!(removed["left"]["runners"], serde_json::json!(left));
    assert!(removed["left"]["state_directory"].is_string());
}

/// A runner is the same process whatever happens to the daemon.
#[test]
fn dmn_6_dmn_14_runners_go_on_through_a_restart_and_a_refused_uninstall() {
    let machine = Machine::new();
    machine.does(&["install"]);
    machine.run(&["add", "pretend-person/app", "--account", "ci"]);
    let runner = machine.process("services/app.json");
    let daemon = machine.daemon();

    machine.does(&["restart"]);
    assert_ne!(machine.daemon(), daemon);
    assert_eq!(machine.process("services/app.json"), runner);
    test_kill_process(runner).expect("the runner still runs");
    let listed = json(&machine.run(&["ls", "--json"]));
    assert!(
        listed.to_string().contains("pretend-person/app"),
        "{listed}"
    );

    let daemon = machine.daemon();
    let refused = machine.command(&["uninstall", "--yes"]).run();
    assert_eq!(refused.code, 7, "{refused}");
    assert_eq!(machine.daemon(), daemon);
    assert_eq!(machine.process("services/app.json"), runner);
    test_kill_process(runner).expect("the runner still runs");

    // The next daemon finds it.
    machine.does(&["install"]);
    assert_eq!(machine.process("services/app.json"), runner);
    machine.run(&["stop", "app", "--now"]);
}

/// Without the daemon and the copy, a runner that runs could not start again.
#[test]
fn dmn_14_uninstalling_waits_until_every_runner_is_stopped() {
    let machine = Machine::installed_with_account();
    machine.run(&["add", "pretend-person/app", "--name", "app"]);
    machine.run(&["add", "pretend-person/app", "--name", "web"]);
    let daemon = machine.daemon();
    let mut story = String::new();
    let mut refused = |command: &[&str]| {
        let shown = machine.command(command).run();
        assert_eq!(shown.code, 7, "{shown}");
        assert_eq!(machine.daemon(), daemon);
        assert!(machine.copy().exists());
        machine.does(&["status"]);
        story += &machine.named(&shown);
        story += "\n";
    };
    refused(&["uninstall", "--yes"]);
    refused(&["uninstall", "--dry-run"]);
    machine.run(&["stop", "web", "--now"]);
    // Nobody is asked about what would then be refused.
    refused(&["uninstall"]);
    machine.run(&["stop", "app", "--now"]);
    for command in [
        &["uninstall", "--dry-run"][..],
        &["uninstall", "--yes"],
        &["uninstall"],
    ] {
        story += &machine.named(&machine.does(command));
        story += "\n";
    }
    assert_snapshot!(story);
    assert!(!machine.copy().exists());
    assert!(!machine.socket().exists());

    // They really are still there, and run again.
    machine.does(&["install"]);
    machine.run(&["start", "app", "web"]);
    assert_eq!(machine.running().len(), 2);
}

/// What it says it left is where the runners' files really are, also when no daemon says so any more.
#[test]
fn dmn_14_sto_1_uninstalling_names_the_storage_root_that_is_in_use() {
    let machine = Machine::installed_with_account();
    let chosen = machine.choose_storage();
    let default = machine.dir.path().join("state/data");
    let default = default.to_str().unwrap();

    let would = machine.does(&["uninstall", "--dry-run"]);
    let line = format!("leave the storage root {chosen}\n");
    assert!(would.stdout.contains(&line), "{would}");
    assert!(!would.stdout.contains(default), "{would}");
    for args in [
        ["uninstall", "--yes", "--json"],
        ["uninstall", "--yes", "--json"],
    ] {
        let removed = json(&machine.does(&args));
        assert_eq!(removed["left"]["storage_root"], *chosen);
        assert_eq!(removed["left"]["accounts"], serde_json::json!(["ci"]));
        assert_eq!(removed["deleted"], serde_json::json!([]));
    }
}

/// A stopped runner, an account and a directory that belongs to no runner. Each goes the way that is
/// named, and then so does the rest.
#[test]
fn dmn_15_cli_55_what_keeps_the_state_directory_is_named_with_what_removes_it() {
    let machine = Machine::installed_with_account();
    machine.run(&["add", "pretend-person/app", "--name", "web", "--stopped"]);
    let state = machine.dir.path().join("state");
    let ghost = state.join("data/runners/ghost");
    fs::create_dir(&ghost).unwrap();
    fs::write(ghost.join("work"), "precious").unwrap();
    let mut story = String::new();
    let mut does = |args: &[&str]| {
        let shown = machine.does(args);
        story += &format!("{}\n", machine.named(&shown));
        shown
    };
    does(&["uninstall", "--dry-run"]);
    does(&["uninstall", "--yes"]);
    assert!(state.join("store.db").exists());
    assert_eq!(fs::read_to_string(ghost.join("work")).unwrap(), "precious");

    machine.does(&["install"]);
    machine.run(&["rm", "web", "--yes"]);
    does(&["uninstall", "--yes"]);
    machine.does(&["install"]);
    machine.run(&["account", "rm", "ci", "--yes"]);
    does(&["uninstall", "--yes"]);
    // Nothing is left to be done, so nobody is asked.
    does(&["uninstall"]);

    fs::remove_dir_all(&ghost).unwrap();
    does(&["uninstall", "--dry-run"]);
    let asks = machine.command(&["uninstall"]).run();
    assert_eq!(asks.code, 7, "{asks}");
    assert!(state.exists());
    does(&["uninstall", "--yes"]);
    assert!(!state.exists());
    does(&["uninstall"]);
    assert_snapshot!(story);
}

#[test]
fn dmn_15_a_storage_root_somewhere_else_is_emptied_or_named() {
    for is_there in [true, false] {
        let machine = Machine::with_nothing();
        machine.does(&["install"]);
        let chosen = machine.choose_storage();
        let away = machine.dir.path().join("away");
        if !is_there {
            fs::rename(&chosen, &away).unwrap();
        }
        let would = machine.does(&["uninstall", "--dry-run"]);
        let done = machine.does(&["uninstall", "--yes"]);
        let story = format!("{}\n{}", machine.named(&would), machine.named(&done));
        assert_snapshot!(format!("dmn_15_storage_{is_there}"), story);
        assert!(!machine.dir.path().join("state").exists());
        match is_there {
            true => assert_eq!(fs::read_dir(&chosen).unwrap().count(), 0),
            false => {
                assert!(away.join(".fartlek-storage").exists());
                assert!(!PathBuf::from(&chosen).exists());
            }
        }
    }
}

/// Nobody has agreed to more than what was shown, and what comes meanwhile is seen.
#[test]
fn dmn_15_cli_20_what_changes_during_the_question_deletes_nothing() {
    for is_there_at_first in [true, false] {
        let machine = Machine::with_nothing();
        machine.does(&["install"]);
        let state = machine.dir.path().join("state");
        let ghost = state.join("data/runners/ghost");
        if is_there_at_first {
            fs::create_dir(&ghost).unwrap();
        }
        let uninstall = machine.command(&["uninstall"]).stdin_on_terminal().start();
        uninstall.wait_for_note("Go ahead?");
        match is_there_at_first {
            true => fs::remove_dir(&ghost).unwrap(),
            false => fs::create_dir(&ghost).unwrap(),
        }
        uninstall.type_in("y\n");
        let shown = uninstall.finish();
        assert_eq!(shown.code, 0, "{shown}");
        assert!(shown.stdout.contains("Left as they were"), "{shown}");
        assert!(state.join("store.db").exists());
        assert!(!machine.copy().exists());
    }
}

/// It uses the state directory, and `uninstall` stops only the service.
#[test]
fn dmn_15_dmn_5_a_daemon_that_was_started_by_hand_keeps_its_files() {
    let machine = Machine::new();
    let by_hand = SimulatedDaemon::start_in(machine.dir.path());
    let shown = machine.does(&["uninstall"]);
    let why = "because a daemon that was started by hand is using it";
    assert!(shown.stdout.contains(why), "{shown}");
    by_hand.run(&["ls"]);
    let ended = by_hand.end(Signal::TERM);
    assert!(ended.status.success(), "{}", ended.log);
    machine.does(&["uninstall", "--yes"]);
    assert!(!machine.dir.path().join("state").exists());
}

/// The answer can take a while, and somebody else may use Fartlek meanwhile.
#[test]
fn dmn_14_a_runner_that_was_started_during_the_question_is_seen() {
    let machine = Machine::installed_with_account();
    machine.run(&["add", "pretend-person/app", "--name", "app", "--stopped"]);
    let uninstall = machine.command(&["uninstall"]).stdin_on_terminal().start();
    uninstall.wait_for_note("Go ahead?");
    machine.run(&["start", "app"]);
    uninstall.type_in("y\n");
    let refused = uninstall.finish();
    assert_eq!(refused.code, 7, "{refused}");
    assert!(refused.stderr.contains("fartlek stop app`"), "{refused}");
    machine.does(&["status"]);
}

/// The whole command, with a daemon that makes a runner's service when it is told to stop, as an
/// operation that is in progress then can.
#[test]
fn dmn_14_a_service_that_is_made_while_the_daemon_stops_is_seen() {
    let machine = Machine::installed_with_account();
    let copy = machine.copy();
    let real = machine.dir.path().join("real");
    fs::rename(&copy, &real).unwrap();
    let service = machine.dir.path().join("services/web.json");
    let script = format!(
        "#!/bin/sh\ntrap 'echo {{}} > {}; kill $!; wait $!; exit 0' TERM\n{} \"$@\" &\nwait $!\n",
        service.display(),
        real.display(),
    );
    fs::write(&copy, script).unwrap();
    fs::set_permissions(&copy, Permissions::from_mode(0o755)).unwrap();
    machine.does(&["restart"]);
    assert_eq!(machine.running(), <[String; 0]>::default());

    let refused = machine.command(&["uninstall", "--yes"]).run();
    assert_eq!(refused.code, 7, "{refused}");
    assert_snapshot!(machine.named(&refused));
    assert_eq!(machine.running(), ["web"]);
    assert!(copy.exists());
    let status = machine.command(&["status"]).run();
    assert!(status.stdout.contains("installed, not running"), "{status}");

    // What this daemon wrote is no whole service, so it is stopped by hand.
    fs::remove_file(&service).unwrap();
    machine.does(&["uninstall", "--yes"]);
    assert!(!copy.exists());
}

/// Only the daemon stops a runner, so whoever has to do that needs one first.
#[test]
fn dmn_14_without_a_daemon_it_says_how_to_get_one_that_stops_the_runners() {
    let machine = Machine::installed_with_account();
    machine.run(&["add", "pretend-person/app", "--name", "app"]);
    let copy = machine.copy();
    kill_process(machine.daemon(), Signal::KILL).unwrap();
    let given_up = Instant::now() + Duration::from_secs(20);
    let refused = loop {
        let shown = machine.command(&["uninstall", "--yes"]).run();
        assert_eq!(shown.code, 7, "{shown}");
        if shown.stderr.contains("The daemon is not running") {
            break shown;
        }
        assert!(Instant::now() < given_up, "{shown}");
    };
    let restart = "start it first with `fartlek daemon restart --simulate";
    assert!(refused.stderr.contains(restart), "{refused}");
    assert!(copy.exists());
    machine.does(&["restart"]);
    machine.run(&["stop", "app", "--now"]);
    machine.does(&["uninstall", "--yes"]);
}

/// The daemon and the shims are the copy, whichever program was installed. Whoever changes that one
/// changes neither.
#[test]
fn dmn_13_the_daemon_and_the_shims_run_the_copy() {
    let machine = Machine::new();
    let theirs = tempfile::tempdir().unwrap();
    let theirs = theirs.path().join("fartlek");
    // Not by this process. Another test may be starting something at this moment, which would have the
    // new file open for writing, and then it could not be run.
    let mut copying = std::process::Command::new("/bin/cp");
    copying.arg(env!("CARGO_BIN_EXE_fartlek")).arg(&theirs);
    assert!(copying.status().unwrap().success());
    let name = machine.dir.path().to_str().unwrap();
    let mut install = std::process::Command::new(&theirs);
    install.args(["daemon", "install", "--simulate", "--dir", name]);
    let installed = install.env_clear().output().unwrap();
    assert!(installed.status.success(), "{installed:?}");
    fs::remove_file(&theirs).unwrap();

    machine.run(&["add", "pretend-person/app", "--account", "ci"]);
    let runner = machine.process("services/app.json");
    let copy = fs::canonicalize(machine.copy()).unwrap();
    let record = fs::read(machine.dir.path().join("services/app.json")).unwrap();
    let record: Value = serde_json::from_slice(&record).unwrap();
    let program = fs::canonicalize(record["program"].as_str().unwrap()).unwrap();
    assert_eq!(program, copy);
    assert_eq!(record["args"][0]["Unix"], serde_json::json!(b"shim"));
    // What really runs, where the system says so.
    #[cfg(target_os = "linux")]
    for process in [machine.daemon(), runner] {
        let runs = fs::read_link(format!("/proc/{}/exe", process.as_raw_nonzero())).unwrap();
        assert_eq!(runs, copy);
    }

    // The next daemon, which is another copy, starts them from the same path.
    machine.does(&["install"]);
    assert_eq!(machine.process("services/app.json"), runner);
    machine.run(&["restart", "app", "--now"]);
    let status = json(&machine.run(&["status", "app", "--json"]));
    assert!(
        status.to_string().contains("pretend-person/app"),
        "{status}"
    );
    machine.run(&["stop", "app", "--now"]);
}

/// Only something else's service is asked about.
#[test]
fn cli_20_dmn_13_the_service_of_another_program_is_replaced_only_after_a_yes() {
    let machine = Machine::new();
    let record = machine.dir.path().join("daemon-service.json");
    let other = r#"{"program":"/old/fartlek","process":null}"#;
    fs::write(&record, other).unwrap();
    let refused = machine.command(&["install"]).run();
    assert_eq!(refused.code, 7, "{refused}");
    let would = machine.does(&["install", "--dry-run"]);
    let replaces = "replace the daemon that is /old/fartlek";
    assert!(would.stdout.contains(replaces), "{would}");
    assert_eq!(fs::read_to_string(&record).unwrap(), other);
    assert!(!machine.copy().exists());
    machine.does(&["install", "--yes"]);
    machine.does(&["install"]);
    assert!(machine.copy().exists());
}

#[test]
fn dmn_2_a_daemon_that_died_is_seen_and_started_again() {
    for again in ["install", "restart"] {
        let machine = Machine::new();
        machine.does(&["install"]);
        kill_process(machine.daemon(), Signal::KILL).unwrap();
        let given_up = Instant::now() + Duration::from_secs(20);
        let dead = loop {
            let shown = machine.command(&["status"]).run();
            if shown.stdout.contains("installed, not running") {
                break shown;
            }
            assert!(Instant::now() < given_up, "{shown}");
        };
        assert_eq!(dead.code, 3, "{dead}");
        assert!(
            dead.stderr.contains("fartlek daemon restart --simulate"),
            "{dead}"
        );
        machine.does(&[again]);
        machine.does(&["status"]);
    }
}

#[test]
fn cli_20_cli_21_cli_52_removing_the_service_needs_a_yes() {
    let machine = Machine::new();
    machine.does(&["install"]);
    let daemon = machine.daemon();
    let refused = machine.command(&["uninstall"]).run();
    assert_eq!(refused.code, 7, "{refused}");
    assert!(refused.stderr.contains("`--yes`"), "{refused}");
    let refused = machine.command(&["uninstall"]).typed("n\n").run();
    assert_eq!(refused.code, 7, "{refused}");
    machine.does(&["status"]);
    assert_eq!(machine.daemon(), daemon);
    let agreed = machine.command(&["uninstall"]).typed("y\n").run();
    assert_eq!(agreed.code, 0, "{agreed}");
}

#[test]
fn dmn_5_a_daemon_that_was_started_by_hand_is_not_disturbed() {
    let machine = Machine::new();
    let by_hand = SimulatedDaemon::start_in(machine.dir.path());
    let shown = machine.does(&["status"]);
    assert!(shown.stderr.contains("was started by hand"), "{shown}");
    let refused = machine.command(&["install"]).run();
    assert_eq!(refused.code, 1, "{refused}");
    assert!(refused.stderr.contains("was started by hand"), "{refused}");
    by_hand.run(&["version"]);

    // Its socket is enough to look at it, but says nothing about a service.
    let shown = by_hand.run(&["daemon", "status", "--json"]);
    assert_eq!(shown.code, 0, "{shown}");
    assert_eq!(json(&shown)["service"]["installed"], Value::Null);
    assert_eq!(json(&shown)["daemon"]["simulated"], true);
}

/// Whoever tries things out has named a socket, and forgets to say which machine is meant.
#[test]
fn cli_8_cli_57_this_machine_is_not_changed_while_another_daemon_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("daemon.sock");
    for name in ["install", "uninstall", "restart"] {
        let refused = [
            without_root(&["daemon", name]).socket(&socket).run(),
            without_root(&["daemon", name, "--socket", "/a.sock"]).run(),
            without_root(&["daemon", name, "--dry-run"])
                .socket(&socket)
                .run(),
        ];
        for refused in refused {
            assert_eq!(refused.code, 2, "{refused}");
            assert!(refused.stderr.contains("names another daemon"), "{refused}");
        }
        // Half of what names a pretend machine is not enough, and never means the real one.
        for half in [&["--simulate"][..], &["--dir", "/tmp"]] {
            let refused = without_root(&[&["daemon", name], half].concat()).run();
            assert_eq!(refused.code, 2, "{refused}");
        }
        let absent = ["--simulate", "--dir", "/nonexistent/fartlek"];
        let refused = without_root(&[&["daemon", name], &absent[..]].concat()).run();
        assert_eq!(refused.code, 1, "{refused}");
        assert!(refused.stderr.contains("not a directory"), "{refused}");
    }
    // Looking changes nothing, but half a pretend machine is none there either.
    for half in [&["--simulate"][..], &["--dir", "/tmp"]] {
        let refused = without_root(&[&["daemon", "status"], half].concat()).run();
        assert_eq!(refused.code, 2, "{refused}");
    }
    // Whoever says which machine is meant may have named a socket as well.
    let machine = Machine::new();
    for command in [&["install"][..], &["restart"], &["uninstall", "--yes"]] {
        let shown = machine.command(command).socket(&socket).run();
        assert_eq!(shown.code, 0, "{shown}");
    }
}

/// This is the real machine. Whatever keeps a command from going on there, it is not who asks.
#[test]
fn cli_52_a_dry_run_needs_no_root() {
    for name in ["install", "uninstall", "restart"] {
        let shown = without_root(&["daemon", name, "--dry-run"]).run();
        assert!(!shown.stderr.contains("only root"), "{shown}");
        // It may say to install the daemon first, but never to run the same again as root.
        assert!(!shown.stderr.contains("Run `sudo"), "{shown}");
    }
}

/// This is the real machine.
#[test]
fn cli_52_without_root_it_prints_the_sudo_command_with_what_was_typed() {
    for name in ["install", "uninstall", "restart"] {
        let shown = without_root(&["daemon", name, "--json"]).run();
        assert_eq!((shown.code, &*shown.stdout), (1, ""), "{shown}");
        let program = env!("CARGO_BIN_EXE_fartlek");
        let line = format!("Run `sudo {program} daemon {name} --json`.");
        assert!(shown.stderr.contains(&line), "{shown}");
    }
}
