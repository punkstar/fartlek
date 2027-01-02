//! Accepting a warning, and taking that back (TUI-61).

use crossterm::event::KeyCode;
use fartlek_api::daemon::v1::Acceptable;
use ratatui::buffer::Buffer;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use crate::asking::{Page, width};
use crate::checkup::Finding;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::orders::{Act, Deed, Order, warning};
use crate::prose::{beside, wrapped};
use crate::theme;
use crate::view::{Context, Next, View, page_in};

/// A warning that can be accepted, or that was.
#[derive(Clone)]
pub struct Choice {
    about: Acceptable,
    what: String,
    is_accepted: bool,
}

/// What can be accepted first, and then what was.
pub fn choices(cx: Context) -> Vec<Choice> {
    let Some(Ok(found)) = cx.checkup.found() else {
        return vec![];
    };
    let choice = |finding: &Finding, is_accepted| {
        Some(Choice {
            about: finding.acceptable.clone()?,
            what: finding.what.clone(),
            is_accepted,
        })
    };
    let findings = found.findings.iter();
    let findings = findings.filter_map(|finding| choice(finding, false));
    let accepted = found.accepted.iter();
    let accepted = accepted.filter_map(|accepted| choice(&accepted.finding, true));
    findings.chain(accepted).collect()
}

pub struct Accepting {
    /// As they were when the daemon last said so.
    choices: Vec<Choice>,
    at: usize,
    page: Page,
}

#[derive(Clone, Copy)]
enum Do {
    Choose,
    Down,
    Up,
    Close,
}

const ACCEPT: Binding<Do> = Binding {
    on: &[Key::of(KeyCode::Enter)],
    action: Do::Choose,
    shown: "Enter",
    hint: "Enter accept",
    help: "accept it, so that it needs nobody any more",
};
const TAKE_BACK: Binding<Do> = Binding {
    hint: "Enter take back",
    help: "take back that it was accepted, so that it needs somebody again",
    ..ACCEPT
};
const DOWN: Binding<Do> = Binding {
    on: &[Key::char('j'), Key::of(KeyCode::Down)],
    action: Do::Down,
    shown: "j ↓",
    hint: "j down",
    help: "go to the next one",
};
const UP: Binding<Do> = Binding {
    on: &[Key::char('k'), Key::of(KeyCode::Up)],
    action: Do::Up,
    shown: "k ↑",
    hint: "k up",
    help: "go to the one before",
};
const CLOSE: Binding<Do> = Binding {
    on: &[Key::of(KeyCode::Esc), Key::char('n')],
    action: Do::Close,
    shown: "Esc n",
    hint: "Esc leave it",
    help: "go back, and change nothing",
};

/// How much what is said about a warning is moved to the right.
const INDENT: usize = 2;

impl Accepting {
    pub fn new(cx: Context) -> Self {
        Self {
            choices: choices(cx),
            at: 0,
            page: Page::default(),
        }
    }

    fn bindings(&self) -> &'static [Binding<Do>] {
        match self.choices.get(self.at).map(|choice| choice.is_accepted) {
            None => &[CLOSE],
            Some(false) => &[ACCEPT, DOWN, UP, CLOSE],
            Some(true) => &[TAKE_BACK, DOWN, UP, CLOSE],
        }
    }

    /// The page, and where on it each choice begins and ends.
    fn lines(&self, cx: Context) -> (Vec<Line<'static>>, Vec<(usize, usize)>) {
        let width = width(cx);
        let mut lines = vec![Line::styled(
            "Which warning is fine as it is?",
            theme::STRONG,
        )];
        let text = "One that you accept needs nobody any more, until there is more to it than it says now.";
        lines.extend(wrapped(text, width));
        let mut places = vec![];
        for (index, choice) in self.choices.iter().enumerate() {
            lines.push(Line::default());
            let begins = lines.len();
            let (symbol, state, style) = match choice.is_accepted {
                false => (
                    theme::NEEDS_SOMEONE_SYMBOL,
                    "needs you",
                    theme::NEEDS_SOMEONE,
                ),
                true => ("·", "accepted", theme::QUIET),
            };
            let name = match index == self.at {
                // Not by the colour alone (CLI-4).
                true => theme::STRONG.add_modifier(Modifier::REVERSED),
                false => theme::STRONG,
            };
            lines.push(Line::from(vec![
                Span::styled(format!("{symbol} {state}"), style),
                Span::raw(" · "),
                Span::styled(warning(&choice.about), name),
            ]));
            let mut command = format!(
                "fartlek doctor accept {} {}",
                choice.about.rule, choice.about.account
            );
            if choice.is_accepted {
                command += " --undo";
            }
            for text in [choice.what.clone(), format!("`{command}`")] {
                let text = wrapped(&text, width.saturating_sub(INDENT));
                lines.extend(beside(Span::raw(""), INDENT, text));
            }
            places.push((begins, lines.len()));
        }
        if self.choices.is_empty() {
            lines = wrapped("There is nothing to accept any more.", width);
        }
        (lines, places)
    }

    /// Goes to another one, and has the page follow.
    fn go_to(&mut self, at: usize, cx: Context) {
        self.at = at.min(self.choices.len().saturating_sub(1));
        let (lines, places) = self.lines(cx);
        let room = usize::from(page_in(cx.body).height);
        // The first one is below what the page is about.
        let (begins, ends) = match self.at {
            0 => (0, places.first().map_or(0, |(_, ends)| *ends)),
            at => places[at],
        };
        self.page.show(begins, ends, lines.len(), room);
    }
}

impl View for Accepting {
    fn title(&self) -> &'static str {
        "Accepting a warning"
    }

    fn keys(&self) -> Vec<Shown> {
        shown(self.bindings())
    }

    fn is_question(&self) -> bool {
        true
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        match action(self.bindings(), key) {
            None => return Next::NotMine,
            Some(Do::Close) => return Next::Back,
            Some(Do::Down) => self.go_to(self.at + 1, cx),
            Some(Do::Up) => self.go_to(self.at.saturating_sub(1), cx),
            // Without a daemon nobody can.
            Some(Do::Choose) if !cx.machine.knows() => {}
            Some(Do::Choose) => {
                let Some(choice) = self.choices.get(self.at) else {
                    return Next::Stay;
                };
                let about = choice.about.clone();
                let name = warning(&about);
                let (act, deed) = match choice.is_accepted {
                    false => (Act::Accept, Deed::Accept(about)),
                    true => (Act::TakeBack, Deed::TakeBack(about)),
                };
                let runners = vec![(name, vec![deed])];
                return Next::Do(Order { act, runners });
            }
        }
        Next::Stay
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        self.page.scroll(by, self.lines(cx).0.len(), cx);
    }

    /// The same one stays the current one, whatever comes before it now.
    fn refresh(&mut self, cx: Context) {
        // While the daemon is away, nothing is known, and it is not that there is nothing.
        if cx.checkup.found().is_some() {
            let current = self
                .choices
                .get(self.at)
                .map(|choice| warning(&choice.about));
            self.choices = choices(cx);
            let mut all = self.choices.iter();
            let found = all.position(|choice| Some(warning(&choice.about)) == current);
            let last = self.choices.len().saturating_sub(1);
            self.at = found.unwrap_or(self.at).min(last);
        }
        self.scroll(0, cx);
    }

    fn status(&self, cx: Context) -> Line<'static> {
        self.page.status(self.lines(cx).0.len(), cx)
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        self.page.draw(self.lines(cx).0, cx, frame);
    }
}
