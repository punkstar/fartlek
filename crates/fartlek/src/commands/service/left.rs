//! What `daemon uninstall` says about Fartlek's own files, and what `--json` has of them. What is done
//! to them is decided in `fartlek_daemon::leaving` (DMN-15).

use std::path::{Path, PathBuf};

use fartlek_daemon::leaving::Files;
use serde::Serialize;

use super::UNINSTALL;
use crate::ask::Change;
use crate::daemon::Machine;
use crate::running::for_a_shell;

/// What is on the machine without the daemon.
#[derive(Serialize)]
pub struct Left {
    /// The runners in the store. None of them has a service (DMN-14). `null` if nobody can tell.
    runners: Option<Vec<String>>,
    /// The accounts in the store. `null` if nobody can tell.
    accounts: Option<Vec<String>>,
    /// What is among Fartlek's own files and is not known to be one of them.
    others: Vec<String>,
    /// `null` if it is not there any more.
    state_directory: Option<String>,
    /// `null` if there is none, or if nobody can tell which one it is.
    storage_root: Option<String>,
}

/// Fartlek's own files, as they were looked at.
pub struct Own<'a> {
    pub files: &'a Files,
    /// The storage root that a machine has until somebody chooses another.
    pub default_storage_root: PathBuf,
    pub machine: &'a Machine,
    /// What goes in front of a command that asks this machine's daemon for something.
    pub on: String,
}

