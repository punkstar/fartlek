//! `fartlek plan`

use std::path::Path;

use clap::Args;

use crate::config::{self, FileArgs, Shown};
use crate::daemon;
use crate::failure::Failure;
use crate::output::{Output, ResultArgs};
use crate::running::for_a_shell;

#[derive(Args)]
pub struct PlanArgs {
    #[command(flatten)]
    file: FileArgs,

    #[command(flatten)]
    result: ResultArgs,
}

pub async fn run(output: &Output, socket: Option<&Path>, args: &PlanArgs) -> Result<(), Failure> {
    const WHAT: &str = "plan what to change";
    let read = config::read(output, &args.file, WHAT)?;
    let client = daemon::connect(output, socket).await?;
    let planned = config::plan(output, &client, read, args.file.prune, WHAT).await?;
    let shown = Shown::new(&planned);
    output.page(&args.result, &shown, |_| {
        let mut page = shown.page();
        if !shown.changes.is_empty() {
            page += &format!(
                "Nothing was changed. To do it, run `{}`.\n",
                apply(&args.file)
            );
        }
        page
    })
}

/// The command that does what was planned.
fn apply(args: &FileArgs) -> String {
    let file = args.file.iter();
    let file = file.map(|file| format!(" --file {}", for_a_shell(&file.to_string_lossy())));
    let prune = if args.prune { " --prune" } else { "" };
    format!("fartlek apply{}{prune}", file.collect::<String>())
}
