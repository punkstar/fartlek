//! The home screen.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::keys::{Key, Shown};
use crate::machine::{Link, Machine, Trouble};
use crate::prose::{count, prose};
use crate::theme;
use crate::view::{Context, Next, View};

pub struct Dashboard;

impl View for Dashboard {
    fn title(&self) -> &'static str {
        "Dashboard"
    }

    fn keys(&self) -> Vec<Shown> {
        vec![]
    }

    fn press(&mut self, _key: Key, _cx: Context) -> Next {
        Next::NotMine
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let runners = cx.machine.known.runners.len();
        let text = format!(
            "{}. Run `fartlek ls` to list them.",
            count(runners, "runner")
        );
        let page = match &cx.machine.link {
            Link::Up | Link::CatchingUp => vec![prose(&text)],
            Link::Connecting => vec![connecting(cx)],
            Link::Down(trouble) => {
                return cannot_reach(trouble, cx.machine).render(page_in(cx.body), frame);
            }
        };
        Paragraph::new(page).render(page_in(cx.body), frame);
    }
}

fn connecting(cx: Context) -> Line<'static> {
    // Somebody answered before.
    let again = if cx.machine.info.is_some() {
        " again"
    } else {
        ""
    };
    Line::from(vec![
        Span::styled(theme::spinner(cx.now), theme::WORKING),
        Span::raw(format!(" Connecting to the daemon{again}…")),
    ])
}

/// Says why the daemon cannot be reached, and what to do (TUI-25). It is the CLI's own message.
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

/// Leaves room around text that fills the body.
fn page_in(body: Rect) -> Rect {
    Rect {
        x: body.x + 2,
        y: body.y + 1,
        width: body.width.saturating_sub(4),
        height: body.height.saturating_sub(1),
    }
}
