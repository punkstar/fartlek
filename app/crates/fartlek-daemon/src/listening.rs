//! Listening to what runners print, which is how the daemon knows what they do (RUN-80 to
//! RUN-82). `fartlek-core/src/runner/heard.rs` says what it understands.
//!
//! A runner's log is read as it grows. How far it was read is stored together with what came of
//! it, so a daemon that starts goes on where the last one stopped: a job that started or ended
//! while none ran is in the history once.
//!
//! Part of what a runner printed can be missing: it was deleted before a daemon read it, or the log
//! cannot be read. Then nobody knows whether the runner runs a job, and it is taken to run one until
//! it says what it does (RUN-99).
//!
//! A job can write anything into the log, and at any time. So each runner is listened to for a
//! limited while before it is the next one's turn, and nothing that is in a log is waited for.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use fartlek_core::runner::log::{FILES, LARGEST_FILE, Position};
use fartlek_core::runner::{Hearing, Job, Lost, News, Output, Runner, RunnerName, State};
use fartlek_store::Heard;

use crate::draining::Drains;
use crate::logs::{AT_ONCE, Next, Reader, piece};
use crate::operations::Operations;
use crate::runners::Runners;
use crate::storage::Storage;

/// How often the daemon looks whether a runner has printed more.
pub const LISTEN_EVERY: Duration = Duration::from_millis(200);

/// How many parts of a log are read before what came of them is stored. Each is at most
/// [`AT_ONCE`], so this limits what is held in memory.
const PARTS: usize = 16;

/// How often that is done before it is the next runner's turn.
const TURNS: usize = 16;

/// The same if everything has to be heard. It is more than a whole log.
const TURNS_TO_THE_END: usize = 64;
const _: () = assert!((TURNS_TO_THE_END * PARTS * AT_ONCE) as u64 > FILES * LARGEST_FILE);

/// Listens to every runner. Clones are the same one.
#[derive(Clone)]
pub struct Listener(Arc<Inner>);

struct Inner {
    runners: Runners,
    drains: Drains,
    storage: Storage,
    ears: Mutex<HashMap<RunnerName, Arc<Ear>>>,
}

/// How far a runner was listened to. Whoever holds it is the only one who listens.
type Ear = tokio::sync::Mutex<Heeding>;

#[derive(Default)]
struct Heeding {
    /// `None` until it is known where to go on.
    place: Option<Place>,
    /// Whether the log says already that it cannot be listened to.
    complained: bool,
    /// What the runner did, and since when, before its log could not be read. If it can be read again
    /// and nothing is missing from it, that is still so. Only this daemon knows it.
    before: Option<(State, SystemTime)>,
}

#[derive(Clone)]
struct Place {
    /// How far the log was read.
    read: Position,
    /// The end of the last whole line before that. A daemon that starts goes on from here.
    line: Position,
    hearing: Hearing,
}

impl Place {
    /// Between two lines, while the runner runs this job.
    fn new(at: Position, job: Option<Job>) -> Self {
        Self {
            read: at,
            line: at,
            hearing: Hearing::new(job),
        }
    }
}

/// Why a runner could not be listened to.
#[derive(Debug)]
enum Deaf {
    /// The storage root is not there, and the log is on it.
    NoStorage,
    Log(io::Error),
    Store(fartlek_store::Error),
}

impl From<io::Error> for Deaf {
    fn from(error: io::Error) -> Self {
        Self::Log(error)
    }
}

impl From<fartlek_store::Error> for Deaf {
    fn from(error: fartlek_store::Error) -> Self {
        Self::Store(error)
    }
}

impl Listener {
    pub fn new(runners: Runners, storage: Storage) -> Self {
        Self(Arc::new(Inner {
            runners,
            drains: Drains::default(),
            storage,
            ears: Mutex::default(),
        }))
    }

    #[cfg(test)]
    pub fn runners(&self) -> &Runners {
        &self.0.runners
    }

