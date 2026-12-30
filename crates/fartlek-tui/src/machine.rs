//! What the daemon said, and whether it still says something.

use std::collections::BTreeMap;

use fartlek_api::daemon::v1::watch_response::Event;
use fartlek_api::daemon::v1::{GetInfoResponse, WatchResponse};
use fartlek_api::runners::v1::Runner;

/// Why something does not work, and what to do about it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trouble {
    /// Completes "Could not …".
    pub what: String,
    /// Completes "because …".
    pub why: String,
    /// Whole sentences. A command stands between backticks.
    pub next: String,
}

/// How things are between this program and the daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// It has not said yet how everything is.
    Connecting,
    /// What is known is how things are now.
    Up,
    /// Changes were missed (DMN-51). What is known is how things were a moment ago.
    CatchingUp,
    /// It cannot be reached.
    Down(Trouble),
}

/// Everything the daemon manages.
#[derive(Debug, Default)]
pub struct Known {
    pub runners: BTreeMap<String, Runner>,
}

pub struct Machine {
    pub link: Link,
    /// Who answers, once somebody has.
    pub info: Option<GetInfoResponse>,
    pub known: Known,
    /// What the daemon says while it lists everything. It takes the place of what is known in one go,
    /// so that nobody ever sees half a list.
    incoming: Option<Known>,
}

impl Machine {
    pub fn new() -> Self {
        Self {
            link: Link::Connecting,
            info: None,
            known: Known::default(),
            incoming: None,
        }
    }

    pub fn reached(&mut self, info: GetInfoResponse) {
        self.info = Some(info);
        self.incoming = Some(Known::default());
    }

    /// The daemon went away. What it said is dropped, because nobody knows whether it still holds.
    pub fn lost(&mut self) {
        self.link = Link::Connecting;
        self.known = Known::default();
        self.incoming = None;
    }

    pub fn unreachable(&mut self, trouble: Trouble) {
        self.lost();
        self.link = Link::Down(trouble);
    }

    pub fn fell_behind(&mut self) {
        if self.link == Link::Up {
            self.link = Link::CatchingUp;
        }
        self.incoming = Some(Known::default());
    }

    pub fn heard(&mut self, said: WatchResponse) {
        // What only a newer daemon says has no event.
        let Some(event) = said.event else { return };
        if matches!(event, Event::SnapshotComplete(_)) {
            if let Some(known) = self.incoming.take() {
                self.known = known;
            }
            self.link = Link::Up;
            return;
        }
        self.incoming.as_mut().unwrap_or(&mut self.known).put(event);
    }
}

impl Known {
    fn put(&mut self, event: Event) {
        match event {
            Event::Runner(runner) => {
                let identity = runner.identity.as_ref();
                let name = identity.map(|identity| identity.name.clone());
                self.runners.insert(name.unwrap_or_default(), runner);
            }
            Event::DeletedRunner(name) => {
                self.runners.remove(&name);
            }
            Event::Operation(_)
            | Event::DeletedOperationId(_)
            | Event::Account(_)
            | Event::DeletedAccount(_)
            | Event::Storage(_)
            | Event::SnapshotComplete(_) => {}
        }
    }
}
