//! Checks that the statuses in `specs/` say what is true on `main` (`specs/README.md`).

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const WHAT_TO_DO: &str = "`specs/README.md` says which statuses there are, under \"Statuses\".";

/// Takes `app/`, as every check does. The specs are beside it.
pub fn check_statuses(workspace: &Path) -> Result<(), String> {
    let specs = workspace.join("../specs");
    let mut contents = BTreeMap::new();
    let mut finished = Vec::new();
    for directory in names_in(&specs)? {
        let file = specs.join(&directory).join("spec.md");
        if file.is_file() {
            contents.insert(directory, read(&file)?);
        }
    }
    for name in names_in(&specs.join("evidence"))? {
        if let Some(checkpoint) = name.strip_suffix(".md")
            && is_finished(&read(&specs.join("evidence").join(&name))?)
        {
            finished.push(checkpoint.to_owned());
        }
    }

    let mut wrong = specs_problems(&read(&specs.join("README.md"))?, &contents);
    for (name, spec) in &contents {
        wrong.extend(settled_problems(name, spec, &finished));
    }
    wrong.extend(decision_problems(&read(&specs.join("decisions.md"))?));
    if wrong.is_empty() {
        return Ok(());
    }
    Err(format!(
        "The specs' statuses are out of date:\n- {}\n{WHAT_TO_DO}",
        wrong.join("\n- ")
    ))
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("Could not read {}: {error}.", path.display()))
}

fn names_in(directory: &Path) -> Result<Vec<String>, String> {
    let problem = |error| format!("Could not list {}: {error}.", directory.display());
    let mut names = Vec::new();
    for entry in fs::read_dir(directory).map_err(problem)? {
        let name = entry.map_err(problem)?.file_name();
        names.push(name.to_string_lossy().into_owned());
    }
    names.sort();
    Ok(names)
}

/// Compares each spec's own status with the one in the index. `specs` is by directory.
fn specs_problems(index: &str, specs: &BTreeMap<String, String>) -> Vec<String> {
    let mut listed: BTreeMap<&str, &str> = BTreeMap::new();
    let mut wrong = Vec::new();
    for cells in index.lines().filter_map(cells) {
        let link = cells[0].split_once("](").and_then(|(_, rest)| {
            let (target, _) = rest.split_once(')')?;
            target.strip_suffix("/spec.md")
        });
        if let Some(name) = link
            && listed.insert(name, cells[cells.len() - 1]).is_some()
        {
            wrong.push(format!("specs/README.md lists {name} twice."));
        }
    }

    for (name, spec) in specs {
        let Some(own) = own_status(spec) else {
            wrong.push(format!(
                "specs/{name}/spec.md has no line that begins with `**Status:**`."
            ));
            continue;
        };
        if !is_a_status(own, spec) {
            wrong.push(format!(
                "specs/{name}/spec.md says \"{own}\", which is not a status."
            ));
        }
        match listed.remove(name.as_str()) {
            None => wrong.push(format!("specs/README.md does not list {name}.")),
            Some(status) if !status.eq_ignore_ascii_case(own) => wrong.push(format!(
                "specs/README.md says \"{status}\" of {name}, and its spec says \"{own}\"."
            )),
            Some(_) => {}
        }
    }
    for name in listed.keys() {
        wrong.push(format!(
            "specs/README.md lists {name}, and there is no specs/{name}/spec.md."
        ));
    }
    wrong
}

/// What stands between `**Status:**` and the next `·`.
fn own_status(spec: &str) -> Option<&str> {
    let line = spec
        .lines()
        .find_map(|line| line.strip_prefix("**Status:**"))?;
    line.split('·').next().map(str::trim)
}

/// `accepted`, `outline`, or `accepted; "<a section of the spec>" is an outline`.
fn is_a_status(status: &str, spec: &str) -> bool {
    let status = status.trim();
    if ["accepted", "outline"]
        .iter()
        .any(|known| status.eq_ignore_ascii_case(known))
    {
        return true;
    }
    let section = status
        .strip_prefix("accepted; \"")
        .and_then(|rest| rest.strip_suffix("\" is an outline"));
    section.is_some_and(|section| spec.lines().any(|line| line == format!("## {section}")))
}

/// Evidence says in its first bold words how far its checkpoint is.
fn is_finished(evidence: &str) -> bool {
    evidence
        .lines()
        .any(|line| line.starts_with("**Finished.**"))
}

/// Nothing can wait for a checkpoint that is over.
fn settled_problems(name: &str, spec: &str, finished: &[String]) -> Vec<String> {
    let waiting: Vec<&str> = spec
        .lines()
        .skip_while(|line| *line != "## To be checked")
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .collect();
    // A line may be broken between "Checkpoint" and its id.
    let waiting = waiting.join(" ");
    let waiting: Vec<&str> = waiting.split_whitespace().collect();
    let waiting = waiting.join(" ");
    let over = finished.iter().filter(|checkpoint| {
        let mention = format!("Checkpoint {checkpoint}");
        waiting
            .match_indices(&mention)
            .any(|(at, _)| !waiting[at + mention.len()..].starts_with(|c: char| c.is_ascii_digit()))
    });
    over.map(|checkpoint| {
        format!(
            "specs/{name}/spec.md has something under \"To be checked\" that waits for {checkpoint}, \
             and specs/evidence/{checkpoint}.md says that it is finished."
        )
    })
    .collect()
}

