//! `fartlek logs <name…>`

use std::path::Path;
use std::str::FromStr;
use std::time::SystemTime;

use clap::Args;
use fartlek_api::daemon::v1::Reason;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{LogPiece, ReadLogRequest, ReadLogResponse};
use fartlek_core::{Invalid, parse_duration};
use prost_types::Timestamp;
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tonic::{Status, Streaming};

use crate::daemon;
use crate::failure::{Exit, Failure};
use crate::output::Output;
use crate::runners::{self, NO_RUNNERS, NamesArgs};

const MISSED: &str = "Some lines are missing here. They were deleted before they could be shown, because \
                      the log has grown too much since.";

/// How much of a line is held back until its end comes, in bytes. A job can print one without an end.
const LONGEST_HELD: usize = 1024 * 1024;

#[derive(Args)]
pub struct LogsArgs {
    #[command(flatten)]
    names: NamesArgs,

    /// Go on printing as the log grows, until Ctrl-C.
    #[arg(long, short)]
    follow: bool,

    /// Start with what was printed at this time or later: how long ago, such as `10m` or `1h30m`,
    /// or a time, such as `2026-12-29T17:18:00Z`, which is in UTC unless it says otherwise.
    #[arg(long, value_name = "TIME")]
    since: Option<String>,

    /// Start with the last so many lines.
    #[arg(long, short = 'n', value_name = "NUMBER")]
    lines: Option<u64>,

    /// Begin each line with the runner's name. The lines of several runners always do.
    #[arg(long, conflicts_with = "json")]
    prefix: bool,

    /// Print one JSON document. With `--follow`, print one for each line, on a line of its own.
    #[arg(long)]
    json: bool,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &LogsArgs) -> Result<(), Failure> {
    const WHAT: &str = "read a log";
    let since = args.since.as_deref();
    let since = since.map(|since| moment(since, SystemTime::now()));
    let since = since.transpose();
    let since = since.map_err(|invalid| Failure::invalid(WHAT, invalid))?;
    let client = daemon::connect(output, socket).await?;
    let all = runners::list(&client).await?;
    let names = args.names.pick(&all)?;
    let mut logs = vec![];
    for name in &names {
        let request = ReadLogRequest {
            name: name.clone(),
            since,
            lines: args.lines,
            follow: args.follow,
        };
        let mut daemon = RunnersServiceClient::new(client.channel.clone());
        let answer = daemon.read_log(request).await;
        let log = answer.map_err(|status| daemon::failure(&reading(name), &status))?;
        logs.push((name.as_str(), log.into_inner()));
    }
    let shape = match (args.json, args.follow) {
        (true, true) => Shape::JsonLines,
        (true, false) => Shape::Json,
        (false, _) if output.is_terminal() => Shape::Terminal,
        (false, _) => Shape::Bytes,
    };
    let printer = Printer {
        output,
        args,
        since,
        shape,
    };
    match logs.pop() {
        Some((name, log)) if args.names.names_alone(name) && logs.is_empty() => {
            printer.print(name, log, args.prefix).await?;
            Ok(())
        }
        last => {
            logs.extend(last);
            printer.print_several(logs).await
        }
    }
}

/// Completes "Could not …".
fn reading(name: &str) -> String {
    format!("read the log of `{name}`")
}

type Log = Streaming<ReadLogResponse>;

/// Prints logs as the command line says.
struct Printer<'a> {
    output: &'a Output,
    args: &'a LogsArgs,
    since: Option<Timestamp>,
    shape: Shape,
}

