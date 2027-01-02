//! The whole state, and what changes it.

use std::time::{Duration, SystemTime};

use crossterm::event::{Event, KeyCode, MouseButton, MouseEventKind};
use fartlek_api::daemon::v1::{GetInfoResponse, WatchResponse};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::checkup::{Checkup, Findings};
use crate::dashboard::{self, Dashboard};
use crate::fallback::Fallback;
use crate::footer::{self, Footer};
use crate::header;
use crate::help::Help;
use crate::keys::{EVERYWHERE, Everywhere, Key, action, shown};
use crate::machine::{Machine, SignIn, Trouble};
use crate::orders::{Begun, Errand, Orders};
use crate::palette::{Choice, Palette};
use crate::repairing::Repairing;
use crate::runner_view::RunnerView;
use crate::theme;
use crate::view::{Context, Next, View};
use crate::wishes::{Answer, Wish, Wishes};

/// The smallest window that everything fits in (TUI-7).
const SMALLEST: Size = Size::new(60, 15);

/// How many lines of a view stay, whatever there is to say about orders.
const LEAST_BODY: u16 = 3;

/// How many lines a turn of the mouse wheel is.
const WHEEL: isize = 3;

/// Something that happened.
#[derive(Clone, Debug)]
pub enum Message {
    Key(Key),
    Paste(String),
    Click(Position),
    /// Down by so many lines, or up if it is less than zero.
    Scroll(isize),
    /// The daemon answered. Everything it manages comes next.
    Reached {
        info: Box<GetInfoResponse>,
        /// What to do about it if it is not the same version as this program. A whole sentence.
        update: Option<String>,
    },
    /// GitHub said who the person is, or did not.
    SignIn(SignIn),
    /// The daemon said something about what it manages.
    Heard(Box<WatchResponse>),
    /// The daemon answered what a view wished for.
    Answered {
        wish: Wish,
        answer: Answer,
    },
    /// An [`Errand`] came back, with the number of an operation that began, or with why none did.
    CameBack {
        errand: u64,
        answer: Result<Begun, Trouble>,
    },
    /// Somebody looked for what is wrong with the machine. The number is the one that was wanted.
    Found {
        turn: u64,
        found: Result<Findings, Trouble>,
    },
    /// The daemon had more to say than was listened to. It starts over (DMN-51).
    FellBehind,
    /// The daemon was there, and is not any more.
    Lost,
    /// The daemon cannot be reached.
    Unreachable(Trouble),
}

impl Message {
    /// What a person did at the terminal. `None` if it means nothing here.
    pub fn from_terminal(event: Event) -> Option<Self> {
        match event {
            Event::Key(key) => Key::pressed(key).map(Self::Key),
            Event::Paste(text) => Some(Self::Paste(text)),
            Event::Mouse(mouse) => match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    Some(Self::Click(Position::new(mouse.column, mouse.row)))
                }
                MouseEventKind::ScrollDown => Some(Self::Scroll(WHEEL)),
                MouseEventKind::ScrollUp => Some(Self::Scroll(-WHEEL)),
                _ => None,
            },
            // The size is looked at before every frame anyway.
            Event::Resize(..) | Event::FocusGained | Event::FocusLost => None,
        }
    }
}

pub struct App {
    /// The version of this program.
    version: &'static str,
    /// The name of this machine.
    host: String,
    color: bool,
    size: Size,
    now: SystemTime,
    machine: Machine,
    orders: Orders,
    checkup: Checkup,
    /// The one that is shown is last. There is always one.
    views: Vec<Box<dyn View>>,
    leaving: bool,
}

/// Where everything goes in a window.
struct Layout {
    header: Rect,
    body: Rect,
    /// What became of orders. Empty if there is nothing to say.
    orders: Rect,
    footer: Rect,
}

impl App {
    /// Without `color`, the frames have none (TUI-7).
    pub fn new(
        version: &'static str,
        host: String,
        color: bool,
        size: Size,
        now: SystemTime,
    ) -> Self {
        Self {
            version,
            host,
            color,
            size,
            now,
            machine: Machine::new(),
            orders: Orders::default(),
            checkup: Checkup::default(),
            views: vec![Box::new(Dashboard::default())],
            leaving: false,
        }
    }

