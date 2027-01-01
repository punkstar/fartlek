//! What a screen is.
//!
//! To add one, implement [`View`] in a module of its own, and have another view return
//! [`Next::Open`] with it for some key.

use std::time::{Duration, SystemTime};

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::text::Line;

use crate::checkup::Checkup;
use crate::keys::{Key, Shown};
use crate::machine::Machine;
use crate::orders::{About, Order, Orders};
use crate::palette::Choice;
use crate::wishes::{Answer, Wish, Wishes};

/// What a view can know beside its own state.
#[derive(Clone, Copy)]
pub struct Context<'a> {
    pub machine: &'a Machine,
    pub orders: &'a Orders,
    pub checkup: &'a Checkup,
    /// The only clock there is.
    pub now: SystemTime,
    /// The part of the window that is the view's own.
    pub body: Rect,
}

/// What comes after a key.
pub enum Next {
    /// The view has dealt with it.
    Stay,
    /// The view has no use for the key. If it works everywhere, it does what it does there.
    NotMine,
    /// Shows another view on top of this one, until that goes back.
    Open(Box<dyn View>),
    /// Leaves this view. The first one stays.
    Back,
    /// Leaves this view, and then does this.
    Choose(Choice),
    /// Has something done to runners. A view that was opened to ask about it is left.
    Do(Order),
}

/// One screen. The header and the line at the bottom are drawn around it.
pub trait View {
    /// What it is called in the help.
    fn title(&self) -> &'static str;

    /// Its keys, as [`keys::shown`](crate::keys::shown) makes them from its bindings.
    fn keys(&self) -> Vec<Shown>;

    /// Whether letters are text now, and not keys. Then only Ctrl-C works everywhere.
    fn takes_text(&self) -> bool {
        false
    }

    /// Whether `Esc` dismisses a failure that is shown below it, before the view gets the key.
    fn dismisses(&self) -> bool {
        !self.takes_text()
    }

    fn press(&mut self, key: Key, cx: Context) -> Next;

    /// Text was pasted.
    fn paste(&mut self, _text: &str, _cx: Context) {}

    /// The left mouse button was pressed on something in the body.
    fn click(&mut self, _at: Position, _cx: Context) {}

    /// The mouse wheel was turned: down by so many lines, or up if it is less than zero.
    fn scroll(&mut self, _by: isize, _cx: Context) {}

    /// What the daemon says, the time or the window's size has changed.
    fn refresh(&mut self, _cx: Context) {}

    /// What the daemon is to be asked for this view, beside what it says by itself. It is asked once for
    /// each wish that is not equal to the one before.
    fn wishes(&self) -> Wishes {
        Wishes::default()
    }

    /// The daemon answered a wish that the view has.
    fn hear(&mut self, _wish: &Wish, _answer: Answer, _cx: Context) {}

    /// Which runners it shows. Below it stands what became of the orders for them.
    fn about(&self) -> About<'_> {
        About::Nothing
    }

    /// The runners that its keys do something to.
    fn acts_on(&self, _cx: Context) -> Vec<String> {
        vec![]
    }

    /// Whether it asks about an order. It is left with the answer.
    fn is_question(&self) -> bool {
        false
    }

    /// Whether it shows what is wrong with the machine. That is looked for anew when it opens.
    fn is_checkup(&self) -> bool {
        false
    }

    /// Whether it is done, and is to be left by itself. The dashboard then goes to this runner.
    fn is_over(&self) -> Option<&str> {
        None
    }

    /// Makes this runner the current one, if it has one.
    fn choose(&mut self, _runner: &str) {}

    /// What stands at the bottom, left of the keys.
    fn status(&self, _cx: Context) -> Line<'static> {
        Line::default()
    }

    /// After how long it looks different without anything having happened, if it does.
    fn moves_in(&self, _cx: Context) -> Option<Duration> {
        None
    }

    fn draw(&self, cx: Context, frame: &mut Buffer);
}

/// Leaves room around text that fills the body.
pub fn page_in(body: Rect) -> Rect {
    Rect {
        x: body.x + 2,
        y: body.y + 1,
        width: body.width.saturating_sub(4),
        height: body.height.saturating_sub(1),
    }
}
