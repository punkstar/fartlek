//! Runs `fartlek` and shows what a person would see, for snapshot tests.
//!
//! A snapshot test is one line: `insta::assert_snapshot!(fartlek(&["version"]).run());`.
//! To write or update its snapshot, run `INSTA_UPDATE=always cargo test -p fartlek` and
//! read the difference before committing it.

use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, spawn};
use std::time::{Duration, Instant};

use fartlek_api::daemon::v1::daemon_service_server::{DaemonService, DaemonServiceServer};
use fartlek_api::daemon::v1::{
    GetInfoRequest, GetInfoResponse, WatchOperationRequest, WatchOperationResponse, WatchRequest,
    WatchResponse,
};
use rustix::fs::{Mode, OFlags};
use rustix::process::{Pid, Signal, kill_process};
use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
use rustix::termios::{Winsize, tcsetwinsize};
use tempfile::TempDir;
use tokio_stream::wrappers::UnixListenerStream;
use tonic::{Request, Response, Status};

const PROGRAM: &str = env!("CARGO_BIN_EXE_fartlek");

/// Prepares a command. Its environment is empty, and its output is not a terminal.
pub fn fartlek(args: &[&str]) -> Fartlek {
    let mut command = Command::new(PROGRAM);
    command.args(args).env_clear().stdin(Stdio::null());
    Fartlek {
        line: format!("$ fartlek {}", args.join(" "))
            .trim_end()
            .to_owned(),
        command,
        socket: None,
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
    socket: Option<PathBuf>,
    stdout: Kind,
    stderr: Kind,
}

impl Fartlek {
    /// Names the daemon's socket, through the environment.
    pub fn socket(mut self, socket: &Path) -> Self {
        self.command.env("FARTLEK_SOCKET", socket);
        self.socket = Some(socket.to_owned());
        self
    }

    pub fn env(mut self, name: &str, value: &str) -> Self {
        self.command.env(name, value);
        self
    }

    pub fn uid(mut self, uid: u32) -> Self {
        self.command.uid(uid).gid(uid);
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

    fn run_and(mut self, meanwhile: impl FnOnce(&Child, &Capture)) -> Shown {
        let stdout = Capture::start(self.stdout);
        let stderr = Capture::start(self.stderr);
        self.command.stdout(stdout.for_child());
        self.command.stderr(stderr.for_child());
        let mut process = self.command.spawn().expect("fartlek runs");
        meanwhile(&process, &stderr);
        let code = process.wait().expect("an exit").code();
        // The command holds copies of what the child wrote to. Reading ends when all are
        // closed.
        drop(self.command);
        Shown {
            line: self.line,
            socket: self.socket,
            code: code.expect("an exit code"),
            stdout: stdout.finish(),
            stderr: stderr.finish(),
        }
    }
}

/// Reads one output stream of a command to its end.
struct Capture {
    writer: OwnedFd,
    reader: JoinHandle<()>,
    so_far: Arc<Mutex<Vec<u8>>>,
}

impl Capture {
    fn start(kind: Kind) -> Self {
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
        Self {
            writer,
            reader,
            so_far,
        }
    }

    fn for_child(&self) -> OwnedFd {
        self.writer.try_clone().expect("a copy")
    }

    fn wait_for(&self, text: &str) {
        let given_up = Instant::now() + Duration::from_secs(20);
        let shown = || String::from_utf8_lossy(&self.so_far.lock().expect("output")).into_owned();
        while !shown().contains(text) {
            assert!(
                Instant::now() < given_up,
                "it never said {text:?}: {}",
                shown()
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn finish(self) -> String {
        drop(self.writer);
        self.reader.join().expect("the output");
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
    let flags = OFlags::RDWR | OFlags::NOCTTY;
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

/// What a command printed, and how it ended.
///
/// As a snapshot, it names the version and the socket instead of showing them, and shows
/// the start of an escape sequence as `␛`.
pub struct Shown {
    line: String,
    socket: Option<PathBuf>,
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let show = |text: &str| {
            let mut text = text.replace('\x1b', "␛");
            if let Some(socket) = &self.socket {
                text = text.replace(&*socket.to_string_lossy(), "[SOCKET]");
            }
            text.replace(env!("CARGO_PKG_VERSION"), "[VERSION]")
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

/// `fartlek daemon run --simulate`, in a process and a directory of its own.
pub struct SimulatedDaemon {
    child: Child,
    _log: BufReader<ChildStderr>,
    pub dir: TempDir,
}

impl SimulatedDaemon {
    pub fn start() -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let mut child = Command::new(PROGRAM)
            .args(["daemon", "run", "--simulate", "--dir"])
            .arg(dir.path())
            .stderr(Stdio::piped())
            .spawn()
            .expect("a daemon");
        let mut log = BufReader::new(child.stderr.take().expect("a pipe"));
        let mut line = String::new();
        while !line.contains("The daemon is listening.") {
            line.clear();
            let length = log.read_line(&mut line).expect("a log");
            assert!(length > 0, "the daemon stopped before it listened");
        }
        Self {
            child,
            _log: log,
            dir,
        }
    }

    pub fn socket(&self) -> PathBuf {
        self.dir.path().join("daemon.sock")
    }
}

impl Drop for SimulatedDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A stand-in that gives one fixed answer to `GetInfo`, for what a real daemon of this
/// version never says.
pub struct ScriptedDaemon {
    dir: TempDir,
    _runtime: tokio::runtime::Runtime,
}

struct Script(Result<GetInfoResponse, Status>);

#[tonic::async_trait]
impl DaemonService for Script {
    async fn get_info(
        &self,
        _request: Request<GetInfoRequest>,
    ) -> Result<Response<GetInfoResponse>, Status> {
        self.0.clone().map(Response::new)
    }

    type WatchOperationStream = tokio_stream::Empty<Result<WatchOperationResponse, Status>>;

    async fn watch_operation(
        &self,
        _request: Request<WatchOperationRequest>,
    ) -> Result<Response<Self::WatchOperationStream>, Status> {
        Err(Status::unimplemented(""))
    }

    type WatchStream = tokio_stream::Empty<Result<WatchResponse, Status>>;

    async fn watch(
        &self,
        _request: Request<WatchRequest>,
    ) -> Result<Response<Self::WatchStream>, Status> {
        Err(Status::unimplemented(""))
    }
}

impl ScriptedDaemon {
    pub fn with_version(version: &str) -> Self {
        Self::answering(Ok(GetInfoResponse {
            version: version.to_owned(),
            api_version: "v1".to_owned(),
            ..GetInfoResponse::default()
        }))
    }

    pub fn answering(answer: Result<GetInfoResponse, Status>) -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let listener = {
            let _inside = runtime.enter();
            tokio::net::UnixListener::bind(dir.path().join("daemon.sock")).expect("a socket")
        };
        runtime.spawn(
            tonic::transport::Server::builder()
                .add_service(DaemonServiceServer::new(Script(answer)))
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
