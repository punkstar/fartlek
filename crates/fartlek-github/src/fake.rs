//! A pretend GitHub that answers from memory (GH-40). Simulation mode and the tests use it.
//!
//! It is served on a Unix domain socket, so it opens no network port.
//!
//! To add a call: add it to [`Call`], and add its route in [`FakeGitHub::router`].

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get};
use axum::{Extension, Json, Router};
use serde::Serialize;
use tokio::net::UnixListener;

/// The only token the fake accepts. It is no secret: it opens nothing.
pub const PRETEND_TOKEN: &str = "pretend-token";

/// Who [`PRETEND_TOKEN`] belongs to.
pub const PRETEND_LOGIN: &str = "pretend-person";

/// The calls it answers, for choosing which one goes wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Call {
    WhoAmI,
}

impl Call {
    pub const ALL: [Self; 1] = [Self::WhoAmI];

    /// Its name, as the GitHub spec writes it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::WhoAmI => "GET /user",
        }
    }
}

/// What goes wrong with a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// It is refused, as when the token lacks a permission.
    Refuse,
    /// It is answered this much later.
    Slow(Duration),
    /// GitHub itself is broken.
    Fail,
}

/// The pretend GitHub. Clones are the same one, so a test keeps one to change things while
/// another is served.
#[derive(Clone, Default)]
pub struct FakeGitHub {
    faults: Arc<Mutex<HashMap<Call, Planned>>>,
}

#[derive(Clone, Copy)]
struct Planned {
    fault: Fault,
    always: bool,
}

/// The login of whoever makes a call.
#[derive(Clone)]
struct Caller(&'static str);

impl FakeGitHub {
    /// Makes the next `call` go wrong. Later ones work.
    pub fn fault_next(&self, call: Call, fault: Fault) {
        let always = false;
        self.faults().insert(call, Planned { fault, always });
    }

    /// Makes every `call` go wrong, until [`recover`](Self::recover).
    pub fn fault_always(&self, call: Call, fault: Fault) {
        let always = true;
        self.faults().insert(call, Planned { fault, always });
    }

    /// Makes `call` work again.
    pub fn recover(&self, call: Call) {
        self.faults().remove(&call);
    }

    /// Answers whoever connects, until it is dropped.
    pub async fn serve(self, listener: UnixListener) -> io::Result<()> {
        axum::serve(listener, self.router()).await
    }

    fn router(&self) -> Router {
        Router::new()
            .route("/user", self.on(Call::WhoAmI, get(who_am_i)))
            .fallback(|| async { refusal(StatusCode::NOT_FOUND, "Not Found") })
    }

    /// Puts what every call has in common in front of one: its planned fault, and knowing who
    /// is calling.
    fn on(&self, call: Call, answer: MethodRouter) -> MethodRouter {
        answer.layer(from_fn_with_state((self.clone(), call), before))
    }

    fn take_fault(&self, call: Call) -> Option<Fault> {
        let mut faults = self.faults();
        let planned = *faults.get(&call)?;
        if !planned.always {
            faults.remove(&call);
        }
        Some(planned.fault)
    }

    fn faults(&self) -> MutexGuard<'_, HashMap<Call, Planned>> {
        self.faults.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn before(
    State((fake, call)): State<(FakeGitHub, Call)>,
    mut request: Request,
    next: Next,
) -> Response {
    match fake.take_fault(call) {
        None => {}
        Some(Fault::Slow(time)) => tokio::time::sleep(time).await,
        Some(Fault::Refuse) => {
            return refusal(
                StatusCode::FORBIDDEN,
                "Resource not accessible by personal access token",
            );
        }
        Some(Fault::Fail) => {
            return refusal(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable");
        }
    }
    let token = request.headers().get(AUTHORIZATION);
    let token = token.and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "));
    if token != Some(PRETEND_TOKEN) {
        return refusal(StatusCode::UNAUTHORIZED, "Bad credentials");
    }
    request.extensions_mut().insert(Caller(PRETEND_LOGIN));
    next.run(request).await
}

#[derive(Serialize)]
struct Refusal {
    message: &'static str,
}

fn refusal(status: StatusCode, message: &'static str) -> Response {
    (status, Json(Refusal { message })).into_response()
}

#[derive(Serialize)]
struct User {
    login: &'static str,
    id: u64,
    r#type: &'static str,
}

async fn who_am_i(Extension(Caller(login)): Extension<Caller>) -> Json<User> {
    Json(User {
        login,
        id: 1,
        r#type: "User",
    })
}
