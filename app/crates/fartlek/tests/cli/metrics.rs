//! `fartlek metrics status`, `on` and `off`, and the page that Prometheus reads, on a simulated daemon in
//! a process of its own.

use std::collections::BTreeSet;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use fartlek_api::metrics::v1::metrics_service_server::MetricsService;
use fartlek_api::metrics::v1::{
    GetMetricsRequest, GetMetricsResponse, Metrics, TurnMetricsOffRequest, TurnMetricsOffResponse,
    TurnMetricsOnRequest, TurnMetricsOnResponse,
};
use fartlek_api::simulation::v1::tell_pretend_runner_request::Order;
use fartlek_core::pretend;
use insta::assert_snapshot;
use rustix::process::Signal;
use serde_json::Value;
use tonic::{Request, Response, Status};

use crate::harness::{ScriptedDaemon, Shown, SimulatedDaemon, fartlek, give_order};
use crate::running::{add_web, wait_until};

const ANY_PORT: [&str; 4] = ["metrics", "on", "--listen", "127.0.0.1:0"];

fn json(shown: &Shown) -> Value {
    assert_eq!(shown.code, 0, "{shown}");
    serde_json::from_str(&shown.stdout).expect("one JSON document")
}

fn status(daemon: &SimulatedDaemon) -> Value {
    json(&daemon.run(&["metrics", "status", "--json"]))
}

/// Where the page is, such as `127.0.0.1:40123`.
fn address(daemon: &SimulatedDaemon) -> String {
    let status = status(daemon);
    let url = status["url"].as_str().expect("a page");
    let address = url.strip_prefix("http://").expect("http");
    address.strip_suffix("/metrics").expect("a path").to_owned()
}

/// The page, as Prometheus gets it.
fn page(daemon: &SimulatedDaemon) -> String {
    let address = address(daemon);
    let mut stream = TcpStream::connect(&address).expect("a connection");
    let request = format!("GET /metrics HTTP/1.1\r\nHost: {address}\r\n\r\n");
    stream.write_all(request.as_bytes()).expect("sent");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an answer");
    let (head, page) = answer.split_once("\r\n\r\n").expect("a head and a page");
    assert!(head.starts_with("HTTP/1.1 200 "), "{head}");
    page.to_owned()
}

/// What the page says of this, such as `fartlek_storage_available`.
fn value(page: &str, of: &str) -> String {
    let mut lines = page.lines();
    let value = lines.find_map(|line| line.strip_prefix(of)?.strip_prefix(' '));
    value
        .unwrap_or_else(|| panic!("no {of}: {page}"))
        .to_owned()
}

/// The port is another one each time.
fn named(shown: &Shown, address: &str) -> String {
    shown.to_string().replace(address, "127.0.0.1:[PORT]")
}

#[test]
fn met_1_met_40_metrics_are_turned_on_and_off_and_stay_that_way_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    let mut story = String::new();
    let mut tell = |shown: Shown, address: &str| {
        assert_eq!(shown.code, 0, "{shown}");
        story += &named(&shown, address);
        story += "\n";
    };
    tell(daemon.run(&["metrics", "status"]), "none");
    tell(
        daemon.run(&[&ANY_PORT[..], &["--dry-run"]].concat()),
        "none",
    );
    assert_eq!(status(&daemon)["on"], false);
    let on = daemon.run(&ANY_PORT);
    let first = address(&daemon);
    tell(on, &first);
    tell(daemon.run(&["metrics", "status"]), &first);
    tell(daemon.run(&ANY_PORT), &first);
    assert_eq!(address(&daemon), first);

    daemon.end(Signal::TERM);
    let daemon = SimulatedDaemon::start_in(dir.path());
    assert!(page(&daemon).contains("fartlek_build_info{"));
    tell(daemon.run(&["metrics", "off", "--dry-run"]), "none");
    let second = address(&daemon);
    tell(daemon.run(&["metrics", "off"]), "none");
    assert!(TcpStream::connect(second).is_err());
    tell(daemon.run(&["metrics", "off"]), "none");
    daemon.end(Signal::TERM);
    let daemon = SimulatedDaemon::start_in(dir.path());
    assert_eq!(status(&daemon)["on"], false);
    assert_snapshot!(story);
}

