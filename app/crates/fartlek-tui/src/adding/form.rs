//! Step two: what the runner is called, whom its jobs run as, whether it has a
//! desktop, its labels, and how many there are (TUI-41, TUI-44).

use crossterm::event::KeyCode;
use fartlek_api::accounts::v1::{Account, AccountKind, AccountState};
use fartlek_core::account::AccountName;
use fartlek_core::finding::accounts::warn_of_sharing;
use fartlek_core::runner::{
    RunnerName, check_desktop, check_free, default_name, default_pool_name, expand,
    warn_of_one_desktop,
};
use fartlek_core::{Invalid, Target};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};

use super::Checked;
use crate::field::Field;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::labelling::labels_in;
use crate::orders::{Act, Deed, NewRunner, Order};
use crate::prose::{marked, wrapped};
use crate::runner::Row;
use crate::theme;
use crate::view::{Context, page_in};

pub struct Form {
    checked: Checked,
    at: Part,
    name: Field,
    /// Whether the person has written the name. Until then it follows from the others.
    has_own_name: bool,
    account: String,
    /// The same for the account.
    has_own_account: bool,
    /// Whether it has the desktop of the account's user.
    gui: bool,
    labels: Field,
    count: Field,
    /// Why what is filled in cannot be used. Whole sentences.
    why_not: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Name,
    Account,
    Desktop,
    Labels,
    Count,
}

/// From top to bottom.
const PARTS: [(Part, &str); 5] = [
    (Part::Name, "Name"),
    (Part::Account, "Account"),
    (Part::Desktop, "Desktop"),
    (Part::Labels, "Labels"),
    (Part::Count, "Count"),
];

/// How wide the column with what a line is.
const LABEL: u16 = 10;

/// What came of a key.
pub enum After {
    Nothing,
    /// Back to the choice of the target.
    Back,
    Add(Order),
}

#[derive(Clone, Copy)]
enum Action {
    Enter,
    Down,
    Up,
    More,
    Less,
    Leave,
}

const KEYS: &[Binding<Action>] = &[
    Binding {
        on: &[Key::of(KeyCode::Enter)],
        action: Action::Enter,
        shown: "Enter",
        hint: "Enter next, and on the last line add",
        help: "go to the next line. On the last one, add the runner",
    },
    Binding {
        on: &[Key::of(KeyCode::Tab), Key::of(KeyCode::Down)],
        action: Action::Down,
        shown: "Tab ↓",
        hint: "Tab next",
        help: "go to the next line",
    },
    Binding {
        on: &[Key::of(KeyCode::BackTab), Key::of(KeyCode::Up)],
        action: Action::Up,
        shown: "Shift-Tab ↑",
        hint: "",
        help: "go to the line before",
    },
    Binding {
        on: &[Key::of(KeyCode::Right)],
        action: Action::More,
        shown: "→",
        hint: "",
        help: "take the next account, a desktop or none, or one runner more",
    },
    Binding {
        on: &[Key::of(KeyCode::Left)],
        action: Action::Less,
        shown: "←",
        hint: "",
        help: "take the account before, a desktop or none, or one runner less",
    },
    Binding {
        on: &[Key::of(KeyCode::Esc)],
        action: Action::Leave,
        shown: "Esc",
        hint: "Esc back",
        help: "go back to the choice of the target",
    },
];

/// The accounts that a runner can be given now.
fn ready(cx: Context) -> Vec<String> {
    let accounts = cx.machine.known.accounts.values();
    let ready = accounts.filter(|account| account.state() == AccountState::Ready);
    ready.map(|account| account.name.clone()).collect()
}

impl Form {
    pub fn new(checked: Checked) -> Self {
        Self {
            checked,
            at: Part::Name,
            name: Field::default(),
            has_own_name: false,
            account: String::new(),
            has_own_account: false,
            gui: false,
            labels: Field::default(),
            count: Field::with("1".to_owned()),
            why_not: None,
        }
    }

    pub fn target(&self) -> &str {
        &self.checked.target
    }

    pub fn keys(&self) -> Vec<Shown> {
        shown(KEYS)
    }

    fn count(&self) -> Option<u16> {
        self.count
            .text()
            .trim()
            .parse()
            .ok()
            .filter(|count| *count > 0)
    }

