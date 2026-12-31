//! Runners' logs (RUN-70 to RUN-73), from what a real process prints to what a client gets.

use std::fs;
use std::time::{Duration, Instant, SystemTime};

use fartlek_api::daemon::v1::Reason;
use fartlek_api::runners::v1::runners_service_client::RunnersServiceClient;
use fartlek_api::runners::v1::{LogPiece, ReadLogRequest, ReadLogResponse};
use fartlek_api::simulation::v1::PrintLines;
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use prost_types::Timestamp;
use rustix::process::Signal;
use tonic::{Code, Status, Streaming};

use crate::adding::error;
use crate::harness::{SimulatedDaemon, give_order};
use crate::running::{add_web, wait_until};

/// The files of a log are this large at most.
const LARGEST: u64 = 10_000_000;

fn print(text: impl Into<Vec<u8>>) -> Order {
    Order::Print(text.into())
}

fn whole() -> ReadLogRequest {
    ReadLogRequest {
        name: "web".to_owned(),
        ..Default::default()
    }
}

fn followed() -> ReadLogRequest {
    ReadLogRequest {
        lines: Some(0),
        follow: true,
        ..whole()
    }
}

async fn ask(
    daemon: &SimulatedDaemon,
    request: ReadLogRequest,
) -> Result<Streaming<ReadLogResponse>, Status> {
    let mut client = RunnersServiceClient::new(daemon.connect().await);
    Ok(client.read_log(request).await?.into_inner())
}

/// Everything until the stream ends.
async fn read(daemon: &SimulatedDaemon, request: ReadLogRequest) -> Vec<LogPiece> {
    let mut stream = ask(daemon, request).await.expect("a log");
    let mut pieces = vec![];
    while let Some(message) = stream.message().await.expect("a clean end") {
        assert!(!message.missed);
        pieces.extend(message.pieces);
    }
    pieces
}

fn text(pieces: &[LogPiece]) -> Vec<u8> {
    let mut text = vec![];
    for piece in pieces {
        text.extend_from_slice(&piece.text);
        text.extend((!piece.continues).then_some(b'\n'));
    }
    text
}

/// Makes whole lines of pieces. A line is in several if its runner was interrupted in the middle of
/// it, which can happen at any moment, or if it is very long.
#[derive(Default)]
struct Lines {
    begun: Vec<u8>,
}

impl Lines {
    /// The lines that end in these pieces, which come after the ones before.
    fn ended_by(&mut self, pieces: Vec<LogPiece>) -> Vec<String> {
        let mut lines = vec![];
        for piece in pieces {
            self.begun.extend(piece.text);
            if !piece.continues {
                let line = std::mem::take(&mut self.begun);
                lines.push(String::from_utf8(line).expect("text"));
            }
        }
        lines
    }
}

/// Reads a followed log until this many lines have come, and checks that they are the ones that
/// [`PrintLines`] prints, with nothing after them.
async fn expect_lines(stream: &mut Streaming<ReadLogResponse>, count: usize) {
    let mut lines = Lines::default();
    let mut line = 0;
    while line < count {
        let message = stream.message().await.expect("a stream").expect("more");
        assert!(!message.missed, "after line {line}");
        for text in lines.ended_by(message.pieces) {
            line += 1;
            assert_eq!(text.trim_end_matches('.'), format!("line {line}"));
        }
    }
    assert_eq!((line, lines.begun), (count, vec![]));
}

/// The runner is interrupted in the middle of a line, on purpose.
#[tokio::test]
async fn run_70_a_line_that_was_logged_in_two_pieces_is_one_line() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    let mut stream = ask(&daemon, followed()).await.unwrap();
    daemon.tell("web", print("line 1..")).await;
    // It is seen before it has ended, so the rest is a piece of its own.
    let begun = async || text(&read(&daemon, whole()).await).ends_with(b"\nline 1..");
    wait_until("the beginning of a line", begun).await;
    daemon.tell("web", print("..\nline 2....\n")).await;
    expect_lines(&mut stream, 2).await;
}

