//! The copy of the program that the daemon's service runs (DMN-13).
//!
//! The daemon is root, so nobody else may be able to change the copy, not even while it is being
//! made. And whoever starts it, also after a power cut, has to find a whole one. So it is written
//! under another name, in the same directory, as a new file that only root can even open. It gets the
//! name that the service knows in one step, once all of it is on the disk.
//!
//! The caller has made sure that only root can change that directory and every one above it.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use rustix::fs::OFlags;
use tempfile::TempPath;

/// What the names of unfinished copies begin with. One that is found was left by an installation that
/// was cut short.
const UNFINISHED: &str = ".fartlek-unfinished-";

/// Everybody may run it, because runners' services do, each as its own account. Only root may change
/// it.
const MODE: u32 = 0o755;

pub struct InstalledCopy {
    path: PathBuf,
}

/// A whole copy that does not have its name yet. Unless it gets that, it is deleted.
pub struct Prepared<'a> {
    file: TempPath,
    copy: &'a InstalledCopy,
}

impl InstalledCopy {
    /// `path` is absolute. The directory it is in is Fartlek's own, and is made when it is needed.
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Copies a program and leaves the installed one as it is. The program is opened once, so that
    /// all of the copy is of one file, whatever becomes of its name meanwhile.
    pub fn prepare(&self, program: &Path) -> io::Result<Prepared<'_>> {
        let source = OpenOptions::new()
            .read(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits().cast_signed())
            .open(program)?;
        if !source.metadata()?.is_file() {
            return Err(io::Error::other(format!("{program:?} is not a file")));
        }
        self.prepare_from(source)
    }

    fn prepare_from(&self, mut source: impl Read) -> io::Result<Prepared<'_>> {
        let dir = self.dir()?;
        match DirBuilder::new().mode(MODE).create(dir) {
            // The mode was narrowed by the umask.
            Ok(()) => fs::set_permissions(dir, Permissions::from_mode(MODE))?,
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        // Not `is_dir`, which would follow a link.
        if !fs::symlink_metadata(dir)?.is_dir() {
            return Err(io::Error::other(format!("{dir:?} is not a directory")));
        }
        self.delete_unfinished()?;
        // A new file with a name of its own, which only its owner can open.
        let mut file = tempfile::Builder::new()
            .prefix(UNFINISHED)
            .permissions(Permissions::from_mode(0o600))
            .tempfile_in(dir)?;
        io::copy(&mut source, file.as_file_mut())?;
        file.as_file()
            .set_permissions(Permissions::from_mode(MODE))?;
        file.as_file().sync_all()?;
        Ok(Prepared {
            // This closes it. A program that somebody can still write to cannot be started.
            file: file.into_temp_path(),
            copy: self,
        })
    }

    /// Deletes the copy, what an installation left unfinished, and the directory if that leaves it
    /// empty. Whatever of it is gone already is fine.
    pub fn remove(&self) -> io::Result<()> {
        let dir = self.dir()?;
        unless_missing(self.delete_unfinished())?;
        unless_missing(fs::remove_file(&self.path))?;
        match fs::remove_dir(dir) {
            Err(error) if error.kind() == ErrorKind::DirectoryNotEmpty => Ok(()),
            removed => unless_missing(removed),
        }
    }

    fn dir(&self) -> io::Result<&Path> {
        let dir = self.path.parent();
        dir.ok_or_else(|| io::Error::other(format!("{:?} is in no directory", self.path)))
    }

    fn delete_unfinished(&self) -> io::Result<()> {
        for entry in fs::read_dir(self.dir()?)? {
            let name = entry?.file_name();
            if is_unfinished(&name) {
                unless_missing(fs::remove_file(self.path.with_file_name(name)))?;
            }
        }
        Ok(())
    }
}

impl Prepared<'_> {
    /// Gives it the name that the service knows, in place of the one that had it. A process that runs
    /// that one goes on with it.
    pub fn put_in_place(self) -> io::Result<()> {
        self.file
            .persist(&self.copy.path)
            .map_err(|error| error.error)?;
        File::open(self.copy.dir()?)?.sync_all()
    }
}

fn is_unfinished(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(UNFINISHED.as_bytes())
}

