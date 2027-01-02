//! The API server, the reconciler, the runner installer and the shim.

use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use fartlek_api::accounts::v1::accounts_service_server::AccountsServiceServer;
use fartlek_api::daemon::v1::daemon_service_server::DaemonServiceServer;
use fartlek_api::metrics::v1::metrics_service_server::MetricsServiceServer;
use fartlek_api::runners::v1::runners_service_server::RunnersServiceServer;
use fartlek_api::storage::v1::storage_service_server::StorageServiceServer;
use fartlek_core::Invalid;
use fartlek_core::account::{AccountName, UserName};
use fartlek_core::runner::log::Position;
use fartlek_github::Releases;
use fartlek_platform::fake::FakePlatform;
use fartlek_platform::{Platform, ProcessIds};
use fartlek_store::{Heard, Store};
use tokio::net::UnixListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::oneshot;
use tonic::transport::Server;

mod access;
mod accounts;
mod adding;
mod adding_linux;
mod api;
mod draining;
mod error;
mod files;
mod findings;
mod follow;
mod given;
mod history;
mod hub;
pub mod images;
pub mod keeper;
pub mod leaving;
mod linux;
mod listening;
mod log;
mod log_files;
mod logs;
mod machine;
mod managed;
mod metrics;
mod operations;
pub mod packages;
mod pretend;
mod pretend_run;
mod pretend_runner;
mod problem;
mod programs;
mod removing;
mod runner_files;
mod runners;
mod running;
mod shim;
mod simulation;
mod socket;
pub mod storage;

pub use access::Caller;
pub use error::Error;
pub use log::LogFormat;
pub use machine::{run as run_machines, run_one as run_one_machine};
pub use pretend_run::run as run_pretend_runner;
pub use shim::{NotStarted, run as run_shim};

use access::Gate;
use accounts::{Accounts, Adoption};
use adding::Adder;
use adding_linux::LinuxAdder;
use api::Api;
use files::Lock;
use findings::Findings;
use hub::Hub;
use images::Images;
use linux::Linux;
use log_files::LogFiles;
use managed::ManagedAccounts;
use metrics::Metrics;
use operations::Operations;
use packages::Packages;
use removing::Remover;
use runners::Runners;
use running::Services;
use simulation::Simulation;
use socket::SocketFile;
use storage::Storage;

/// How long calls in progress get to finish once the daemon is told to stop.
const STOP_GRACE: Duration = Duration::from_secs(5);

/// Which machine the daemon manages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// This one.
    Real,
    /// A pretend one, kept under one directory (DMN-4).
    Simulated {
        dir: PathBuf,
        /// Whether a new machine starts without the accounts and runners that are there to be
        /// looked at.
        empty: bool,
    },
}