#[tokio::test]
async fn run_71_run_72_a_client_gets_what_the_runner_printed_byte_for_byte() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    let before = SystemTime::now();
    let long = "日本".repeat(10_000);
    let printed = [
        b"\x1b[2J\x1b]0;title\x07 \xff\xfe\0 tab\t\r\n\n".as_slice(),
        long.as_bytes(),
        b"\nno end yet",
    ]
    .concat();
    let mut stream = ask(&daemon, followed()).await.unwrap();
    daemon.tell("web", print(printed.clone())).await;
    let mut pieces = vec![];
    while !text(&pieces).ends_with(b"no end yet") {
        pieces.extend(stream.message().await.unwrap().unwrap().pieces);
    }
    assert_eq!(text(&pieces), printed);
    for piece in &pieces {
        assert!(piece.text.len() <= 8 * 1024);
        assert!(std::str::from_utf8(&piece.text).is_ok() || piece.text.contains(&0xff));
        let time = SystemTime::try_from(piece.time.unwrap()).unwrap();
        // A log has milliseconds and no less.
        assert!(time + Duration::from_millis(1) > before && time <= SystemTime::now());
    }
    // Without following it is the same, after what was there before.
    let all = text(&read(&daemon, whole()).await);
    assert!(all.starts_with("\n√ Connected to GitHub\n".as_bytes()));
    assert!(all.ends_with(&printed));
}

#[tokio::test]
async fn run_71_run_75_since_and_lines_choose_where_to_start() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    daemon.tell("web", print("early\n")).await;
    let early = async || text(&read(&daemon, whole()).await).ends_with(b"early\n");
    wait_until("early", early).await;
    tokio::time::sleep(Duration::from_millis(5)).await;
    // These have no time of their own, and one lies about it.
    let since = Some(Timestamp::from(SystemTime::now()));
    let later = "1999-12-31 23:59:59Z: late\nlater\nlatest\n";
    daemon.tell("web", print(later)).await;
    let there = async || text(&read(&daemon, whole()).await).ends_with(b"latest\n");
    wait_until("latest", there).await;

    let get = async |since, lines| {
        let request = ReadLogRequest {
            since,
            lines,
            ..whole()
        };
        String::from_utf8(text(&read(&daemon, request).await)).unwrap()
    };
    assert_eq!(get(since, None).await, later);
    assert_eq!(get(since, Some(1)).await, "latest\n");
    assert_eq!(get(since, Some(50)).await, later);
    assert_eq!(get(None, Some(4)).await, format!("early\n{later}"));
    assert_eq!(get(None, Some(0)).await, "");
    let tomorrow = SystemTime::now() + Duration::from_secs(86_400);
    assert_eq!(get(Some(tomorrow.into()), None).await, "");
}

/// More than all files hold, as fast as the runner can print it. One client keeps up. The other
/// does not read, which holds up neither the runner nor the daemon.
#[tokio::test]
async fn run_70_run_71_run_77_dmn_51_following_survives_rotation_and_a_slow_client_holds_up_nobody()
{
    const COUNT: u32 = 100_000;
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    let mut quick = ask(&daemon, followed()).await.unwrap();
    let mut slow = ask(&daemon, followed()).await.unwrap();
    for _ in 0..5 {
        let lines = PrintLines {
            count: COUNT,
            length: 130,
        };
        let (_, ()) = tokio::join!(
            daemon.tell("web", Order::PrintLines(lines)),
            expect_lines(&mut quick, COUNT as usize),
        );
        let asked = Instant::now();
        assert_eq!(daemon.run(&["ls"]).code, 0);
        assert!(asked.elapsed() < Duration::from_secs(5));
    }
    let logs = daemon.dir().join("state/data/logs/web");
    let sizes = fs::read_dir(logs).unwrap().map(|file| {
        let file = file.unwrap().metadata().unwrap();
        file.len()
    });
    let sizes: Vec<_> = sizes.filter(|size| *size > 0).collect();
    assert_eq!(sizes.len(), 5);
    assert!(sizes.iter().all(|size| *size <= LARGEST), "{sizes:?}");

    // It is told, once, and then gets the rest up to the last line.
    let mut missed = 0;
    let mut lines = Lines::default();
    let mut last = String::new();
    let end = format!("line {COUNT}");
    let mut ends = 0;
    while missed == 0 || !last.starts_with(&end) {
        let message = slow.message().await.unwrap().unwrap();
        if message.missed {
            missed += 1;
            // The rest of the line that had begun may be among what is missing.
            lines = Lines::default();
        }
        for line in lines.ended_by(message.pieces) {
            last = line;
            ends += usize::from(last.starts_with(&end));
        }
    }
    assert_eq!(missed, 1);
    assert!(ends >= 1);
}