    /// Fills in what the person has not. Runners and accounts come and go while the form is open.
    pub fn refresh(&mut self, cx: Context) {
        let accounts = ready(cx);
        if !self.has_own_account || !accounts.contains(&self.account) {
            self.has_own_account = false;
            self.account = self.default_account(accounts, cx);
        }
        // One that was taken away is found again, once the person goes on without writing another.
        if self.at != Part::Name && self.name.text().trim().is_empty() {
            self.has_own_name = false;
        }
        if !self.has_own_name
            && let Ok(target) = Target::parse(&self.checked.target)
        {
            let runners = cx.machine.known.runners.values().map(Row::new);
            let taken = runners.flat_map(|row| [row.name, row.pool]);
            let taken: Vec<_> = taken.chain(self.checked.taken.clone()).collect();
            let taken = taken.iter().map(String::as_str);
            let name = match self.count() {
                None | Some(1) => default_name(&target, taken),
                Some(count) => default_pool_name(&target, count, taken),
            };
            self.name = Field::with(name.to_string());
        }
    }

    /// The one that this target's runners have already, or else one that has no runners, or else the
    /// first. The person sees it before anything happens.
    fn default_account(&self, accounts: Vec<String>, cx: Context) -> String {
        let runners: Vec<_> = cx.machine.known.runners.values().map(Row::new).collect();
        let targets = |account: &str| {
            let own = runners.iter().filter(|row| row.account == account);
            own.map(|row| row.target.trim_end_matches(" (org)"))
                .collect::<Vec<_>>()
        };
        let is_alone = |target: &&str| target.eq_ignore_ascii_case(&self.checked.target);
        let rank = |account: &String| {
            let targets = targets(account);
            match targets.is_empty() {
                true => 1,
                false if targets.iter().all(is_alone) => 0,
                false => 2,
            }
        };
        accounts.into_iter().min_by_key(rank).unwrap_or_default()
    }

    pub fn press(&mut self, key: Key, cx: Context) -> After {
        match action(KEYS, key) {
            Some(Action::Enter) if self.at == Part::Count => match self.order(cx) {
                Ok(order) => return After::Add(order),
                Err(why) => self.why_not = Some(why),
            },
            Some(Action::Enter | Action::Down) => self.go(1),
            Some(Action::Up) => self.go(-1),
            Some(Action::More) => self.change(1, cx),
            Some(Action::Less) => self.change(-1, cx),
            Some(Action::Leave) => return After::Back,
            None => {
                let was_typed = match self.at {
                    Part::Name => self.name.press(key),
                    Part::Account | Part::Desktop => false,
                    Part::Labels => self.labels.press(key),
                    Part::Count => self.count.press(key),
                };
                if was_typed {
                    self.was_typed();
                }
            }
        }
        After::Nothing
    }

    pub fn paste(&mut self, text: &str) {
        match self.at {
            Part::Name => self.name.paste(text),
            Part::Account | Part::Desktop => return,
            Part::Labels => self.labels.paste(text),
            Part::Count => self.count.paste(text),
        }
        self.was_typed();
    }

    fn was_typed(&mut self) {
        self.why_not = None;
        self.has_own_name |= self.at == Part::Name;
    }

    fn go(&mut self, by: isize) {
        let at = PARTS.iter().position(|(part, _)| *part == self.at);
        let at = at.unwrap_or_default().saturating_add_signed(by);
        self.at = PARTS[at.min(PARTS.len() - 1)].0;
    }

    fn change(&mut self, by: isize, cx: Context) {
        match self.at {
            Part::Name | Part::Labels => return,
            Part::Account => {
                let accounts = ready(cx);
                let at = accounts.iter().position(|name| *name == self.account);
                let all = accounts.len().max(1) as isize;
                let at = (at.unwrap_or_default() as isize + by).rem_euclid(all);
                if let Some(account) = accounts.get(at as usize) {
                    self.account = account.clone();
                    self.has_own_account = true;
                }
            }
            Part::Desktop => self.gui = !self.gui,
            Part::Count => {
                let count = self.count().unwrap_or(1);
                let count = match by {
                    1.. => count.saturating_add(1),
                    _ => (count - 1).max(1),
                };
                self.count = Field::with(count.to_string());
            }
        }
        self.why_not = None;
    }