/// Runs the daemon in the foreground until SIGTERM or SIGINT (DMN-1). What went wrong, if
/// anything did, is in the log.
///
/// `ready` is called with the daemon's socket once callers can connect to it.
pub fn run(mode: Mode, format: LogFormat, ready: impl FnOnce(&Path)) -> ExitCode {
    log::start(format);
    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| Error::failed("start the daemon", error))
        .and_then(|runtime| {
            let stopped = runtime.block_on(run_until_signalled(mode, ready))?;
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

async fn run_until_signalled(mode: Mode, ready: impl FnOnce(&Path)) -> Result<Stopped, Error> {
    // Before anything is created, so that a signal during the start is not lost.
    let stop = stop_signal().map_err(|error| Error::failed("listen for signals", error))?;
    let (daemon, empty) = match mode {
        Mode::Real => (Daemon::start(fartlek_platform::native(), None).await?, true),
        Mode::Simulated { dir, empty } => {
            let fake = FakePlatform::new(&dir)?;
            for user in fartlek_core::pretend::USERS {
                fake.add_user(user);
            }
            fake.add_person_running_this();
            fake.run_services()?;
            (Daemon::start(fake.platform(), Some(fake)).await?, empty)
        }
    };
    if !empty {
        daemon.add_pretend_runners().await?;
    }
    ready(daemon.socket.path());
    daemon.serve(stop).await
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
    operations: Operations,
    accounts: Accounts,
    managed: ManagedAccounts,
    runners: Runners,
    adder: Adder,
    linux_adder: LinuxAdder,
    linux: Linux,
    remover: Remover,
    services: Services,
    processor_cores: u32,
    memory: u64,
    packages: Packages,
    gate: Gate,
    started_at: SystemTime,
    /// Only in simulation mode.
    simulation: Option<Simulation>,
    storage: storage::Service,
    metrics: Metrics,
    /// Last, so that it is let go of last: the next daemon may start once it is free.
    lock: Lock,
}

/// A daemon that has stopped answering. No other can start until this is dropped (DMN-5).
pub struct Stopped {
    _lock: Lock,
}

impl Daemon {
    /// Prepares the daemon's files, makes sure it is the only one, and opens its socket.
    ///
    /// `pretend` is the machine behind the platform, if that is a pretend one. It makes the
    /// daemon a simulated one.
    pub async fn start(platform: Platform, pretend: Option<FakePlatform>) -> Result<Self, Error> {
        if pretend.is_none() && !ProcessIds::current().is_root() {
            return Err(Error::NotRoot);
        }
        let started_at = SystemTime::now();
        let paths = platform.layout.paths()?;
        // Before anything that can fail, because a daemon that never gets further is started again and
        // again.
        let log = LogFiles::of(&paths);
        log.look();
        files::prepare_directories(&paths)?;
        let lock = Lock::take(&paths.state_dir)?;
        let store = Store::open(&paths.state_dir).await?;
        let control_group = platform.accounts.control_group().await?;
        let simulation = match pretend {
            Some(machine) => Some(Simulation::start(machine, &paths, control_group.gid).await?),
            None => None,
        };
        // A simulated daemon asks the fake GitHub, and never the real one.
        let releases = match &simulation {
            Some(simulation) => simulation.releases(),
            None => Releases::github_com(),
        };
        let releases = releases.map_err(|error| Error::failed("prepare to ask GitHub", error))?;
        let machine = platform.hardware.kind()?;
        let processor_cores = platform.hardware.cores()?;
        let memory = platform.hardware.memory()?;
        // Before anything looks for what is in it.
        let default = paths.default_storage_root();
        let storage = Storage::open(&store, &platform.volumes, &default).await?;
        let real = match &simulation {
            Some(_) => None,
            None => {
                let releases = Releases::github_com();
                let releases =
                    releases.map_err(|error| Error::failed("prepare to ask GitHub", error))?;
                let keeper = keeper::Place::new(&paths.state_dir);
                Some((keeper, Images::new(releases, storage.clone())))
            }
        };
        let packages = Packages::new(releases, machine, storage.clone());
        let (listener, socket) = socket::listen(&paths.socket, control_group.gid).await?;
        let hub = Hub::new(store.accounts().await?, store.runners().await?);
        storage.announce_to(&hub);
        let runners = Runners::new(store.clone(), hub.clone());
        let program = std::env::current_exe()
            .map_err(|error| Error::failed("find the program that is running", error))?;
        let linux = Linux::new(
            platform.clone(),
            hub.clone(),
            storage.clone(),
            real,
            paths.services(),
        );
        let services = Services::new(
            runners.clone(),
            platform.clone(),
            machine,
            storage.clone(),
            linux.clone(),
            program,
            paths.services(),
        );
        let adder = Adder::new(
            runners.clone(),
            platform.clone(),
            packages.clone(),
            services.clone(),
            storage.clone(),
        );
        let managed = ManagedAccounts::new(
            store.clone(),
            hub.clone(),
            platform.clone(),
            storage.clone(),
        );
        let remover = Remover::new(
            runners.clone(),
            platform.clone(),
            services.clone(),
            managed.clone(),
            linux.clone(),
        );
        let linux_adder = LinuxAdder {
            runners: runners.clone(),
            platform: platform.clone(),
            packages: packages.clone(),
            services: services.clone(),
            storage: storage.clone(),
            managed: managed.clone(),
            linux: linux.clone(),
        };
        let storage = storage::Service {
            storage,
            store: store.clone(),
            platform: platform.clone(),
            hub: hub.clone(),
        };
        let mut kinds = adder.kinds();
        kinds.extend(linux_adder.kinds());
        kinds.extend(managed.kinds());
        kinds.extend(remover.kinds());
        kinds.extend(services.kinds());
        kinds.extend(simulation.iter().flat_map(Simulation::kinds));
        // Last, because it starts to work.
        let operations = Operations::resume(store.clone(), hub, &kinds).await?;
        let source = metrics::Source {
            runners: runners.clone(),
            storage: storage.storage.clone(),
            simulated: simulation.is_some(),
            started_at,
        };
        let metrics = Metrics::start(store.clone(), source).await?;
        metrics.keep_trying(&operations);
        let users = platform.accounts.clone();
        let accounts = Accounts::new(users, store, &operations);
        accounts.look().await;
        accounts.keep_looking(&operations);
        services.keep_looking(&operations);
        services.keep_looking_at_storage(&operations);
        services.listener().keep_listening(&operations);
        linux.keep_looking(&operations);
        linux.keep_sharing(&operations);
        history::keep_deleting(runners.store(), &operations).await;
        log.keep_looking(&operations);
        Ok(Self {
            listener,
            socket,
            operations,
            accounts,
            managed,
            runners,
            adder,
            linux_adder,
            linux,
            remover,
            services,
            processor_cores,
            memory,
            packages,
            gate: Gate::new(platform.accounts),
            started_at,
            simulation,
            storage,
            metrics,
            lock,
        })
    }

    /// Gives a machine that is new some runners to look at, and the accounts they run as.
    async fn add_pretend_runners(&self) -> Result<(), Error> {
        if self.runners.store().was_created() {
            let wrong = |invalid: Invalid| Error::failed("pretend", invalid.why);
            for user in fartlek_core::pretend::USERS {
                let adoption = Adoption {
                    name: AccountName::parse_new(user).map_err(wrong)?,
                    user: UserName::parse(user).map_err(wrong)?,
                    allow_administrator: false,
                    path: None,
                    dry_run: false,
                };
                let adopted = self.accounts.adopt(adoption).await;
                adopted.map_err(|problem| {
                    let status = problem.status("make a pretend account");
                    Error::failed("pretend", status.message())
                })?;
            }
            let runners = fartlek_core::pretend::runners(SystemTime::now()).map_err(wrong)?;
            for runner in runners {
                self.runners.record(runner).await?;
            }
            let jobs = fartlek_core::pretend::jobs(SystemTime::now()).map_err(wrong)?;
            for (name, jobs) in jobs {
                let (running, ended) = jobs.into_iter().partition(|job| job.ended.is_none());
                let running: Vec<_> = running;
                let heard = Heard {
                    position: Position::beginning_of(1),
                    job: running.into_iter().next(),
                };
                self.runners.hear(&name, |_| {}, ended, heard).await?;
            }
        }
        Ok(())
    }

    /// Where the daemon gets GitHub's runner from.
    pub fn packages(&self) -> &Packages {
        &self.packages
    }

    /// Answers callers until `stop` completes, then lets calls in progress finish.
    pub async fn serve(self, stop: impl Future<Output = ()>) -> Result<Stopped, Error> {
        let Self {
            listener,
            socket,
            operations,
            accounts,
            managed,
            runners,
            adder,
            linux_adder,
            linux,
            remover,
            services,
            processor_cores,
            memory,
            packages: _,
            gate,
            started_at,
            simulation,
            storage,
            metrics,
            lock,
        } = self;
        let simulated = simulation.is_some();
        tracing::info!(
            version = env!("CARGO_PKG_VERSION"),
            simulated,
            socket = &*socket.path().to_string_lossy(),
            "The daemon is listening."
        );

        let findings = Findings::new(
            accounts.users(),
            operations.hub().clone(),
            storage.checks(),
            linux.clone(),
            metrics.clone(),
            runners.store().clone(),
        );
        let (tell_server, told) = oneshot::channel::<()>();
        // The gate goes around everything: a service added here is behind it too.
        let server = Server::builder()
            .layer(gate)
            .add_service(DaemonServiceServer::new(Api {
                simulated,
                started_at,
                processor_cores,
                memory,
                findings: Arc::new(findings),
                hub: operations.hub().clone(),
            }))
            .add_service(AccountsServiceServer::new(accounts::Service {
                accounts: accounts.clone(),
                managed,
                operations: operations.clone(),
            }))
            .add_service(StorageServiceServer::new(storage))
            .add_service(MetricsServiceServer::new(metrics::Service(metrics.clone())))
            .add_service(RunnersServiceServer::new(runners::Service {
                runners: runners.clone(),
                adder,
                linux_adder,
                linux,
                remover,
                services: services.clone(),
                operations: operations.clone(),
            }))
            .add_optional_service(simulation.map(|simulation| {
                simulation.serve(operations.clone(), accounts, runners, services)
            }))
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
                // Ends the calls that would go on for ever.
                operations.begin_to_stop();
                // A client that stays connected does not keep the daemon alive.
                tokio::time::timeout(STOP_GRACE, server).await.unwrap_or(Ok(()))
            }
        };

        drop(socket);
        metrics.stop().await;
        operations.stop().await;
        result.map_err(|error| Error::failed("go on answering callers", error))?;
        tracing::info!("The daemon has stopped.");
        Ok(Stopped { _lock: lock })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fartlek_api::runners::v1::ListRunnersRequest;
    use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
    use fartlek_api::simulation::v1::simulation_service_client::SimulationServiceClient;
    use fartlek_api::simulation::v1::{
        AddPretendRunnerRequest, GetFakeGithubRequest, SetPretendUserRequest,
        StartPretendOperationRequest,
    };

    /// Only root can start a daemon that is not simulated. For anyone else this one is
    /// simulated without what a simulated daemon has more of.
    #[tokio::test]
    async fn dmn_4_a_daemon_that_is_not_simulated_cannot_be_asked_to_pretend() {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakePlatform::new(dir.path()).unwrap();
        fake.add_person_running_this();
        let real = ProcessIds::current().is_root();
        let mut daemon = Daemon::start(fake.platform(), (!real).then(|| fake.clone()))
            .await
            .unwrap();
        assert_eq!(daemon.simulation.is_none(), real);
        daemon.simulation = None;
        let (stop, stopped) = oneshot::channel::<()>();
        let daemon = tokio::spawn(daemon.serve(async {
            let _ = stopped.await;
        }));

        let socket = dir.path().join("daemon.sock");
        let channel = fartlek_api::connect(&socket).await.unwrap();
        let mut client = SimulationServiceClient::new(channel.clone());
        let refused = client.get_fake_github(GetFakeGithubRequest {}).await;
        assert_eq!(refused.unwrap_err().code(), tonic::Code::Unimplemented);
        assert!(!dir.path().join("github.sock").exists());
        let request = StartPretendOperationRequest {
            name: "a".to_owned(),
            ..Default::default()
        };
        let refused = client.start_pretend_operation(request).await.unwrap_err();

        assert_eq!(refused.code(), tonic::Code::Unimplemented);
        // Nor can it be given the record of a runner that nothing would ever install.
        let request = AddPretendRunnerRequest::default();
        let refused = client.add_pretend_runner(request).await.unwrap_err();
        assert_eq!(refused.code(), tonic::Code::Unimplemented);
        // Nor can its users be changed.
        let refused = client
            .set_pretend_user(SetPretendUserRequest::default())
            .await;
        assert_eq!(refused.unwrap_err().code(), tonic::Code::Unimplemented);
        let mut runners = RunnersServiceClient::new(channel);
        let listed = runners.list_runners(ListRunnersRequest {}).await.unwrap();
        assert_eq!(listed.into_inner().runners, []);
        stop.send(()).unwrap();
        daemon.await.unwrap().unwrap();
    }
}
