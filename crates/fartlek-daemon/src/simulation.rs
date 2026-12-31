//! What only a simulated daemon has (D-011): a fake GitHub, operations that pretend to work,
//! and the service that clients reach both through.
//!
//! The daemon itself never talks to GitHub for anyone (D-007), and neither does this. It only
//! runs the fake one, on a socket beside its own, and says where that is. A daemon that
//! manages a real machine has no [`Simulation`], and so none of this.

use std::path::Path;
use std::time::{Duration, SystemTime};

use fartlek_api::runners::v1::RunnerState;
use fartlek_api::simulation::v1 as api;
use fartlek_api::simulation::v1::simulation_service_server::{
    SimulationService, SimulationServiceServer,
};
use fartlek_core::account::UserName;
use fartlek_core::finding::desktops::SignIn;
use fartlek_core::pretend::{Order, github_call, github_slowness, runner_status, unknown_target};
use fartlek_core::runner::{Runner, RunnerName};
use fartlek_core::storage::{Access, StorageRoot, Volume};
use fartlek_core::{Invalid, Target};
use fartlek_github::Releases;
use fartlek_github::fake::{Call, FakeGitHub, Fault};
use fartlek_platform::fake::{Condition, FakePlatform, Pace};
use fartlek_platform::{Paths, ServiceName, User};
use tokio::net::UnixListener;
use tokio::task::AbortHandle;
use tonic::{Request, Response, Status};

use crate::Error;
use crate::accounts::Accounts;
use crate::api::requested_by;
use crate::operations::{Kinds, Operations, Taken};
use crate::pretend::Pretender;
use crate::pretend_run;
use crate::pretend_runner;
use crate::problem::Problem;
use crate::runners::{self, Runners};
use crate::running::{Services, subject};
use crate::socket::{self, SocketFile};

/// The parts of a simulation, before they answer anyone.
pub struct Simulation {
    machine: FakePlatform,
    pretender: Pretender,
    github: FakeGitHub,
    listener: UnixListener,
    github_socket: SocketFile,
}

impl Simulation {
    /// Opens the fake GitHub's socket, and puts the programs on the machine that install a
    /// pretend runner. The caller holds the daemon's lock.
    pub async fn start(
        machine: FakePlatform,
        paths: &Paths,
        control_gid: u32,
    ) -> Result<Self, Error> {
        let socket = paths.socket.with_file_name("github.sock");
        let (listener, github_socket) = socket::listen(&socket, control_gid).await?;
        let github = FakeGitHub::default();
        let program = std::env::current_exe()
            .map_err(|error| Error::failed("find the program that is running", error))?;
        pretend_runner::install(&machine, &github, &program);
        Ok(Self {
            machine,
            pretender: Pretender::new(&paths.state_dir),
            github,
            listener,
            github_socket,
        })
    }

    pub fn kinds(&self) -> Kinds {
        self.pretender.kinds()
    }

    /// The fake GitHub's releases. It answers once this is served.
    pub fn releases(&self) -> fartlek_github::Result<Releases> {
        Releases::fake(self.github_socket.path())
    }

    /// Starts the fake GitHub, which goes on for as long as the service exists.
    pub fn serve(
        self,
        operations: Operations,
        accounts: Accounts,
        runners: Runners,
        services: Services,
    ) -> SimulationServiceServer<impl SimulationService> {
        let serving = tokio::spawn(self.github.clone().serve(self.listener));
        SimulationServiceServer::new(Service {
            machine: self.machine,
            pretender: self.pretender,
            operations,
            accounts,
            runners,
            services,
            github: self.github,
            github_socket: self.github_socket,
            _serving: AbortOnDrop(serving.abort_handle()),
        })
    }
}

