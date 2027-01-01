//! GitHub's runner on a pretend machine, and the system's programs that the daemon runs to
//! install it. They do what `specs/runners/upstream.md` says the real ones do, as far as the
//! daemon can tell.
//!
//! These run inside the daemon. The one that the shim starts is a process of its own, and is in
//! `pretend_run.rs`.
//!
//! Each writes only into the directory it is run in, which the pretend machine has made sure
//! that its user may enter.

use std::ffi::OsString;
use std::fs::{self, Permissions};
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use fartlek_core::{Host, Target};
use fartlek_github::fake::{FakeGitHub, NotRegistered, Registering};
use fartlek_platform::fake::FakePlatform;
use fartlek_platform::{Command, Environment, Output, RunAs};

use crate::pretend_run::script;
use serde_json::json;

use crate::programs::{
    CONFIGURE, COUNT_ALL, DELETE_ALL, DU, FIND, KILL, KILL_ALL, LOCAL_REGISTRATION, RUN, TAR, TEST,
    TOUCH, UNLOCK_ALL,
};

/// The files of the pretend package.
const PACKED: [&str; 3] = [CONFIGURE, RUN, "bin/Runner.Listener"];

/// Puts the programs on a machine. The runner that they install registers with this GitHub.
/// `program` is this one, which is also what the installed runner is.
pub fn install(machine: &FakePlatform, github: &FakeGitHub, program: &Path) {
    let run = script(program);
    machine.add_program(TAR, move |_, command| {
        let unpacked = unpack(&command, &run);
        async { done(unpacked) }
    });
    machine.add_program(TEST, |_, command| async move {
        match texts(&command.args)[..] {
            ["-f", file] => {
                let there = command.working_dir.join(file).is_file();
                output(if there { 0 } else { 1 }, "", "")
            }
            _ => unknown_arguments(),
        }
    });
    machine.add_program(TOUCH, |_, command| async move {
        match texts(&command.args)[..] {
            [file] => done(fs::write(command.working_dir.join(file), "")),
            _ => unknown_arguments(),
        }
    });
    machine.add_program(FIND, |_, command| async move {
        match texts(&command.args) {
            args if args == UNLOCK_ALL => done(unlock_all(&command.working_dir)),
            args if args == DELETE_ALL => done(delete_all(&command.working_dir)),
            _ => unknown_arguments(),
        }
    });
    machine.add_program(DU, |_, command| async move {
        match texts(&command.args) {
            args if args == COUNT_ALL => match count_all(&command.working_dir) {
                Ok(bytes) => output(0, &format!("{}\t.\n", bytes.div_ceil(1024)), ""),
                Err(error) => done(Err(error)),
            },
            _ => unknown_arguments(),
        }
    });
    machine.add_program(KILL, |_, command| async move {
        match texts(&command.args) {
            // Its services are all that runs on a pretend machine, and none is left by now.
            args if args == KILL_ALL => output(1, "", "kill: -1: No such process\n"),
            _ => unknown_arguments(),
        }
    });
    let github = github.clone();
    machine.add_script(CONFIGURE, move |machine, command| {
        let github = github.clone();
        async move {
            match texts(&command.args)[..] {
                [] => configure(&machine, &github, &command).await,
                _ => unknown_arguments(),
            }
        }
    });
}

fn texts(args: &[OsString]) -> Vec<&str> {
    let args = args.iter().map(|arg| arg.to_str());
    args.map(Option::unwrap_or_default).collect()
}

fn output(code: i32, stdout: &str, stderr: &str) -> Output {
    Output {
        code: Some(code),
        stdout: stdout.into(),
        stderr: stderr.into(),
    }
}

fn done(result: io::Result<()>) -> Output {
    match result {
        Ok(()) => output(0, "", ""),
        Err(error) => output(1, "", &format!("{error}\n")),
    }
}

fn unknown_arguments() -> Output {
    output(
        2,
        "",
        "The pretend program does not know these arguments.\n",
    )
}

/// The pretend package is no archive, so this makes up what is in it.
fn unpack(command: &Command, run: &str) -> io::Result<()> {
    let ["-xzf", package] = texts(&command.args)[..] else {
        return Err(io::Error::other("not the arguments it knows"));
    };
    fs::read(package)?;
    for file in PACKED {
        let path = command.working_dir.join(file);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, "This only pretends to be a program.\n")?;
        if file == RUN {
            fs::write(&path, run)?;
            fs::set_permissions(&path, Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

fn unlock_all(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            if entry.metadata()?.permissions().mode() & 0o700 != 0o700 {
                fs::set_permissions(entry.path(), Permissions::from_mode(0o700))?;
            }
            unlock_all(&entry.path())?;
        }
    }
    Ok(())
}

fn count_all(dir: &Path) -> io::Result<u64> {
    let mut bytes = 0;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        bytes += match entry.file_type()?.is_dir() {
            true => count_all(&entry.path())?,
            false => entry.metadata()?.len(),
        };
    }
    Ok(bytes)
}

