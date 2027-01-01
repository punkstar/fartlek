//! Serving metrics to Prometheus, and turning that on and off (`specs/metrics/spec.md`).
//! `fartlek_core::metrics` says what is on the page and where it may be served.
//!
//! This is the one network port that the daemon ever opens (DMN-25). What comes in there is answered by
//! `metrics/serving.rs`, and can do nothing but have the page written.

mod counting;
mod service;
mod serving;

pub use counting::Counting;
pub use service::Service;

use std::io::{self, ErrorKind};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use fartlek_core::finding::metrics::Facts;
use fartlek_core::metrics::{Listen, Page, RunnerCounted, StorageSeen, USUAL, write};
use fartlek_platform::OperatingSystem;
use fartlek_store::Store;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use crate::operations::Operations;
use crate::problem::Problem;
use crate::runners::Runners;
use crate::storage::Storage;

/// How often the daemon tries again to listen where it could not (MET-5).
const TRY_EVERY: Duration = Duration::from_secs(30);

/// The metrics of this daemon. Clones are the same ones.
#[derive(Clone)]
pub struct Metrics(Arc<Inner>);

struct Inner {
    store: Store,
    source: Source,
    /// Held by whoever turns them on or off, or tries again.
    changing: tokio::sync::Mutex<Option<Server>>,
    /// What became of that.
    now: Mutex<Now>,
}

/// What the page is written from. All of it is in memory (MET-11).
#[derive(Clone)]
pub struct Source {
    pub runners: Runners,
    pub storage: Storage,
    pub simulated: bool,
    pub started_at: SystemTime,
}

/// Whether metrics are on, and how that goes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Now {
    /// What was chosen. `None` while they are off.
    pub listen: Option<Listen>,
    /// Where the daemon listens, or why it does not, which completes "because …".
    pub listening: Option<Result<SocketAddr, String>>,
}

/// Whoever answers at an address. It ends when this is dropped.
struct Server {
    listen: Listen,
    /// Where it listens. The port can be one that the system chose.
    address: SocketAddr,
    answering: JoinHandle<()>,
}

impl Server {
    /// Lets go of the address before this returns.
    async fn stop(mut self) {
        self.answering.abort();
        let _ = (&mut self.answering).await;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.answering.abort();
    }
}

impl Source {
    fn page(&self) -> String {
        let platform = match OperatingSystem::CURRENT {
            OperatingSystem::MacOs => "macos",
            OperatingSystem::Linux => "linux",
        };
        let runners = self.runners.hub().runners();
        let counted = runners.iter().map(|runner| RunnerCounted {
            runner,
            counts: self.runners.counting().of(runner.name()),
        });
        let storage = self.storage.last_seen();
        write(&Page {
            version: env!("CARGO_PKG_VERSION"),
            platform,
            simulated: self.simulated,
            started_at: self.started_at,
            runners: counted.collect(),
            storage: StorageSeen {
                available: storage.availability().is_ok(),
                free_bytes: storage.free,
            },
        })
    }
}

impl Metrics {
    /// Serves metrics if they were on when the last daemon stopped. That this may not work is no reason not
    /// to start (MET-5).
    pub async fn start(store: Store, source: Source) -> Result<Self, fartlek_store::Error> {
        let listen = store.metrics().await?;
        let this = Self(Arc::new(Inner {
            store,
            source,
            changing: tokio::sync::Mutex::default(),
            now: Mutex::new(Now {
                listen,
                listening: None,
            }),
        }));
        this.try_again().await;
        Ok(this)
    }

    /// Goes on trying to listen for as long as the daemon runs.
    pub fn keep_trying(&self, operations: &Operations) {
        let this = self.clone();
        operations.every(TRY_EVERY, move || {
            let this = this.clone();
            async move { this.try_again().await }
        });
    }

    pub fn now(&self) -> Now {
        self.lock().clone()
    }

    /// What `doctor` has to know.
    pub fn facts(&self) -> Facts {
        let Now { listen, listening } = self.now();
        let trouble = listen.zip(listening.and_then(Result::err));
        Facts {
            trouble: trouble.map(|(listen, why)| (listen.to_string(), why)),
        }
    }