impl Own<'_> {
    /// What is there afterwards.
    pub fn left(&self) -> Left {
        let Files {
            state_dir,
            runners,
            accounts,
            others,
            unknown,
            chosen,
        } = self.files;
        let known = |names: &Vec<String>| {
            let known = unknown.is_none() || !names.is_empty();
            known.then(|| names.clone())
        };
        let stay = self.files.stay();
        Left {
            runners: known(runners),
            accounts: known(accounts),
            others: others.iter().map(|path| shown(path)).collect(),
            state_directory: state_dir.as_deref().filter(|_| stay).map(shown),
            storage_root: match chosen {
                Some(chosen) => Some(shown(&chosen.path)),
                None => stay.then(|| self.storage_root()).flatten(),
            },
        }
    }

    /// The directories that are deleted.
    pub fn deleted(&self) -> Vec<String> {
        let state_dir = self.files.state_dir.iter();
        let deleted = state_dir.filter(|_| !self.files.stay());
        deleted.map(|path| shown(path)).collect()
    }

    /// The one that is in use. `None` if nobody can tell.
    fn storage_root(&self) -> Option<String> {
        if let Some(chosen) = &self.files.chosen {
            return Some(shown(&chosen.path));
        }
        let is_there = self.default_storage_root.try_exists().unwrap_or(true);
        (self.files.unknown.is_none() && is_there).then(|| shown(&self.default_storage_root))
    }

    /// What there is to agree to. `copy` is the installed one, if the daemon is installed, and
    /// `is_root` whether whoever asks can look at everything. `None` if nothing is to be done.
    pub fn change(&self, copy: Option<&Path>, is_root: bool) -> Option<Change> {
        let mut steps = vec![];
        if let Some(copy) = copy {
            steps.push("stop the daemon".to_owned());
            steps.push(format!(
                "delete the installed copy of the program, {}",
                copy.display()
            ));
        }
        let files = self.files;
        let Some(state_dir) = files.state_dir.as_deref().map(shown) else {
            return copy.map(|_| Change {
                what: UNINSTALL.to_owned(),
                steps,
            });
        };
        if !files.stay() {
            steps.push(format!(
                "delete the state directory {state_dir}, with the history of jobs and what Fartlek \
                 downloaded"
            ));
            steps.extend(files.chosen.as_ref().map(|chosen| {
                let path = chosen.path.display();
                match chosen.is_there {
                    true => format!(
                        "delete what Fartlek keeps in the storage root {path}, and leave the \
                         directory itself"
                    ),
                    false => format!("leave the storage root {path}, which is not there now"),
                }
            }));
            return Some(Change {
                what: match copy {
                    Some(_) => UNINSTALL,
                    None => "delete Fartlek's own files",
                }
                .to_owned(),
                steps,
            });
        }
        // Then there is nothing to do.
        copy?;
        if !files.runners.is_empty() {
            steps.push(format!(
                "leave these runners in the store, where none of them runs: {}",
                files.runners.join(", ")
            ));
        }
        if !files.accounts.is_empty() {
            steps.push(format!(
                "leave these accounts: {}",
                files.accounts.join(", ")
            ));
        }
        let others = files.others.iter();
        steps.extend(
            others.map(|path| format!("leave {}, which Fartlek does not know", path.display())),
        );
        let only_unknown =
            files.runners.is_empty() && files.accounts.is_empty() && files.others.is_empty();
        steps.push(match &files.unknown {
            // Root may find that nothing is.
            Some(_) if only_unknown && !is_root => {
                format!(
                    "delete the state directory {state_dir}, if nothing of anyone's is left in it"
                )
            }
            Some(why) => format!("leave the state directory {state_dir}, because {why}"),
            None => format!("leave the state directory {state_dir}"),
        });
        if is_root {
            let storage_root = self.storage_root();
            steps.extend(storage_root.map(|path| format!("leave the storage root {path}")));
        }
        Some(Change {
            what: UNINSTALL.to_owned(),
            steps,
        })
    }

    /// What became of them, in whole sentences, each after a space.
    pub fn sentences(&self) -> String {
        let files = self.files;
        let Some(state_dir) = files.state_dir.as_deref().map(shown) else {
            return String::new();
        };
        if !files.stay() {
            let mut text = format!(" The state directory {state_dir} was deleted.");
            if let Some(chosen) = &files.chosen {
                let path = chosen.path.display();
                text += &match chosen.is_there {
                    true => format!(
                        " What Fartlek kept in the storage root {path} was deleted too. The \
                         directory itself is still there, and is empty."
                    ),
                    false => format!(
                        " The storage root was {path}. It is not there now, so what Fartlek keeps in \
                         it was not deleted."
                    ),
                };
            }
            return text;
        }
        let storage = self.storage_root();
        let storage = storage.map(|path| format!(" and the storage root {path}"));
        let mut text = format!(
            " Left as they were: the state directory {state_dir}{}.",
            storage.unwrap_or_default()
        );
        let on = &self.on;
        let mut commands = vec![];
        if !files.runners.is_empty() {
            text += &format!(
                " These runners are still in the store, and none of them runs: {}.",
                files.runners.join(", ")
            );
            commands.push(format!("`{on}fartlek rm {}`", files.runners.join(" ")));
        }
        if !files.accounts.is_empty() {
            text += &format!(
                " These accounts are still there: {}.",
                files.accounts.join(", ")
            );
            let each = files.accounts.iter();
            commands.extend(each.map(|name| format!("`{on}fartlek account rm {name}`")));
        }
        if !commands.is_empty() {
            text += &format!(
                " To use or remove them, install the daemon again with `{}`. What removes them is {}.",
                self.machine.command("install"),
                commands.join(", then ")
            );
        }
        if !files.others.is_empty() {
            let paths: Vec<_> = files.others.iter().map(|path| shown(path)).collect();
            let sudo = match self.machine {
                Machine::This => "sudo ",
                Machine::Pretend(_) => "",
            };
            let each = paths.iter();
            let each = each.map(|path| format!("`{sudo}rm -r {}`", for_a_shell(path)));
            text += &format!(
                " Fartlek does not know what this is: {}. Look at it first, because it may be \
                 somebody's. What deletes it is {}.",
                paths.join(", "),
                each.collect::<Vec<_>>().join(", then ")
            );
        }
        if let Some(why) = &files.unknown {
            text += &format!(
                " Nobody can tell whether something of somebody's is there, because {why}."
            );
        }
        text += &format!(
            " Once that is settled, `{}` deletes the rest.",
            self.machine.command("uninstall")
        );
        text
    }
}

fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