/// The shim writes the log, so nothing depends on a daemon.
#[tokio::test]
async fn run_70_dmn_6_what_a_runner_prints_while_no_daemon_runs_is_kept() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    add_web(&daemon).await;
    let mut stream = ask(&daemon, followed()).await.unwrap();
    daemon.end(Signal::KILL);
    assert!(stream.message().await.is_err());

    // Enough for more than one file.
    let runner = dir.path().join("state/data/runners/web");
    let lines = fartlek_core::pretend::Order::PrintLines {
        count: 100_000,
        length: 130,
    };
    give_order(&runner, &lines);
    let order = runner.join(".pretend-order");
    wait_until("printing", async || !order.exists()).await;

    let daemon = SimulatedDaemon::start_in(dir.path());
    let request = ReadLogRequest {
        follow: true,
        ..whole()
    };
    let mut stream = ask(&daemon, request).await.unwrap();
    let mut lines = Lines::default();
    // The first message begins with what the runner says when it starts.
    let first = stream.message().await.unwrap().unwrap();
    let mut said = lines.ended_by(first.pieces);
    let ready = said.iter().position(|line| line.ends_with("for Jobs"));
    said.drain(..=ready.unwrap());
    let mut line = 0;
    loop {
        for text in said {
            line += 1;
            assert_eq!(text.trim_end_matches('.'), format!("line {line}"));
            assert_eq!(text.len(), 130);
        }
        if line >= 100_000 {
            break;
        }
        said = lines.ended_by(stream.message().await.unwrap().unwrap().pieces);
    }
    assert_eq!((line, lines.begun), (100_000, vec![]));
}

#[tokio::test]
async fn run_71_following_goes_on_while_the_runner_is_stopped_and_ends_with_the_daemon() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    let mut stream = ask(&daemon, followed()).await.unwrap();
    for command in [&["stop", "web", "--now"][..], &["start", "web"]] {
        assert_eq!(daemon.run(command).code, 0);
    }
    let mut pieces = vec![];
    let mut said = String::new();
    // What it says when it starts first may still have been to come when this began to follow.
    while !(said.contains("Exiting runner") && said.ends_with("Listening for Jobs\n")) {
        pieces.extend(stream.message().await.unwrap().unwrap().pieces);
        said = String::from_utf8(text(&pieces)).unwrap();
    }
    assert!(said.contains("Exiting runner...\n\n√ Connected"), "{said}");

    // Beside this, because the client has to hear of it.
    let asked = Instant::now();
    let ended = tokio::task::spawn_blocking(move || daemon.end(Signal::TERM));
    let status = stream.message().await.unwrap_err();
    assert_eq!(error(&status).reason(), Reason::DaemonStopping);
    let ended = ended.await.unwrap();
    assert!(ended.status.success(), "{}", ended.log);
    let waited = asked.elapsed();
    assert!(waited < Duration::from_secs(4), "it was kept from stopping");
}

#[tokio::test]
async fn dmn_31_what_cannot_be_read_is_refused() {
    let daemon = SimulatedDaemon::start_with_runners();
    let request = ReadLogRequest {
        name: "absent".to_owned(),
        ..Default::default()
    };
    let refused = ask(&daemon, request).await.unwrap_err();
    assert_eq!(error(&refused).reason(), Reason::NoSuchRunner);
    let request = ReadLogRequest {
        since: Some(Timestamp {
            seconds: i64::MAX,
            nanos: 0,
        }),
        ..whole()
    };
    let refused = ask(&daemon, request).await.unwrap_err();
    assert_eq!(refused.code(), Code::InvalidArgument);
    assert_eq!(error(&refused).field, "since");
    // One that was never started has printed nothing.
    assert!(read(&daemon, whole()).await.is_empty());
}

#[tokio::test]
async fn run_73_the_runner_s_own_diagnostic_logs_stay_where_they_are() {
    let daemon = SimulatedDaemon::start_with_account();
    add_web(&daemon).await;
    let diagnostics = daemon.dir().join("state/data/runners/web/_diag");
    let file = diagnostics.join("Runner_20261229-171800-utc.log");
    fs::create_dir(&diagnostics).unwrap();
    let said = "[2026-12-29 17:18:00Z INFO Listener] Running job: not one\n";
    fs::write(&file, said).unwrap();
    daemon.tell("web", print("printed\n")).await;
    let printed = async || text(&read(&daemon, whole()).await).ends_with(b"printed\n");
    wait_until("printed", printed).await;
    let log = String::from_utf8(text(&read(&daemon, whole()).await)).unwrap();
    assert!(!log.contains("not one"), "{log}");
    assert_eq!(fs::read_to_string(&file).unwrap(), said);
    assert_eq!(fs::read_dir(diagnostics).unwrap().count(), 1);
}

