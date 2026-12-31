//! Talking to launchd, which is done through the program that Apple gives for it.
//!
//! A service is in the system's domain, because a user who has never signed in can have one nowhere else
//! (spike S-1). Only one that needs a desktop is in the session of its user (spike S-3).

use std::fs::{self, File, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::process::Command;
use tokio::time::{Instant, sleep, timeout};

use crate::launchd::{self, Loaded};
use crate::{STOP_GRACE, exec};

const LAUNCHCTL: &str = "/bin/launchctl";

/// Where launchd looks at boot. Only root can change what is in it.
pub const AT_BOOT: &str = "/Library/LaunchDaemons";

/// What `launchctl` ends with when launchd does not have the service.
const NO_SUCH_SERVICE: i32 = 113;

/// What it says about the session of somebody who is not signed in.
const NO_SUCH_DOMAIN: &str = "Could not find domain";

/// How long one call may take. None of them waits for a service to do anything.
const PATIENCE: Duration = Duration::from_secs(20);

/// How much longer than [`STOP_GRACE`] launchd gets to take a service away.
const MORE: Duration = Duration::from_secs(15);

const LOOK_EVERY: Duration = Duration::from_millis(100);

/// The start of the name of a file that is not whole yet. launchd takes only names that end in `.plist`.
const UNFINISHED: &str = ".fartlek-unfinished-";

/// Where in launchd a service is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Domain {
    System,
    /// The session of the user with this id, which is there while they are signed in.
    Session(u32),
}

impl Domain {
    fn name(self) -> String {
        match self {
            Self::System => "system".to_owned(),
            Self::Session(uid) => format!("gui/{uid}"),
        }
    }

    fn target(self, label: &str) -> String {
        format!("{}/{label}", self.name())
    }

    /// Whether launchd has it. Anybody may ask.
    pub async fn is_there(self) -> io::Result<bool> {
        let (code, said) = call(&["print", &self.name()]).await?;
        match code {
            Some(0) => Ok(true),
            _ if said.contains(NO_SUCH_DOMAIN) => Ok(false),
            _ => Err(refused("print", &said)),
        }
    }
}

/// Where the property list of a service is that starts at boot.
pub fn property_list_of(label: &str) -> PathBuf {
    Path::new(AT_BOOT).join(format!("{label}.plist"))
}

/// What launchd says about a service, if it has it. Anybody may ask.
pub async fn look(domain: Domain, label: &str) -> io::Result<Option<Loaded>> {
    let (code, said) = call(&["print", &domain.target(label)]).await?;
    match code {
        Some(0) => Ok(Some(launchd::read(&said))),
        Some(NO_SUCH_SERVICE) => Ok(None),
        // What was in a session has gone with it.
        _ if domain != Domain::System && !domain.is_there().await? => Ok(None),
        _ => Err(refused("print", &said)),
    }
}

/// Gives launchd a service and has it start.
pub async fn load(domain: Domain, label: &str, property_list: &Path) -> io::Result<()> {
    let Some(path) = property_list.to_str() else {
        return Err(io::Error::other(
            "the path of its property list is not text",
        ));
    };
    let (code, said) = call(&["bootstrap", &domain.name(), path]).await?;
    // It can say that it failed about one that it has.
    if code == Some(0) || look(domain, label).await?.is_some() {
        return Ok(());
    }
    Err(refused("bootstrap", &said))
}

/// Has launchd stop a service and forget it, and returns once it has gone, with all of its process
/// group. The property list stays.
pub async fn unload(domain: Domain, label: &str) -> io::Result<()> {
    let Some(loaded) = look(domain, label).await? else {
        return Ok(());
    };
    let group = match loaded.process {
        Some(process) => owner_of_group(process).await?.map(|uid| (process, uid)),
        None => None,
    };
    // What it says is not to be relied on: it returns before the service has gone, and can say then
    // that this is still in progress.
    let (_, said) = call(&["bootout", &domain.target(label)]).await?;
    let given_up = Instant::now() + STOP_GRACE + MORE;
    while look(domain, label).await?.is_some() {
        if Instant::now() > given_up {
            return Err(refused("bootout", &said));
        }
        sleep(LOOK_EVERY).await;
    }
    // launchd kills the process and only asks the others in its group (spike S-1).
    if let Some((group, uid)) = group
        && (domain == Domain::System || domain == Domain::Session(uid))
    {
        kill_group(group, uid).await?;
    }
    Ok(())
}

