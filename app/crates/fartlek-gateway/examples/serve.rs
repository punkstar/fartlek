//! Serves an emulated machine, to try an image without a Mac (`app/image/test.sh`).
//!
//! `serve <own socket> <the emulator's socket>`

#![allow(clippy::print_stderr, reason = "a person watches it")]

use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use fartlek_gateway::{Internet, serve};
use tokio::net::UnixDatagram;

/// The platform seam does this in the real program.
fn own_addresses() -> io::Result<Vec<Ipv4Addr>> {
    let printed = Command::new("hostname").arg("-I").output()?.stdout;
    let words = String::from_utf8_lossy(&printed);
    Ok(words
        .split_whitespace()
        .filter_map(|word| word.parse().ok())
        .collect())
}

#[tokio::main]
async fn main() -> io::Result<()> {
    let mut paths = std::env::args_os().skip(1).map(PathBuf::from);
    let (Some(own), Some(other)) = (paths.next(), paths.next()) else {
        return Err(io::Error::other("usage: serve <socket> <socket>"));
    };
    let socket = UnixDatagram::bind(own)?;
    while !other.exists() {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    socket.connect(other)?;
    Err(serve(socket, Internet::new(own_addresses), |refused| {
        eprintln!("gateway: refused {}, because {}", refused.to, refused.why);
    })
    .await)
}
