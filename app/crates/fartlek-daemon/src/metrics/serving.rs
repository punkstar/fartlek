//! Answering whoever fetches the page (MET-10, MET-12, MET-13).
//!
//! Anybody can connect, a job on this machine among them. Nothing of a request is used but its method, its
//! path and its `Host`, and a connection is for one request and a limited time.

use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use fartlek_core::metrics::Listen;
use http::header::{ALLOW, CONTENT_TYPE, HOST};
use http::{HeaderValue, Method, Request, Response, StatusCode};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

/// How long a connection gets, from its beginning to its end.
pub const PATIENCE: Duration = Duration::from_secs(10);

/// How many connections there can be.
pub const AT_ONCE: usize = 16;

/// The most that is read of a request line and headers, in bytes.
const LARGEST_HEAD: usize = 8 * 1024;

/// How long to wait when the system has no connection to give, such as when it has no more files to open.
/// Without this, asking again and again would keep a processor busy.
const PAUSE: Duration = Duration::from_millis(500);

/// What Prometheus's text format calls itself.
const TEXT_FORMAT: &str = "text/plain; version=0.0.4; charset=utf-8";

/// Answers until it is dropped, and every connection with it.
pub async fn serve(
    listener: TcpListener,
    listen: Listen,
    page: impl Fn() -> String + Clone + Send + Sync + 'static,
) {
    let places = Arc::new(Semaphore::new(AT_ONCE));
    let mut connections = JoinSet::new();
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            tokio::time::sleep(PAUSE).await;
            continue;
        };
        while connections.try_join_next().is_some() {}
        // Without a place, the connection is closed here.
        let Ok(place) = places.clone().try_acquire_owned() else {
            continue;
        };
        let page = page.clone();
        connections.spawn(async move {
            // Whoever does not read the answer, or sends nonsense, is nobody to tell about it.
            let _ = tokio::time::timeout(PATIENCE, answer_one(stream, listen, page)).await;
            drop(place);
        });
    }
}

async fn answer_one(
    stream: TcpStream,
    listen: Listen,
    page: impl Fn() -> String,
) -> hyper::Result<()> {
    let service = service_fn(|request| {
        let response = answer(&request, listen, &page);
        async move { Ok::<_, Infallible>(response) }
    });
    http1::Builder::new()
        .keep_alive(false)
        .max_buf_size(LARGEST_HEAD)
        .serve_connection(TokioIo::new(stream), service)
        .await
}

fn answer<B>(request: &Request<B>, listen: Listen, page: impl Fn() -> String) -> Response<String> {
    let host = request.headers().get(HOST);
    let host = host.and_then(|host| host.to_str().ok());
    let (status, body) = if !listen.answers_to(host) {
        let why = "Ask for this page by this machine's own address, such as 127.0.0.1.\n";
        (StatusCode::FORBIDDEN, why.to_owned())
    } else if request.uri().path() != "/metrics" {
        let why = "There is nothing here. Fartlek's metrics are at /metrics.\n";
        (StatusCode::NOT_FOUND, why.to_owned())
    } else if request.method() != Method::GET {
        let why = "This page can only be read, with GET.\n";
        (StatusCode::METHOD_NOT_ALLOWED, why.to_owned())
    } else {
        (StatusCode::OK, page())
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(TEXT_FORMAT));
    if status == StatusCode::METHOD_NOT_ALLOWED {
        headers.insert(ALLOW, HeaderValue::from_static("GET"));
    }
    response
}