#[test]
fn met_2_met_4_met_40_an_address_that_will_not_do_is_refused_with_the_reason() {
    let daemon = SimulatedDaemon::start();
    let on = |listen: &str| daemon.run(&["metrics", "on", "--listen", listen]);
    assert_snapshot!("not_an_address", on("localhost:10062"));
    assert_snapshot!("a_low_port", on("127.0.0.1:80"));
    assert_snapshot!("not_for_a_pretend_machine", on("0.0.0.0:10062"));
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = other.local_addr().unwrap();
    let refused = on(&taken.to_string()).to_string();
    let port = taken.port().to_string();
    assert_snapshot!("a_taken_port", refused.replace(&port, "[PORT]"));
    assert_eq!(status(&daemon)["on"], false);
}

/// The next daemon finds the port taken.
#[test]
fn met_5_doctor_says_why_metrics_are_not_served_and_everything_else_works() {
    let dir = tempfile::tempdir().unwrap();
    // Something else on this machine may be given the port in between. Then another one is tried.
    let other = loop {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let listen = free.local_addr().unwrap();
        drop(free);
        let daemon = SimulatedDaemon::start_in(dir.path());
        let on = daemon.run(&["metrics", "on", "--listen", &listen.to_string()]);
        daemon.end(Signal::TERM);
        if let (0, Ok(other)) = (on.code, TcpListener::bind(listen)) {
            break other;
        }
    };
    let daemon = SimulatedDaemon::start_in(dir.path());
    let log = daemon.logged("Could not serve metrics");
    assert!(log.contains("another program uses port"), "{log}");
    let port = other.local_addr().unwrap().port().to_string();
    let shown = daemon.run(&["metrics", "status"]).to_string();
    assert_snapshot!("not_served", shown.replace(&port, "[PORT]"));
    let found = daemon.run(&["doctor", "--json"]);
    let found: Value = serde_json::from_str(&found.stdout).expect("one JSON document");
    let found = found["findings"].as_array().expect("findings");
    assert!(found.iter().any(|it| it["rule"] == "MET-5"), "{found:?}");
    assert_eq!(daemon.run(&["ls"]).code, 0);
}

#[tokio::test]
async fn met_14_met_20_met_22_jobs_are_counted_and_nothing_private_is_on_the_page() {
    let dir = tempfile::tempdir().unwrap();
    let daemon = SimulatedDaemon::start_in(dir.path());
    daemon.adopt_ci();
    add_web(&daemon).await;
    let changed = daemon.run(&["label", "web", "--labels", "hidden-label"]);
    assert_eq!(changed.code, 0, "{changed}");
    let changed = daemon.run(&["env", "web", "HIDDEN_TOKEN=hidden-value"]);
    assert_eq!(changed.code, 0, "{changed}");
    assert_eq!(daemon.run(&ANY_PORT).code, 0);

    let failed = "fartlek_jobs_finished_total{runner=\"web\",result=\"failed\"}";
    let started = "fartlek_jobs_started_total{runner=\"web\"}";
    let busy = "fartlek_runner_state{runner=\"web\",state=\"busy\"}";
    let is = async |daemon: &SimulatedDaemon, of: &str, is: &str| {
        wait_until(of, async || value(&page(daemon), of) == is).await;
    };
    assert_eq!(value(&page(&daemon), failed), "0");
    let job = Order::StartJob("hidden-job".to_owned());
    daemon.tell("web", job).await;
    is(&daemon, busy, "1").await;
    daemon
        .tell("web", Order::FinishJob("Failed".to_owned()))
        .await;
    is(&daemon, failed, "1").await;
    let now = page(&daemon);
    assert_eq!(value(&now, started), "1");
    assert_eq!(
        value(&now, "fartlek_job_duration_seconds_count{runner=\"web\"}"),
        "1"
    );
    assert_eq!(value(&now, "fartlek_storage_available"), "1");

    // One that runs while the daemon is away is counted by the next, once.
    let job = Order::StartJob("hidden-job-2".to_owned());
    daemon.tell("web", job).await;
    is(&daemon, started, "2").await;
    daemon.end(Signal::KILL);
    let runner = dir.path().join("state/data/runners/web");
    give_order(&runner, &pretend::Order::FinishJob("Failed".to_owned()));
    let daemon = SimulatedDaemon::start_in(dir.path());
    is(&daemon, failed, "1").await;
    let now = page(&daemon);
    assert_eq!(value(&now, started), "0");
    for private in [
        "hidden",
        "pretend-person",
        "app",
        &*dir.path().to_string_lossy(),
    ] {
        assert!(!now.to_lowercase().contains(private), "{private}: {now}");
    }
    let stopped = daemon.run(&["rm", "web", "--now", "--yes"]);
    assert_eq!(stopped.code, 0, "{stopped}");
    assert!(!page(&daemon).contains("runner=\""));
}

