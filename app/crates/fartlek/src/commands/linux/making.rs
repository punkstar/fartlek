//! Making the GitHub App in the browser (LNX-36 to LNX-38).
//!
//! The person's own user does all of it but the last step. That one runs this program again as root,
//! with the key on its standard input, and installs the key keeper.

use std::io;
use std::net::IpAddr;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use fartlek_core::{Host, Target};
use fartlek_daemon::keeper::{Connected, Connection, FoundApp};
use fartlek_github::fake::{PRETEND_LOGIN, code_for};
use fartlek_github::{Anybody, Kind, Made};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use tokio::time::{Instant, sleep, timeout};

use super::page::{Back, Page, Plan, Whose};
use super::{CONNECT, Machine, failure};
use crate::failure::{Exit, Failure};
use crate::github;
use crate::output::Output;

const SUDO: &str = "/usr/bin/sudo";

/// How long the person has to press "Create". GitHub's code works for an hour.
const TO_CREATE: Duration = Duration::from_secs(30 * 60);
/// How long the command waits for the repositories to be chosen. Nothing is lost if that takes longer.
const TO_INSTALL: Duration = Duration::from_secs(5 * 60);
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// What to open to see and change which repositories an App is installed on.
pub const INSTALLATIONS: &str = "https://github.com/settings/installations";

/// What the App will be.
pub async fn plan(machine: &Machine<'_>, target: Option<&Target>) -> Result<Plan, Failure> {
    let Some(target) = target else {
        return Ok(Plan {
            whose: Whose::Person,
            whole_organisation: false,
        });
    };
    let owner = target.owner();
    let kind = anybody(machine)?.kind(owner).await;
    let kind = kind.map_err(|error| github::failure(CONNECT, &error))?;
    let is_organisation = match kind {
        Some(kind) => kind == Kind::Organisation,
        None => {
            return Err(Failure {
                exit: Exit::NoSuchThing,
                what: CONNECT.to_owned(),
                why: format!("GitHub has no account called {owner}"),
                next: "Check the name, then run the command again.".to_owned(),
            });
        }
    };
    Ok(Plan {
        whose: match is_organisation {
            true => Whose::Organisation(owner.to_owned()),
            false => Whose::Person,
        },
        // `connect <person>` is for that person's repositories.
        whole_organisation: is_organisation && matches!(target, Target::Organisation(_)),
    })
}

fn anybody(machine: &Machine<'_>) -> Result<Anybody, Failure> {
    let anybody = match &machine.fake {
        Some(socket) => Anybody::fake(socket),
        None => Anybody::new(Host::GitHubCom),
    };
    anybody.map_err(|error| github::failure(CONNECT, &error))
}

/// Makes the App, connects it, and waits a while until it is installed somewhere.
pub async fn make(
    output: &Output,
    machine: &Machine<'_>,
    plan: Plan,
    target: Option<&Target>,
    open: bool,
) -> Result<(Connected, FoundApp), Failure> {
    // All that can be found out is found out first. An App whose key is lost is of no use.
    if machine.fake.is_none() {
        same_version(&machine.program).await?;
        output.question("Installing the key of the App takes root. Nothing else does.\n");
        let allowed = run(Command::new(SUDO).env_clear().arg("-v")).await?;
        if !allowed.success() {
            return Err(Failure {
                exit: Exit::CommandFailed,
                what: CONNECT.to_owned(),
                why: "`sudo` did not give it root, which installing the App's key takes".to_owned(),
                next: "Run the command again at a terminal, as a user who may use `sudo`. Nothing was \
                       made on GitHub."
                    .to_owned(),
            });
        }
    }
    let (permission, whose) = (plan.permission(), plan.whose.clone());
    let code = machine.fake.as_ref().map(|_| {
        // Whoever it is for would be signed in there.
        code_for(target.map_or(PRETEND_LOGIN, Target::owner))
    });
    let page = Page::serve(plan, code).await;
    let mut page = page.map_err(|error| failed(format!("a page could not be served: {error}")))?;
    show(output, &page, permission, open).await;

    let back = timeout(TO_CREATE, page.next()).await.ok().flatten();
    let back = back.ok_or_else(|| Failure {
        exit: Exit::CommandFailed,
        what: CONNECT.to_owned(),
        why: "nobody pressed “Create GitHub App” for half an hour".to_owned(),
        next: "Run the command again when you have time for it.".to_owned(),
    })?;
    let made = received(machine, target, &whose, back).await?;
    drop(page);

    output.detail("GitHub has made the App. Installing its key.");
    let connected = Connected {
        owner: made.owner.clone(),
        app: made.id.clone(),
    };
    if let Err(why) = install(machine, &connected, &made).await {
        return Err(Failure {
            next: format!(
                "Put that right. Delete the App at {}, because its key is lost, and run the command \
                 again.",
                settings(&whose, &made.slug)
            ),
            ..why
        });
    }
    let found = installed(output, machine, &made).await?;
    Ok((connected, found))
}

