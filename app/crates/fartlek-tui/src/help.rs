//! Every key of a screen, and the ones that work everywhere (TUI-70).

use crossterm::event::KeyCode;
use ratatui::buffer::Buffer;
use ratatui::text::{Line, Span};

use crate::keys::{Binding, EVERYWHERE, Key, Shown, action, shown};
use crate::theme;
use crate::view::{Context, Next, View};

pub struct Help {
    /// The screen it is about.
    title: &'static str,
    keys: Vec<Shown>,
    /// Of this program (TUI-26).
    version: &'static str,
    /// How many lines are above the window.
    above: usize,
}

#[derive(Clone, Copy)]
enum Action {
    Down,
    Up,
}

const KEYS: &[Binding<Action>] = &[
    Binding {
        on: &[Key::char('j'), Key::of(KeyCode::Down)],
        action: Action::Down,
        shown: "j ↓",
        hint: "j down",
        help: "go down",
    },
    Binding {
        on: &[Key::char('k'), Key::of(KeyCode::Up)],
        action: Action::Up,
        shown: "k ↑",
        hint: "k up",
        help: "go up",
    },
];

impl Help {
    pub fn about(view: &dyn View, version: &'static str) -> Self {
        Self {
            title: view.title(),
            keys: view.keys(),
            version,
            above: 0,
        }
    }

    fn lines(&self) -> Vec<Line<'static>> {
        let everywhere = shown(EVERYWHERE);
        let mut lines = vec![];
        for (title, keys) in [(self.title, &self.keys), ("Everywhere", &everywhere)] {
            if keys.is_empty() {
                continue;
            }
            if !lines.is_empty() {
                lines.push(Line::default());
            }
            lines.push(Line::styled(title, theme::STRONG));
            lines.extend(keys.iter().map(|key| {
                Line::from(vec![
                    Span::styled(format!("  {:<12}", key.shown), theme::STRONG),
                    Span::raw(key.help),
                ])
            }));
        }
        lines
    }

    fn go(&mut self, by: isize, cx: Context) {
        let most = self.lines().len().saturating_sub(cx.body.height.into());
        self.above = self.above.saturating_add_signed(by).min(most);
    }
}

impl View for Help {
    fn title(&self) -> &'static str {
        "Keys"
    }

    fn keys(&self) -> Vec<Shown> {
        shown(KEYS)
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        // The key that opened it closes it.
        if key == Key::char('?') {
            return Next::Back;
        }
        match action(KEYS, key) {
            Some(Action::Down) => self.go(1, cx),
            Some(Action::Up) => self.go(-1, cx),
            None => return Next::NotMine,
        }
        Next::Stay
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        self.go(by, cx);
    }

    fn refresh(&mut self, cx: Context) {
        self.go(0, cx);
    }

    fn status(&self, cx: Context) -> Line<'static> {
        let below = self.lines().len().saturating_sub(self.above);
        let version = format!("fartlek {}", self.version);
        match below > cx.body.height.into() {
            true => Line::raw(format!("{version} · more below")),
            false => Line::raw(version),
        }
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let lines = self.lines().into_iter().skip(self.above);
        for (y, line) in (cx.body.top()..cx.body.bottom()).zip(lines) {
            frame.set_line(cx.body.x + 1, y, &line, cx.body.width - 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use super::*;
    use crate::machine::Machine;
    use crate::testing::start;

    #[test]
    fn tui_70_help_that_does_not_fit_scrolls() {
        let key = Shown {
            key: None,
            shown: "x",
            hint: "",
            help: "do something",
        };
        let mut help = Help {
            title: "Many",
            keys: vec![key; 20],
            version: "1.0.0",
            above: 0,
        };
        let machine = Machine::new();
        let orders = crate::orders::Orders::default();
        let checkup = crate::checkup::Checkup::default();
        let cx = |height| Context {
            machine: &machine,
            orders: &orders,
            checkup: &checkup,
            now: start(),
            body: Rect::new(0, 2, 60, height),
        };
        // Two titles, a line between them, twenty keys, and the ones that work everywhere.
        let most = 23 + EVERYWHERE.len() - 10;
        let mut press = |key| {
            help.press(key, cx(10));
            help.above
        };
        assert_eq!(press(Key::char('k')), 0);
        assert_eq!(press(Key::char('j')), 1);
        assert_eq!(press(Key::of(KeyCode::Down)), 2);
        assert_eq!(press(Key::of(KeyCode::Up)), 1);
        assert_eq!(
            help.status(cx(10)).to_string(),
            "fartlek 1.0.0 · more below"
        );
        help.scroll(100, cx(10));
        assert_eq!(help.above, most);
        assert_eq!(help.status(cx(10)).to_string(), "fartlek 1.0.0");
        // In a window that grew there is nothing to scroll.
        help.refresh(cx(50));
        assert_eq!(help.above, 0);
    }
}
