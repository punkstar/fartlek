//! Adding a runner, opened with `a`: a short guided flow.
//!
//! Whatever would stop it is said before anything has to be typed (TUI-43), and also if it only comes up
//! meanwhile. What was typed by then is kept.

mod form;
mod progress;
mod target;

use std::time::Duration;

use fartlek_api::accounts::v1::AccountState;
use ratatui::buffer::Buffer;
use ratatui::layout::Position;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget};

use crate::away;
use crate::keys::{Key, Shown};
use crate::machine::{Machine, SignIn};
use crate::orders::About;
use crate::prose::{marked, wrapped};
use crate::theme;
use crate::view::{Context, Next, View, page_in};
use crate::wishes::{Answer, Wish, Wishes};

use form::{After, Form};
use progress::Progress;
use target::Choosing;
pub use target::Targets;

#[derive(Default)]
pub struct Adding {
    choosing: Choosing,
    /// The steps after that, once a target is chosen.
    then: Option<Then>,
    /// Whether something is in the way, or nobody knows. GitHub is not asked then.
    is_stopped: bool,
}

enum Then {
    Form(Box<Form>),
    /// It is being added. Nothing is in the way of that any more.
    Progress(Progress),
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
        match &self.then {
            Some(Then::Progress(progress)) => progress.keys(),
            _ if self.is_stopped => vec![],
            Some(Then::Form(form)) => form.keys(),
            None => self.choosing.keys(),
        }
    }

    fn takes_text(&self) -> bool {
        !self.is_stopped && !matches!(self.then, Some(Then::Progress(_)))
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        if let Some(Then::Progress(progress)) = &mut self.then {
            return progress.press(key, cx);
        }
        if self.is_stopped {
            return Next::NotMine;
        }
        let Some(Then::Form(form)) = &mut self.then else {
            return self.choosing.press(key, cx);
        };
        match form.press(key, cx) {
            After::Nothing => {}
            After::Back => self.then = None,
            After::Add(order) => {
                let names = order.runners.iter().map(|(name, _)| name.clone());
                let progress = Progress::new(form.target().to_owned(), names.collect());
                self.then = Some(Then::Progress(progress));
                return Next::Do(order);
            }
        }
        Next::Stay
    }

    fn paste(&mut self, text: &str, _cx: Context) {
        match &mut self.then {
            Some(Then::Progress(_)) => {}
            _ if self.is_stopped => {}
            Some(Then::Form(form)) => form.paste(text),
            None => self.choosing.paste(text),
        }
    }

    fn click(&mut self, at: Position, cx: Context) {
        match &mut self.then {
            Some(Then::Progress(_)) => {}
            _ if self.is_stopped => {}
            Some(Then::Form(form)) => form.click(at, cx),
            None => self.choosing.click(at, cx),
        }
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        match &mut self.then {
            Some(Then::Progress(progress)) => progress.scroll(by, cx),
            Some(Then::Form(_)) => {}
            None if self.is_stopped => {}
            None => self.choosing.go_by(by, cx),
        }
    }

    fn refresh(&mut self, cx: Context) {
        self.is_stopped = !cx.machine.knows() || in_the_way(cx.machine).is_some();
        self.choosing.refresh(cx);
        match &mut self.then {
            Some(Then::Form(form)) if !self.is_stopped => form.refresh(cx),
            Some(Then::Progress(progress)) => progress.refresh(cx),
            _ => {}
        }
    }

    fn wishes(&self) -> Wishes {
        let is_asked = !self.is_stopped && self.then.is_none();
        [None, None, self.choosing.wish().filter(|_| is_asked)]
    }

    fn hear(&mut self, wish: &Wish, answer: Answer, cx: Context) {
        match answer {
            Answer::Checked(checked) => {
                self.choosing.was_checked();
                let mut form = Form::new(checked);
                form.refresh(cx);
                self.then = Some(Then::Form(Box::new(form)));
            }
            answer => self.choosing.hear(wish, answer),
        }
    }

    fn about(&self) -> About<'_> {
        match &self.then {
            Some(Then::Progress(progress)) => progress.about(),
            _ => About::Nothing,
        }
    }

    fn is_over(&self) -> Option<&str> {
        match &self.then {
            Some(Then::Progress(progress)) => progress.is_over(),
            _ => None,
        }
    }

    fn status(&self, cx: Context) -> Line<'static> {
        match &self.then {
            Some(Then::Progress(progress)) => progress.status(cx),
            None if !self.is_stopped => self.choosing.status(),
            _ => Line::default(),
        }
    }

    fn moves_in(&self, _cx: Context) -> Option<Duration> {
        let is_choosing = !self.is_stopped && self.then.is_none();
        (is_choosing && self.choosing.is_waiting()).then_some(theme::SPINNER_TURN)
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        if away::draw(cx, page, frame) {
            return;
        }
        if let Some(Then::Progress(progress)) = &self.then {
            return progress.draw(cx, frame);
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
        match &self.then {
            Some(Then::Form(form)) => form.draw(cx, frame),
            _ => self.choosing.draw(cx, frame),
        }
    }
}
