//! The whole state, and what changes it.

use std::time::{Duration, SystemTime};

use crossterm::event::{Event, MouseButton, MouseEventKind};
use fartlek_api::daemon::v1::{GetInfoResponse, WatchResponse};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect, Size};
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::dashboard::Dashboard;
use crate::footer::{self, Footer};
use crate::header;
use crate::help::Help;
use crate::keys::{EVERYWHERE, Everywhere, Key, action};
use crate::machine::{Machine, SignIn, Trouble};
use crate::theme;
use crate::view::{Context, Next, View};
use crate::wishes::{Answer, Wish, Wishes};

/// The smallest window that everything fits in (TUI-7).
const SMALLEST: Size = Size::new(60, 15);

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
    /// The name of this machine.
    host: String,
    color: bool,
    size: Size,
    now: SystemTime,
    machine: Machine,
    /// The one that is shown is last. There is always one.
    views: Vec<Box<dyn View>>,
    leaving: bool,
}

/// Where everything goes in a window.
struct Layout {
    header: Rect,
    body: Rect,
    footer: Rect,
}

impl App {
    /// Without `color`, the frames have none (TUI-7).
    pub fn new(host: String, color: bool, size: Size, now: SystemTime) -> Self {
        Self {
            host,
            color,
            size,
            now,
            machine: Machine::new(),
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
        spinner.into_iter().chain(view).min()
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
            Message::FellBehind => self.machine.fell_behind(),
            Message::Lost => self.machine.lost(),
            Message::Unreachable(trouble) => self.machine.unreachable(trouble),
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
        match self.with_view(|view, cx| view.press(key, cx)) {
            Next::Stay => {}
            Next::Open(view) => self.views.push(view),
            Next::Back => self.back(),
            Next::NotMine if takes_text => {}
            Next::NotMine => match action(EVERYWHERE, key) {
                Some(Everywhere::Help) => {
                    let help = Help::about(self.view());
                    self.views.push(Box::new(help));
                }
                Some(Everywhere::Back) => self.back(),
                Some(Everywhere::Quit) => self.leaving = true,
                None => {}
            },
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
        if self.is_too_small() {
            return;
        }
        for index in 0..self.views.len() {
            self.with_view_at(index, |view, cx| view.refresh(cx));
        }
    }

    /// What the daemon is to be asked now. Help on top of a view changes nothing about it.
    pub fn wishes(&self) -> Wishes {
        let mut views = self.views.iter().rev().map(|view| view.wishes());
        let wishes = views.find(|wishes| wishes.iter().any(Option::is_some));
        wishes.unwrap_or_default()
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
            now: self.now,
            body,
        };
        act(&mut *self.views[index], cx)
    }

    fn context(&self) -> Context<'_> {
        Context {
            machine: &self.machine,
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
        Layout::new(Rect::from((Position::ORIGIN, self.size)), header)
    }

    pub fn draw(&self, frame: &mut Buffer) {
        if self.is_too_small() {
            too_small(self.size, frame);
        } else {
            let layout = self.layout();
            header::draw(&self.host, &self.machine, self.now, layout.header, frame);
            for y in [layout.header.bottom(), layout.footer.y - 1] {
                let line = "─".repeat(self.size.width.into());
                frame.set_string(0, y, line, theme::QUIET);
            }
            self.view().draw(self.context(), frame);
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