    /// Whether the person asked to leave.
    pub fn is_leaving(&self) -> bool {
        self.leaving
    }

    /// Tells it the time and the window's size, which it never looks up.
    pub fn look(&mut self, now: SystemTime, size: Size) {
        (self.now, self.size) = (now, size);
        self.refresh();
    }

    /// After how long the frame looks different although nothing has happened, if it does.
    pub fn moves_in(&self) -> Option<Duration> {
        if self.is_too_small() {
            return None;
        }
        // Only work in progress moves (TUI-12).
        let spinner = header::is_working(&self.machine).then_some(theme::SPINNER_TURN);
        let view = self.view().moves_in(self.context());
        let orders = &self.orders;
        let orders = orders.moves_in(self.view().about(), &self.machine, self.now);
        let checkup = self.checkup.moves_in(&self.machine, self.now);
        let moves = spinner.into_iter().chain(view).chain(orders);
        moves.chain(checkup).min()
    }

    pub fn update(&mut self, message: Message) {
        match message {
            Message::Key(key) => self.press(key),
            // What cannot be seen is not to be clicked at.
            _ if self.is_too_small() && message.is_from_a_person() => return,
            Message::Paste(text) => self.with_view(|view, cx| view.paste(&text, cx)),
            Message::Scroll(by) => self.with_view(|view, cx| view.scroll(by, cx)),
            Message::Click(at) => self.click(at),
            Message::Reached { info, update } => self.machine.reached(*info, update),
            Message::SignIn(sign_in) => self.machine.sign_in = Some(sign_in),
            Message::Heard(said) => self.machine.heard(*said),
            Message::Answered { wish, answer } => self.answer(&wish, answer),
            Message::CameBack { errand, answer } => {
                // Also if it failed, because then there may be more to it than was seen.
                if self.orders.changes_findings(errand) {
                    self.checkup.findings_changed();
                }
                self.orders.came_back(errand, answer);
            }
            Message::Found { turn, found } => self.checkup.came_back(turn, found),
            Message::FellBehind => self.machine.fell_behind(),
            Message::Lost => {
                self.machine.lost();
                self.checkup.forget();
                self.orders.daemon_left();
            }
            Message::Unreachable(trouble) => {
                self.machine.unreachable(trouble);
                self.checkup.forget();
                self.orders.daemon_left();
            }
        }
        self.refresh();
    }

    fn press(&mut self, key: Key) {
        if key == Key::ctrl('c') {
            self.leaving = true;
            return;
        }
        if self.is_too_small() {
            self.leaving |= key == Key::char('q');
            return;
        }
        let takes_text = self.view().takes_text();
        // The last thing that came is the first to go.
        let dismisses = self.view().dismisses();
        let about = self.views[self.views.len() - 1].about();
        if key == Key::of(KeyCode::Esc) && dismisses && self.orders.dismiss(about) {
            return;
        }
        match self.with_view(|view, cx| view.press(key, cx)) {
            Next::Stay => {}
            Next::Open(view) => {
                if view.is_checkup() {
                    self.checkup.look_again();
                }
                self.views.push(view);
            }
            Next::Back => self.back(),
            Next::Choose(choice) => {
                self.back();
                self.choose(choice);
            }
            Next::Do(order) => {
                if self.view().is_question() {
                    self.back();
                }
                self.orders.place(order, self.now);
            }
            Next::NotMine if takes_text => {}
            Next::NotMine => match action(EVERYWHERE, key) {
                Some(Everywhere::Help) => {
                    let help = Help::about(self.view(), self.version);
                    self.views.push(Box::new(help));
                }
                // Whoever is asked something answers with its own keys.
                Some(Everywhere::Palette) if self.view().is_question() => {}
                Some(Everywhere::Palette) => self.open_palette(),
                Some(Everywhere::Back) => self.back(),
                Some(Everywhere::Quit) => self.leaving = true,
                None => {}
            },
        }
    }

