//! `fartlek` with no arguments: opens the terminal interface.

use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use fartlek_api::runners::v1::{RestartRunnerRequest, StartRunnerRequest, StopRunnerRequest};
use fartlek_core::Target;
use fartlek_tui::{
    Accepted, Begun, Checked, Deed, Errand, Finding, Findings, Options, Outside, Reached, SignIn,
    Targets, TokenPage, Trouble, Unchecked,
};
use tonic::Status;

use crate::browser;
use crate::commands::rm::{How, Remover};
use crate::commands::running::{restart_one, start_one, stop_one};
use crate::commands::{accepting, add, doctor, fallback, label, repair};
use crate::daemon::{self, Client, Machine};
use crate::failure::{Exit, Failure};
use crate::github;
use crate::operation;
use crate::output::{Output, Volume};
use crate::terminal::When;

/// Whether to use colour, if there is a terminal to draw on and one to type at.
pub fn screen(output: &Output) -> Option<bool> {
    output.screen().filter(|_| std::io::stdin().is_terminal())
}

pub async fn run(color: bool, socket: Option<&Path>) -> Result<(), Failure> {
    let options = Options {
        version: daemon::CLIENT_VERSION,
        host: rustix::system::uname()
            .nodename()
            .to_string_lossy()
            .into_owned(),
        color,
    };
    let outside = Program {
        socket: socket.map(Path::to_owned),
        output: Output::new(When::Never, Volume::Quiet),
    };
    let ended = fartlek_tui::run(options, &outside).await;
    ended.map_err(|error| Failure {
        exit: Exit::CommandFailed,
        what: "show the terminal interface".to_owned(),
        why: format!("the terminal could not be used: {error}"),
        next: "Use another terminal, or a command, such as `fartlek ls`.".to_owned(),
    })
}

/// What the interface gets from the rest of this program.
struct Program {
    socket: Option<PathBuf>,
    /// Says nothing, because it would be printed over the interface.
    output: Output,
}

#[tonic::async_trait(?Send)]
impl Outside for Program {
    async fn reach(&self) -> Result<Reached, Trouble> {
        let client = daemon::connect(&self.output, self.socket.as_deref()).await;
        let client = client.map_err(trouble)?;
        let machine = (!client.info.simulated).then_some(&Machine::This);
        let differs = daemon::version_differs(&client.info.version, machine);
        Ok(Reached {
            update: differs.map(|differs| differs.next),
            info: client.info,
            channel: client.channel,
        })
    }

    async fn sign_in(&self, daemon: &Reached) -> SignIn {
        let client = client(daemon);
        match self.who_am_i(&client).await {
            Ok(login) => SignIn::As(login),
            Err(failure) if failure.exit == Exit::SignIn => SignIn::Missing(trouble(failure)),
            Err(failure) => SignIn::Unclear(trouble(failure)),
        }
    }

    async fn run_errand(&self, daemon: &Reached, errand: &Errand) -> Result<Begun, Trouble> {
        let channel = daemon.channel.clone();
        let name = errand.runner.clone();
        let what = |verb| format!("{verb} the runner `{name}`");
        let started = match &errand.deed {
            Deed::Start => {
                let what = what("start");
                let request = StartRunnerRequest {
                    name,
                    ..Default::default()
                };
                operation::started(what, start_one(channel, request)).await
            }
            &Deed::Stop { now } => {
                let what = what("stop");
                let request = StopRunnerRequest {
                    name,
                    now,
                    ..Default::default()
                };
                operation::started(what, stop_one(channel, request)).await
            }
            &Deed::Restart { now } => {
                let what = what("restart");
                let request = RestartRunnerRequest {
                    name,
                    now,
                    ..Default::default()
                };
                operation::started(what, restart_one(channel, request)).await
            }
            &Deed::Remove { now } => {
                let client = client(daemon);
                let how = How {
                    now,
                    ..How::default()
                };
                let remover = Remover::new(&self.output, &client, how);
                // Things may be different since the person was asked.
                match remover.look(&name).await {
                    Ok(look) => remover.remove(look, false).await,
                    Err(failure) => Err(failure),
                }
            }
            Deed::Repair => repair::begin(&self.output, &client(daemon), &name).await,
            Deed::Add(new) => add::start_one(&self.output, &client(daemon), &name, new).await,
            Deed::Label(labels) => {
                let client = client(daemon);
                let set = label::set_one(&self.output, &client, &name, labels).await;
                return set.map(|()| Begun::Done).map_err(trouble);
            }
            Deed::Accept(seen) => {
                let what = format!("accept {name}");
                let accepted = accepting::accept(&client(daemon), &what, seen, false).await;
                return accepted.map(|_| Begun::Done).map_err(trouble);
            }
            Deed::TakeBack(seen) => {
                let what = format!("take back that {name} was accepted");
                let (rule, account) = (&*seen.rule, &*seen.account);
                let client = client(daemon);
                let taken = accepting::take_back(&client, &what, rule, account, false);
                return taken.await.map(|_| Begun::Done).map_err(trouble);
            }
            Deed::SaveFallbackToken {
                repositories,
                org,
                token,
            } => {
                // It is taken out, so that nobody has it after this.
                let Some(token) = token.take() else {
                    return Err(Trouble::default());
                };
                let client = client(daemon);
                let saved =
                    fallback::save_pasted(&self.output, &client, repositories, *org, &token).await;
                return saved.map(|()| Begun::Done).map_err(trouble);
            }
        };
        started.map(Begun::Operation).map_err(trouble)
    }