/// Every decision is in the table under its own title, as accepted or as superseded.
fn decision_problems(decisions: &str) -> Vec<String> {
    let mut wrong = Vec::new();
    let mut listed = BTreeMap::new();
    for cells in decisions.lines().filter_map(cells) {
        if let [id, title, status] = cells[..]
            && id.starts_with("D-")
        {
            let known = status.strip_prefix("Accepted ").is_some_and(is_a_date)
                || status.starts_with("Superseded by D-");
            if !known {
                wrong.push(format!("specs/decisions.md says \"{status}\" of {id}."));
            }
            listed.insert(id, title);
        }
    }
    for heading in decisions
        .lines()
        .filter_map(|line| line.strip_prefix("## "))
    {
        let Some((id, title)) = heading
            .split_once(' ')
            .filter(|(id, _)| id.starts_with("D-"))
        else {
            continue;
        };
        match listed.remove(id) {
            None => wrong.push(format!("The table in specs/decisions.md lacks {id}.")),
            Some(other) if other != title => wrong.push(format!(
                "specs/decisions.md calls {id} \"{other}\" in its table and \"{title}\" below."
            )),
            Some(_) => {}
        }
    }
    for id in listed.keys() {
        wrong.push(format!(
            "{id} is in the table in specs/decisions.md and nowhere below it."
        ));
    }
    wrong
}

/// `2027-01-01`.
fn is_a_date(text: &str) -> bool {
    text.len() == 10
        && text.char_indices().all(|(at, c)| match at {
            4 | 7 => c == '-',
            _ => c.is_ascii_digit(),
        })
}

/// The cells of a line of a Markdown table.
fn cells(line: &str) -> Option<Vec<&str>> {
    let row = line.strip_prefix('|')?.strip_suffix('|')?;
    Some(row.split('|').map(str::trim).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_root;

    fn specs(status: &str) -> BTreeMap<String, String> {
        let spec = format!("# Cli\n\n**Status:** {status} · **API:** none\n\n## Later\n");
        BTreeMap::from([("cli".to_owned(), spec)])
    }

    fn row(status: &str) -> String {
        format!("| [cli](cli/spec.md), with [more](cli/more.md) | {status} |\n")
    }

    #[test]
    fn the_statuses_in_this_repository_are_true() {
        assert_eq!(check_statuses(workspace_root()), Ok(()));
    }

    #[test]
    fn a_spec_and_the_index_agree() {
        for status in ["accepted", "outline", "accepted; \"Later\" is an outline"] {
            let index = row(&status.replacen('a', "A", 1).replacen('o', "O", 1));
            assert!(
                specs_problems(&index, &specs(status)).is_empty(),
                "{status}"
            );
        }
        let wrong = specs_problems(&row("Outline"), &specs("accepted"));
        assert_eq!(wrong.len(), 1, "{wrong:?}");
        assert!(wrong[0].contains("says \"Outline\" of cli"), "{wrong:?}");
    }

    #[test]
    fn a_status_that_cannot_be_true_on_main_is_refused() {
        for status in [
            "draft for review",
            "accepted; waits on S-1",
            "accepted; \"Gone\" is an outline",
        ] {
            let wrong = specs_problems(&row(status), &specs(status));
            assert_eq!(wrong.len(), 1, "{wrong:?}");
            assert!(wrong[0].contains("is not a status"), "{wrong:?}");
        }
    }

    #[test]
    fn a_spec_that_is_missing_on_either_side_is_found() {
        let wrong = specs_problems("", &specs("accepted"));
        assert_eq!(wrong, ["specs/README.md does not list cli."]);
        let wrong = specs_problems(&row("Accepted"), &BTreeMap::new());
        assert_eq!(wrong.len(), 1, "{wrong:?}");
        let wrong = specs_problems(
            &row("Accepted"),
            &BTreeMap::from([("cli".to_owned(), "# Cli\n".to_owned())]),
        );
        assert!(wrong[0].contains("has no line"), "{wrong:?}");
    }

    #[test]
    fn nothing_waits_for_a_checkpoint_that_is_finished() {
        assert!(is_finished("# C-1\n\n**Finished.** It worked.\n"));
        assert!(!is_finished("# C-1\n\n**Not finished.** A job is left.\n"));

        let finished = ["C-1".to_owned()];
        let wrapped = "## To be checked\n\n- That it works. Checkpoint\n  C-1.\n";
        let once = wrapped.replace("\n  C-1", " C-1");
        for over in [wrapped, &once] {
            assert_eq!(settled_problems("cli", over, &finished).len(), 1, "{over}");
        }
        for fine in [
            once.replace("C-1", "C-10"),
            once.replace("C-1", "C-2"),
            format!(
                "Checkpoint C-1 showed it.\n\n{}",
                once.replace("C-1", "C-2")
            ),
        ] {
            assert!(
                settled_problems("cli", &fine, &finished).is_empty(),
                "{fine}"
            );
        }
    }

    #[test]
    fn a_decision_is_in_the_table_and_accepted() {
        let with = |row: &str| format!("| # | Decision | Status |\n{row}\n\n## D-001 Rust\n");
        for fine in ["Accepted 2026-12-29", "Superseded by D-002"] {
            let decisions = with(&format!("| D-001 | Rust | {fine} |"));
            assert!(decision_problems(&decisions).is_empty(), "{fine}");
        }
        for bad in [
            "| D-001 | Rust | Proposed 2026-12-29 |",
            "| D-001 | Rust | Accepted |",
            "| D-001 | Go | Accepted 2026-12-29 |",
            "",
        ] {
            assert_eq!(decision_problems(&with(bad)).len(), 1, "{bad}");
        }
        let extra = "| D-001 | Rust | Accepted 2026-12-29 |\n| D-002 | Go | Accepted 2026-12-29 |";
        assert_eq!(decision_problems(&with(extra)).len(), 1);
    }
}
