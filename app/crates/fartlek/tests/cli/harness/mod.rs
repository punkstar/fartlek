//! Runs `fartlek` as a person or a script would, and shows what they would see.
//!
//! [`SimulatedDaemon::start`] starts a pretend machine in a temporary directory. Its
//! [`run`](SimulatedDaemon::run) runs a command on it and returns the output and exit code:
//!
//! ```ignore
//! let daemon = SimulatedDaemon::start();
//! let shown = daemon.run(&["version"]);
//! assert_eq!(shown.code, 0, "{shown}");
//! ```
//!
//! A snapshot test is one line: `insta::assert_snapshot!(daemon.run(&["version"]));`.
//! To write or update its snapshot, run `INSTA_UPDATE=always cargo test -p fartlek` and
//! read the difference before committing it.

use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, spawn};
use std::time::{Duration, Instant};

use fartlek_core::pretend::Order;
use fartlek_core::runner::Mark;
use fartlek_core::runner::log::{HEADER, Piece, file_names, read_header};
use rustix::fs::{Mode, OFlags};
use rustix::process::{Pid, Signal, kill_process};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{LocalModes, Winsize, tcgetattr, tcsetwinsize};

mod between;
#[cfg(target_os = "linux")]
mod dot_com;
mod scripted;
mod simulated;
#[cfg(target_os = "linux")]
mod unsimulated;
mod window;

pub use between::Between;
#[cfg(target_os = "linux")]
pub use dot_com::DotCom;
pub use scripted::ScriptedDaemon;
pub use simulated::SimulatedDaemon;
#[cfg(target_os = "linux")]
pub use unsimulated::UnsimulatedDaemon;
pub use window::Window;

const PROGRAM: &str = env!("CARGO_BIN_EXE_fartlek");

/// How long a program gets to end once nothing keeps it, and its output to end after it. Less than a
/// minute, after which a test that drives a terminal has to have failed (TUI-81).
const LONGEST: Duration = Duration::from_secs(45);

