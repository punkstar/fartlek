//! The top: which machine this is, and the health of what everything depends on (TUI-20).

use std::time::SystemTime;

use fartlek_api::storage::v1::{MarkerState, Storage};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::machine::{Link, Machine, SignIn};
use crate::prose::prose;
use crate::table::shorten;
use crate::theme;

/// One thing whose health is shown.
struct Part {
    name: &'static str,
    health: Health,
    /// The same as its symbol says, in a word or two (TUI-10).
    word: String,
}

enum Health {
    Good,
    Working,
    /// What to do, in a few words. Empty if the rest of the screen says it.
    NeedsSomeone(String),
    /// Nobody knows, and a person cannot do anything about that.
    Unknown,
}

impl Health {
    fn look(&self, now: SystemTime) -> (&'static str, Style) {
        match self {
            Self::Good => (theme::GOOD_SYMBOL, theme::GOOD),
            Self::Working => (theme::spinner(now), theme::WORKING),
            Self::NeedsSomeone(_) => (theme::NEEDS_SOMEONE_SYMBOL, theme::NEEDS_SOMEONE),
            Self::Unknown => ("?", theme::QUIET),
        }
    }
}

fn parts(machine: &Machine) -> [Part; 3] {
    [daemon(machine), storage(machine), github(machine)]
}

fn daemon(machine: &Machine) -> Part {
    let (health, word) = match (&machine.link, &machine.update) {
        (Link::Connecting, _) => (Health::Working, "connecting"),
        (Link::CatchingUp, _) => (Health::Working, "catching up"),
        (Link::Down(_), _) => (Health::NeedsSomeone(String::new()), "not reached"),
        (Link::Up, None) => (Health::Good, "running"),
        (Link::Up, Some(update)) => (Health::NeedsSomeone(update.clone()), "other version"),
    };
    Part {
        name: "daemon",
        health,
        word: word.to_owned(),
    }
}

fn storage(machine: &Machine) -> Part {
    let (health, word) = match &machine.known.storage {
        None => (Health::Unknown, "unknown"),
        Some(storage) if storage.unavailable_why.is_empty() => (Health::Good, "ready"),
        Some(storage) => (Health::NeedsSomeone(find_storage(storage)), "not there"),
    };
    Part {
        name: "storage",
        health,
        word: word.to_owned(),
    }
}

/// The daemon's own advice is several sentences, and there is one line here.
fn find_storage(storage: &Storage) -> String {
    match storage.marker() {
        MarkerState::Missing => {
            "Connect the volume with the runners' files. The runners then start by themselves."
        }
        _ => "Run `fartlek storage status` to see what is wrong with the storage root.",
    }
    .to_owned()
}

fn github(machine: &Machine) -> Part {
    let (health, word) = match &machine.sign_in {
        Some(SignIn::As(login)) => (Health::Good, login.as_str()),
        Some(SignIn::Missing(trouble)) => {
            (Health::NeedsSomeone(trouble.next.clone()), "not signed in")
        }
        Some(SignIn::Unclear(_)) => (Health::Unknown, "no answer"),
        // It is asked as soon as there is a daemon.
        None if machine.is_there() => (Health::Working, "asking"),
        None => (Health::Unknown, "unknown"),
    };
    Part {
        name: "github",
        health,
        word: word.to_owned(),
    }
}

/// What needs a person, each with what to do.
fn advice(machine: &Machine) -> Vec<(&'static str, String)> {
    let parts = parts(machine).into_iter();
    let advice = parts.filter_map(|part| match part.health {
        Health::NeedsSomeone(advice) if !advice.is_empty() => Some((part.name, advice)),
        _ => None,
    });
    advice.collect()
}

/// One line, and one for each thing that needs a person.
pub fn height(machine: &Machine) -> u16 {
    1 + advice(machine).len() as u16
}

/// Whether something in it moves (TUI-12).
pub fn is_working(machine: &Machine) -> bool {
    let mut parts = parts(machine).into_iter();
    parts.any(|part| matches!(part.health, Health::Working))
}

pub fn draw(host: &str, machine: &Machine, now: SystemTime, area: Rect, frame: &mut Buffer) {
    let simulated = machine.info.as_ref().is_some_and(|info| info.simulated);
    let host = if simulated { "a pretend machine" } else { host };
    let parts = parts(machine);
    let width = usize::from(area.width);
    // Fewer words, until there is room for the machine's name as well.
    let begin = " fartlek · ";
    let least = begin.width() + host.width() + 2;
    let mut right = Line::default();
    for words in [Words::All, Words::Unwell, Words::None] {
        right = health(&parts, now, words);
        if least + right.width() <= width {
            break;
        }
    }
    let room = width.saturating_sub(begin.width() + 2 + right.width());
    let left = Line::from(vec![
        Span::raw(" "),
        Span::styled("fartlek", theme::STRONG),
        Span::styled(format!(" · {}", shorten(host, room)), theme::QUIET),
    ]);
    frame.set_line(area.x, area.y, &left, area.width);
    let x = width.saturating_sub(right.width()) as u16;
    frame.set_line(area.x + x, area.y, &right, area.width - x);

    for (y, (name, advice)) in (area.y + 1..area.bottom()).zip(advice(machine)) {
        let begin = format!("{} {name}: ", theme::NEEDS_SOMEONE_SYMBOL);
        frame.set_string(area.x + 1, y, &begin, theme::NEEDS_SOMEONE);
        let x = 1 + begin.width();
        let advice = shorten(&advice, width.saturating_sub(x + 1));
        frame.set_line(area.x + x as u16, y, &prose(&advice), area.width);
    }
}

/// Which parts have a word beside their symbol. What to do about one that needs a person is said below
/// in any case.
#[derive(Clone, Copy)]
enum Words {
    All,
    Unwell,
    None,
}

fn health(parts: &[Part], now: SystemTime, words: Words) -> Line<'static> {
    let mut line = Line::default();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            line.push_span(Span::styled(" · ", theme::QUIET));
        }
        let (symbol, style) = part.health.look(now);
        line.push_span(Span::raw(format!("{} ", part.name)));
        line.push_span(Span::styled(symbol, style));
        let has_word = match words {
            Words::All => true,
            Words::Unwell => !matches!(part.health, Health::Good),
            Words::None => false,
        };
        if has_word {
            line.push_span(Span::raw(format!(" {}", part.word)));
        }
    }
    line.push_span(Span::raw(" "));
    line
}
