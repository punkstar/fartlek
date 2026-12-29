//! Who may use the API. Whoever can call it can run code as a runner's account, so this is
//! Fartlek's security boundary.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use fartlek_platform::Accounts;
use tonic::Status;
use tonic::transport::server::UdsConnectInfo;
use tower::{Layer, Service};

/// The person or program that made a call. Every call that is served carries one, in its
/// request's extensions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    pub uid: u32,
    pub name: String,
}

/// Lets a call through only if root or a member of the control group made it (DMN-22).
///
/// It wraps the whole server, not one service, so nothing can be added to the API that it
/// does not cover.
///
/// The caller's user id is read from the socket when the connection is made. Nothing the
/// caller sends can change it. Whether that user is in the control group is looked up again
/// for each call, so someone taken out of the group loses access at once.
#[derive(Clone)]
pub struct Gate {
    accounts: Arc<dyn Accounts>,
}

impl Gate {
    pub fn new(accounts: Arc<dyn Accounts>) -> Self {
        Self { accounts }
    }

    /// Says who is calling, or `None` if they may not. Every doubt is a no.
    async fn admit(&self, uid: Option<u32>) -> Option<Caller> {
        let Some(uid) = uid else {
            tracing::warn!("Refused a caller whose user id could not be read.");
            return None;
        };
        if uid == 0 {
            return Some(Caller {
                uid,
                name: "root".to_owned(),
            });
        }
        match self.accounts.user_by_id(uid).await {
            Ok(Some(user)) if user.uid == uid && user.in_control_group => Some(Caller {
                uid,
                name: user.name,
            }),
            Ok(_) => {
                tracing::warn!(uid, "Refused a caller who is not in the control group.");
                None
            }
            Err(error) => {
                tracing::error!(uid, %error, "Refused a caller who could not be looked up.");
                None
            }
        }
    }
}

impl<S> Layer<S> for Gate {
    type Service = Guarded<S>;

    fn layer(&self, inner: S) -> Guarded<S> {
        Guarded {
            inner,
            gate: self.clone(),
        }
    }
}

#[derive(Clone)]
pub struct Guarded<S> {
    inner: S,
    gate: Gate,
}

impl<S, B, R> Service<http::Request<B>> for Guarded<S>
where
    S: Service<http::Request<B>, Response = http::Response<R>> + Clone + Send + 'static,
    S::Future: Send,
    B: Send + 'static,
    R: Default,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<S::Response, S::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), S::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: http::Request<B>) -> Self::Future {
        // The service that was polled is the one that is ready, so the clone stays behind.
        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);
        let gate = self.gate.clone();
        let uid = request
            .extensions()
            .get::<UdsConnectInfo>()
            .and_then(|connection| connection.peer_cred)
            .map(|peer| peer.uid());
        Box::pin(async move {
            match gate.admit(uid).await {
                Some(caller) => {
                    request.extensions_mut().insert(caller);
                    inner.call(request).await
                }
                // The code and nothing more: no message, version or reason.
                None => Ok(Status::permission_denied("").into_http()),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fartlek_platform::fake::{Call, FakePlatform};
    use std::convert::Infallible;
    use tokio::net::UnixStream;
    use tonic::transport::server::Connected;

    fn machine() -> (tempfile::TempDir, FakePlatform, Gate) {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakePlatform::new(dir.path()).unwrap();
        let gate = Gate::new(fake.platform().accounts);
        (dir, fake, gate)
    }

    #[tokio::test]
    async fn dmn_22_only_root_and_the_control_group_are_let_in() {
        let (_dir, fake, gate) = machine();
        let mut member = fake.add_user("nick");
        member.in_control_group = true;
        fake.put_user(member.clone());
        let mut administrator = fake.add_user("runner");
        administrator.administrator = true;
        fake.put_user(administrator.clone());

        let root = gate.admit(Some(0)).await.unwrap();
        assert_eq!((root.uid, root.name.as_str()), (0, "root"));
        let nick = gate.admit(Some(member.uid)).await.unwrap();
        assert_eq!((nick.uid, nick.name.as_str()), (member.uid, "nick"));

        let nobody_has_this_id = 4_000;
        for refused in [
            Some(administrator.uid),
            Some(nobody_has_this_id),
            Some(u32::MAX),
            None,
        ] {
            assert_eq!(gate.admit(refused).await, None, "{refused:?}");
        }
    }

    #[tokio::test]
    async fn dmn_22_leaving_the_control_group_counts_from_the_next_call() {
        let (_dir, fake, gate) = machine();
        let mut nick = fake.add_user("nick");
        nick.in_control_group = true;
        fake.put_user(nick.clone());
        assert!(gate.admit(Some(nick.uid)).await.is_some());

        nick.in_control_group = false;
        fake.put_user(nick.clone());
        assert_eq!(gate.admit(Some(nick.uid)).await, None);
    }

    #[tokio::test]
    async fn dmn_22_a_caller_who_cannot_be_looked_up_is_refused() {
        let (_dir, fake, gate) = machine();
        let mut nick = fake.add_user("nick");
        nick.in_control_group = true;
        fake.put_user(nick.clone());
        fake.fail_next(Call::UserById);

        assert_eq!(gate.admit(Some(nick.uid)).await, None);
        assert!(gate.admit(Some(nick.uid)).await.is_some());
    }

    /// What a handler sees: the caller's name, or `None` if it was never reached.
    async fn call_through(gate: Gate, peer: Option<&UnixStream>) -> (http::HeaderMap, Vec<Caller>) {
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let handler = {
            let seen = seen.clone();
            tower::service_fn(move |request: http::Request<()>| {
                let caller = request.extensions().get::<Caller>().unwrap().clone();
                seen.lock().unwrap().push(caller);
                async { Ok::<_, Infallible>(http::Response::new(())) }
            })
        };
        let mut request = http::Request::new(());
        // A caller can send any header it likes. None of them says who it is.
        request.headers_mut().insert("uid", 0.into());
        if let Some(peer) = peer {
            request.extensions_mut().insert(peer.connect_info());
        }
        let response = gate.layer(handler).call(request).await.unwrap();
        let seen = seen.lock().unwrap().clone();
        (response.headers().clone(), seen)
    }

    #[tokio::test]
    async fn dmn_23_every_call_that_is_served_carries_its_caller() {
        let (_dir, fake, gate) = machine();
        fake.add_person_running_this();
        let (client, _server) = UnixStream::pair().unwrap();

        let (_, seen) = call_through(gate, Some(&client)).await;

        let me = fartlek_platform::ProcessIds::current().uid;
        let expected = fake.platform().accounts.user_by_id(me).await.unwrap();
        assert_eq!(
            seen,
            [Caller {
                uid: me,
                name: expected.unwrap().name
            }]
        );
    }

    #[tokio::test]
    async fn dmn_22_a_refusal_says_permission_denied_and_nothing_more() {
        let (_dir, _fake, gate) = machine();

        let (headers, seen) = call_through(gate, None).await;

        assert_eq!(seen, [], "the handler was reached");
        let mut names: Vec<_> = headers.keys().map(http::HeaderName::as_str).collect();
        names.sort_unstable();
        assert_eq!(names, ["content-type", "grpc-status"]);
        assert_eq!(headers["grpc-status"], "7");
    }
}
