//! The jobs that a runner ran, and how long they took (TUI-31).

use std::time::{Duration, SystemTime};

use fartlek_api::runners::v1::{Job, JobResult, RunnerStatus};
use fartlek_core::short_duration;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Widget, Wrap};

use crate::Trouble;
use crate::prose::{count, prose};
use crate::runner::NOTHING;
use crate::scroll::{Move, Scroll};
use crate::table::shorten;
use crate::theme;
use crate::wishes::{Answer, Wish};

pub struct Jobs {
    runner: String,
    /// The one that started last is first. `None` until the daemon has said.
    all: Option<Vec<Entry>>,
    /// How the runner was when the daemon was asked. When that changes, so may its jobs. `None` if it was
    /// not asked.
    asked: Option<Option<RunnerStatus>>,
    wish: Option<Wish>,
    turn: u64,
    trouble: Option<Trouble>,
    scroll: Scroll,
}

struct Entry {
    name: String,
    started: Option<SystemTime>,
    /// `None` while it runs.
    ended: Option<SystemTime>,
    result: JobResult,
}

impl Entry {
    fn new(job: Job) -> Self {
        let time = |time: Option<_>| time.and_then(|time| SystemTime::try_from(time).ok());
        Self {
            result: job.result(),
            started: time(job.started_at),
            ended: time(job.ended_at),
            name: job.name,
        }
    }

    fn is_running(&self) -> bool {
        self.ended.is_none()
    }

    /// How it ended, in the words of `fartlek jobs`, with a symbol and a colour that say the same.
    fn look(&self) -> (&'static str, &'static str, Style) {
        if self.is_running() {
            return ("◆", "running", theme::WORKING);
        }
        match self.result {
            JobResult::Succeeded => ("✓", "succeeded", theme::GOOD),
            JobResult::SucceededWithIssues => ("✓", "succeeded-with-issues", theme::QUIET),
            JobResult::Failed => ("✗", "failed", theme::BROKEN),
            JobResult::Canceled => ("○", "canceled", theme::QUIET),
            JobResult::Skipped => ("○", "skipped", theme::QUIET),
            JobResult::Abandoned => ("○", "abandoned", theme::QUIET),
            JobResult::Unknown | JobResult::Unspecified => ("?", "unknown", theme::QUIET),
        }
    }

    /// How long it took, or how long it has been running.
    fn took(&self, now: SystemTime) -> Option<Duration> {
        let end = self.ended.unwrap_or(now);
        // A clock that was put back is no reason to say nothing.
        Some(end.duration_since(self.started?).unwrap_or_default())
    }

    /// How long it took, if that says something about the job. Nobody knows when a job ended of which the
    /// runner did not say so.
    fn length(&self) -> Option<Duration> {
        match self.result {
            JobResult::Unknown | JobResult::Unspecified => None,
            _ => self.ended?.duration_since(self.started?).ok(),
        }
    }
}

/// Where everything goes on the page.
struct Layout {
    /// Empty where there is no room for it.
    chart: Rect,
    headings: Rect,
    list: Rect,
}

/// The chart has a sentence above it, and a free line below.
const AROUND_BARS: u16 = 2;

impl Layout {
    fn new(page: Rect, has_chart: bool) -> Self {
        let bars = match page.height {
            _ if !has_chart => 0,
            // The list matters more.
            0..12 => 0,
            12..24 => 3,
            _ => 6,
        };
        let chart = if bars == 0 { 0 } else { bars + AROUND_BARS };
        let headings = page.y + chart;
        Self {
            chart: Rect {
                height: chart,
                ..page
            },
            headings: Rect {
                y: headings,
                height: 1,
                ..page
            },
            list: Rect {
                y: headings + 1,
                height: page.height.saturating_sub(chart + 1),
                ..page
            },
        }
    }
}

impl Jobs {
    pub fn of(runner: String) -> Self {
        Self {
            runner,
            all: None,
            asked: None,
            wish: None,
            turn: 0,
            trouble: None,
            scroll: Scroll::default(),
        }
    }

