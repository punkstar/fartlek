//! Talking to launchd, which is done through the program that Apple gives for it.
//!
//! Every service here is in the system's domain, because a user who has never signed in can have one
//! nowhere else (spike S-1).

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
const DIRECTORY: &str = "/Library/LaunchDaemons";

/// What `launchctl` ends with when launchd does not have the service.
const NO_SUCH_SERVICE: i32 = 113;

/// How long one call may take. None of them waits for a service to do anything.
const PATIENCE: Duration = Duration::from_secs(20);

/// How much longer than [`STOP_GRACE`] launchd gets to take a service away.
const MORE: Duration = Duration::from_secs(15);

const LOOK_EVERY: Duration = Duration::from_millis(100);

/// The start of the name of a file that is not whole yet. launchd takes only names that end in `.plist`.
const UNFINISHED: &str = ".fartlek-unfinished-";

/// Where the property list of a service is that starts at boot.
pub fn property_list_of(label: &str) -> PathBuf {
    Path::new(DIRECTORY).join(format!("{label}.plist"))
}

/// What launchd says about a service, if it has it. Anybody may ask.
pub async fn look(label: &str) -> io::Result<Option<Loaded>> {
    let (code, said) = call(&["print", &target(label)]).await?;
    match code {
        Some(0) => Ok(Some(launchd::read(&said))),
        Some(NO_SUCH_SERVICE) => Ok(None),
        _ => Err(refused("print", &said)),
    }
}

/// Gives launchd a service and has it start.
pub async fn load(label: &str, property_list: &Path) -> io::Result<()> {
    let Some(path) = property_list.to_str() else {
        return Err(io::Error::other(
            "the path of its property list is not text",
        ));
    };
    let (code, said) = call(&["bootstrap", "system", path]).await?;
    // It can say that it failed about one that it has.
    if code == Some(0) || look(label).await?.is_some() {
        return Ok(());
    }
    Err(refused("bootstrap", &said))
}

/// Has launchd stop a service and forget it, and returns once it has gone, with all of its process
/// group. The property list stays.
pub async fn unload(label: &str) -> io::Result<()> {
    let Some(loaded) = look(label).await? else {
        return Ok(());
    };
    let group = match loaded.process {
        Some(process) => owner_of_group(process).await?.map(|uid| (process, uid)),
        None => None,
    };
    // What it says is not to be relied on: it returns before the service has gone, and can say then
    // that this is still in progress.
    let (_, said) = call(&["bootout", &target(label)]).await?;
    let given_up = Instant::now() + STOP_GRACE + MORE;
    while look(label).await?.is_some() {
        if Instant::now() > given_up {
            return Err(refused("bootout", &said));
        }
        sleep(LOOK_EVERY).await;
    }
    // launchd kills the process and only asks the others in its group (spike S-1).
    if let Some((group, uid)) = group {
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
    clear_unfinished()?;
    let mut file = tempfile::Builder::new()
        .prefix(UNFINISHED)
        .permissions(Permissions::from_mode(0o600))
        .tempfile_in(DIRECTORY)?;
    file.write_all(text.as_bytes())?;
    file.as_file()
        .set_permissions(Permissions::from_mode(mode))?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    sync()
}

/// Makes sure that what was done in the directory lasts, also through a power cut.
pub fn sync() -> io::Result<()> {
    File::open(DIRECTORY)?.sync_all()
}

/// The names of the files in the directory.
pub fn files() -> io::Result<Vec<String>> {
    let names = fs::read_dir(DIRECTORY)?.map(|entry| Ok(entry?.file_name().into_string().ok()));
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
        Ok(()) => sync(),
    }
}

/// Of a call that was interrupted.
fn clear_unfinished() -> io::Result<()> {
    for name in files()? {
        if name.starts_with(UNFINISHED) {
            delete(&Path::new(DIRECTORY).join(name))?;
        }
    }
    Ok(())
}

fn target(label: &str) -> String {
    format!("system/{label}")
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
