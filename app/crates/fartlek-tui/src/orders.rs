//! What a person asked to be done to runners, and what became of it (TUI-52).
//!
//! An [`Order`] is given in a view, and belongs to no view: it goes on when that is closed, and when the
//! daemon is away for a while. Each runner of it is on its own way:
//!
//! 1. An [`Errand`] asks the daemon, once. Whoever runs errands always comes back with an answer.
//! 2. The answer is that it is done, or the number of an operation. How that goes on is in what the daemon says by itself, also
//!    when it was away meanwhile.
//! 3. If there is more to do to the runner, that is the next errand.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use fartlek_api::daemon::v1::{Acceptable, Operation, OperationState, StepState};
use fartlek_core::Secret;
use fartlek_core::runner::AT_ONCE;
use ratatui::text::{Line, Span};

use crate::machine::{Link, Machine, Trouble};
use crate::prose::{count, marked};
use crate::theme;

/// How long it is said that something worked.
const STAYS: Duration = Duration::from_secs(5);

/// One thing that the daemon can do to a runner. With `now`, a job that it runs is cancelled. Without, its
/// end is waited for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Deed {
    Start,
    Stop {
        now: bool,
    },
    Restart {
        now: bool,
    },
    /// From GitHub, and then from this machine.
    Remove {
        now: bool,
    },
    /// Installs and registers it anew.
    Repair,
    /// Adds it, and starts it.
    Add(NewRunner),
    /// Gives it these labels in place of the ones that were chosen before.
    Label(Vec<String>),
    /// Saves the token that the fallback action needs as a secret of these repositories. It is not about a
    /// runner, and its order is called by the repositories.
    SaveFallbackToken {
        repositories: Vec<String>,
        /// Whether their runners belong to the organisation.
        org: bool,
        token: Pasted,
    },
    /// Accepts a finding, as far as it was seen (ACC-50). Like the next one it is not about a runner, and its
    /// order is called by what [`warning`] says.
    Accept(Acceptable),
    TakeBack(Acceptable),
}

/// What an order is called that is about a warning. No runner and no repository has such a name.
pub fn warning(about: &Acceptable) -> String {
    format!("{}{BETWEEN}{}", about.rule, about.account)
}

const BETWEEN: &str = " for ";

/// A token that somebody pasted. Whoever takes it is the only one who has it.
#[derive(Clone, Debug)]
pub struct Pasted(Arc<Mutex<Option<Secret>>>);

impl Pasted {
    pub fn new(token: Secret) -> Self {
        Self(Arc::new(Mutex::new(Some(token))))
    }

    /// `None` the second time.
    pub fn take(&self) -> Option<Secret> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// The same one, and not one that reads the same.
impl PartialEq for Pasted {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Pasted {}

/// What there is to say about a runner that does not exist yet, beside its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRunner {
    /// `owner/name` for a repository, or an organisation's name.
    pub target: String,
    /// The name that stands for it and others that are made with it.
    pub pool: Option<String>,
    pub account: String,
    /// Whether it has the desktop of its account's user.
    pub gui: bool,
    /// What its machines may use, if it is a Linux runner. It has no account then.
    pub linux: Option<fartlek_core::runner::Machine>,
    /// What its jobs are built for. Only a Linux runner can have another than the Mac's.
    pub arch: fartlek_core::runner::Arch,
    pub labels: Vec<String>,
}

/// What an errand can come back with if all is well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Begun {
    /// The operation with this number goes on with it.
    Operation(u64),
    /// It is done already.
    Done,
}

/// Something to ask the daemon for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Errand {
    /// Tells it from every other.
    pub number: u64,
    pub runner: String,
    pub deed: Deed,
}

/// What a person thinks of as one action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Start,
    Stop,
    Restart,
    Remove,
    Repair,
    Label,
    Add,
    SaveFallbackToken,
    Accept,
    TakeBack,
}

