use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use fartlek_github::fake::{Call, FakeGitHub, Fault};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;

use super::*;

fn pem() -> String {
    let key = KeyPair::generate(KeySize::Rsa2048).expect("a key");
    let der = key.as_der().expect("its bytes");
    let body = BASE64_STANDARD.encode(der.as_ref());
    format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\n")
}

fn runner() -> Registered {
    Registered {
        name: "scan".to_owned(),
        target: "pretend-person/app".to_owned(),
        group: None,
        mark: "fartlek-0123456789abcdef".to_owned(),
        labels: vec!["deep".to_owned()],
        x64: false,
    }
}

fn of(owner: &str, app: &str) -> Connected {
    Connected {
        owner: owner.to_owned(),
        app: app.to_owned(),
    }
}

struct Served {
    _dir: TempDir,
    place: Place,
    github: FakeGitHub,
}

/// A key keeper that runs in this process.
fn served() -> Served {
    let dir = tempfile::tempdir().expect("a directory");
    let place = Place::new(dir.path());
    fs::create_dir_all(place.runners()).expect("a directory");
    fs::create_dir(place.socket_dir()).expect("a directory");
    let github = FakeGitHub::default();
    let socket = dir.path().join("github.sock");
    let listener = UnixListener::bind(&socket).expect("a socket");
    tokio::spawn(github.clone().serve(listener));
    let key = AppKey::from_pem(&pem()).expect("the key");
    let app = App::fake(&socket, "Iv1".to_owned(), key);
    let listener = listen(&place.socket()).expect("a socket");
    let leaving = listen(&place.leaving()).expect("a socket");
    let apps = HashMap::from([("pretend-person".to_owned(), Ok(app))]);
    let serving = Arc::new(Serving::new(apps, place.clone()));
    tokio::spawn(serving.clone().serve(listener, Wish::Registration));
    tokio::spawn(serving.serve(leaving, Wish::Leave));
    Served {
        _dir: dir,
        place,
        github,
    }
}

impl Served {
    async fn ask(&self) -> Answer {
        self.ask_on(self.place.socket()).await
    }

    async fn ask_on(&self, socket: PathBuf) -> Answer {
        let connection = UnixStream::connect(socket).await;
        let mut answer = vec![];
        let mut connection = connection.expect("it listens");
        connection
            .read_to_end(&mut answer)
            .await
            .expect("it is read");
        serde_json::from_slice(&answer).expect("an answer")
    }

    async fn refused(&self) -> String {
        match self.ask().await {
            Answer::Refused(why) => why,
            _ => panic!("it got one"),
        }
    }
}

fn me() -> u32 {
    ProcessIds::current().uid
}

#[tokio::test]
async fn lnx_32_who_asks_decides_what_there_is() {
    let served = served();
    // Another user has a runner, and this one has none.
    served.place.allow(me() + 1, &runner()).expect("a file");
    let why = served.refused().await;
    assert!(why.contains(&format!("id {}", me())), "{why}");
    assert!(served.github.asked().is_empty());

    served.place.allow(me(), &runner()).expect("a file");
    assert!(matches!(served.ask().await, Answer::Registration(_)));
    let target = Target::parse("pretend-person/app").expect("a target");
    let names = served.github.runner_names(&target);
    let suffix = names[0].strip_prefix("scan-").expect("the runner's name");
    assert!(suffix.len() == 8 && suffix.bytes().all(|c| c.is_ascii_hexdigit()));

    served.place.forget(me()).expect("no file");
    served.refused().await;
}

/// A machine goes only if GitHub gave it no job, and nobody else's goes with it.
#[tokio::test]
async fn lnx_9_lnx_32_a_runner_leaves_github_unless_it_has_a_job() {
    let served = served();
    let target = Target::parse("pretend-person/app").expect("a target");
    let leave = || served.ask_on(served.place.leaving());
    assert!(matches!(leave().await, Answer::Refused(_)));

    served.place.allow(me(), &runner()).expect("a file");
    let other = ["fartlek-fedcba9876543210"];
    served.github.add_runner(&target, "other", &other);
    let own = [&*runner().mark];
    served.github.add_runner(&target, "scan-1", &own);
    served.github.give_jobs(&target, true);
    assert!(matches!(leave().await, Answer::Works));
    assert_eq!(served.github.runner_names(&target).len(), 2);
}

