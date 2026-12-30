//! The client against the fake GitHub, over a real socket.

use std::time::{Duration, Instant};

use fartlek_github::fake::{Call, FakeGitHub, Fault, PRETEND_LOGIN};
use fartlek_github::{Error, GitHub};
use tempfile::TempDir;
use tokio::net::UnixListener;

/// A fake that is being served, and a client of it.
fn served() -> (TempDir, FakeGitHub, GitHub) {
    let dir = tempfile::tempdir().expect("a directory");
    let socket = dir.path().join("github.sock");
    let fake = FakeGitHub::default();
    let listener = UnixListener::bind(&socket).expect("a socket");
    tokio::spawn(fake.clone().serve(listener));
    let github = GitHub::fake(&socket).expect("a client");
    (dir, fake, github)
}

/// Asks without the client, to say what the client never would.
async fn status(dir: &TempDir, call: &str, token: Option<&str>) -> u16 {
    let (method, path) = call.split_once(' ').expect("a method and a path");
    let socket = dir.path().join("github.sock");
    let http = reqwest::Client::builder().unix_socket(socket);
    let request = http.build().expect("a client").request(
        method.parse().expect("a method"),
        format!("http://github.invalid{path}"),
    );
    let request = match token {
        Some(token) => request.bearer_auth(token),
        None => request,
    };
    request.send().await.expect("an answer").status().as_u16()
}

#[tokio::test]
async fn gh_40_it_says_who_the_token_belongs_to() {
    let (_dir, _fake, github) = served();
    assert_eq!(github.who_am_i().await.unwrap().login, PRETEND_LOGIN);
}

#[tokio::test]
async fn gh_40_it_can_be_told_to_refuse_to_fail_and_to_be_slow() {
    let (_dir, fake, github) = served();
    let refused = Err(Error::Refused { status: 403 });

    fake.fault_next(Call::WhoAmI, Fault::Refuse);
    assert_eq!(github.who_am_i().await, refused);
    assert!(github.who_am_i().await.is_ok(), "only the next one");

    fake.fault_always(Call::WhoAmI, Fault::Refuse);
    assert_eq!(github.who_am_i().await, refused);
    assert_eq!(github.who_am_i().await, refused);
    fake.recover(Call::WhoAmI);
    assert!(github.who_am_i().await.is_ok());

    fake.fault_next(Call::WhoAmI, Fault::Fail);
    let broken = Err(Error::Broken { status: 503 });
    assert_eq!(github.who_am_i().await, broken);

    let time = Duration::from_millis(200);
    fake.fault_next(Call::WhoAmI, Fault::Slow(time));
    let asked = Instant::now();
    assert!(github.who_am_i().await.is_ok());
    assert!(asked.elapsed() >= time);
}

#[tokio::test]
async fn gh_40_every_call_it_names_has_a_route_and_needs_the_pretend_token() {
    let (dir, _fake, _github) = served();
    for call in Call::ALL {
        assert_eq!(status(&dir, call.name(), None).await, 401, "{call:?}");
        let theirs = Some("ghp_somebodys_own");
        assert_eq!(status(&dir, call.name(), theirs).await, 401, "{call:?}");
    }
    assert_eq!(status(&dir, "GET /nothing", None).await, 404);
}

#[tokio::test]
async fn a_fake_that_is_not_there_is_not_looked_for_elsewhere() {
    let dir = tempfile::tempdir().unwrap();
    let github = GitHub::fake(&dir.path().join("github.sock")).unwrap();
    let Err(Error::Failed(why)) = github.who_am_i().await else {
        panic!("something answered");
    };
    assert!(why.contains("No such file"), "{why}");
}