impl Act {
    /// It is what the command is called too.
    pub fn verb(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::Remove => "remove",
            Self::Repair => "repair",
            Self::Label => "label",
            Self::Add => "add",
            Self::SaveFallbackToken => "save the token for",
            Self::Accept => "accept",
            Self::TakeBack => "take back",
        }
    }

    fn doing(self) -> &'static str {
        match self {
            Self::Start => "Starting",
            Self::Stop => "Stopping",
            Self::Restart => "Restarting",
            Self::Remove => "Removing",
            Self::Repair => "Repairing",
            Self::Label => "Labelling",
            Self::Add => "Adding",
            Self::SaveFallbackToken => "Saving the fallback action's token for",
            Self::Accept => "Accepting",
            Self::TakeBack => "Taking back the acceptance of",
        }
    }

    fn done(self) -> &'static str {
        match self {
            Self::Start => "Started",
            Self::Stop => "Stopped",
            Self::Restart => "Restarted",
            Self::Remove => "Removed",
            Self::Repair => "Repaired",
            Self::Label => "Labelled",
            Self::Add => "Added",
            Self::SaveFallbackToken => "Saved the fallback action's token for",
            Self::Accept => "Accepted",
            Self::TakeBack => "Took back the acceptance of",
        }
    }
}

/// An action on one or more runners.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Order {
    pub act: Act,
    /// The runners, and what is to be done to each, one after the other.
    pub runners: Vec<(String, Vec<Deed>)>,
}

