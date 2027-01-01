//! What a runner's output says about what it does (RUN-80 to RUN-82, RUN-84).
//!
//! GitHub's runner prints a line when it is ready for jobs, and one when a job starts and when it
//! ends. `specs/runners/upstream.md` has them. Everything else that it prints means nothing here.
//!
//! The same output holds whatever else reaches it, and a job can write to its runner's log. So a
//! line is only what somebody said. A made-up one can make the state and the history of its own
//! runner wrong, and nothing here lets it do more: what is held of a line and of a job's name is
//! limited, no name can do anything to whoever shows it, and no time is in the future.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::log::{LONGEST_PIECE, Piece};

/// How long the history of a job is kept after its end (RUN-83).
pub const JOBS_KEPT_FOR: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// A line with a job's name that is longer than this is not recognised, whether it starts or ends
/// the job. In bytes.
const LONGEST_NAME: usize = LONGEST_PIECE;

/// How much of a job's name is kept, in characters.
const KEPT_NAME: usize = 200;

/// The most that is held of one line. Around a job's name there is never this much.
const LONGEST_LINE: usize = LONGEST_NAME + 256;

/// How a job ended, as GitHub's runner says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobResult {
    Succeeded,
    SucceededWithIssues,
    Failed,
    Canceled,
    Skipped,
    Abandoned,
    /// The runner did not say, or said something that this version of Fartlek does not know.
    Unknown,
}

impl JobResult {
    pub const ALL: [Self; 7] = [
        Self::Succeeded,
        Self::SucceededWithIssues,
        Self::Failed,
        Self::Canceled,
        Self::Skipped,
        Self::Abandoned,
        Self::Unknown,
    ];

    /// Its name for programs and in the store. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::SucceededWithIssues => "succeeded-with-issues",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
            Self::Skipped => "skipped",
            Self::Abandoned => "abandoned",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|result| result.name() == name)
    }

    /// Reads what the runner prints, which is the name of a `TaskResult`.
    fn said(word: &str) -> Self {
        match word {
            "Succeeded" => Self::Succeeded,
            "SucceededWithIssues" => Self::SucceededWithIssues,
            "Failed" => Self::Failed,
            "Canceled" => Self::Canceled,
            "Skipped" => Self::Skipped,
            "Abandoned" => Self::Abandoned,
            _ => Self::Unknown,
        }
    }
}

/// A job, as far as its runner said anything about it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    /// Whoever wrote the workflow chose it. It is safe to show.
    pub name: String,
    pub started_at: SystemTime,
    /// `None` while it runs.
    pub ended: Option<JobEnded>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JobEnded {
    /// Without a result, this is when it was clear that it does not run any more.
    pub at: SystemTime,
    pub result: JobResult,
}

/// How much of a runner's output could be understood since it was last started. A runner that has
/// printed things and never anything that is known may be one that prints something else than it
/// used to (RUN-82).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Output {
    /// It has printed nothing.
    #[default]
    Nothing,
    /// It has printed something, and nothing of it was recognised. That is also so for a moment
    /// after each start.
    Unrecognised,
    /// Something was recognised.
    Recognised,
}

impl Output {
    pub const ALL: [Self; 3] = [Self::Nothing, Self::Unrecognised, Self::Recognised];

    /// Its name in the store. It never changes.
    pub fn name(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::Unrecognised => "unrecognised",
            Self::Recognised => "recognised",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|output| output.name() == name)
    }
}

/// Why a runner cannot work with its registration any more (RUN-42).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    /// GitHub does not accept it.
    OnGithub,
    /// It is not on this machine.
    Here,
}

