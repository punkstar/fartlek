//! What a screen shows while the daemon does not say how things are (TUI-25).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::machine::{Link, Machine, Trouble};
use crate::prose::prose;
use crate::theme;
use crate::view::Context;

/// Says so if the daemon is away, and what to do. Returns whether it is.
pub fn draw(cx: Context, page: Rect, frame: &mut Buffer) -> bool {
    match &cx.machine.link {
        Link::Connecting => connecting(cx).render(page, frame),
        Link::Down(trouble) => cannot_reach(trouble, cx.machine).render(page, frame),
        Link::Up | Link::CatchingUp => return false,
    }
    true
}

fn connecting(cx: Context) -> Paragraph<'static> {
    // Somebody answered before.
    let again = if cx.machine.info.is_some() {
        " again"
    } else {
        ""
    };
    Paragraph::new(Line::from(vec![
        Span::styled(theme::spinner(cx.now), theme::WORKING),
        Span::raw(format!(" Connecting to the daemon{again}…")),
    ]))
}

/// Says why the daemon cannot be reached, and what to do. It is the CLI's own message.
fn cannot_reach<'a>(trouble: &'a Trouble, machine: &Machine) -> Paragraph<'a> {
    let Trouble { what, why, next } = trouble;
    let mut page = vec![
        Line::from(vec![
            Span::styled(theme::NEEDS_SOMEONE_SYMBOL, theme::NEEDS_SOMEONE),
            Span::raw(format!(" Could not {what}, because {why}.")),
        ]),
        Line::default(),
        prose(next),
        Line::default(),
    ];
    if machine.info.is_some() {
        page.push(Line::raw("The runners go on without the daemon."));
    }
    page.push(Line::styled(
        "This screen connects by itself as soon as the daemon answers.",
        theme::QUIET,
    ));
    Paragraph::new(page).wrap(Wrap { trim: false })
}