/// Which runners a view is about. It shows what became of the orders for these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum About<'a> {
    Everything,
    Runner(&'a str),
    Runners(&'a [String]),
    /// The ones that get a token together.
    Repositories(&'a [String]),
    /// What was accepted, and what that was taken back of.
    Warnings,
    Nothing,
}

impl About<'_> {
    fn has(self, runner: &str) -> bool {
        match self {
            Self::Everything => true,
            Self::Runner(name) => name == runner,
            Self::Runners(names) => names.iter().any(|name| name == runner),
            Self::Repositories(names) => names.join(", ") == runner,
            Self::Warnings => runner.contains(BETWEEN),
            Self::Nothing => false,
        }
    }
}

#[derive(Default)]
pub struct Orders {
    /// The number of the last errand.
    number: u64,
    /// The oldest first.
    placed: Vec<Placed>,
    /// What nobody has run yet.
    errands: Vec<Errand>,
    /// Why the last order was not taken, and since when that is said.
    refused: Option<(String, SystemTime)>,
}

struct Placed {
    act: Act,
    work: Vec<Work>,
    /// When the last runner was done.
    ended: Option<SystemTime>,
}

/// One runner of an order.
struct Work {
    runner: String,
    deed: Deed,
    /// What comes after that.
    then: VecDeque<Deed>,
    state: State,
    /// The last operation that began for it.
    operation: Option<u64>,
}

enum State {
    /// Others are first.
    Waits,
    /// The errand with this number is on its way.
    Asked(u64),
    /// The daemon is at it.
    Followed {
        operation: u64,
        /// The daemon was away since it began.
        was_away: bool,
    },
    Done,
    Failed(Trouble),
}

impl Work {
    fn is_over(&self) -> bool {
        matches!(self.state, State::Done | State::Failed(_))
    }

    fn trouble(&self) -> Option<&Trouble> {
        match &self.state {
            State::Failed(trouble) => Some(trouble),
            _ => None,
        }
    }

    /// Whether it waits for a job, and so makes room for whatever does not wait (DMN-45).
    fn gives_way(&self) -> bool {
        let waits = matches!(
            self.deed,
            Deed::Stop { now: false } | Deed::Restart { now: false }
        );
        waits && matches!(self.state, State::Followed { .. })
    }
}

impl Deed {
    fn cannot_wait(&self) -> bool {
        matches!(
            self,
            Self::Stop { now: true } | Self::Restart { now: true } | Self::Remove { now: true }
        )
    }
}

impl Orders {
    /// Takes an order, or says why not. The daemon would refuse a second operation on a runner (DMN-41), so
    /// a key that is pressed twice does nothing the second time.
    pub fn place(&mut self, order: Order, now: SystemTime) {
        self.refused = None;
        let is_in_the_way = |(runner, deeds): &(String, Vec<Deed>)| {
            let cannot_wait = deeds.first().is_some_and(Deed::cannot_wait);
            let placed = self.placed.iter().find(|placed| {
                let mut work = placed.work.iter();
                work.any(|work| {
                    let gives_way = cannot_wait && work.gives_way();
                    work.runner == *runner && !work.is_over() && !gives_way
                })
            });
            placed.map(|placed| (runner.clone(), placed.act))
        };
        if let Some((runner, act)) = order.runners.iter().find_map(is_in_the_way) {
            let doing = act.doing().to_lowercase();
            let text = format!("Not yet: Fartlek is still {doing} {runner}.");
            self.refused = Some((text, now));
            return;
        }
        // What is replaced fails, as was asked for, and nobody has to hear of it.
        for placed in &mut self.placed {
            let is_replaced = |work: &Work| {
                !work.is_over() && order.runners.iter().any(|(name, _)| *name == work.runner)
            };
            placed.work.retain(|work| !is_replaced(work));
        }
        self.placed.retain(|placed| !placed.work.is_empty());

        // Another token takes the place of one that could not be saved (TUI-74).
        if order.act == Act::SaveFallbackToken {
            self.placed.retain(|placed| {
                placed.act != order.act
                    || placed
                        .work
                        .iter()
                        .all(|work| !order.runners.iter().any(|(name, _)| *name == work.runner))
            });
        }

        let mut work = vec![];
        for (runner, deeds) in order.runners {
            let mut then = VecDeque::from(deeds);
            let Some(deed) = then.pop_front() else {
                continue;
            };
            work.push(Work {
                state: match deed {
                    Deed::Add(_) => State::Waits,
                    _ => ask(&mut self.number, &mut self.errands, &runner, &deed),
                },
                operation: None,
                runner,
                deed,
                then,
            });
        }
        if !work.is_empty() {
            self.placed.push(Placed {
                act: order.act,
                work,
                ended: None,
            });
        }
    }

    /// The errands to run now. Each is given once.
    pub fn take_errands(&mut self) -> Vec<Errand> {
        std::mem::take(&mut self.errands)
    }

    /// Whether an errand is still to come back.
    pub fn is_asking(&self) -> bool {
        let mut work = self.placed.iter().flat_map(|placed| &placed.work);
        work.any(|work| matches!(work.state, State::Asked(_)))
    }

    /// Whether what the doctor finds is another thing once this errand is done.
    pub fn changes_findings(&self, errand: u64) -> bool {
        let mut work = self.placed.iter().flat_map(|placed| &placed.work);
        work.any(|work| {
            let is_it = matches!(work.state, State::Asked(number) if number == errand);
            is_it && matches!(work.deed, Deed::Accept(_) | Deed::TakeBack(_))
        })
    }

    /// An errand came back, with what began or with what went wrong.
    pub fn came_back(&mut self, errand: u64, answer: Result<Begun, Trouble>) {
        let mut work = self.placed.iter_mut().flat_map(|placed| &mut placed.work);
        let of_errand =
            |work: &&mut Work| matches!(work.state, State::Asked(number) if number == errand);
        if let Some(work) = work.find(of_errand) {
            if let Ok(Begun::Operation(operation)) = answer {
                work.operation = Some(operation);
            }
            work.state = match answer {
                Ok(Begun::Done) => State::Done,
                Ok(Begun::Operation(operation)) => State::Followed {
                    operation,
                    was_away: false,
                },
                Err(trouble) => State::Failed(trouble),
            };
        }
    }

    /// The daemon went away. It goes on with its operations when it is back.
    pub fn daemon_left(&mut self) {
        for work in self.placed.iter_mut().flat_map(|placed| &mut placed.work) {
            if let State::Followed { was_away, .. } = &mut work.state {
                *was_away = true;
            }
        }
    }

    /// Looks how the operations are, and drops what was said for long enough.
    pub fn refresh(&mut self, machine: &Machine, now: SystemTime) {
        for placed in &mut self.placed {
            for work in &mut placed.work {
                let State::Followed {
                    operation,
                    was_away,
                } = work.state
                else {
                    continue;
                };
                let Some(known) = machine.known.operations.get(&operation) else {
                    // The daemon says of an operation when it begins, which can be after this is asked. After
                    // it was away, it has said everything that it knows.
                    if was_away && machine.link == Link::Up {
                        work.state = State::Failed(forgotten(placed.act, &work.runner, operation));
                    }
                    continue;
                };
                work.state = match known.state() {
                    OperationState::Succeeded => match work.then.pop_front() {
                        None => State::Done,
                        Some(deed) => {
                            work.deed = deed;
                            ask(
                                &mut self.number,
                                &mut self.errands,
                                &work.runner,
                                &work.deed,
                            )
                        }
                    },
                    OperationState::Failed => State::Failed(why_failed(known)),
                    _ => continue,
                };
            }
            if placed.work.iter().all(Work::is_over) {
                placed.ended.get_or_insert(now);
            }
        }
        if machine.knows() {
            self.add_the_next();
        }
        let is_old = |since: SystemTime| passed(since, now) >= STAYS;
        self.placed.retain(|placed| {
            let is_well = placed.work.iter().all(|work| work.trouble().is_none());
            !(is_well && placed.ended.is_some_and(is_old))
        });
        self.refused.take_if(|(_, since)| is_old(*since));
    }

    /// Lets runners be added whose turn it is. The daemon works on so many at once and no more (RUN-92).
    /// GitHub's token for one is asked for just before it is used, and would wait with it (GH-23).
    fn add_the_next(&mut self) {
        let mut work = self.placed.iter_mut().flat_map(|placed| &mut placed.work);
        let mut at_work = 0;
        let adds = work
            .by_ref()
            .filter(|work| matches!(work.deed, Deed::Add(_)));
        let mut waiting = vec![];
        for work in adds {
            match work.state {
                State::Waits => waiting.push(work),
                State::Asked(_) | State::Followed { .. } => at_work += 1,
                State::Done | State::Failed(_) => {}
            }
        }
        for work in waiting.into_iter().take(AT_ONCE.saturating_sub(at_work)) {
            work.state = ask(
                &mut self.number,
                &mut self.errands,
                &work.runner,
                &work.deed,
            );
        }
    }

    /// The last operation that began for a runner of an order.
    pub fn operation(&self, runner: &str) -> Option<u64> {
        let work = self.placed.iter().flat_map(|placed| &placed.work);
        work.filter(|work| work.runner == runner)
            .find_map(|work| work.operation)
    }

    /// Whether the last order of this kind for this runner worked. `None` while it goes on, and if there is
    /// none.
    pub fn ended(&self, act: Act, runner: &str) -> Option<bool> {
        let placed = self.placed.iter().rev().filter(|placed| placed.act == act);
        let mut work = placed.flat_map(|placed| &placed.work);
        match work.find(|work| work.runner == runner)?.state {
            State::Done => Some(true),
            State::Failed(_) => Some(false),
            _ => None,
        }
    }

    /// Whether there is nothing more to say about these runners but that all is well.
    pub fn is_settled(&self, runners: &[String]) -> bool {
        let mut work = self.placed.iter().flat_map(|placed| &placed.work);
        !work.any(|work| runners.contains(&work.runner) && !matches!(work.state, State::Done))
    }

    /// Drops the failures that [`lines`](Self::lines) shows. Returns whether there were any.
    pub fn dismiss(&mut self, about: About) -> bool {
        let fails = |work: &Work| about.has(&work.runner) && work.trouble().is_some();
        let mut placed = self.placed.iter_mut();
        let Some(placed) = placed.find(|placed| placed.work.iter().any(fails)) else {
            return false;
        };
        placed.work.retain(|work| !fails(work));
        // What worked was said together with what did not.
        let is_done = |work: &Work| matches!(work.state, State::Done);
        if placed.work.iter().all(is_done) {
            placed.work.clear();
        }
        self.placed.retain(|placed| !placed.work.is_empty());
        true
    }

    /// After how long it looks different by itself, if it does.
    pub fn moves_in(&self, about: About, machine: &Machine, now: SystemTime) -> Option<Duration> {
        let mut times = vec![];
        for placed in &self.placed {
            let mut work = placed.work.iter().filter(|work| about.has(&work.runner));
            let is_at_work = work.clone().any(|work| !work.is_over());
            if is_at_work && machine.knows() {
                times.push(theme::SPINNER_TURN);
            }
            // What failed stays.
            let is_well = placed.work.iter().all(|work| work.trouble().is_none());
            if is_well && work.next().is_some() {
                times.extend(placed.ended.map(|ended| left(ended, now)));
            }
        }
        if about != About::Nothing {
            times.extend(self.refused.iter().map(|(_, since)| left(*since, now)));
        }
        times.into_iter().min()
    }

    /// How the orders for these runners are, in at most so many lines. Every one has a line, and the oldest
    /// that failed says why.
    pub fn lines(
        &self,
        about: About,
        machine: &Machine,
        now: SystemTime,
        width: usize,
        room: usize,
    ) -> Vec<Line<'static>> {
        if about == About::Nothing {
            return vec![];
        }
        let operations = &machine.known.operations;
        let (mut heads, mut failures, mut failed) = (vec![], vec![], 0);
        for placed in &self.placed {
            let work = placed.work.iter().filter(|work| about.has(&work.runner));
            let work: Vec<_> = work.collect();
            heads.extend(headline(
                placed.act,
                &work,
                operations,
                machine.knows(),
                now,
            ));
            let troubles: Vec<_> = work.iter().filter_map(|work| work.trouble()).collect();
            if troubles.is_empty() {
                continue;
            }
            failed += 1;
            if failures.is_empty() {
                for Trouble { what, why, next } in troubles {
                    let symbol = Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN);
                    let text = format!("Could not {what}, because {why}. {next}");
                    failures.extend(marked(symbol, &text, width));
                }
            }
        }
        if let Some((text, _)) = &self.refused {
            heads.extend(marked(Span::raw("·"), text, width));
        }
        let dismiss = match failed {
            0 => None,
            1 => Some("  Esc dismisses this."),
            _ => Some("  Esc dismisses this, and shows the next."),
        };
        let dismiss = dismiss.map(|text| Line::styled(text, theme::QUIET));
        // How to get rid of it is always there. What came last is the least likely to be known already.
        let room = room.saturating_sub(dismiss.iter().len());
        heads.drain(..heads.len().saturating_sub(room.min(3)));
        let room = room.saturating_sub(heads.len());
        if failures.len() > room {
            failures.truncate(room.saturating_sub(1));
            failures.push(Line::raw("  …"));
        }
        heads.into_iter().chain(failures).chain(dismiss).collect()
    }
}

