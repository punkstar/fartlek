//! The pretend `run.sh`: GitHub's runner as the shim starts it on a pretend machine.
//!
//! It is a process of its own, so that services, signals and output are real ones. It prints what
//! `specs/runners/upstream.md` says the real one prints, and stops as that does. It never talks to
//! anyone, and does what is written to [`ORDERS`] in its directory.

use std::collections::BTreeMap;
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, ErrorKind, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime};

use fartlek_core::pretend::Order;
use prost_types::Timestamp;
use tokio::signal::unix::{SignalKind, signal};

use crate::programs::LOCAL_REGISTRATION;

/// Holds one [`Order`]. The runner deletes the file once it has done what it says.
const ORDERS: &str = ".pretend-order";

/// How long a runner gets to do what it is told.
const PATIENCE: Duration = Duration::from_secs(10);

/// How often it looks whether there is an order.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// The longest first line that every system still reads in full.
const LONGEST_FIRST_LINE: usize = 120;

/// What is in the pretend `run.sh`, for a system that runs `program`, which is this one.
pub fn script(program: &Path) -> String {
    let program = program.to_string_lossy();
    let line = format!("#!{program} pretend-runner");
    if line.len() <= LONGEST_FIRST_LINE && !program.contains(char::is_whitespace) {
        return format!("{line}\n");
    }
    let quoted = program.replace('\'', r"'\''");
    format!("#!/bin/sh\nexec '{quoted}' pretend-runner \"$0\"\n")
}

/// Runs in the directory of `script` until it is told to stop, or until that directory is gone,
/// so that no pretend runner outlives its machine.
pub fn run(script: &Path) -> ExitCode {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let ended = runtime.and_then(|runtime| runtime.block_on(listen(script)));
    ended.map_or(ExitCode::FAILURE, ExitCode::from)
}

/// Gives an order to the runner in this directory, and waits until it was carried out.
pub async fn tell(dir: &Path, order: &Order) -> io::Result<()> {
    let orders = dir.join(ORDERS);
    // In one piece, so that the runner never reads half of it.
    let new = dir.join(".pretend-order.new");
    fs::write(&new, order.line())?;
    fs::rename(new, &orders)?;
    let done = async {
        while orders.exists() {
            tokio::time::sleep(LOOK_EVERY).await;
        }
    };
    if tokio::time::timeout(PATIENCE, done).await.is_err() {
        fs::remove_file(orders)?;
        return Err(io::Error::other("it does not do what it is told"));
    }
    Ok(())
}

/// The variables that its jobs get: its own, changed by the lines of the file `.env` in its directory,
/// if there is one. As with the real one, a line takes the place of a variable by that name, and one
/// without a value takes it away.
fn environment(dir: &Path) -> io::Result<BTreeMap<OsString, OsString>> {
    let mut all: BTreeMap<_, _> = env::vars_os().collect();
    let more = match fs::read_to_string(dir.join(".env")) {
        Err(error) if error.kind() == ErrorKind::NotFound => String::new(),
        more => more?,
    };
    for line in more.lines() {
        match line.split_once('=') {
            None | Some(("", _)) => {}
            Some((name, "")) => {
                all.remove(OsStr::new(name));
            }
            Some((name, value)) => {
                all.insert(name.into(), value.into());
            }
        }
    }
    Ok(all)
}

