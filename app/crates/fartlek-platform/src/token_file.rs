//! A token in a file, for a system that may have no keychain.

use std::fs::{self, DirBuilder, File, Metadata};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use fartlek_core::{Secret, parse_token};

use crate::{Error, Keychain, Place, ProcessIds, Result};

/// More than a token has.
const MOST_READ: u64 = 64 * 1024;

pub struct TokenFile {
    path: PathBuf,
}

impl TokenFile {
    /// `path` is absolute. The directory it is in is made when it is needed.
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    fn read(&self, file: File) -> io::Result<std::result::Result<Vec<u8>, &'static str>> {
        if let Some(why) = exposed(&file.metadata()?) {
            return Ok(Err(why));
        }
        let mut text = Vec::new();
        file.take(MOST_READ).read_to_end(&mut text)?;
        Ok(Ok(text))
    }

    fn write(&self, dir: &Path, token: &Secret) -> io::Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        if fs::metadata(dir)?.uid() != ProcessIds::current().uid {
            return Err(io::Error::other(format!(
                "{} belongs to another user",
                dir.display()
            )));
        }
        // It is a new file that only the user can read from the start, and it takes the old
        // one's place in one step.
        let mut file = tempfile::Builder::new()
            .prefix(".github-token-")
            .tempfile_in(dir)?;
        file.write_all(token.expose().as_bytes())?;
        file.write_all(b"\n")?;
        file.as_file().sync_all()?;
        file.persist(&self.path)?;
        Ok(())
    }

    fn failed(&self, what: &str, why: impl ToString) -> Error {
        Error::Failed {
            what: format!("{what} in {}", self.path.display()),
            why: why.to_string(),
        }
    }
}

impl Keychain for TokenFile {
    fn place(&self) -> Result<Place> {
        Ok(Place::File(self.path.clone()))
    }

    fn load(&self) -> Result<Option<Secret>> {
        const WHAT: &str = "read the saved token";
        let file = match File::open(&self.path) {
            Err(error) if is_missing(&error) => return Ok(None),
            file => file.map_err(|error| self.failed(WHAT, error))?,
        };
        let text = self.read(file).map_err(|error| self.failed(WHAT, error))?;
        let text = text.map_err(|why| self.failed(WHAT, why))?;
        parse_token(&text).map_err(|_| self.failed(WHAT, "the file holds something else"))
    }

    fn save(&self, token: &Secret) -> Result<()> {
        const WHAT: &str = "save the token";
        let dir = self.path.parent();
        let dir = dir.ok_or_else(|| self.failed(WHAT, "that is no file"))?;
        let written = self.write(dir, token);
        written.map_err(|error| self.failed(WHAT, error))
    }

    fn delete(&self) -> Result<bool> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(true),
            Err(error) if is_missing(&error) => Ok(false),
            Err(error) => Err(self.failed("delete the saved token", error)),
        }
    }
}

fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

/// Why others may know the file's token, or have chosen it.
fn exposed(file: &Metadata) -> Option<&'static str> {
    if !file.is_file() {
        Some("it is not a file")
    } else if file.uid() != ProcessIds::current().uid {
        Some("the file belongs to another user")
    } else if file.mode() & 0o077 != 0 {
        Some("other users may open the file")
    } else {
        None
    }
}
