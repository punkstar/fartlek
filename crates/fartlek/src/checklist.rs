//! An operation's steps, as they happen (CLI-40).
//!
//! On a terminal it is one list that is drawn again in place. Anywhere else it is one line
//! each time something happens, so that a log reads from top to bottom.

use std::time::{Duration, SystemTime};

use anstyle::{AnsiColor, Style};
use fartlek_api::daemon::v1::{Operation, Step, StepState};
use fartlek_core::short_duration;
use tokio::time::Interval;
use unicode_width::UnicodeWidthStr;

use crate::output::Output;
use crate::table::{printable, shorten};
use crate::terminal::Stream;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const TURN: Duration = Duration::from_millis(100);

const GOOD: Style = AnsiColor::Green.on_default();
const BAD: Style = AnsiColor::Red.on_default();
const NOW: Style = AnsiColor::Cyan.on_default();
const QUIET: Style = Style::new().dimmed();

pub struct Checklist<'a> {
    output: &'a Output,
    stream: Stream,
    /// What was shown last.
    shown: Option<Operation>,
    /// How many lines of it are above the cursor.
    height: usize,
    turns: usize,
    clock: Option<Interval>,
}

impl<'a> Checklist<'a> {
    pub fn new(output: &'a Output) -> Self {
        let stream = output.progress_stream();
        Self {
            output,
            stream,
            shown: None,
            height: 0,
            turns: 0,
            clock: stream.live.then(|| tokio::time::interval(TURN)),
        }
    }

    pub fn show(&mut self, operation: Operation) {
        if self.stream.live {
            self.shown = Some(operation);
            self.draw();
        } else {
            let news = news(self.shown.as_ref(), &operation, self.stream);
            self.output.progress(&news);
            self.shown = Some(operation);
        }
    }

    /// Keeps the spinner turning, for ever.
    pub async fn turn(&mut self) {
        loop {
            match &mut self.clock {
                Some(clock) => clock.tick().await,
                None => std::future::pending().await,
            };
            self.turns += 1;
            self.draw();
        }
    }

    fn draw(&mut self) {
        let Some(operation) = &self.shown else {
            return;
        };
        let spinner = SPINNER[self.turns % SPINNER.len()];
        let lines = page(operation, spinner, self.stream);
        // In one piece, so that it does not flicker.
        let mut frame = match self.height {
            0 => String::new(),
            height => format!("\x1b[{height}A\x1b[J"),
        };
        self.height = lines.len();
        for line in lines {
            frame += &line;
            frame.push('\n');
        }
        self.output.progress(&frame);
    }
}

fn page(operation: &Operation, spinner: &str, stream: Stream) -> Vec<String> {
    let steps = operation.steps.iter();
    let steps = steps.map(|step| line(operation, step, spinner, stream));
    std::iter::once(heading(operation, stream))
        .chain(steps)
        .collect()
}

/// The lines that say what is different now: first what ended, then what started.
fn news(before: Option<&Operation>, now: &Operation, stream: Stream) -> String {
    let mut ended = vec![];
    let mut started = vec![];
    if before.is_none() {
        ended.push(heading(now, stream));
    }
    for (index, step) in now.steps.iter().enumerate() {
        let before = before.and_then(|before| before.steps.get(index));
        let before = before.map_or(StepState::Pending, Step::state);
        if step.state() != before {
            let lines = match step.state() {
                StepState::Running | StepState::Undoing => &mut started,
                _ => &mut ended,
            };
            lines.push(line(now, step, "…", stream));
        }
    }
    let lines = ended.iter().chain(&started);
    lines.map(|line| format!("{line}\n")).collect()
}

fn heading(operation: &Operation, stream: Stream) -> String {
    let text = format!("Operation {}: {}", operation.id, printable(&operation.what));
    fit(&text, stream)
}

