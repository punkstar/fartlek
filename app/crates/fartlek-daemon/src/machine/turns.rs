//! One machine after another, for as long as the service runs.

use std::collections::BTreeMap;
use std::env;
use std::ffi::OsString;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fartlek_core::runner::log::{LOG_IN, Piece};
use fartlek_core::runner::{Hearing, News, RunnerName};
use fartlek_platform::{Machines, Platform, ProcessIds};
use rustix::process::{getpgrp, getpid, setpgid};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::Instant;

use super::one::Order;
use super::preparing::{NO_MEMORY, Waiting, clear, leave, prepare, tell};
use super::{ENV_IN, Limits, PLAN_IN, Plan, no_room};
use crate::logs::{Writer, milliseconds};
use crate::shim::NotStarted;

/// How much is read at a time of what a machine prints.
const AT_ONCE: usize = 64 * 1024;

/// Runs machines until the service is stopped, or until one of them fails to get as far as waiting for
/// a job. Returns the code that this process has to exit with.
pub fn run(name: &str, platform: &Platform) -> Result<u8, NotStarted> {
    let name = RunnerName::parse(name).map_err(|invalid| NotStarted {
        why: invalid.why,
        next: invalid.next,
    })?;
    if ProcessIds::current().is_root() {
        return Err(NotStarted {
            why: "a Linux machine would run as root, which Fartlek never allows".to_owned(),
            next: "Do not run this yourself. `fartlek start <name>` starts a runner.".to_owned(),
        });
    }
    let failed = |why: String| NotStarted {
        why,
        next: format!("Stop it and start it again with `fartlek start {name}`."),
    };
    let plan_in = env::var_os(PLAN_IN)
        .ok_or_else(|| failed("only a runner's service can run this".to_owned()))?;
    let plan = read_plan(Path::new(&plan_in))
        .map_err(|error| failed(format!("its plan cannot be read: {error}")))?;
    // The error would quote what it does not understand.
    let env = env::var(ENV_IN).ok();
    let env = env.and_then(|env| serde_json::from_str(&env).ok());
    let env = env.ok_or_else(|| failed("the variables for its jobs make no sense".to_owned()))?;
    let log = env::var_os(LOG_IN).unwrap_or_default();
    let log = Writer::open(Path::new(&log))
        .map_err(|error| failed(format!("its log in {log:?} cannot be written: {error}")))?;
    let program = env::current_exe().map_err(|error| failed(error.to_string()))?;
    let limits = Limits::of(&plan);
    let mut turns = Turns {
        plan_in: plan_in.into(),
        plan,
        env,
        limits,
        log,
        machines: platform.machines.clone(),
        child: vec![program.into(), "one-machine".into()],
    };
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .and_then(|runtime| runtime.block_on(turns.until_stopped()))
        .map_err(|error| failed(error.to_string()))
}

fn read_plan(path: &Path) -> io::Result<Plan> {
    Ok(serde_json::from_slice(&std::fs::read(path)?)?)
}

pub(super) struct Turns {
    pub plan_in: PathBuf,
    pub plan: Plan,
    /// Variables for the jobs.
    pub env: BTreeMap<String, String>,
    pub limits: Limits,
    pub log: Writer,
    pub machines: Arc<dyn Machines>,
    /// The program that runs one machine, and its arguments.
    pub child: Vec<OsString>,
}

impl Turns {
    async fn until_stopped(&mut self) -> io::Result<u8> {
        // The service manager kills what is left of this group when this process ends.
        if getpgrp() != getpid() {
            setpgid(None, None)?;
        }
        let mut terminate = signal(SignalKind::terminate())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        let ended = tokio::select! {
            // Whoever stops a runner has waited for its job, or does not want to (RUN-52).
            _ = terminate.recv() => Ok(0),
            _ = interrupt.recv() => Ok(0),
            ended = self.machines() => ended,
        };
        self.log.finish(SystemTime::now());
        let cleared = clear(&self.plan.work);
        let code = ended?;
        cleared.map(|()| code)
    }

