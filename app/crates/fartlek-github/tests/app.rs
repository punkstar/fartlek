//! Fartlek as a GitHub App, against the fake GitHub.

use aws_lc_rs::encoding::AsDer;
use aws_lc_rs::rsa::{KeyPair, KeySize};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use fartlek_core::runner::{Arch, Mark};
use fartlek_core::{Organisation, Repository, Target};
use fartlek_github::fake::{Call, FakeGitHub, Fault, PRETEND_APP, PRETEND_LOGIN, code_for};
use fartlek_github::{Anybody, App, AppKey, Error, GitHub, Kind, NoRegistration, Wanted, is_code};
use serde_json::json;
use tempfile::TempDir;
use tokio::net::UnixListener;

fn served() -> (TempDir, FakeGitHub, App) {
    let dir = tempfile::tempdir().expect("a directory");
    let socket = dir.path().join("github.sock");
    let fake = FakeGitHub::default();
    let listener = UnixListener::bind(&socket).expect("a socket");
    tokio::spawn(fake.clone().serve(listener));
    let key = KeyPair::generate(KeySize::Rsa2048).expect("a key");
    let der = key.as_der().expect("its bytes");
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----",
        BASE64_STANDARD.encode(der.as_ref())
    );
    let key = AppKey::from_pem(&pem).expect("the key");
    (dir, fake, App::fake(&socket, "Iv1".to_owned(), key))
}

fn repository(name: &str) -> Target {
    Repository::parse(name).expect("a repository").into()
}

fn organisation() -> Target {
    Organisation::parse("pretend-org").expect("a name").into()
}

fn mark() -> Mark {
    Mark::parse("fartlek-0123456789abcdef").expect("a mark")
}

async fn register(app: &App, target: &Target, group: &str) -> Result<String, NoRegistration> {
    register_for(Arch::Arm64, app, target, group).await
}

async fn register_for(
    arch: Arch,
    app: &App,
    target: &Target,
    group: &str,
) -> Result<String, NoRegistration> {
    let wanted = Wanted {
        target,
        group,
        name: "scan-0a1b2c3d",
        mark: &mark(),
        arch,
        labels: &["deep".to_owned()],
    };
    let registration = app.register(&wanted).await?;
    Ok(registration.expose().to_owned())
}

#[tokio::test]
async fn lnx_10_a_registration_is_for_one_job() {
    let (_dir, fake, app) = served();
    let found = app.check().await.expect("what it is");
    assert_eq!((&*found.name, &*found.owner), (PRETEND_APP, PRETEND_LOGIN));
    assert!(found.installed);
    let registration = register(&app, &repository("pretend-person/app"), "").await;
    assert!(registration.expect("one").starts_with("cHJldGVuZA"));
    let calls: Vec<_> = fake.asked().iter().map(|asked| asked.call).collect();
    assert_eq!(calls.last(), Some(&Call::JitConfig));
}

#[tokio::test]
async fn gh_20_an_apps_calls_say_which_api_and_which_program() {
    let (_dir, fake, app) = served();
    app.check().await.expect("its name");
    for (target, group) in [
        (repository("pretend-person/app"), ""),
        (organisation(), "Mac minis"),
    ] {
        register(&app, &target, group)
            .await
            .expect("a registration");
    }
    let asked = fake.asked();
    for call in Call::ALL.into_iter().filter(|call| call.is_an_apps()) {
        assert!(asked.iter().any(|asked| asked.call == call), "{call:?}");
    }
    let program = format!("fartlek/{}", env!("CARGO_PKG_VERSION"));
    for asked in asked {
        assert_eq!(asked.api_version.as_deref(), Some("2026-03-10"));
        assert_eq!(asked.user_agent.as_deref(), Some(&*program));
        assert!(asked.with_token, "{asked:?}");
    }
}

#[tokio::test]
async fn lnx_5_it_has_the_labels_and_the_mark() {
    for (arch, label) in [(Arch::Arm64, "arm64"), (Arch::X64, "x64")] {
        let (dir, _fake, app) = served();
        let target = repository("pretend-person/app");
        let registered = register_for(arch, &app, &target, "").await;
        registered.expect("a registration");
        let github = GitHub::fake(&dir.path().join("github.sock")).expect("a client");
        let runners = github.runners(&target).await.expect("the runners");
        let custom = runners[0].labels.iter().filter(|label| label.custom);
        let labels: Vec<_> = custom.map(|label| label.name.as_str()).collect();
        assert_eq!(
            labels,
            [
                "self-hosted",
                "linux",
                label,
                "fartlek-0123456789abcdef",
                "deep"
            ]
        );
    }
}

