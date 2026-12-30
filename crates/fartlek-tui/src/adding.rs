//! Adding a runner, opened with `a`. For now it says how the command line does it.

use ratatui::buffer::Buffer;
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::keys::{Key, Shown};
use crate::prose::prose;
use crate::theme;
use crate::view::{Context, Next, View, page_in};

pub struct Adding;

impl View for Adding {
    fn title(&self) -> &'static str {
        "Adding a runner"
    }

    fn keys(&self) -> Vec<Shown> {
        vec![]
    }

    fn press(&mut self, _key: Key, _cx: Context) -> Next {
        Next::NotMine
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = vec![
            Line::styled("Add a runner", theme::STRONG),
            Line::default(),
            prose("Run `fartlek add <owner>/<repository>` in another terminal."),
            Line::default(),
            Line::raw("The dashboard shows the runner while it is added. Esc goes back there."),
        ];
        let page = Paragraph::new(page).wrap(Wrap { trim: false });
        page.render(page_in(cx.body), frame);
    }
}