    /// What is to be done, or why it cannot be.
    fn order(&self, cx: Context) -> Result<Order, String> {
        let count = self
            .count()
            .ok_or("That count cannot be used. Give a whole number of 1 or more.")?;
        let cannot = |invalid: Invalid| {
            format!(
                "That name cannot be used, because {}. {}",
                invalid.why, invalid.next
            )
        };
        let name = RunnerName::parse(self.name.text().trim()).map_err(cannot)?;
        let (names, pool) = expand(&name, count).map_err(cannot)?;
        let rows: Vec<_> = cx.machine.known.runners.values().map(Row::new).collect();
        let others = rows.iter().map(|row| (&*row.name, &*row.pool));
        let others: Vec<_> = others.collect();
        check_free(&names, pool.as_ref(), &others).map_err(cannot)?;
        if let Some(why) = self.no_desktop(cx) {
            return Err(why);
        }
        let target = &self.checked.target;
        let is_taken = |name: &&RunnerName| {
            let mut taken = self.checked.taken.iter();
            taken.any(|taken| taken.eq_ignore_ascii_case(name.as_str()))
        };
        if let Some(name) = names.iter().find(is_taken) {
            return Err(format!(
                "GitHub already has a runner called `{name}` for {target}. Choose another name."
            ));
        }
        let labels = labels_in(self.labels.text())?;
        let runners = names.iter().map(|name| {
            let new = NewRunner {
                target: target.clone(),
                pool: pool.as_ref().map(ToString::to_string),
                account: self.account.clone(),
                gui: self.gui,
                labels: labels.clone(),
            };
            (name.to_string(), vec![Deed::Add(new)])
        });
        Ok(Order {
            act: Act::Add,
            runners: runners.collect(),
        })
    }

