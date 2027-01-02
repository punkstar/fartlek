//! What is wrong with the machine, as `fartlek doctor` tells it (TUI-60).

use std::time::{Duration, SystemTime};

use fartlek_core::finding::acceptance::accepted_by;
use ratatui::buffer::Buffer;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::Trouble;
use crate::accepting::{self, Accepting};
use crate::away;
use crate::checkup::{Accepted, Finding, Findings, Unchecked};
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::orders::About;
use crate::prose::{beside, marked, waiting, wrapped};
use crate::scroll::{KEYS, Scroll};
use crate::theme;
use crate::view::{Context, Next, View, page_in};

#[derive(Default)]
pub struct Doctor {
    scroll: Scroll,
    /// Whether there is something to accept, or something that was.
    has_choices: bool,
}

const ACCEPT: &[Binding<()>] = &[Binding {
    on: &[Key::char('a')],
    action: (),
    shown: "a",
    hint: "a accept",
    help: "accept a warning that is fine as it is, or take that back",
}];

/// How much what is said about a finding is moved to the right.
const INDENT: usize = 2;

impl Doctor {
    fn go(&mut self, by: isize, cx: Context) {
        let page = page_in(cx.body);
        let all = lines(cx, page.width.into()).len();
        self.scroll.go_by(by, all, page.height.into());
    }
}

impl View for Doctor {
    fn title(&self) -> &'static str {
        "Doctor"
    }

    fn keys(&self) -> Vec<Shown> {
        let accept = match self.has_choices {
            true => shown(ACCEPT),
            false => vec![],
        };
        [accept, shown(KEYS)].concat()
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        if self.has_choices && action(ACCEPT, key).is_some() {
            return Next::Open(Box::new(Accepting::new(cx)));
        }
        let Some(to) = action(KEYS, key) else {
            return Next::NotMine;
        };
        let page = page_in(cx.body);
        let all = lines(cx, page.width.into()).len();
        self.scroll.go(to, all, page.height.into());
        Next::Stay
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        self.go(by, cx);
    }

    fn refresh(&mut self, cx: Context) {
        self.has_choices = !accepting::choices(cx).is_empty();
        self.go(0, cx);
    }

    fn about(&self) -> About<'_> {
        About::Warnings
    }

    fn is_checkup(&self) -> bool {
        true
    }

    fn status(&self, cx: Context) -> Line<'static> {
        let mut parts = vec![];
        if let Some(Ok(found)) = cx.checkup.found() {
            parts.extend(match found.findings.len() {
                0 => None,
                1 => Some(Span::styled("1 needs you", theme::NEEDS_SOMEONE)),
                count => {
                    let text = format!("{count} need you");
                    Some(Span::styled(text, theme::NEEDS_SOMEONE))
                }
            });
            parts.extend(match found.unchecked.len() {
                0 => None,
                count => Some(Span::raw(format!("{count} not checked"))),
            });
            if is_looking(cx) {
                parts.push(Span::raw("looking again"));
            }
        }
        let mut line = Line::default();
        for (index, part) in parts.into_iter().enumerate() {
            if index > 0 {
                line.push_span(Span::raw(" · "));
            }
            line.push_span(part);
        }
        line
    }

    fn moves_in(&self, cx: Context) -> Option<Duration> {
        (cx.checkup.found().is_none() && is_looking(cx)).then_some(theme::SPINNER_TURN)
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        if away::draw(cx, page, frame) {
            return;
        }
        let lines = lines(cx, page.width.into()).into_iter();
        let shown = lines.skip(self.scroll.above());
        for (y, line) in (page.top()..page.bottom()).zip(shown) {
            frame.set_line(page.x, y, &line, page.width);
        }
    }
}

fn is_looking(cx: Context) -> bool {
    cx.checkup.wanted().is_some()
}

/// The page, in lines of at most this many columns.
fn lines(cx: Context, width: usize) -> Vec<Line<'static>> {
    match cx.checkup.found() {
        None => waiting(cx.now, "Looking for what is wrong with this machine…"),
        Some(Err(Trouble { what, why, next })) => {
            let symbol = Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN);
            let what = format!("Could not {what}, because {why}.");
            let mut lines = marked(symbol, &what, width);
            lines.push(Line::default());
            lines.extend(wrapped(next, width));
            lines
        }
        Some(Ok(found)) => found_lines(found, width, cx.now),
    }
}

fn found_lines(found: &Findings, width: usize, now: SystemTime) -> Vec<Line<'static>> {
    let mut lines = vec![];
    if found.findings.is_empty() && found.unchecked.is_empty() {
        let good = Span::styled(theme::GOOD_SYMBOL, theme::GOOD);
        let well = "All is well. Nothing on this machine needs you.";
        lines.extend(marked(good, well, width));
        lines.push(Line::default());
    }
    for finding in &found.findings {
        let Finding {
            rule,
            what,
            why,
            next,
            ..
        } = finding;
        let symbol = theme::NEEDS_SOMEONE_SYMBOL;
        lines.push(heading(symbol, "needs you", theme::NEEDS_SOMEONE, rule));
        lines.extend(said(&format!("{what} {why}"), width));
        lines.extend(said(next, width));
        lines.push(Line::default());
    }
    for Unchecked { rules, why } in &found.unchecked {
        lines.push(heading("?", "not checked", theme::QUIET, &rules.join(", ")));
        lines.extend(said(why, width));
        lines.push(Line::default());
    }
    for Accepted { finding, by, at } in &found.accepted {
        let Finding {
            rule, what, next, ..
        } = finding;
        lines.push(heading("·", "accepted", theme::QUIET, rule));
        lines.extend(said(what, width));
        let by = accepted_by(by, *at, now);
        lines.extend(said(&format!("{by} {next}"), width));
        lines.push(Line::default());
    }
    lines.pop();
    lines
}

/// The state, and which rules it is about.
fn heading(symbol: &str, state: &str, style: Style, rules: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{symbol} {state}"), style),
        Span::styled(format!(" · {rules}"), theme::STRONG),
    ])
}

fn said(text: &str, width: usize) -> Vec<Line<'static>> {
    beside(
        Span::raw(""),
        INDENT,
        wrapped(text, width.saturating_sub(INDENT)),
    )
}
