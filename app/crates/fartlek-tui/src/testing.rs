//! Drives the application without a terminal, a daemon or a clock, and shows its frame as text.
//!
//! ```ignore
//! let mut screen = Screen::new(80, 24);
//! screen.tell(Message::FellBehind);
//! screen.press("?");
//! insta::assert_snapshot!(screen.frame());
//! ```
//!
//! [`both`] does the same at the two sizes that every screen is shown in (TUI-80). To write or update
//! snapshots, run `INSTA_UPDATE=always cargo test -p fartlek-tui` and read the difference.
//!
//! Below the frame is a list of what has a style, line by line, because a snapshot is plain text:
//!
//! ```text
//!  1  bold ‹fartlek›  dim ‹ · mini.local›  green ‹●›
//! ```

use std::fmt::Write;
use std::time::{Duration, SystemTime};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent};
use crossterm::event::{KeyEventKind, MouseEventKind};
use fartlek_api::daemon::v1::watch_response::Event as Said;
use fartlek_api::daemon::v1::{
    Error, GetInfoResponse, Operation, OperationState, Reason, SnapshotComplete, Step, StepState,
    WatchResponse,
};
use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{Runner, RunnerIdentity, RunnerState, RunnerStatus, Target};
use fartlek_api::storage::v1::{MarkerState, Storage};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Rect, Size};
use ratatui::style::{Color, Modifier};

use crate::wishes::Answer;
use crate::{App, Begun, Checked, Deed, Findings, Message, SignIn, Trouble};

/// When every test begins.
pub fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// The version of the program in most tests.
const VERSION: &str = "1.0.0";

/// An application in a window that nobody sees.
pub struct Screen {
    pub app: App,
    size: Size,
    now: SystemTime,
}

/// A runner of whose output a part was missed half as long ago as it has been in this state, so that nobody
/// knows whether it runs a job (RUN-99).
pub fn unsure(name: &str, state: RunnerState, time: Duration) -> Runner {
    doing(in_state(name, state, time), |status| {
        status.unsure_since = Some((start() - time / 2).into());
    })
}

/// The frame after the same things happened at 80×24 and at 120×40.
pub fn both(happen: impl Fn(&mut Screen)) -> String {
    let frames = [(80, 24), (120, 40)].map(|(width, height)| {
        let mut screen = Screen::new(width, height);
        happen(&mut screen);
        screen.frame()
    });
    frames.join("\n")
}

impl Screen {
    pub fn new(width: u16, height: u16) -> Self {
        Self::with_color(width, height, true)
    }

    pub fn with_color(width: u16, height: u16, color: bool) -> Self {
        Self::on("mini.local", width, height, color)
    }

    /// On a machine with this name. No test shows the name of the one it runs on.
    pub fn on(host: &str, width: u16, height: u16, color: bool) -> Self {
        Self::of(VERSION, host, width, height, color)
    }

    /// Of a program with this version. No test shows the version it is a test of.
    pub fn of(version: &'static str, host: &str, width: u16, height: u16, color: bool) -> Self {
        let (size, now) = (Size::new(width, height), start());
        Self {
            app: App::new(version, host.to_owned(), color, size, now),
            size,
            now,
        }
    }

    pub fn tell(&mut self, message: Message) {
        self.app.update(message);
    }

    /// Has the terminal report something.
    pub fn report(&mut self, event: Event) {
        if let Some(message) = Message::from_terminal(event) {
            self.tell(message);
        }
    }

    /// Presses keys, one after the other: `"j j ctrl-c"`. Those without a letter are `up`, `down`,
    /// `left`, `right`, `home`, `end`, `enter`, `esc`, `space`, `backspace`, `tab` and `shift-tab`.
    pub fn press(&mut self, keys: &str) {
        for name in keys.split_whitespace() {
            self.report(Event::Key(key(name)));
        }
    }