impl Printer<'_> {
    /// Prints one after the other or, while they grow, whatever comes first. Each line says whose it
    /// is. What `--json` prints is another document than for one runner, also if a pool has only one.
    async fn print_several(&self, logs: Vec<(&str, Log)>) -> Result<(), Failure> {
        if logs.is_empty() && self.shape != Shape::Json {
            self.output.warn(NO_RUNNERS);
            return Ok(());
        }
        if self.args.follow {
            return self.follow_several(logs).await;
        }
        let is_json = self.shape == Shape::Json;
        let mut separator = "{\n\"logs\": [\n";
        for (name, log) in logs {
            if is_json && !self.output.bytes(separator.as_bytes())? {
                return Ok(());
            }
            separator = ",\n";
            if !self.print(name, log, !is_json).await? {
                return Ok(());
            }
        }
        if is_json {
            let end = if separator == ",\n" {
                "]\n}\n"
            } else {
                "{\n\"logs\": []\n}\n"
            };
            self.output.bytes(end.as_bytes())?;
        }
        Ok(())
    }

    /// Goes on until every one of these runners is removed. A line is printed once it is whole, because
    /// lines of two runners would be mixed up otherwise.
    async fn follow_several(&self, logs: Vec<(&str, Log)>) -> Result<(), Failure> {
        let mut pages: Vec<_> = logs
            .iter()
            .map(|(name, _)| (Page::new(name, self.shape, true), vec![]))
            .collect();
        let (sender, mut receiver) = mpsc::channel(logs.len());
        // They end when this returns.
        let mut readers = JoinSet::new();
        for (index, (_, mut log)) in logs.into_iter().enumerate() {
            let sender = sender.clone();
            readers.spawn(async move {
                while let Some(message) = log.message().await.transpose() {
                    let is_over = message.is_err();
                    if sender.send((index, message)).await.is_err() || is_over {
                        break;
                    }
                }
            });
        }
        drop(sender);
        while let Some((index, message)) = receiver.recv().await {
            let (page, held) = &mut pages[index];
            let name = page.runner;
            let message = message.map_err(|status| interrupted(reading(name), name, &status))?;
            if message.missed {
                self.output.warn(&format!("{name}: {MISSED}"));
            }
            for piece in &message.pieces {
                held.extend(page.add(piece));
                if (page.at_start || held.len() > LONGEST_HELD)
                    && !self.output.bytes(&std::mem::take(held))?
                {
                    return Ok(());
                }
            }
        }
        // The last line of a runner that was removed may have no end.
        for (_, held) in &pages {
            self.output.bytes(held)?;
        }
        Ok(())
    }

    /// Prints one log. Returns whether somebody still reads.
    async fn print(&self, name: &str, mut log: Log, prefix: bool) -> Result<bool, Failure> {
        let Self {
            output,
            args,
            since,
            shape,
        } = *self;
        let mut page = Page::new(name, shape, prefix);
        // Nobody reads any more once this is false.
        let mut wanted = output.bytes(page.begin().as_bytes())?;
        while wanted {
            let message = log.message().await;
            let Some(message) =
                message.map_err(|status| interrupted(reading(name), name, &status))?
            else {
                break;
            };
            if message.missed {
                output.warn(MISSED);
            }
            let text: Vec<u8> = message.pieces.iter().flat_map(|p| page.add(p)).collect();
            wanted = output.bytes(&text)?;
        }
        if wanted {
            output.bytes(page.end().as_bytes())?;
        }
        if !args.follow && page.is_empty() && args.lines != Some(0) {
            let since = since.map(|since| format!(" since {since}"));
            let since = since.unwrap_or_default();
            output.warn(&format!("{name} has printed nothing{since}."));
        }
        Ok(wanted)
    }
}

/// Reads what `--since` says.
pub fn moment(text: &str, now: SystemTime) -> Result<Timestamp, Invalid> {
    if let Some(ago) = parse_duration(text) {
        let earliest = SystemTime::UNIX_EPOCH;
        let then = now.checked_sub(ago).unwrap_or(earliest);
        return Ok(then.max(earliest).into());
    }
    Timestamp::from_str(text).map_err(|_| Invalid {
        field: "since",
        why: format!(
            "`{}` is neither a time nor how long ago",
            text.escape_default()
        ),
        next: "Write how long ago, such as `10m` or `1h30m`, or a time, such as \
               `2026-12-29T17:18:00Z`."
            .to_owned(),
    })
}

fn interrupted(what: String, name: &str, status: &Status) -> Failure {
    let why = match daemon::reason(status) {
        Some(Reason::DaemonStopping) => "the daemon stopped",
        Some(_) => return daemon::failure(&what, status),
        None => "the connection to the daemon was lost",
    };
    Failure {
        exit: Exit::DaemonUnreachable,
        what,
        why: why.to_owned(),
        next: format!(
            "The runner and its log go on without the daemon. When that runs again, see what you \
             missed with `fartlek logs {name}`."
        ),
    }
}

/// How a log is printed (RUN-72).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// Exactly the bytes that the runner printed, for a file or another program.
    Bytes,
    /// What would do something to the terminal is spelled out: a job must not be able to take it
    /// over.
    Terminal,
    Json,
    /// A document for each piece, because one that never ends is no use to anyone.
    JsonLines,
}

