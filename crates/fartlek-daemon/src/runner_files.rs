//! What is done inside a runner's directory, all of it by programs that run as the runner's account.
//! What is there is deleted under the id that the directory was given to, so that this works when the
//! account's user is gone (RUN-98).
//!
//! A job can have put anything in the place of any file there, also a link to somewhere else. So
//! root never looks inside, not even whether a file is there. Of the directory itself, root does
//! two things from outside: it creates it and gives it away, and it removes it once it is empty
//! (RUN-14, RUN-64).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use fartlek_core::Secret;
use fartlek_core::operation::{Failure, Reason};
use fartlek_core::runner::{Runner, RunnerName};
use fartlek_platform::{Command, Environment, MOST_OUTPUT, Output, Platform, RunAs, User};

use crate::accounts::{Unusable, usable_user};
use crate::programs::{DELETE_ALL, FIND, LOCAL_REGISTRATION, TEST, UNLOCK_ALL};
use crate::runners::Runners;

/// The only directories in which the account's programs find others. What a runner's jobs get is
/// another matter.
const PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// How long a program may take that only looks at or marks something.
pub const MOMENT: Duration = Duration::from_secs(30);
/// How long unpacking and deleting may take.
pub const LONGEST_WRITING: Duration = Duration::from_secs(10 * 60);

/// The most that is repeated of what a program said, in characters.
const LONGEST_QUOTE: usize = 300;

/// The files of one runner, for one operation on it.
pub struct RunnerFiles {
    pub runners: Runners,
    pub platform: Platform,
    pub name: RunnerName,
    pub dir: PathBuf,
    /// What a person is told to do when something here fails, in whole sentences.
    pub again: String,
}

/// What became of a program that was to run as the account.
pub enum Ran {
    ToItsEnd(Output),
    /// It did nothing.
    Never(Failure),
    /// Nobody knows what it did. Completes "because …".
    Perhaps(String),
}

impl RunnerFiles {
    /// Who the runner's programs run as, if they may.
    pub async fn user(&self, runner: &Runner) -> Result<User, Unusable> {
        let account = runner.identity().account();
        usable_user(&*self.platform.accounts, self.runners.hub(), account).await
    }

    pub fn failed(&self, why: String) -> Failure {
        Failure {
            reason: Reason::StepFailed,
            why,
            next: self.again.clone(),
        }
    }

    /// Runs a program in the runner's directory as the runner's account, and never as root.
    pub async fn run_as_account(
        &self,
        program: impl Into<PathBuf> + Send,
        args: &[OsString],
        inputs: Environment,
        longest: Duration,
    ) -> Ran {
        let user = match self.runners.required(&self.name) {
            Err(failure) => return Ran::Never(failure),
            Ok(runner) => self.user(&runner).await,
        };
        let user = match user {
            Err(unusable) => return Ran::Never(unusable.failure(&self.name, &self.again)),
            Ok(user) => user,
        };
        let mut env = inputs;
        env.set("HOME", user.home.to_string_lossy());
        env.set("USER", &user.name);
        env.set("LOGNAME", &user.name);
        let user = RunAs::User(user.name);
        self.run(user, program.into(), args, env, longest).await
    }

    async fn run(
        &self,
        user: RunAs,
        program: PathBuf,
        args: &[OsString],
        mut env: Environment,
        longest: Duration,
    ) -> Ran {
        env.set("PATH", PATH);
        let command = Command {
            user,
            program,
            args: args.to_vec(),
            env,
            working_dir: self.dir.clone(),
        };
        let running = self.platform.exec.run(command);
        match tokio::time::timeout(longest, running).await {
            Ok(Ok(output)) => Ran::ToItsEnd(output),
            Ok(Err(error @ fartlek_platform::Error::Failed { .. })) => {
                tracing::error!(runner = %self.name, "{error}");
                Ran::Perhaps("the operating system did not say how it ended".to_owned())
            }
            Ok(Err(error)) => {
                let why = error.to_string().trim_end_matches('.').to_owned();
                Ran::Never(self.failed(format!("the daemon could not run it: {why}")))
            }
            Err(_) => Ran::Perhaps(format!(
                "it was not done after {} minutes",
                longest.as_secs().div_ceil(60)
            )),
        }
    }

    /// Runs one of the system's programs, all of which can be run again whatever became of them.
    /// `what` completes "because … failed".
    async fn run_tool(
        &self,
        what: &str,
        program: &str,
        args: &[OsString],
        longest: Duration,
    ) -> Result<Output, Failure> {
        let ran = self.run_as_account(program, args, Environment::new(), longest);
        self.to_its_end(what, ran.await)
    }

    fn to_its_end(&self, what: &str, ran: Ran) -> Result<Output, Failure> {
        match ran {
            Ran::ToItsEnd(output) => Ok(output),
            Ran::Never(failure) => Err(failure),
            Ran::Perhaps(why) => Err(self.failed(format!("{what} failed: {why}"))),
        }
    }

    fn succeeded(&self, what: &str, output: &Output) -> Result<(), Failure> {
        if output.success() {
            return Ok(());
        }
        let said = last_words(output, None).unwrap_or("it did not say why".to_owned());
        Err(self.failed(format!("{what} failed: {said}")))
    }

