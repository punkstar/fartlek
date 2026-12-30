//! Adding a runner, opened with `a`: a short guided flow.
//!
//! Whatever would stop it is said before anything has to be typed (TUI-43), and also if it only comes up
//! meanwhile. What was typed by then is kept.

mod target;

use std::time::Duration;

use crossterm::event::KeyCode;
use fartlek_api::accounts::v1::AccountState;
use ratatui::buffer::Buffer;
use ratatui::layout::Position;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::away;
use crate::keys::{Key, Shown};
use crate::machine::{Machine, SignIn};
use crate::prose::{marked, prose, wrapped};
use crate::theme;
use crate::view::{Context, Next, View, page_in};
use crate::wishes::{Answer, Wish, Wishes};

use target::Choosing;
pub use target::Targets;

#[derive(Default)]
pub struct Adding {
    choosing: Choosing,
    /// Whether something is in the way, or nobody knows. GitHub is not asked then.
    is_stopped: bool,
    chosen: Option<Checked>,
}

/// A target that the person can add runners for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checked {
    /// In GitHub's spelling.
    pub target: String,
    /// The names that GitHub's runners of this target have.
    pub taken: Vec<String>,
}

/// What no runner can be added without: why not, and what to do about it.
fn in_the_way(machine: &Machine) -> Option<(String, String)> {
    let known = &machine.known;
    if let Some(storage) = known
        .storage
        .as_ref()
        .filter(|storage| !storage.unavailable_why.is_empty())
    {
        let (why, next) = (&storage.unavailable_why, &storage.unavailable_next);
        return Some((why.clone(), next.clone()));
    }
    let mut accounts = known.accounts.values();
    if !accounts.any(|account| account.state() == AccountState::Ready) {
        return Some((
            "this machine has no account for its jobs to run as".to_owned(),
            "Create one with `fartlek account create <name>`.".to_owned(),
        ));
    }
    match &machine.sign_in {
        Some(SignIn::Missing(trouble)) => Some((trouble.why.clone(), trouble.next.clone())),
        _ => None,
    }
}

impl View for Adding {
    fn title(&self) -> &'static str {
        "Adding a runner"
    }

    fn keys(&self) -> Vec<Shown> {
        match self.is_stopped || self.chosen.is_some() {
            true => vec![],
            false => self.choosing.keys(),
        }
    }

    fn takes_text(&self) -> bool {
        !self.is_stopped && self.chosen.is_none()
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        if !self.takes_text() {
            if key == Key::of(KeyCode::Esc) && self.chosen.take().is_some() {
                return Next::Stay;
            }
            return Next::NotMine;
        }
        self.choosing.press(key, cx)
    }

    fn paste(&mut self, text: &str, _cx: Context) {
        if self.takes_text() {
            self.choosing.paste(text);
        }
    }

    fn click(&mut self, at: Position, cx: Context) {
        if self.takes_text() {
            self.choosing.click(at, cx);
        }
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        if self.takes_text() {
            self.choosing.go_by(by, cx);
        }
    }

    fn refresh(&mut self, cx: Context) {
        self.is_stopped = !cx.machine.knows() || in_the_way(cx.machine).is_some();
        self.choosing.refresh(cx);
    }

    fn wishes(&self) -> Wishes {
        let is_asked = !self.is_stopped && self.chosen.is_none();
        [None, None, self.choosing.wish().filter(|_| is_asked)]
    }

    fn hear(&mut self, wish: &Wish, answer: Answer, _cx: Context) {
        match answer {
            Answer::Checked(checked) => {
                self.choosing.was_checked();
                self.chosen = Some(checked);
            }
            answer => self.choosing.hear(wish, answer),
        }
    }

    fn status(&self, _cx: Context) -> Line<'static> {
        match self.takes_text() {
            true => self.choosing.status(),
            false => Line::default(),
        }
    }

    fn moves_in(&self, _cx: Context) -> Option<Duration> {
        let is_waiting = self.takes_text() && self.choosing.is_waiting();
        is_waiting.then_some(theme::SPINNER_TURN)
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        if away::draw(cx, page, frame) {
            return;
        }
        if let Some((why, next)) = in_the_way(cx.machine) {
            let symbol = Span::styled(theme::NEEDS_SOMEONE_SYMBOL, theme::NEEDS_SOMEONE);
            let width = page.width.into();
            let mut lines = marked(
                symbol,
                &format!("Could not add a runner, because {why}."),
                width,
            );
            lines.push(Line::default());
            lines.extend(wrapped(&next, width));
            lines.push(Line::default());
            let text = "This page goes on by itself once that is put right.";
            lines.push(Line::styled(text, theme::QUIET));
            return Paragraph::new(lines).render(page, frame);
        }
        match &self.chosen {
            None => self.choosing.draw(cx, frame),
            Some(Checked { target, .. }) => {
                let text = format!("Run `fartlek add {target}` in another terminal.");
                let page_of = vec![
                    Line::styled(format!("Add a runner for {target}"), theme::STRONG),
                    Line::default(),
                    prose(&text),
                    Line::default(),
                    Line::raw("The dashboard shows the runner while it is added. Esc goes back."),
                ];
                let page_of = Paragraph::new(page_of).wrap(Wrap { trim: false });
                page_of.render(page, frame);
            }
        }
    }
}
