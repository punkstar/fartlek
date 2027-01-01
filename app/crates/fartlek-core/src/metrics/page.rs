//! The page, in Prometheus's text format, version 0.0.4 (MET-10, MET-20, MET-21).
//!
//! Anybody who can reach it can read it, so nothing is on it but what this file writes (MET-14).

use std::fmt::{Display, Write};
use std::time::{Duration, SystemTime};

use super::Counts;
use super::counts::STEPS;
use crate::runner::{JobResult, Runner, State};

/// Everything that is on the page.
pub struct Page<'a> {
    pub version: &'a str,
    /// `macos` or `linux`.
    pub platform: &'a str,
    pub simulated: bool,
    pub started_at: SystemTime,
    pub runners: Vec<RunnerCounted<'a>>,
    pub storage: StorageSeen,
}

pub struct RunnerCounted<'a> {
    pub runner: &'a Runner,
    pub counts: Counts,
}

/// The storage root when somebody looked last.
pub struct StorageSeen {
    pub available: bool,
    pub free_bytes: Option<u64>,
}

/// Writes the page.
pub fn write(page: &Page<'_>) -> String {
    let mut text = Text::default();
    let runners = &page.runners;

    text.metric(
        "build_info",
        "gauge",
        "The version of the daemon. Always 1.",
    );
    let simulated = page.simulated.to_string();
    let labels = [
        ("version", page.version),
        ("platform", page.platform),
        ("simulated", &simulated),
    ];
    text.sample("", &labels, 1);
    text.metric(
        "daemon_start_time_seconds",
        "gauge",
        "When the daemon started, in seconds since 1970.",
    );
    text.sample("", &[], seconds(page.started_at));

    text.metric("runner_info", "gauge", "What a runner is. Always 1.");
    for RunnerCounted { runner, .. } in runners {
        let identity = runner.identity();
        let kind = match (identity.linux(), identity.gui()) {
            (true, _) => "linux",
            (false, true) => "gui",
            (false, false) => "plain",
        };
        let labels = [
            ("runner", runner.name().as_str()),
            ("pool", identity.pool().map_or("", |pool| pool.as_str())),
            ("account", identity.account().as_str()),
            ("kind", kind),
        ];
        text.sample("", &labels, 1);
    }
    text.metric(
        "runner_state",
        "gauge",
        "1 for the state that a runner is in, and 0 for the others.",
    );
    for RunnerCounted { runner, .. } in runners {
        for state in State::NAMES {
            let labels = [("runner", runner.name().as_str()), ("state", state)];
            text.sample("", &labels, u8::from(state == runner.state().name()));
        }
    }
    text.metric(
        "runner_state_since_seconds",
        "gauge",
        "When a runner came into its state, in seconds since 1970.",
    );
    for RunnerCounted { runner, .. } in runners {
        let labels = [("runner", runner.name().as_str())];
        text.sample("", &labels, seconds(runner.since()));
    }

    text.metric(
        "jobs_started_total",
        "counter",
        "Jobs that a runner started.",
    );
    for RunnerCounted { runner, counts } in runners {
        let labels = [("runner", runner.name().as_str())];
        text.sample("", &labels, counts.started);
    }
    text.metric(
        "jobs_finished_total",
        "counter",
        "Jobs of a runner that ended, by their result.",
    );
    for RunnerCounted { runner, counts } in runners {
        for (result, count) in JobResult::ALL.into_iter().zip(counts.finished) {
            let labels = [
                ("runner", runner.name().as_str()),
                ("result", result.name()),
            ];
            text.sample("", &labels, count);
        }
    }
    text.metric(
        "job_duration_seconds",
        "histogram",
        "How long the jobs of a runner took that ended with a known result.",
    );
    for RunnerCounted { runner, counts } in runners {
        let runner = ("runner", runner.name().as_str());
        let mut so_far = 0;
        for (step, count) in STEPS.into_iter().zip(counts.took) {
            so_far += count;
            text.sample("_bucket", &[runner, ("le", &step.to_string())], so_far);
        }
        text.sample("_bucket", &[runner, ("le", "+Inf")], counts.measured);
        text.sample("_sum", &[runner], in_seconds(counts.together));
        text.sample("_count", &[runner], counts.measured);
    }

    text.metric(
        "storage_available",
        "gauge",
        "1 when the storage root is there, and 0 when it is not.",
    );
    text.sample("", &[], u8::from(page.storage.available));
    if let Some(free) = page.storage.free_bytes {
        text.metric(
            "storage_free_bytes",
            "gauge",
            "Free space on the volume of the storage root.",
        );
        text.sample("", &[], free);
    }
    text.page
}

#[derive(Default)]
struct Text {
    page: String,
    /// The metric whose samples come next.
    name: &'static str,
}

