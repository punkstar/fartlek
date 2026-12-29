//! Tables that fit the terminal (CLI-5).

use anstyle::Style;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::terminal::Stream;

const GAP: usize = 2;
const HEADING: Style = Style::new().bold();

pub struct Column {
    heading: &'static str,
    /// When a table is too wide, the columns with the lowest importance are shortened first.
    importance: u8,
}

impl Column {
    pub const fn new(heading: &'static str, importance: u8) -> Self {
        Self {
            heading,
            importance,
        }
    }
}

/// One value. Its text says everything, because its style and link are not always shown
/// (CLI-4).
pub struct Cell {
    text: String,
    style: Style,
    link: Option<String>,
}

impl Cell {
    pub fn new(text: impl AsRef<str>) -> Self {
        Self {
            text: printable(text.as_ref()),
            style: Style::new(),
            link: None,
        }
    }

    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Links the text to a page, where the terminal supports links (CLI-6).
    pub fn link(mut self, url: &str) -> Self {
        self.link = Some(printable(url));
        self
    }
}

pub struct Table<const N: usize> {
    pub columns: [Column; N],
    pub rows: Vec<[Cell; N]>,
}

impl<const N: usize> Table<N> {
    /// A table whose headings are all empty is drawn without them.
    pub fn render(&self, stream: Stream) -> String {
        let widths = self.widths(stream.width);
        let headings = self
            .columns
            .each_ref()
            .map(|column| Cell::new(column.heading).style(HEADING));
        let headings = Some(&headings).filter(|row| row.iter().any(|cell| !cell.text.is_empty()));
        let mut page = String::new();
        for row in headings.into_iter().chain(&self.rows) {
            let mut line = String::new();
            let mut padding = 0;
            for (cell, &width) in row.iter().zip(&widths) {
                if width == 0 {
                    continue;
                }
                let text = shorten(&cell.text, width);
                if !text.is_empty() {
                    line.extend(std::iter::repeat_n(' ', padding));
                    padding = 0;
                }
                padding += width - text.width() + GAP;
                line.push_str(&decorate(&text, cell, stream));
            }
            page.push_str(&line);
            page.push('\n');
        }
        page
    }

    /// How wide each column is drawn. Zero leaves the column out.
    fn widths(&self, available: Option<usize>) -> [usize; N] {
        let mut widths = std::array::from_fn(|index| {
            let cells = self.rows.iter().map(|row| row[index].text.width());
            let heading = self.columns[index].heading.width();
            cells.fold(heading, usize::max)
        });
        let Some(available) = available else {
            return widths;
        };

        let mut least_important_first: [usize; N] = std::array::from_fn(|index| index);
        least_important_first.sort_by_key(|&index| self.columns[index].importance);
        // Headings stay whole while they can. In a terminal too narrow even for one letter
        // of each column, columns go.
        let headings = self.columns.each_ref().map(|column| column.heading.width());
        for smallest in [headings, [1; N], [0; N]] {
            for &index in &least_important_first {
                let excess = total(&widths).saturating_sub(available);
                if excess == 0 {
                    return widths;
                }
                let least = smallest[index].min(widths[index]);
                widths[index] = widths[index].saturating_sub(excess).max(least);
            }
        }
        widths
    }
}

fn total(widths: &[usize]) -> usize {
    let shown = widths.iter().filter(|&&width| width > 0).count();
    widths.iter().sum::<usize>() + GAP * shown.saturating_sub(1)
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

fn decorate(text: &str, cell: &Cell, stream: Stream) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut text = text.to_owned();
    if stream.color && !cell.style.is_plain() {
        text = format!("{}{text}{:#}", cell.style, cell.style);
    }
    match &cell.link {
        Some(url) if stream.links => format!("\x1b]8;;{url}\x1b\\{text}\x1b]8;;\x1b\\"),
        _ => text,
    }
}

/// Replaces what could move the cursor, change colours or break a line. Names and messages
/// can come from GitHub or from a job, and are never instructions to the terminal.
pub fn printable(text: &str) -> String {
    text.replace(char::is_control, "\u{fffd}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: Stream = Stream {
        color: false,
        links: false,
        width: None,
        live: false,
    };

    fn runners() -> Table<3> {
        let row = |name, state, target| [name, state, target].map(Cell::new);
        Table {
            columns: [
                Column::new("NAME", 2),
                Column::new("STATE", 3),
                Column::new("TARGET", 1),
            ],
            rows: vec![
                row("ios-app", "Idle", "acme/an-app-with-a-long-name"),
                row("日本語", "Running", "acme/api"),
            ],
        }
    }

    fn at(width: usize) -> String {
        runners().render(Stream {
            width: Some(width),
            ..FILE
        })
    }

    #[test]
    fn cli_5_the_least_important_columns_are_shortened_first() {
        let pages = [80, 30, 20, 9, 4].map(|width| format!("{width} columns\n{}", at(width)));
        insta::assert_snapshot!(pages.join("\n"));
    }

    #[test]
    fn cli_5_no_line_is_ever_wider_than_the_terminal() {
        for width in 1..60 {
            for line in at(width).lines() {
                assert!(line.width() <= width, "{line:?} in {width} columns");
            }
        }
    }

    #[test]
    fn cli_5_nothing_is_shortened_when_the_output_is_not_a_terminal() {
        assert!(!runners().render(FILE).contains('…'));
        assert_eq!(runners().render(FILE), at(1000));
    }

    #[test]
    fn cli_6_a_cell_links_to_a_page_only_where_links_work() {
        let table = || Table {
            columns: [Column::new("TARGET", 1), Column::new("STATE", 1)],
            rows: vec![[
                Cell::new("acme/api").link("https://github.com/acme/api"),
                Cell::new("Idle"),
            ]],
        };
        let links = Stream {
            links: true,
            width: Some(80),
            ..FILE
        };
        assert_eq!(
            table().render(links).lines().last(),
            Some("\x1b]8;;https://github.com/acme/api\x1b\\acme/api\x1b]8;;\x1b\\  Idle")
        );
        assert_eq!(table().render(FILE).lines().last(), Some("acme/api  Idle"));
    }

    #[test]
    fn cli_5_a_value_cannot_control_the_terminal_or_break_a_line() {
        let table = Table {
            columns: [Column::new("NAME", 1)],
            rows: vec![[Cell::new("a\x1b[2J\nb").link("https://x/\x1b\\")]],
        };
        let page = table.render(FILE);
        assert_eq!(page.lines().count(), 2);
        assert!(!page.contains('\x1b'), "{page:?}");
    }
}
