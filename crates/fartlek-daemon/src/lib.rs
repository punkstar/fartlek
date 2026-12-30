//! The API server, the reconciler, the runner installer and the shim.

use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use fartlek_api::daemon::v1::daemon_service_server::DaemonServiceServer;
use fartlek_platform::fake::FakePlatform;
use fartlek_platform::{Platform, ProcessIds};
use fartlek_store::Store;
use tokio::net::UnixListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::oneshot;
use tonic::transport::Server;

mod access;
mod error;
mod files;
mod info;
mod log;
mod socket;

pub use access::Caller;
pub use error::Error;
pub use log::LogFormat;

use access::Gate;
use files::Lock;
use info::Info;
use socket::SocketFile;

/// How long calls in progress get to finish once the daemon is told to stop.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// Which machine the daemon manages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// This one.
    Real,
    /// A pretend one, kept under one directory (DMN-4).
    Simulated { dir: PathBuf },
}

/// Runs the daemon in the foreground until SIGTERM or SIGINT (DMN-1). What went wrong, if
/// anything did, is in the log.
pub fn run(mode: Mode, format: LogFormat) -> ExitCode {
    log::start(format);
    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| Error::failed("start the daemon", error))
        .and_then(|runtime| {
            let stopped = runtime.block_on(run_until_signalled(mode))?;
            // Ends what outlived the grace period, and waits for a change to the store that
            // has started. Only then may another daemon start.
            drop(runtime);
            drop(stopped);
            Ok(())
        });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run_until_signalled(mode: Mode) -> Result<Stopped, Error> {
    // Before anything is created, so that a signal during the start is not lost.
    let stop = stop_signal().map_err(|error| Error::failed("listen for signals", error))?;
    let (platform, simulated) = match mode {
        Mode::Real => (fartlek_platform::native(), false),
        Mode::Simulated { dir } => {
            let fake = FakePlatform::new(&dir)?;
            fake.add_person_running_this();
            (fake.platform(), true)
        }
    };
    Daemon::start(platform, simulated).await?.serve(stop).await
}

fn stop_signal() -> io::Result<impl Future<Output = ()>> {
    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    Ok(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    })
}

/// A daemon that has started. Its socket is there, and callers wait until
/// [`serve`](Self::serve) answers them.
pub struct Daemon {
    listener: UnixListener,
    socket: SocketFile,
    store: Store,
    gate: Gate,
    info: Info,
    /// Last, so that it is let go of last: the next daemon may start once it is free.
    lock: Lock,
}

/// A daemon that has stopped answering. No other can start until this is dropped (DMN-5).
pub struct Stopped {
    _lock: Lock,
}

impl Daemon {
    /// Prepares the daemon's files, makes sure it is the only one, and opens its socket.
    pub async fn start(platform: Platform, simulated: bool) -> Result<Self, Error> {
        if !simulated && !ProcessIds::current().is_root() {
            return Err(Error::NotRoot);
        }
        let started_at = SystemTime::now();
        let paths = platform.layout.paths()?;
        files::prepare_directories(&paths)?;
        let lock = Lock::take(&paths.state_dir)?;
        let store = Store::open(&paths.state_dir).await?;
        let control_group = platform.accounts.control_group().await?;
        let (listener, socket) = socket::listen(&paths.socket, control_group.gid).await?;
        Ok(Self {
            listener,
            socket,
            store,
            gate: Gate::new(platform.accounts),
            info: Info {
                simulated,
                started_at,
            },
            lock,
        })
    }

    /// Answers callers until `stop` completes, then lets calls in progress finish.
    pub async fn serve(self, stop: impl Future<Output = ()>) -> Result<Stopped, Error> {
        let Self {
            listener,
            socket,
            store,
            gate,
            info,
            lock,
        } = self;
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            simulated = info.simulated,
            socket = &*socket.path().to_string_lossy(),
            "The daemon is listening."
        );

        let (tell_server, told) = oneshot::channel::<()>();
        // The gate goes around everything: a service added here is behind it too.
        let server = Server::builder()
            .layer(gate)
            .add_service(DaemonServiceServer::new(info))
            .serve_with_incoming_shutdown(socket::connections(listener), async {
                // An error means the sender is gone, which is a reason to stop as well.
                let _ = told.await;
            });
        tokio::pin!(server);

        let result = tokio::select! {
            result = &mut server => result,
            () = stop => {
                tracing::info!("The daemon is stopping.");
                let _ = tell_server.send(());
                // A client that stays connected does not keep the daemon alive.
                tokio::time::timeout(STOP_GRACE, server).await.unwrap_or(Ok(()))
            }
        };

        drop(socket);
        drop(store);
        result.map_err(|error| Error::failed("go on answering callers", error))?;
        tracing::info!("The daemon has stopped.");
        Ok(Stopped { _lock: lock })
    }
}
