//! Opening a page in the person's browser.

use tokio::process::Command;

/// Opens the page, and returns whether that worked. Over SSH the browser would be on the wrong computer.
pub async fn open(address: &str) -> bool {
    if !cfg!(target_os = "macos") || std::env::var_os("SSH_CONNECTION").is_some() {
        return false;
    }
    let opened = Command::new("/usr/bin/open").arg(address).status().await;
    opened.is_ok_and(|status| status.success())
}