/// Puts an errand on the list.
fn ask(number: &mut u64, errands: &mut Vec<Errand>, runner: &str, deed: &Deed) -> State {
    *number += 1;
    errands.push(Errand {
        number: *number,
        runner: runner.to_owned(),
        deed: deed.clone(),
    });
    State::Asked(*number)
}

/// How an order is, in a line. `None` for one runner that failed, because why it did says everything.
fn headline(
    act: Act,
    work: &[&Work],
    operations: &BTreeMap<u64, Operation>,
    knows: bool,
    now: SystemTime,
) -> Option<Line<'static>> {
    let what = match work {
        [] => return None,
        [only] => only.runner.clone(),
        several => count(several.len(), "runner"),
    };
    let failed = work.iter().filter(|work| work.trouble().is_some()).count();
    let over = work.iter().filter(|work| work.is_over()).count();
    if over < work.len() {
        let doing = format!(" {} {what}", act.doing());
        if !knows {
            let text = format!("{doing} goes on when the daemon is back.");
            return Some(Line::from(vec![
                Span::styled("·", theme::QUIET),
                Span::raw(text),
            ]));
        }
        let how = match work {
            [only] => step(only, operations),
            several => {
                let so_far = format!("{} of {} done", over - failed, several.len());
                match failed {
                    0 => so_far,
                    _ => format!("{so_far}, {failed} failed"),
                }
            }
        };
        let text = match how.is_empty() {
            true => format!("{doing}…"),
            false => format!("{doing}: {how}"),
        };
        return Some(Line::from(vec![
            Span::styled(theme::spinner(now), theme::WORKING),
            Span::raw(text),
        ]));
    }
    let done = act.done();
    let (symbol, text) = match (failed, work.len()) {
        (0, _) => (
            Span::styled(theme::GOOD_SYMBOL, theme::GOOD),
            format!(" {done} {what}."),
        ),
        (_, 1) => return None,
        (failed, all) => (
            Span::styled(theme::BROKEN_SYMBOL, theme::BROKEN),
            format!(
                " {done} {} of {all} runners, and {failed} failed.",
                all - failed
            ),
        ),
    };
    Some(Line::from(vec![symbol, Span::raw(text)]))
}

