//! The client against the fake GitHub, over a real socket.

use std::time::{Duration, Instant};

use fartlek_core::package::{MachineKind, RunnerVersion};
use fartlek_core::runner::{Mark, RunnerName};
use fartlek_core::{Repository, Target};
use fartlek_github::fake::{
    Call, FakeGitHub, Fault, NotRegistered, PRETEND_LOGIN, PRETEND_ORGANISATIONS,
    PRETEND_REPOSITORIES, PRETEND_TOKEN, PRETEND_VERSION, Registering,
};
use fartlek_github::{Error, GitHub, Limits, Listed, Releases, Result};
use insta::assert_snapshot;
use tempfile::TempDir;
use tokio::net::UnixListener;

/// A fake that is being served, and a client of it.
struct Served {
    dir: TempDir,
    fake: FakeGitHub,
    github: GitHub,
}

fn served() -> Served {
    let dir = tempfile::tempdir().expect("a directory");
    let socket = dir.path().join("github.sock");
    let fake = FakeGitHub::default();
    let listener = UnixListener::bind(&socket).expect("a socket");
    tokio::spawn(fake.clone().serve(listener));
    let github = GitHub::fake(&socket).expect("a client");
    Served { dir, fake, github }
}

impl Served {
    fn releases(&self) -> Releases {
        Releases::fake(&self.dir.path().join("github.sock")).expect("a client")
    }

    /// Asks without the client, to say what the client never would.
    async fn status(&self, call: &str, token: Option<&str>) -> u16 {
        let call = call.replace("{tag}", "v2.999.0");
        let call = call.replace("users/{owner}", "users/pretend-org");
        let call = call.replace("{code}", "pretend-code-pretend-org");
        let call = call.replace("{name}", "actions-runner-osx-arm64-2.999.0.tar.gz");
        let (method, path) = call.split_once(' ').expect("a method and a path");
        let socket = self.dir.path().join("github.sock");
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

    fn times_asked(&self) -> usize {
        self.fake.asked().len()
    }
}

fn repository(name: &str) -> Repository {
    Repository::parse(name).expect("a repository")
}

fn target(name: &str) -> Target {
    Target::parse(name).expect("a target")
}

fn app() -> Target {
    target("pretend-person/app")
}

/// An organisation that the pretend person owns.
fn org() -> Target {
    target("pretend-org")
}

fn mini() -> RunnerName {
    RunnerName::parse("mini").expect("a name")
}

fn version() -> RunnerVersion {
    RunnerVersion::parse(PRETEND_VERSION).expect("a version")
}

/// What a person reads when a command could not do `what`.
fn message<T>(what: &str, result: Result<T>) -> String {
    let error = result.err().expect("it worked");
    format!(
        "error: Could not {what}, because {error}.\n  {}",
        error.next_step()
    )
}

mod fake {
    use super::*;

    #[tokio::test]
    async fn gh_40_it_says_who_the_token_belongs_to() {
        let served = served();
        assert_eq!(served.github.who_am_i().await.unwrap().login, PRETEND_LOGIN);
    }

    #[tokio::test]
    async fn gh_40_it_can_be_told_to_refuse_to_fail_and_to_be_slow() {
        let Served { fake, github, .. } = &served();
        let refused = |result| matches!(result, Err(Error::Refused { status: 403, .. }));

        fake.fault_next(Call::WhoAmI, Fault::Refuse);
        assert!(refused(github.who_am_i().await));
        assert!(github.who_am_i().await.is_ok(), "only the next one");

        fake.fault_always(Call::WhoAmI, Fault::Refuse);
        assert!(refused(github.who_am_i().await));
        assert!(refused(github.who_am_i().await));
        fake.recover(Call::WhoAmI);
        assert!(github.who_am_i().await.is_ok());

        fake.fault_always(Call::WhoAmI, Fault::Fail);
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
        let served = served();
        let image = "actions-runner-osx-arm64-2.999.0.tar.gz";
        served.fake.publish_linux_image(image, vec![]);
        for call in Call::ALL.into_iter().filter(|call| call.is_fartleks()) {
            let theirs = Some("ghp_somebodys_own");
            assert_eq!(served.status(call.name(), theirs).await, 401, "{call:?}");
            let without = if call.needs_token() { 401 } else { 200 };
            let without = if call == Call::AppMade { 201 } else { without };
            assert_eq!(served.status(call.name(), None).await, without, "{call:?}");
        }
        assert_eq!(served.status("GET /nothing", None).await, 404);
        let token = Some(PRETEND_TOKEN);
        assert_eq!(served.status("GET /repos/a/b", token).await, 404);
    }

