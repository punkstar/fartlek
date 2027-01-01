//! The only place that prints. Results go to standard output and everything else to
//! standard error (CLI-1).
//!
//! `clippy.toml` refuses the other ways to print in this crate.

use std::io::{self, ErrorKind, Write};

use anstyle::{AnsiColor, Style};
use clap::Args;
use serde::Serialize;

use crate::failure::{Exit, Failure};
use crate::table::{Table, printable};
use crate::terminal::{Stream, When, rows};

const ERROR: Style = AnsiColor::Red.on_default().bold();
const WARNING: Style = AnsiColor::Yellow.on_default().bold();

/// How much is printed (CLI-7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Volume {
    /// Errors, and what was asked for in a machine's format.
    Quiet,
    Normal,
    /// Also what Fartlek is doing, and why.
    Verbose,
}

/// The options of every command that prints a result. [`Output::result`] asks for them, so
/// such a command cannot forget to accept `--json` (CLI-2).
#[derive(Args, Default)]
pub struct ResultArgs {
    /// Print the result as one JSON document.
    #[arg(long)]
    json: bool,
}

impl ResultArgs {
    pub fn is_json(&self) -> bool {
        self.json
    }
}

/// What a command found out, as a table for people and as JSON for programs.
///
/// The JSON's fields are part of the interface. Add to them, but never rename or remove
/// one (CLI-2).
pub trait Report<const COLUMNS: usize>: Serialize {
    fn table(&self) -> Table<COLUMNS>;
}

#[derive(Clone, Copy)]
pub struct Output {
    stdout: Stream,
    stderr: Stream,
    volume: Volume,
    /// Whether results are printed. Without them, everything else still is.
    results: bool,
    /// What was asked for.
    color: When,
}

#[expect(
    clippy::disallowed_methods,
    reason = "this is where printing is allowed"
)]
impl Output {
    pub fn new(color: When, volume: Volume) -> Self {
        Self {
            stdout: Stream::detect(io::stdout(), color),
            stderr: Stream::detect(io::stderr(), color),
            volume,
            color,
            results: true,
        }
    }

    /// The same, but for a command that only does a part of what another one does, which has a result
    /// of its own.
    pub fn without_results(&self) -> Self {
        Self {
            results: false,
            ..*self
        }
    }

    /// What standard output can show now, and how many lines fit on it if it is a terminal. Somebody
    /// may have made the window larger or smaller since the command started.
    pub fn stdout_now(&self) -> (Stream, Option<usize>) {
        let stream = Stream::detect(io::stdout(), self.color);
        (stream, rows(io::stdout()).filter(|_| stream.live))
    }

    pub fn is_quiet(&self) -> bool {
        self.volume == Volume::Quiet
    }

    /// Prints a command's result.
    pub fn result<const COLUMNS: usize>(
        &self,
        args: &ResultArgs,
        report: &impl Report<COLUMNS>,
    ) -> Result<(), Failure> {
        self.page(args, report, |stream| report.table().render(stream))
    }

    /// The same for a result that is not one table. Whatever `page` draws has to be safe to
    /// print: use [`printable`] for what does not go into a table.
    pub fn page(
        &self,
        args: &ResultArgs,
        json: &impl Serialize,
        page: impl FnOnce(Stream) -> String,
    ) -> Result<(), Failure> {
        if args.json {
            self.json(json)
        } else if self.volume > Volume::Quiet {
            self.document(&page(self.stdout))
        } else {
            Ok(())
        }
    }

    /// Prints the one value that was asked for, such as a number for a script to use. It is
    /// printed even with `--quiet`.
    pub fn answer(
        &self,
        args: &ResultArgs,
        json: &impl Serialize,
        text: &str,
    ) -> Result<(), Failure> {
        if args.json {
            self.json(json)
        } else {
            self.document(&format!("{text}\n"))
        }
    }

    /// Prints what a command did, in whole sentences.
    pub fn outcome(
        &self,
        args: &ResultArgs,
        json: &impl Serialize,
        text: &str,
    ) -> Result<(), Failure> {
        if args.json {
            self.json(json)
        } else if self.volume > Volume::Quiet {
            self.document(&format!("{}\n", printable(text)))
        } else {
            Ok(())
        }
    }

    fn json(&self, value: &impl Serialize) -> Result<(), Failure> {
        let json = serde_json::to_string_pretty(value)
            .map_err(|error| cannot_print(&error.to_string()))?;
        self.document(&format!("{json}\n"))
    }

    /// Prints text that is itself what was asked for, such as a script, exactly as it is.
    pub fn document(&self, text: &str) -> Result<(), Failure> {
        if !self.results {
            return Ok(());
        }
        self.bytes(text.as_bytes()).map(drop)
    }