    /// The runners that are being drained, for which a job is one more to wait for.
    pub fn drains(&self) -> &Drains {
        &self.0.drains
    }

    /// A runner's log, which may not have begun.
    pub fn log(&self, name: &RunnerName) -> Reader {
        Reader::new(self.0.storage.root().log(name))
    }

    /// Goes on listening for as long as the daemon runs.
    pub fn keep_listening(&self, operations: &Operations) {
        let this = self.clone();
        operations.every(LISTEN_EVERY, move || {
            let this = this.clone();
            async move { this.listen_to_all().await }
        });
    }

    /// Takes in what each runner has printed.
    async fn listen_to_all(&self) {
        let runners = self.0.runners.hub().runners();
        let is_there = |name: &RunnerName| runners.iter().any(|runner| runner.name() == name);
        // Another one with the same name begins a log of its own.
        self.ears().retain(|name, _| is_there(name));
        for runner in runners.iter().filter(|runner| runner.is_live()) {
            self.listen(runner.name()).await;
        }
    }

    /// Takes in what a runner has printed. Returns `false` if there is more, which will be heard the
    /// next time, or if nothing can be heard.
    pub async fn listen(&self, name: &RunnerName) -> bool {
        self.listen_for(name, TURNS).await
    }

    /// Takes in everything that a runner has printed, however much that is, before something is done
    /// that a job must not be running for.
    pub async fn listen_to_the_end(&self, name: &RunnerName) {
        self.listen_for(name, TURNS_TO_THE_END).await;
    }

    async fn listen_for(&self, name: &RunnerName, turns: usize) -> bool {
        let ear = self.ear(name);
        let mut heeding = ear.lock().await;
        match self.catch_up(name, &mut heeding, turns).await {
            Ok(all) => all,
            Err(Deaf::Log(_)) => {
                self.cannot_hear(name, &mut heeding).await;
                false
            }
            Err(_) => false,
        }
    }

    /// Takes in that a runner prints what nobody can read, so that it may run a job (RUN-99).
    async fn cannot_hear(&self, name: &RunnerName, heeding: &mut Heeding) {
        let runner = self.0.runners.hub().runner(name.as_str());
        let Some(runner) = runner.filter(|it| it.is_live() && !it.state().is_unsure()) else {
            return;
        };
        let draining = self.0.drains.has(name);
        let missed = |runner: &mut Runner| runner.missed(SystemTime::now(), draining);
        match self.0.runners.change(name, missed).await {
            Ok(()) => heeding.before = Some((runner.state().clone(), runner.since())),
            Err(error) => complain(name, heeding, &error.into()),
        }
    }

    /// Takes in that a runner has no process any more, after the last that it printed. So its job
    /// does not run any more either.
    pub async fn has_no_process(&self, name: &RunnerName) {
        let ear = self.ear(name);
        let mut heeding = ear.lock().await;
        // If that does not work, what is known has to do.
        let _ = self.catch_up(name, &mut heeding, TURNS_TO_THE_END).await;
        if heeding.place.is_none() {
            // The log cannot be read. Which job it ran is known all the same.
            heeding.place = self.stored_place(name).await.unwrap_or_default();
        }
        heeding.before = None;
        self.end_job(name, &mut heeding, |_| {}).await;
        if let Some(place) = &mut heeding.place {
            place.hearing.is_stopped();
        }
    }

    /// Why a runner whose process has ended cannot work with its registration any more, if that is
    /// the last that it said (RUN-42).
    pub async fn lost(&self, name: &RunnerName) -> Option<Lost> {
        let ear = self.ear(name);
        let mut heeding = ear.lock().await;
        // If that does not work, what is known has to do.
        let _ = self.catch_up(name, &mut heeding, TURNS_TO_THE_END).await;
        heeding.place.as_ref()?.hearing.lost()
    }

