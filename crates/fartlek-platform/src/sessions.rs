//! Who is signed in at a desktop.

use async_trait::async_trait;

use crate::Result;

/// The desktop sessions of this machine's users.
#[async_trait]
pub trait Sessions: Send + Sync {
    /// Whether the user with this id is signed in, on screen or not (GUI-4). Nobody is by an id that no
    /// user has.
    async fn is_signed_in(&self, uid: u32) -> Result<bool>;
}
