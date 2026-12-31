//! The users that Fartlek makes on a Mac, each with a group of its own.
//!
//! A user or a group is made with all that it has in one step, through the system's own library, because
//! `dscl` makes one that is empty first. Everything else is done with `dscl` (spike S-1).

use std::io;
use std::path::Path;
use std::ptr;
use std::time::Duration;

use core_foundation::array::CFArray;
use core_foundation::base::{CFTypeRef, TCFType};
use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
use core_foundation::error::{CFError, CFErrorRef};
use core_foundation::string::{CFString, CFStringRef};
use fartlek_core::runner::Mark;
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

use super::accounts::{self, ask};
use super::launchctl::run;
use crate::error::require_absolute;
use crate::{Error, ManagedUser, Result, User};

const DSCL: &str = "/usr/bin/dscl";

/// The Mac's own users, and not those that a server has.
const NODE: &str = "/Local/Default";

/// The ids that Apple's own `sysadminctl` gives to users that are nobody's login.
const IDS: std::ops::RangeInclusive<u32> = 450..=499;

/// Where the mark is.
const MARK: &str = "Comment";

/// Nobody can sign in with it, also not with a key that a job has left in the home. A runner's own
/// `SHELL` is what Fartlek sets (RUN-33).
const SHELL: &str = "/usr/bin/false";

/// A password that nothing typed is equal to.
const NO_PASSWORD: &str = "*";

/// How long the system may take until it answers with what was changed.
const PATIENCE: Duration = Duration::from_secs(10);

const LOOK_EVERY: Duration = Duration::from_millis(100);

/// One at a time, so that no id is given twice.
static CHANGING: Mutex<()> = Mutex::const_new(());

#[derive(Clone, Copy, Debug)]
enum Kind {
    User,
    Group,
}

impl Kind {
    /// How `dscl` calls the place where they are.
    fn place(self) -> &'static str {
        match self {
            Self::User => "/Users",
            Self::Group => "/Groups",
        }
    }

    fn record_type(self) -> &'static str {
        match self {
            Self::User => "dsRecTypeStandard:Users",
            Self::Group => "dsRecTypeStandard:Groups",
        }
    }

    /// The attribute that has its id.
    fn id(self) -> &'static str {
        match self {
            Self::User => "UniqueID",
            Self::Group => "PrimaryGroupID",
        }
    }
}

pub async fn ensure(wanted: &ManagedUser) -> Result<User> {
    let name = &*wanted.name;
    let failed = |error: io::Error| Error::Failed {
        what: format!("make the user {name:?}"),
        why: error.to_string(),
    };
    require_absolute(&wanted.home)?;
    // `dscl` would take anything else for a path.
    let is_plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if name.is_empty() || name.starts_with(['.', '-']) || !name.chars().all(is_plain) {
        return Err(failed(io::Error::other("that is no name for a user")));
    }
    let _changing = CHANGING.lock().await;
    let is_ours = has_mark(Kind::User, name, &wanted.mark).await;
    let is_ours = is_ours.map_err(failed)?;
    if !is_ours && is_somebody_else(name).await? {
        return Err(Error::UserExists(name.to_owned()));
    }
    let details = details(&wanted.home).map_err(failed)?;
    let uid = if is_ours {
        let uid = id(Kind::User, name).await.map_err(failed)?;
        let gid = attribute(Kind::User, name, Kind::Group.id()).await;
        let gid = gid.map_err(failed)?.and_then(|gid| gid.parse().ok());
        ensure_group(wanted, gid).await.map_err(failed)?;
        for (key, value) in details {
            set(Kind::User, name, key, &value).await.map_err(failed)?;
        }
        uid
    } else {
        make(wanted, details).await.map_err(failed)?
    };
    let made = until(name, |user| {
        user.filter(|user| user.uid == uid && user.home == wanted.home)
    });
    made.await?.ok_or_else(|| failed(not_changed()))
}