    pub fn wish(&self) -> Option<Wish> {
        self.wish.clone()
    }

    pub fn is_loading(&self) -> bool {
        self.all.is_none() && self.trouble.is_none()
    }

    /// Asks again if the runner is not doing any more what it did. One that was removed has no status, and
    /// still has jobs. Without a daemon that `knows`, nothing is known of either.
    pub fn refresh(&mut self, status: Option<&RunnerStatus>, is_shown: bool, knows: bool) {
        if !knows {
            // It may be another daemon that comes back.
            (self.all, self.asked, self.wish, self.trouble) = (None, None, None, None);
            return;
        }
        let is_known = self.asked.as_ref().is_some_and(|at| at.as_ref() == status);
        if !is_shown || self.wish.is_some() || is_known {
            return;
        }
        self.asked = Some(status.cloned());
        self.turn += 1;
        self.wish = Some(Wish::Jobs {
            runner: self.runner.clone(),
            since: self.unsettled(),
            turn: self.turn,
        });
    }

    /// The start of the first job that may have changed since. What started before is as it was. `None` if
    /// all have to be asked for.
    fn unsettled(&self) -> Option<SystemTime> {
        let all = self.all.as_ref()?;
        let running = all.iter().rfind(|job| job.is_running());
        running.or(all.first())?.started
    }

    pub fn hear(&mut self, answer: Answer) {
        let new = match answer {
            Answer::Trouble(trouble) => return self.trouble = Some(trouble),
            Answer::Jobs(new) => new,
        };
        let Some(Wish::Jobs { since, .. }) = self.wish.take() else {
            return;
        };
        self.trouble = None;
        let mut jobs: Vec<_> = new.into_iter().map(Entry::new).collect();
        let mut before = self.all.take().unwrap_or_default();
        let count = before.len();
        before.retain(|job| since.is_some_and(|since| job.started.is_some_and(|at| at < since)));
        jobs.append(&mut before);
        // Whoever looks at old ones goes on looking at the same.
        if self.scroll.above() > 0 {
            let added = jobs.len().saturating_sub(count);
            self.scroll.go_by(added.cast_signed(), jobs.len(), 0);
        }
        self.all = Some(jobs);
    }

    fn all(&self) -> &[Entry] {
        self.all.as_deref().unwrap_or_default()
    }

    /// How long the last jobs took, the newest first.
    fn lengths(&self) -> impl Iterator<Item = Duration> {
        self.all().iter().filter_map(Entry::length)
    }

    fn layout(&self, page: Rect) -> Layout {
        // One job is nothing to compare.
        Layout::new(page, self.lengths().nth(1).is_some())
    }

    pub fn go(&mut self, to: Move, page: Rect) {
        let room = self.layout(page).list.height;
        let all = self.all().len();
        self.scroll.go(to, all, room.into());
    }

    pub fn scroll(&mut self, by: isize, page: Rect) {
        let room = self.layout(page).list.height;
        let all = self.all().len();
        self.scroll.go_by(by, all, room.into());
    }