struct AbortOnDrop(AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Service {
    machine: FakePlatform,
    pretender: Pretender,
    operations: Operations,
    accounts: Accounts,
    runners: Runners,
    services: Services,
    github: FakeGitHub,
    github_socket: SocketFile,
    _serving: AbortOnDrop,
}

#[tonic::async_trait]
impl SimulationService for Service {
    async fn start_pretend_operation(
        &self,
        request: Request<api::StartPretendOperationRequest>,
    ) -> Result<Response<api::StartPretendOperationResponse>, Status> {
        let started = async {
            let requested_by = requested_by(&request)?;
            let request = request.into_inner();
            self.pretender
                .start(&self.operations, requested_by, request)
                .await
        };
        let operation_id = started
            .await
            .map_err(|problem: Problem| problem.status("start a pretend operation"))?;
        Ok(Response::new(api::StartPretendOperationResponse {
            operation_id,
        }))
    }

    async fn add_pretend_runner(
        &self,
        request: Request<api::AddPretendRunnerRequest>,
    ) -> Result<Response<api::AddPretendRunnerResponse>, Status> {
        let added = async {
            let requested_by = requested_by(&request)?;
            let runner = runner(request.into_inner())?;
            self.runners.add(runner, requested_by).await
        };
        let runner = added
            .await
            .map_err(|problem: Problem| problem.status("add a pretend runner"))?;
        Ok(Response::new(api::AddPretendRunnerResponse {
            runner: Some(runners::to_api(&runner)),
        }))
    }

    async fn set_pretend_user(
        &self,
        request: Request<api::SetPretendUserRequest>,
    ) -> Result<Response<api::SetPretendUserResponse>, Status> {
        let request = request.into_inner();
        let name = user_name(&request.name, "change a pretend user")?;
        let mut users = self.machine.users().into_iter();
        let user = users.find(|user| user.name == name.as_str());
        let user = user.unwrap_or_else(|| self.machine.add_user(name.as_str()));
        self.machine.put_user(User {
            administrator: request.administrator,
            in_control_group: request.in_control_group,
            ..user
        });
        self.look().await;
        Ok(Response::new(api::SetPretendUserResponse {}))
    }

    async fn remove_pretend_user(
        &self,
        request: Request<api::RemovePretendUserRequest>,
    ) -> Result<Response<api::RemovePretendUserResponse>, Status> {
        let name = user_name(&request.into_inner().name, "remove a pretend user")?;
        self.machine.remove_user(name.as_str());
        self.look().await;
        Ok(Response::new(api::RemovePretendUserResponse {}))
    }

    async fn set_pretend_session(
        &self,
        request: Request<api::SetPretendSessionRequest>,
    ) -> Result<Response<api::SetPretendSessionResponse>, Status> {
        let request = request.into_inner();
        let name = user_name(&request.name, "sign a pretend user in or out")?;
        let mut users = self.machine.users().into_iter();
        let user = users.find(|user| user.name == name.as_str());
        let user = user.ok_or_else(|| {
            let invalid = Invalid {
                field: "name",
                why: format!("the pretend machine has no user {name}"),
                next:
                    "Give the name of a user that an account has. `fartlek account ls` lists them."
                        .to_owned(),
            };
            Problem::from(invalid).status("sign a pretend user in or out")
        })?;
        self.machine.set_signed_in(user.uid, request.signed_in);
        self.look().await;
        Ok(Response::new(api::SetPretendSessionResponse {}))
    }

    async fn set_pretend_desktop_rules(
        &self,
        request: Request<api::SetPretendDesktopRulesRequest>,
    ) -> Result<Response<api::SetPretendDesktopRulesResponse>, Status> {
        let request = request.into_inner();
        self.machine
            .set_asks_before_ui_tests(request.asks_before_ui_tests);
        self.machine
            .set_after_a_restart(match request.automatic_login {
                _ if request.file_vault => SignIn::RuledOutByFileVault,
                nobody if nobody.is_empty() => SignIn::ByHand,
                user => SignIn::Automatic(user),
            });
        Ok(Response::new(api::SetPretendDesktopRulesResponse {}))
    }

    async fn remove_pretend_service(
        &self,
        request: Request<api::RemovePretendServiceRequest>,
    ) -> Result<Response<api::RemovePretendServiceResponse>, Status> {
        let removed = self.remove_service(&request.into_inner().name).await;
        removed.map_err(|problem| problem.status("remove a pretend runner's service"))?;
        Ok(Response::new(api::RemovePretendServiceResponse {}))
    }

    async fn tell_pretend_runner(
        &self,
        request: Request<api::TellPretendRunnerRequest>,
    ) -> Result<Response<api::TellPretendRunnerResponse>, Status> {
        let request = request.into_inner();
        let told = async {
            let order = order(request.order)?;
            let runner = self.runners.hub().runner(&request.name);
            let runner = runner.ok_or(Problem::NoSuchRunner)?;
            let dir = self.services.directory(runner.name());
            pretend_run::tell(&dir, &order)
                .await
                .map_err(|error| Problem::NotReady {
                    why: error.to_string(),
                    next: "Start it first.".to_owned(),
                })
        };
        told.await
            .map_err(|problem| problem.status("tell a pretend runner what to do"))?;
        Ok(Response::new(api::TellPretendRunnerResponse {}))
    }

    async fn set_pretend_pace(
        &self,
        request: Request<api::SetPretendPaceRequest>,
    ) -> Result<Response<api::SetPretendPaceResponse>, Status> {
        let request = request.into_inner();
        let time = |milliseconds: Option<u32>, usual| {
            milliseconds.map_or(usual, |time| Duration::from_millis(time.into()))
        };
        let usual = Pace::default();
        self.machine.set_pace(Pace {
            restart_after: time(request.restart_after_milliseconds, usual.restart_after),
            stop_grace: time(request.stop_grace_milliseconds, usual.stop_grace),
        });
        Ok(Response::new(api::SetPretendPaceResponse {}))
    }

    async fn set_pretend_volume(
        &self,
        request: Request<api::SetPretendVolumeRequest>,
    ) -> Result<Response<api::SetPretendVolumeResponse>, Status> {
        let volume = request.into_inner().volume.unwrap_or_default();
        let at = StorageRoot::parse(&volume.mounted_at);
        let at = at.map_err(|invalid| Problem::from(invalid).status("change a pretend volume"))?;
        self.machine.put_volume(Volume {
            id: volume.id,
            mounted_at: at.path().to_owned(),
            filesystem: volume.filesystem,
            is_network: volume.is_network,
            ignores_ownership: volume.ignores_ownership,
        });
        Ok(Response::new(api::SetPretendVolumeResponse {}))
    }

    async fn set_pretend_volume_condition(
        &self,
        request: Request<api::SetPretendVolumeConditionRequest>,
    ) -> Result<Response<api::SetPretendVolumeConditionResponse>, Status> {
        let request = request.into_inner();
        let usual = Condition::default();
        let refused = request.refusals.into_iter().map(|refusal| {
            let user = (!refusal.user.is_empty()).then_some(refusal.user);
            let access = match refusal.why.is_empty() {
                true => Access::RefusedByPrivacy,
                false => Access::Refused(refusal.why),
            };
            (user, access)
        });
        self.machine.set_condition(Condition {
            free: request.free_bytes.unwrap_or(usual.free),
            mounts_by_itself: !request.waits_for_sign_in,
            needs_unlocking: request.needs_unlocking,
            refused: refused.collect(),
        });
        for call in Condition::CALLS {
            match request.is_silent {
                true => self.machine.fail_always(call),
                false => self.machine.recover(call),
            }
        }
        Ok(Response::new(api::SetPretendVolumeConditionResponse {}))
    }

    async fn take_pretend_volume_away(
        &self,
        request: Request<api::TakePretendVolumeAwayRequest>,
    ) -> Result<Response<api::TakePretendVolumeAwayResponse>, Status> {
        let moved = self.move_volume(
            request.into_inner().mounted_at,
            FakePlatform::take_volume_away,
        );
        let mounted_at = moved
            .await
            .map_err(|problem| problem.status("unplug the pretend volume"))?;
        Ok(Response::new(api::TakePretendVolumeAwayResponse {
            mounted_at,
        }))
    }

    async fn bring_pretend_volume_back(
        &self,
        request: Request<api::BringPretendVolumeBackRequest>,
    ) -> Result<Response<api::BringPretendVolumeBackResponse>, Status> {
        let moved = self.move_volume(
            request.into_inner().mounted_at,
            FakePlatform::bring_volume_back,
        );
        let mounted_at = moved
            .await
            .map_err(|problem| problem.status("plug the pretend volume in"))?;
        Ok(Response::new(api::BringPretendVolumeBackResponse {
            mounted_at,
        }))
    }

    async fn get_fake_github(
        &self,
        _request: Request<api::GetFakeGithubRequest>,
    ) -> Result<Response<api::GetFakeGithubResponse>, Status> {
        let socket = text(self.github_socket.path())
            .map_err(|problem| problem.status("say where the fake GitHub is"))?;
        Ok(Response::new(api::GetFakeGithubResponse { socket }))
    }

    async fn add_github_runner(
        &self,
        request: Request<api::AddGithubRunnerRequest>,
    ) -> Result<Response<api::AddGithubRunnerResponse>, Status> {
        let request = request.into_inner();
        let added = Target::parse(&request.repository).and_then(|target| {
            let name = RunnerName::parse(&request.name)?;
            let added = self.github.add_runner(&target, name.as_str(), &[]);
            added.ok_or_else(|| unknown_target(&target))
        });
        added.map_err(|invalid| Problem::from(invalid).status("add a runner to GitHub"))?;
        Ok(Response::new(api::AddGithubRunnerResponse {}))
    }

    async fn set_github_fault(
        &self,
        request: Request<api::SetGithubFaultRequest>,
    ) -> Result<Response<api::SetGithubFaultResponse>, Status> {
        let request = request.into_inner();
        let (call, fault) = fault(&request)
            .map_err(|problem| problem.status("change what the fake GitHub does"))?;
        match fault {
            None => self.github.recover(call),
            Some(fault) if request.always || fault == Fault::Hold => {
                self.github.fault_always(call, fault)
            }
            Some(fault) => self.github.fault_next(call, fault),
        }
        Ok(Response::new(api::SetGithubFaultResponse {}))
    }
}

impl Service {
    /// Lets the daemon see at once what it would see at its next look.
    async fn remove_service(&self, name: &str) -> Result<(), Problem> {
        let runner = self.runners.hub().runner(name);
        let runner = runner.ok_or(Problem::NoSuchRunner)?;
        // The daemon must not begin to put it back before it is gone.
        let claim = self.operations.claims();
        let claim = claim.take(&subject(runner.name()), None);
        let claim = claim.map_err(|Taken(holder)| Problem::Busy(holder))?;
        let service: ServiceName = name.parse()?;
        let supervisor = self.machine.platform().supervisor;
        // In a task of its own, because this future is dropped when the caller hangs up.
        let removing = tokio::spawn(async move {
            let _claim = claim;
            supervisor.remove(&service).await
        });
        Ok(removing.await.map_err(|_| Problem::Mistake)??)
    }

    /// Unplugs a volume or plugs it in, and returns where it is mounted.
    async fn move_volume(
        &self,
        mounted_at: String,
        change: fn(&FakePlatform, &Path) -> fartlek_platform::Result<()>,
    ) -> Result<String, Problem> {
        let at = match &*mounted_at {
            "" => self
                .machine
                .mount_point_of(self.services.storage().root().path()),
            given => StorageRoot::parse(given)?.path().to_owned(),
        };
        change(&self.machine, &at).map_err(|error| {
            Problem::from(Invalid {
                field: "mounted_at",
                why: match error {
                    fartlek_platform::Error::Failed { why, .. } => why,
                    error => error.to_string(),
                },
                next: "`fartlek storage status` shows whether the storage root is there."
                    .to_owned(),
            })
        })?;
        self.look().await;
        text(&at)
    }

    async fn look(&self) {
        let accounts = self.accounts.clone();
        let (services, operations) = (self.services.clone(), self.operations.clone());
        // In a task of its own, because this future is dropped when the caller hangs up.
        let looking = tokio::spawn(async move {
            accounts.look().await;
            services.look(&operations).await;
        });
        let _ = looking.await;
    }
}

fn user_name(name: &str, what: &str) -> Result<UserName, Status> {
    UserName::parse(name).map_err(|invalid| Problem::from(invalid).status(what))
}

/// The API carries the path as text. A client could not name the daemon's own socket, which is
/// in the same directory, if this one were anything else.
fn text(path: &Path) -> Result<String, Problem> {
    path.to_str().map(str::to_owned).ok_or(Problem::Mistake)
}

fn runner(request: api::AddPretendRunnerRequest) -> Result<Runner, Problem> {
    let identity = runners::identity(&request.identity.unwrap_or_default())?;
    let settings = runners::settings(&request.settings.unwrap_or_default())?;
    let status = request.status.unwrap_or_default();
    let (state, since) = runner_status(
        &runners::word(status.state().as_str_name(), "RUNNER_STATE_"),
        &match status.state() {
            RunnerState::Failed => {
                runners::word(status.failed_reason().as_str_name(), "FAILED_REASON_")
            }
            _ => runners::word(status.blocked_reason().as_str_name(), "BLOCKED_REASON_"),
        },
        &status.job,
        &status.why,
        // A moment that cannot be written down is as wrong as one that has not come.
        status.since.map(|since| SystemTime::try_from(since).ok()),
        SystemTime::now(),
    )?;
    let registrations = request.registrations;
    let mark = runners::new_mark()?;
    Ok(Runner::new(
        identity,
        mark,
        settings,
        state,
        since,
        registrations,
    ))
}

fn order(order: Option<api::tell_pretend_runner_request::Order>) -> Result<Order, Problem> {
    use api::tell_pretend_runner_request::Order as Asked;
    let invalid = || {
        Invalid {
        field: "order",
        why: "it does not say what the runner is to do".to_owned(),
        next:
            "Give an order. A job and a result are one line of text, a code is at most 255, at most \
               1000000 lines of 1000 characters are printed at once, and what is cached has a plain \
               name."
                .to_owned(),
    }
    };
    let order = match order.ok_or_else(invalid)? {
        Asked::StartJob(name) => Order::StartJob(name),
        Asked::FinishJob(result) => Order::FinishJob(result),
        Asked::End(code) => Order::End(u8::try_from(code).map_err(|_| invalid())?),
        Asked::RefuseToStop(_) => Order::RefuseToStop,
        Asked::PrintEnvironment(_) => Order::PrintEnvironment,
        Asked::Print(bytes) => Order::Print(bytes),
        Asked::LoseRegistration(_) => Order::LoseRegistration,
        Asked::Cache(name) => Order::Cache(name),
        Asked::PrintLines(api::PrintLines { count, length }) => Order::PrintLines { count, length },
    };
    // What the runner would not understand is refused here.
    Ok(Order::parse(&order.line()).ok_or_else(invalid)?)
}

fn fault(request: &api::SetGithubFaultRequest) -> Result<(Call, Option<Fault>), Problem> {
    let name = github_call(&request.call, &Call::ALL.map(Call::name))?;
    let call = Call::ALL.into_iter().find(|call| call.name() == name);
    let call = call.ok_or(Problem::Mistake)?;
    let slowness = Duration::from_millis(request.slow_milliseconds.into());
    let slowness = github_slowness(slowness)?;
    let fault = match request.fault() {
        api::GithubFault::Unspecified => None,
        api::GithubFault::Refuse => Some(Fault::Refuse),
        api::GithubFault::Slow => Some(Fault::Slow(slowness)),
        api::GithubFault::Fail => Some(Fault::Fail),
        api::GithubFault::LackScope => Some(Fault::LackScope),
        api::GithubFault::NeedSingleSignOn => Some(Fault::NeedSingleSignOn),
        api::GithubFault::BadToken => Some(Fault::BadToken),
        api::GithubFault::Hide => Some(Fault::Hide),
        api::GithubFault::Hold => Some(Fault::Hold),
        api::GithubFault::Unprocessable => Some(Fault::Unprocessable),
        api::GithubFault::RateLimit => Some(Fault::RateLimit(Duration::from_secs(3600))),
    };
    Ok((call, fault))
}
