//! Which runners the dashboard lists, in which order, and which one is the current one.

use std::cmp::Ordering;

use crate::machine::Known;
use crate::runner::Row;

/// The place in the list, and the part of it that is in the window.
#[derive(Default)]
pub struct Place {
    /// The current runner, by its name, because the list changes under it. `None` before there was one.
    current: Option<String>,
    /// Where it was when it was last seen.
    at: usize,
    /// How many rows are above the window.
    above: usize,
}

impl Place {
    /// Finds the current runner again in a list that may have changed. If it is gone, the one in its
    /// place is current.
    pub fn refresh(&mut self, rows: &[Row], room: usize) {
        // Without any, this is remembered until there are some again.
        let Some(last) = rows.len().checked_sub(1) else {
            return;
        };
        let current = self.current.as_ref();
        let found = rows.iter().position(|row| Some(&row.name) == current);
        self.at = found.unwrap_or(self.at).min(last);
        self.current = Some(rows[self.at].name.clone());
        let room = room.max(1);
        let most = rows.len().saturating_sub(room);
        let least = (self.at + 1).saturating_sub(room);
        self.above = self.above.min(self.at).max(least).min(most);
    }

    pub fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    pub fn above(&self) -> usize {
        self.above
    }

    /// Makes another one current. [`refresh`](Self::refresh) then finds where it is.
    pub fn go_to(&mut self, at: usize, rows: &[Row]) {
        if let Some(row) = rows.get(at.min(rows.len().saturating_sub(1))) {
            self.current = Some(row.name.clone());
        }
    }

    pub fn go_by(&mut self, by: isize, rows: &[Row]) {
        self.go_to(self.at.saturating_add_signed(by), rows);
    }

    /// Moves the window. The current one stays the same for as long as it is inside.
    pub fn scroll(&mut self, by: isize, rows: &[Row], room: usize) {
        let room = room.max(1);
        let most = rows.len().saturating_sub(room);
        self.above = self.above.saturating_add_signed(by).min(most);
        self.go_to(self.at.clamp(self.above, self.above + room - 1), rows);
    }
}

/// The runners, in order.
pub fn rows(known: &Known) -> Vec<Row> {
    let mut rows: Vec<_> = known.runners.values().map(Row::new).collect();
    rows.sort_by(|a, b| {
        // Whatever waits for a person is at the top (TUI-21).
        let needs = b.needs_someone().cmp(&a.needs_someone());
        needs.then_with(|| by_pool(a, b))
    });
    rows
}

/// Has the runners of a pool stand together, and one that was made alone among the pools.
fn by_pool(a: &Row, b: &Row) -> Ordering {
    let groups = natural(group(a), group(b));
    groups.then_with(|| natural(&a.name, &b.name))
}

fn group(row: &Row) -> &str {
    match row.pool.as_str() {
        "" => &row.name,
        pool => pool,
    }
}

/// Compares names as people do, who put `web-2` before `web-10`.
fn natural(a: &str, b: &str) -> Ordering {
    parts(a).cmp(&parts(b)).then_with(|| a.cmp(b))
}

/// Text, and the number that comes after it, if one does.
fn parts(name: &str) -> Vec<(&str, Option<u64>)> {
    let digit = |c: char| c.is_ascii_digit();
    let mut parts = vec![];
    let mut rest = name;
    while !rest.is_empty() {
        let (text, after) = rest.split_at(rest.find(digit).unwrap_or(rest.len()));
        let end = after.find(|c| !digit(c)).unwrap_or(after.len());
        let (number, after) = after.split_at(end);
        // One that is too long to be a number counts as the largest.
        let number = (!number.is_empty()).then(|| number.parse().unwrap_or(u64::MAX));
        parts.push((text, number));
        rest = after;
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tui_21_numbers_in_names_are_in_the_order_of_numbers() {
        let mut names = ["web-10", "web-2", "web", "api", "web-1", "web-2-old"];
        names.sort_by(|a, b| natural(a, b));
        let expected = ["api", "web", "web-1", "web-2", "web-2-old", "web-10"];
        assert_eq!(names, expected);
    }
}
