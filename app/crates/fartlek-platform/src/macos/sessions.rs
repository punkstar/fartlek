//! What a Mac asks of people who want a desktop. All of it is read, and nothing is changed.

use std::io;
use std::path::Path;

use fartlek_core::finding::desktops::SignIn;

use super::launchctl::run;
use crate::launchd::was_never_set;

const AUTOMATION: &str = "/usr/bin/automationmodetool";

/// What it says is not described anywhere, so whatever is neither of the two answers is no answer.
/// One of them is in capitals and the other is not.
pub async fn asks_before_ui_tests() -> io::Result<Option<bool>> {
    if !Path::new(AUTOMATION).try_exists()? {
        return Ok(None);
    }
    let (_, said) = run(AUTOMATION, &[]).await?;
    let said = said.to_lowercase();
    if said.contains("does not require user authentication") {
        return Ok(Some(false));
    }
    if said.contains("requires user authentication") {
        return Ok(Some(true));
    }
    Err(no_answer(AUTOMATION))
}

pub async fn after_a_restart() -> io::Result<SignIn> {
    const FILE_VAULT: &str = "/usr/bin/fdesetup";
    const DEFAULTS: &str = "/usr/bin/defaults";
    let (_, said) = run(FILE_VAULT, &["status"]).await?;
    if said.contains("FileVault is On") {
        return Ok(SignIn::RuledOutByFileVault);
    }
    if !said.contains("FileVault is Off") {
        return Err(no_answer(FILE_VAULT));
    }
    let window = "/Library/Preferences/com.apple.loginwindow";
    let (code, said) = run(DEFAULTS, &["read", window, "autoLoginUser"]).await?;
    match said.trim() {
        user if code == Some(0) && !user.is_empty() => Ok(SignIn::Automatic(user.to_owned())),
        said if code == Some(1) && was_never_set(said) => Ok(SignIn::ByHand),
        _ => Err(no_answer(DEFAULTS)),
    }
}

fn no_answer(program: &str) -> io::Error {
    io::Error::other(format!(
        "{program} said something that Fartlek does not know"
    ))
}