    /// Types this, letter by letter.
    pub fn type_in(&mut self, text: &str) {
        for letter in text.chars() {
            let key = KeyEvent::new(KeyCode::Char(letter), KeyModifiers::NONE);
            self.report(Event::Key(key));
        }
    }

    /// Clicks at the first place where this text is.
    pub fn click(&mut self, text: &str) {
        let frame = self.draw();
        let found = (0..frame.area.height).find_map(|y| {
            // By cells, because a letter can be several bytes, or two columns wide.
            let cells: Vec<_> = (0..frame.area.width)
                .map(|x| frame[(x, y)].symbol())
                .collect();
            (0..cells.len())
                .find(|&x| cells[x..].concat().starts_with(text))
                .map(|x| (x as u16, y))
        });
        let (column, row) = found.unwrap_or_else(|| panic!("there is no {text:?} to click at"));
        self.mouse(MouseEventKind::Down(MouseButton::Left), column, row);
    }

    pub fn mouse(&mut self, kind: MouseEventKind, column: u16, row: u16) {
        self.report(Event::Mouse(MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }));
    }

    pub fn wait(&mut self, time: Duration) {
        self.now += time;
        self.app.look(self.now, self.size);
    }

    pub fn resize(&mut self, width: u16, height: u16) {
        self.size = Size::new(width, height);
        self.app.look(self.now, self.size);
    }

    /// Has the daemon say something about what it manages.
    pub fn hear(&mut self, event: Said) {
        self.tell(Message::Heard(Box::new(WatchResponse {
            event: Some(event),
        })));
    }

    /// Has the daemon answer what is wished for.
    pub fn answer(&mut self, answer: Answer) {
        let [jobs, log, github] = self.app.wishes();
        let wish = match answer {
            Answer::LogBegins | Answer::Log(_) | Answer::LogEnds => log,
            Answer::Jobs(_) => jobs,
            Answer::Removal(_)
            | Answer::Repair(_)
            | Answer::Targets(_)
            | Answer::Checked(_)
            | Answer::TokenPage(_)
            | Answer::Opened(_) => github,
            Answer::Trouble(_) => github.or(jobs).or(log),
        };
        let wish = wish.expect("a wish");
        self.tell(Message::Answered { wish, answer });
    }

    /// Has the checkup that is wanted come back with this.
    pub fn find(&mut self, found: Result<Findings, Trouble>) {
        let turn = self.app.wants_checkup().expect("a checkup");
        self.tell(Message::Found { turn, found });
    }

    /// What the daemon is asked to do since the last time. Tests answer with the numbers from 1 on.
    pub fn errands(&mut self) -> Vec<(String, Deed)> {
        let errands = self.app.take_errands().into_iter();
        errands.map(|errand| (errand.runner, errand.deed)).collect()
    }

    /// Has the daemon answer an errand with the number of an operation.
    pub fn begin(&mut self, errand: u64, operation: u64) {
        let answer = Ok(Begun::Operation(operation));
        self.tell(Message::CameBack { errand, answer });
    }

    /// Has an errand come back with everything done.
    pub fn finish(&mut self, errand: u64) {
        let answer = Ok(Begun::Done);
        self.tell(Message::CameBack { errand, answer });
    }

    /// Has the daemon refuse an errand.
    pub fn refuse(&mut self, errand: u64, trouble: Trouble) {
        let answer = Err(trouble);
        self.tell(Message::CameBack { errand, answer });
    }

    /// Chooses this target from a list that has it, and has GitHub agree.
    pub fn answer_check(&mut self, target: &str) {
        self.type_in(target);
        self.press("enter");
        self.answer(Answer::Checked(Checked {
            target: target.to_owned(),
            taken: vec![],
            no_linux: None,
        }));
        // From what it runs on to its name.
        self.press("down");
    }

    /// Has the daemon answer, say that all is well, and list these runners.
    pub fn connect(&mut self, runners: Vec<Runner>) {
        self.connect_to(GetInfoResponse::default(), runners);
    }

    /// The same, with a daemon that says this of itself.
    pub fn connect_to(&mut self, info: GetInfoResponse, runners: Vec<Runner>) {
        self.tell(reached(info));
        self.tell(Message::SignIn(SignIn::As("octocat".to_owned())));
        self.hear(Said::Storage(storage()));
        self.list(runners);
    }

    /// Has the daemon list everything.
    pub fn list(&mut self, runners: Vec<Runner>) {
        for runner in runners {
            self.hear(Said::Runner(runner));
        }
        self.hear(Said::SnapshotComplete(SnapshotComplete {}));
    }

    pub fn draw(&self) -> Buffer {
        let mut frame = Buffer::empty(Rect::from(((0, 0).into(), self.size)));
        self.app.draw(&mut frame);
        frame
    }

    /// The frame, for a snapshot.
    pub fn frame(&self) -> String {
        show(&self.draw())
    }

    /// The text of the frame alone.
    pub fn text(&self) -> String {
        let frame = self.draw();
        let lines = (0..frame.area.height).map(|y| line(&frame, y));
        lines.collect::<Vec<_>>().join("\n")
    }
}

