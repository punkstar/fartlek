//! Who is signed in at a desktop, and what the machine asks of them.

use async_trait::async_trait;

use fartlek_core::finding::desktops::SignIn;

use crate::Result;

/// The desktop sessions of this machine's users.
#[async_trait]
pub trait Sessions: Send + Sync {
    /// Whether the user with this id is signed in, on screen or not (GUI-4). Nobody is by an id that no
    /// user has.
    async fn is_signed_in(&self, uid: u32) -> Result<bool>;

    /// Whether the machine asks for an administrator's password before a UI test may drive an app (GUI-8).
    /// `None` if it has no such setting.
    async fn asks_before_ui_tests(&self) -> Result<Option<bool>>;

    /// Who signs in after a restart (GUI-7).
    async fn after_a_restart(&self) -> Result<SignIn>;
}
