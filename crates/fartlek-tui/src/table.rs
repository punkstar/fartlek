//! The table of runners, fitted to the window.

use std::time::SystemTime;

use fartlek_core::short_duration;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::list::Order;
use crate::runner::{NOTHING, Row};
use crate::theme;

/// Where the state's name begins. Before it are a mark and the state's symbol.
const INDENT: u16 = 4;
const GAP: usize = 2;

const HEADINGS: [&str; 6] = ["STATE", "NAME", "TARGET", "ACCOUNT", "JOB", "FOR"];
const STATE: usize = 0;
const NAME: usize = 1;
const TARGET: usize = 2;
const ACCOUNT: usize = 3;
const JOB: usize = 4;
const FOR: usize = 5;

/// What gives way first in a narrow window, and down to which width. Zero leaves a column out. After the
/// last of these the table fits in the narrowest window there is.
const GIVE_WAY: [(usize, usize); 6] = [
    (JOB, 24),
    (TARGET, 16),
    (ACCOUNT, 0),
    (TARGET, 8),
    (JOB, 8),
    (NAME, 8),
];

/// What a person has done to a row.
#[derive(Clone, Copy)]
pub struct Mark {
    pub current: bool,
    pub selected: bool,
}

/// How wide each column is.
pub struct Table {
    widths: [usize; 6],
    /// The one that the list goes by.
    by: usize,
}

impl Table {
    /// Fits all of these, whether or not there is room to show every one, so that nothing moves when
    /// the list scrolls.
    pub fn fit(rows: &[Row], order: Order, width: u16) -> Self {
        // Room for the arrow of the order, wherever it is.
        let mut widths = HEADINGS.map(|heading| heading.len() + 2);
        // The longest there are, so that a runner that changes its state moves nothing.
        widths[STATE] = "registering".len();
        widths[FOR] = "4m 59s".len();
        let by = match order {
            Order::Name => NAME,
            Order::State => STATE,
            Order::Target => TARGET,
            Order::Time => FOR,
        };
        for row in rows {
            let account = row.account_shown();
            for (column, text) in [
                (NAME, &row.name),
                (TARGET, &row.target),
                (ACCOUNT, &account),
                (JOB, &row.job),
            ] {
                widths[column] = widths[column].max(text.width());
            }
        }
        let room = usize::from(width.saturating_sub(INDENT + 1));
        for (column, least) in GIVE_WAY {
            let excess = total(&widths).saturating_sub(room);
            if excess == 0 {
                break;
            }
            widths[column] = match least {
                0 => 0,
                _ => {
                    let smallest = least.min(widths[column]);
                    widths[column].saturating_sub(excess).max(smallest)
                }
            };
        }
        // What is left over goes to the jobs, which puts the times at the right edge.
        widths[JOB] += room.saturating_sub(total(&widths));
        Self { widths, by }
    }

    pub fn draw_headings(&self, area: Rect, frame: &mut Buffer) {
        let mut cells = HEADINGS.map(|heading| (heading.to_owned(), theme::STRONG));
        cells[self.by].0 += " ↓";
        self.draw_cells(&cells, area, frame);
    }

    pub fn draw_row(&self, row: &Row, mark: Mark, now: SystemTime, area: Rect, frame: &mut Buffer) {
        let (symbol, style) = row.look(now);
        if mark.selected {
            frame.set_string(area.x, area.y, "✓", theme::STRONG);
        }
        frame.set_string(area.x + 2, area.y, symbol, style);
        let time = row.in_state_for(now).map(short_duration);
        let some = |text: &str| match text {
            "" => (NOTHING.to_owned(), theme::QUIET),
            text => (text.to_owned(), Style::new()),
        };
        let cells = [
            (row.word(), style),
            (row.name.clone(), theme::STRONG),
            some(&row.target),
            some(&row.account_shown()),
            some(&row.job),
            some(&time.unwrap_or_default()),
        ];
        self.draw_cells(&cells, area, frame);
        if mark.current {
            frame.set_style(area, Modifier::REVERSED);
        }
    }

    fn draw_cells(&self, cells: &[(String, Style); 6], area: Rect, frame: &mut Buffer) {
        let mut x = area.x + INDENT;
        for ((text, style), &width) in cells.iter().zip(&self.widths) {
            if width == 0 {
                continue;
            }
            frame.set_string(x, area.y, shorten(text, width), *style);
            x += (width + GAP) as u16;
        }
    }
}

fn total(widths: &[usize; 6]) -> usize {
    let shown = widths.iter().filter(|&&width| width > 0).count();
    widths.iter().sum::<usize>() + GAP * (shown - 1)
}

/// Cuts text to a number of columns, and shows that something is missing.
pub fn shorten(text: &str, width: usize) -> String {
    if text.width() <= width {
        return text.to_owned();
    }
    let mut short = String::new();
    let mut used = 1; // The ellipsis.
    for character in text.chars() {
        used += character.width().unwrap_or(0);
        if used > width {
            break;
        }
        short.push(character);
    }
    short.push('…');
    short
}