/// Its state is a symbol, and a word where the symbol does not say enough (CLI-4).
fn line(operation: &Operation, step: &Step, spinner: &str, stream: Stream) -> String {
    let failed = !step.name.is_empty() && step.name == operation.failed_step;
    let (symbol, style, word) = match step.state() {
        StepState::Unspecified | StepState::Pending => ("·", QUIET, ""),
        StepState::Running => (spinner, NOW, ""),
        StepState::Done => ("✓", GOOD, ""),
        StepState::Failed => ("✗", BAD, " (failed)"),
        StepState::Undoing if failed => (spinner, NOW, " (failed, undoing)"),
        StepState::Undoing => (spinner, NOW, " (undoing)"),
        StepState::Undone if failed => ("✗", BAD, " (failed, undone)"),
        StepState::Undone => ("↺", QUIET, " (undone)"),
    };
    let time = took(step).map_or_else(String::new, |took| format!("  {}", short_duration(took)));
    // The time stays whole for as long as there is room for a few letters of the title.
    let time = match stream.width {
        Some(width) if width < time.width() + 10 => String::new(),
        _ => time,
    };
    let room = Stream {
        width: stream.width.map(|width| width - time.width()),
        ..stream
    };
    let text = format!("  {symbol} {}{word}", printable(&step.title));
    let text = fit(&text, room);
    if !stream.color {
        return text + &time;
    }
    let text = text.replacen(symbol, &format!("{style}{symbol}{style:#}"), 1);
    match &*time {
        "" => text,
        time => format!("{text}{QUIET}{time}{QUIET:#}"),
    }
}

/// How long a step took that was done or failed.
fn took(step: &Step) -> Option<Duration> {
    if !matches!(step.state(), StepState::Done | StepState::Failed) {
        return None;
    }
    let time = |time: Option<_>| SystemTime::try_from(time?).ok();
    // A clock that was put back is no reason to fail.
    let took = time(step.ended_at)?.duration_since(time(step.started_at)?);
    Some(took.unwrap_or_default())
}

/// A line that wraps would make drawing in place go wrong.
fn fit(text: &str, stream: Stream) -> String {
    stream
        .width
        .map_or_else(|| text.to_owned(), |width| shorten(text, width))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TERMINAL: Stream = Stream {
        color: false,
        links: false,
        width: Some(60),
        live: true,
    };

    fn operation(states: [StepState; 4], failed_step: &str) -> Operation {
        let titles = ["Unpack", "Register", "Configure", "Start the service"];
        let steps = titles.into_iter().zip(states);
        let steps = steps.zip([0, 7, 192, 4000]);
        let steps = steps.map(|((title, state), seconds)| Step {
            name: title.to_lowercase(),
            title: title.to_owned(),
            state: state.into(),
            started_at: Some(SystemTime::UNIX_EPOCH.into()),
            ended_at: Some((SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)).into()),
        });
        Operation {
            id: 7,
            what: "add the runner ios-app".to_owned(),
            steps: steps.collect(),
            failed_step: failed_step.to_owned(),
            ..Default::default()
        }
    }

    #[test]
    fn cli_40_every_state_of_a_step_can_be_told_apart() {
        use StepState::{Done, Failed, Pending, Running, Undoing, Undone};
        let pages = [
            operation([Done, Running, Pending, Pending], ""),
            operation([Done, Done, Done, Done], ""),
            operation([Done, Undoing, Pending, Pending], "register"),
            operation([Undoing, Undone, Pending, Pending], "register"),
            operation([Undone, Failed, Pending, Pending], "register"),
        ];
        let pages = pages.map(|operation| page(&operation, SPINNER[0], TERMINAL).join("\n"));
        insta::assert_snapshot!(pages.join("\n\n"));
    }

    #[test]
    fn cli_40_no_line_wraps() {
        let operation = operation([StepState::Done; 4], "");
        for width in 1..60 {
            let stream = Stream {
                width: Some(width),
                ..TERMINAL
            };
            for line in page(&operation, SPINNER[0], stream) {
                assert!(line.width() <= width, "{line:?} in {width} columns");
            }
        }
    }
}