impl Lost {
    /// Completes "because …".
    pub fn why(self) -> &'static str {
        match self {
            Self::OnGithub => "GitHub does not know its registration any more",
            Self::Here => "its registration is gone from this machine",
        }
    }

    /// Reads what GitHub's runner prints before it ends because of that. These lines have no time.
    /// A job can print the same, so this counts only for a runner that has then ended.
    ///
    /// They are from `src/Runner.Listener` in GitHub's runner: `MessageListener.cs`, which
    /// `BrokerMessageListener.cs` repeats, `Runner.cs` and `Program.cs`.
    fn read(line: &[u8]) -> Option<Self> {
        const ON_GITHUB: [&[u8]; 2] = [
            b"Failed to create a session. The runner registration has been deleted from the server,",
            b"The runner no longer exists on the server.",
        ];
        const HERE: &[u8] = b"An error occurred: Not configured.";
        if ON_GITHUB.iter().any(|start| line.starts_with(start)) {
            return Some(Self::OnGithub);
        }
        line.starts_with(HERE).then_some(Self::Here)
    }
}

/// A line that means something.
#[derive(Debug, PartialEq, Eq)]
enum Said {
    Listening,
    Started(String),
    Ended(String, JobResult),
    /// The name of the job that has ended goes on in the next line, where the result is too.
    Ending(String),
}

impl Said {
    /// `None` for a line that is not recognised (RUN-82). One that is begins with the time, so that
    /// a line that only quotes one is none.
    fn read(line: &[u8]) -> Option<Self> {
        let line = after_time(line)?;
        if line == b"Listening for Jobs" {
            return Some(Self::Listening);
        }
        if let Some(job) = line.strip_prefix(b"Running job: ") {
            return name(job).map(Self::Started);
        }
        let job = line.strip_prefix(b"Job ")?;
        match result(job) {
            Some((job, result)) => Some(Self::Ended(name(job)?, result)),
            None => name(job).map(Self::Ending),
        }
    }
}

/// What comes after `2026-12-29 17:18:00Z: `.
fn after_time(line: &[u8]) -> Option<&[u8]> {
    const TIME: &[u8] = b"0000-00-00 00:00:00Z: ";
    let (time, rest) = line.split_at_checked(TIME.len())?;
    let fits = |(found, expected): (&u8, &u8)| match expected {
        b'0' => found.is_ascii_digit(),
        expected => found == expected,
    };
    time.iter().zip(TIME).all(fits).then_some(rest)
}

/// Splits the end of the line that ends a job from what is before it. The job's name may contain
/// the same words, so the last ones count.
fn result(line: &[u8]) -> Option<(&[u8], JobResult)> {
    const BEFORE: &[u8] = b" completed with result: ";
    let at = line
        .windows(BEFORE.len())
        .rposition(|part| part == BEFORE)?;
    let word = std::str::from_utf8(&line[at + BEFORE.len()..]).ok()?;
    let is_word = !word.is_empty() && word.bytes().all(|c| c.is_ascii_alphabetic());
    is_word.then(|| (&line[..at], JobResult::said(word)))
}

/// Makes a job's name fit to be kept and shown.
fn name(name: &[u8]) -> Option<String> {
    if name.len() > LONGEST_NAME {
        return None;
    }
    let name = String::from_utf8_lossy(name);
    let name = name.trim();
    if name.is_empty() {
        return Some("(no name)".to_owned());
    }
    let mut characters = name.chars();
    let shown = |c: char| if is_active(c) { '\u{fffd}' } else { c };
    let mut kept: String = characters.by_ref().take(KEPT_NAME).map(shown).collect();
    if characters.next().is_some() {
        kept.push('…');
    }
    Some(kept)
}

