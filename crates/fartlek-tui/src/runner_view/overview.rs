//! Everything that `fartlek status <name>` shows (TUI-30).

use std::collections::BTreeMap;
use std::time::SystemTime;

use fartlek_api::accounts::v1::{Account, AccountKind, UserState};
use fartlek_api::runners::v1::target::Kind;
use fartlek_api::runners::v1::{Run, Runner, RunnerState};
use fartlek_core::account::{Rights, warn_of_rights};
use fartlek_core::{Organisation, Repository, Target, short_duration};
use ratatui::text::{Line, Span};

use crate::prose::wrapped;
use crate::runner::{NOTHING, Row};
use crate::theme;

/// How wide the column with what a value is.
const LABEL: usize = 12;

/// The page about a runner, in lines of at most this many columns.
pub fn lines(
    runner: &Runner,
    accounts: &BTreeMap<String, Account>,
    now: SystemTime,
    width: usize,
) -> Vec<Line<'static>> {
    let row = Row::new(runner);
    let account = accounts.get(&row.account);
    let mut page = vec![];
    // What a person came for is at the top.
    if row.needs_someone() {
        page.extend(what_next(runner, &row, now, width));
        page.push(Line::default());
    }
    for (label, value) in values(runner, &row, account, now) {
        page.extend(labelled(label, value, width));
    }
    if !row.needs_someone() {
        let next = what_next(runner, &row, now, width);
        if !next.is_empty() {
            page.push(Line::default());
            page.extend(next);
        }
    }
    if let Some(warning) = account.and_then(|account| warning(account, &row.name)) {
        page.push(Line::default());
        page.extend(marked(
            Span::styled(theme::NEEDS_SOMEONE_SYMBOL, theme::NEEDS_SOMEONE),
            &warning,
            width,
        ));
    }
    page
}

/// There is no runner with this name any more.
pub fn gone(name: &str, width: usize) -> Vec<Line<'static>> {
    let mut page = wrapped(&format!("There is no runner {name} any more."), width);
    page.push(Line::default());
    page.extend(wrapped(
        &format!(
            "It was removed. The history of its jobs stays for 90 days. `fartlek jobs {name}` shows it, and so \
             does the next tab. Esc goes back to the dashboard."
        ),
        width,
    ));
    page
}

/// Why it is as it is, if there is something to say about that, and what a person can do. They are the
/// words of `fartlek status`.
fn what_next(runner: &Runner, row: &Row, now: SystemTime, width: usize) -> Vec<Line<'static>> {
    let status = runner.status.clone().unwrap_or_default();
    let mut lines = vec![];
    if !status.why.is_empty() {
        let what = match row.state {
            RunnerState::Failed => format!("{} has failed", row.name),
            _ => format!("{} is {}", row.name, row.word()),
        };
        let (symbol, style) = row.look(now);
        let why = format!("{what}, because {}.", status.why);
        lines.extend(marked(Span::styled(symbol, style), &why, width));
    }
    if let Some(way_out) = status.way_out {
        // Below the sentence before, if there is one.
        match lines.is_empty() {
            true => lines.extend(wrapped(&way_out.advice, width)),
            false => lines.extend(marked(Span::raw(" "), &way_out.advice, width)),
        }
    }
    lines
}

/// What there is to know, each with what it is.
fn values(
    runner: &Runner,
    row: &Row,
    account: Option<&Account>,
    now: SystemTime,
) -> Vec<(&'static str, Vec<Span<'static>>)> {
    let identity = runner.identity.clone().unwrap_or_default();
    let settings = runner.settings.clone().unwrap_or_default();
    let time = row.in_state_for(now).map(short_duration);
    let time = time.unwrap_or_else(|| NOTHING.to_owned());
    let (symbol, style) = row.look(now);
    let state = vec![
        Span::styled(format!("{symbol} {}", row.word()), style),
        Span::raw(format!(" for {time}")),
    ];

    let target = identity.target.and_then(|target| target.kind);
    let (known, group) = match &target {
        Some(Kind::Repository(text)) => {
            (Repository::parse(text).ok().map(Target::Repository), None)
        }
        Some(Kind::Organisation(text)) => {
            let group = match identity.group.as_str() {
                "" => "the default one".to_owned(),
                group => group.to_owned(),
            };
            let target = Organisation::parse(text).ok().map(Target::Organisation);
            (target, Some(group))
        }
        None => (None, None),
    };

    let kind = account.and_then(|account| match account.kind() {
        AccountKind::Existing => Some("existing"),
        AccountKind::Managed => Some("managed"),
        AccountKind::Unspecified => None,
    });
    let kind = kind.map(|kind| format!(" ({kind})")).unwrap_or_default();
    // Only the names, because a value may be something that is not for everyone to see.
    let mut env: Vec<_> = settings.env.keys().cloned().collect();
    env.sort_unstable();
    let run = match settings.run() {
        Run::Running => "running",
        Run::Stopped => "stopped",
        Run::Unspecified => "unknown",
    };
    let registered = match runner.registrations {
        0 => "never".to_owned(),
        1 => "once".to_owned(),
        times => format!("{times} times"),
    };
    let job = if row.has_a_job() { &row.job } else { "" };

    let plain = [
        ("Job", job.to_owned()),
        ("Target", row.target.clone()),
        // `fartlek status` has the target link there. A terminal knows a link when it sees one.
        (
            "On GitHub",
            known.map(|target| target.page()).unwrap_or_default(),
        ),
        ("Group", group.unwrap_or_default()),
        ("Account", format!("{}{kind}", row.account)),
        ("Pool", row.pool.clone()),
        ("Labels", settings.labels.join(", ")),
        ("Environment", env.join(", ")),
        ("Should be", run.to_owned()),
        ("Registered", registered),
        ("Mark", runner.mark.clone()),
    ];
    let plain = plain.into_iter().filter(|(_, value)| !value.is_empty());
    let plain = plain.map(|(label, value)| (label, vec![Span::raw(value)]));
    [("State", state)].into_iter().chain(plain).collect()
}

fn labelled(label: &str, value: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    let label = Span::styled(format!("{label:<LABEL$}"), theme::QUIET);
    let line = Line::from(value);
    let room = width.saturating_sub(LABEL);
    let values = match line.width() <= room {
        true => vec![line],
        false => wrapped(&line.to_string(), room),
    };
    beside(label, LABEL, values)
}

/// Sentences beside a symbol.
fn marked(symbol: Span<'static>, text: &str, width: usize) -> Vec<Line<'static>> {
    beside(symbol, 2, wrapped(text, width.saturating_sub(2)))
}

/// Puts something before the first of these lines, and as much space before the others.
fn beside(first: Span<'static>, columns: usize, lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
    let space = columns.saturating_sub(first.width());
    let mut before = vec![first, Span::raw(" ".repeat(space))];
    let mut beside = vec![];
    for line in lines {
        let mut spans = std::mem::replace(&mut before, vec![Span::raw(" ".repeat(columns))]);
        spans.extend(line.spans);
        beside.push(Line::from(spans));
    }
    beside
}

/// The runner's jobs run as someone with too many rights (ACC-11).
fn warning(account: &Account, runner: &str) -> Option<String> {
    // Of a user who is gone, nothing is known.
    let is_there = account.user_state() == UserState::Present;
    let rights = Rights {
        root: false,
        administrator: is_there && account.administrator,
        in_control_group: is_there && account.controls_daemon,
    };
    warn_of_rights(&account.user, rights, &[runner])
}