/// Whose a process is, if it leads a process group.
async fn owner_of_group(process: i32) -> io::Result<Option<u32>> {
    let process = process.to_string();
    let (_, said) = run("/bin/ps", &["-o", "uid=,pgid=", "-p", &process]).await?;
    let mut words = said.split_whitespace();
    let (uid, group) = (words.next(), words.next());
    // The user nobody has a number that some programs show as a negative one.
    let uid = uid.and_then(|uid| uid.parse::<i64>().ok());
    let uid = uid.and_then(|uid| u32::try_from(uid & 0xffff_ffff).ok());
    Ok(uid.filter(|_| group == Some(&process)))
}

/// Kills what is left of a process group, with no more rights than its processes had. So even if the
/// number were somebody else's by now, nothing of theirs is killed.
async fn kill_group(group: i32, uid: u32) -> io::Result<()> {
    let group = format!("-{group}");
    if uid == 0 {
        run("/bin/kill", &["-KILL", "--", &group]).await?;
        return Ok(());
    }
    let command = crate::Command {
        user: exec::RunAs::Id(uid),
        program: "/bin/kill".into(),
        args: ["-KILL", "--", &group].map(Into::into).to_vec(),
        env: crate::Environment::new(),
        working_dir: "/".into(),
    };
    // It fails if nothing is left.
    let killed = super::exec::run(command).await;
    killed.map(|_| ()).map_err(io::Error::other)
}

/// Writes a property list that only root can change. It has its name only once it is whole. `mode` says
/// who may read it.
pub fn write(path: &Path, text: &str, mode: u32) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new(AT_BOOT));
    clear_unfinished(dir)?;
    let mut file = tempfile::Builder::new()
        .prefix(UNFINISHED)
        .permissions(Permissions::from_mode(0o600))
        .tempfile_in(dir)?;
    file.write_all(text.as_bytes())?;
    file.as_file()
        .set_permissions(Permissions::from_mode(mode))?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    sync(dir)
}

/// Makes sure that what was done in a directory lasts, also through a power cut.
pub fn sync(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

/// The names of the files in a directory. One that is not there has none.
pub fn files(dir: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(dir) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(vec![]),
        entries => entries?,
    };
    let names = entries.map(|entry| Ok(entry?.file_name().into_string().ok()));
    Ok(names
        .collect::<io::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .collect())
}

pub fn delete(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(()) => path.parent().map_or(Ok(()), sync),
    }
}

/// Of a call that was interrupted.
fn clear_unfinished(dir: &Path) -> io::Result<()> {
    for name in files(dir)? {
        if name.starts_with(UNFINISHED) {
            delete(&dir.join(name))?;
        }
    }
    Ok(())
}

fn refused(what: &str, said: &str) -> io::Error {
    let said = said.trim().lines().next_back().unwrap_or_default();
    let said = said.trim_end_matches('.');
    io::Error::other(match said {
        "" => format!("`launchctl {what}` failed"),
        said => format!("`launchctl {what}` said: {said}"),
    })
}

async fn call(args: &[&str]) -> io::Result<(Option<i32>, String)> {
    run(LAUNCHCTL, args).await
}

/// Runs one of the system's programs as whoever this is. Returns its code and all that it said.
pub async fn run(program: &str, args: &[&str]) -> io::Result<(Option<i32>, String)> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = timeout(PATIENCE, command.output())
        .await
        .map_err(|_| io::Error::other(format!("{program} did not answer")))??;
    let said = [output.stdout, output.stderr].concat();
    Ok((
        output.status.code(),
        String::from_utf8_lossy(&said).into_owned(),
    ))
}
