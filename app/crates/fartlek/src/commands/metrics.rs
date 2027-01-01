//! `fartlek metrics status`, `on` and `off`

use std::path::Path;
use std::time::Duration;

use anstyle::{AnsiColor, Style};
use clap::{Args, Subcommand};
use fartlek_api::metrics::v1::metrics_service_client::MetricsServiceClient;
use fartlek_api::metrics::v1::{
    GetMetricsRequest, Metrics, TurnMetricsOffRequest, TurnMetricsOnRequest,
};
use serde::Serialize;
use tonic::transport::Channel;

use crate::accounts::answer_within;
use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::Failure;
use crate::output::{Output, ResultArgs};
use crate::table::{Cell, Column, Table, printable};
use crate::terminal::Stream;

/// How long the daemon gets. Stopping what it serves now can take a moment.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Subcommand)]
pub enum MetricsCommand {
    /// Show whether metrics are served, and where.
    Status(StatusArgs),
    /// Serve metrics on a page that Prometheus reads, from now on.
    On(OnArgs),
    /// Stop serving metrics.
    Off(OffArgs),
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
    let client = daemon::connect(output, socket).await?;
    match command {
        MetricsCommand::Status(args) => status(output, &client, args).await,
        MetricsCommand::On(args) => on(output, &client, args).await,
        MetricsCommand::Off(args) => off(output, &client, args).await,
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
    let what = "turn metrics on";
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
    let change = [change(&would.metrics)];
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
    let mut service = service(client);
    let call = service.turn_metrics_off(TurnMetricsOffRequest { dry_run });
    let changed = answer_within(PATIENCE, "turn metrics off", call)
        .await?
        .changed;
    if dry_run {
        let change = changed.then(|| Change {
            what: "stop serving metrics".to_owned(),
            steps: vec![],
        });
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

/// Where metrics are, in a sentence. `are` is the verb.
fn served(metrics: &Entry, are: &str) -> String {
    let url = metrics.url.as_deref().unwrap_or_default();
    format!("Metrics {are} at {url}.")
}

/// What there is to agree to.
fn change(metrics: &Entry) -> Change {
    let listen = metrics.listen.as_deref().unwrap_or_default();
    let mut steps = vec![];
    if metrics.reachable_by_others {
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
