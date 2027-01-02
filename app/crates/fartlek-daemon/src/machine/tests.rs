//! The service's process with small programs in the place of machines.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use fartlek_platform::Machines;
use fartlek_platform::fake::FakePlatform;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;

use super::preparing::{CURRENT, Keeper, Waiting};
use super::turns::Turns;
use super::*;
use crate::logs::Writer;

const LISTENING: &str = "printf '2027-01-01 10:00:00Z: Listening for Jobs\\r\\n'";
const WORKING: &str = "printf '2027-01-01 10:00:01Z: Running job: scan\\r\\n'";
const ENDED: &str =
    "printf '2027-01-01 10:00:02Z: Job scan completed with result: Succeeded\\r\\n'";

const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(300);

const LIMITS: Limits = Limits {
    to_listen: LONG,
    to_wait: LONG,
    to_work: LONG,
    to_end: LONG,
    to_retry: (Duration::from_millis(5), Duration::from_millis(20)),
    to_look: Duration::from_millis(5),
    to_ask_again: Duration::from_millis(20),
    spare: 0,
};

struct Bench {
    dir: TempDir,
    registrations: Arc<AtomicUsize>,
    machines: Arc<dyn Machines>,
    x64: bool,
}

impl Bench {
    /// Everything a machine needs. The key keeper answers with `answers` in turn, and with the last one
    /// from then on.
    fn new(answers: Vec<Keeper>) -> Self {
        let dir = tempfile::tempdir().expect("a directory");
        for name in ["work", "log", "images/one"] {
            fs::create_dir_all(dir.path().join(name)).expect("a directory");
        }
        fs::write(dir.path().join("images/one/disk"), "image").expect("an image");
        fs::write(dir.path().join("images").join(CURRENT), "one\n").expect("its name");
        for name in fartlek_core::runner::log::file_names() {
            fs::write(dir.path().join("log").join(name), "").expect("a log");
        }
        let registrations = Arc::new(AtomicUsize::new(0));
        let listener = UnixListener::bind(dir.path().join("keeper")).expect("a socket");
        let given = registrations.clone();
        let answers: Vec<_> = answers
            .iter()
            .map(|answer| serde_json::to_vec(answer).expect("JSON"))
            .collect();
        tokio::spawn(async move {
            while let Ok((mut caller, _)) = listener.accept().await {
                let turn = given.fetch_add(1, Ordering::SeqCst);
                let answer = &answers[turn.min(answers.len() - 1)];
                caller.write_all(answer).await.expect("a caller");
            }
        });
        Self {
            dir,
            registrations,
            machines: fartlek_platform::native().machines,
            x64: false,
        }
    }

    /// Answers whoever wants to leave GitHub with `answers` in turn, and notes each time in `asked`. There is
    /// room again as soon as one has left.
    fn may_leave(&self, answers: Vec<Keeper>) {
        let listener = UnixListener::bind(leaving(&self.path("keeper"))).expect("a socket");
        let asked = self.path("asked");
        let no_room = no_room(&self.path("plan"));
        tokio::spawn(async move {
            for answer in answers {
                let (mut caller, _) = listener.accept().await.expect("a caller");
                let before = fs::read_to_string(&asked).unwrap_or_default();
                fs::write(&asked, before + "asked\n").expect("a note");
                if matches!(answer, Keeper::Left) {
                    fs::remove_file(&no_room).expect("it was there");
                }
                let answer = serde_json::to_vec(&answer).expect("JSON");
                caller.write_all(&answer).await.expect("a caller");
            }
        });
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.dir.path().join(name)
    }

    fn plan(&self) -> Plan {
        Plan {
            cpus: 2,
            memory: 1 << 30,
            disk: 1 << 20,
            time_limit: 60,
            images: self.path("images"),
            keeper: self.path("keeper"),
            work: self.path("work"),
            waiting: self.path("waiting"),
            x64: self.x64,
        }
    }