/// Listening sockets of the daemon's process, by the system's own word.
#[cfg(target_os = "linux")]
#[test]
fn dmn_25_the_daemon_opens_no_network_port_until_metrics_are_on() {
    let daemon = SimulatedDaemon::start_with_runners();
    let ports = || {
        let process = format!("/proc/{}", daemon.pid());
        let mut own = vec![];
        for file in std::fs::read_dir(format!("{process}/fd")).unwrap() {
            // It may be closed already.
            let Ok(file) = std::fs::read_link(file.unwrap().path()) else {
                continue;
            };
            let file = file.to_string_lossy().into_owned();
            let socket = file.strip_prefix("socket:[").map(str::to_owned);
            own.extend(socket.and_then(|it| it.strip_suffix(']').map(str::to_owned)));
        }
        let mut listening = 0;
        for table in ["tcp", "tcp6", "udp", "udp6"] {
            let table = std::fs::read_to_string(format!("{process}/net/{table}"));
            for line in table.unwrap_or_default().lines().skip(1) {
                let inode = line.split_whitespace().nth(9).unwrap_or_default();
                listening += usize::from(own.iter().any(|own| own == inode));
            }
        }
        listening
    };
    assert_eq!(ports(), 0);
    assert_eq!(daemon.run(&ANY_PORT).code, 0);
    assert_eq!(ports(), 1);
    assert_eq!(daemon.run(&["metrics", "off"]).code, 0);
    assert_eq!(ports(), 0);
}

/// A machine whose address others can reach. A pretend one never is, so this one is scripted.
#[derive(Clone, Default)]
struct Reachable(Arc<Mutex<Vec<bool>>>);

#[tonic::async_trait]
impl MetricsService for Reachable {
    async fn get_metrics(
        &self,
        _request: Request<GetMetricsRequest>,
    ) -> Result<Response<GetMetricsResponse>, Status> {
        Err(Status::unimplemented(""))
    }

    async fn turn_metrics_on(
        &self,
        request: Request<TurnMetricsOnRequest>,
    ) -> Result<Response<TurnMetricsOnResponse>, Status> {
        let TurnMetricsOnRequest { listen, dry_run } = request.into_inner();
        self.0.lock().expect("the calls so far").push(dry_run);
        let metrics = Metrics {
            listening: if dry_run {
                String::new()
            } else {
                listen.clone()
            },
            listen,
            why_not: String::new(),
            reachable_by_others: true,
        };
        Ok(Response::new(TurnMetricsOnResponse {
            metrics: Some(metrics),
            changed: true,
        }))
    }

    async fn turn_metrics_off(
        &self,
        _request: Request<TurnMetricsOffRequest>,
    ) -> Result<Response<TurnMetricsOffResponse>, Status> {
        Err(Status::unimplemented(""))
    }
}