/// What the daemon does right now. Empty if it has not said.
fn step(work: &Work, operations: &BTreeMap<u64, Operation>) -> String {
    let State::Followed { operation, .. } = work.state else {
        return String::new();
    };
    let steps = operations.get(&operation).map(|known| &known.steps);
    let mut steps = steps.into_iter().flatten();
    let running = |state| matches!(state, StepState::Running | StepState::Undoing);
    let step = steps.find(|step| running(step.state()));
    step.map(|step| step.title.clone()).unwrap_or_default()
}

fn why_failed(operation: &Operation) -> Trouble {
    let error = operation.error.clone().unwrap_or_default();
    Trouble {
        what: error.what,
        why: error.why,
        next: error.next,
    }
}

/// It is another daemon, or one that was away for more than a week.
fn forgotten(act: Act, runner: &str, operation: u64) -> Trouble {
    Trouble {
        what: format!("see how it ended to {} the runner `{runner}`", act.verb()),
        why: format!("the daemon was away and does not know operation {operation} any more"),
        next: "Look how the runner is now, and do it again if you need to.".to_owned(),
    }
}

fn passed(since: SystemTime, now: SystemTime) -> Duration {
    // A clock that was put back would keep it there. Nobody waits for that.
    now.duration_since(since).unwrap_or(STAYS)
}