    /// The same for one whose service starts it again. `is_dead` says whether that has not
    /// happened yet, because what it printed after that is not from the one that died.
    pub async fn has_died(&self, name: &RunnerName, is_dead: impl AsyncFnOnce() -> bool) {
        let ear = self.ear(name);
        let mut heeding = ear.lock().await;
        // If that does not work, what is known has to do.
        let _ = self.catch_up(name, &mut heeding, TURNS_TO_THE_END).await;
        if is_dead().await {
            heeding.before = None;
            let died = |runner: &mut Runner| runner.died(SystemTime::now());
            self.end_job(name, &mut heeding, died).await;
        }
    }

    /// Returns whether that was all.
    async fn catch_up(
        &self,
        name: &RunnerName,
        heeding: &mut Heeding,
        turns: usize,
    ) -> Result<bool, Deaf> {
        let mut all = false;
        for _ in 0..turns {
            match self.listen_once(name, heeding).await {
                Ok(true) => {}
                Ok(false) => {
                    all = true;
                    break;
                }
                Err(deaf) => {
                    complain(name, heeding, &deaf);
                    return Err(deaf);
                }
            }
        }
        heeding.complained = false;
        Ok(all)
    }

    /// Reads a limited part of the log, and stores what came of it. Returns whether there is more.
    async fn listen_once(&self, name: &RunnerName, heeding: &mut Heeding) -> Result<bool, Deaf> {
        if !self.0.storage.is_available() {
            return Err(Deaf::NoStorage);
        }
        let place = match &heeding.place {
            Some(place) => place.clone(),
            None => self.last_place(name).await?,
        };
        let file_before = place.line.number;
        let reader = self.log(name);
        let read = tokio::task::spawn_blocking(move || read(&reader, place)).await;
        let read = read.map_err(io::Error::other).flatten();
        // A log that is not what it was may only be on a volume that has gone. Then nothing of what was
        // found is so, and once the volume is back this goes on from where it was.
        if read.as_ref().map_or(true, |read| read.jumped) && self.0.storage.check().await.is_err() {
            return Err(Deaf::NoStorage);
        }
        let Read {
            place, news, more, ..
        } = read?;
        let runner = self.0.runners.hub().runner(name.as_str());
        let is_first = runner.is_some_and(|runner| runner.output == Output::Nothing);
        // Most of what it prints says nothing, and then nothing is stored. A daemon that reads it
        // again comes to the same. Only it must not find that deleted: this one has not missed it.
        let is_known = news.since.is_some() || news.missed;
        if is_known
            || news.printed && is_first
            || heeding.before.is_some()
            || place.line.number != file_before
        {
            let job = place.hearing.job().cloned();
            let before = heeding.before.clone();
            let change = |runner: &mut Runner| {
                let (now, draining) = (SystemTime::now(), self.0.drains.has(name));
                if let Some(since) = news.since {
                    runner.does(job.as_ref().map(|job| &*job.name), since, draining);
                    return;
                }
                if news.missed {
                    runner.missed(now, draining);
                } else if let (Some(before), false) = (before, more) {
                    runner.missed_nothing(before, draining, now);
                }
                if news.printed {
                    runner.has_printed();
                }
            };
            self.store(name, change, news.ended, &place).await?;
            if is_known || !more {
                heeding.before = None;
            }
        }
        heeding.place = Some(place);
        Ok(more)
    }

    async fn end_job(
        &self,
        name: &RunnerName,
        heeding: &mut Heeding,
        change: impl FnOnce(&mut Runner),
    ) {
        // Without one, the log could not be read, or nothing else could be stored either.
        let Some(mut place) = heeding.place.clone() else {
            return;
        };
        let ended = place.hearing.end(SystemTime::now()).into_iter().collect();
        match self.store(name, change, ended, &place).await {
            Ok(()) => heeding.place = Some(place),
            Err(error) => complain(name, heeding, &error.into()),
        }
    }

