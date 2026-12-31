//! What becomes of runners with a desktop while their account's user is not signed in (GUI-4, GUI-11).
//!
//! They are blocked, as runners are whose storage is not there. The reconciler sees the user sign in
//! or out within one look, and starts or blocks them.

use fartlek_core::operation::Failure;
use fartlek_core::runner::Runner;

use super::{Services, failed};

impl Services {
    /// Whether a runner needs the desktop of a user who is not signed in. One that never had a
    /// directory has no such user.
    pub(super) async fn lacks_session(&self, runner: &Runner) -> Result<bool, Failure> {
        if !runner.identity().gui() {
            return Ok(false);
        }
        let Some(uid) = runner.uid else {
            return Ok(true);
        };
        let signed_in = self.0.platform.sessions.is_signed_in(uid).await;
        let signed_in = signed_in
            .map_err(|error| failed("looking whether its account is signed in", &error))?;
        Ok(!signed_in)
    }
}

#[cfg(test)]
mod tests;