    #[tokio::test]
    async fn gh_40_a_runner_registers_with_a_token_for_its_repository() {
        let fake = FakeGitHub::default();
        let [app, website, org] =
            ["pretend-person/app", "pretend-org/website", "pretend-org"].map(target);
        let token = fake.make_registration_token(&app);
        let register = async |to, token: &str, replace| {
            let app = Registering {
                name: "app",
                replace,
                ..Default::default()
            };
            fake.register(to, token, app).await
        };

        // An organisation's repository is something else than the organisation.
        let its_owner_s = fake.make_registration_token(&org);
        for (to, token) in [
            (&website, &*token),
            (&app, "made-up"),
            (&website, &its_owner_s),
            (&org, &token),
        ] {
            let refused = register(to, token, false).await;
            assert_eq!(refused, Err(NotRegistered::Refused(404)));
        }
        let id = register(&app, &token, false).await.unwrap();
        let taken = register(&app, &token, false).await;
        assert_eq!(taken, Err(NotRegistered::NameTaken));
        assert_eq!(register(&app, &token, true).await, Ok(id));
        fake.fault_next(Call::RegisterRunner, Fault::Fail);
        let broken = register(&app, &token, true).await;
        assert_eq!(broken, Err(NotRegistered::Refused(503)));
        assert_eq!(fake.runner_names(&app), ["app"]);
        assert!(fake.runner_names(&website).is_empty());
        assert!(register(&org, &its_owner_s, false).await.is_ok());
        assert_eq!(fake.runner_names(&org), ["app"]);
        // Only an organisation has groups to choose from.
        for (to, token, group, given) in [
            (&org, &its_owner_s, "mac MINIS", Ok("Mac minis")),
            (
                &org,
                &its_owner_s,
                "absent",
                Err(NotRegistered::NoSuchGroup),
            ),
            (&app, &token, "Mac minis", Err(NotRegistered::NoSuchGroup)),
        ] {
            let runner = Registering {
                name: "app",
                group: Some(group),
                replace: true,
                ..Default::default()
            };
            let registered = fake.register(to, token, runner).await;
            let in_group = registered.map(|_| fake.group_of(to, "app").unwrap());
            assert_eq!(in_group, given.map(str::to_owned));
        }
    }

    #[tokio::test]
    async fn gh_40_its_repositories_are_there_from_the_start() {
        let found = served().github.repositories().await.unwrap();
        let found: Vec<_> = found
            .iter()
            .map(|found| (found.repository.to_string(), found.administrator))
            .collect();
        assert_eq!(
            found,
            PRETEND_REPOSITORIES.map(|(name, administrator)| (name.to_owned(), administrator))
        );
    }

    #[tokio::test]
    async fn gh_40_its_organisations_are_there_from_the_start() {
        let found = served().github.organisations().await.unwrap();
        let found: Vec<_> = found.iter().map(ToString::to_string).collect();
        assert_eq!(found, PRETEND_ORGANISATIONS.map(|(name, _)| name));
    }

    #[tokio::test(start_paused = true)]
    async fn a_fake_that_is_not_there_is_not_looked_for_elsewhere() {
        let dir = tempfile::tempdir().unwrap();
        let github = GitHub::fake(&dir.path().join("github.sock")).unwrap();
        let Err(Error::Failed(why)) = github.who_am_i().await else {
            panic!("something answered");
        };
        assert!(why.contains("No such file"), "{why}");
    }
}

mod calls {
    use super::*;