#[derive(Serialize)]
struct Line<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    runner: Option<&'a str>,
    /// When Fartlek got it.
    time: String,
    /// What is no text is replaced.
    text: String,
    /// Whether the line goes on in the next one of these.
    continues: bool,
}

struct Page<'a> {
    runner: &'a str,
    shape: Shape,
    prefix: bool,
    is_empty: bool,
    /// Whether the last piece ended its line.
    at_start: bool,
}

impl<'a> Page<'a> {
    fn new(runner: &'a str, shape: Shape, prefix: bool) -> Self {
        Self {
            runner,
            shape,
            prefix,
            is_empty: true,
            at_start: true,
        }
    }

    fn is_empty(&self) -> bool {
        self.is_empty
    }

    fn begin(&self) -> String {
        match self.shape {
            // A runner's name needs no escaping.
            Shape::Json => format!("{{\n  \"runner\": \"{}\",\n  \"lines\": [", self.runner),
            _ => String::new(),
        }
    }

    fn end(&self) -> &'static str {
        match (self.shape, self.is_empty) {
            (Shape::Json, true) => "]\n}\n",
            (Shape::Json, false) => "\n  ]\n}\n",
            _ => "",
        }
    }

    fn add(&mut self, piece: &LogPiece) -> Vec<u8> {
        let ends_line = !piece.continues;
        let mut page = vec![];
        if self.prefix && self.at_start {
            page.extend_from_slice(format!("{} | ", self.runner).as_bytes());
        }
        match self.shape {
            Shape::Bytes => page.extend_from_slice(&piece.text),
            Shape::Terminal => page.extend_from_slice(spelled_out(piece).as_bytes()),
            Shape::Json => {
                let comma = if self.is_empty { "" } else { "," };
                page.extend_from_slice(format!("{comma}\n    {}", json(None, piece)).as_bytes());
            }
            Shape::JsonLines => {
                let json = json(Some(self.runner), piece);
                page.extend_from_slice(format!("{json}\n").as_bytes());
            }
        }
        if ends_line && matches!(self.shape, Shape::Bytes | Shape::Terminal) {
            page.push(b'\n');
        }
        self.is_empty = false;
        self.at_start = ends_line;
        page
    }
}