    async fn store(
        &self,
        name: &RunnerName,
        change: impl FnOnce(&mut Runner),
        ended: Vec<Job>,
        place: &Place,
    ) -> Result<(), fartlek_store::Error> {
        let heard = Heard {
            position: place.line,
            job: place.hearing.job().cloned(),
        };
        self.0.runners.hear(name, change, ended, heard).await
    }

    /// Where the last daemon stopped, or the beginning.
    async fn last_place(&self, name: &RunnerName) -> Result<Place, Deaf> {
        if let Some(place) = self.stored_place(name).await? {
            return Ok(place);
        }
        let reader = self.log(name);
        let oldest = tokio::task::spawn_blocking(move || reader.oldest()).await;
        let mut place = Place::new(oldest.map_err(io::Error::other)??, None);
        // A log begins with the first file. If that is gone, reading from there finds what is missing.
        place.read = Position::beginning_of(1).min(place.read);
        Ok(place)
    }

    /// Where the last daemon stopped, if it had heard anything.
    async fn stored_place(&self, name: &RunnerName) -> Result<Option<Place>, fartlek_store::Error> {
        let heard = self.0.runners.store().heard(name).await?;
        Ok(heard.map(|Heard { position, job }| Place::new(position, job)))
    }

    fn ear(&self, name: &RunnerName) -> Arc<Ear> {
        self.ears().entry(name.clone()).or_default().clone()
    }

    fn ears(&self) -> std::sync::MutexGuard<'_, HashMap<RunnerName, Arc<Ear>>> {
        self.0.ears.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// What came of reading on.
struct Read {
    place: Place,
    news: News,
    more: bool,
    /// Whether the log did not simply go on: something is missing, or it is shorter than it was.
    jumped: bool,
}

/// Reads on from a place, but not more than [`PARTS`].
fn read(reader: &Reader, mut place: Place) -> io::Result<Read> {
    let now = SystemTime::now();
    let mut news = News::default();
    let mut jumped = false;
    for _ in 0..PARTS {
        match reader.next(&mut place.read)? {
            Next::Lines(lines) => {
                let mut at = Position {
                    offset: place.read.offset - lines.len() as u64,
                    ..place.read
                };
                for line in lines.split_inclusive(|c| *c == b'\n') {
                    at.offset += line.len() as u64;
                    if let Some(piece) = piece(line)
                        && place.hearing.take(&piece, now, &mut news)
                    {
                        place.line = at;
                    }
                }
            }
            Next::Missed => {
                jumped = true;
                place.hearing.missed(&mut news);
                place.line = place.read;
            }
            Next::Nothing => {
                // The shim never makes a log shorter, but a job can. Without this, nothing would be
                // heard until it is as long as it was.
                let end = reader.end()?;
                if end < place.read {
                    jumped = true;
                    place.hearing.missed(&mut news);
                    place.read = end;
                    place.line = end;
                }
                let more = false;
                return Ok(Read {
                    place,
                    news,
                    more,
                    jumped,
                });
            }
        }
    }
    let more = true;
    Ok(Read {
        place,
        news,
        more,
        jumped,
    })
}

/// Says that a runner cannot be listened to, once and not at every look. Nothing else is wrong with
/// the runner, so whatever is being done to it goes on.
fn complain(name: &RunnerName, heeding: &mut Heeding, deaf: &Deaf) {
    if heeding.complained || matches!(deaf, Deaf::NoStorage) {
        return;
    }
    heeding.complained = true;
    const WHAT: &str = "Could not find out what a runner does.";
    match deaf {
        Deaf::NoStorage => {}
        Deaf::Log(error) => tracing::error!(runner = %name, "{WHAT} Its log: {error}"),
        Deaf::Store(error) => tracing::error!(runner = %name, "{WHAT} {error}"),
    }
}

#[cfg(test)]
pub mod tests;
