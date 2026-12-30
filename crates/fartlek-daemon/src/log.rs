//! The daemon's log.
//!
//! An event that concerns a runner or an operation carries it in a field named `runner` or
//! `operation` (DMN-80). An event never carries a token, a registration credential, what a
//! job printed, or the contents of a request (DMN-81).

use std::io::{self, Write};

use tracing::{Dispatch, Level};
use tracing_subscriber::fmt::MakeWriter;

/// How the log is written. The events are the same in each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogFormat {
    #[default]
    Text,
    Json,
}

/// Nothing below this is written, and no setting changes it: the libraries that carry the API
/// write the headers of requests at lower levels, and those can hold a secret (DMN-81).
const LEVEL: Level = Level::INFO;

/// Sends every event of this process to standard error.
pub fn start(format: LogFormat) {
    // This fails only if something in this process already set a log up. Then that one stays.
    let _ = tracing::dispatcher::set_global_default(dispatch(format, io::stderr));
}

fn dispatch<W>(format: LogFormat, writer: W) -> Dispatch
where
    W: for<'a> MakeWriter<'a> + Send + Sync + 'static,
{
    // Without this, failing to write an event would be reported on standard error with a
    // macro that panics when that is closed.
    let log = tracing_subscriber::fmt()
        .log_internal_errors(false)
        .with_max_level(LEVEL)
        .with_target(false);
    match format {
        LogFormat::Text => log
            .with_ansi(false)
            .with_writer(OneLine(writer))
            .finish()
            .into(),
        LogFormat::Json => log
            .json()
            .flatten_event(true)
            .with_writer(writer)
            .finish()
            .into(),
    }
}

/// Keeps an event on one line, whatever is in it, and keeps it from controlling a terminal.
/// JSON does this by itself.
struct OneLine<W>(W);

impl<'a, W: MakeWriter<'a>> MakeWriter<'a> for OneLine<W> {
    type Writer = OneLine<W::Writer>;

    fn make_writer(&'a self) -> Self::Writer {
        OneLine(self.0.make_writer())
    }
}

impl<W: Write> Write for OneLine<W> {
    /// Takes one whole event, which is how `tracing-subscriber` writes them.
    fn write(&mut self, event: &[u8]) -> io::Result<usize> {
        let text = String::from_utf8_lossy(event);
        let mut line = String::with_capacity(text.len() + 1);
        for c in text.strip_suffix('\n').unwrap_or(&text).chars() {
            if c.is_control() {
                line.extend(c.escape_default());
            } else {
                line.push(c);
            }
        }
        line.push('\n');
        self.0.write_all(line.as_bytes())?;
        Ok(event.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Memory(Arc<Mutex<Vec<u8>>>);

    impl Write for Memory {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn logged(format: LogFormat, events: fn()) -> String {
        let memory = Memory::default();
        let writer = memory.clone();
        tracing::dispatcher::with_default(&dispatch(format, move || writer.clone()), events);
        String::from_utf8(memory.0.lock().unwrap().clone()).unwrap()
    }

    fn two_events() {
        tracing::info!(runner = "ios-app", "The runner started.");
        let why = "first\nsecond\r\u{1b}[31mred\u{9b}";
        tracing::warn!(operation = 7, %why, "The operation failed.");
    }

    #[test]
    fn dmn_80_each_event_is_one_line_with_a_time_a_level_and_what_it_concerns() {
        let log = logged(LogFormat::Text, two_events);
        let lines: Vec<_> = log.lines().collect();
        assert_eq!(lines.len(), 2, "{log}");

        let (time, rest) = lines[0].split_once(' ').unwrap();
        assert!(time.starts_with("20") && time.ends_with('Z'), "{time}");
        assert_eq!(
            rest.trim_start(),
            r#"INFO The runner started. runner="ios-app""#
        );
        assert!(lines[1].contains(" WARN The operation failed. operation=7 why=first\\nsecond"));
        assert!(!lines[1].contains(char::is_control), "{:?}", lines[1]);
    }

    #[test]
    fn dmn_80_json_has_the_same_events() {
        let log = logged(LogFormat::Json, two_events);
        let events: Vec<serde_json::Value> = log
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(events.len(), 2, "{log}");

        assert!(events[0]["timestamp"].as_str().unwrap().ends_with('Z'));
        assert_eq!(events[0]["level"], "INFO");
        assert_eq!(events[0]["message"], "The runner started.");
        assert_eq!(events[0]["runner"], "ios-app");
        assert_eq!(events[1]["level"], "WARN");
        assert_eq!(events[1]["operation"], 7);
    }

    #[test]
    fn dmn_81_what_libraries_say_about_requests_is_not_written() {
        for format in [LogFormat::Text, LogFormat::Json] {
            let log = logged(format, || {
                tracing::debug!(headers = "authorization: ghs_secret", "received");
                tracing::trace!(headers = "authorization: ghs_secret", "received");
            });
            assert_eq!(log, "");
        }
    }
}