/// Whether a terminal would do something else with it than show it. The last ones change the order
/// in which text is shown, so that it reads as something that it is not.
fn is_active(c: char) -> bool {
    c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// Follows what one runner prints, piece by piece.
#[derive(Clone, Debug, Default)]
pub struct Hearing {
    /// The line so far, and whether it is too long to mean anything.
    line: Vec<u8>,
    too_long: bool,
    /// The job that runs.
    job: Option<Job>,
    /// Whether the name of the job that has ended goes on.
    ending: bool,
    /// Whether it has said that its registration is no use, and not that it is listening after that.
    lost: Option<Lost>,
}

/// What came of listening for a while.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct News {
    /// The jobs that ended, in that order.
    pub ended: Vec<Job>,
    /// Since when it does what it does now, if it has said anything about that.
    pub since: Option<SystemTime>,
    /// Whether it has printed anything at all.
    pub printed: bool,
    /// Whether something is missing, and nothing after that says what it does (RUN-99). `since` is
    /// `None` then.
    pub missed: bool,
}

impl Hearing {
    /// Goes on with a runner that runs this job.
    pub fn new(job: Option<Job>) -> Self {
        Self {
            job,
            ..Self::default()
        }
    }

    /// The job that it runs, as far as anyone knows.
    pub fn job(&self) -> Option<&Job> {
        self.job.as_ref()
    }

    /// Why its registration is no use any more, if it has said so since it was last listening.
    pub fn lost(&self) -> Option<Lost> {
        self.lost
    }

    /// It is stopped, and may have another registration when it starts the next time.
    pub fn is_stopped(&mut self) {
        self.lost = None;
    }

    /// Takes in what it printed next. Returns whether that ended a line.
    pub fn take(&mut self, piece: &Piece<'_>, now: SystemTime, news: &mut News) -> bool {
        news.printed |= !piece.text.is_empty();
        if self.line.len() + piece.text.len() > LONGEST_LINE {
            self.too_long = true;
            self.line.clear();
        }
        if !self.too_long {
            self.line.extend_from_slice(piece.text);
        }
        if !piece.ends_line {
            return false;
        }
        if !self.too_long {
            // Whoever wrote the log may have made the time up.
            let time = (UNIX_EPOCH + Duration::from_millis(piece.time)).min(now);
            let line = std::mem::take(&mut self.line);
            self.hear(&line, time, news);
        }
        self.too_long = false;
        true
    }

    /// Something is missing here. The job that it ran may have ended, and it may run another one
    /// (RUN-99). Which one that was stays known, for the case that its end comes.
    pub fn missed(&mut self, news: &mut News) {
        self.forget_line();
        news.since = None;
        news.missed = true;
    }

    fn forget_line(&mut self) {
        self.line.clear();
        self.too_long = false;
        self.ending = false;
    }

    /// The runner's process has ended, so its job does not run any more, whatever it said.
    pub fn end(&mut self, now: SystemTime) -> Option<Job> {
        self.forget_line();
        self.end_job(JobResult::Unknown, now)
    }

    fn hear(&mut self, line: &[u8], time: SystemTime, news: &mut News) {
        if let Some(lost) = Lost::read(line) {
            // The first says more. After it the runner deletes its files, and misses them the next
            // time.
            self.lost.get_or_insert(lost);
            return;
        }
        let job = self.job.as_ref().map(|job| job.name.as_str());
        let said = Said::read(line);
        if said.is_some() {
            self.lost = None;
        }
        let ended = match said {
            // It does not say so for every job that has ended. If it is ready for the next one, or
            // has it, the last one is over.
            Some(Said::Listening) => self.end_job(JobResult::Unknown, time),
            Some(Said::Started(name)) => {
                let ended = self.end_job(JobResult::Unknown, time);
                self.job = Some(Job {
                    name,
                    started_at: time,
                    ended: None,
                });
                ended
            }
            Some(Said::Ended(name, result)) => {
                // It runs one job at a time. So if this is the end of another one, something was
                // missed, and that one does not run any more either.
                let is_it = job == Some(&*name);
                let result = if is_it { result } else { JobResult::Unknown };
                self.end_job(result, time)
            }
            Some(Said::Ending(name)) => {
                // Without a job, its start may have been missed.
                self.ending = job.is_none_or(|job| job == name);
                return;
            }
            None => match result(line) {
                Some((_, result)) if self.ending => self.end_job(result, time),
                _ => return,
            },
        };
        self.ending = false;
        news.ended.extend(ended);
        news.since = Some(time);
        news.missed = false;
    }

