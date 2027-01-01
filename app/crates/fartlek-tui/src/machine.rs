//! What the daemon said, and whether it still says something.

use std::collections::BTreeMap;

use fartlek_api::accounts::v1::{Account, AccountState};
use fartlek_api::daemon::v1::watch_response::Event;
use fartlek_api::daemon::v1::{GetInfoResponse, Operation, WatchResponse};
use fartlek_api::runners::v1::Runner;
use fartlek_api::storage::v1::Storage;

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

/// Whether the person is signed in to GitHub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// As this user.
    As(String),
    /// Not, or with a token that GitHub does not accept. A person has to do something about it.
    Missing(Trouble),
    /// GitHub did not say. Nobody can do anything but wait.
    Unclear(Trouble),
}

/// Everything the daemon manages.
#[derive(Debug, Default)]
pub struct Known {
    pub storage: Option<Storage>,
    pub runners: BTreeMap<String, Runner>,
    pub accounts: BTreeMap<String, Account>,
    /// By their numbers, also the ones that ended in the last days.
    pub operations: BTreeMap<u64, Operation>,
}

impl Known {
    /// The accounts that a runner can be given now. Nobody else gets the one of a Linux runner (LNX-2).
    pub fn ready_accounts(&self) -> impl Iterator<Item = &Account> {
        let identities = || self.runners.values().filter_map(|r| r.identity.as_ref());
        let accounts = self.accounts.values();
        accounts.filter(move |account| {
            let mut linux = identities().filter(|identity| identity.linux);
            account.state() == AccountState::Ready && !linux.any(|i| i.account == account.name)
        })
    }
}

pub struct Machine {
    pub link: Link,
    /// Who answers, once somebody has.
    pub info: Option<GetInfoResponse>,
    pub known: Known,
    /// What to do about a daemon that is not the same version as this program (DMN-61).
    pub update: Option<String>,
    /// `None` until it is known. Nobody asks without a daemon, because a simulated one has a GitHub of
    /// its own.
    pub sign_in: Option<SignIn>,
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
            update: None,
            sign_in: None,
            incoming: None,
        }
    }

    /// Whether the daemon answers, also if it has not said yet how everything is.
    pub fn is_there(&self) -> bool {
        self.incoming.is_some() || self.link == Link::Up
    }

    /// Whether what is known is how things are now, or were a moment ago.
    pub fn knows(&self) -> bool {
        matches!(self.link, Link::Up | Link::CatchingUp)
    }

    pub fn reached(&mut self, info: GetInfoResponse, update: Option<String>) {
        self.info = Some(info);
        self.update = update;
        self.incoming = Some(Known::default());
    }

    /// The daemon went away. What it said is dropped, because nobody knows whether it still holds.
    pub fn lost(&mut self) {
        self.link = Link::Connecting;
        self.known = Known::default();
        self.update = None;
        self.sign_in = None;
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
            Event::Account(account) => {
                self.accounts.insert(account.name.clone(), account);
            }
            Event::DeletedAccount(name) => {
                self.accounts.remove(&name);
            }
            Event::Storage(storage) => self.storage = Some(storage),
            Event::Operation(operation) => {
                self.operations.insert(operation.id, operation);
            }
            Event::DeletedOperationId(id) => {
                self.operations.remove(&id);
            }
            Event::SnapshotComplete(_) => {}
        }
    }
}
