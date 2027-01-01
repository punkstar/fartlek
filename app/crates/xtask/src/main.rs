//! Repository commands, run as `cargo xtask <command>`.

mod check;
mod graph;
mod proto;
mod release;
mod specs;

use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "\
Usage: cargo xtask <command>

Commands:
  check  Check everything that must pass before a review, as CI does
  gen    Generate the Rust in crates/fartlek-api from proto/

  release version                        Print the version, if it can be released
  release archive <program> <directory>  Make the archive of a release
  release formula <sha256> [<url>]       Print the Homebrew formula for an archive
  release offered <tag>...               Print whether Homebrew offers this version, when these
                                         are published";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    let result = match args.as_slice() {
        ["check"] => check::run(),
        ["gen"] => proto::generate(workspace_root()),
        ["release", "version"] => release::version(),
        ["release", "archive", program, directory] => {
            release::archive(repository_root(), Path::new(program), Path::new(directory))
        }
        ["release", "formula", sha256] => release::formula(sha256, None),
        ["release", "formula", sha256, url] => release::formula(sha256, Some(url)),
        ["release", "offered", published @ ..] => release::offered(published),
        ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

/// `app/`, which holds the program.
fn workspace_root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
}

/// What is about more than the program: the README, the licence and the workflows.
fn repository_root() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../.."))
}