/// Opens the page, or says how to get to it.
async fn show(output: &Output, page: &Page, permission: &str, open: bool) {
    let address = page.address();
    let ssh = std::env::var("SSH_CONNECTION").ok();
    let opened = open && ssh.is_none() && cfg!(target_os = "macos") && {
        let opened = run(Command::new("/usr/bin/open").arg(address)).await;
        opened.is_ok_and(|status| status.success())
    };
    let start = match opened {
        true => "GitHub opens in your browser.".to_owned(),
        false => format!("Open this page in your browser:\n  {address}"),
    };
    let user = std::env::var("USER").unwrap_or_default();
    let tunnel = ssh.and_then(|ssh| tunnel(&ssh, &user, page.port()));
    let tunnel = tunnel.map_or(String::new(), |tunnel| {
        format!(
            "You are here over SSH, so first run this in another terminal on your own computer, and \
             leave it running:\n  {tunnel}\n"
        )
    });
    let again = match opened {
        true => format!(
            "If no page opened, or if GitHub had you sign in first, open this:\n  {address}\n"
        ),
        false => "If GitHub has you sign in first, open the page again after that.\n".to_owned(),
    };
    output.question(&format!(
        "{tunnel}{start}\nPress “Create GitHub App” there, then choose the repositories that get Linux \
         runners. The App is private. It gets the permission “{permission}”, which registering \
         runners takes.\n{again}"
    ));
}

/// The command that lets another computer's browser reach the page. `ssh` is what sshd says about the
/// connection: the other side's address and port, and then this one's.
fn tunnel(ssh: &str, user: &str, port: u16) -> Option<String> {
    let here: IpAddr = ssh.split(' ').nth(2)?.parse().ok()?;
    let plain = |c: u8| c.is_ascii_alphanumeric() || b"._-".contains(&c);
    let user = match !user.is_empty() && user.bytes().all(plain) {
        true => format!("{user}@"),
        false => String::new(),
    };
    Some(format!("ssh -N -L {port}:127.0.0.1:{port} {user}{here}"))
}

/// Gets the App for the code, and sends the browser on to where it is installed.
async fn received(
    machine: &Machine<'_>,
    target: Option<&Target>,
    whose: &Whose,
    back: Back,
) -> Result<Made, Failure> {
    let made = match anybody(machine)?.made(&back.code).await {
        Ok(made) => made,
        Err(error) => {
            let failure = github::failure(CONNECT, &error);
            back.say(
                "That did not work",
                "Look at the terminal for what happened.",
            );
            return Err(failure);
        }
    };
    if let Some(target) = target
        && !target.owner().eq_ignore_ascii_case(&made.owner)
    {
        back.say(
            "This is somebody else's App",
            "Look at the terminal for what to do.",
        );
        return Err(Failure {
            exit: Exit::CommandFailed,
            what: CONNECT.to_owned(),
            why: format!(
                "the App was made for {}, and can only be installed there, not for {}",
                made.owner,
                target.owner()
            ),
            next: format!(
                "Delete it at {}. Then sign in to GitHub as {}, and run the command again.",
                settings(whose, &made.slug),
                target.owner()
            ),
        });
    }
    match machine.fake {
        Some(_) => back.say(
            "Done",
            "This is a pretend machine, and there is nothing more to choose.",
        ),
        None => back.go_to(&install_page(&made.slug)),
    }
    Ok(made)
}

fn install_page(slug: &str) -> String {
    format!("https://github.com/apps/{slug}/installations/new")
}