    /// The same for what may be no text, or for a part of it, even with `--quiet`. Returns whether
    /// anyone reads on. The caller has made it safe to print if [`is_terminal`](Self::is_terminal).
    pub fn bytes(&self, bytes: &[u8]) -> Result<bool, Failure> {
        let mut stdout = io::stdout().lock();
        let written = stdout.write_all(bytes).and_then(|()| stdout.flush());
        match written {
            Ok(()) => Ok(true),
            // Whoever was reading, such as `head`, has read enough.
            Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(false),
            Err(error) => Err(cannot_print(&error.to_string())),
        }
    }

    /// Whether a person reads the results, and not a file or a program.
    pub fn is_terminal(&self) -> bool {
        self.stdout.width.is_some()
    }

    /// Whether to use colour in the terminal interface. `None` if standard output is not a terminal that
    /// it can be shown on.
    pub fn screen(&self) -> Option<bool> {
        self.stdout.live.then_some(self.stdout.color)
    }

    /// One line about something that did not stop the command.
    pub fn warn(&self, message: &str) {
        if self.volume > Volume::Quiet {
            self.note(WARNING, "warning:", &printable(message));
        }
    }

    /// One line, shown only with `--verbose`, that says what Fartlek is doing and why.
    pub fn detail(&self, message: &str) {
        if self.volume == Volume::Verbose {
            self.note(Style::new().dimmed(), "detail:", &printable(message));
        }
    }

    /// What progress is shown on.
    pub fn progress_stream(&self) -> Stream {
        self.stderr
    }

    /// Prints progress exactly as it is, unless only errors are wanted. The text comes from
    /// `checklist.rs`, which has made it safe to print.
    pub fn progress(&self, text: &str) {
        if self.volume > Volume::Quiet {
            // Progress that nobody can see is no reason to fail.
            let _ = io::stderr().write_all(text.as_bytes());
        }
    }

    /// Asks something, even with `--quiet`, because the command waits for the answer. Only `ask.rs`
    /// calls this, and `linux/making.rs`, which waits for what a person does in the browser.
    pub fn question(&self, text: &str) {
        let lines: Vec<_> = text.split('\n').map(printable).collect();
        let _ = io::stderr().write_all(lines.join("\n").as_bytes());
    }

    /// Prints why the command failed. Only `main` calls this, and `operation.rs` and
    /// `apply.rs` for each of several things that failed.
    pub fn fail(&self, failure: &Failure) -> Exit {
        let Failure {
            exit,
            what,
            why,
            next,
        } = failure;
        let message = printable(&format!("Could not {what}, because {why}."));
        let next = printable(next);
        self.note(ERROR, "error:", &format!("{message}\n  {next}"));
        *exit
    }

    /// Prints what is wrong with a file, even with `--quiet`, before [`fail`](Self::fail) says what comes
    /// of it. Only `config.rs` calls this, and has made the text safe to print.
    pub fn mistakes(&self, text: &str) {
        let _ = io::stderr().write_all(text.as_bytes());
    }

    /// Prints what the argument parser has to say. That is help or the version if it was
    /// asked for, and otherwise what is wrong with the command line, with `secrets` left out. Only
    /// `main` calls this.
    pub fn usage(&self, answer: &clap::Error, secrets: &[&str]) -> Result<(), Exit> {
        let page = answer.render();
        if answer.use_stderr() {
            let mut page = styled(&page, self.stderr);
            for secret in secrets {
                page = page.replace(secret, "[secret]");
            }
            let _ = io::stderr().write_all(page.as_bytes());
            Err(Exit::WrongCommandLine)
        } else {
            self.document(&styled(&page, self.stdout))
                .map_err(|failure| self.fail(&failure))
        }
    }

    /// Prints a command's help as what was asked for.
    pub fn help(&self, command: &mut clap::Command) -> Result<(), Failure> {
        self.document(&styled(&command.render_help(), self.stdout))
    }

    fn note(&self, style: Style, label: &str, message: &str) {
        let style = if self.stderr.color {
            style
        } else {
            Style::new()
        };
        // There is nowhere left to say that this failed.
        let _ = writeln!(io::stderr(), "{style}{label}{style:#} {message}");
    }
}

fn styled(page: &clap::builder::StyledStr, stream: Stream) -> String {
    if stream.color {
        page.ansi().to_string()
    } else {
        page.to_string()
    }
}

fn cannot_print(why: &str) -> Failure {
    Failure {
        exit: Exit::CommandFailed,
        what: "print the result".to_owned(),
        why: format!("writing to standard output failed: {why}"),
        next: "Check where the output goes, then run the command again.".to_owned(),
    }
}