    fn open_palette(&mut self) {
        let view = self.view();
        let here = [view.keys(), shown(EVERYWHERE)].concat();
        let at_home = match self.views.len() {
            1 => vec![],
            _ => dashboard::general_keys(),
        };
        let runners = view.acts_on(self.context());
        let palette = Palette::new(&here, &at_home, runners);
        self.views.push(Box::new(palette));
    }

    /// What was chosen in the palette, which is closed.
    fn choose(&mut self, choice: Choice) {
        match choice {
            Choice::Press(key) => self.press(key),
            Choice::PressAtHome(key) => {
                self.views.truncate(1);
                self.press(key);
            }
            Choice::Repair(runners) => self.views.push(Box::new(Repairing::new(runners))),
            Choice::FallbackToken(runners) => {
                let view = Fallback::new(&runners, self.context());
                self.views.push(Box::new(view));
            }
            Choice::Runner(name) => {
                self.views.truncate(1);
                self.views.push(Box::new(RunnerView::new(name)));
            }
        }
    }

    fn back(&mut self) {
        if self.views.len() > 1 {
            self.views.pop();
        }
    }

    fn click(&mut self, at: Position) {
        let layout = self.layout();
        if layout.body.contains(at) {
            self.with_view(|view, cx| view.click(at, cx));
        } else if let Some(key) = self.footer().key_at(layout.footer, at) {
            self.press(key);
        }
    }

    /// Also the views below the one that is shown, so that they miss nothing.
    fn refresh(&mut self) {
        self.orders.refresh(&self.machine, self.now);
        self.checkup.refresh(&self.machine, self.now);
        if self.is_too_small() {
            return;
        }
        for index in 0..self.views.len() {
            self.with_view_at(index, |view, cx| view.refresh(cx));
        }
        let over = self.views.iter().enumerate().skip(1);
        let mut over = over.filter_map(|(index, view)| Some((index, view.is_over()?.to_owned())));
        if let Some((index, runner)) = over.next_back() {
            self.views.remove(index);
            self.views[0].choose(&runner);
            self.with_view_at(0, |view, cx| view.refresh(cx));
        }
    }

    /// What is to be asked of the daemon for the orders since the last time. Whoever takes an errand has
    /// to come back with an answer ([`Message::CameBack`]).
    pub fn take_errands(&mut self) -> Vec<Errand> {
        self.orders.take_errands()
    }

    /// Whether an errand is not back yet.
    pub fn is_asking(&self) -> bool {
        self.orders.is_asking()
    }

    /// What the daemon is to be asked now. What is on top of a view changes nothing about its wishes, unless
    /// it has one of the same kind.
    pub fn wishes(&self) -> Wishes {
        let mut all = Wishes::default();
        for view in self.views.iter().rev() {
            for (wish, own) in all.iter_mut().zip(view.wishes()) {
                *wish = wish.take().or(own);
            }
        }
        all
    }

    /// Which checkup of the machine is to be run now, if any. Whoever runs it says what was found with this
    /// number ([`Message::Found`]).
    pub fn wants_checkup(&self) -> Option<u64> {
        self.checkup.wanted()
    }

    /// An answer that nobody waits for any more is dropped.
    fn answer(&mut self, wish: &Wish, answer: Answer) {
        let mut wishes = self.views.iter().map(|view| view.wishes());
        if let Some(index) =
            wishes.rposition(|wishes| wishes.iter().flatten().any(|own| own == wish))
        {
            self.with_view_at(index, |view, cx| view.hear(wish, answer, cx));
        }
    }

    fn view(&self) -> &dyn View {
        &*self.views[self.views.len() - 1]
    }

    fn with_view<T>(&mut self, act: impl FnOnce(&mut dyn View, Context) -> T) -> T {
        self.with_view_at(self.views.len() - 1, act)
    }