    pub async fn must(
        &self,
        what: &str,
        program: &str,
        args: &[OsString],
        longest: Duration,
    ) -> Result<(), Failure> {
        let output = self.run_tool(what, program, args, longest).await?;
        self.succeeded(what, &output)
    }

    /// Whether a file is in the runner's directory, as the account sees it.
    pub async fn has(&self, file: &str) -> Result<bool, Failure> {
        let what = format!("looking for {file}");
        let args = ["-f".into(), file.into()];
        match self.run_tool(&what, TEST, &args, MOMENT).await?.code {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(self.failed(format!("{what} failed"))),
        }
    }

    /// Whether the whole local registration is there.
    pub async fn is_registered(&self) -> Result<bool, Failure> {
        for file in LOCAL_REGISTRATION {
            if !self.has(file).await? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub async fn has_any_registration(&self) -> Result<bool, Failure> {
        for file in LOCAL_REGISTRATION {
            if self.has(file).await? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Deletes all that is in the directory, which has to be there. It is done under the id that the
    /// directory was given to, whoever has that now (RUN-98).
    async fn empty(&self) -> Result<(), Failure> {
        let uid = self.runners.required(&self.name)?.uid;
        let uid = uid.ok_or_else(|| self.failed(nobody_s(&self.dir)))?;
        // Neither a home nor a name, because there may be none.
        let find = async |what: &str, args: &[&str]| {
            let args: Vec<_> = args.iter().map(OsString::from).collect();
            let env = Environment::new();
            let ran = self.run(RunAs::Id(uid), FIND.into(), &args, env, LONGEST_WRITING);
            self.to_its_end(what, ran.await)
        };
        // Jobs leave directories behind that not even their owner may change, as the module cache
        // of Go is. What this does not help with, the next one says.
        find("unlocking its files", &UNLOCK_ALL).await?;
        let what = "deleting its files";
        self.succeeded(what, &find(what, &DELETE_ALL).await?)
    }

    /// Removes the directory and all that is in it, if it is there. What is in it is deleted under
    /// its owner's id, and root removes only the empty directory (RUN-64).
    pub async fn remove_directory(&self) -> Result<(), String> {
        let directories = &self.platform.directories;
        let remove = async || {
            let removed = directories.remove_empty(&self.dir).await;
            removed.map_err(|error| error.to_string().trim_end_matches('.').to_owned())
        };
        if remove().await? {
            return Ok(());
        }
        self.empty().await.map_err(|failure| failure.why)?;
        match remove().await? {
            true => Ok(()),
            false => Err(format!("something is still in {:?}", self.dir)),
        }
    }
}

/// Why nothing can be deleted in a directory that is there although nobody wrote down whose it is.
/// Completes "because …".
pub fn nobody_s(dir: &Path) -> String {
    format!("nobody wrote down which user {dir:?} belongs to")
}

/// The last thing a program said, fit to be put in a sentence. What a program prints is up to
/// whoever wrote it, so this keeps no control characters and not much text. The secret that the
/// program was given is taken out first, while it is still in one piece.
pub fn last_words(output: &Output, secret: Option<&Secret>) -> Option<String> {
    [&output.stderr, &output.stdout]
        .into_iter()
        .find_map(|printed| {
            let text = String::from_utf8_lossy(printed);
            let text = match secret {
                Some(secret) => secret.remove_from(&text),
                None => text.into_owned(),
            };
            // Only the end was kept, and it may begin in the middle of the secret.
            let whole = match printed.len() < MOST_OUTPUT {
                true => &*text,
                false => text.split_once('\n')?.1,
            };
            let line = whole
                .lines()
                .map(str::trim)
                .rfind(|line| !line.is_empty())?;
            let line = line.replace(char::is_control, "");
            let quote: String = line.chars().take(LONGEST_QUOTE).collect();
            Some(quote.trim_end_matches('.').to_owned())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_21_what_a_program_said_is_quoted_without_the_secret_and_not_at_length() {
        let secret = Secret::new("hunter2".to_owned()).unwrap();
        let quote = |stdout: &str, stderr: &str| {
            let output = Output {
                code: Some(1),
                stdout: stdout.into(),
                stderr: stderr.into(),
            };
            last_words(&output, Some(&secret))
        };
        assert_eq!(quote("out", "one\ntwo.\n\n").as_deref(), Some("two"));
        assert_eq!(
            quote("a\x1b[31mhunter2\n", " \n").as_deref(),
            Some("a[31m[secret]")
        );
        assert_eq!(quote("", ""), None);
        // The secret would be cut in two where the quote ends.
        let long = format!("{}hunter2", "a".repeat(LONGEST_QUOTE - 3));
        let long = quote("", &long).unwrap();
        assert_eq!(long.chars().count(), LONGEST_QUOTE);
        assert!(!long.contains("hun"), "{long}");
        // Only the end of a long output is there, and it begins in the middle of the secret.
        let rest = "a".repeat(MOST_OUTPUT - 7);
        assert_eq!(
            quote("", &format!("unter2\n{rest}")).unwrap().len(),
            LONGEST_QUOTE
        );
        assert_eq!(quote("", &format!("unter2 {rest}")), None);
    }
}