    /// Runs machines that are this shell script, until one does not get to listen. In the script `$work`
    /// is the directory for the disks and `$all` one where it can leave things.
    async fn run(&self, limits: Limits, script: &str) -> u8 {
        let program = self.path("machine");
        let text = format!(
            "#!/bin/sh\nPATH=/usr/bin:/bin\nwork='{}'\nall='{}'\nread -r order\n{script}\n",
            self.path("work").display(),
            self.dir.path().display()
        );
        fs::write(&program, text).expect("a script");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).expect("its mode");
        fs::write(self.path("plan"), serde_json::to_vec(&self.plan()).unwrap()).expect("a plan");
        fs::write(self.path("waiting"), "").expect("a file");
        let mut turns = Turns {
            plan_in: self.path("plan"),
            plan: self.plan(),
            env: BTreeMap::from([("A".to_owned(), "1".to_owned())]),
            limits,
            log: Writer::open(&self.path("log")).expect("a log"),
            machines: self.machines.clone(),
            child: vec!["/bin/sh".into(), program.into()],
        };
        let code = tokio::time::timeout(LONG, turns.machines())
            .await
            .expect("an end in time")
            .expect("no trouble");
        turns.log.finish(SystemTime::now());
        code
    }

    fn log(&self) -> String {
        fartlek_core::runner::log::file_names()
            .map(|name| fs::read_to_string(self.path("log").join(name)).expect("a log"))
            .collect()
    }

    fn lines(&self, name: &str) -> Vec<String> {
        let text = fs::read_to_string(self.path(name)).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }
}

fn registration() -> Keeper {
    Keeper::Registration("c2VjcmV0".to_owned())
}

/// Two machines that do as `script` says, and a third that ends at once, which ends the test.
fn twice(script: &str) -> String {
    format!("echo turn >>$all/turns\n[ $(wc -l <$all/turns) -gt 2 ] && exit 0\n{script}")
}

#[tokio::test]
async fn lnx_11_each_job_gets_a_machine_that_nothing_was_done_to() {
    let bench = Bench::new(vec![registration()]);
    fs::write(bench.path("work/disk"), "left by a crash").expect("a leftover");
    fs::write(bench.path("work/settings"), "left by a crash").expect("a leftover");
    let script = format!(
        "head -c 5 $work/disk >>$all/seen; echo >>$all/seen\n\
         tr -d '\\0' <$work/settings >>$all/settings; echo >>$all/settings\n\
         printf 'dirty' >$work/disk\n{LISTENING}\n{WORKING}\n{ENDED}"
    );
    assert_eq!(bench.run(LIMITS, &twice(&script)).await, 1);
    assert_eq!(bench.lines("seen"), ["image", "image"]);
    let settings = bench.lines("settings");
    assert!(settings[0].contains("\"registration\":\"c2VjcmV0\""));
    assert!(settings[0].contains("\"env\":{\"A\":\"1\"}"));
    assert_eq!(bench.registrations.load(Ordering::SeqCst), 3);
    let log = bench.log();
    assert_eq!(log.matches("Running job: scan\n").count(), 2, "{log}");
    assert!(!log.contains("c2VjcmV0"), "{log}");
}

#[tokio::test]
async fn lnx_13_a_job_is_stopped_at_the_time_limit() {
    let bench = Bench::new(vec![registration()]);
    let limits = Limits {
        to_work: SHORT,
        ..LIMITS
    };
    // The first never stops printing. The second says again and again that it begins.
    let script = format!(
        "{LISTENING}\n{WORKING}\n\
         [ $(wc -l <$all/turns) = 1 ] && exec yes\n\
         while sleep 0.05; do {LISTENING}; {WORKING}; done"
    );
    assert_eq!(bench.run(limits, &twice(&script)).await, 1);
    let log = bench.log();
    assert!(
        log.contains("longer than this runner's time limit"),
        "{log}"
    );
}

#[tokio::test]
async fn lnx_14_one_that_waited_too_long_is_replaced() {
    let bench = Bench::new(vec![registration()]);
    let limits = Limits {
        to_wait: SHORT,
        ..LIMITS
    };
    let script = twice(&format!("{LISTENING}\nexec sleep 60"));
    assert_eq!(bench.run(limits, &script).await, 1);
    assert_eq!(
        bench.log().matches("a fresh one takes its place").count(),
        2
    );
}

#[tokio::test]
async fn lnx_11_one_that_does_not_end_after_its_job_is_stopped() {
    let bench = Bench::new(vec![registration()]);
    let limits = Limits {
        to_end: SHORT,
        ..LIMITS
    };
    let script = twice(&format!("{LISTENING}\n{WORKING}\n{ENDED}\nexec sleep 60"));
    assert_eq!(bench.run(limits, &script).await, 1);
    assert_eq!(bench.log().matches("did not end by itself").count(), 2);
}

