//! Where everything is inside the storage root (STO-1 to STO-3), and how a directory is known to be it
//! (STO-11, STO-20).

use std::path::{Component, Path, PathBuf};

use crate::Invalid;
use crate::account::AccountName;
use crate::name::some_of;
use crate::runner::{Arch, RunnerName};

/// The file that says which storage root a directory is.
const MARKER: &str = ".fartlek-storage";

const DIGITS: usize = 16;

/// The directory that is the storage root, or would be. Nothing else spells out the paths inside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageRoot(PathBuf);

impl StorageRoot {
    /// Reads a path that somebody gave (STO-10).
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let invalid = |why: String, next: &str| Invalid {
            field: "path",
            why,
            next: next.to_owned(),
        };
        let path = Path::new(text);
        if !path.is_absolute() {
            return Err(invalid(
                format!("{text:?} is not a whole path"),
                "Write it from the first `/` on.",
            ));
        }
        if text.contains(char::is_control) {
            return Err(invalid(
                format!("{text:?} holds a control character"),
                "Choose a directory with another name.",
            ));
        }
        if path.components().any(|part| part == Component::ParentDir) {
            return Err(invalid(
                format!("{text:?} has a `..` in it"),
                "Write the path that it leads to.",
            ));
        }
        // Without a second `/`, a `.` or a `/` at the end.
        Ok(Self(path.components().collect()))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn marker(&self) -> PathBuf {
        self.0.join(MARKER)
    }

    /// Where the runners' own directories are.
    pub fn runners(&self) -> PathBuf {
        self.0.join("runners")
    }

    /// A runner's installation, and what its jobs work in.
    pub fn runner(&self, name: &RunnerName) -> PathBuf {
        self.runners().join(name.as_str())
    }

    pub fn homes(&self) -> PathBuf {
        self.0.join("homes")
    }

    /// A managed account's home (STO-3).
    pub fn home(&self, name: &AccountName) -> PathBuf {
        self.homes().join(name.as_str())
    }

    pub fn cache(&self) -> PathBuf {
        self.0.join("cache")
    }

    /// The packages of GitHub's runner, each in a directory that its version names.
    pub fn packages(&self) -> PathBuf {
        self.cache().join("runner")
    }

    /// The images that Linux machines start from, each in a directory that its version names. Those for
    /// x64 have a place of their own (LNX-65).
    pub fn images(&self, arch: Arch) -> PathBuf {
        self.cache().join(match arch {
            Arch::Arm64 => "linux",
            Arch::X64 => "linux-x64",
        })
    }

    pub fn logs(&self) -> PathBuf {
        self.0.join("logs")
    }

    /// What a runner has printed.
    pub fn log(&self, name: &RunnerName) -> PathBuf {
        self.logs().join(name.as_str())
    }

    /// The warning for a path with a space in it, if it has one (STO-13).
    pub fn warn_of_space(&self) -> Option<String> {
        let path = self.0.to_string_lossy();
        path.contains(char::is_whitespace).then(|| {
            format!(
                "There is a space in {path:?}. Many build tools cannot work in a directory with a \
                 space in its path, so jobs may fail there."
            )
        })
    }
}

/// What a storage root is known by, wherever it is mounted (STO-11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageId(String);

crate::name::text!(StorageId);

impl StorageId {
    /// The id that these random bits make. They are chosen when a directory becomes a storage root.
    pub fn new(random: u64) -> Self {
        Self(format!("{random:0DIGITS$x}"))
    }

    /// Reads one that was kept.
    pub fn parse(text: &str) -> Option<Self> {
        let is_digit = |c: char| c.is_ascii_digit() || ('a'..='f').contains(&c);
        let whole = text.len() == DIGITS && text.chars().all(is_digit);
        whole.then(|| Self(text.to_owned()))
    }

    /// What is in the marker file of this storage root.
    pub fn marker(&self) -> String {
        format!(
            "Fartlek keeps its runners' files in this directory, and knows it by this file. Leave it \
             here.\nid {self}\n"
        )
    }

    /// Reads a marker file. `None` if it is none.
    pub fn from_marker(text: &str) -> Option<Self> {
        let mut ids = text.lines().filter_map(|line| line.strip_prefix("id "));
        let id = Self::parse(ids.next()?)?;
        ids.next().is_none().then_some(id)
    }
}

/// What is recorded of the storage root (STO-11).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageRecord {
    pub id: StorageId,
    pub root: StorageRoot,
    /// The volume it was on when it became the storage root: [`Volume::id`](super::Volume::id).
    pub volume: String,
}

