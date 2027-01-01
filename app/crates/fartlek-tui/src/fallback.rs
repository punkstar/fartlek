//! Saves the token that the fallback action needs as a secret of repositories (TUI-72 to TUI-74). There is no
//! key for it, because it is rarely needed. The palette has it.

use std::time::Duration;

use crossterm::event::KeyCode;
use fartlek_api::runners::v1::target::Kind;
use fartlek_core::{Repository, parse_token};
use ratatui::buffer::Buffer;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use crate::asking::{Page, width};
use crate::field::Field;
use crate::keys::{Binding, Key, Shown};
use crate::machine::Trouble;
use crate::orders::{About, Act, Deed, Order, Pasted};
use crate::prose::{marked, waiting, wrapped};
use crate::theme;
use crate::view::{Context, Next, View};
use crate::wishes::{Answer, Wish, Wishes};

/// What the person needs to know to make a token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TokenPage {
    /// The repositories that get it, in GitHub's spelling.
    pub repositories: Vec<String>,
    /// The ones that have one already.
    pub replaced: Vec<String>,
    /// GitHub's page for a new token, in ASCII.
    pub address: String,
    /// Whether a browser may open it from here.
    pub can_open: bool,
    /// The permission that the token needs, as GitHub shows it.
    pub permission: &'static str,
    /// What to paste in a simulation.
    pub pretend: Option<String>,
}

pub struct Fallback {
    /// The organisation whose runners these are, if they are an organisation's.
    organisation: Option<String>,
    repositories: Vec<String>,
    stage: Stage,
    /// What is typed: the names of repositories, and then the token.
    typed: Field,
    /// Why what was typed cannot be used.
    why_not: Option<&'static str>,
    page: Page,
}

enum Stage {
    /// The selected runners are for too much at once.
    Refused,
    /// The person says which repositories of the organisation.
    Naming,
    /// GitHub is asked.
    Looking,
    Failed(Trouble),
    Ready(TokenPage, Opening),
    /// The token is on its way.
    Saving(TokenPage),
    Saved,
}

/// What became of GitHub's page.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Opening {
    Closed,
    /// For the so manieth time.
    Asked(u64),
    Opened(u64),
    /// No browser can be opened here.
    Impossible,
}

#[derive(Clone, Copy)]
enum Action {
    Enter,
    Down,
    Up,
    Leave,
}

const ENTER: &[Key] = &[Key::of(KeyCode::Enter)];

const fn enter(hint: &'static str, help: &'static str) -> Binding<Action> {
    Binding {
        on: ENTER,
        action: Action::Enter,
        shown: "Enter",
        hint,
        help,
    }
}

const NAME: Binding<Action> = enter("Enter go on", "go on with these repositories");
const OPEN: Binding<Action> = enter("Enter open the page", "open GitHub's page in the browser");
const SAVE: Binding<Action> = enter("Enter save", "try the token, and save it");

const OTHERS: [Binding<Action>; 3] = [
    Binding {
        on: &[Key::of(KeyCode::Esc)],
        action: Action::Leave,
        shown: "Esc",
        hint: "Esc back",
        help: "go back. A token that is being saved is still saved",
    },
    Binding {
        on: &[Key::of(KeyCode::Down)],
        action: Action::Down,
        shown: "↓",
        hint: "",
        help: "go down",
    },
    Binding {
        on: &[Key::of(KeyCode::Up)],
        action: Action::Up,
        shown: "↑",
        hint: "",
        help: "go up",
    },
];

const NOT_A_TOKEN: &str = "That is not a token. Paste the whole token, and nothing else.";

impl Fallback {
    pub fn new(runners: &[String], cx: Context) -> Self {
        let known = &cx.machine.known.runners;
        let (mut repositories, mut organisations): (Vec<String>, Vec<String>) = (vec![], vec![]);
        for name in runners {
            let identity = known.get(name).and_then(|runner| runner.identity.as_ref());
            let target = identity.and_then(|identity| identity.target.as_ref());
            let (all, one) = match target.and_then(|target| target.kind.as_ref()) {
                Some(Kind::Repository(name)) => (&mut repositories, name),
                Some(Kind::Organisation(name)) => (&mut organisations, name),
                None => continue,
            };
            if !all.iter().any(|other| other.eq_ignore_ascii_case(one)) {
                all.push(one.clone());
            }
        }
        let stage = match (&repositories[..], &organisations[..]) {
            ([first, others @ ..], []) if others.iter().all(|other| same_owner(first, other)) => {
                Stage::Looking
            }
            ([], [_]) => Stage::Naming,
            _ => Stage::Refused,
        };
        Self {
            organisation: organisations.pop(),
            repositories,
            stage,
            typed: Field::default(),
            why_not: None,
            page: Page::default(),
        }
    }

