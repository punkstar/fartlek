//! The daemon's socket: the only way in.

use std::fs::{self, Permissions};
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::{FileTypeExt, PermissionsExt, lchown};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{UnixListener, UnixStream};
use tokio_stream::wrappers::UnixListenerStream;
use tokio_stream::{Stream, StreamExt};
use tonic::transport::server::Connected;

use crate::Error;

/// The owner, which is root, and the control group may connect (DMN-21).
const SOCKET_MODE: u32 = 0o660;

/// How long the daemon waits after it could not accept a connection. The usual reason is
/// having too many files open, and trying again at once would only keep the machine busy.
const ACCEPT_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The socket's file, deleted when this is dropped.
pub struct SocketFile {
    path: PathBuf,
}

impl SocketFile {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SocketFile {
    fn drop(&mut self) {
        // One that is left behind is replaced at the next start (DMN-24).
        let _ = fs::remove_file(&self.path);
    }
}

/// Starts to listen, in place of a socket that a dead daemon left. The caller holds the
/// daemon's lock.
pub async fn listen(path: &Path, control_gid: u32) -> Result<(UnixListener, SocketFile), Error> {
    remove_stale(path).await?;

    let failed = |error: io::Error| Error::failed(format!("listen on {path:?}"), error);
    let listener = UnixListener::bind(path).map_err(failed)?;
    let file = SocketFile {
        path: path.to_owned(),
    };
    // Closed to everyone else until it belongs to the right group. Who is served does not
    // depend on this: a caller that connects before is checked like any other (DMN-22).
    let set_mode = |mode| fs::set_permissions(path, Permissions::from_mode(mode));
    set_mode(0o600).map_err(failed)?;
    lchown(path, None, Some(control_gid)).map_err(failed)?;
    set_mode(SOCKET_MODE).map_err(failed)?;
    Ok((listener, file))
}

/// Deletes a socket that nothing listens on (DMN-24). Anything else is left alone.
async fn remove_stale(path: &Path) -> Result<(), Error> {
    let what = || format!("listen on {path:?}");
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(Error::failed(what(), error)),
        Ok(found) if !found.file_type().is_socket() => {
            return Err(Error::Failed {
                what: what(),
                why: "something that is not a socket is in its place".to_owned(),
                next: format!("Move {path:?} away, then start the daemon again."),
            });
        }
        Ok(_) => {}
    }
    match UnixStream::connect(path).await {
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
            fs::remove_file(path).map_err(|error| Error::failed(what(), error))
        }
        // A daemon that is too busy to answer is alive too.
        Err(error) if error.kind() != io::ErrorKind::WouldBlock => {
            Err(Error::failed(what(), error))
        }
        _ => Err(Error::AlreadyRunning {
            holds: path.to_owned(),
            pid: None,
        }),
    }
}

/// The connections made to the socket, for as long as the daemon asks for them.
pub fn connections(listener: UnixListener) -> impl Stream<Item = io::Result<Connection>> {
    UnixListenerStream::new(listener).then(|connection| async {
        if let Err(error) = &connection {
            tracing::warn!(%error, "Could not accept a connection. Trying again.");
            tokio::time::sleep(ACCEPT_AGAIN_AFTER).await;
        }
        connection.map(Connection)
    })
}

/// One client's connection. It is a `UnixStream` that the daemon can also close from outside.
pub struct Connection(pub UnixStream);

/// The other end of a connection. Every request that comes through it carries one.
#[derive(Clone)]
pub struct Peer {
    /// Read from the socket when the connection was made. `None` if that failed.
    pub uid: Option<u32>,
    /// The same socket. `None` if the process has too many files open.
    socket: Option<Arc<std::os::unix::net::UnixStream>>,
}

impl Peer {
    /// Closes the connection, whatever is still under way in it.
    pub fn hang_up(&self) {
        if let Some(socket) = &self.socket {
            // It fails only if the connection is closed already.
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl Connected for Connection {
    type ConnectInfo = Peer;

    fn connect_info(&self) -> Peer {
        let socket = self.0.as_fd().try_clone_to_owned();
        Peer {
            uid: self.0.peer_cred().ok().map(|peer| peer.uid()),
            socket: socket.ok().map(|socket| Arc::new(socket.into())),
        }
    }
}

impl AsyncRead for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_read(cx, buffer)
    }
}

impl AsyncWrite for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write(cx, bytes)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        parts: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.0).poll_write_vectored(cx, parts)
    }

    fn is_write_vectored(&self) -> bool {
        self.0.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.0).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fartlek_platform::ProcessIds;
    use std::os::unix::fs::MetadataExt;

    /// A group other than this process's own that it may give a file to. An ordinary user
    /// may only use groups they are in, so for one in no other group this is their own.
    fn another_group() -> u32 {
        let ids = ProcessIds::current();
        if ids.is_root() {
            return 900;
        }
        rustix::process::getgroups()
            .unwrap()
            .into_iter()
            .map(rustix::process::Gid::as_raw)
            .find(|gid| *gid != ids.gid)
            .unwrap_or(ids.gid)
    }

    #[tokio::test]
    async fn dmn_21_the_socket_belongs_to_the_daemon_and_the_control_group() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.sock");
        let control_gid = another_group();

        let (_listener, _file) = listen(&path, control_gid).await.unwrap();

        let found = fs::symlink_metadata(&path).unwrap();
        assert!(found.file_type().is_socket());
        assert_eq!(found.mode() & 0o7777, 0o660);
        // The daemon's own user, which is root whenever it is not simulated (DMN-3).
        assert_eq!(found.uid(), ProcessIds::current().uid);
        assert_eq!(found.gid(), control_gid);
    }

    #[tokio::test]
    async fn dmn_24_a_stale_socket_is_replaced_and_a_live_one_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.sock");
        let gid = ProcessIds::current().gid;

        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(path.exists(), "the stale socket is there");
        let (listener, file) = listen(&path, gid).await.unwrap();

        let second = listen(&path, gid).await;
        assert!(matches!(second, Err(Error::AlreadyRunning { .. })));
        let (client, accepted) = tokio::join!(UnixStream::connect(&path), listener.accept());
        client.unwrap();
        accepted.unwrap();

        drop(file);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn dmn_24_something_that_is_not_a_socket_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("daemon.sock");
        fs::write(&path, "precious").unwrap();

        let Err(error) = listen(&path, ProcessIds::current().gid).await else {
            panic!("a file was replaced");
        };
        assert!(error.to_string().contains("not a socket"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "precious");
    }
}