/// This daemon answers.
pub fn reached(info: GetInfoResponse) -> Message {
    Message::Reached {
        info: Box::new(info),
        update: None,
    }
}

/// A storage root that is there.
pub fn storage() -> Storage {
    Storage {
        path: "/Volumes/Build/fartlek".to_owned(),
        marker: MarkerState::Matches.into(),
        ..Default::default()
    }
}

/// An operation that is at a step.
pub fn at_step(id: u64, title: &str) -> Said {
    Said::Operation(Operation {
        id,
        state: OperationState::Running.into(),
        steps: vec![
            Step {
                title: "Something before".to_owned(),
                state: StepState::Done.into(),
                ..Default::default()
            },
            Step {
                title: title.to_owned(),
                state: StepState::Running.into(),
                ..Default::default()
            },
        ],
        ..Default::default()
    })
}

/// An operation that worked.
pub fn succeeded(id: u64) -> Said {
    Said::Operation(Operation {
        id,
        state: OperationState::Succeeded.into(),
        ..Default::default()
    })
}

/// An operation that did not.
pub fn failed(id: u64, trouble: Trouble) -> Said {
    let Trouble { what, why, next } = trouble;
    Said::Operation(Operation {
        id,
        state: OperationState::Failed.into(),
        error: Some(Error {
            reason: Reason::StepFailed.into(),
            what,
            why,
            next,
            ..Default::default()
        }),
        ..Default::default()
    })
}

/// A daemon that simulates.
pub fn simulated() -> GetInfoResponse {
    GetInfoResponse {
        simulated: true,
        ..Default::default()
    }
}

/// A runner of `acme/<name>` that has been idle for an hour. Change what a test is about.
pub fn named(name: &str) -> Runner {
    in_state(name, RunnerState::Idle, Duration::from_secs(3600))
}