    #[tokio::test]
    async fn gh_11_a_target_that_can_be_managed_is_given_back_in_github_s_spelling() {
        let Served { fake, github, .. } = &served();
        let typed = target("Pretend-Person/APP");
        assert_eq!(github.check(&typed).await, Ok(app()));
        assert_eq!(github.check(&target("Pretend-ORG")).await, Ok(org()));

        let new = repository("pretend-org/app");
        fake.rename_repository(&repository("pretend-person/app"), new.clone());
        assert_eq!(github.check(&app()).await, Ok(new.into()));
        // A runner registered under the old name can still be removed.
        assert!(
            github
                .registration(&app(), &mini(), &Mark::new(1))
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn gh_11_a_target_that_cannot_be_managed_is_refused_before_anything_is_asked_for() {
        let served = served();
        for name in ["someone-else/library", "other-org"] {
            let refused = served.github.check(&target(name)).await;
            let target = target(name);
            assert_eq!(refused, Err(Error::NotAdministrator { target }));
        }
        // The person may, but the token may not.
        for (target, runners) in [(app(), Call::Runners), (org(), Call::OrganisationRunners)] {
            for fault in [Fault::Refuse, Fault::LackScope] {
                served.fake.fault_next(runners, fault);
                let refused = served.github.check(&target).await.unwrap_err();
                let lacks = match fault {
                    Fault::Refuse => matches!(refused, Error::LacksPermission { .. }),
                    _ => matches!(refused, Error::LacksScope { .. }),
                };
                assert!(lacks, "{refused:?}");
            }
        }
        // GitHub showed the organisation, and then says that there is nothing.
        served
            .fake
            .fault_next(Call::OrganisationRunners, Fault::Hide);
        let refused = served.github.check(&org()).await;
        assert_eq!(refused, Err(Error::NotAdministrator { target: org() }));

        let asked = served.fake.asked().into_iter();
        let mut asked = asked.map(|asked| asked.call.name());
        assert!(!asked.any(|call| call.contains("token")));
    }

    #[tokio::test]
    async fn gh_20_every_call_says_which_api_and_which_program() {
        let served = served();
        let github = &served.github;
        github.who_am_i().await.unwrap();
        github.repositories().await.unwrap();
        github.organisations().await.unwrap();
        for target in [app(), org()] {
            let runner = served.fake.add_runner(&target, "mini", &[]).unwrap();
            github.check(&target).await.unwrap();
            github.registration_token(&target).await.unwrap();
            github.set_labels(&target, runner, &[]).await.unwrap();
            github.forget_runner(&target, runner).await.unwrap();
        }
        let app = repository("pretend-person/app");
        let key = github.encryption_key(&app).await.unwrap();
        github.has_check_token(&app).await.unwrap();
        let token = fartlek_core::Secret::new("github_pat_new".to_owned()).unwrap();
        github.save_check_token(&app, &key, &token).await.unwrap();
        let releases = served.releases();
        releases.newest().await.unwrap();
        releases.of(version()).await.unwrap();
        let mut file = tokio::fs::File::from_std(tempfile::tempfile().unwrap());
        let name = version().package(MachineKind::MacArm64);
        let limits = Limits {
            size: 1 << 20,
            silence: Duration::from_secs(10),
            time: Duration::from_secs(10),
        };
        let downloaded = releases.download(version(), &name, &limits, &mut file);
        downloaded.await.unwrap();
        served
            .fake
            .publish_linux_image("image.json", b"{}".to_vec());
        let image = releases.linux_image("image.json", &limits, &mut file);
        image.await.unwrap();

        let asked = served.fake.asked();
        // The calls of an App are in `app.rs`.
        let calls = Call::ALL.into_iter().filter(|call| call.is_fartleks());
        let in_app =
            |call: &Call| call.is_an_apps() || matches!(call, Call::Account | Call::AppMade);
        for call in calls.filter(|call| !in_app(call)) {
            assert!(asked.iter().any(|asked| asked.call == call), "{call:?}");
        }
        let program = format!("fartlek/{}", env!("CARGO_PKG_VERSION"));
        for asked in asked {
            assert_eq!(asked.api_version.as_deref(), Some("2026-03-10"));
            assert_eq!(asked.user_agent.as_deref(), Some(&*program));
            assert_eq!(asked.with_token, asked.call.needs_token(), "{asked:?}");
        }
    }

    #[tokio::test]
    async fn gh_21_lists_are_followed_to_their_last_page() {
        let served = served();
        for number in 0..250 {
            let name = format!("mini-{number}");
            served.fake.add_runner(&app(), &name, &[]).unwrap();
            let more = repository(&format!("pretend-org/{name}"));
            served.fake.add_repository(more, true);
        }
        let runners = served.github.runners(&app()).await.unwrap();
        assert_eq!(runners.len(), 250);
        assert_eq!(runners[249].name, "mini-249");
        assert_eq!(served.times_asked(), 3);
        let repositories = served.github.repositories().await.unwrap();
        assert_eq!(repositories.len(), 250 + PRETEND_REPOSITORIES.len());
    }

    #[tokio::test]
    async fn gh_22_what_may_pass_is_tried_again_up_to_three_times() {
        let served = served();
        let limited = Fault::RateLimit(Duration::ZERO);
        for fault in [Fault::Fail, limited] {
            let before = served.times_asked();
            served.fake.fault_times(Call::WhoAmI, fault, 3);
            assert!(served.github.who_am_i().await.is_ok(), "{fault:?}");
            assert_eq!(served.times_asked() - before, 4, "{fault:?}");

            let before = served.times_asked();
            served.fake.fault_times(Call::WhoAmI, fault, 4);
            assert!(served.github.who_am_i().await.is_err(), "{fault:?}");
            assert_eq!(served.times_asked() - before, 4, "{fault:?}");
        }
    }

    #[tokio::test]
    async fn gh_22_it_waits_as_long_as_github_asks() {
        let Served { fake, github, .. } = &served();
        let wait = Duration::from_secs(1);
        fake.fault_next(Call::WhoAmI, Fault::RateLimit(wait));
        let asked = Instant::now();
        assert!(github.who_am_i().await.is_ok());
        assert!(asked.elapsed() >= wait);
    }

    #[tokio::test]
    async fn gh_22_anything_else_fails_at_once() {
        let served = served();
        for fault in [
            Fault::Refuse,
            Fault::LackScope,
            Fault::NeedSingleSignOn,
            Fault::BadToken,
            Fault::Hide,
        ] {
            let before = served.times_asked();
            served.fake.fault_next(Call::RegistrationToken, fault);
            assert!(served.github.registration_token(&app()).await.is_err());
            assert_eq!(served.times_asked() - before, 1, "{fault:?}");
        }
    }

    #[tokio::test]
    async fn gh_23_every_token_is_a_new_one() {
        let Served { github, .. } = &served();
        let first = github.registration_token(&app()).await.unwrap();
        let second = github.registration_token(&app()).await.unwrap();
        assert_ne!(first.expose(), second.expose());
        // There is no other kind, except for an App, which gets those for one job.
        let calls = Call::ALL.into_iter().filter(|call| !call.is_an_apps());
        let calls = calls.map(Call::name);
        let mut calls = calls.filter(|call| call.contains("token"));
        assert!(calls.all(|call| call.ends_with("/registration-token")));
    }

    #[tokio::test]
    async fn gh_7_no_token_shows_itself() {
        let Served { fake, github, .. } = &served();
        let mut shown = format!("{:?}", github.registration_token(&app()).await);
        for fault in [
            Fault::Refuse,
            Fault::LackScope,
            Fault::NeedSingleSignOn,
            Fault::BadToken,
            Fault::Hide,
            Fault::Fail,
            Fault::RateLimit(Duration::ZERO),
        ] {
            fake.fault_always(Call::RegistrationToken, fault);
            let refused = github.registration_token(&app()).await;
            shown += &format!("{refused:?}");
            shown += &message("register", refused);
        }
        shown += &format!("{:?}", fake.asked());
        assert!(!shown.contains(PRETEND_TOKEN), "{shown}");
        assert!(!shown.contains("pretend-re"), "{shown}");
    }

    #[tokio::test]
    async fn a_runner_s_own_labels_are_replaced_and_github_s_stay() {
        let Served { fake, github, .. } = &served();
        let id = fake.add_runner(&app(), "mini", &["ios"]).unwrap();
        let new = ["xcode-27".to_owned(), "fast".to_owned()];
        let labels = github.set_labels(&app(), id, &new).await.unwrap();
        let custom = |labels: &[fartlek_github::Label]| -> Vec<String> {
            let custom = labels.iter().filter(|label| label.custom);
            custom.map(|label| label.name.clone()).collect()
        };
        assert_eq!(custom(&labels), new);
        assert!(labels.iter().any(|label| label.name == "self-hosted"));
        let runners = github.runners(&app()).await.unwrap();
        assert_eq!(custom(&runners[0].labels), new);
    }

    #[tokio::test]
    async fn a_runner_that_is_forgotten_is_gone() {
        let Served { fake, github, .. } = &served();
        let id = fake.add_runner(&app(), "mini", &[]).unwrap();
        assert_eq!(github.forget_runner(&app(), id).await, Ok(()));
        assert_eq!(github.runners(&app()).await, Ok(Vec::new()));
    }

    /// GitHub did it and its answer was lost, or somebody else was quicker.
    #[tokio::test]
    async fn gh_25_a_runner_that_github_does_not_have_any_more_counts_as_forgotten() {
        let Served { fake, github, .. } = &served();
        let id = fake.add_runner(&app(), "mini", &[]).unwrap();
        fake.fault_next(Call::ForgetRunner, Fault::BreakOff);
        assert_eq!(github.forget_runner(&app(), id).await, Ok(()));
        assert_eq!(fake.runner_names(&app()), Vec::<String>::new());
        assert_eq!(github.forget_runner(&app(), id).await, Ok(()));

        // GitHub says that it does not have one that it goes on listing.
        let id = fake.add_runner(&app(), "mini", &[]).unwrap();
        fake.fault_next(Call::ForgetRunner, Fault::Hide);
        let refused = github.forget_runner(&app(), id).await;
        let (target, runner) = (app(), Some(id));
        assert_eq!(refused, Err(Error::NotFound { target, runner }));
        // Nor is it believed when it does not show the runners at all.
        fake.fault_next(Call::ForgetRunner, Fault::Hide);
        fake.fault_next(Call::Runners, Fault::Hide);
        github.forget_runner(&app(), id).await.unwrap_err();
        assert_eq!(fake.runner_names(&app()), ["mini"]);
    }

    #[tokio::test]
    async fn gh_24_run_96_a_registration_is_known_by_its_name_and_its_mark() {
        let Served { fake, github, .. } = &served();
        let mark = Mark::new(7);
        let find = async || github.registration(&app(), &mini(), &mark).await.unwrap();
        assert_eq!(find().await, None);
        // It is not found by its mark alone either.
        fake.add_runner(&app(), "other", &[mark.as_str()]).unwrap();
        assert_eq!(find().await, None);
        for labels in [&[][..], &["ios", Mark::new(8).as_str()]] {
            fake.add_runner(&app(), "mini", labels).unwrap();
            assert_eq!(find().await, Some(Listed::Another), "{labels:?}");
            assert!(fake.lose_runner(&app(), "mini"));
        }
        let labels = ["ios", mark.as_str()];
        let id = fake.add_runner(&app(), "mini", &labels).unwrap();
        assert_eq!(find().await, Some(Listed::Own(id)));
        // Somebody took the mark off on GitHub's website.
        github.set_labels(&app(), id, &[]).await.unwrap();
        assert_eq!(find().await, Some(Listed::Another));
    }

    /// All that is done with a repository's runners works for an organisation's, and the runners of its
    /// repositories are others.
    #[tokio::test]
    async fn gh_10_gh_24_gh_25_an_organisation_s_runners_are_managed_as_a_repository_s() {
        let Served { fake, github, .. } = &served();
        let website = target("pretend-org/website");
        let mark = Mark::new(7);
        fake.add_runner(&website, "mini", &[mark.as_str()]).unwrap();
        let find = async || github.registration(&org(), &mini(), &mark).await.unwrap();
        assert_eq!(find().await, None);
        let theirs = fake.add_runner(&org(), "mini", &[]).unwrap();
        assert_eq!(find().await, Some(Listed::Another));
        github
            .set_labels(&org(), theirs, &[mark.to_string()])
            .await
            .unwrap();
        assert_eq!(find().await, Some(Listed::Own(theirs)));

        fake.fault_next(Call::OrganisationForgetRunner, Fault::BreakOff);
        assert_eq!(github.forget_runner(&org(), theirs).await, Ok(()));
        assert_eq!(github.runners(&org()).await, Ok(vec![]));
        assert_eq!(github.forget_runner(&org(), theirs).await, Ok(()));
        assert_eq!(fake.runner_names(&website), ["mini"]);
        // A token for one does not come from a call about the other.
        github.registration_token(&org()).await.unwrap();
        let calls = fake.asked().into_iter().map(|asked| asked.call.name());
        assert!(calls.into_iter().all(|call| call.contains("/orgs/{org}")));
    }

    #[tokio::test]
    async fn run_94_github_can_refuse_to_forget_a_runner() {
        let Served { fake, github, .. } = &served();
        let id = fake.add_runner(&app(), "mini", &[]).unwrap();
        fake.fault_next(Call::ForgetRunner, Fault::Unprocessable);
        let refused = github.forget_runner(&app(), id).await;
        assert!(matches!(refused, Err(Error::Refused { status: 422, .. })));
        assert_eq!(fake.runner_names(&app()), ["mini"]);
        // It is not asked again by itself.
        let asked = fake.asked().into_iter();
        let forget = asked.filter(|asked| asked.call == Call::ForgetRunner);
        assert_eq!(forget.count(), 1);
    }

    #[tokio::test]
    async fn run_10_a_release_can_be_asked_for_by_its_version() {
        let served = served();
        let releases = served.releases();
        let newest = releases.newest().await;
        assert_eq!(releases.of(version()).await, newest.map(Some));
        let missing = RunnerVersion::parse("2.1.0").unwrap();
        assert_eq!(releases.of(missing).await, Ok(None));
    }

    #[tokio::test]
    async fn the_newest_release_lists_its_files_and_their_digests() {
        let release = served().releases().newest().await.unwrap();
        assert_eq!(release.tag, "v2.999.0");
        let mut files = release.files.iter();
        let file = files.find(|file| file.name == "actions-runner-osx-arm64-2.999.0.tar.gz");
        let digest = file.unwrap().digest.as_deref().unwrap();
        assert!(digest.starts_with("sha256:"));
    }
}

/// The messages a person reads. Each ends with what to do.
mod secrets {
    use super::*;
    use fartlek_core::Secret;
    use fartlek_github::fake::check_token_for;

    #[tokio::test]
    async fn gh_54_github_can_open_what_was_encrypted_and_it_is_the_token() {
        let Served { fake, github, .. } = &served();
        let app = repository("pretend-person/app");
        let key = github.encryption_key(&app).await.unwrap();
        assert!(!github.has_check_token(&app).await.unwrap());
        for value in ["github_pat_first", "github_pat_second"] {
            let token = Secret::new(value.to_owned()).unwrap();
            github.save_check_token(&app, &key, &token).await.unwrap();
            assert!(github.has_check_token(&app).await.unwrap());
            assert_eq!(fake.check_token_of(&app).as_deref(), Some(value));
        }
    }

    #[tokio::test]
    async fn gh_53_a_token_is_tried_on_the_runners_and_may_do_nothing_else() {
        let Served { github, .. } = &served();
        let token = Secret::new(check_token_for("pretend-org")).unwrap();
        let theirs = github.with_token(&token).unwrap();
        for its in ["pretend-org/website", "pretend-org"] {
            theirs.can_list_runners(&target(its)).await.unwrap();
        }
        let refused = theirs.can_list_runners(&app()).await;
        assert!(matches!(refused, Err(Error::LacksPermission { .. })));
        assert!(
            theirs
                .registration_token(&target("pretend-org"))
                .await
                .is_err()
        );
    }
}

mod refusals {
    use super::*;

    const WHAT: &str = "add a runner to pretend-person/app";

    /// The message when asking for a registration token goes wrong.
    async fn refused(fault: Fault) -> String {
        let Served { fake, github, .. } = &served();
        fake.fault_always(Call::RegistrationToken, fault);
        message(WHAT, github.registration_token(&app()).await)
    }

    #[tokio::test]
    async fn gh_30_gh_32_a_fine_grained_token_without_the_permission() {
        assert_snapshot!(refused(Fault::Refuse).await);
    }

    #[tokio::test]
    async fn gh_30_gh_32_a_classic_token_without_the_scope() {
        assert_snapshot!(refused(Fault::LackScope).await);
    }

    #[tokio::test]
    async fn gh_32_someone_who_is_not_an_administrator() {
        const WHAT: &str = "add a runner to someone-else/library";
        let library = target("someone-else/library");
        let Served { github, .. } = &served();
        let checked = message(WHAT, github.check(&library).await);
        assert_snapshot!(checked);
        // GitHub says the same without the check.
        let refused = github.registration_token(&library).await;
        assert_eq!(message(WHAT, refused), checked);
    }

    #[tokio::test]
    async fn gh_33_a_token_that_single_sign_on_does_not_know() {
        assert_snapshot!(refused(Fault::NeedSingleSignOn).await);
    }

    #[tokio::test]
    async fn gh_34_a_repository_that_is_not_there_or_not_shown() {
        let missing = target("pretend-person/ap");
        let checked = served().github.check(&missing).await;
        assert_snapshot!(message("add a runner to pretend-person/ap", checked));
    }

    /// Whatever GitHub refuses for an organisation, the message says who can manage its runners.
    #[tokio::test]
    async fn gh_31_gh_34_what_is_said_about_an_organisation() {
        let Served { fake, github, .. } = &served();
        let mut said = vec![];
        let mut tell = |how: &str, name: &str, checked: Result<Target>| {
            let with_gh = checked.clone().unwrap_err().next_step_with_gh();
            let message = message(&format!("add a runner to {name}"), checked);
            assert!(message.contains("needs an owner of the organisation"));
            let command = "`gh auth refresh --hostname github.com --scopes admin:org`";
            // A fine-grained token has no scopes.
            assert_eq!(
                with_gh.contains(command),
                !message.contains("fine-grained") && !message.contains("personal-access")
            );
            said.push(format!("# {how}\n{message}\n# with gh\n  {with_gh}\n"));
        };
        for (how, fault) in [
            ("A classic token without the scope", Fault::LackScope),
            ("A fine-grained token without the permission", Fault::Refuse),
            ("Its runners are not shown", Fault::Hide),
        ] {
            fake.fault_next(Call::OrganisationRunners, fault);
            tell(how, "pretend-org", github.check(&org()).await);
        }
        let checked = github.check(&target("other-org")).await;
        tell("Not an owner", "other-org", checked);
        for name in ["absent-org", PRETEND_LOGIN] {
            let checked = github.check(&target(name)).await;
            tell("Not there, or a person", name, checked);
        }
        assert_snapshot!(said.join("\n"));
    }

    #[tokio::test]
    async fn gh_34_a_runner_that_is_not_there_or_not_shown() {
        let Served { fake, github, .. } = &served();
        let id = fake.add_runner(&app(), "mini", &[]).unwrap();
        fake.fault_next(Call::ForgetRunner, Fault::Hide);
        let forgotten = github.forget_runner(&app(), id).await;
        assert_snapshot!(message("remove the runner `mini`", forgotten));
    }

    #[tokio::test]
    async fn a_token_that_github_does_not_know() {
        assert_snapshot!(refused(Fault::BadToken).await);
    }

    #[tokio::test]
    async fn gh_22_too_many_calls() {
        let wait = Duration::from_secs(43 * 60);
        assert_snapshot!(refused(Fault::RateLimit(wait)).await);
    }

    #[tokio::test]
    async fn gh_22_github_in_trouble() {
        assert_snapshot!(refused(Fault::Fail).await);
    }
}