pub async fn find(name: &str, mark: &Mark) -> Result<Option<User>> {
    let is_ours = has_mark(Kind::User, name, mark).await;
    let is_ours = is_ours.map_err(|error| Error::Failed {
        what: format!("look for the user {name:?}"),
        why: error.to_string(),
    })?;
    if !is_ours {
        return Ok(None);
    }
    let name = name.to_owned();
    ask(move || accounts::user(&name)).await
}

pub async fn list() -> Result<Vec<String>> {
    let marks = all(Kind::User, MARK).await.map_err(|error| Error::Failed {
        what: "list the users that Fartlek made".to_owned(),
        why: error.to_string(),
    })?;
    let ours = marks
        .into_iter()
        .filter(|(_, mark)| Mark::parse(mark).is_some());
    let mut names: Vec<_> = ours.map(|(name, _)| name).collect();
    names.sort();
    Ok(names)
}

pub async fn delete(name: &str, mark: &Mark) -> Result<bool> {
    let failed = |error: io::Error| Error::Failed {
        what: format!("delete the user {name:?}"),
        why: error.to_string(),
    };
    let _changing = CHANGING.lock().await;
    if has_mark(Kind::User, name, mark).await.map_err(failed)? {
        dscl(&["-delete", &record(Kind::User, name)])
            .await
            .map_err(failed)?;
        if !is_gone(name).await? {
            return Err(failed(not_changed()));
        }
    } else if is_somebody_else(name).await? {
        return Ok(false);
    }
    // The user goes first, so that it is never without its group.
    if has_mark(Kind::Group, name, mark).await.map_err(failed)? {
        dscl(&["-delete", &record(Kind::Group, name)])
            .await
            .map_err(failed)?;
    }
    Ok(true)
}