#[test]
fn met_3_cli_20_an_address_that_others_can_reach_is_asked_about_first() {
    let metrics = Reachable::default();
    let daemon = ScriptedDaemon::with_metrics(metrics.clone());
    let on = ["metrics", "on", "--listen", "192.0.2.7:10062"];
    let command = |more: &[&str]| fartlek(&[&on[..], more].concat()).socket(&daemon.socket());
    assert_eq!(command(&[]).run().code, 7);
    let asked = command(&[]).typed("n\n").run();
    assert_eq!(asked.code, 7, "{asked}");
    assert_snapshot!("asked", asked);
    assert_eq!(*metrics.0.lock().unwrap(), [true, true], "nothing was done");
    let done = command(&["--yes"]).run();
    assert_eq!(done.code, 0, "{done}");
    assert_eq!(*metrics.0.lock().unwrap(), [true, true, true, false]);
}

/// The names of the metrics that a text asks for, without what a histogram adds to its own.
fn asked_for(text: &str) -> BTreeSet<&str> {
    let words = text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_');
    let names = words.filter(|word| word.starts_with("fartlek_"));
    names
        .map(|name| name.strip_suffix("_bucket").unwrap_or(name))
        .collect()
}

/// A metric that is called something else would leave a panel empty, and an alert silent.
#[test]
fn met_30_met_31_the_dashboard_and_the_alerts_ask_for_what_is_on_the_page() {
    let daemon = SimulatedDaemon::start_with_runners();
    assert_eq!(daemon.run(&ANY_PORT).code, 0);
    let page = page(&daemon);
    let there = |name: &str| page.contains(&format!("# TYPE {name} "));

    // It needs no daemon.
    let nowhere = tempfile::tempdir().unwrap();
    let printed = fartlek(&["metrics", "dashboard"])
        .socket(&nowhere.path().join("daemon.sock"))
        .run();
    assert_eq!((printed.code, &*printed.stderr), (0, ""), "{printed}");
    let dashboard: Value = serde_json::from_str(&printed.stdout).expect("one JSON document");
    assert_eq!(dashboard["__inputs"][0]["pluginId"], "prometheus");
    let asked = asked_for(&printed.stdout);
    assert_eq!(asked.len(), 6, "{asked:?}");
    for name in asked {
        assert!(there(name), "{name}: {page}");
    }
    // Each state and each result has its color there.
    let words = page.lines().filter_map(|line| {
        let (_, word) = line
            .split_once(",state=\"")
            .or(line.split_once(",result=\""))?;
        word.split('"').next()
    });
    let words: BTreeSet<_> = words.collect();
    // 10 states and 7 results, and a runner and a job can both have failed.
    assert_eq!(words.len(), 16, "{words:?}");
    for word in words {
        let quoted = format!("\"{word}\"");
        assert!(printed.stdout.contains(&quoted), "{word}");
    }

    let readme = include_str!("../../../../../README.md");
    let (_, section) = readme
        .split_once("## Watch runners in Grafana")
        .expect("the section");
    let section = section.split("\n## ").next().expect("its text");
    let asked = asked_for(section);
    assert_eq!(asked.len(), 2, "{asked:?}");
    for name in asked {
        assert!(there(name), "{name}");
    }
    for needed in [
        "alert: FartlekDoesNotAnswer",
        "scrape_configs:",
        "remote_write",
    ] {
        assert!(section.contains(needed), "{needed}");
    }
}

/// A real machine can be reached by others, so a file that says so is asked about (MET-3).
#[cfg(target_os = "linux")]
#[test]
fn met_3_met_6_applying_a_file_asks_before_others_can_read() {
    use crate::config::{directory, file};
    use crate::harness::UnsimulatedDaemon;

    let daemon = SimulatedDaemon::start_with_account();
    let real = UnsimulatedDaemon::in_front_of(&daemon);
    let text = file("[metrics]\nlisten = \"192.0.2.7:10062\"\n");
    let dir = directory(&text);
    let applied = fartlek(&["apply"])
        .socket(&real.socket())
        .in_dir(dir.path())
        .typed("n\n")
        .run();
    assert_eq!(applied.code, 7, "{applied}");
    assert_snapshot!("apply_asks", applied);
    assert_eq!(status(&daemon)["on"], false);
}