    fn end_job(&mut self, result: JobResult, at: SystemTime) -> Option<Job> {
        let mut job = self.job.take()?;
        let at = at.max(job.started_at);
        job.ended = Some(JobEnded { at, result });
        Some(job)
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write;
    use std::fs;
    use std::path::Path;

    use super::*;

    const START: u64 = 1_798_564_680_000;

    fn at(milliseconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_millis(milliseconds)
    }

    /// Listens to lines that come a second apart.
    struct Listener {
        hearing: Hearing,
        news: News,
        time: u64,
    }

    impl Listener {
        fn new() -> Self {
            Self {
                hearing: Hearing::default(),
                news: News::default(),
                time: START,
            }
        }

        fn hear(&mut self, line: impl AsRef<[u8]>) {
            let piece = Piece {
                time: self.time,
                ends_line: true,
                text: line.as_ref(),
            };
            let now = at(self.time);
            assert!(self.hearing.take(&piece, now, &mut self.news));
            self.time += 1000;
        }

        fn job(&self) -> Option<&str> {
            self.hearing.job().map(|job| &*job.name)
        }

        /// The names and results of the jobs that have ended.
        fn ended(&self) -> Vec<(&str, JobResult)> {
            let ended = self.news.ended.iter();
            let ended = ended.map(|job| (&*job.name, job.ended.unwrap().result));
            ended.collect()
        }
    }

    fn started(job: &str) -> String {
        format!("2026-12-29 17:18:00Z: Running job: {job}")
    }

    fn ended(job: &str, result: &str) -> String {
        format!("2026-12-29 17:18:00Z: Job {job} completed with result: {result}")
    }

    const LISTENING: &str = "2026-12-29 17:18:00Z: Listening for Jobs";

    /// What a whole output is taken for: each line that changed something, and the jobs.
    fn transcript(output: &str) -> String {
        let mut listener = Listener::new();
        let mut page = String::new();
        for line in output.lines() {
            listener.news.since = None;
            let lost = listener.hearing.lost();
            listener.hear(line);
            if let (None, Some(lost)) = (lost, listener.hearing.lost()) {
                writeln!(page, "{line}\n    lost: {}", lost.why()).unwrap();
            }
            if listener.news.since.is_some() {
                let state = match listener.job() {
                    Some(job) => format!("busy with {job}"),
                    None => "idle".to_owned(),
                };
                writeln!(page, "{line}\n    {state}").unwrap();
            }
        }
        writeln!(page, "\nJobs").unwrap();
        let running = listener.hearing.job().into_iter();
        for job in listener.news.ended.iter().chain(running) {
            let since = |time: SystemTime| time.duration_since(at(START)).unwrap().as_secs();
            let end = match job.ended {
                Some(end) => format!("line {}: {}", since(end.at) + 1, end.result.name()),
                None => "running".to_owned(),
            };
            let start = since(job.started_at) + 1;
            writeln!(page, "    {} from line {start} to {end}", job.name).unwrap();
        }
        page
    }

    /// Every output in `fixtures/runner-output`, whoever it is from.
    #[test]
    fn run_80_run_81_an_output_gives_the_states_and_the_jobs_that_are_beside_it() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/runner-output");
        let mut count = 0;
        for from in ["made-from-source", "recorded"] {
            for entry in fs::read_dir(fixtures.join(from)).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_none_or(|extension| extension != "txt") {
                    continue;
                }
                let output = fs::read(&path).unwrap();
                let found = transcript(&String::from_utf8_lossy(&output));
                let expected = fs::read_to_string(path.with_extension("expected"));
                let expected = expected.unwrap_or_default();
                assert_eq!(found, expected, "{path:?} should have beside it:\n{found}");
                count += 1;
            }
        }
        assert!(count >= 4, "{count}");
    }

    #[test]
    fn run_80_a_job_is_known_from_its_start_to_its_end() {
        let mut listener = Listener::new();
        listener.hear(LISTENING);
        assert_eq!(listener.news.since, Some(at(START)));
        listener.hear(started("build"));
        assert_eq!(listener.job(), Some("build"));
        assert_eq!(listener.news.since, Some(at(START + 1000)));
        listener.hear("anything");
        listener.hear(ended("build", "Failed"));
        assert_eq!(listener.job(), None);
        let build = Job {
            name: "build".to_owned(),
            started_at: at(START + 1000),
            ended: Some(JobEnded {
                at: at(START + 3000),
                result: JobResult::Failed,
            }),
        };
        assert_eq!(listener.news.ended, [build]);
    }

    /// GitHub leaves almost anything in a job's name.
    #[test]
    fn run_80_a_job_can_have_any_name() {
        let long = "日".repeat(KEPT_NAME + 1);
        let cut = format!("{}…", "日".repeat(KEPT_NAME));
        for (name, kept) in [
            (
                "build (macos-14, 3.12) / test: a",
                "build (macos-14, 3.12) / test: a",
            ),
            (
                "x completed with result: Failed",
                "x completed with result: Failed",
            ),
            ("Job", "Job"),
            ("", "(no name)"),
            ("a\x1b[2J\tb\u{202e}c", "a\u{fffd}[2J\u{fffd}b\u{fffd}c"),
            (&long, &cut),
        ] {
            let mut listener = Listener::new();
            listener.hear(started(name));
            assert_eq!(listener.job(), Some(kept));
            listener.hear(ended(name, "Succeeded"));
            assert_eq!(listener.ended(), [(kept, JobResult::Succeeded)]);
        }
        // No text at all.
        let mut listener = Listener::new();
        listener.hear([started("a").as_bytes(), b"\xff"].concat());
        assert_eq!(listener.job(), Some("a\u{fffd}"));
    }

    #[test]
    fn run_80_a_name_of_several_lines_ends_with_its_last() {
        let mut listener = Listener::new();
        for line in started("a\nb\nc").lines() {
            listener.hear(line);
        }
        assert_eq!(listener.job(), Some("a"));
        // Not the end of anything: nothing said that the job is ending.
        listener.hear("c completed with result: Failed");
        assert_eq!(listener.job(), Some("a"));
        for line in ended("a\nb\nc", "Failed").lines() {
            assert_eq!(listener.job(), Some("a"));
            listener.hear(line);
        }
        assert_eq!(listener.ended(), [("a", JobResult::Failed)]);
    }

    #[test]
    fn run_80_every_result_that_the_runner_knows_is_told_apart() {
        for (word, name) in [
            ("Succeeded", "succeeded"),
            ("SucceededWithIssues", "succeeded-with-issues"),
            ("Failed", "failed"),
            ("Canceled", "canceled"),
            ("Skipped", "skipped"),
            ("Abandoned", "abandoned"),
            ("Exploded", "unknown"),
        ] {
            let mut listener = Listener::new();
            listener.hear(started("a"));
            listener.hear(ended("a", word));
            let result = listener.ended()[0].1;
            assert_eq!(result.name(), name);
            assert_eq!(JobResult::from_name(name), Some(result));
        }
    }

    /// GitHub's runner says nothing about the end of a job that it could not begin with.
    #[test]
    fn run_81_a_job_whose_end_was_not_printed_ends_with_whatever_comes_next() {
        for next in [LISTENING, &started("next"), &ended("other", "Succeeded")] {
            let mut listener = Listener::new();
            listener.hear(started("a"));
            listener.hear(next);
            assert_eq!(listener.ended(), [("a", JobResult::Unknown)], "{next}");
            assert_eq!(listener.job().is_some(), next == started("next"));
        }
        let mut listener = Listener::new();
        listener.hear(started("a"));
        let ended = listener.hearing.end(at(START + 5000)).unwrap().ended;
        assert_eq!(ended.unwrap().result, JobResult::Unknown);
        assert_eq!(listener.hearing.end(at(START + 5000)), None);
    }

    #[test]
    fn run_99_after_a_gap_nothing_is_known_until_one_of_three_lines() {
        let split_end = ended("b\nc", "Succeeded");
        for before in [None, Some("a")] {
            for (line, runs) in [
                (LISTENING, None),
                (&*started("b"), Some("b")),
                (&*ended("b", "Succeeded"), None),
                // The end of a job whose name has several lines.
                (&*split_end, None),
            ] {
                if before.is_some() && line == split_end {
                    continue;
                }
                let mut listener = Listener::new();
                listener.hear(before.map_or(LISTENING.to_owned(), started));
                listener.hearing.missed(&mut listener.news);
                assert!(listener.news.missed);
                assert_eq!(listener.news.since, None, "what came before does not count");
                listener.hear("anything");
                assert!(listener.news.missed);
                for line in line.lines() {
                    listener.hear(line);
                }
                assert!(!listener.news.missed, "{line}");
                assert!(listener.news.since.is_some());
                assert_eq!(listener.job(), runs, "{line}");
                // Nobody heard `b` start, so it is in no history as one that ended.
                let expected: Vec<_> = before
                    .map(|job| (job, JobResult::Unknown))
                    .into_iter()
                    .collect();
                assert_eq!(listener.ended(), expected, "{line}");
            }
        }
        // The job that was known before the gap ends after it.
        let mut listener = Listener::new();
        listener.hear(started("a"));
        listener.hearing.missed(&mut listener.news);
        listener.hear(ended("a", "Succeeded"));
        assert_eq!(listener.ended(), [("a", JobResult::Succeeded)]);
    }

    #[test]
    fn run_42_a_lost_registration_is_known_from_what_the_runner_says_last() {
        for (line, lost) in [
            (
                "Failed to create a session. The runner registration has been deleted from the \
                 server, please re-configure. Runner registrations are automatically deleted for \
                 runners that have not connected to the service recently.",
                Some(Lost::OnGithub),
            ),
            (
                "The runner no longer exists on the server. Please reconfigure the runner.",
                Some(Lost::OnGithub),
            ),
            (
                "The runner no longer exists on the server. Cleaning up local configuration.",
                Some(Lost::OnGithub),
            ),
            (
                "An error occurred: Not configured. Run config.(sh/cmd) to configure the runner.",
                Some(Lost::Here),
            ),
            ("An error occurred: Something else.", None),
            ("Failed to create session. The network is down.", None),
            ("echo The runner no longer exists on the server.", None),
            (
                "2026-12-29 17:18:00Z: Runner connect error: x. Retrying until reconnected.",
                None,
            ),
        ] {
            let mut listener = Listener::new();
            listener.hear(LISTENING);
            listener.news = News::default();
            listener.hear(line);
            assert_eq!(listener.hearing.lost(), lost, "{line}");
            // It is no state of the runner, and ends no job.
            assert_eq!(listener.news.since, None);
            listener.hear("Runner listener exit with 0 return code, stop the service.");
            assert_eq!(listener.hearing.lost(), lost);
            listener.hearing.end(at(START));
            assert_eq!(listener.hearing.lost(), lost);
            listener.hear(LISTENING);
            assert_eq!(listener.hearing.lost(), None, "it works after all");
            listener.hear(line);
            listener.hearing.is_stopped();
            assert_eq!(listener.hearing.lost(), None);
        }
    }

    #[test]
    fn run_82_a_line_that_is_not_recognised_changes_nothing() {
        let other = [
            "",
            "√ Connected to GitHub",
            "Listening for Jobs",
            "Running job: b",
            "Job a completed with result: Failed",
            "2026-12-29T17:18:00Z: Running job: b",
            "2026-12-29 17:18:00Z:Running job: b",
            " 2026-12-29 17:18:00Z: Running job: b",
            "2026-12-29 17:18:00Z: Running job:b",
            "2026-12-29 17:18:00Z: Running jobs: b",
            "2026-12-29 17:18:00Z: Listening for Jobs.",
            "2026-12-29 17:18:00Z: Runner reconnected.",
            "2026-12-29 17:18:00Z: Job b is over",
            "[WORKER 2026-12-29 17:18:00Z INFO x] 2026-12-29 17:18:00Z: Running job: b",
            "2026-12-29 17:18:0",
            "日本-日本日本日本日本日本",
        ];
        let mut listener = Listener::new();
        listener.hear(started("a"));
        let before = std::mem::take(&mut listener.news).since;
        assert!(before.is_some());
        for line in other {
            listener.hear(line);
            assert_eq!(listener.news.since, None, "{line}");
            assert_eq!(listener.job(), Some("a"), "{line}");
        }
        assert!(listener.news.printed);
        listener.hear(ended("a", "Succeeded"));
        assert_eq!(listener.ended(), [("a", JobResult::Succeeded)]);
    }

    #[test]
    fn run_80_a_line_in_pieces_is_one_line_and_an_endless_one_holds_no_memory() {
        let mut listener = Listener::new();
        let mut news = News::default();
        let line = started("build");
        let now = at(START);
        for (index, byte) in line.bytes().enumerate() {
            let piece = Piece {
                time: START,
                ends_line: index + 1 == line.len(),
                text: &[byte],
            };
            let ends = listener.hearing.take(&piece, now, &mut news);
            assert_eq!(ends, piece.ends_line);
        }
        assert_eq!(listener.job(), Some("build"));

        let text = [b'a'; LONGEST_PIECE];
        for ends_line in std::iter::repeat_n(false, 1000).chain([true]) {
            let piece = Piece {
                time: START,
                ends_line,
                text: &text,
            };
            listener.hearing.take(&piece, now, &mut news);
            assert!(listener.hearing.line.capacity() <= LONGEST_LINE * 2);
        }
        listener.hear(ended("build", "Succeeded"));
        assert_eq!(listener.ended(), [("build", JobResult::Succeeded)]);

        // Too long to be told apart from a line that is no use to anyone, at both ends.
        let endless = "a".repeat(LONGEST_NAME + 1);
        listener.hear(started(&endless));
        listener.hear(ended(&endless, "Succeeded"));
        assert_eq!(listener.job(), None);
        assert_eq!(listener.ended().len(), 1);
        listener.hear(started(&endless[1..]));
        assert!(listener.job().is_some());
    }

    #[test]
    fn run_84_a_made_up_time_is_never_in_the_future_and_no_job_ends_before_it_starts() {
        let mut hearing = Hearing::default();
        let mut news = News::default();
        let now = at(START);
        let mut hear = |line: String, time| {
            let piece = Piece {
                time,
                ends_line: true,
                text: line.as_bytes(),
            };
            hearing.take(&piece, now, &mut news);
        };
        hear(started("a"), super::super::log::LATEST);
        hear(ended("a", "Succeeded"), 0);
        assert_eq!(news.ended[0].started_at, now);
        assert_eq!(news.ended[0].ended.unwrap().at, now);
    }

    #[test]
    fn run_83_history_is_kept_as_long_as_the_spec_says() {
        let spec = include_str!("../../../../../specs/runners/spec.md");
        let days = JOBS_KEPT_FOR.as_secs() / 86_400;
        assert!(spec.contains(&format!("Job history is kept for {days} days.")));
    }

    #[test]
    fn run_82_names_in_the_store_can_be_read_back() {
        for output in Output::ALL {
            assert_eq!(Output::from_name(output.name()), Some(output));
        }
        assert_eq!(Output::from_name("x"), None);
        assert_eq!(JobResult::from_name("x"), None);
    }
}