impl Text {
    fn metric(&mut self, name: &'static str, kind: &str, help: &str) {
        self.name = name;
        self.line(format_args!("# HELP fartlek_{name} {help}"));
        self.line(format_args!("# TYPE fartlek_{name} {kind}"));
    }

    fn sample(&mut self, suffix: &str, labels: &[(&str, &str)], value: impl Display) {
        let labels: Vec<_> = labels
            .iter()
            .map(|(name, value)| format!("{name}=\"{}\"", escaped(value)))
            .collect();
        let labels = match labels.join(",") {
            none if none.is_empty() => none,
            some => format!("{{{some}}}"),
        };
        let name = self.name;
        self.line(format_args!("fartlek_{name}{suffix}{labels} {value}"));
    }

    fn line(&mut self, line: impl Display) {
        // Writing to a string cannot fail.
        let _ = writeln!(self.page, "{line}");
    }
}

fn escaped(value: &str) -> String {
    let value = value.replace('\\', "\\\\").replace('"', "\\\"");
    value.replace('\n', "\\n")
}

fn seconds(time: SystemTime) -> f64 {
    in_seconds(
        time.duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default(),
    )
}

/// To the millisecond, which is what Prometheus keeps times in.
fn in_seconds(duration: Duration) -> f64 {
    duration.as_millis() as f64 / 1000.0
}

#[cfg(test)]
mod tests {
    use insta::assert_snapshot;

    use super::*;
    use crate::account::AccountName;
    use crate::runner::{Identity, Job, JobEnded, Mark, PoolName, Run, RunnerName, Settings};
    use crate::{Repository, Target};

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(seconds * 1000 + 250)
    }

    /// One that has something secret wherever there is room for it.
    fn runner(name: &str, pool: Option<&str>, state: State) -> Runner {
        let identity = Identity::new(
            RunnerName::parse(name).unwrap(),
            Target::Repository(Repository::parse("hidden-owner/hidden-repo").unwrap()),
            AccountName::parse("ci").unwrap(),
            None,
            pool.map(|pool| PoolName::parse(pool).unwrap()),
        );
        let env = [("HIDDEN_NAME", "hidden-value")];
        let settings = Settings::new(["hidden-label"], env, Run::Running).unwrap();
        let mark = Mark::new(0x1dde);
        Runner::new(identity.unwrap(), mark, settings, state, at(100), 1)
    }

    fn page(runners: Vec<RunnerCounted<'_>>, free_bytes: Option<u64>) -> String {
        write(&Page {
            version: "1.2.3",
            platform: "macos",
            simulated: false,
            started_at: at(50),
            runners,
            storage: StorageSeen {
                available: free_bytes.is_some(),
                free_bytes,
            },
        })
    }

    #[test]
    fn met_20_met_21_met_25_the_page_has_every_metric_and_a_zero_for_what_never_happened() {
        let job = Some("hidden-job".to_owned());
        let web = runner("web-1", Some("web"), State::Busy { job });
        let mut counts = Counts::default();
        let job = |result| Job {
            name: "hidden-job".to_owned(),
            started_at: at(1),
            ended: Some(JobEnded { at: at(46), result }),
        };
        counts.heard(&[job(JobResult::Succeeded), job(JobResult::Failed)], true);
        let counted = RunnerCounted {
            runner: &web,
            counts,
        };
        let text = page(vec![counted], Some(1_000_000));
        assert_snapshot!(text);

        let spec = include_str!("../../../../../specs/metrics/spec.md");
        let rows = spec.lines().filter_map(|line| {
            let (name, rest) = line.strip_prefix("| `")?.split_once("` | ")?;
            Some(format!("{name} {}", rest.split_once(' ')?.0))
        });
        let types = text.lines().filter_map(|line| line.strip_prefix("# TYPE "));
        assert_eq!(types.collect::<Vec<_>>(), rows.collect::<Vec<_>>());
    }

    #[test]
    fn met_14_nothing_that_is_somebodys_business_is_on_the_page() {
        let why = "hidden/path said hidden".to_owned();
        let reason = crate::runner::Failed::RegistrationRefused;
        let failed = runner("web", None, State::Failed { reason, why });
        let counted = RunnerCounted {
            runner: &failed,
            counts: Counts::default(),
        };
        let text = page(vec![counted], None).to_lowercase();
        assert!(!text.contains("hidden"), "{text}");
        assert!(!text.contains("1dde"), "{text}");
        assert!(text.contains("fartlek_storage_available 0\n"), "{text}");
        assert!(!text.contains("storage_free_bytes"), "{text}");
    }

    #[test]
    fn met_10_what_a_label_holds_cannot_end_it() {
        assert_eq!(escaped("a\\b\"c\nd"), "a\\\\b\\\"c\\nd");
    }
}
