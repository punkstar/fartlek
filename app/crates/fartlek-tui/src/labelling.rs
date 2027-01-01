//! Edits the labels of runners, opened with `L` (TUI-50).

use crossterm::event::KeyCode;
use fartlek_core::runner::{Run, Settings};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::away;
use crate::field::Field;
use crate::keys::{Binding, Key, Shown, action, shown};
use crate::orders::{Act, Deed, Order};
use crate::prose::{count, prose};
use crate::theme;
use crate::view::{Context, Next, View, page_in};

pub struct Labelling {
    names: Vec<String>,
    labels: Field,
    /// What each has now, if they do not all have the same.
    differ: bool,
    /// Why what was typed cannot be used.
    why_not: Option<String>,
}

#[derive(Clone, Copy)]
enum Action {
    Set,
    Leave,
}

const KEYS: &[Binding<Action>] = &[
    Binding {
        on: &[Key::of(KeyCode::Enter)],
        action: Action::Set,
        shown: "Enter",
        hint: "Enter set",
        help: "give the runner these labels",
    },
    Binding {
        on: &[Key::of(KeyCode::Esc)],
        action: Action::Leave,
        shown: "Esc",
        hint: "Esc leave them",
        help: "go back, and change nothing",
    },
];

impl Labelling {
    /// Begins with the labels that the runners have, if they all have the same.
    pub fn new(names: Vec<String>, cx: Context) -> Self {
        let known = &cx.machine.known.runners;
        let labels = names.iter().filter_map(|name| {
            let settings = known.get(name)?.settings.as_ref();
            Some(
                settings
                    .map(|settings| settings.labels.clone())
                    .unwrap_or_default(),
            )
        });
        let mut labels: Vec<_> = labels.collect();
        labels.dedup();
        let differ = labels.len() > 1;
        let labels = match differ {
            true => String::new(),
            false => labels.concat().join(", "),
        };
        Self {
            names,
            labels: Field::with(labels),
            differ,
            why_not: None,
        }
    }

    fn who(&self) -> String {
        match &self.names[..] {
            [only] => only.clone(),
            several => count(several.len(), "runner"),
        }
    }

    fn set(&mut self, cx: Context) -> Next {
        if !cx.machine.knows() {
            return Next::Stay;
        }
        match labels_in(self.labels.text()) {
            Err(why) => {
                self.why_not = Some(why);
                Next::Stay
            }
            Ok(labels) => {
                let deeds = vec![Deed::Label(labels)];
                let names = self.names.iter().cloned();
                Next::Do(Order {
                    act: Act::Label,
                    runners: names.map(|name| (name, deeds.clone())).collect(),
                })
            }
        }
    }
}

/// The labels in what was typed, with commas or spaces between them. If one cannot be a label, says why,
/// in whole sentences.
pub fn labels_in(text: &str) -> Result<Vec<String>, String> {
    let labels = text.split([',', ' ']).filter(|label| !label.is_empty());
    match Settings::new(labels, [], Run::Running) {
        Ok(settings) => Ok(settings.labels.iter().map(ToString::to_string).collect()),
        Err(invalid) => Err(format!(
            "Those labels cannot be used, because {}. {}",
            invalid.why, invalid.next
        )),
    }
}

impl View for Labelling {
    fn title(&self) -> &'static str {
        "Labels"
    }

    fn keys(&self) -> Vec<Shown> {
        shown(KEYS)
    }

    fn takes_text(&self) -> bool {
        true
    }

    fn is_question(&self) -> bool {
        true
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        match action(KEYS, key) {
            Some(Action::Set) => return self.set(cx),
            Some(Action::Leave) => return Next::Back,
            None if self.labels.press(key) => self.why_not = None,
            None => {}
        }
        Next::Stay
    }

    fn paste(&mut self, text: &str, _cx: Context) {
        self.labels.paste(text);
        self.why_not = None;
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let page = page_in(cx.body);
        if away::draw(cx, page, frame) {
            return;
        }
        let line = |y| Rect {
            y: page.y + y,
            height: 1,
            ..page
        };
        let title = format!("Labels of {}", self.who());
        frame.set_line(
            page.x,
            page.y,
            &Line::styled(title, theme::STRONG),
            page.width,
        );
        frame.set_string(page.x, page.y + 2, "Labels  ", theme::QUIET);
        let field = Rect {
            x: page.x + 8,
            width: page.width.saturating_sub(8),
            ..line(2)
        };
        self.labels.draw(true, field, frame);

        let mut text = vec![];
        if let Some(why) = &self.why_not {
            text.push(Line::from(vec![
                Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN),
                Span::raw(format!(" {why}")),
            ]));
            text.push(Line::default());
        }
        if self.differ {
            text.push(prose(
                "They do not all have the same labels now. What you type takes the place of what each has.",
            ));
            text.push(Line::default());
        }
        text.push(prose(
            "Put a comma between two. GitHub changes them at once. The ones that GitHub's runner adds by \
             itself, such as `self-hosted`, stay.",
        ));
        if let Ok(labels) = labels_in(self.labels.text()) {
            let labels = match &labels[..] {
                [] => "--clear".to_owned(),
                labels => format!("--labels {}", labels.join(",")),
            };
            let command = format!("`fartlek label {} {labels}`", self.names.join(" "));
            text.push(Line::default());
            text.push(Line::styled(command, theme::STRONG));
        }
        let rest = Rect {
            y: page.y + 4,
            height: page.height.saturating_sub(4),
            ..page
        };
        let text = Paragraph::new(text).wrap(Wrap { trim: false });
        text.render(rest.intersection(frame.area), frame);
    }
}