    pub fn status(&self) -> Line<'static> {
        let all = self.all();
        if all.is_empty() {
            return Line::default();
        }
        let failed = all.iter().filter(|job| job.result == JobResult::Failed);
        let mut status = count(all.len(), "job");
        match failed.count() {
            0 => {}
            failed => status += &format!(" · {failed} failed"),
        }
        Line::raw(status)
    }

    pub fn draw(&self, now: SystemTime, page: Rect, frame: &mut Buffer) {
        let say = |lines: Vec<Line>, frame: &mut Buffer| {
            let page_of = Paragraph::new(lines).wrap(Wrap { trim: false });
            page_of.render(page, frame);
        };
        if let Some(Trouble { what, why, next }) = &self.trouble {
            let first = Line::from(vec![
                Span::styled("✗", theme::BROKEN),
                Span::raw(format!(" Could not {what}, because {why}.")),
            ]);
            return say(vec![first, Line::default(), prose(next)], frame);
        }
        let Some(all) = &self.all else {
            let first = Line::from(vec![
                Span::styled(theme::spinner(now), theme::WORKING),
                Span::raw(" Looking up the jobs…"),
            ]);
            return say(vec![first], frame);
        };
        if all.is_empty() {
            let text = format!("{} has run no job in the last 90 days.", self.runner);
            return say(vec![Line::raw(text)], frame);
        }
        let layout = self.layout(page);
        if !layout.chart.is_empty() {
            self.draw_chart(layout.chart, frame);
        }
        self.draw_list(now, &layout, frame);
    }

    /// A bar for each of the last jobs, the newest at the right.
    fn draw_chart(&self, area: Rect, frame: &mut Buffer) {
        let mut lengths: Vec<_> = self.lengths().take(area.width.into()).collect();
        lengths.reverse();
        let longest = lengths.iter().max().copied().unwrap_or_default();
        let text = format!(
            "How long the last {} took, oldest first. The longest took {}.",
            count(lengths.len(), "job"),
            short_duration(longest)
        );
        frame.set_stringn(area.x, area.y, text, area.width.into(), theme::QUIET);
        // As wide as there is room for, with a gap between two.
        let (bar, step) = match usize::from(area.width) / lengths.len() {
            0..2 => (1, 1),
            2 => (1, 2),
            _ => (2, 3),
        };
        let height = area.height - AROUND_BARS;
        for (x, length) in (area.x..).step_by(step).zip(&lengths) {
            let mut left = eighths(*length, longest, height);
            for y in (area.y + 1..=area.y + height).rev() {
                let symbol = [" ", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"][left.min(8)];
                frame.set_string(x, y, symbol.repeat(bar), Style::new());
                left = left.saturating_sub(8);
            }
        }
    }

    fn draw_list(&self, now: SystemTime, layout: &Layout, frame: &mut Buffer) {
        let all = self.all();
        let time = |time: Option<Duration>| time.map(short_duration);
        let nothing = || NOTHING.to_owned();
        // From all of them, so that nothing moves when the list scrolls.
        let results = all.iter().map(|job| job.look().1.len());
        let result = results.max().unwrap_or_default().max("succeeded".len());
        // The longest that there are.
        let (started, took) = ("4m 59s ago".len(), "4m 59s".len());
        const GAP: usize = 2;
        let width = usize::from(layout.list.width);
        let name = width.saturating_sub(2 + result + started + took + 3 * GAP);
        let mut line = |y, cells: [(String, Style); 4]| {
            let mut x = layout.list.x + 2;
            for ((text, style), width) in cells.into_iter().zip([result, name, started, took]) {
                frame.set_string(x, y, shorten(&text, width), style);
                x += (width + GAP) as u16;
            }
        };
        let headings = ["RESULT", "JOB", "STARTED", "TOOK"];
        line(
            layout.headings.y,
            headings.map(|heading| (heading.to_owned(), theme::STRONG)),
        );
        let rows = layout.list.top()..layout.list.bottom();
        let shown = || rows.clone().zip(all.iter().skip(self.scroll.above()));
        for (y, job) in shown() {
            let (_, result, style) = job.look();
            let ago = job
                .started
                .map(|at| now.duration_since(at).unwrap_or_default());
            let ago = time(ago).map(|ago| format!("{ago} ago"));
            line(
                y,
                [
                    (result.to_owned(), style),
                    (job.name.clone(), Style::new()),
                    (ago.unwrap_or_else(nothing), Style::new()),
                    (time(job.took(now)).unwrap_or_else(nothing), Style::new()),
                ],
            );
        }
        for (y, job) in shown() {
            let (symbol, _, style) = job.look();
            frame.set_string(layout.list.x, y, symbol, style);
        }
    }
}

/// How high a bar is, of `height` lines with eight parts each. Even the shortest job has something to see.
fn eighths(length: Duration, longest: Duration, height: u16) -> usize {
    let all = f64::from(height) * 8.0;
    let part = match longest.is_zero() {
        true => 0.0,
        false => length.as_secs_f64() / longest.as_secs_f64(),
    };
    ((part * all).round() as usize).max(1)
}
