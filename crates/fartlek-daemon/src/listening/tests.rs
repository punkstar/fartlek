use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use fartlek_core::runner::log::{file_name, header};
use fartlek_core::runner::{JobResult, Run, State};
use fartlek_store::{JobsWanted, Store};

use super::*;
use crate::adding::tests::{Daemon, Machine, machine, web};
use crate::logs::Writer;

/// Two runners would not show more: each has a log and an ear of its own.
pub struct Heard {
    pub machine: Machine,
    pub daemon: Daemon,
    pub writer: Writer,
}

/// A runner that was started, and has printed nothing.
pub async fn heard() -> Heard {
    let machine = Machine {
        run: Run::Running,
        ..machine().await
    };
    let daemon = machine.daemon().await;
    daemon.add_and_wait(&machine, false).await;
    let writer = Writer::open(&log(&machine)).unwrap();
    Heard {
        machine,
        daemon,
        writer,
    }
}

fn log(machine: &Machine) -> PathBuf {
    machine.dir.path().join("data/logs/web")
}

pub fn line(text: &str) -> String {
    format!("2026-12-29 17:18:00Z: {text}\n")
}

pub fn started(job: &str) -> String {
    line(&format!("Running job: {job}"))
}

pub fn ended(job: &str) -> String {
    line(&format!("Job {job} completed with result: Succeeded"))
}

pub fn busy(job: &str) -> State {
    State::Busy {
        job: job.to_owned(),
    }
}

impl Heard {
    pub fn print(&mut self, text: impl AsRef<[u8]>) {
        self.writer.take(text.as_ref(), SystemTime::now());
    }

    pub async fn listen(&self) -> State {
        self.daemon.services.listener().listen_to_all().await;
        self.daemon.runner().state().clone()
    }

    /// Prints something and listens to it.
    pub async fn hear(&mut self, text: impl AsRef<[u8]>) -> State {
        self.print(text);
        self.listen().await
    }

    /// Kills the daemon, lets the runner print this, and starts the next daemon.
    pub async fn meanwhile(mut self, text: impl AsRef<[u8]>) -> Self {
        self.daemon.die().await;
        self.writer.take(text.as_ref(), SystemTime::now());
        Self {
            daemon: self.machine.daemon().await,
            ..self
        }
    }

    /// The jobs in the store, oldest first, and how each ended.
    pub async fn jobs(&self) -> Vec<(String, Option<JobResult>)> {
        let store = Store::open(self.machine.dir.path()).await.unwrap();
        let jobs = store.jobs(JobsWanted::default(), None, 1000).await.unwrap();
        let result = |job: &Job| job.ended.map(|ended| ended.result);
        let jobs = jobs.into_iter().rev();
        jobs.map(|(_, _, job)| (job.name.clone(), result(&job)))
            .collect()
    }
}

fn succeeded(job: &str) -> (String, Option<JobResult>) {
    (job.to_owned(), Some(JobResult::Succeeded))
}

#[tokio::test]
async fn run_80_run_81_what_a_runner_prints_is_its_state_and_its_history() {
    let mut web = heard().await;
    assert_eq!(web.listen().await, State::Starting);
    assert_eq!(web.daemon.runner().output, Output::Nothing);
    // Several clients can watch, and each change is told once.
    let mut changes = web.daemon.operations.hub().subscribe().changes;
    assert_eq!(web.hear("√ Connected\n").await, State::Starting);
    assert_eq!(web.daemon.runner().output, Output::Unrecognised);
    assert_eq!(web.hear(line("Listening for Jobs")).await, State::Idle);
    assert_eq!(web.daemon.runner().output, Output::Recognised);
    assert_eq!(web.hear(started("a")).await, busy("a"));
    assert_eq!(web.jobs().await, [("a".to_owned(), None)]);
    let since = web.daemon.runner().since();
    assert_eq!(web.hear("whatever\n").await, busy("a"));
    assert_eq!(web.daemon.runner().since(), since);
    // One that ends as the next one starts, which may have the same name.
    let both = ended("a") + &started("a");
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(web.hear(both).await, busy("a"));
    assert!(web.daemon.runner().since() > since);
    assert_eq!(web.hear(ended("a")).await, State::Idle);
    assert_eq!(web.jobs().await, [succeeded("a"), succeeded("a")]);

    let mut count = 0;
    while changes.try_recv().is_ok() {
        count += 1;
    }
    assert_eq!(count, 5);
    let stored = web.daemon.services.listener().0.runners.store().runners();
    assert_eq!(stored.await.unwrap(), [web.daemon.runner()]);
}