    /// Runs one machine after another. Returns when one did not get as far as waiting for a job, which
    /// is a death like any other runner's (LNX-15).
    pub(super) async fn machines(&mut self) -> io::Result<u8> {
        let (shortest, longest) = self.limits.to_retry;
        let mut pause = shortest;
        let mut told = None;
        loop {
            let plan = read_plan(&self.plan_in)?;
            if plan != self.plan {
                self.limits.to_work = Limits::of(&plan).to_work;
                self.plan = plan;
            }
            clear(&self.plan.work)?;
            if no_room(&self.plan_in).exists() {
                self.wait_for(&Waiting::NoMemory(NO_MEMORY.to_owned()), &mut told)?;
                tokio::time::sleep(self.limits.to_look).await;
                continue;
            }
            let prepared = prepare(&*self.machines, &self.plan, &self.env, &self.limits);
            let order = match prepared.await {
                Ok(order) => order,
                Err(waiting) => {
                    self.wait_for(&waiting, &mut told)?;
                    tokio::time::sleep(pause).await;
                    pause = (pause * 2).min(longest);
                    continue;
                }
            };
            tell(&self.plan.waiting, None)?;
            told = None;
            pause = shortest;
            if !self.one(&order).await? {
                return Ok(1);
            }
        }
    }

    fn wait_for(&mut self, waiting: &Waiting, told: &mut Option<Waiting>) -> io::Result<()> {
        // The same reason is written down once and not with each try.
        if told.as_ref() != Some(waiting) {
            tell(&self.plan.waiting, Some(waiting))?;
            self.say(&format!(
                "There is no Linux machine, because {}. Fartlek keeps trying.",
                waiting.why()
            ));
            *told = Some(waiting.clone());
        }
        Ok(())
    }

    fn say(&mut self, what: &str) {
        let now = SystemTime::now();
        // It begins a line of its own, whatever the guest was saying.
        self.log.finish(now);
        self.log.take(format!("{what}\n").as_bytes(), now);
    }

    /// Runs one machine to its end and makes sure that nothing of it goes on. Returns whether it got as
    /// far as waiting for a job.
    async fn one(&mut self, order: &Order) -> io::Result<bool> {
        let mut words = self.child.iter();
        let program = words.next().ok_or(ErrorKind::InvalidInput)?;
        let mut child = Command::new(program)
            .args(words)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut line = serde_json::to_vec(order)?;
        line.push(b'\n');
        // It is kept open until the machine has ended.
        let mut input = child.stdin.take();
        if let Some(input) = &mut input {
            // If the child is gone already, its end says so.
            let _ = input.write_all(&line).await;
        }
        let listened = self.follow(&mut child).await?;
        child.kill().await?;
        Ok(listened)
    }

    async fn follow(&mut self, child: &mut Child) -> io::Result<bool> {
        let (mut console, mut words) = (child.stdout.take(), child.stderr.take());
        let (mut printed, mut said) = (vec![0; AT_ONCE], vec![0; AT_ONCE]);
        let mut guest = Guest::new(self.limits, Instant::now());
        let has_left = has_left(
            no_room(&self.plan_in),
            self.plan.keeper.clone(),
            self.limits,
        );
        tokio::pin!(has_left);
        loop {
            tokio::select! {
                // The time comes first: a guest that never stops printing does not get more of it.
                // What there is still to say comes before the end.
                biased;
                () = tokio::time::sleep_until(guest.due) => {
                    let why = guest.overdue();
                    self.say(&format!("The Linux machine was stopped, because {why}."));
                    break;
                }
                // GitHub gives a job to none that it has let go, so this one has none (LNX-9).
                () = &mut has_left, if guest.stage == Stage::Waiting => {
                    self.say(&format!("The Linux machine was stopped, because {NO_MEMORY}."));
                    break;
                }
                length = read(&mut words, &mut said) => if length > 0 {
                    self.say(String::from_utf8_lossy(&said[..length]).trim_end());
                },
                length = read(&mut console, &mut printed) => {
                    let now = SystemTime::now();
                    let text = guest.hear(&printed[..length], now, Instant::now());
                    self.log.take(&text, now);
                }
                ended = child.wait(), if console.is_none() && words.is_none() => {
                    ended?;
                    break;
                }
            }
        }
        self.log.finish(SystemTime::now());
        if !guest.listened {
            self.say("The Linux machine ended before GitHub's runner in it was listening.");
        }
        Ok(guest.listened)
    }
}

