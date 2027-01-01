use std::net::Ipv4Addr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::Instant;

use super::serving::{AT_ONCE, PATIENCE};
use super::*;
use crate::adding::tests::{Daemon, Machine, machine};
use crate::listening::tests::{ended, heard, started};

impl Machine {
    /// Metrics that are not part of the daemon of a test, and are on if they were.
    pub async fn metrics(&self, daemon: &Daemon) -> Metrics {
        let checks = self.checks(daemon);
        let runners = daemon.services.listener().runners().clone();
        let store = runners.store().clone();
        let source = Source {
            runners,
            storage: checks.storage,
            simulated: true,
            started_at: SystemTime::UNIX_EPOCH,
        };
        Metrics::start(store, source).await.unwrap()
    }
}

const ANY_PORT: &str = "127.0.0.1:0";

fn address(now: &Now) -> SocketAddr {
    let listening = now.listening.clone();
    listening.expect("it listens").expect("it listens")
}

async fn send(address: SocketAddr, request: &[u8]) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    // It may have been closed already.
    let _ = stream.write_all(request).await;
    read(stream).await
}

/// Everything until the other side closes the connection.
async fn read(mut stream: TcpStream) -> String {
    let mut answer = vec![];
    let _ = stream.read_to_end(&mut answer).await;
    String::from_utf8(answer).unwrap()
}

fn get(path: &str, host: &str) -> Vec<u8> {
    format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").into_bytes()
}

fn status(answer: &str) -> &str {
    answer.split(' ').nth(1).unwrap_or_default()
}

/// Tries until it works. Any program of this machine can be given the port for a moment.
async fn listens(metrics: &Metrics) {
    while metrics.facts().trouble.is_some() {
        tokio::time::sleep(Duration::from_millis(10)).await;
        metrics.try_again().await;
    }
}

/// Whether this line is on a page.
fn has(page: &str, line: &str) -> bool {
    page.lines().any(|known| known == line)
}

#[tokio::test]
async fn met_10_met_13_only_the_page_is_there_and_only_for_who_asks_for_this_machine() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let metrics = machine.metrics(&daemon).await;
    let (now, _) = metrics.turn_on(ANY_PORT, false).await.unwrap();
    let address = address(&now);

    let page = send(address, &get("/metrics", "localhost:1")).await;
    assert_eq!(status(&page), "200", "{page}");
    let head = page.split("\r\n\r\n").next().unwrap().to_lowercase();
    assert!(
        head.contains("content-type: text/plain; version=0.0.4"),
        "{head}"
    );
    assert!(page.contains("fartlek_build_info{version="), "{page}");
    // What comes after the path is not looked at.
    let page = send(address, &get("/metrics?a=b", "127.0.0.1")).await;
    assert_eq!(status(&page), "200", "{page}");

    for path in ["/", "/metrics/", "/Metrics", "/metrics/../metrics"] {
        let answer = send(address, &get(path, "127.0.0.1")).await;
        assert_eq!(status(&answer), "404", "{path}: {answer}");
    }
    let post = b"POST /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 5\r\n\r\nhello";
    let answer = send(address, post).await;
    assert_eq!(status(&answer), "405", "{answer}");
    let answer = send(address, &get("/metrics", "example.com")).await;
    assert_eq!(status(&answer), "403", "{answer}");
    assert!(!answer.contains("fartlek_"), "{answer}");
    let answer = send(address, b"GET /metrics HTTP/1.0\r\n\r\n").await;
    assert_eq!(status(&answer), "403", "{answer}");
}

#[tokio::test]
async fn met_12_too_much_or_nonsense_gets_no_page_and_hurts_nobody() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let metrics = machine.metrics(&daemon).await;
    let (now, _) = metrics.turn_on(ANY_PORT, false).await.unwrap();
    let address = address(&now);

    let filler = "a".repeat(9 * 1024);
    let long = format!("GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\nX: {filler}\r\n\r\n");
    let answer = send(address, long.as_bytes()).await;
    assert!(!answer.contains("fartlek_"), "{answer}");
    let answer = send(address, b"\x16\x03\x01\x00\xff\r\n\r\n").await;
    assert!(!answer.contains("fartlek_"), "{answer}");
    // A body that is announced and never comes is not waited for.
    let body = b"GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 1000000\r\n\r\n";
    assert_eq!(status(&send(address, body).await), "200");
}

#[tokio::test]
async fn met_12_whoever_says_nothing_takes_a_place_for_10_seconds_and_no_more() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let metrics = machine.metrics(&daemon).await;
    let (now, _) = metrics.turn_on(ANY_PORT, false).await.unwrap();
    let address = address(&now);

    let began = Instant::now();
    let mut silent = vec![];
    for _ in 0..AT_ONCE {
        silent.push(TcpStream::connect(address).await.unwrap());
    }
    // Connections are taken in the order in which they came, so all places are taken.
    assert_eq!(send(address, &get("/metrics", "127.0.0.1")).await, "");
    for stream in silent {
        assert_eq!(read(stream).await, "");
    }
    assert!(began.elapsed() >= PATIENCE);
    let answer = send(address, &get("/metrics", "127.0.0.1")).await;
    assert_eq!(status(&answer), "200", "{answer}");
}

/// A thread that is not the daemon's has nothing that could wait. There is nothing on the disk to ask.
#[tokio::test]
async fn met_11_the_page_is_written_from_memory_alone() {
    let mut heard = heard().await;
    heard.hear(started("a")).await;
    let metrics = heard.machine.metrics(&heard.daemon).await;
    let before = metrics.0.source.page();
    assert!(before.contains("runner=\"web\""), "{before}");
    let _changing = metrics.0.changing.lock().await;
    std::fs::remove_dir_all(heard.machine.dir.path()).unwrap();
    let source = metrics.0.source.clone();
    let after = std::thread::spawn(move || source.page()).join().unwrap();
    assert_eq!(after, before);
}