/// Each line is printed while a daemon runs, or while none does, in every combination.
#[tokio::test]
async fn run_80_dmn_6_a_job_is_in_the_history_once_whenever_the_daemon_was_away() {
    let lines = [
        line("Listening for Jobs"),
        started("a"),
        "something else\n".to_owned(),
        ended("a"),
        started("b"),
    ];
    for away in 0..1 << lines.len() {
        let mut web = heard().await;
        for (index, line) in lines.iter().enumerate() {
            if away & 1 << index == 0 {
                web.hear(line).await;
            } else {
                web = web.meanwhile(line).await;
            }
        }
        assert_eq!(web.listen().await, busy("b"), "{away:b}");
        let expected = [succeeded("a"), ("b".to_owned(), None)];
        assert_eq!(web.jobs().await, expected, "{away:b}");
    }
}

/// The daemon stops in the middle of a line too.
#[tokio::test]
async fn run_80_a_line_that_was_half_read_is_read_by_the_next_daemon() {
    let mut web = heard().await;
    web.hear(line("Listening for Jobs")).await;
    let text = started("a");
    let (first, rest) = text.split_at(30);
    web.print(first);
    web.writer.pause(SystemTime::now());
    assert_eq!(web.listen().await, State::Idle);
    let mut web = web.meanwhile(rest).await;
    assert_eq!(web.listen().await, busy("a"));
    // Also if something was understood in the same go.
    web.print(ended("a") + first);
    web.writer.pause(SystemTime::now());
    assert_eq!(web.listen().await, State::Idle);
    let web = web.meanwhile(rest).await;
    assert_eq!(web.listen().await, busy("a"));
}

#[tokio::test]
async fn run_70_run_80_jobs_are_found_across_files_and_after_some_were_deleted() {
    let mut web = heard().await;
    let noise = format!("{}\n", "x".repeat(8000)).repeat(1300);
    assert_eq!(web.hear(started("a")).await, busy("a"));
    // More than a file.
    web.print(&noise);
    assert_eq!(web.hear(ended("a")).await, State::Idle);
    assert_eq!(web.hear(started("b")).await, busy("b"));
    // More than a log, so the end of this one is lost.
    let mut web = web.meanwhile(ended("b")).await;
    for _ in 0..6 {
        web.print(&noise);
    }
    web.print(started("c"));
    // It takes more than one turn to get there.
    for _ in 0..6 {
        web.listen().await;
    }
    assert_eq!(web.listen().await, busy("c"));
    let unknown = ("b".to_owned(), Some(JobResult::Unknown));
    let expected = [succeeded("a"), unknown, ("c".to_owned(), None)];
    assert_eq!(web.jobs().await, expected);
}

/// The runner is stopped, so nothing says what became of its job.
#[tokio::test]
async fn run_81_a_runner_without_a_process_runs_no_job() {
    let mut web = heard().await;
    web.hear(line("Listening for Jobs") + &started("a")).await;
    // Killed, and it will be started again.
    assert!(web.machine.fake.kill_service(&self::web()));
    web.daemon.services.look(&web.daemon.operations).await;
    assert_eq!(*web.daemon.runner().state(), State::Starting);
    assert_eq!(web.daemon.runner().output, Output::Nothing);
    let mut expected = vec![("a".to_owned(), Some(JobResult::Unknown))];
    assert_eq!(web.jobs().await, expected);

    // Stopped. The last that it printed is still heard.
    web.hear(line("Listening for Jobs") + &started("b")).await;
    web.print(ended("b"));
    web.daemon.stop_now().await;
    assert_eq!(*web.daemon.runner().state(), State::Stopped);
    expected.push(succeeded("b"));
    assert_eq!(web.jobs().await, expected);
}