#[tokio::test]
async fn lnx_9_only_its_own_registrations_go() {
    let served = served();
    let target = Target::parse("pretend-person/app").expect("a target");
    served.place.allow(me(), &runner()).expect("a file");
    let other = ["fartlek-fedcba9876543210"];
    served.github.add_runner(&target, "other", &other);
    served
        .github
        .add_runner(&target, "scan-1", &[&*runner().mark]);
    let answer = served.ask_on(served.place.leaving()).await;
    assert!(matches!(answer, Answer::Left));
    assert_eq!(served.github.runner_names(&target), ["other"]);
}

#[tokio::test(start_paused = true)]
async fn lnx_33_nobody_gets_them_quickly() {
    let serving = Serving::new(HashMap::new(), Place::new(Path::new("/nowhere")));
    let start = Instant::now();
    serving.turn(1).await.expect("the first at once");
    serving.turn(2).await.expect("another user's too");
    assert_eq!(start.elapsed(), Duration::ZERO);
    serving.turn(1).await.expect("the second later");
    assert!(start.elapsed() >= PAUSE);

    let turn = || serving.turn(3);
    let (a, b, c, d) = tokio::join!(turn(), turn(), turn(), turn());
    assert!(a.is_ok() && b.is_ok() && c.is_ok() && d.is_err());
}

#[tokio::test]
async fn lnx_35_it_says_what_github_said() {
    let served = served();
    served.place.allow(me(), &runner()).expect("a file");
    served.github.fault_always(Call::JitConfig, Fault::Fail);
    let why = served.refused().await;
    assert!(why.contains("GitHub") && !why.ends_with('.'), "{why}");
}

#[tokio::test]
async fn lnx_30_a_wrong_key_is_refused_and_nothing_is_there_to_remove() {
    let dir = tempfile::tempdir().expect("a directory");
    let fake = fartlek_platform::fake::FakePlatform::new(dir.path()).expect("a machine");
    let connection = Connection::new(fake.platform()).expect("its place");
    let refused = Connection::check("Iv1", "not a key", None).await;
    let Err(NotConnected::Failed(why)) = refused else {
        panic!("{refused:?}");
    };
    assert!(why.contains("not a private key"), "{why}");
    assert_eq!(connection.apps(), Ok(vec![]));
    assert_eq!(connection.disconnect(None).await, Ok(false));
}

#[tokio::test]
async fn lnx_31_the_key_is_in_one_file_and_goes_with_the_app() {
    let dir = tempfile::tempdir().expect("a directory");
    let fake = fartlek_platform::fake::FakePlatform::new(dir.path()).expect("a machine");
    let platform = fake.platform();
    let state = platform.layout.paths().expect("its paths").state_dir;
    fs::create_dir_all(&state).expect("a directory");
    let place = Place::new(&state);
    let connection = Connection::new(platform.clone()).expect("its place");
    let github = Some(PathBuf::from("/nowhere/github.sock"));
    let program = Path::new("/usr/local/fartlek");
    // Twice, as with a new key.
    let (old, new) = (pem(), pem());
    let app = of("Pretend-Person", "Iv1");
    for key in [&old, &new] {
        let connected = connection.connect(&app, key, program, github.clone());
        connected.await.expect("a key keeper");
    }
    assert_eq!(connection.apps(), Ok(vec![app]));
    let key = place.key("pretend-person");
    assert_eq!(read_text(&key).expect("the key"), new);
    let mode = |path| {
        fs::metadata(path)
            .expect("it is there")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode(key.clone()), 0o600);
    assert_eq!(mode(place.runners()), 0o750);

    let name = KEEPER.parse().expect("a service's name");
    let service = fake.service(&name).expect("its service");
    assert_eq!(service.user, "_fartlek_keeper");
    assert!(!format!("{service:?}").contains("PRIVATE KEY"));
    let app = read_text(&place.apps()).expect("the App");
    assert!(!app.contains("PRIVATE KEY"), "{app}");

    place.allow(7, &runner()).expect("a file");
    let refused = connection.disconnect(None).await;
    assert_eq!(refused, Err(NotConnected::InUse(vec!["scan".to_owned()])));
    assert!(key.exists());
    place.forget(7).expect("no file");
    assert_eq!(connection.disconnect(None).await, Ok(true));
    assert!(!place.dir().exists() && fake.service(&name).is_none());
    let users = platform.managed_users.list().await.expect("the users");
    assert!(users.is_empty(), "{users:?}");
}