fn delete_all(dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        // Of a link, this is what the link itself is.
        if entry.file_type()?.is_dir() {
            fs::remove_dir_all(entry.path())?;
        } else {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

fn refuses_root(machine: &FakePlatform, command: &Command) -> bool {
    let is_root = match &command.user {
        RunAs::Id(uid) => *uid == 0,
        RunAs::User(name) => {
            let mut users = machine.users().into_iter();
            let user = users.find(|user| user.name == *name);
            user.is_none_or(|user| user.is_root())
        }
    };
    is_root && command.env.get("RUNNER_ALLOW_RUNASROOT").is_none()
}

/// The target that a page is of.
fn target_at(page: &str) -> Option<Target> {
    let path = page.strip_prefix(&format!("https://{}/", Host::GitHubCom.name()))?;
    Target::parse(path).ok()
}

/// Configures the pretend runner without asking anyone, as `config.sh` does.
async fn configure(machine: &FakePlatform, github: &FakeGitHub, command: &Command) -> Output {
    if refuses_root(machine, command) {
        return output(1, "Must not run with sudo\n", "");
    }
    let dir = &command.working_dir;
    let [credentials, settings] = LOCAL_REGISTRATION.map(|file| dir.join(file));
    if settings.exists() {
        let why = "Cannot configure the runner because it is already configured. To reconfigure \
                   the runner, run 'config.cmd remove' or './config.sh remove' first.\n";
        return output(1, "", why);
    }
    let (target, registration) = match Registration::read(&command.env) {
        Ok(read) => read,
        Err(missing) => {
            let why = format!(
                "Invalid configuration provided for {missing}. Terminating unattended configuration.\n"
            );
            return output(1, "", &why);
        }
    };
    let Registration {
        token,
        name,
        labels,
        group,
        replace,
    } = registration;
    let runner = Registering {
        name,
        labels: &labels,
        group,
        replace,
    };
    let registered = github.register(&target, token, runner);
    let id = match registered.await {
        Ok(id) => id,
        Err(NotRegistered::NoSuchGroup) => {
            let group = group.unwrap_or_default();
            let why = format!("Could not find any self-hosted runner group named \"{group}\".\n");
            return output(1, "", &why);
        }
        Err(NotRegistered::NameTaken) => {
            let why = format!("A runner exists with the same name {name}.\n");
            return output(1, "A runner exists with the same name\n", &why);
        }
        Err(NotRegistered::Refused(status)) => {
            let why = format!(
                "Http response code: {status} from 'POST \
                 https://api.github.com/actions/runner-registration' (Request Id: pretend)\n\
                 Response status code does not indicate success: {status}.\n"
            );
            return output(1, "", &why);
        }
    };
    let content = json!({
        "agentId": id,
        "agentName": name,
        "poolName": github.group_of(&target, name),
        "gitHubUrl": target.page(),
    });
    let content = format!("{content}\n");
    done(
        fs::write(credentials, "{ \"scheme\": \"OAuth\" }\n")
            .and_then(|()| fs::write(settings, content)),
    )
}

/// What the script is told through its environment.
struct Registration<'a> {
    token: &'a str,
    name: &'a str,
    labels: Vec<&'a str>,
    group: Option<&'a str>,
    replace: bool,
}

impl<'a> Registration<'a> {
    /// The error names an input that it cannot do without.
    fn read(env: &'a Environment) -> Result<(Target, Self), &'static str> {
        // One that is empty counts as not given.
        let input = |name: &str| {
            let value = env.get(&format!("ACTIONS_RUNNER_INPUT_{name}"));
            value.map(str::trim).filter(|value| !value.is_empty())
        };
        let is_set = |name| input(name).is_some_and(|value| value.eq_ignore_ascii_case("true"));
        let target = input("URL").and_then(target_at);
        // Without this one the real script would wait for somebody to type.
        if !is_set("UNATTENDED") {
            return Err("unattended");
        }
        let labels = input("LABELS").unwrap_or_default().split(',');
        Ok((
            target.ok_or("url")?,
            Self {
                token: input("TOKEN").ok_or("token")?,
                name: input("NAME").ok_or("name")?,
                labels: labels.filter(|label| !label.is_empty()).collect(),
                group: input("RUNNERGROUP"),
                replace: is_set("REPLACE"),
            },
        ))
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    struct Machine {
        fake: FakePlatform,
        github: FakeGitHub,
        app: Target,
        dir: TempDir,
    }

    /// A machine with the user `ci` and the pretend programs.
    fn machine() -> Machine {
        let dir = tempfile::tempdir().unwrap();
        let fake = FakePlatform::new(dir.path()).unwrap();
        fake.add_user("ci");
        let github = FakeGitHub::default();
        install(&fake, &github, Path::new("/pretend/fartlek"));
        Machine {
            fake,
            github,
            app: Target::parse("pretend-person/app").unwrap(),
            dir,
        }
    }

    impl Machine {
        async fn run(&self, program: &str, args: &[&str], env: Environment) -> Output {
            let command = Command {
                user: RunAs::User("ci".to_owned()),
                program: self.dir.path().join(program),
                args: args.iter().map(OsString::from).collect(),
                env,
                working_dir: self.dir.path().to_owned(),
            };
            self.fake.platform().exec.run(command).await.unwrap()
        }

        async fn unpack(&self) {
            let package = self.dir.path().join("package");
            fs::write(&package, "").unwrap();
            let args = ["-xzf", package.to_str().unwrap()];
            let unpacked = self.run(TAR, &args, Environment::new()).await;
            assert!(unpacked.success());
        }

        fn inputs(&self) -> Environment {
            let token = self.github.make_registration_token(&self.app);
            let mut env = Environment::new();
            for (name, value) in [
                ("URL", "https://github.com/pretend-person/app"),
                ("TOKEN", &token),
                ("NAME", "web"),
                ("UNATTENDED", "true"),
            ] {
                env.set(format!("ACTIONS_RUNNER_INPUT_{name}"), value);
            }
            env
        }

        fn is_configured(&self) -> bool {
            let mut files = LOCAL_REGISTRATION.into_iter();
            files.any(|file| self.dir.path().join(file).exists())
        }
    }

    #[tokio::test]
    async fn run_21_the_pretend_runner_is_configured_through_its_environment() {
        let machine = machine();
        machine.unpack().await;
        let configured = machine.run(CONFIGURE, &[], machine.inputs()).await;
        assert!(
            configured.success(),
            "{:?}",
            String::from_utf8(configured.stderr)
        );
        assert!(machine.is_configured());
        assert_eq!(machine.github.runner_names(&machine.app), ["web"]);
        let again = machine.run(CONFIGURE, &[], machine.inputs()).await;
        assert!(!again.success(), "it is configured already");
    }

    #[tokio::test]
    async fn run_21_run_22_the_pretend_runner_fails_when_the_real_one_would() {
        let machine = machine();
        machine.unpack().await;
        let fails = async |env| {
            let output = machine.run(CONFIGURE, &[], env).await;
            assert!(!output.success());
            assert!(!machine.is_configured());
            String::from_utf8(output.stderr).unwrap()
        };
        for input in ["URL", "TOKEN", "NAME", "UNATTENDED"] {
            let mut env = machine.inputs();
            env.set(format!("ACTIONS_RUNNER_INPUT_{input}"), "");
            fails(env).await;
        }
        assert!(machine.github.runner_names(&machine.app).is_empty());

        machine.github.add_runner(&machine.app, "web", &[]).unwrap();
        let why = fails(machine.inputs()).await;
        assert!(why.contains("exists with the same name"), "{why}");
        let mut env = machine.inputs();
        env.set("ACTIONS_RUNNER_INPUT_REPLACE", "true");
        assert!(machine.run(CONFIGURE, &[], env).await.success());
        assert_eq!(machine.github.runner_names(&machine.app), ["web"]);
    }

    /// The machine would refuse to run it as root, so it is asked directly.
    #[tokio::test]
    async fn run_14_the_pretend_runner_refuses_root() {
        let machine = machine();
        let command = Command {
            user: RunAs::User("root".to_owned()),
            program: machine.dir.path().join(CONFIGURE),
            args: vec![],
            env: machine.inputs(),
            working_dir: machine.dir.path().to_owned(),
        };
        let output = configure(&machine.fake, &machine.github, &command).await;
        assert_eq!(output.stdout, b"Must not run with sudo\n");
        assert!(!output.success() && !machine.is_configured());
    }

    #[tokio::test]
    async fn the_pretend_programs_do_what_the_real_ones_do() {
        let machine = machine();
        let run = async |program, args: &[&str]| {
            machine.run(program, args, Environment::new()).await.code
        };
        assert_eq!(run(TEST, &["-f", "mark"]).await, Some(1));
        assert_eq!(run(TOUCH, &["mark"]).await, Some(0));
        assert_eq!(run(TEST, &["-f", "mark"]).await, Some(0));
        assert_eq!(run(TAR, &["-xzf", "/absent"]).await, Some(1));

        let elsewhere = tempfile::tempdir().unwrap();
        let kept = elsewhere.path().join("kept");
        fs::write(&kept, "").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), machine.dir.path().join("link")).unwrap();
        machine.unpack().await;
        let closed = machine.dir.path().join("closed");
        fs::create_dir_all(closed.join("inside")).unwrap();
        fs::set_permissions(&closed, Permissions::from_mode(0o500)).unwrap();
        assert_eq!(run(FIND, &UNLOCK_ALL).await, Some(0));
        assert_eq!(run(FIND, &DELETE_ALL).await, Some(0));
        assert_eq!(fs::read_dir(machine.dir.path()).unwrap().count(), 0);
        assert!(kept.exists(), "it followed a link");

        for program in [TAR, TEST, TOUCH, FIND] {
            let command = Command {
                user: RunAs::User("ci".to_owned()),
                program: program.into(),
                args: vec!["--unknown".into(), "a".into()],
                env: Environment::new(),
                working_dir: machine.dir.path().to_owned(),
            };
            let output = machine.fake.platform().exec.run(command).await.unwrap();
            assert!(!output.success(), "{program}");
        }
    }
}