#[tokio::test]
async fn met_22_met_24_jobs_are_counted_once_also_when_the_daemon_was_away() {
    let mut heard = heard().await;
    let page = async |heard: &crate::listening::tests::Heard| {
        let metrics = heard.machine.metrics(&heard.daemon).await;
        metrics.0.source.page()
    };
    let text = page(&heard).await;
    assert!(
        has(&text, "fartlek_jobs_started_total{runner=\"web\"} 0"),
        "{text}"
    );
    heard.hear(started("a")).await;
    heard.hear("something else\n").await;
    heard.hear([ended("a"), started("b")].concat()).await;
    let text = page(&heard).await;
    for line in [
        "fartlek_jobs_started_total{runner=\"web\"} 2",
        "fartlek_jobs_finished_total{runner=\"web\",result=\"succeeded\"} 1",
        "fartlek_runner_state{runner=\"web\",state=\"busy\"} 1",
    ] {
        assert!(has(&text, line), "{line}: {text}");
    }

    // The next daemon begins at 0. `b` has started already, and it learns that it ended.
    let heard = heard.meanwhile([ended("b"), started("c")].concat()).await;
    heard.listen().await;
    heard.listen().await;
    let text = page(&heard).await;
    for line in [
        "fartlek_jobs_started_total{runner=\"web\"} 1",
        "fartlek_jobs_finished_total{runner=\"web\",result=\"succeeded\"} 1",
    ] {
        assert!(has(&text, line), "{line}: {text}");
    }

    let name = fartlek_core::runner::RunnerName::parse("web").unwrap();
    let runners = heard.daemon.services.listener().runners().clone();
    runners.remove(&name).await.unwrap();
    assert_eq!(runners.counting().of(&name), Default::default());
    let text = page(&heard).await;
    assert!(!text.contains("runner=\""), "{text}");
}

#[tokio::test]
async fn met_4_an_address_that_cannot_be_had_changes_nothing() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let metrics = machine.metrics(&daemon).await;
    let (before, changed) = metrics.turn_on(ANY_PORT, false).await.unwrap();
    assert!(changed);
    let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let taken = other.local_addr().unwrap().to_string();
    for dry_run in [true, false] {
        let refused = metrics.turn_on(&taken, dry_run).await;
        let Err(Problem::AddressUnavailable { why, .. }) = refused else {
            panic!("{refused:?}")
        };
        assert!(why.contains("another program"), "{why}");
        assert_eq!(metrics.now(), before);
    }
    let answer = send(address(&before), &get("/metrics", "127.0.0.1")).await;
    assert_eq!(status(&answer), "200", "{answer}");

    // Not this machine's. It is for documentation, so it is nobody's.
    let why = bind_or_why(Listen::parse("192.0.2.1:10062").unwrap()).await;
    let why = why.unwrap_err();
    assert!(why.contains("does not have the address 192.0.2.1"), "{why}");
}

#[tokio::test]
async fn met_4_an_address_that_is_in_the_way_of_the_new_one_comes_back_if_that_fails() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let metrics = machine.metrics(&daemon).await;
    let (now, _) = metrics.turn_on(ANY_PORT, false).await.unwrap();
    // The same port at another address. It is taken, or this machine does not have that address.
    let beside = format!("127.0.0.2:{}", address(&now).port());
    let _other = TcpListener::bind(&beside).await;
    let refused = metrics.turn_on(&beside, false).await;
    assert!(matches!(refused, Err(Problem::AddressUnavailable { .. })));
    let now = metrics.now();
    assert_eq!(now.listen.unwrap().to_string(), ANY_PORT);
    let answer = send(address(&now), &get("/metrics", "127.0.0.1")).await;
    assert_eq!(status(&answer), "200", "{answer}");
}

#[tokio::test]
async fn met_1_met_5_a_daemon_that_cannot_listen_works_without_and_tries_again() {
    let machine = machine().await;
    let daemon = machine.daemon().await;
    let metrics = machine.metrics(&daemon).await;
    assert_eq!(metrics.now(), Now::default());
    assert_eq!(metrics.facts().trouble, None);
    let other = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let taken = other.local_addr().unwrap();
    let listen = Listen::parse(&taken.to_string()).unwrap();
    metrics.0.store.save_metrics(Some(listen)).await.unwrap();

    let next = machine.metrics(&daemon).await;
    let (named, why) = next.facts().trouble.expect("trouble");
    assert_eq!(named, taken.to_string());
    assert!(why.contains("another program"), "{why}");
    next.try_again().await;
    assert!(next.facts().trouble.is_some());
    assert_eq!(machine.rules(&daemon).await, ["MET-5"]);

    drop(other);
    listens(&next).await;
    assert_eq!(next.facts().trouble, None);
    assert_eq!(address(&next.now()), taken);
    let answer = send(taken, &get("/metrics", "127.0.0.1")).await;
    assert_eq!(status(&answer), "200", "{answer}");

    // They stay on when the daemon stops, and off when somebody turned them off.
    next.stop().await;
    let after = machine.metrics(&daemon).await;
    listens(&after).await;
    assert_eq!(address(&after.now()), taken);
    assert!(after.turn_off(true).await.unwrap());
    assert!(after.turn_off(false).await.unwrap());
    assert!(!after.turn_off(false).await.unwrap());
    assert!(TcpStream::connect(taken).await.is_err());
    assert_eq!(machine.metrics(&daemon).await.now(), Now::default());
}