#[tokio::test]
async fn lnx_15_one_that_never_listens_is_a_death() {
    let bench = Bench::new(vec![registration()]);
    let script = "echo 'the disk cannot be used' >&2\nexit 1";
    assert_eq!(bench.run(LIMITS, script).await, 1);
    assert!(bench.log().contains("the disk cannot be used"));
    let limits = Limits {
        to_listen: SHORT,
        ..LIMITS
    };
    let bench = Bench::new(vec![registration()]);
    assert_eq!(bench.run(limits, "exec sleep 60").await, 1);
    assert!(bench.log().contains("did not start in time"));
}

#[tokio::test]
async fn lnx_35_it_waits_for_a_registration_and_says_why() {
    let refused = || Keeper::Refused("GitHub did not answer".to_owned());
    let bench = Bench::new(vec![refused(), refused(), refused(), registration()]);
    let script = "cp $all/waiting $all/waited; exit 1";
    assert_eq!(bench.run(LIMITS, script).await, 1);
    assert_eq!(bench.registrations.load(Ordering::SeqCst), 4);
    let log = bench.log();
    assert_eq!(log.matches("GitHub did not answer").count(), 1, "{log}");
    let waited = fs::read_to_string(bench.path("waited")).unwrap();
    assert_eq!(waited, "", "it is empty once there is a machine");
}