#[tokio::test]
async fn lnx_34_a_token_is_for_one_target_and_one_thing() {
    let (_dir, fake, app) = served();
    register(&app, &repository("pretend-person/app"), "")
        .await
        .expect("a registration");
    register(&app, &organisation(), "Mac minis")
        .await
        .expect("a registration");
    assert_eq!(
        fake.app_tokens(),
        [
            json!({ "repositories": ["app"], "permissions": { "administration": "write" } }),
            json!({ "permissions": { "organization_self_hosted_runners": "write" } }),
        ]
    );
    let group = fake.group_of(&organisation(), "scan-0a1b2c3d");
    assert_eq!(group.as_deref(), Some("Mac minis"));
}

#[tokio::test]
async fn lnx_6_strangers_get_no_runner() {
    let (_dir, fake, app) = served();
    let target = repository("pretend-person/app");
    fake.open_to_all("pretend-person/app");
    let refused = register(&app, &target, "").await.expect_err("public");
    assert_eq!(refused, NoRegistration::Public(target.clone()));
    fake.open_to_all("Mac minis");
    let refused = register(&app, &organisation(), "mac minis").await;
    assert!(matches!(
        refused,
        Err(NoRegistration::GroupTakesPublic { .. })
    ));
    // The default one is not open.
    register(&app, &organisation(), "")
        .await
        .expect("a registration");
    assert_eq!(fake.runner_names(&target), Vec::<String>::new());
}

#[tokio::test]
async fn lnx_35_it_says_what_is_in_the_way() {
    let (_dir, fake, app) = served();
    let other = repository("someone-else/library");
    assert_eq!(
        register(&app, &other, "").await,
        Err(NoRegistration::NotInstalled(other))
    );
    let refused = register(&app, &organisation(), "nobody's").await;
    assert!(matches!(refused, Err(NoRegistration::NoSuchGroup { .. })));
    let target = repository("pretend-person/app");
    fake.fault_next(Call::InstallationToken, Fault::Unprocessable);
    let refused = register(&app, &target, "")
        .await
        .expect_err("no permission");
    assert!(
        refused.to_string().contains("“Administration”"),
        "{refused}"
    );
    fake.fault_next(Call::Installation, Fault::BadToken);
    let refused = register(&app, &target, "").await.expect_err("no key");
    assert!(refused.to_string().contains("key"), "{refused}");
}

#[tokio::test]
async fn lnx_36_github_makes_an_app_for_a_code() {
    let (dir, fake, _app) = served();
    let socket = dir.path().join("github.sock");
    let anybody = Anybody::fake(&socket).expect("a client");
    assert_eq!(
        anybody.kind("pretend-org").await,
        Ok(Some(Kind::Organisation))
    );
    assert_eq!(anybody.kind("Pretend-Person").await, Ok(Some(Kind::Person)));
    assert_eq!(anybody.kind("nobody").await, Ok(None));

    let made = anybody
        .made(&code_for("pretend-org"))
        .await
        .expect("an App");
    assert_eq!(made.owner, "pretend-org");
    assert!(!format!("{made:?}").contains("KEY"), "{made:?}");
    let key = AppKey::from_pem(made.pem.expose()).expect("its key");
    let app = App::fake(&socket, made.id, key);
    assert_eq!(app.check().await.expect("the App").owner, "pretend-org");
    assert!(anybody.made("another").await.is_err());
    let asked = fake.asked();
    for call in [Call::Account, Call::AppMade] {
        let asked: Vec<_> = asked.iter().filter(|asked| asked.call == call).collect();
        assert!(!asked.is_empty());
        assert!(
            asked
                .iter()
                .all(|asked| !asked.with_token && asked.api_version.is_some())
        );
    }
}

#[tokio::test]
async fn lnx_38_what_cannot_be_a_code_is_never_sent() {
    let (dir, fake, _app) = served();
    let anybody = Anybody::fake(&dir.path().join("github.sock")).expect("a client");
    for code in ["", "a/b", "a?b", "a%2fb", "..", &"a".repeat(201)] {
        assert!(!is_code(code), "{code}");
        assert!(matches!(anybody.made(code).await, Err(Error::Failed(_))));
    }
    assert!(fake.asked().is_empty());
}