/// Prepares a command. Its environment is empty, and its output is not a terminal.
pub fn fartlek(args: &[&str]) -> Fartlek {
    let mut command = Command::new(PROGRAM);
    command.args(args).env_clear().stdin(Stdio::null());
    // A Mac takes the keychain that is in the home directory. Without this it would be the one of whoever
    // runs the tests, with their own token in it.
    if cfg!(target_os = "macos") {
        command.env("HOME", "/var/empty");
    }
    Fartlek {
        line: format!("$ fartlek {}", args.join(" "))
            .trim_end()
            .to_owned(),
        command,
        named: Vec::new(),
        input: None,
        keyboard: None,
        terminal: None,
        stdout: Kind::Pipe,
        stderr: Kind::Pipe,
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Pipe,
    Terminal { width: u16 },
}

pub struct Fartlek {
    line: String,
    command: Command,
    /// Paths that a snapshot shows by these names.
    named: Vec<(PathBuf, &'static str)>,
    input: Option<String>,
    /// The other side of its terminal, which has to stay open.
    keyboard: Option<OwnedFd>,
    /// Its own side, which outlives it here, so that a test can see how it leaves the terminal.
    terminal: Option<OwnedFd>,
    stdout: Kind,
    stderr: Kind,
}

impl Fartlek {
    /// Names the daemon's socket, through the environment.
    pub fn socket(mut self, socket: &Path) -> Self {
        self.command.env("FARTLEK_SOCKET", socket);
        self.named.push((socket.to_owned(), "[SOCKET]"));
        self
    }

    /// Gives it this home directory.
    pub fn home(mut self, home: &Path) -> Self {
        self.command.env("HOME", home);
        self.named.push((home.to_owned(), "[HOME]"));
        self
    }

    /// Runs it in this directory.
    pub fn in_dir(mut self, dir: &Path) -> Self {
        self.command.current_dir(dir);
        self
    }

    /// Gives it this on standard input, and nothing after it.
    pub fn stdin(mut self, input: &str) -> Self {
        self.command.stdin(Stdio::piped());
        self.input = Some(input.to_owned());
        self
    }

    pub fn env(mut self, name: &str, value: &str) -> Self {
        self.command.env(name, value);
        self
    }

    /// Gives it a terminal that nobody types at.
    pub fn stdin_on_terminal(mut self) -> Self {
        let (ours, theirs) = terminal(80);
        self.command
            .stdin(theirs.try_clone().expect("the terminal again"));
        self.keyboard = Some(ours);
        self.terminal = Some(theirs);
        self
    }

    /// Gives it a terminal at which somebody has typed this.
    pub fn typed(mut self, text: &str) -> Self {
        self = self.stdin_on_terminal();
        let keyboard = self.keyboard.as_ref().expect("a terminal");
        rustix::io::write(keyboard, text.as_bytes()).expect("typing");
        self
    }

    pub fn uid(mut self, uid: u32) -> Self {
        self.command.uid(uid).gid(uid);
        self
    }

    /// Writes every file and socket it names to `trace`, one system call a line.
    #[cfg(target_os = "linux")]
    pub fn traced(mut self, trace: &Path) -> Self {
        let mut command = Command::new("/usr/bin/strace");
        command
            // The command stays this process's own child, and strace becomes its grandchild.
            .args(["-D", "-f", "-y", "-s", "4096", "-o"])
            .arg(trace)
            .args(["-e", "trace=%file,socket,socketpair,connect,bind", "--"])
            .arg(self.command.get_program())
            .args(self.command.get_args())
            .env_clear()
            .stdin(Stdio::null());
        for (name, value) in self.command.get_envs() {
            if let Some(value) = value {
                command.env(name, value);
            }
        }
        self.command = command;
        self
    }

    /// Runs it in a terminal that is this many columns wide and shows colour.
    pub fn on_terminal(mut self, width: u16) -> Self {
        self.stderr = Kind::Terminal { width };
        self.stdout_on_terminal(width)
    }

    /// The same, with standard error going to a file.
    pub fn stdout_on_terminal(mut self, width: u16) -> Self {
        self.stdout = Kind::Terminal { width };
        self.env("TERM", "xterm-256color")
    }

    pub fn run(self) -> Shown {
        self.run_and(|_, _| {})
    }

    /// Presses Ctrl-C once this text is on standard error.
    pub fn interrupted_at(self, text: &str) -> Shown {
        self.run_and(|process, stderr| {
            stderr.wait_for(text);
            kill_process(Pid::from_child(process), Signal::INT).expect("a signal sent");
        })
    }

    /// Does something else once this text is on standard error, while the command runs.
    pub fn run_with(self, text: &str, action: impl FnOnce()) -> Shown {
        self.run_and(|_, stderr| {
            stderr.wait_for(text);
            action();
        })
    }

    fn run_and(self, meanwhile: impl FnOnce(&Child, &Capture)) -> Shown {
        let started = self.start();
        meanwhile(&started.running.process.0, &started.running.stderr);
        started.finish()
    }

    /// Starts a command that goes on until something else ends it.
    pub fn start(self) -> Started {
        Started {
            line: self.line.clone(),
            named: self.named.clone(),
            running: self.spawn(),
        }
    }

    fn spawn(mut self) -> Running {
        let (stdout, for_stdout) = Capture::start(self.stdout);
        let (stderr, for_stderr) = Capture::start(self.stderr);
        self.command.stdout(for_stdout).stderr(for_stderr);
        // The command holds what the process writes to until it is dropped at the end of this.
        // Reading ends when nobody can write any more.
        let mut process = self.command.spawn().expect("fartlek runs");
        if let (Some(mut stdin), Some(input)) = (process.stdin.take(), self.input) {
            // It may have ended without reading this.
            let _ = stdin.write_all(input.as_bytes());
        }
        Running {
            process: KilledOnDrop(process),
            keyboard: self.keyboard,
            terminal: self.terminal,
            stdout,
            stderr,
        }
    }
}

pub struct Started {
    line: String,
    named: Vec<(PathBuf, &'static str)>,
    running: Running,
}

impl Started {
    /// Waits until this text is on standard output.
    pub fn wait_for(&self, text: &str) {
        self.running.stdout.wait_for(text);
    }

    /// What is on standard output by now.
    pub fn stdout_so_far(&self) -> String {
        self.running.stdout.so_far()
    }

    /// What is on standard error by now.
    pub fn stderr_so_far(&self) -> String {
        self.running.stderr.so_far()
    }

    /// Waits until this text is on standard error.
    pub fn wait_for_note(&self, text: &str) {
        self.running.stderr.wait_for(text);
    }

    /// Types this at its terminal, which [`Fartlek::stdin_on_terminal`] gave it.
    pub fn type_in(&self, text: &str) {
        let keyboard = self.running.keyboard.as_ref().expect("a terminal");
        rustix::io::write(keyboard, text.as_bytes()).expect("typing");
    }

    /// Whether its terminal shows what is typed.
    pub fn shows_typing(&self) -> bool {
        let terminal = self.running.terminal.as_ref().expect("a terminal");
        let modes = tcgetattr(terminal).expect("its modes").local_modes;
        modes.contains(LocalModes::ECHO)
    }

    /// Waits for its end.
    pub fn finish(self) -> Shown {
        let (status, stdout, stderr) = self.running.wait();
        Shown {
            line: self.line,
            named: self.named,
            code: status.code().expect("an exit code"),
            stdout,
            stderr,
        }
    }
}

/// A command that runs, and is killed if the test ends before it does.
struct Running {
    process: KilledOnDrop,
    /// It has to stay open for as long as the command runs.
    keyboard: Option<OwnedFd>,
    terminal: Option<OwnedFd>,
    stdout: Capture,
    stderr: Capture,
}

struct KilledOnDrop(Child);

impl Drop for KilledOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl KilledOnDrop {
    /// Waits for its end, but not for ever. `shown` says what it has shown by then.
    fn end_within(&mut self, longest: Duration, shown: impl Fn() -> String) -> ExitStatus {
        let given_up = Instant::now() + longest;
        loop {
            if let Some(status) = self.0.try_wait().expect("an exit") {
                return status;
            }
            let waiting = Instant::now() < given_up;
            assert!(waiting, "waited for the program to end:\n{}", shown());
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// Waits until everything that a program wrote has been read. That does not end while another program
/// still has the other side.
fn join_within(longest: Duration, reader: JoinHandle<()>) {
    let given_up = Instant::now() + longest;
    while !reader.is_finished() {
        let waiting = Instant::now() < given_up;
        assert!(
            waiting,
            "waited for the output of a program that has ended to end"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    reader.join().expect("the output");
}

impl Running {
    fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.process.0), signal).expect("a signal sent");
    }

    /// Waits for its end. Returns that, its standard output and its standard error.
    fn wait(mut self) -> (ExitStatus, String, String) {
        let shown = || format!("{}{}", self.stdout.so_far(), self.stderr.so_far());
        let status = self.process.end_within(LONGEST, shown);
        (status, self.stdout.finish(), self.stderr.finish())
    }
}

/// Reads one output stream of a command to its end, whether or not anyone looks at it, so
/// that the command never waits to write.
struct Capture {
    reader: JoinHandle<()>,
    so_far: Arc<Mutex<Vec<u8>>>,
}

impl Capture {
    /// Also returns what the command writes to.
    fn start(kind: Kind) -> (Self, OwnedFd) {
        let (reader, writer) = match kind {
            Kind::Pipe => {
                let (reader, writer) = std::io::pipe().expect("a pipe");
                (OwnedFd::from(reader), OwnedFd::from(writer))
            }
            Kind::Terminal { width } => terminal(width),
        };
        let so_far = Arc::new(Mutex::new(Vec::new()));
        let all = so_far.clone();
        let reader = spawn(move || {
            let mut reader = File::from(reader);
            let mut part = [0; 4096];
            loop {
                match reader.read(&mut part) {
                    Ok(0) => return,
                    Ok(length) => {
                        let mut all = all.lock().expect("the output");
                        all.extend_from_slice(&part[..length]);
                    }
                    Err(error) if error.kind() == ErrorKind::Interrupted => {}
                    // How Linux says that a terminal's other side is closed.
                    Err(error) if error.raw_os_error() == Some(5) => return,
                    Err(error) => panic!("could not read the output: {error}"),
                }
            }
        });
        (Self { reader, so_far }, writer)
    }

    fn so_far(&self) -> String {
        String::from_utf8_lossy(&self.so_far.lock().expect("output")).into_owned()
    }

    fn wait_for(&self, text: &str) {
        self.wait_until(text, |shown| shown.contains(text).then_some(()));
    }

    /// Waits for the end of the line too, and returns the line.
    fn wait_for_line(&self, text: &str) -> String {
        self.wait_until(text, |shown| {
            let mut lines = shown.split_inclusive('\n');
            let line = lines.find(|line| line.contains(text) && line.ends_with('\n'));
            line.map(str::to_owned)
        })
    }

    /// Waits until `find` finds something in the output. `text` is what it looks for.
    fn wait_until<T>(&self, text: &str, find: impl Fn(&str) -> Option<T>) -> T {
        let given_up = Instant::now() + Duration::from_secs(20);
        loop {
            // Looked at first, so that what it said last is not missed.
            let ended = self.reader.is_finished();
            let shown = self.so_far();
            if let Some(found) = find(&shown) {
                return found;
            }
            let waiting = !ended && Instant::now() < given_up;
            assert!(waiting, "it never said {text:?}: {shown}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn finish(self) -> String {
        join_within(LONGEST, self.reader);
        let bytes = std::mem::take(&mut *self.so_far.lock().expect("the output"));
        // A terminal ends lines with both characters.
        let text = String::from_utf8(bytes).expect("text");
        text.replace("\r\n", "\n")
    }
}

/// Both sides of a new terminal: the one to read from, and the one a program writes to.
fn terminal(width: u16) -> (OwnedFd, OwnedFd) {
    let ours = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).expect("a terminal");
    grantpt(&ours).expect("a terminal of ours");
    unlockpt(&ours).expect("an unlocked terminal");
    let name = ptsname(&ours, Vec::new()).expect("the terminal's name");
    // Not for the other programs that a test starts. The terminal would not end before they do.
    let flags = OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC;
    let theirs = rustix::fs::open(&*name, flags, Mode::empty()).expect("its other side");
    let size = Winsize {
        ws_row: 24,
        ws_col: width,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    tcsetwinsize(&theirs, size).expect("a width");
    (ours, theirs)
}

/// Tells the pretend runner in this directory to do something, without a daemon. It is told in one
/// piece, as the daemon does it: the runner may look at any moment, and an order that is only half
/// there is lost. The runner deletes `.pretend-order` once it has done what it says.
pub fn give_order(dir: &Path, order: &Order) {
    let new = dir.join(".pretend-order.new");
    std::fs::write(&new, order.line()).expect("an order written");
    std::fs::rename(new, dir.join(".pretend-order")).expect("an order given");
}

/// The order takes the place of the file that was there, and is not written into it. If it were, a
/// runner could read it while it is still empty.
#[test]
fn an_order_is_given_in_one_piece() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join(".pretend-order");
    std::fs::write(&path, "before").expect("a file");
    let mut before = File::open(&path).expect("the file");
    let order = Order::StartJob("build".to_owned());
    give_order(dir.path(), &order);
    let mut seen = String::new();
    before.read_to_string(&mut seen).expect("text");
    assert_eq!(seen, "before");
    let given = std::fs::read_to_string(&path).expect("an order");
    assert_eq!(Order::parse(&given), Some(order));
}

/// Everything that is in a runner's log, as the runner printed it.
pub fn read_log(dir: &Path) -> String {
    let files = file_names().map(|name| std::fs::read(dir.join(name)).unwrap_or_default());
    let mut files: Vec<_> = files
        .filter_map(|file| read_header(&file).map(|number| (number, file)))
        .collect();
    files.sort();
    let mut log = vec![];
    for (_, file) in files {
        for line in file[HEADER..].split_inclusive(|c| *c == b'\n') {
            // One that is being written has no end yet.
            let piece = line.strip_suffix(b"\n").and_then(Piece::read);
            if let Some(piece) = piece {
                log.extend_from_slice(piece.text);
                log.extend(piece.ends_line.then_some(b'\n'));
            }
        }
    }
    String::from_utf8_lossy(&log).into_owned()
}

/// What a command printed, and how it ended.
///
/// As a snapshot, it names the version, runners' marks and some paths instead of showing them, leaves
/// out how long steps took, and shows the start of an escape sequence as `␛`.
pub struct Shown {
    line: String,
    named: Vec<(PathBuf, &'static str)>,
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Shown {
    /// Leaves out the lines that say that a step has started. A step may be over before the command
    /// sees that.
    pub fn without_starts(mut self) -> Self {
        let lines = self.stderr.lines().filter(|line| !line.starts_with("  … "));
        self.stderr = lines.map(|line| format!("{line}\n")).collect();
        self
    }

    /// Leaves out every step. When an operation fails, a step may be done and undone before the
    /// command sees either, so which lines there are, and their order, depend on the machine.
    pub fn without_steps(mut self) -> Self {
        let is_step = |line: &&str| {
            ["  … ", "  ✓ ", "  ✗ ", "  ↺ "]
                .iter()
                .any(|mark| line.starts_with(mark))
        };
        let lines = self.stderr.lines().filter(|line| !is_step(line));
        self.stderr = lines.map(|line| format!("{line}\n")).collect();
        self
    }
}

/// Leaves out how long the steps of an operation took, which depends on the machine. The snapshot of
/// `checklist.rs` has them.
pub fn without_times(text: &str) -> String {
    let without_time = |line: &str| {
        let is_step = line.contains("✓") || line.contains("✗");
        let at = line
            .rfind("  ")
            .filter(|at| is_step && line[at + 2..].starts_with(|c: char| c.is_ascii_digit()));
        match at {
            Some(at) => line[..at].trim_end_matches("\x1b[2m").to_owned() + "\n",
            None => line.to_owned(),
        }
    };
    text.split_inclusive('\n').map(without_time).collect()
}

/// Names the marks of runners, which are random.
fn without_marks(text: &str) -> String {
    let mut shown = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("fartlek-") {
        let (before, from) = rest.split_at(at);
        shown += before;
        let mark = from.get(..24).filter(|mark| Mark::parse(mark).is_some());
        shown += mark.map_or("fartlek-", |_| "[MARK]");
        rest = &from[mark.map_or("fartlek-".len(), str::len)..];
    }
    shown + rest
}

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |text: &str| {
            let mut text = without_times(text).replace('\x1b', "␛");
            for (path, name) in &self.named {
                text = text.replace(&*path.to_string_lossy(), name);
            }
            without_marks(&text.replace(env!("CARGO_PKG_VERSION"), "[VERSION]"))
        };
        writeln!(f, "{}\nexit code {}", self.line, self.code)?;
        for (name, text) in [
            ("standard output", &self.stdout),
            ("standard error", &self.stderr),
        ] {
            if text.is_empty() {
                writeln!(f, "--- {name}: nothing")?;
            } else {
                write!(f, "--- {name}\n{}", show(text))?;
            }
        }
        Ok(())
    }
}