    async fn look_at_removal(
        &self,
        daemon: &Reached,
        runners: &[String],
    ) -> Result<Vec<Vec<String>>, Trouble> {
        let client = client(daemon);
        // A job is no reason not to look. The person is asked about it.
        let how = How {
            now: true,
            ..How::default()
        };
        let remover = Remover::new(&self.output, &client, how);
        let mut steps = vec![];
        for name in runners {
            let look = remover.look(name).await.map_err(trouble)?;
            steps.push(look.steps(how));
        }
        Ok(steps)
    }

    async fn look_at_repair(
        &self,
        daemon: &Reached,
        runners: &[String],
    ) -> Result<Vec<Vec<String>>, Trouble> {
        let client = client(daemon);
        let mut steps = vec![];
        for name in runners {
            let look = repair::look(&self.output, &client, name, runners.len() == 1).await;
            steps.push(look.map_err(trouble)?.unwrap_or_default());
        }
        Ok(steps)
    }

    async fn targets(&self, daemon: &Reached) -> Result<Targets, Trouble> {
        const WHAT: &str = "list what you can add a runner for";
        let found = async {
            let connection = github::connect(&self.output, Some(&client(daemon)), WHAT).await?;
            connection.targets(WHAT).await
        };
        let found = found.await.map_err(trouble)?;
        Ok(Targets {
            names: [found.organisations, found.repositories].concat(),
            no_organisations: found.no_organisations,
        })
    }

    async fn check_target(&self, daemon: &Reached, target: &str) -> Result<Checked, Trouble> {
        let what = format!("add a runner for {target}");
        let checked = async {
            let target = Target::parse(target);
            let target = target.map_err(|invalid| Failure::invalid(&what, invalid))?;
            let connection = github::connect(&self.output, Some(&client(daemon)), &what).await?;
            let target = connection.github.check(&target).await;
            let target = target.map_err(|error| connection.failure(&what, &error))?;
            let taken = add::names_on_github(&connection, &what, &target).await?;
            let no_linux = add::check_linux(&client(daemon), &target).await;
            Ok(Checked {
                target: target.to_string(),
                taken,
                no_linux: no_linux.err().map(trouble),
            })
        };
        checked.await.map_err(trouble)
    }

    async fn token_page(
        &self,
        daemon: &Reached,
        repositories: &[String],
        org: bool,
    ) -> Result<TokenPage, Trouble> {
        let page = fallback::token_page(&self.output, &client(daemon), repositories, org).await;
        page.map_err(trouble)
    }

    async fn open(&self, address: &str) -> bool {
        browser::open(address).await
    }

    async fn check_machine(&self, _daemon: &Reached) -> Result<Findings, Trouble> {
        let found = doctor::look(&self.output, self.socket.as_deref()).await;
        let found = found.map_err(trouble)?;
        let finding = |finding: crate::findings::Finding| Finding {
            is_state_of_runner: finding.is_state_of_runner(),
            rule: finding.rule,
            what: finding.what,
            why: finding.why,
            next: finding.next,
            acceptable: finding.acceptable,
        };
        let findings = found.findings.into_iter().map(finding);
        let accepted = found.accepted.into_iter().map(|accepted| Accepted {
            finding: finding(accepted.finding),
            by: accepted.accepted_by,
            at: accepted.at,
        });
        let unchecked = found.unchecked.into_iter().map(|unchecked| Unchecked {
            rules: unchecked.rules,
            why: unchecked.why,
        });
        Ok(Findings {
            accepted: accepted.collect(),
            findings: findings.collect(),
            unchecked: unchecked.collect(),
        })
    }

    fn explain(&self, what: &str, status: &Status) -> Trouble {
        trouble(daemon::failure(what, status))
    }
}

impl Program {
    async fn who_am_i(&self, client: &Client) -> Result<String, Failure> {
        const WHAT: &str = "ask GitHub who you are";
        let connection = github::connect(&self.output, Some(client), WHAT).await?;
        let me = connection.github.who_am_i().await;
        let me = me.map_err(|error| connection.failure(WHAT, &error))?;
        Ok(me.login)
    }
}

fn client(daemon: &Reached) -> Client {
    Client {
        info: daemon.info.clone(),
        channel: daemon.channel.clone(),
    }
}

fn trouble(failure: Failure) -> Trouble {
    let Failure {
        what, why, next, ..
    } = failure;
    Trouble { what, why, next }
}