/// What the daemon would read while there is no machine.
async fn waits(bench: &Bench, limits: Limits) -> Waiting {
    let seen = Arc::new(Mutex::new(None));
    let look = async {
        loop {
            let text = fs::read(bench.path("waiting")).unwrap_or_default();
            if let Ok(waiting) = serde_json::from_slice(&text) {
                *seen.lock().expect("a place") = Some(waiting);
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::select! {
        () = look => {}
        _ = bench.run(limits, "touch $all/ran") => {}
    }
    assert!(!bench.path("ran").exists());
    seen.lock().expect("a place").clone().expect("a reason")
}

#[tokio::test]
async fn lnx_26_it_waits_for_room_for_its_whole_disk() {
    let bench = Bench::new(vec![registration()]);
    let limits = Limits {
        spare: u64::MAX,
        ..LIMITS
    };
    assert!(matches!(waits(&bench, limits).await, Waiting::NoSpace(_)));
    assert_eq!(bench.registrations.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn lnx_7_it_waits_for_an_image() {
    for name in ["", "two", "../one", ".", ".."] {
        let bench = Bench::new(vec![registration()]);
        fs::write(bench.path("images").join(CURRENT), name).expect("its name");
        let waiting = waits(&bench, LIMITS).await;
        assert!(
            matches!(waiting, Waiting::ImageMissing(_)),
            "{name}: {waiting:?}"
        );
    }
}

/// A runner for x64 waits for the translator, and then its machine gets it.
#[tokio::test]
async fn lnx_63_lnx_64_only_a_machine_for_x64_needs_the_translator_and_gets_it() {
    let mut bench = Bench::new(vec![registration()]);
    let fake = FakePlatform::new(bench.dir.path()).expect("a machine");
    fake.set_translator(false);
    bench.machines = fake.platform().machines;
    let script = twice(&format!("echo \"$order\" >>$all/orders\n{LISTENING}"));
    assert_eq!(bench.run(LIMITS, &script).await, 1);
    let orders = bench.lines("orders");
    assert!(orders[0].contains("\"translator\":false"), "{orders:?}");

    bench.x64 = true;
    let before = bench.registrations.load(Ordering::SeqCst);
    let waiting = waits(&bench, LIMITS).await;
    assert!(matches!(waiting, Waiting::NoTranslator(_)), "{waiting:?}");
    assert_eq!(bench.registrations.load(Ordering::SeqCst), before);

    fake.set_translator(true);
    fs::remove_file(bench.path("turns")).expect("it was there");
    fs::remove_file(bench.path("orders")).expect("it was there");
    assert_eq!(bench.run(LIMITS, &script).await, 1);
    let orders = bench.lines("orders");
    assert!(orders[0].contains("\"translator\":true"), "{orders:?}");
}

/// The services and the key keeper of an earlier version go on after an upgrade, and refuse what they do
/// not know.
#[test]
fn lnx_60_what_is_written_for_arm64_is_as_it_was_before_there_was_x64() {
    let bench_plan = |x64| Plan {
        cpus: 1,
        memory: 1,
        disk: 1,
        time_limit: 1,
        images: "/i".into(),
        keeper: "/k".into(),
        work: "/w".into(),
        waiting: "/f".into(),
        x64,
    };
    let registered = |x64| crate::keeper::Registered {
        name: "scan".to_owned(),
        target: "pretend-person/app".to_owned(),
        group: None,
        mark: String::new(),
        labels: vec![],
        x64,
    };
    for x64 in [false, true] {
        let plan = serde_json::to_string(&bench_plan(x64)).unwrap();
        let runner = serde_json::to_string(&registered(x64)).unwrap();
        for text in [&plan, &runner] {
            assert_eq!(text.contains("x64"), x64, "{text}");
        }
        assert_eq!(
            serde_json::from_str::<Plan>(&plan).unwrap(),
            bench_plan(x64)
        );
        let read: crate::keeper::Registered = serde_json::from_str(&runner).unwrap();
        assert_eq!(read, registered(x64));
    }
}

/// While others use the memory it registers nothing, and it goes on when they have ended.
#[tokio::test]
async fn lnx_8_without_memory_there_is_no_machine_until_there_is() {
    let bench = Bench::new(vec![registration()]);
    fs::write(no_room(&bench.path("plan")), "").expect("a file");
    assert!(matches!(waits(&bench, LIMITS).await, Waiting::NoMemory(_)));
    assert_eq!(bench.registrations.load(Ordering::SeqCst), 0);
    let room = async {
        tokio::time::sleep(SHORT).await;
        fs::remove_file(no_room(&bench.path("plan"))).expect("it was there");
        std::future::pending::<()>().await;
    };
    tokio::select! {
        () = room => {}
        code = bench.run(LIMITS, "touch $all/ran") => assert_eq!(code, 1),
    }
    assert!(bench.path("ran").exists());
}

/// GitHub is asked until it lets the machine go, and only then is the machine stopped.
#[tokio::test]
async fn lnx_9_a_waiting_machine_makes_room_once_github_has_let_it_go() {
    let bench = Bench::new(vec![registration()]);
    let refused = || Keeper::Refused("GitHub is away".to_owned());
    bench.may_leave(vec![refused(), Keeper::Left]);
    let script = format!(
        "echo turn >>$all/turns\n[ $(wc -l <$all/turns) -gt 1 ] && exit 0\n\
         touch $all/plan.no-room\n{LISTENING}\nexec sleep 60"
    );
    assert_eq!(bench.run(LIMITS, &script).await, 1);
    assert_eq!(bench.lines("asked").len(), 2);
    let log = bench.log();
    assert!(log.contains("stopped, because the jobs of other"), "{log}");
}

#[tokio::test]
async fn lnx_9_a_machine_with_a_job_is_left_alone() {
    let bench = Bench::new(vec![registration()]);
    // GitHub gave it the job a moment before it was to go.
    bench.may_leave(vec![Keeper::Works]);
    let script = format!(
        "echo turn >>$all/turns\n[ $(wc -l <$all/turns) -gt 1 ] && exit 0\n\
         touch $all/plan.no-room\n{LISTENING}\n\
         while ! [ -e $all/asked ]; do sleep 0.01; done\n\
         {WORKING}\nsleep 0.2\nrm $all/plan.no-room\n{ENDED}"
    );
    assert_eq!(bench.run(LIMITS, &script).await, 1);
    let log = bench.log();
    assert!(log.contains("completed with result: Succeeded"), "{log}");
    assert!(!log.contains("was stopped"), "{log}");
    assert_eq!(bench.lines("asked").len(), 1);
}

#[test]
fn lnx_3_what_a_person_sets_is_in_the_plan() {
    let limits = Limits::of(&Plan {
        cpus: 1,
        memory: 1,
        disk: 1,
        time_limit: 7200,
        images: Path::new("/i").into(),
        keeper: Path::new("/k").into(),
        work: Path::new("/w").into(),
        waiting: Path::new("/w/waiting").into(),
        x64: false,
    });
    assert_eq!(limits.to_work, Duration::from_secs(7200));
}

#[tokio::test]
async fn lnx_3_a_change_holds_from_the_next_machine_on() {
    let bench = Bench::new(vec![registration()]);
    // The first machine is running while somebody changes the plan.
    let plan = Plan {
        cpus: 7,
        ..bench.plan()
    };
    fs::write(bench.path("new"), serde_json::to_vec(&plan).unwrap()).unwrap();
    let script = format!("echo \"$order\" >>$all/orders\ncp $all/new $all/plan\n{LISTENING}");
    assert_eq!(bench.run(LIMITS, &twice(&script)).await, 1);
    let orders = bench.lines("orders");
    assert!(orders[0].contains("\"cpus\":2"), "{orders:?}");
    assert!(orders[1].contains("\"cpus\":7"), "{orders:?}");
}