fn unless_missing(done: io::Result<()>) -> io::Result<()> {
    match done {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        done => done,
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use tempfile::TempDir;

    use super::*;

    fn place() -> (TempDir, InstalledCopy) {
        let dir = tempfile::tempdir().unwrap();
        let copy = InstalledCopy::at(dir.path().join("program/fartlek"));
        (dir, copy)
    }

    fn install(copy: &InstalledCopy, program: &[u8]) {
        copy.prepare_from(program).unwrap().put_in_place().unwrap();
    }

    fn names(dir: &Path) -> Vec<String> {
        let entries = fs::read_dir(dir).unwrap();
        let name = |entry: io::Result<fs::DirEntry>| entry.unwrap().file_name();
        let mut names: Vec<_> = entries
            .map(|entry| name(entry).into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    /// A program that looks around each time a part of it is read.
    struct Watching<'a, F> {
        left: &'a [u8],
        look: F,
    }

    impl<F: FnMut(usize) -> io::Result<()>> Read for Watching<'_, F> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            (self.look)(self.left.len())?;
            self.left.read(&mut buffer[..1])
        }
    }

    #[test]
    fn dmn_13_an_unfinished_copy_is_nobody_s_but_root_s_and_never_has_the_final_name() {
        let (_dir, copy) = place();
        let dir = copy.dir().unwrap();
        for old in [None, Some(&b"old"[..])] {
            if let Some(old) = old {
                install(&copy, old);
            }
            let mut looks = 0;
            let look = |_| {
                looks += 1;
                assert_eq!(fs::read(&copy.path).ok().as_deref(), old);
                let names = names(dir);
                let unfinished = names.iter().find(|name| is_unfinished(name.as_ref()));
                let unfinished = fs::metadata(dir.join(unfinished.unwrap()))?;
                assert_eq!(unfinished.mode() & 0o7777, 0o600);
                Ok(())
            };
            let program = Watching { left: b"new", look };
            let prepared = copy.prepare_from(program).unwrap();
            // Whole by now, and still not the one that would be run.
            assert_eq!(fs::read(&prepared.file).unwrap(), b"new");
            assert_eq!(fs::read(&copy.path).ok().as_deref(), old);
            prepared.put_in_place().unwrap();
            assert_eq!(looks, 4);
            assert_eq!(fs::read(&copy.path).unwrap(), b"new");
            assert_eq!(fs::metadata(&copy.path).unwrap().mode() & 0o7777, 0o755);
            assert_eq!(fs::metadata(dir).unwrap().mode() & 0o7777, 0o755);
            assert_eq!(names(dir), ["fartlek"]);
            copy.remove().unwrap();
        }
    }

    #[test]
    fn dmn_13_a_copy_that_is_not_finished_leaves_the_old_one() {
        let (_dir, copy) = place();
        install(&copy, b"old");
        let look = |left| match left {
            1 => Err(io::Error::other("the disk is gone")),
            _ => Ok(()),
        };
        let broken = Watching { left: b"new", look };
        assert!(copy.prepare_from(broken).is_err());
        drop(copy.prepare_from(&b"new"[..]).unwrap());
        assert_eq!(names(copy.dir().unwrap()), ["fartlek"]);
        assert_eq!(fs::read(&copy.path).unwrap(), b"old");

        // One that was killed could not clean up. The next one does, and so does removing.
        let left = copy.path.with_file_name(format!("{UNFINISHED}left"));
        fs::write(&left, "ne").unwrap();
        install(&copy, b"new");
        assert_eq!(names(copy.dir().unwrap()), ["fartlek"]);
        fs::write(&left, "ne").unwrap();
        copy.remove().unwrap();
        assert!(!copy.dir().unwrap().exists());
        copy.remove().unwrap();
    }

    #[test]
    fn dmn_13_only_a_file_is_copied_and_only_into_a_directory() {
        let (dir, copy) = place();
        let program = dir.path().join("fartlek");
        fs::write(&program, "new").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&program, &link).unwrap();
        for wrong in [&link, dir.path(), &dir.path().join("absent")] {
            assert!(copy.prepare(wrong).is_err(), "{wrong:?}");
        }
        // It may be the installed one itself.
        copy.prepare(&program).unwrap().put_in_place().unwrap();
        copy.prepare(&copy.path).unwrap().put_in_place().unwrap();
        assert_eq!(fs::read(&copy.path).unwrap(), b"new");
        copy.remove().unwrap();

        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, copy.dir().unwrap()).unwrap();
        assert!(copy.prepare(&program).is_err());
        assert_eq!(names(&elsewhere), [""; 0]);
    }
}