/// Each owner's runners get registrations from that owner's App, and one App goes without the other.
#[tokio::test]
async fn lnx_39_each_owner_has_an_app_of_their_own() {
    let dir = tempfile::tempdir().expect("a directory");
    let fake = fartlek_platform::fake::FakePlatform::new(dir.path()).expect("a machine");
    let platform = fake.platform();
    let state = platform.layout.paths().expect("its paths").state_dir;
    fs::create_dir_all(&state).expect("a directory");
    let place = Place::new(&state);
    let connection = Connection::new(platform).expect("its place");
    let github = Some(PathBuf::from("/nowhere/github.sock"));
    let (person, organisation) = (of("pretend-person", "Iv1"), of("Pretend-Org", "Iv2"));
    let key = pem();
    for app in [&person, &organisation] {
        let program = Path::new("/usr/local/fartlek");
        let connected = connection.connect(app, &key, program, github.clone());
        connected.await.expect("a key keeper");
    }
    let apps = connection.apps().expect("the Apps");
    assert_eq!(apps, [organisation, person.clone()]);
    assert!(place.is_connected_for("PRETEND-PERSON") && place.is_connected_for("pretend-org"));
    assert!(!place.is_connected_for("someone-else"));
    let ready = read::<Recorded>(&place.apps()).expect("them").ready(&place);
    assert!(ready.len() == 2 && ready.values().all(Result::is_ok));

    place.allow(7, &runner()).expect("a file");
    let of_scan = connection.disconnect(Some("Pretend-Person")).await;
    assert_eq!(of_scan, Err(NotConnected::InUse(vec!["scan".to_owned()])));
    assert_eq!(connection.disconnect(Some("someone-else")).await, Ok(false));
    assert_eq!(connection.disconnect(Some("pretend-org")).await, Ok(true));
    assert!(!place.key("pretend-org").exists() && place.key("pretend-person").exists());
    assert_eq!(connection.apps(), Ok(vec![person]));
    place.forget(7).expect("no file");
    assert_eq!(
        connection.disconnect(Some("pretend-person")).await,
        Ok(true)
    );
    assert!(!place.dir().exists());
}

#[tokio::test]
async fn lnx_39_nobody_is_registered_with_somebody_elses_app() {
    let served = served();
    let theirs = Registered {
        target: "pretend-org/website".to_owned(),
        ..runner()
    };
    served.place.allow(me(), &theirs).expect("a file");
    let why = served.refused().await;
    assert!(why.contains("no GitHub App of pretend-org"), "{why}");
    assert!(served.github.asked().is_empty());
}

#[test]
fn lnx_32_only_what_is_allowed_is_listed() {
    let dir = tempfile::tempdir().expect("a directory");
    let place = Place::new(dir.path());
    fs::create_dir_all(place.runners()).expect("a directory");
    place.allow(7, &runner()).expect("a file");
    place.allow(7, &runner()).expect("the same again");
    assert_eq!(place.allowed(None).expect("names"), ["scan"]);
    place.forget(7).expect("gone");
    place.forget(7).expect("still gone");
    assert!(place.allowed(None).expect("no names").is_empty());
}