mod command {
    use insta::assert_snapshot;
    use serde_json::Value;

    use super::*;

    /// Prints this, and waits until it is in the log. It has to end a line.
    async fn has_printed(daemon: &SimulatedDaemon, printed: &str) {
        daemon.tell("web", print(printed)).await;
        let there = async || daemon.runner_log("web").ends_with(printed);
        wait_until("being in the log", there).await;
    }

    #[tokio::test]
    async fn run_71_run_72_it_prints_the_log_from_where_it_is_told_to() {
        let daemon = SimulatedDaemon::start_with_account();
        add_web(&daemon).await;
        has_printed(&daemon, "one\ntwo √\nthree\n").await;
        assert_snapshot!("lines", daemon.run(&["logs", "web", "--lines", "2"]));
        assert_snapshot!(
            "prefix",
            daemon.run(&["logs", "web", "--lines", "2", "--prefix"])
        );
        let all = daemon.run(&["logs", "web"]);
        assert_eq!(all.stdout, daemon.runner_log("web"), "{all}");
        let recent = daemon.run(&["logs", "web", "--since", "1h", "--quiet"]);
        assert_eq!(recent.stdout, all.stdout);

        // A script gets one document.
        let shown = daemon.run(&["logs", "web", "-n", "2", "--json"]);
        assert_eq!(shown.code, 0, "{shown}");
        let shown: Value = serde_json::from_str(&shown.stdout).expect("one JSON document");
        assert_eq!(shown["runner"], "web");
        let lines = shown["lines"].as_array().unwrap();
        let texts: Vec<_> = lines.iter().map(|line| &line["text"]).collect();
        assert_eq!(texts, ["two √", "three"]);
        let time = lines[0]["time"].as_str().unwrap();
        let since = daemon.run(&["logs", "web", "--since", time]);
        assert!(since.stdout.ends_with("two √\nthree\n"), "{since}");
    }

    #[tokio::test]
    async fn run_72_run_76_a_job_cannot_take_over_the_terminal_of_whoever_reads_its_log() {
        let daemon = SimulatedDaemon::start_with_account();
        add_web(&daemon).await;
        // It clears the screen, changes the title, hides what it says and rings.
        let hostile = "\x1b[2J\x1b]0;owned\x07\x1b[8mhidden\rover\u{9b}1A\u{202e}\tend\r\n";
        has_printed(&daemon, hostile).await;
        let args = ["logs", "web", "--lines", "1"];
        assert_snapshot!("terminal", daemon.command(&args).on_terminal(80).run());
        // Another program gets what was printed. The harness takes the last `\r` for a terminal's.
        let shown = daemon.run(&args);
        assert_eq!(shown.stdout, hostile.replace("\r\n", "\n"));
    }

    #[tokio::test]
    async fn cli_9_run_71_it_follows_until_the_daemon_stops_and_says_how_to_go_on() {
        let daemon = SimulatedDaemon::start_with_account();
        add_web(&daemon).await;
        has_printed(&daemon, "before\n").await;
        let args = ["logs", "web", "--follow", "--lines", "1"];
        let text = daemon.command(&args).start();
        let json = daemon.command(&[&args[..], &["--json"]].concat()).start();
        text.wait_for("before\n");
        json.wait_for("before");
        has_printed(&daemon, "after\n").await;
        text.wait_for("after\n");
        json.wait_for("after");
        assert!(daemon.end(Signal::TERM).status.success());
        assert_snapshot!("daemon_stopped", text.finish());
        let json = json.finish();
        assert_eq!(json.code, 3, "{json}");
        let lines = json.stdout.lines();
        let lines = lines.map(|line| serde_json::from_str::<Value>(line).expect("a document"));
        let texts: Vec<_> = lines.map(|line| line["text"].clone()).collect();
        assert_eq!(texts, ["before", "after"]);
    }

    #[test]
    fn cli_10_cli_12_what_cannot_be_printed_is_explained() {
        let daemon = SimulatedDaemon::start_with_runners();
        assert_snapshot!("nothing", daemon.run(&["logs", "web"]));
        assert_snapshot!("nothing_json", daemon.run(&["logs", "web", "--json"]));
        assert_snapshot!("mistyped", daemon.run(&["logs", "webb"]));
        assert_snapshot!("not_a_time", daemon.run(&["logs", "web", "--since", "10"]));
    }
}