async fn listen(script: &Path) -> io::Result<u8> {
    // The other signals end it at once, as they end the real script.
    let mut interrupt = signal(SignalKind::interrupt())?;
    let dir = script.parent().unwrap_or(Path::new("."));
    // Read once, when it starts.
    let environment = environment(dir)?;
    if !LOCAL_REGISTRATION
        .iter()
        .all(|file| dir.join(file).exists())
    {
        say("An error occurred: Not configured. Run config.(sh/cmd) to configure the runner.")?;
        say("Runner listener exit with terminated error, stop the service, no retry needed.")?;
        say("Exiting runner...")?;
        return Ok(0);
    }
    say("\n√ Connected to GitHub\n")?;
    say_now("Listening for Jobs")?;

    let mut look = tokio::time::interval(LOOK_EVERY);
    let mut refuses = false;
    let mut job = None;
    loop {
        tokio::select! {
            _ = interrupt.recv() => {
                if refuses {
                    say("It was told to refuse to stop.")?;
                    continue;
                }
                say("Exiting...")?;
                finish(&mut job, "Canceled")?;
                say("Runner listener exit with 0 return code, stop the service, no retry needed.")?;
                say("Exiting runner...")?;
                return Ok(0);
            }
            _ = look.tick() => {}
        }
        if !script.exists() {
            return Ok(0);
        }
        let orders = dir.join(ORDERS);
        let order = match fs::read_to_string(&orders) {
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            order => order?,
        };
        let order = Order::parse(&order);
        match &order {
            Some(Order::StartJob(name)) => {
                say_now(&format!("Running job: {name}"))?;
                job = Some(name.clone());
            }
            Some(Order::FinishJob(result)) => finish(&mut job, result)?,
            Some(Order::RefuseToStop) => refuses = true,
            Some(Order::PrintEnvironment) => {
                for (name, value) in &environment {
                    say(&format!("{}={}", name.display(), value.display()))?;
                }
            }
            Some(Order::Print(bytes)) => {
                let mut stdout = io::stdout();
                stdout.write_all(bytes).and_then(|()| stdout.flush())?;
            }
            Some(Order::PrintLines { count, length }) => {
                let mut stdout = io::BufWriter::new(io::stdout().lock());
                for line in 1..=*count {
                    let line = format!("line {line}");
                    writeln!(stdout, "{line:.<0$}", *length as usize)?;
                }
                stdout.flush()?;
            }
            Some(Order::Cache(name)) => {
                let home = environment.get(OsStr::new("HOME"));
                let file = home.map(|home| Path::new(home).join(name));
                // A job that cannot do that goes wrong, and its runner goes on.
                match file.map(|file| fs::write(file, "cached\n")) {
                    Some(Ok(())) => {}
                    Some(Err(error)) => say(&format!("It cannot cache {name}: {error}"))?,
                    None => say("It has no home.")?,
                }
            }
            Some(Order::LoseRegistration) => {
                say("The runner no longer exists on the server. Cleaning up local configuration.")?;
                for file in LOCAL_REGISTRATION {
                    fs::remove_file(dir.join(file))?;
                }
                say("Runner listener exit with 0 return code, stop the service, no retry needed.")?;
                say("Exiting runner...")?;
            }
            Some(Order::End(_)) => {}
            None => say("It does not know that order.")?,
        }
        // Last, because it says that the order was carried out.
        fs::remove_file(orders)?;
        match order {
            Some(Order::End(code)) => return Ok(code),
            Some(Order::LoseRegistration) => return Ok(0),
            _ => {}
        }
    }
}

fn finish(job: &mut Option<String>, result: &str) -> io::Result<()> {
    let Some(job) = job.take() else {
        return Ok(());
    };
    say_now(&format!("Job {job} completed with result: {result}"))
}

fn say(line: &str) -> io::Result<()> {
    writeln!(io::stdout(), "{line}")
}

fn say_now(line: &str) -> io::Result<()> {
    // In whole seconds, and with a space where the standard has a `T`.
    let now = Timestamp {
        nanos: 0,
        ..SystemTime::now().into()
    };
    say(&format!("{}: {line}", now.to_string().replace('T', " ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_script_works_wherever_the_program_is() {
        let short = script(Path::new("/opt/fartlek"));
        assert_eq!(short, "#!/opt/fartlek pretend-runner\n");
        let spaced = script(Path::new("/it's a dir/fartlek"));
        assert!(spaced.starts_with("#!/bin/sh\n"), "{spaced}");
        assert!(
            spaced.contains(r"exec '/it'\''s a dir/fartlek' "),
            "{spaced}"
        );
        let long = script(&Path::new("/").join("a".repeat(LONGEST_FIRST_LINE)));
        assert!(long.starts_with("#!/bin/sh\n"), "{long}");
    }
}