    fn chosen<'a>(&self, cx: Context<'a>) -> Option<&'a Account> {
        let mut accounts = cx.machine.known.accounts.values();
        accounts.find(|account| account.name == self.account)
    }

    /// Why it cannot have the desktop that it is to have (GUI-3).
    fn no_desktop(&self, cx: Context) -> Option<String> {
        let is_managed = self.chosen(cx)?.kind() == AccountKind::Managed;
        let name = AccountName::parse(&self.account).ok()?;
        let refused = check_desktop(&name, self.gui && is_managed).err()?;
        Some(format!(
            "It cannot be added like this, because {}. {}",
            refused.why, refused.next
        ))
    }

    /// What a desktop means for it, if it is to have one.
    fn desktop_notes(&self, cx: Context, rows: &[Row], width: usize) -> Vec<Line<'static>> {
        let Some(account) = self.chosen(cx).filter(|_| self.gui) else {
            return vec![];
        };
        if let Some(why) = self.no_desktop(cx) {
            let symbol = Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN);
            return marked(symbol, &why, width);
        }
        let text = format!(
            "It works only while the user `{}` is signed in. Whether it has a desktop cannot be changed later.",
            account.user
        );
        let mut notes = wrapped(&text, width);
        let name = RunnerName::parse(self.name.text().trim());
        let new = name.and_then(|name| expand(&name, self.count().unwrap_or(1)));
        let new = new.map(|(names, _)| names).unwrap_or_default();
        let others = rows.iter();
        let others = others.filter(|row| row.gui && row.account == self.account);
        let all = others.map(|row| &*row.name);
        let all: Vec<_> = all.chain(new.iter().map(RunnerName::as_str)).collect();
        if let Some(warning) = warn_of_one_desktop(&self.account, &all) {
            let symbol = Span::styled(theme::NEEDS_SOMEONE_SYMBOL, theme::NEEDS_SOMEONE);
            notes.push(Line::default());
            notes.extend(marked(symbol, &warning, width));
        }
        notes
    }

    /// Where each line of the form is.
    fn lines(cx: Context) -> impl Iterator<Item = (Rect, Part, &'static str)> {
        let page = page_in(cx.body);
        let first = page.y + if page.height < ROOMY { 1 } else { 2 };
        (first..).zip(PARTS).map(move |(y, (part, label))| {
            (
                Rect {
                    y,
                    height: 1,
                    ..page
                },
                part,
                label,
            )
        })
    }

    pub fn click(&mut self, at: Position, cx: Context) {
        if let Some((_, part, _)) = Self::lines(cx).find(|(line, ..)| line.contains(at)) {
            self.at = part;
        }
    }

    /// What there is to know about it as it is filled in.
    fn notes(&self, cx: Context, width: usize) -> Vec<Line<'static>> {
        if let Some(why) = &self.why_not {
            let symbol = Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN);
            return marked(symbol, why, width);
        }
        let mut notes = vec![];
        let (name, target) = (self.name.text().trim(), &self.checked.target);
        let mut command = format!(
            "fartlek add {target} --name {name} --account {}",
            self.account
        );
        if self.gui {
            command += " --gui";
        }
        if let Ok(labels) = labels_in(self.labels.text())
            && !labels.is_empty()
        {
            command += &format!(" --labels {}", labels.join(","));
        }
        if let Some(count @ 2..) = self.count() {
            command += &format!(" --count {count}");
            let text = format!(
                "They are called {name}-1 to {name}-{count}, and `{name}` stands for all of them."
            );
            notes.extend(wrapped(&text, width));
            if usize::from(count) > fartlek_core::runner::AT_ONCE {
                let text = format!(
                    "{} are added at a time. Keep Fartlek open until the last one has begun.",
                    fartlek_core::runner::AT_ONCE
                );
                notes.extend(wrapped(&text, width));
            }
            notes.push(Line::default());
        }
        notes.extend(wrapped(&format!("`{command}`"), width));
        let rows: Vec<_> = cx.machine.known.runners.values().map(Row::new).collect();
        // Before what was there to read already when the desktop was chosen.
        let desktop = self.desktop_notes(cx, &rows, width);
        if !desktop.is_empty() {
            notes.push(Line::default());
            notes.extend(desktop);
        }
        let sharing = rows.iter().filter(|row| row.account == self.account);
        let sharing: Vec<_> = sharing
            .map(|row| (&*row.name, row.target.trim_end_matches(" (org)")))
            .collect();
        if let Some(warning) = warn_of_sharing(&self.account, target, &sharing) {
            let symbol = Span::styled(theme::NEEDS_SOMEONE_SYMBOL, theme::NEEDS_SOMEONE);
            notes.push(Line::default());
            notes.extend(marked(symbol, &warning, width));
        }
        notes
    }

    pub fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        let title = format!("Add a runner for {}", self.checked.target);
        frame.set_line(
            page.x,
            page.y,
            &Line::styled(title, theme::STRONG),
            page.width,
        );
        let mut end = page.y;
        for (line, part, label) in Self::lines(cx) {
            frame.set_string(line.x, line.y, label, theme::QUIET);
            let is_here = part == self.at;
            let field = Rect {
                x: line.x + LABEL,
                width: line.width.saturating_sub(LABEL),
                ..line
            };
            match part {
                Part::Name => self.name.draw(is_here, field, frame),
                Part::Labels => self.labels.draw(is_here, field, frame),
                Part::Count => self.count.draw(is_here, field, frame),
                Part::Account => {
                    let others = ready(cx).len().saturating_sub(1);
                    let hint = (others > 0).then(|| format!("{others} more"));
                    choice(&self.account, hint, is_here, field, frame);
                }
                Part::Desktop => {
                    let (value, other) = match self.gui {
                        true => ("yes", "no"),
                        false => ("no", "yes, for UI tests of Mac apps"),
                    };
                    choice(value, Some(other.to_owned()), is_here, field, frame);
                }
            }
            end = line.bottom();
        }
        let first = end + 1;
        let room = page.bottom().saturating_sub(first).into();
        let notes = fitted(self.notes(cx, page.width.into()), room);
        for (y, line) in (first..page.bottom()).zip(notes) {
            frame.set_line(page.x, y, &line, page.width);
        }
    }
}

/// Draws a value that is chosen and not typed, with what the arrows have to offer while the person is there.
fn choice(value: &str, hint: Option<String>, is_here: bool, field: Rect, frame: &mut Buffer) {
    let style = match is_here {
        true => Modifier::REVERSED,
        false => Modifier::empty(),
    };
    let mut text = vec![Span::styled(value.to_owned(), style)];
    if let Some(hint) = hint.filter(|_| is_here) {
        text.push(Span::styled(format!("  ← → {hint}"), theme::QUIET));
    }
    frame.set_line(field.x, field.y, &Line::from(text), field.width);
}

/// These lines, or as many as there is room for and one that says that there are more.
fn fitted(mut lines: Vec<Line<'static>>, room: usize) -> Vec<Line<'static>> {
    if lines.len() > room {
        lines.truncate(room.saturating_sub(1));
        let more = "… There is more to read in a larger window.";
        lines.push(Line::styled(more, theme::QUIET));
    }
    lines
}

/// From how many lines on there is room for one between the title and the form.
const ROOMY: u16 = 12;