/// Returns once a waiting machine has to make room and GitHub has let it go.
async fn has_left(no_room: PathBuf, keeper: PathBuf, limits: Limits) {
    loop {
        tokio::time::sleep(limits.to_look).await;
        if no_room.exists() {
            if leave(&keeper).await {
                return;
            }
            // It has a job, and is about to say so. Or GitHub does not answer.
            tokio::time::sleep(limits.to_ask_again).await;
        }
    }
}

/// Reads what is there. Waits for ever once there will be nothing more, and then `from` is `None`.
async fn read(from: &mut Option<impl AsyncRead + Unpin>, buffer: &mut [u8]) -> usize {
    if let Some(open) = from {
        match open.read(buffer).await {
            Ok(length) if length > 0 => return length,
            _ => *from = None,
        }
        // Whoever waits for its end looks again.
        return 0;
    }
    std::future::pending().await
}

/// What is known of the guest by what it prints, and when its time is up.
struct Guest {
    limits: Limits,
    hearing: Hearing,
    /// Whether the last byte was a carriage return, which belongs to the end of a line.
    returned: bool,
    listened: bool,
    stage: Stage,
    due: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Starting,
    Waiting,
    Working,
    Ending,
}

impl Guest {
    fn new(limits: Limits, now: Instant) -> Self {
        Self {
            limits,
            hearing: Hearing::default(),
            returned: false,
            listened: false,
            stage: Stage::Starting,
            due: now + limits.to_listen,
        }
    }

    /// Takes in what it printed, and returns it as it goes into the log: a console ends its lines in
    /// two characters, and a log in one.
    fn hear(&mut self, printed: &[u8], time: SystemTime, now: Instant) -> Vec<u8> {
        let mut text = Vec::with_capacity(printed.len() + 1);
        for &byte in printed {
            if self.returned && byte != b'\n' {
                text.push(b'\r');
            }
            self.returned = byte == b'\r';
            if !self.returned {
                text.push(byte);
            }
        }
        for line in text.split_inclusive(|byte| *byte == b'\n') {
            let ends_line = line.ends_with(b"\n");
            let piece = Piece {
                time: milliseconds(time),
                ends_line,
                text: line.strip_suffix(b"\n").unwrap_or(line),
            };
            let mut news = News::default();
            self.hearing.take(&piece, time, &mut news);
            if news.since.is_some() {
                self.listened = true;
                let works = self.hearing.job().is_some();
                self.goes_on(works, !news.ended.is_empty(), now);
            }
        }
        text
    }

    /// Only ever forwards: a guest cannot win time by saying that it begins again.
    fn goes_on(&mut self, works: bool, ended: bool, now: Instant) {
        let next = match self.stage {
            Stage::Starting | Stage::Waiting if works => Stage::Working,
            Stage::Starting => Stage::Waiting,
            Stage::Working if ended || !works => Stage::Ending,
            _ => return,
        };
        self.due = match next {
            Stage::Working => now + self.limits.to_work,
            // Its job may not get longer by this.
            Stage::Ending => self.due.min(now + self.limits.to_end),
            Stage::Starting | Stage::Waiting => now + self.limits.to_wait,
        };
        self.stage = next;
    }

    /// Completes "because …".
    fn overdue(&self) -> String {
        match self.stage {
            Stage::Starting => "GitHub's runner in it did not start in time".to_owned(),
            Stage::Waiting => {
                "it waited for a job for a day, and a fresh one takes its place".to_owned()
            }
            Stage::Working => format!(
                "its job ran for longer than this runner's time limit of {}",
                spoken(self.limits.to_work)
            ),
            Stage::Ending => "its job had ended and it did not end by itself".to_owned(),
        }
    }
}

fn spoken(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("{minutes} minutes"),
        (hours, 0) => format!("{hours} hours"),
        (hours, minutes) => format!("{hours} hours and {minutes} minutes"),
    }
}