/// What a user has apart from its ids and its mark.
fn details(home: &Path) -> io::Result<[(&'static str, String); 4]> {
    let home = home.to_str();
    let home = home.ok_or_else(|| io::Error::other("the path of its home is not text"))?;
    Ok([
        ("NFSHomeDirectory", home.to_owned()),
        ("UserShell", SHELL.to_owned()),
        ("Password", NO_PASSWORD.to_owned()),
        ("IsHidden", "1".to_owned()),
    ])
}

/// Makes the user and its group, and returns the user's id.
async fn make(wanted: &ManagedUser, details: [(&'static str, String); 4]) -> io::Result<u32> {
    if let Some(uid) = wanted.uid
        && is_taken(Kind::User, uid).await?
    {
        return Err(io::Error::other(format!("another user has the id {uid}")));
    }
    let gid = ensure_group(wanted, wanted.uid).await?;
    let uid = match wanted.uid {
        Some(uid) => uid,
        // The same as the group's, if it can be, which is easier for people.
        None if !is_taken(Kind::User, gid).await? => gid,
        None => free_id().await?,
    };
    let mut all = vec![
        (Kind::User.id(), uid.to_string()),
        (Kind::Group.id(), gid.to_string()),
        ("RealName", wanted.name.clone()),
        (MARK, wanted.mark.to_string()),
    ];
    all.extend(details);
    create(Kind::User, &wanted.name, all).await?;
    Ok(uid)
}

/// Makes sure that the user's own group is there, and returns its id. That is `gid` if it has to be made
/// and nobody has that.
async fn ensure_group(wanted: &ManagedUser, gid: Option<u32>) -> io::Result<u32> {
    let name = &*wanted.name;
    if has_mark(Kind::Group, name, &wanted.mark).await? {
        return id(Kind::Group, name).await;
    }
    if attribute(Kind::Group, name, Kind::Group.id())
        .await?
        .is_some()
    {
        return Err(io::Error::other(format!(
            "this Mac has a group {name:?} that Fartlek did not make"
        )));
    }
    let gid = match gid {
        Some(gid) if !is_taken(Kind::Group, gid).await? => gid,
        _ => free_id().await?,
    };
    let all = vec![
        (Kind::Group.id(), gid.to_string()),
        ("RealName", name.to_owned()),
        ("Password", NO_PASSWORD.to_owned()),
        (MARK, wanted.mark.to_string()),
    ];
    create(Kind::Group, name, all).await?;
    Ok(gid)
}

/// The highest one that neither a user nor a group has.
async fn free_id() -> io::Result<u32> {
    for id in IDS.rev() {
        if !is_taken(Kind::User, id).await? && !is_taken(Kind::Group, id).await? {
            return Ok(id);
        }
    }
    Err(io::Error::other(format!(
        "every id from {} to {} is taken",
        IDS.start(),
        IDS.end()
    )))
}

async fn is_taken(kind: Kind, id: u32) -> io::Result<bool> {
    let taken = all(kind, kind.id()).await?;
    if taken.iter().any(|(_, taken)| *taken == id.to_string()) {
        return Ok(true);
    }
    match kind {
        Kind::Group => Ok(false),
        // A server may have one.
        Kind::User => {
            let user = ask(move || accounts::user_by_id(id)).await;
            Ok(user.map_err(io::Error::other)?.is_some())
        }
    }
}

async fn has_mark(kind: Kind, name: &str, mark: &Mark) -> io::Result<bool> {
    let has = attribute(kind, name, MARK).await?;
    Ok(has.is_some_and(|has| mark.to_string() == has))
}

async fn id(kind: Kind, name: &str) -> io::Result<u32> {
    let id = attribute(kind, name, kind.id()).await?;
    let id = id.and_then(|id| id.parse().ok());
    id.ok_or_else(|| io::Error::other(format!("{name:?} has no id")))
}

async fn attribute(kind: Kind, name: &str, key: &str) -> io::Result<Option<String>> {
    let mut all = all(kind, key).await?.into_iter();
    Ok(all.find(|(of, _)| of == name).map(|(_, value)| value))
}

/// Who has this attribute, with what it is. Anybody may ask.
async fn all(kind: Kind, key: &str) -> io::Result<Vec<(String, String)>> {
    let said = dscl(&["-list", kind.place(), key]).await?;
    let pairs = said
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace));
    let pairs = pairs.map(|(name, value)| (name.to_owned(), value.trim().to_owned()));
    Ok(pairs.collect())
}

async fn set(kind: Kind, name: &str, key: &str, value: &str) -> io::Result<()> {
    let args = ["-create", &record(kind, name), key, value];
    dscl(&args).await.map(drop)
}

fn record(kind: Kind, name: &str) -> String {
    format!("{}/{name}", kind.place())
}

/// Has `dscl` do one thing with the Mac's own users.
async fn dscl(args: &[&str]) -> io::Result<String> {
    let (code, said) = run(DSCL, &[&[NODE], args].concat()).await?;
    if code == Some(0) {
        return Ok(said);
    }
    // After what it was about it says why, with a number and Apple's name for it.
    let why = said.lines().rfind(|line| line.contains("Error"));
    let why = why.or(said.lines().next()).unwrap_or("nothing").trim();
    let what = args.first().unwrap_or(&"");
    Err(io::Error::other(format!("`dscl {what}` said: {why}")))
}

/// Whether there is a user with this name, who does not carry the mark. A server may have one too.
async fn is_somebody_else(name: &str) -> Result<bool> {
    let here = attribute(Kind::User, name, Kind::User.id()).await;
    let here = here.map_err(|error| Error::Failed {
        what: format!("look for the user {name:?}"),
        why: error.to_string(),
    })?;
    let asked = name.to_owned();
    if here.is_some() {
        return Ok(true);
    }
    Ok(ask(move || accounts::user(&asked)).await?.is_some() && !is_gone(name).await?)
}

/// Whether nobody has this name, once the system has forgotten what it knew. It goes on answering with a
/// user that was deleted.
async fn is_gone(name: &str) -> Result<bool> {
    let flushed = run("/usr/bin/dscacheutil", &["-flushcache"]).await;
    flushed.map_err(|error| Error::Failed {
        what: "have this Mac forget the users that it knew".to_owned(),
        why: error.to_string(),
    })?;
    let gone = until(name, |user| user.is_none().then_some(())).await?;
    Ok(gone.is_some())
}

fn not_changed() -> io::Error {
    io::Error::other("this Mac still answers as if nothing had changed")
}

/// Waits until the system's answer about a user is what it should be after a change. `None` means that
/// it never was.
async fn until<T>(name: &str, is_so: impl Fn(Option<User>) -> Option<T>) -> Result<Option<T>> {
    let given_up = Instant::now() + PATIENCE;
    loop {
        let asked = name.to_owned();
        if let Some(answer) = is_so(ask(move || accounts::user(&asked)).await?) {
            return Ok(Some(answer));
        }
        if Instant::now() > given_up {
            return Ok(None);
        }
        sleep(LOOK_EVERY).await;
    }
}

async fn create(kind: Kind, name: &str, attributes: Vec<(&'static str, String)>) -> io::Result<()> {
    let name = name.to_owned();
    let created = tokio::task::spawn_blocking(move || create_now(kind, &name, &attributes)).await;
    created.unwrap_or_else(|gone| Err(io::Error::other(gone)))
}

// From `CFOpenDirectory.h`, in the system's own library. What they return is the caller's to release, and
// null if it failed. Then the error is the caller's as well.
#[link(name = "OpenDirectory", kind = "framework")]
unsafe extern "C" {
    fn ODNodeCreateWithName(
        allocator: CFTypeRef,
        session: CFTypeRef,
        name: CFStringRef,
        error: *mut CFErrorRef,
    ) -> CFTypeRef;
    fn ODNodeCreateRecord(
        node: CFTypeRef,
        record_type: CFStringRef,
        name: CFStringRef,
        attributes: CFDictionaryRef,
        error: *mut CFErrorRef,
    ) -> CFTypeRef;
}

/// Makes a user or a group. If anything about it cannot be set, there is none afterwards.
fn create_now(kind: Kind, name: &str, attributes: &[(&str, String)]) -> io::Result<()> {
    let attributes: Vec<_> = attributes
        .iter()
        .map(|(key, value)| {
            // What only some programs look at has no name among Apple's standard ones.
            let family = if *key == "IsHidden" {
                "Native"
            } else {
                "Standard"
            };
            let key = CFString::new(&format!("dsAttrType{family}:{key}"));
            (key, CFArray::from_CFTypes(&[CFString::new(value)]))
        })
        .collect();
    let attributes = CFDictionary::from_CFType_pairs(&attributes);
    let (node, name) = (CFString::new(NODE), CFString::new(name));
    let record_type = CFString::new(kind.record_type());

    let mut error: CFErrorRef = ptr::null_mut();
    // SAFETY: without an allocator and a session, the usual ones are used. The name lives until this
    // returns, and the error has a place.
    let node = unsafe {
        ODNodeCreateWithName(
            ptr::null(),
            ptr::null(),
            node.as_concrete_TypeRef(),
            &raw mut error,
        )
    };
    // SAFETY: this is what the function just returned.
    let node = unsafe { owned(node, error) }?;

    let mut error: CFErrorRef = ptr::null_mut();
    // SAFETY: `node` is a node, and everything lives until this returns. The keys are text and the values
    // are arrays of text, as the function asks. The error has a place.
    let record = unsafe {
        ODNodeCreateRecord(
            node.as_CFTypeRef(),
            record_type.as_concrete_TypeRef(),
            name.as_concrete_TypeRef(),
            attributes.as_concrete_TypeRef(),
            &raw mut error,
        )
    };
    // SAFETY: as above.
    unsafe { owned(record, error) }.map(drop)
}

/// Takes what one of the functions above returned, which is released when it is dropped.
///
/// # Safety
///
/// Both come from one call, and nothing else has taken them.
unsafe fn owned(made: CFTypeRef, error: CFErrorRef) -> io::Result<core_foundation::base::CFType> {
    if !made.is_null() {
        // SAFETY: it is not null, and the caller's to release.
        return Ok(unsafe { TCFType::wrap_under_create_rule(made) });
    }
    if error.is_null() {
        return Err(io::Error::other("the system did not say why"));
    }
    // SAFETY: as above.
    let error = unsafe { CFError::wrap_under_create_rule(error) };
    Err(io::Error::other(error.description().to_string()))
}
