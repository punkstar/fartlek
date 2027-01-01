//! Opening a page in the person's browser.

use tokio::process::Command;

/// Whether a page can be opened from here. Over SSH the browser would be on the wrong computer.
pub fn is_here() -> bool {
    cfg!(target_os = "macos") && std::env::var_os("SSH_CONNECTION").is_none()
}

/// Opens the page, and returns whether that worked.
pub async fn open(address: &str) -> bool {
    if !is_here() {
        return false;
    }
    let opened = Command::new("/usr/bin/open").arg(address).status().await;
    opened.is_ok_and(|status| status.success())
}