    fn bindings(&self) -> Vec<&'static Binding<Action>> {
        let enter = match &self.stage {
            Stage::Naming => Some(&NAME),
            Stage::Ready(..) if !self.typed.text().is_empty() => Some(&SAVE),
            Stage::Ready(page, _) if page.can_open => Some(&OPEN),
            _ => None,
        };
        enter.into_iter().chain(&OTHERS).collect()
    }

    /// What an order for these is called by.
    fn names(&self) -> String {
        self.repositories.join(", ")
    }

    fn enter(&mut self) -> Next {
        match &mut self.stage {
            Stage::Naming => {
                let organisation = self.organisation.as_deref().unwrap_or_default();
                match repositories_in(self.typed.text(), organisation) {
                    Some(repositories) => {
                        self.repositories = repositories;
                        self.typed = Field::default();
                        self.stage = Stage::Looking;
                    }
                    None => {
                        self.why_not = Some(
                            "Type the names of one or more of its repositories, with a comma between two.",
                        );
                    }
                }
            }
            Stage::Ready(page, opening) if self.typed.text().is_empty() => {
                if page.can_open {
                    *opening = match *opening {
                        Opening::Closed => Opening::Asked(1),
                        Opening::Opened(times) => Opening::Asked(times + 1),
                        other => other,
                    };
                }
            }
            Stage::Ready(page, _) => {
                let token = parse_token(self.typed.text().as_bytes()).ok().flatten();
                let Some(token) = token else {
                    self.why_not = Some(NOT_A_TOKEN);
                    return Next::Stay;
                };
                self.typed = Field::default();
                self.stage = Stage::Saving(page.clone());
                let deed = Deed::SaveFallbackToken {
                    repositories: self.repositories.clone(),
                    org: self.organisation.is_some(),
                    token: Pasted::new(token),
                };
                return Next::Do(Order {
                    act: Act::SaveFallbackToken,
                    runners: vec![(self.names(), vec![deed])],
                });
            }
            _ => {}
        }
        Next::Stay
    }

    /// What is typed into, if anything is.
    fn field(&self, width: usize) -> Option<Line<'static>> {
        let (label, text) = match &self.stage {
            Stage::Naming => ("Repositories  ", self.typed.text()),
            Stage::Ready(..) if self.typed.text().is_empty() => ("Token  ", ""),
            // Whoever looks over a shoulder does not need it (GH-7).
            Stage::Ready(..) => ("Token  ", "…"),
            _ => return None,
        };
        let room = width.saturating_sub(label.len() + 1);
        let text = Field::with(text.to_owned()).end(room).to_owned();
        Some(Line::from(vec![
            Span::styled(label, theme::QUIET),
            Span::raw(text),
            Span::styled(" ", Modifier::REVERSED),
        ]))
    }

    /// The page, and in which of its lines the address begins, if it is shown. Those are left free.
    fn lines(&self, cx: Context) -> (Vec<Line<'static>>, Option<usize>) {
        let width = width(cx);
        let title = match &self.repositories[..] {
            [] => "Save the fallback action's token".to_owned(),
            _ => format!("Save the fallback action's token for {}", self.names()),
        };
        let mut page = wrapped(&title, width);
        for line in &mut page {
            *line = std::mem::take(line).style(theme::STRONG);
        }
        page.push(Line::default());
        if let Some(field) = self.field(width) {
            page.extend([field, Line::default()]);
        }
        if let Some(why) = self.why_not {
            let symbol = Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN);
            page.extend(marked(symbol, why, width));
            page.push(Line::default());
        }
        let mut address = None;
        match &self.stage {
            Stage::Refused => {
                let text = "One token is for the repositories of one owner, or for the runners of one \
                            organisation. The selected runners are for more than that. Select fewer, and \
                            do it once for each.";
                page.extend(wrapped(text, width));
            }
            Stage::Naming => {
                let organisation = self.organisation.as_deref().unwrap_or_default();
                let text = format!(
                    "The runners belong to the organisation {organisation}. Which of its repositories use \
                     the fallback action? Put a comma between two."
                );
                page.extend(wrapped(&text, width));
            }
            Stage::Looking => {
                page.extend(waiting(cx.now, "Looking at GitHub whether you can…"));
            }
            Stage::Failed(Trouble { what, why, next }) => {
                let symbol = Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN);
                let text = format!("Could not {what}, because {why}.");
                page.extend(marked(symbol, &text, width));
                page.push(Line::default());
                page.extend(wrapped(next, width));
            }
            Stage::Ready(token, opening) => {
                address = self.how_to(token, *opening, cx, &mut page);
            }
            Stage::Saving(_) => {
                page.extend(waiting(cx.now, "Trying the token, and then saving it…"));
            }
            Stage::Saved => {
                let symbol = Span::styled(theme::GOOD_SYMBOL, theme::GOOD);
                let text = "The secret RUNNER_CHECK_TOKEN is saved. In a workflow, give it to the fallback \
                            action as:";
                page.extend(marked(symbol, text, width));
                page.push(Line::default());
                let usage = "  github-token: ${{ secrets.RUNNER_CHECK_TOKEN }}";
                page.push(Line::styled(usage, theme::STRONG));
            }
        }
        (page, address)
    }

    /// What the person has to do. Returns the line in which the address begins.
    fn how_to(
        &self,
        token: &TokenPage,
        opening: Opening,
        cx: Context,
        page: &mut Vec<Line<'static>>,
    ) -> Option<usize> {
        let width = width(cx);
        if !token.replaced.is_empty() {
            let symbol = Span::styled(theme::NEEDS_SOMEONE_SYMBOL, theme::NEEDS_SOMEONE);
            let whose = token.replaced.join(", ");
            let text = format!("There is one already for {whose}. Saving replaces it.");
            page.extend(marked(symbol, &text, width));
            page.push(Line::default());
        }
        let is_shown = !token.can_open || opening == Opening::Impossible;
        let open = match opening {
            _ if is_shown => "Open the page below in your browser. It is filled in already.",
            Opening::Opened(_) => "GitHub's page is open in your browser, and filled in already.",
            _ => "Press `Enter` to open GitHub's page for a new token. It is filled in already.",
        };
        let choose = format!(
            "Under “Repository access”, press “Only select repositories” and choose {}.",
            self.names()
        );
        let generate = format!(
            "Its one permission is {}. Press “Generate token”, then copy the token.",
            token.permission
        );
        let choose = self.organisation.is_none().then_some(choose);
        let paste = "Paste it here, and press `Enter`.".to_owned();
        let steps = [Some(open.to_owned()), choose, Some(generate), Some(paste)];
        for (number, step) in (1..).zip(steps.iter().flatten()) {
            let number = Span::raw(format!("{number}."));
            page.extend(crate::prose::beside(
                number,
                3,
                wrapped(step, width.saturating_sub(3)),
            ));
        }
        page.push(Line::default());
        let begins = is_shown.then_some(page.len());
        if is_shown {
            let lines = token.address.len().div_ceil(cx.body.width.max(1).into());
            page.extend(vec![Line::default(); lines + 1]);
        }
        if let Some(pretend) = &token.pretend {
            let text = format!("This is a simulation, so you can paste `{pretend}` instead.");
            page.extend(wrapped(&text, width));
            page.push(Line::default());
        }
        let org = self.organisation.as_ref().map_or("", |_| " --org");
        let command = self.repositories.join(" ");
        page.extend(wrapped(
            &format!("`fartlek fallback token {command}{org}`"),
            width,
        ));
        begins
    }
}