/// The App's own page. An organisation's is elsewhere.
fn settings(whose: &Whose, slug: &str) -> String {
    match whose {
        Whose::Organisation(name) => {
            format!("https://github.com/organizations/{name}/settings/apps/{slug}")
        }
        Whose::Person => format!("https://github.com/settings/apps/{slug}"),
    }
}

async fn install(machine: &Machine<'_>, app: &Connected, made: &Made) -> Result<(), Failure> {
    if let Some(fake) = &machine.fake {
        let fake = Some(fake.clone());
        let pem = made.pem.expose();
        let connected = machine.connection.connect(app, pem, &machine.program, fake);
        return connected.await.map_err(|why| failure(CONNECT, why));
    }
    let mut command = Command::new(SUDO);
    command.env_clear().arg(&machine.program);
    command.args(["linux", "connect", "--app", &app.app]);
    command.stdin(Stdio::piped()).stdout(Stdio::null());
    let status = async {
        let mut child = command.spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            // If it has ended already, it says why itself.
            let _ = stdin.write_all(made.pem.expose().as_bytes()).await;
        }
        child.wait().await
    };
    let status = status.await.map_err(|error| cannot_run(SUDO, &error))?;
    match status.success() {
        true => Ok(()),
        false => Err(failed(
            "installing its key failed, as it says above".to_owned(),
        )),
    }
}

/// Waits until the App is installed somewhere, and says what it is.
async fn installed(
    output: &Output,
    machine: &Machine<'_>,
    made: &Made,
) -> Result<FoundApp, Failure> {
    let given_up = Instant::now() + TO_INSTALL;
    let fake = machine.fake.as_deref();
    output.question("The App is connected. Waiting until you have chosen the repositories.\n");
    loop {
        let found = Connection::check(&made.id, made.pem.expose(), fake).await;
        match found {
            Ok(found) if found.installed => return Ok(found),
            // GitHub may not know it everywhere at once, so an error may pass too.
            found if Instant::now() > given_up => {
                let found = found.map_err(|why| failure(CONNECT, why))?;
                output.warn(&format!(
                    "The App is connected, and not installed for any repository yet. Choose them at {}.",
                    install_page(&made.slug)
                ));
                return Ok(found);
            }
            _ => sleep(LOOK_EVERY).await,
        }
    }
}

/// The daemon's program is what root runs, because nobody else can change it. An older one could not
/// take the key.
async fn same_version(program: &Path) -> Result<(), Failure> {
    let said = Command::new(program).env_clear().arg("--version").output();
    let said = said
        .await
        .map_err(|error| cannot_run(&program.to_string_lossy(), &error))?;
    let said = String::from_utf8_lossy(&said.stdout);
    match said.split_whitespace().last() {
        Some(env!("CARGO_PKG_VERSION")) => Ok(()),
        _ => Err(Failure {
            exit: Exit::CommandFailed,
            what: CONNECT.to_owned(),
            why: "the installed daemon has another version than this program".to_owned(),
            next:
                "Install this one with `sudo fartlek daemon install`, then run the command again."
                    .to_owned(),
        }),
    }
}

async fn run(command: &mut Command) -> Result<ExitStatus, Failure> {
    let program = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();
    let status = command.status().await;
    status.map_err(|error| cannot_run(&program, &error))
}

fn cannot_run(program: &str, error: &io::Error) -> Failure {
    failed(format!("`{program}` could not be run: {error}"))
}

fn failed(why: String) -> Failure {
    Failure {
        exit: Exit::CommandFailed,
        what: CONNECT.to_owned(),
        why,
        next: "Put that right, then run the command again.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lnx_38_over_ssh_it_says_how_to_reach_the_page() {
        let ssh = "192.0.2.7 51234 192.0.2.10 22";
        assert_eq!(
            tunnel(ssh, "nick", 4321).as_deref(),
            Some("ssh -N -L 4321:127.0.0.1:4321 nick@192.0.2.10")
        );
        // What cannot be a name is not put into a command that somebody copies.
        let without = tunnel(ssh, "a; rm", 1).expect("a command");
        assert!(without.ends_with(" 192.0.2.10"), "{without}");
        for odd in ["", "a b", "a b $(c) d"] {
            assert_eq!(tunnel(odd, "nick", 1), None);
        }
    }
}
