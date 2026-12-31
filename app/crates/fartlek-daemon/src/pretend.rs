//! An operation that only pretends to work (D-011).
//!
//! Only a simulated daemon can run it. [`Pretender`] is made in one place, for a simulated
//! daemon, and both ways in go through it: the service in `simulation.rs`, which a real daemon
//! does not serve, and the kind that a restarted daemon goes on with, which a real daemon
//! does not know.

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use fartlek_api::simulation::v1 as api;
use fartlek_core::Secret;
use fartlek_core::operation::{Failure, Plan, Reason, RequestedBy, StepPlan, Subject, SubjectKind};
use fartlek_core::pretend::{LAST_WITH_SECRET, Moment, PretendRequest, STEPS};
use serde::{Deserialize, Serialize};

use crate::operations::{Kinds, Operations, Work};
use crate::problem::Problem;

const KIND: &str = "pretend";

/// Where a simulated daemon keeps what pretend operations do.
#[derive(Clone)]
pub struct Pretender {
    dir: PathBuf,
}

impl Pretender {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            dir: state_dir.join("pretend"),
        }
    }

    pub fn kinds(&self) -> Kinds {
        let this = self.clone();
        let restore = move |request: &str| {
            let stored: Stored = serde_json::from_str(request).ok()?;
            Some(Arc::new(this.work(stored)) as Arc<dyn Work>)
        };
        Kinds::from([(KIND, Box::new(restore) as _)])
    }

    /// Starts one, if the request is valid.
    pub async fn start(
        &self,
        operations: &Operations,
        requested_by: RequestedBy,
        request: api::StartPretendOperationRequest,
    ) -> Result<u64, Problem> {
        let hold = request.hold.as_ref();
        let hold = hold.map(|hold| (hold.step.as_str(), moment(hold.moment())));
        let valid = PretendRequest::new(
            &request.name,
            Duration::from_millis(request.step_milliseconds.into()),
            &request.fail_at,
            hold,
        )?;
        let secret = request.secret.and_then(|secret| Secret::new(secret.value));
        let work = self.work(Stored::new(&valid, secret.is_some()));
        operations.start(Arc::new(work), secret, requested_by).await
    }

    fn work(&self, request: Stored) -> Pretend {
        Pretend {
            dir: self.dir.join(&request.name),
            request,
        }
    }
}

fn moment(moment: api::Moment) -> Option<Moment> {
    match moment {
        api::Moment::Unspecified => None,
        api::Moment::Before => Some(Moment::Before),
        api::Moment::After => Some(Moment::After),
        api::Moment::BeforeUndo => Some(Moment::BeforeUndo),
        api::Moment::AfterUndo => Some(Moment::AfterUndo),
    }
}

/// The request, as it is stored with the operation. A [`Secret`] would not compile here.
#[derive(Serialize, Deserialize)]
struct Stored {
    name: String,
    step_milliseconds: u64,
    fail_at: Option<String>,
    /// The file that says that the operation has waited, and so does not wait again.
    hold: Option<String>,
    /// Whether it was given a secret. Not which.
    with_secret: bool,
}

impl Stored {
    fn new(request: &PretendRequest, with_secret: bool) -> Self {
        Self {
            name: request.name.clone(),
            step_milliseconds: request.step_time.as_millis() as u64,
            fail_at: request.fail_at.map(str::to_owned),
            hold: request.hold.map(|hold| held_file(hold.step, hold.moment)),
            with_secret,
        }
    }
}

fn held_file(step: &str, moment: Moment) -> String {
    let moment = match moment {
        Moment::Before => "before",
        Moment::After => "after",
        Moment::BeforeUndo => "before-undoing",
        Moment::AfterUndo => "after-undoing",
    };
    format!("held-{moment}-{step}")
}

/// Its effect is one file for each step, called `done-<step>`.
struct Pretend {
    dir: PathBuf,
    request: Stored,
}

impl Pretend {
    /// Stops here for ever, the first time it gets here, if the request says so. Everything
    /// else about the daemon goes on.
    async fn maybe_hold(&self, step: &str, moment: Moment) -> io::Result<()> {
        let file = held_file(step, moment);
        if self.request.hold.as_ref() == Some(&file) && !self.dir.join(&file).exists() {
            fs::write(self.dir.join(file), "")?;
            std::future::pending::<()>().await;
        }
        Ok(())
    }

    async fn do_step(&self, step: &str) -> io::Result<()> {
        let mut private = fs::DirBuilder::new();
        private.recursive(true).mode(0o700).create(&self.dir)?;
        self.maybe_hold(step, Moment::Before).await?;
        tokio::time::sleep(Duration::from_millis(self.request.step_milliseconds)).await;
        // It looks first, and it would notice if it did the same thing twice.
        let done = self.dir.join(format!("done-{step}"));
        if !done.exists() {
            fs::File::create_new(done)?;
        }
        self.maybe_hold(step, Moment::After).await
    }

    async fn undo_step(&self, step: &str) -> io::Result<()> {
        self.maybe_hold(step, Moment::BeforeUndo).await?;
        let done = self.dir.join(format!("done-{step}"));
        if done.exists() {
            fs::remove_file(done)?;
        }
        self.maybe_hold(step, Moment::AfterUndo).await
    }
}

fn failure(why: String) -> Failure {
    Failure {
        reason: Reason::StepFailed,
        why,
        next: "Start another one that does not.".to_owned(),
    }
}

#[tonic::async_trait]
impl Work for Pretend {
    fn plan(&self) -> Plan {
        let last_with_secret = STEPS.iter().position(|step| *step == LAST_WITH_SECRET);
        let step = |(position, name): (usize, &'static str)| StepPlan {
            name,
            title: match name {
                "prepare" => "Prepare the pretend files",
                "register" => "Register with nobody",
                "configure" => "Configure nothing",
                _ => "Finish pretending",
            }
            .to_owned(),
            needs_secret: self.request.with_secret && Some(position) <= last_with_secret,
            can_undo: true,
            settles: false,
        };
        Plan {
            kind: KIND,
            // It holds only text and numbers, which always become JSON.
            request: serde_json::to_string(&self.request).unwrap_or_default(),
            what: format!("pretend to change {}", self.request.name),
            subject: Subject {
                kind: SubjectKind::Pretend,
                name: self.request.name.clone(),
            },
            steps: STEPS.into_iter().enumerate().map(step).collect(),
        }
    }

    async fn run(&self, step: &str, secret: Option<&Secret>) -> Result<(), Failure> {
        let done = self.do_step(step).await;
        done.map_err(|error| failure(format!("the step {step} could not write: {error}")))?;
        if self.request.fail_at.as_deref() == Some(step) {
            // As careless as a real program may be with what it was given.
            let given = secret.map(|secret| format!(" (it was given {})", secret.expose()));
            let given = given.unwrap_or_default();
            return Err(failure(format!("the step {step} was told to fail{given}")));
        }
        Ok(())
    }

    async fn undo(&self, step: &str, _because: &Failure) -> Result<(), String> {
        self.undo_step(step)
            .await
            .map_err(|error| error.to_string())
    }
}