/// The same in another state, for so long.
pub fn in_state(name: &str, state: RunnerState, time: Duration) -> Runner {
    Runner {
        identity: Some(RunnerIdentity {
            name: name.to_owned(),
            target: Some(Target {
                kind: Some(Kind::Repository(format!("acme/{name}"))),
                ..Default::default()
            }),
            account: "ci".to_owned(),
            ..Default::default()
        }),
        status: Some(RunnerStatus {
            state: state.into(),
            since: Some((start() - time).into()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Changes what a runner is doing.
pub fn doing(mut runner: Runner, change: impl FnOnce(&mut RunnerStatus)) -> Runner {
    change(runner.status.get_or_insert_default());
    runner
}

/// Changes what a runner is.
pub fn being(mut runner: Runner, change: impl FnOnce(&mut RunnerIdentity)) -> Runner {
    change(runner.identity.get_or_insert_default());
    runner
}

fn key(name: &str) -> KeyEvent {
    let (name, modifiers) = match name.strip_prefix("ctrl-") {
        Some(letter) => (letter, KeyModifiers::CONTROL),
        None => (name, KeyModifiers::NONE),
    };
    let code = match name {
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "enter" => KeyCode::Enter,
        "esc" => KeyCode::Esc,
        "space" => KeyCode::Char(' '),
        "backspace" => KeyCode::Backspace,
        "tab" => KeyCode::Tab,
        "shift-tab" => KeyCode::BackTab,
        letter => {
            let mut letters = letter.chars();
            match (letters.next(), letters.next()) {
                (Some(letter), None) => KeyCode::Char(letter),
                _ => panic!("there is no key {name:?}"),
            }
        }
    };
    // As a terminal reports a capital letter.
    let shift = match code {
        KeyCode::Char(letter) if letter.is_uppercase() => KeyModifiers::SHIFT,
        KeyCode::BackTab => KeyModifiers::SHIFT,
        _ => KeyModifiers::NONE,
    };
    KeyEvent::new_with_kind(code, modifiers | shift, KeyEventKind::Press)
}

/// The visible text of a line, without the spaces at its end.
fn line(frame: &Buffer, y: u16) -> String {
    let mut text = String::new();
    let mut x = 0;
    while x < frame.area.width {
        let symbol = frame[(x, y)].symbol();
        text.push_str(symbol);
        // What a wide letter covers has nothing of its own.
        x += (unicode_width::UnicodeWidthStr::width(symbol) as u16).max(1);
    }
    text.trim_end().to_owned()
}

fn show(frame: &Buffer) -> String {
    let Rect { width, height, .. } = frame.area;
    let edge = "─".repeat(width.into());
    let mut page = format!("{width}×{height}\n┌{edge}┐\n");
    let mut styles = String::new();
    for y in 0..height {
        let text = line(frame, y);
        let room = usize::from(width).saturating_sub(unicode_width::UnicodeWidthStr::width(&*text));
        let _ = writeln!(page, "│{text}{}│", " ".repeat(room));

        let mut runs: Vec<(String, String)> = vec![];
        for x in 0..width {
            let cell = &frame[(x, y)];
            let style = style(cell);
            match runs.last_mut() {
                Some((last, text)) if *last == style => text.push_str(cell.symbol()),
                _ => runs.push((style, cell.symbol().to_owned())),
            }
        }
        runs.retain(|(style, _)| !style.is_empty());
        if !runs.is_empty() {
            let _ = write!(styles, "{:>2}", y + 1);
            for (style, text) in runs {
                // A line across the window is not worth more than a word.
                let text = match text.chars().all(|c| c == '─') {
                    true => "─…",
                    false => &text,
                };
                let _ = write!(styles, "  {style} ‹{text}›");
            }
            styles.push('\n');
        }
    }
    let _ = write!(page, "└{edge}┘\n{styles}");
    page
}

/// A cell's style in words. Empty for the terminal's own.
fn style(cell: &Cell) -> String {
    let mut words = vec![];
    if cell.fg != Color::Reset {
        words.push(cell.fg.to_string().to_lowercase());
    }
    if cell.bg != Color::Reset {
        words.push(format!("on-{}", cell.bg.to_string().to_lowercase()));
    }
    let modifiers = cell.modifier.iter_names();
    words.extend(modifiers.map(|(name, _)| name.to_lowercase()));
    words.join("+")
}

/// Whether anything in the frame has a colour.
pub fn has_color(frame: &Buffer) -> bool {
    let mut cells = frame.content().iter();
    cells.any(|cell| cell.fg != Color::Reset || cell.bg != Color::Reset)
}

/// Whether anything in the frame has this modifier.
pub fn has(frame: &Buffer, modifier: Modifier) -> bool {
    let mut cells = frame.content().iter();
    cells.any(|cell| cell.modifier.contains(modifier))
}