/// Why the storage root cannot be changed while there are these runners and managed accounts (STO-14),
/// to complete "because …", and what to do.
pub fn in_use(runners: &[RunnerName], accounts: &[AccountName]) -> (String, String) {
    let runners: Vec<_> = runners.iter().map(RunnerName::as_str).collect();
    let accounts: Vec<_> = accounts.iter().map(AccountName::as_str).collect();
    let mut have = vec![];
    let mut remove = vec![];
    if !runners.is_empty() {
        have.push(format!("the files of {}", some_of(&runners)));
        remove.push(format!("`fartlek rm {}`", runners.join(" ")));
    }
    if !accounts.is_empty() {
        let home = if accounts.len() == 1 { "home" } else { "homes" };
        have.push(format!("the {home} of {}", some_of(&accounts)));
        let each = accounts.iter();
        remove.extend(each.map(|name| format!("`fartlek account rm {name}`")));
    }
    let are = if runners.is_empty() && accounts.len() == 1 {
        "is"
    } else {
        "are"
    };
    (
        format!("{} {are} in the one there is", have.join(" and ")),
        format!(
            "Fartlek cannot move them yet. Remove them first with {}, then run the command again.",
            remove.join(", then ")
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names are read from the spec.
    #[test]
    fn sto_1_sto_3_everything_is_where_the_spec_says() {
        let spec = include_str!("../../../../../specs/storage/spec.md");
        let layout = spec.split("```").nth(1).expect("the layout").lines();
        let mut names: Vec<_> = layout
            .filter_map(|line| line.strip_prefix("  ")?.split_whitespace().next())
            .collect();
        names.sort_unstable();
        let root = StorageRoot::parse("/data").unwrap();
        let web = RunnerName::parse("web").unwrap();
        let ci = AccountName::parse("ci").unwrap();
        let shown = |path: PathBuf, is: &str, called: &str| {
            let path = path.strip_prefix("/data").unwrap().to_str().unwrap();
            path.replace(is, called) + "/"
        };
        let mut paths = [
            root.marker().file_name().unwrap().to_str().unwrap().into(),
            shown(root.runner(&web), "web", "<runner>"),
            shown(root.home(&ci), "ci", "<account>"),
            shown(root.packages().join("2"), "2", "<version>"),
            shown(root.log(&web), "web", "<runner>"),
        ];
        paths.sort_unstable();
        assert_eq!(paths, *names);
    }

    #[test]
    fn lnx_43_the_images_are_where_the_spec_says() {
        let spec = include_str!("../../../../../specs/linux/spec.md");
        let root = StorageRoot::parse("/data").unwrap();
        let images = root.images(Arch::Arm64).join("<version>");
        let images = images.strip_prefix("/data").unwrap().to_str().unwrap();
        assert!(spec.contains(&format!("`{images}/`")), "{images}");
    }

    #[test]
    fn sto_10_a_storage_root_has_a_whole_path() {
        for (text, path) in [
            ("/Volumes/Data/fartlek", "/Volumes/Data/fartlek"),
            ("/Volumes//Data/./fartlek/", "/Volumes/Data/fartlek"),
            ("/Volumes/My Data/f..", "/Volumes/My Data/f.."),
        ] {
            let root = StorageRoot::parse(text).unwrap();
            assert_eq!(root.path().as_os_str(), path);
        }
        for text in ["", "data", "./data", "~/data", "/a/../b", "/a\n/b", "/a\0"] {
            let invalid = StorageRoot::parse(text).unwrap_err();
            assert_eq!(invalid.field, "path", "{text:?}");
        }
    }

    #[test]
    fn sto_13_a_space_in_the_path_is_worth_a_warning() {
        let warning = |path| StorageRoot::parse(path).unwrap().warn_of_space();
        assert_eq!(warning("/Volumes/Data/fartlek"), None);
        for path in ["/Volumes/My Data/fartlek", "/Volumes/Data/far tlek"] {
            assert!(warning(path).unwrap().contains(path));
        }
    }

    #[test]
    fn sto_14_what_is_in_the_way_is_named_with_the_commands_that_remove_it() {
        let runners = ["api", "web"].map(|name| RunnerName::parse(name).unwrap());
        let accounts = ["builds", "ci"].map(|name| AccountName::parse(name).unwrap());
        let (why, next) = in_use(&runners, &accounts);
        assert_eq!(
            why,
            "the files of `api` and `web` and the homes of `builds` and `ci` are in the one there is"
        );
        for command in ["rm api web", "account rm builds", "account rm ci"] {
            assert!(next.contains(&format!("`fartlek {command}`")), "{next}");
        }
        let (why, next) = in_use(&[], &accounts[..1]);
        assert_eq!(why, "the home of `builds` is in the one there is");
        assert!(!next.contains("fartlek rm"), "{next}");
    }

    #[test]
    fn sto_11_a_marker_holds_one_id_and_nothing_that_could_be_taken_for_another() {
        for random in [0, 0xabc, u64::MAX] {
            let id = StorageId::new(random);
            assert_eq!(StorageId::parse(id.as_str()), Some(id.clone()));
            assert_eq!(StorageId::from_marker(&id.marker()), Some(id));
        }
        let one = StorageId::new(1).marker();
        let two = format!("{one}id {}\n", StorageId::new(2));
        for wrong in ["", "id ", "id 1", "id 000000000000000G", "hello", &two] {
            assert_eq!(StorageId::from_marker(wrong), None, "{wrong:?}");
        }
    }
}
