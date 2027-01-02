//! What views have in common that ask a person before something happens: a page that can be longer than the
//! window, and the answers.

use ratatui::buffer::Buffer;
use ratatui::text::{Line, Span};

use crate::away;
use crate::keys::{Binding, Key, action};
use crate::prose::wrapped;
use crate::runner::Row;
use crate::scroll::{self, Scroll};
use crate::theme;
use crate::view::{Context, page_in};

/// The answers.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum When {
    /// Yes, and a job is waited for.
    AfterThisJob,
    Now,
    Never,
}

/// A capital letter, because whoever is asked something takes a small one for a no.
pub const NOW: Binding<When> = Binding {
    on: &[Key::char('N')],
    action: When::Now,
    shown: "N",
    hint: "N now",
    help: "do it at once, and cancel the job",
};

/// An answer that a person can give: its key, what it means, and the command that does the same (TUI-6).
pub fn offer(
    key: &'static str,
    title: &'static str,
    text: &str,
    command: &str,
    width: usize,
) -> Vec<Line<'static>> {
    let mut lines = vec![Line::from(vec![
        Span::styled(format!("{key}  "), theme::STRONG),
        Span::raw(title),
    ])];
    let texts = [text, &format!("`{command}`")];
    let texts = texts.iter().filter(|text| !text.is_empty());
    for mut line in texts.flat_map(|text| wrapped(text, width.saturating_sub(3))) {
        line.spans.insert(0, Span::raw("   "));
        lines.push(line);
    }
    lines
}

/// What answering that the job is to be waited for does, as the beginning of a sentence. These are the
/// runners that run a job, or may run one. Of a job that nobody knows of nothing is said as if somebody did
/// (RUN-99).
pub fn waits(rows: &[&Row]) -> &'static str {
    match rows.iter().any(|row| row.is_unsure()) {
        true => "It waits until the runner says that it runs no job, for 6 hours at most",
        false => "It waits for the job to end, for 6 hours at most",
    }
}

/// What doing it at once does to them.
pub fn ends(rows: &[&Row]) -> &'static str {
    let unsure = rows.iter().filter(|row| row.is_unsure()).count();
    match unsure {
        0 => "The job is cancelled.",
        1 if rows.len() == 1 => "Whatever it is doing is ended, which may be a job.",
        _ if unsure == rows.len() => "Whatever they are doing is ended, which may be jobs.",
        _ => "Each job is cancelled, and whatever else they are doing is ended.",
    }
}

/// How wide a page is.
pub fn width(cx: Context) -> usize {
    page_in(cx.body).width.into()
}

/// The page, of which a part is in the window. Whoever has it makes its lines anew each time.
#[derive(Default)]
pub struct Page {
    scroll: Scroll,
}

impl Page {
    /// Returns whether this was a key that moves the page.
    pub fn press(&mut self, key: Key, lines: usize, cx: Context) -> bool {
        let to = action(scroll::KEYS, key);
        if let Some(to) = to {
            self.scroll.go(to, lines, page_in(cx.body).height.into());
        }
        to.is_some()
    }

    /// Moves as little as is needed to have these lines in the window, and if they are too many, their
    /// beginning.
    pub fn show(&mut self, begins: usize, ends: usize, lines: usize, room: usize) {
        let above = self.scroll.above();
        let to = above.max(ends.saturating_sub(room)).min(begins);
        self.scroll.go_by(to as isize - above as isize, lines, room);
    }

    pub fn scroll(&mut self, by: isize, lines: usize, cx: Context) {
        self.scroll.go_by(by, lines, page_in(cx.body).height.into());
    }

    pub fn status(&self, lines: usize, cx: Context) -> Line<'static> {
        let below = lines.saturating_sub(self.scroll.above());
        match cx.machine.knows() && below > page_in(cx.body).height.into() {
            true => Line::raw("more below"),
            false => Line::default(),
        }
    }

    /// Where a line of the page is in the window, if it is there.
    pub fn row(&self, line: usize, cx: Context) -> Option<u16> {
        let page = page_in(cx.body);
        let below = line.checked_sub(self.scroll.above())?;
        (page.top()..page.bottom()).nth(below)
    }

    pub fn draw(&self, lines: Vec<Line>, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        if away::draw(cx, page, frame) {
            return;
        }
        let lines = lines.iter().skip(self.scroll.above());
        for (y, line) in (page.top()..page.bottom()).zip(lines) {
            frame.set_line(page.x, y, line, page.width);
        }
    }
}