    /// Serves them at an address from now on. Returns whether that is new. Empty is the usual address.
    pub async fn turn_on(&self, listen: &str, dry_run: bool) -> Result<(Now, bool), Problem> {
        let listen = match (listen, self.0.source.simulated) {
            ("", _) => USUAL,
            (listen, true) => Listen::parse_simulated(listen)?,
            (listen, false) => Listen::parse(listen)?,
        };
        let mut server = self.0.changing.lock().await;
        if server
            .as_ref()
            .is_some_and(|server| server.listen == listen)
        {
            return Ok((self.now(), false));
        }
        // Two addresses with the same port can be in each other's way, such as one that includes the other.
        let port = listen.address().port();
        let in_the_way = server.take_if(|server| server.address.port() == port);
        if dry_run {
            // Nobody can know without stopping what is there.
            if let Some(stays) = in_the_way {
                *server = Some(stays);
            } else {
                drop(bind(listen).await?);
            }
            let would = Now {
                listen: Some(listen),
                listening: None,
            };
            return Ok((would, true));
        }
        let before = in_the_way.as_ref().map(|server| server.listen);
        if let Some(in_the_way) = in_the_way {
            in_the_way.stop().await;
        }
        let bound = async {
            let listener = bind(listen).await?;
            self.0.store.save_metrics(Some(listen)).await?;
            Ok(listener)
        };
        match bound.await {
            Ok(listener) => {
                let other = server.replace(self.serve(listen, listener));
                if let Some(other) = other {
                    other.stop().await;
                }
                Ok((self.now(), true))
            }
            Err(problem) => {
                if let Some(before) = before {
                    *server = self.listen(before).await;
                }
                Err(problem)
            }
        }
    }

    /// Stops serving them. Returns whether they were on.
    pub async fn turn_off(&self, dry_run: bool) -> Result<bool, Problem> {
        let mut server = self.0.changing.lock().await;
        let was_on = self.now().listen.is_some();
        if dry_run || !was_on {
            return Ok(was_on);
        }
        self.0.store.save_metrics(None).await?;
        if let Some(server) = server.take() {
            server.stop().await;
        }
        *self.lock() = Now::default();
        Ok(true)
    }

    /// Stops answering, because the daemon stops. They stay on for the next one.
    pub async fn stop(&self) {
        if let Some(server) = self.0.changing.lock().await.take() {
            server.stop().await;
        }
    }

    /// Listens if that is wanted and did not work so far.
    async fn try_again(&self) {
        let mut server = self.0.changing.lock().await;
        if let (None, Some(listen)) = (&*server, self.now().listen) {
            *server = self.listen(listen).await;
        }
    }

    /// Listens where metrics are on already. What is in the way is in the log once, and not at every try.
    async fn listen(&self, listen: Listen) -> Option<Server> {
        match bind_or_why(listen).await {
            Ok(listener) => Some(self.serve(listen, listener)),
            Err(why) => {
                let why = Some(Err(why));
                let mut now = self.lock();
                if let (false, Some(Err(why))) = (now.listening == why, &why) {
                    tracing::error!(
                        "Could not serve metrics at {listen}, because {why}. Everything else works. \
                         Trying again every 30 seconds."
                    );
                }
                now.listening = why;
                None
            }
        }
    }

    fn serve(&self, listen: Listen, listener: TcpListener) -> Server {
        // It is bound, so it has one.
        let address = listener.local_addr().unwrap_or(listen.address());
        tracing::info!("Serving metrics at http://{address}/metrics.");
        *self.lock() = Now {
            listen: Some(listen),
            listening: Some(Ok(address)),
        };
        let source = self.0.source.clone();
        let answering = tokio::spawn(serving::serve(listener, listen, move || source.page()));
        Server {
            listen,
            address,
            answering,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Now> {
        self.0.now.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn bind(listen: Listen) -> Result<TcpListener, Problem> {
    bind_or_why(listen)
        .await
        .map_err(|why| Problem::AddressUnavailable {
            why,
            next: "Nothing was changed. Choose another address with `--listen <address:port>`."
                .to_owned(),
        })
}

/// Listens at an address. What this fails with completes "because …".
async fn bind_or_why(listen: Listen) -> Result<TcpListener, String> {
    let address = listen.address();
    let why = |error: io::Error| match error.kind() {
        ErrorKind::AddrInUse => format!(
            "another program uses port {} of this machine already",
            address.port()
        ),
        ErrorKind::AddrNotAvailable => {
            format!("this machine does not have the address {}", address.ip())
        }
        _ => format!("the operating system said: {error}"),
    };
    TcpListener::bind(address).await.map_err(why)
}

#[cfg(test)]
mod tests;
