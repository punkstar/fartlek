//! `fartlek storage status` and `init`

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use fartlek_api::storage::v1::InitStorageRequest;
use fartlek_core::storage::StorageRoot;
use serde::Serialize;

use crate::accounts::answer_within;
use crate::ask::{AskArgs, Change, DryRunArgs, confirm_changes, show_changes};
use crate::daemon::{self, Client};
use crate::failure::{Exit, Failure};
use crate::output::{Output, ResultArgs};
use crate::storage::{self, Check, Entry, PATIENCE};
use crate::table::{Cell, Column, Table, printable};
use crate::terminal::Stream;

#[derive(Subcommand)]
pub enum StorageCommand {
    /// Show where runners' files are, and check whether runners can work there, also after a restart.
    Status(StatusArgs),
    /// Have runners' files go into another directory, which may be on another volume. There can be no
    /// runners yet, and no accounts that Fartlek created.
    Init(InitArgs),
}

#[derive(Args)]
pub struct StatusArgs {
    #[command(flatten)]
    result: ResultArgs,
}

#[derive(Args)]
pub struct InitArgs {
    /// The directory, by its whole path. It has to be there, and to be empty or a storage root of
    /// Fartlek's already.
    path: PathBuf,

    #[command(flatten)]
    dry_run: DryRunArgs,

    #[command(flatten)]
    ask: AskArgs,

    #[command(flatten)]
    result: ResultArgs,
}

/// What `init` prints.
#[derive(Serialize)]
struct Chosen {
    storage: Entry,
    /// Whether it is another one than before.
    changed: bool,
    /// The one before. `null` if nothing changed.
    previous_path: Option<String>,
}

pub async fn run(
    output: &Output,
    socket: Option<&Path>,
    command: &StorageCommand,
) -> Result<(), Failure> {
    let client = daemon::connect(output, socket).await?;
    match command {
        StorageCommand::Status(args) => status(output, &client, args).await,
        StorageCommand::Init(args) => init(output, &client, args).await,
    }
}

/// What `status` prints.
#[derive(Serialize)]
struct Shown {
    #[serde(flatten)]
    storage: Entry,
    /// `null` if the daemon is an older one that makes none.
    checks: Option<Vec<Check>>,
}

impl Shown {
    fn page(&self, stream: Stream) -> String {
        let mut page = self.table().render(stream);
        let checks = self.checks.as_deref().unwrap_or_default();
        for paragraph in storage::paragraphs(checks) {
            page += &format!("\n{}\n", printable(&paragraph));
        }
        page
    }

    fn table(&self) -> Table<2> {
        let storage = &self.storage;
        let (marker, style) = storage.marker_words();
        let volume = storage.volume.as_ref().map(storage::OnVolume::words);
        let mut table = Table {
            columns: [Column::new("PART", 2), Column::new("STATUS", 1)],
            rows: vec![
                ["Path", &storage.path].map(Cell::new),
                ["Id", storage.id.as_deref().unwrap_or("none yet")].map(Cell::new),
                ["Volume", volume.as_deref().unwrap_or("not known")].map(Cell::new),
                [Cell::new("Marker"), Cell::new(marker).style(style)],
            ],
        };
        let checks = self.checks.iter().flatten();
        table.rows.extend(checks.map(|check| {
            let answer = Cell::new(&check.answer).style(check.style());
            [Cell::new(&check.title), answer]
        }));
        table
    }
}

async fn status(output: &Output, client: &Client, args: &StatusArgs) -> Result<(), Failure> {
    let shown = Shown {
        storage: storage::get(client).await?,
        checks: storage::check(client).await?,
    };
    output.page(&args.result, &shown, |stream| shown.page(stream))?;
    // The first check says the same, if there are any.
    if let (None, Some(warning)) = (&shown.checks, shown.storage.warning()) {
        output.warn(&warning);
    }
    Ok(())
}

async fn init(output: &Output, client: &Client, args: &InitArgs) -> Result<(), Failure> {
    let what = making(&args.path.display().to_string());
    let path = args.path.to_str().ok_or_else(|| Failure {
        exit: Exit::WrongCommandLine,
        what: what.clone(),
        why: "its path is not text".to_owned(),
        next: "Choose a directory with another name.".to_owned(),
    })?;
    // Nobody is asked about something that cannot be done.
    let (would, warnings) = ask(client, &what, path, true).await?;
    if !would.changed {
        let text = format!(
            "{} is the storage root already. Nothing was changed.",
            would.storage.path
        );
        if args.dry_run.dry_run {
            return show_changes(output, &args.result, &[]);
        }
        return output.outcome(&args.result, &would, &text);
    }
    for warning in warnings {
        output.warn(&warning);
    }
    let changes = [change(&would)];
    if args.dry_run.dry_run {
        return show_changes(output, &args.result, &changes);
    }
    confirm_changes(output, &args.ask, &what, &changes)?;
    let (chosen, _) = ask(client, &what, path, false).await?;
    let Entry { path, .. } = &chosen.storage;
    let mut text = format!("Runners' files now go into {path}.");
    if let Some(previous) = chosen.previous_path.as_ref().filter(|was| *was != path) {
        text += &format!(" {previous} was left as it is.");
    }
    output.outcome(&args.result, &chosen, &text)
}

/// Has the daemon say what `fartlek storage init` would do with this directory, for a command that chooses
/// it. If the daemon would refuse it, this fails and says why. Also returns what to warn of.
pub async fn would(client: &Client, root: &StorageRoot) -> Result<(Change, Vec<String>), Failure> {
    let path = root.path().to_string_lossy();
    let (would, warnings) = ask(client, &making(&path), &path, true).await?;
    Ok((change(&would), warnings))
}

/// Has the daemon choose the storage root, for a command that has asked already.
pub async fn choose(client: &Client, root: &StorageRoot) -> Result<(), Failure> {
    let path = root.path().to_string_lossy();
    ask(client, &making(&path), &path, false).await.map(drop)
}

fn making(path: &str) -> String {
    format!("make {path} the storage root")
}

/// Has the daemon choose the storage root, or say what would come of it.
async fn ask(
    client: &Client,
    what: &str,
    path: &str,
    dry_run: bool,
) -> Result<(Chosen, Vec<String>), Failure> {
    let request = InitStorageRequest {
        path: path.to_owned(),
        dry_run,
    };
    let mut service = storage::service(client);
    let answer = answer_within(PATIENCE, what, service.init_storage(request)).await?;
    let previous = Some(answer.previous_path).filter(|path| !path.is_empty());
    let chosen = Chosen {
        storage: Entry::new(answer.storage.unwrap_or_default()),
        changed: answer.changed,
        previous_path: previous,
    };
    Ok((chosen, answer.warnings))
}

/// What there is to agree to.
fn change(would: &Chosen) -> Change {
    let Entry {
        path, id, volume, ..
    } = &would.storage;
    let mut steps = vec![];
    if let Some(volume) = volume {
        steps.push(format!("use the volume {}", volume.words()));
    }
    steps.push(format!(
        "make {path} root's own, so that nobody else can change what is directly in it"
    ));
    steps.push(match id {
        Some(id) => format!("go on with the storage root that it is already, {id}"),
        None => "mark it as Fartlek's storage root".to_owned(),
    });
    if let Some(previous) = would.previous_path.as_ref().filter(|was| *was != path) {
        steps.push(format!(
            "leave {previous} as it is, and not use it any more"
        ));
    }
    Change {
        what: format!("have runners' files go into {path}"),
        steps,
    }
}
