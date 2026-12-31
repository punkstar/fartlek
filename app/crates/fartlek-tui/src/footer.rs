//! The bottom: how things are in a few words, and the keys that work here (TUI-3).

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::keys::{EVERYWHERE, Key, Shown, shown};
use crate::theme;

pub struct Footer {
    status: Line<'static>,
    /// The view's own keys, the most important first.
    own: Vec<Shown>,
    /// The ones that work everywhere. They are the last to go, because `?` shows all the others.
    everywhere: Vec<Shown>,
}

const BETWEEN: &str = " · ";

/// From how many columns on there is room for the status and the keys on one line.
const WIDE: u16 = 100;

/// How many lines it has. That depends on the window alone, so that nothing jumps when the text
/// changes.
pub fn height(width: u16) -> u16 {
    if width >= WIDE { 1 } else { 2 }
}

impl Footer {
    pub fn new(status: Line<'static>, keys: Vec<Shown>, takes_text: bool) -> Self {
        let mut everywhere = match takes_text {
            true => vec![],
            false => shown(EVERYWHERE),
        };
        everywhere.retain(|key| !key.hint.is_empty());
        let own = keys.into_iter().filter(|key| !key.hint.is_empty());
        Self {
            status,
            own: own.collect(),
            everywhere,
        }
    }

    /// The keys that fit, and where each is.
    fn hints(&self, area: Rect) -> Vec<(Rect, Shown)> {
        let status = match (area.height, self.status.width()) {
            (1, width @ 1..) => width + BETWEEN.width(),
            _ => 0,
        };
        let room = usize::from(area.width).saturating_sub(2 + status);
        let mut own = self.own.clone();
        while !own.is_empty() && width_of(own.iter().chain(&self.everywhere)) > room {
            own.pop();
        }
        let all: Vec<_> = own.into_iter().chain(self.everywhere.clone()).collect();
        let used = width_of(all.iter()).min(room) as u16;
        let y = area.bottom().saturating_sub(1);
        // Beside the status they are on the right, and on a line of their own on the left.
        let mut x = match area.height {
            1 => area.right().saturating_sub(used + 1),
            _ => area.x + 1,
        };
        let mut hints = vec![];
        for key in all {
            let width = width_of([&key]) as u16;
            hints.push((Rect::new(x, y, width, 1), key));
            x += width + BETWEEN.width() as u16;
        }
        hints
    }

    /// The key that a click there presses.
    pub fn key_at(&self, area: Rect, at: Position) -> Option<Key> {
        let mut hints = self.hints(area).into_iter();
        hints.find(|(place, _)| place.contains(at))?.1.key
    }

    pub fn draw(&self, area: Rect, frame: &mut Buffer) {
        frame.set_line(area.x + 1, area.y, &self.status, area.width - 1);
        for (index, (place, key)) in self.hints(area).into_iter().enumerate() {
            if index > 0 {
                let x = place.x.saturating_sub(BETWEEN.width() as u16);
                frame.set_string(x, place.y, BETWEEN, theme::QUIET);
            }
            let (name, does) = key.hint.split_once(' ').unwrap_or((key.hint, ""));
            let hint = Line::from(vec![
                Span::styled(name, theme::STRONG),
                Span::raw(format!(" {does}")),
            ]);
            let room = area.right().saturating_sub(place.x);
            frame.set_line(place.x, place.y, &hint, room.min(place.width));
        }
    }
}

fn width_of<'a>(keys: impl IntoIterator<Item = &'a Shown>) -> usize {
    let widths = keys.into_iter().map(|key| key.hint.width());
    let (count, sum) = widths.fold((0, 0), |(count, sum), width| (count + 1, sum + width));
    sum + BETWEEN.width() * usize::saturating_sub(count, 1)
}
