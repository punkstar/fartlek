//! The top: which machine this is, and the health of what everything depends on (TUI-20).

use std::time::SystemTime;

use fartlek_api::storage::v1::{MarkerState, Storage};
use fartlek_core::short_size;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::checkup::is_nearly_full;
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
    /// Whether the word says how much room there is.
    is_room: bool,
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
        is_room: false,
    }
}

fn storage(machine: &Machine) -> Part {
    let mut is_room = false;
    let (health, word) = match &machine.known.storage {
        None => (Health::Unknown, "unknown".to_owned()),
        Some(storage) if !storage.unavailable_why.is_empty() => {
            let find = Health::NeedsSomeone(find_storage(storage));
            (find, "not there".to_owned())
        }
        Some(storage) => {
            // An older daemon does not say how much room there is.
            let free = storage.free_bytes.map(short_size);
            is_room = free.is_some();
            let word = free.map_or("ready".to_owned(), |free| format!("{free} free"));
            let health = if is_nearly_full(storage) {
                // The word may have no room, so the size is here too.
                let make_room = "Delete what is not needed on that volume.";
                Health::NeedsSomeone(format!("Only {word}. {make_room}"))
            } else {
                Health::Good
            };
            (health, word)
        }
    };
    Part {
        name: "storage",
        health,
        word,
        is_room,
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
        is_room: false,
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

/// What does not change while the program runs.
#[derive(Clone, Copy)]
pub struct About<'a> {
    /// The version of this program.
    pub version: &'a str,
    /// The name of this machine.
    pub host: &'a str,
}

pub fn draw(about: About, machine: &Machine, now: SystemTime, area: Rect, frame: &mut Buffer) {
    let simulated = machine.info.as_ref().is_some_and(|info| info.simulated);
    let host = if simulated {
        "a pretend machine"
    } else {
        about.host
    };
    let parts = parts(machine);
    let width = usize::from(area.width);
    let begin = " fartlek";
    // Fewer words, until they fit. That depends on the window alone and not on the machine's name, which
    // gets what is left.
    let mut right = Line::default();
    for words in [Words::All, Words::Room, Words::Unwell, Words::Daemon] {
        right = health(&parts, now, words);
        if begin.width() + words.room_for_name() + right.width() <= width {
            break;
        }
    }
    let mut left = width.saturating_sub(begin.width() + right.width());
    let mut x = area.x + begin.width() as u16;
    frame.set_string(area.x, area.y, begin, theme::STRONG);
    // It takes room from the machine's name alone (TUI-26). That the machine is a pretend one is
    // never cut short for it.
    let version = format!(" {}", about.version);
    let least = if simulated {
        host.width()
    } else {
        LEAST_BESIDE_VERSION
    };
    if left >= version.width() + BESIDE_NAME + least {
        frame.set_string(x, area.y, &version, Style::new());
        x += version.width() as u16;
        left -= version.width();
    }
    if left >= LEAST_FOR_NAME {
        let host = shorten(host, left - BESIDE_NAME);
        frame.set_string(x, area.y, format!(" · {host}"), theme::QUIET);
    }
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

/// How much of the line is around the machine's name: ` · ` before it, and two spaces after.
const BESIDE_NAME: usize = 5;

/// With less than this, a name would be too short to be recognised, and is left out.
const LEAST_FOR_NAME: usize = BESIDE_NAME + 4;

/// How much of the machine's name stays beside the version.
const LEAST_BESIDE_VERSION: usize = 8;

/// Which parts have a word beside their symbol, from the most to the fewest. What to do about one that
/// needs a person is said below in any case. The last of these fits in the narrowest window there is.
#[derive(Clone, Copy)]
enum Words {
    All,
    /// The next ones, and how much room there is, which changes and which no symbol says.
    Room,
    /// The ones that need a person, or that are being worked on.
    Unwell,
    /// The daemon alone, if it is not well. Without it nothing else is known.
    Daemon,
}

impl Words {
    /// That all is well is worth less than which machine this is, and anything else is worth more.
    fn room_for_name(self) -> usize {
        match self {
            Self::All | Self::Room => BESIDE_NAME + 10,
            Self::Unwell | Self::Daemon => 1,
        }
    }

    fn has(self, part: &Part) -> bool {
        match self {
            Self::All => true,
            Self::Room => part.is_room || Self::Unwell.has(part),
            Self::Unwell => matches!(part.health, Health::NeedsSomeone(_) | Health::Working),
            Self::Daemon => part.name == "daemon" && Self::Unwell.has(part),
        }
    }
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
        if words.has(part) {
            line.push_span(Span::raw(format!(" {}", part.word)));
        }
    }
    line.push_span(Span::raw(" "));
    line
}