fn same_owner(one: &str, other: &str) -> bool {
    let owner = |name: &str| name.split('/').next().unwrap_or_default().to_lowercase();
    owner(one) == owner(other)
}

/// The repositories in what was typed, with commas or spaces between them, and with the organisation or
/// without. `None` if there are none, or if one cannot be.
fn repositories_in(text: &str, organisation: &str) -> Option<Vec<String>> {
    let names = text.split([',', ' ']).filter(|name| !name.is_empty());
    let names = names.map(|name| {
        let name = match name.contains('/') {
            true => name.to_owned(),
            false => format!("{organisation}/{name}"),
        };
        let repository = Repository::parse(&name).ok()?;
        same_owner(&name, organisation).then(|| repository.to_string())
    });
    let names: Vec<_> = names.collect::<Option<_>>()?;
    (!names.is_empty()).then_some(names)
}

impl View for Fallback {
    fn title(&self) -> &'static str {
        "The fallback action's token"
    }

    fn keys(&self) -> Vec<Shown> {
        self.bindings().into_iter().map(Shown::from).collect()
    }

    fn takes_text(&self) -> bool {
        matches!(self.stage, Stage::Naming | Stage::Ready(..))
    }

    /// What is typed stays, so `Esc` has the failure of the last token to dismiss first.
    fn dismisses(&self) -> bool {
        true
    }

    fn press(&mut self, key: Key, cx: Context) -> Next {
        let bindings = self.bindings();
        let binding = bindings.iter().find(|binding| binding.on.contains(&key));
        match binding.map(|binding| binding.action) {
            Some(Action::Leave) => return Next::Back,
            // Without a daemon nothing of it is shown.
            _ if !cx.machine.knows() && self.takes_text() => {}
            Some(Action::Enter) => return self.enter(),
            Some(Action::Down) => self.scroll(1, cx),
            Some(Action::Up) => self.scroll(-1, cx),
            None if !self.takes_text() => return Next::NotMine,
            None if self.typed.press(key) => self.why_not = None,
            None => {}
        }
        Next::Stay
    }

    fn paste(&mut self, text: &str, cx: Context) {
        if self.takes_text() && cx.machine.knows() {
            self.typed.paste(text);
            self.why_not = None;
        }
    }

    fn scroll(&mut self, by: isize, cx: Context) {
        self.page.scroll(by, self.lines(cx).0.len(), cx);
    }

    fn refresh(&mut self, cx: Context) {
        if let Stage::Saving(page) = &self.stage {
            match cx.orders.ended(Act::SaveFallbackToken, &self.names()) {
                Some(true) => self.stage = Stage::Saved,
                Some(false) => self.stage = Stage::Ready(page.clone(), Opening::Closed),
                None => {}
            }
        }
        self.scroll(0, cx);
    }

    fn wishes(&self) -> Wishes {
        let wish = match &self.stage {
            Stage::Looking => Some(Wish::TokenPage {
                repositories: self.repositories.clone(),
                org: self.organisation.is_some(),
            }),
            Stage::Ready(page, Opening::Asked(turn)) => Some(Wish::Open {
                address: page.address.clone(),
                turn: *turn,
            }),
            _ => None,
        };
        [None, None, wish]
    }

    fn hear(&mut self, _wish: &Wish, answer: Answer, _cx: Context) {
        match (answer, &mut self.stage) {
            (Answer::TokenPage(page), Stage::Looking) => {
                self.repositories.clone_from(&page.repositories);
                self.stage = Stage::Ready(page, Opening::Closed);
            }
            (Answer::Trouble(trouble), Stage::Looking) => self.stage = Stage::Failed(trouble),
            (Answer::Opened(worked), Stage::Ready(_, opening)) => {
                *opening = match *opening {
                    Opening::Asked(times) if worked => Opening::Opened(times),
                    _ => Opening::Impossible,
                };
            }
            _ => {}
        }
    }

    fn about(&self) -> About<'_> {
        match &self.stage {
            Stage::Ready(..) | Stage::Saving(_) | Stage::Saved => {
                About::Repositories(&self.repositories)
            }
            _ => About::Nothing,
        }
    }

    fn moves_in(&self, _cx: Context) -> Option<Duration> {
        let waits = matches!(self.stage, Stage::Looking | Stage::Saving(_));
        waits.then_some(theme::SPINNER_TURN)
    }

    fn status(&self, cx: Context) -> Line<'static> {
        self.page.status(self.lines(cx).0.len(), cx)
    }

    fn draw(&self, cx: Context, frame: &mut Buffer) {
        let (lines, address) = self.lines(cx);
        self.page.draw(lines, cx, frame);
        let (Some(begins), Stage::Ready(page, _), true) =
            (address, &self.stage, cx.machine.knows())
        else {
            return;
        };
        // From edge to edge, so that nothing but the address is copied with it.
        let parts = page.address.as_bytes().chunks(cx.body.width.max(1).into());
        for (line, part) in (begins..).zip(parts) {
            if let Some(y) = self.page.row(line, cx) {
                let part = String::from_utf8_lossy(part);
                frame.set_string(cx.body.x, y, part, Style::new());
            }
        }
    }
}