fn left(since: SystemTime, now: SystemTime) -> Duration {
    STAYS.saturating_sub(passed(since, now))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::start;

    fn stop(runners: &[&str], now: bool) -> Order {
        let runners = runners.iter();
        Order {
            act: Act::Stop,
            runners: runners
                .map(|name| ((*name).to_owned(), vec![Deed::Stop { now }]))
                .collect(),
        }
    }

    #[test]
    fn tui_52_an_answer_to_an_errand_that_was_replaced_is_dropped() {
        let mut orders = Orders::default();
        orders.place(stop(&["web"], false), start());
        assert_eq!(orders.take_errands().len(), 1);
        assert!(orders.take_errands().is_empty());
        orders.came_back(1, Ok(Begun::Operation(7)));
        orders.place(stop(&["web"], true), start());
        orders.came_back(1, Err(Trouble::default()));
        assert!(orders.is_asking());
        orders.came_back(2, Ok(Begun::Operation(8)));
        assert!(!orders.is_asking());
        assert_eq!(orders.placed.len(), 1);
    }

    #[test]
    fn tui_52_what_was_asked_for_together_is_refused_together() {
        let mut orders = Orders::default();
        orders.place(stop(&["web"], false), start());
        orders.place(stop(&["api", "web"], false), start());
        assert_eq!(orders.take_errands().len(), 1);
        let (why, _) = orders.refused.expect("a refusal");
        assert_eq!(why, "Not yet: Fartlek is still stopping web.");
    }
}