/// What a job can do with the log that it can write to.
#[tokio::test]
async fn run_84_whatever_is_in_a_log_the_runner_is_heard_again_after_it() {
    // It is emptied, or made huge, or full of things that no shim wrote.
    let garbage: Vec<u8> = (0..1_000_000_u32).map(|n| (n * 7 % 251) as u8).collect();
    let deeds: [&dyn Fn(&Heard); 4] = [
        &|web| fs::write(log(&web.machine).join(file_name(1)), "").unwrap(),
        &|web| {
            let file = OpenOptions::new()
                .append(true)
                .open(log(&web.machine).join(file_name(1)));
            file.unwrap().set_len(1 << 40).unwrap();
        },
        &|web| {
            let file = OpenOptions::new()
                .append(true)
                .open(log(&web.machine).join(file_name(1)));
            file.unwrap().write_all(&garbage).unwrap();
        },
        &|web| {
            let highest = header(u64::MAX / 2 - 2);
            let number = u64::MAX / 2 - 2;
            fs::write(log(&web.machine).join(file_name(number)), highest).unwrap();
        },
    ];
    for (index, deed) in deeds.iter().enumerate() {
        let mut web = heard().await;
        web.hear(line("Listening for Jobs") + &started("a")).await;
        web.print("x\n".repeat(100));
        web.listen().await;
        deed(&web);
        for _ in 0..3 {
            web.listen().await;
        }
        // Stopping it ends, and the next shim puts the log in order.
        web.daemon.stop_now().await;
        assert_eq!(*web.daemon.runner().state(), State::Stopped, "{index}");
        web.daemon.start_again().await;
        web.writer = Writer::open(&log(&web.machine)).unwrap();
        web.print(line("Listening for Jobs"));
        for _ in 0..3 {
            web.listen().await;
        }
        assert_eq!(*web.daemon.runner().state(), State::Idle, "{index}");
        assert_eq!(web.jobs().await.len(), 1, "{index}");
    }
}

/// Made-up lines are believed, and there can be any number of them.
#[tokio::test]
async fn run_84_a_flood_of_made_up_jobs_is_taken_in_parts() {
    let mut web = heard().await;
    // Long before the flood. In the same millisecond, being idle after it would be no change.
    let listening = line("Listening for Jobs");
    web.writer
        .take(listening.as_bytes(), SystemTime::UNIX_EPOCH);
    assert_eq!(web.listen().await, State::Idle);
    let mut changes = web.daemon.operations.hub().subscribe().changes;
    let count = 30_000;
    web.print((started("a") + &ended("a")).repeat(count));
    web.listen().await;
    assert_eq!(*web.daemon.runner().state(), State::Idle);
    let store = web.daemon.services.listener().0.runners.store().clone();
    let jobs = store.jobs(JobsWanted::default(), None, u32::MAX).await;
    assert_eq!(jobs.unwrap().len(), count);
    // Whoever watches is not told about each.
    let mut told = 0;
    while changes.try_recv().is_ok() {
        told += 1;
    }
    assert!((1..10).contains(&told), "{told}");
}

#[tokio::test]
async fn run_82_a_log_that_cannot_be_read_does_not_keep_the_runner_from_stopping() {
    let web = heard().await;
    let file = log(&web.machine).join(file_name(1));
    fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink("/dev/zero", &file).unwrap();
    assert_eq!(web.listen().await, State::Starting);
    web.daemon.stop_now().await;
    assert_eq!(*web.daemon.runner().state(), State::Stopped);
}