/// Whether a terminal would do something else with it than show it. The last ones change the order
/// in which text is shown, so that it reads as something that it is not.
fn is_active(c: char) -> bool {
    c.is_control() && c != '\t' || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn spelled_out(piece: &LogPiece) -> String {
    let text = match piece.text.strip_suffix(b"\r") {
        // Only how some programs end their lines.
        Some(line) if !piece.continues => line,
        _ => &piece.text,
    };
    let mut shown = String::with_capacity(text.len());
    for chunk in text.utf8_chunks() {
        for c in chunk.valid().chars() {
            if is_active(c) {
                shown.extend(c.escape_default());
            } else {
                shown.push(c);
            }
        }
        for byte in chunk.invalid() {
            shown.push_str(&format!("\\x{byte:02x}"));
        }
    }
    shown
}

/// One line, which is safe to show on a terminal too.
fn json(runner: Option<&str>, piece: &LogPiece) -> String {
    let line = Line {
        runner,
        time: piece.time.map(|time| time.to_string()).unwrap_or_default(),
        text: String::from_utf8_lossy(&piece.text).into_owned(),
        continues: piece.continues,
    };
    // Text and a flag always become JSON.
    let json = serde_json::to_string(&line).unwrap_or_default();
    // JSON has to escape only the first 32 of them. The others are in no place but the text.
    let mut safe = String::with_capacity(json.len());
    for c in json.chars() {
        if is_active(c) {
            safe.push_str(&format!("\\u{:04x}", u32::from(c)));
        } else {
            safe.push(c);
        }
    }
    safe
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every byte a job could print, and text that does something.
    fn everything() -> Vec<u8> {
        let mut text: Vec<u8> = (0..=255).filter(|byte| *byte != b'\n').collect();
        text.extend("\u{9b}2J\u{202e}abc\u{2066} √ 日本".as_bytes());
        text
    }

    fn piece(text: &[u8], continues: bool) -> LogPiece {
        LogPiece {
            time: Some(Timestamp {
                seconds: 1_798_564_680,
                nanos: 123_000_000,
            }),
            text: text.to_vec(),
            continues,
        }
    }

    fn page(shape: Shape, prefix: bool, pieces: &[LogPiece]) -> Vec<u8> {
        let mut page = Page::new("web", shape, prefix);
        let mut all = page.begin().into_bytes();
        for piece in pieces {
            all.extend(page.add(piece));
        }
        all.extend(page.end().as_bytes());
        all
    }

    #[test]
    fn run_72_run_76_a_program_gets_every_byte_as_it_was_printed() {
        let pieces = [piece(&everything(), true), piece(b"end\r", false)];
        let expected = [&everything()[..], b"end\r\n"].concat();
        assert_eq!(page(Shape::Bytes, false, &pieces), expected);
    }

    #[test]
    fn run_72_run_76_nothing_that_a_job_prints_does_anything_to_a_terminal() {
        let pieces = [piece(&everything(), false), piece(b"a\x1b[1mb", true)];
        for shape in [Shape::Terminal, Shape::Json, Shape::JsonLines] {
            let shown = String::from_utf8(page(shape, false, &pieces)).unwrap();
            let active: Vec<_> = shown.chars().filter(|c| is_active(*c)).collect();
            assert!(active.iter().all(|c| *c == '\n'), "{shape:?}: {active:?}");
            assert!(shown.contains("√ 日本"), "{shape:?}: {shown}");
        }
        let line =
            |text: &[u8]| String::from_utf8(page(Shape::Terminal, false, &[piece(text, false)]));
        assert_eq!(line(b"\x1b[2J\ta\r").unwrap(), "\\u{1b}[2J\ta\n");
        assert_eq!(line(b"100%\rdone \xff").unwrap(), "100%\\rdone \\xff\n");
    }

    #[test]
    fn run_72_run_76_json_keeps_its_shape_whatever_a_job_prints() {
        let pieces = [
            piece(&everything(), true),
            piece(br#""}],"runner":"other"#, false),
        ];
        let document = page(Shape::Json, false, &pieces);
        let document: serde_json::Value = serde_json::from_slice(&document).unwrap();
        let text = String::from_utf8_lossy(&everything()).into_owned();
        assert_eq!(document["runner"], "web");
        assert_eq!(document["lines"][0]["text"], text);
        assert_eq!(document["lines"][0]["continues"], true);
        assert_eq!(document["lines"][1]["text"], r#""}],"runner":"other"#);
        assert_eq!(document["lines"][1]["time"], "2026-12-29T17:18:00.123Z");

        let lines = String::from_utf8(page(Shape::JsonLines, false, &pieces)).unwrap();
        assert_eq!(lines.lines().count(), 2);
        for line in lines.lines() {
            let line: serde_json::Value = serde_json::from_str(line).unwrap();
            assert_eq!(line["runner"], "web");
        }
        let nothing = page(Shape::Json, false, &[]);
        let nothing: serde_json::Value = serde_json::from_slice(&nothing).unwrap();
        assert_eq!(nothing["lines"], serde_json::json!([]));
    }

    #[test]
    fn run_72_the_name_is_added_on_request_once_a_line() {
        let pieces = [piece(b"a", true), piece(b"b", false), piece(b"", false)];
        assert_eq!(page(Shape::Bytes, true, &pieces), b"web | ab\nweb | \n");
    }

    #[test]
    fn run_71_since_is_how_long_ago_or_a_time() {
        let now = SystemTime::try_from(Timestamp::from_str("2026-12-29T17:18:00Z").unwrap());
        let now = now.unwrap();
        for (text, expected) in [
            ("1h30m", "2026-12-29T15:48:00Z"),
            ("99999999999d", "1970-01-01T00:00:00Z"),
            ("2026-12-29T17:18:00Z", "2026-12-29T17:18:00Z"),
            // As the runner writes it.
            ("2026-12-29 17:18:00Z", "2026-12-29T17:18:00Z"),
            ("2026-12-29T17:18:00+01:00", "2026-12-29T16:18:00Z"),
            ("2026-12-29", "2026-12-29T00:00:00Z"),
        ] {
            assert_eq!(moment(text, now).unwrap().to_string(), expected, "{text}");
        }
        for wrong in ["", "10", "yesterday", "17:18", "2026-13-29"] {
            assert!(moment(wrong, now).is_err(), "{wrong}");
        }
    }
}
