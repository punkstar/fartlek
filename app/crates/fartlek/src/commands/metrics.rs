//! `fartlek metrics status`, `on`, `off` and `dashboard`

use std::path::Path;
use std::time::Duration;

use anstyle::{AnsiColor, Style};
use clap::{Args, Subcommand};
use fartlek_api::metrics::v1::metrics_service_client::MetricsServiceClient;
use fartlek_api::metrics::v1::{
    GetMetricsRequest, GetMetricsResponse, Metrics, TurnMetricsOffRequest, TurnMetricsOnRequest,
};
use fartlek_core::config::Metrics as Chosen;
use fartlek_core::metrics::Listen;
use serde::Serialize;
use tonic::transport::Channel;
use tonic::{Code, Response};

use crate::accounts::answer_within;
use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::Failure;
use crate::output::{Output, ResultArgs};
use crate::table::{Cell, Column, Table, printable};
use crate::terminal::Stream;

/// How long the daemon gets. Stopping what it serves now can take a moment.
const PATIENCE: Duration = Duration::from_secs(20);

const TURN_ON: &str = "turn metrics on";

/// What Grafana imports (MET-30). `cargo test` checks that it asks only for metrics that there are.
const DASHBOARD: &str = include_str!("metrics/dashboard.json");

#[derive(Subcommand)]
pub enum MetricsCommand {
    /// Show whether metrics are served, and where.
    Status(StatusArgs),
    /// Serve metrics on a page that Prometheus reads, from now on.
    On(OnArgs),
    /// Stop serving metrics.
    Off(OffArgs),
    /// Print a dashboard for Grafana to import.
    Dashboard(DashboardArgs),
}

#[derive(Args)]
pub struct StatusArgs {
    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct OnArgs {
    /// Where to serve them: an IP address of this machine and a port. Without this it is
    /// 127.0.0.1:10062, which only programs on this machine can reach.
    #[arg(long, value_name = "ADDRESS:PORT")]
    listen: Option<String>,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct OffArgs {
    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// It prints a file, so there is no `--json`.
#[derive(Args)]
pub struct DashboardArgs {}

/// Whether metrics are served. The fields are what `--json` prints, so they are only ever added to (CLI-2).
#[derive(Serialize)]
struct Entry {
    on: bool,
    /// The address that was chosen. `null` while metrics are off.
    listen: Option<String>,
    /// Where the page is. `null` while nobody can read it.
    url: Option<String>,
    /// Why nobody can, although metrics are on. It completes "because …".
    why_not: Option<String>,
    /// Whether other machines can reach the address.
    reachable_by_others: bool,
}

/// What `on` and `off` print.
#[derive(Serialize)]
struct Turned {
    metrics: Entry,
    /// Whether that is not how it was.
    changed: bool,
}

impl Entry {
    fn new(metrics: Metrics) -> Self {
        let some = |text: String| (!text.is_empty()).then_some(text);
        let listen = some(metrics.listen);
        Self {
            on: listen.is_some(),
            listen,
            url: some(metrics.listening).map(|address| url(&address)),
            why_not: some(metrics.why_not),
            reachable_by_others: metrics.reachable_by_others,
        }
    }

    fn page(&self, stream: Stream) -> String {
        let (word, style) = match (self.on, &self.url) {
            (false, _) => ("off", Style::new()),
            (true, Some(_)) => ("on", AnsiColor::Green.on_default()),
            (true, None) => ("on, but not served", AnsiColor::Yellow.on_default()),
        };
        let mut rows = vec![[Cell::new("Metrics"), Cell::new(word).style(style)]];
        if let Some(listen) = &self.listen {
            rows.push(["Address", listen].map(Cell::new));
        }
        if let Some(url) = &self.url {
            rows.push(["Page", url].map(Cell::new));
        }
        let table = Table {
            columns: [Column::new("PART", 2), Column::new("STATUS", 1)],
            rows,
        };
        let more = match (&self.why_not, self.on) {
            (Some(why), _) => format!(
                "Metrics cannot be served, because {why}. The daemon tries again every 30 seconds."
            ),
            (None, false) => "To turn them on, run `fartlek metrics on`.".to_owned(),
            (None, true) => return table.render(stream),
        };
        format!("{}\n{}\n", table.render(stream), printable(&more))
    }
}

pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    command: &MetricsCommand,
) -> Result<(), Failure> {
    let client = || daemon::connect(output, socket);
    match command {
        MetricsCommand::Status(args) => status(output, &client().await?, args).await,
        MetricsCommand::On(args) => on(output, &client().await?, args).await,
        MetricsCommand::Off(args) => off(output, &client().await?, args).await,
        MetricsCommand::Dashboard(DashboardArgs {}) => output.document(DASHBOARD),
    }
}

/// Whether metrics are on, and where, as a file says it. `None` if only a newer Fartlek knows that address.
pub async fn known(client: &Client, what: &str) -> Result<Option<Chosen>, Failure> {
    let mut service = service(client);
    let call = async {
        match service.get_metrics(GetMetricsRequest {}).await {
            // An older daemon serves none, and can still have a file applied (DMN-61).
            Err(status) if status.code() == Code::Unimplemented => {
                Ok(Response::new(GetMetricsResponse::default()))
            }
            answer => answer,
        }
    };
    let found = answer_within(PATIENCE, what, call).await?;
    let listen = found.metrics.unwrap_or_default().listen;
    Ok(match &*listen {
        "" => Some(Chosen::Off),
        listen => Listen::parse_for_any(listen).ok().map(Chosen::At),
    })
}

/// Makes it so. Whoever calls this has asked, if [`change`] has to be agreed to.
pub async fn choose(client: &Client, metrics: Chosen) -> Result<(), Failure> {
    match metrics {
        Chosen::At(listen) => {
            let listen = listen.to_string();
            turn_on(client, TURN_ON, &listen, false).await.map(drop)
        }
        Chosen::Off => turn_off(client, false).await.map(drop),
    }
}

/// What there is to agree to.
pub fn change(metrics: Chosen) -> Change {
    match metrics {
        Chosen::At(listen) => serving(&listen.to_string(), listen.is_reachable_by_others()),
        Chosen::Off => stopping(),
    }
}

async fn status(output: &Output, client: &Client, args: &StatusArgs) -> Result<(), Failure> {
    let mut service = service(client);
    let call = service.get_metrics(GetMetricsRequest {});
    let found = answer_within(PATIENCE, "find out whether metrics are served", call).await?;
    let entry = Entry::new(found.metrics.unwrap_or_default());
    output.page(&args.result, &entry, |stream| entry.page(stream))
}

async fn on(output: &Output, client: &Client, args: &OnArgs) -> Result<(), Failure> {
    let what = TURN_ON;
    let listen = args.listen.as_deref().unwrap_or_default();
    // Nobody is asked about something that cannot be done.
    let would = turn_on(client, what, listen, true).await?;
    if !would.changed {
        if args.dry_run.dry_run {
            return show_changes(output, &args.result, &[]);
        }
        let text = format!(
            "{} Nothing was changed.",
            served(&would.metrics, "are already")
        );
        return output.outcome(&args.result, &would, &text);
    }
    let listen_at = would.metrics.listen.as_deref().unwrap_or_default();
    let change = [serving(listen_at, would.metrics.reachable_by_others)];
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &change);
    }
    if would.metrics.reachable_by_others {
        confirm_changes(output, &args.ask, what, &change)?;
    }
    let turned = turn_on(client, what, listen, false).await?;
    output.outcome(&args.result, &turned, &served(&turned.metrics, "are now"))
}

