//! The line at the top: which machine this is, and its health (TUI-20).

use std::time::SystemTime;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use crate::machine::{Link, Machine};
use crate::theme;

/// One thing whose health is shown.
struct Part {
    name: &'static str,
    symbol: &'static str,
    style: Style,
    /// The same as the symbol says, in a word or two (TUI-10).
    word: String,
}

fn daemon(machine: &Machine, now: SystemTime) -> Part {
    let working = |word: &str| (theme::spinner(now), theme::WORKING, word.to_owned());
    let (symbol, style, word) = match &machine.link {
        Link::Connecting => working("connecting"),
        Link::CatchingUp => working("catching up"),
        Link::Up => (theme::GOOD_SYMBOL, theme::GOOD, "running".to_owned()),
        Link::Down(_) => (
            theme::NEEDS_SOMEONE_SYMBOL,
            theme::NEEDS_SOMEONE,
            "not reached".to_owned(),
        ),
    };
    Part {
        name: "daemon",
        symbol,
        style,
        word,
    }
}

pub fn draw(host: &str, machine: &Machine, now: SystemTime, area: Rect, frame: &mut Buffer) {
    let simulated = machine.info.as_ref().is_some_and(|info| info.simulated);
    let host = if simulated { "a pretend machine" } else { host };
    let left = Line::from(vec![
        Span::raw(" "),
        Span::styled("fartlek", theme::STRONG),
        Span::styled(format!(" · {host}"), theme::QUIET),
    ]);
    let parts = [daemon(machine, now)];
    let health = |words: bool| {
        let mut line = Line::default();
        for (index, part) in parts.iter().enumerate() {
            if index > 0 {
                line.push_span(Span::styled(" · ", theme::QUIET));
            }
            line.push_span(Span::raw(format!("{} ", part.name)));
            line.push_span(Span::styled(part.symbol, part.style));
            if words {
                line.push_span(Span::raw(format!(" {}", part.word)));
            }
        }
        line.push_span(Span::raw(" "));
        line
    };
    let width = usize::from(area.width);
    let mut right = health(true);
    if left.width() + right.width() >= width {
        right = health(false);
    }
    let right_width = right.width().min(width) as u16;
    let left_width = area.width - right_width;
    frame.set_line(area.x, area.y, &left, left_width);
    frame.set_line(area.x + left_width, area.y, &right, right_width);
}