    fn with_view_at<T>(
        &mut self,
        index: usize,
        act: impl FnOnce(&mut dyn View, Context) -> T,
    ) -> T {
        let body = self.layout().body;
        let cx = Context {
            machine: &self.machine,
            orders: &self.orders,
            checkup: &self.checkup,
            now: self.now,
            body,
        };
        act(&mut *self.views[index], cx)
    }

    fn context(&self) -> Context<'_> {
        Context {
            machine: &self.machine,
            orders: &self.orders,
            checkup: &self.checkup,
            now: self.now,
            body: self.layout().body,
        }
    }

    fn is_too_small(&self) -> bool {
        self.size.width < SMALLEST.width || self.size.height < SMALLEST.height
    }

    fn footer(&self) -> Footer {
        let view = self.view();
        let status = view.status(self.context());
        Footer::new(status, view.keys(), view.takes_text())
    }

    fn layout(&self) -> Layout {
        let header = header::height(&self.machine);
        let mut layout = Layout::new(Rect::from((Position::ORIGIN, self.size)), header);
        let orders = match self.order_lines(layout.body).len() {
            0 => 0,
            // With a line above.
            lines => lines as u16 + 1,
        };
        layout.body.height -= orders;
        layout.orders = Rect {
            y: layout.body.bottom(),
            height: orders,
            ..layout.body
        };
        layout
    }

    /// What became of the orders that the view is about, for the end of a body like this.
    fn order_lines(&self, body: Rect) -> Vec<Line<'static>> {
        let width = usize::from(body.width.saturating_sub(2));
        let room = body.height.saturating_sub(LEAST_BODY + 1).into();
        let about = self.view().about();
        self.orders
            .lines(about, &self.machine, self.now, width, room)
    }

    pub fn draw(&self, frame: &mut Buffer) {
        if self.is_too_small() {
            too_small(self.size, frame);
        } else {
            let layout = self.layout();
            let about = header::About {
                version: self.version,
                host: &self.host,
            };
            header::draw(about, &self.machine, self.now, layout.header, frame);
            let orders = layout.orders;
            let above_orders = (orders.height > 0).then_some(orders.y);
            let edges = [layout.header.bottom(), layout.footer.y - 1];
            for y in edges.into_iter().chain(above_orders) {
                let line = "─".repeat(self.size.width.into());
                frame.set_string(0, y, line, theme::QUIET);
            }
            self.view().draw(self.context(), frame);
            let body = Rect {
                height: layout.body.height + orders.height,
                ..layout.body
            };
            for (y, line) in (orders.y + 1..).zip(self.order_lines(body)) {
                frame.set_line(orders.x + 1, y, &line, orders.width - 1);
            }
            self.footer().draw(layout.footer, frame);
        }
        if !self.color {
            let plain = Style::new().fg(Color::Reset).bg(Color::Reset);
            frame.set_style(frame.area, plain);
        }
    }
}

impl Message {
    fn is_from_a_person(&self) -> bool {
        matches!(self, Self::Paste(_) | Self::Click(_) | Self::Scroll(_))
    }
}

impl Layout {
    fn new(window: Rect, header: u16) -> Self {
        let footer = footer::height(window.width);
        let header = Rect {
            height: header.min(window.height),
            ..window
        };
        let footer = Rect {
            y: window.bottom().saturating_sub(footer),
            height: footer.min(window.height),
            ..window
        };
        let top = header.bottom() + 1;
        let body = Rect {
            y: top,
            height: (footer.y.saturating_sub(1)).saturating_sub(top),
            ..window
        };
        Self {
            header,
            body,
            orders: Rect::default(),
            footer,
        }
    }
}

fn too_small(size: Size, frame: &mut Buffer) {
    let page = vec![
        Line::styled("This window is too small.", theme::STRONG),
        Line::raw(format!(
            "It is {} by {}, and Fartlek needs {} by {}.",
            size.width, size.height, SMALLEST.width, SMALLEST.height
        )),
        Line::raw("Make it bigger, or press q to leave."),
    ];
    let page = Paragraph::new(page).wrap(Wrap { trim: true });
    page.render(frame.area, frame);
}