async fn turn_on(
    client: &Client,
    what: &str,
    listen: &str,
    dry_run: bool,
) -> Result<Turned, Failure> {
    let request = TurnMetricsOnRequest {
        listen: listen.to_owned(),
        dry_run,
    };
    let mut service = service(client);
    let answer = answer_within(PATIENCE, what, service.turn_metrics_on(request)).await?;
    Ok(Turned {
        metrics: Entry::new(answer.metrics.unwrap_or_default()),
        changed: answer.changed,
    })
}

async fn off(output: &Output, client: &Client, args: &OffArgs) -> Result<(), Failure> {
    let dry_run = args.dry_run.dry_run;
    let changed = turn_off(client, dry_run).await?;
    if dry_run {
        let change = changed.then(stopping);
        return show_changes(output, &args.result, change.as_slice());
    }
    let turned = Turned {
        metrics: Entry::new(Metrics::default()),
        changed,
    };
    let text = match changed {
        true => "Metrics are off now.",
        false => "Metrics are off already. Nothing was changed.",
    };
    output.outcome(&args.result, &turned, text)
}

/// Returns whether they were on.
async fn turn_off(client: &Client, dry_run: bool) -> Result<bool, Failure> {
    let mut service = service(client);
    let call = service.turn_metrics_off(TurnMetricsOffRequest { dry_run });
    let answer = answer_within(PATIENCE, "turn metrics off", call).await?;
    Ok(answer.changed)
}

/// Where metrics are, in a sentence. `are` is the verb.
fn served(metrics: &Entry, are: &str) -> String {
    let url = metrics.url.as_deref().unwrap_or_default();
    format!("Metrics {are} at {url}.")
}

fn stopping() -> Change {
    Change {
        what: "stop serving metrics".to_owned(),
        steps: vec![],
    }
}

fn serving(listen: &str, reachable_by_others: bool) -> Change {
    let mut steps = vec![];
    if reachable_by_others {
        steps.extend([
            "let everybody who can reach that address read them: the page has no password and is not \
             encrypted"
                .to_owned(),
            "show the names of this machine's runners and accounts there, and what the runners do"
                .to_owned(),
        ]);
    }
    Change {
        what: format!("serve metrics at {}", url(listen)),
        steps,
    }
}

fn url(address: &str) -> String {
    format!("http://{address}/metrics")
}

fn service(client: &Client) -> MetricsServiceClient<Channel> {
    MetricsServiceClient::new(client.channel.clone())
}
