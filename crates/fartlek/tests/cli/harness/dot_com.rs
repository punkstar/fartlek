//! A pretend github.com for the real client, TLS and all.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rcgen::{CertifiedKey, generate_simple_self_signed};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::crypto::aws_lc_rs;
use tokio_rustls::rustls::{ServerConfig, version::TLS13};

use super::{Fartlek, SimulatedDaemon, fartlek};

const HOST: &str = "api.github.com";

/// A person's own surroundings, with an internet in which github.com is the fake GitHub of a
/// simulated daemon. That daemon is never named, so `fartlek` behaves as it does for real.
///
/// It is a web proxy that answers for github.com, with a certificate that only the commands
/// it prepares trust. They find that through `SSL_CERT_FILE`, which works on Linux only.
pub struct DotCom {
    pub github: SimulatedDaemon,
    home: TempDir,
    proxy: String,
    _runtime: tokio::runtime::Runtime,
}

impl DotCom {
    pub fn start() -> Self {
        let github = SimulatedDaemon::start();
        let home = tempfile::tempdir().expect("a home");

        let CertifiedKey { cert, signing_key } =
            generate_simple_self_signed([HOST.to_owned()]).expect("a certificate");
        fs::write(home.path().join("trusted.pem"), cert.pem()).expect("a certificate");
        let key = signing_key.serialize_der().try_into().expect("a key");
        let tls = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
            .with_protocol_versions(&[&TLS13])
            .expect("a protocol")
            .with_no_client_auth()
            .with_single_cert(vec![cert.der().clone()], key)
            .expect("a server");
        let tls = TlsAcceptor::from(Arc::new(tls));

        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let listener = runtime.block_on(TcpListener::bind("127.0.0.1:0"));
        let listener = listener.expect("a proxy");
        let proxy = format!("http://{}", listener.local_addr().expect("an address"));
        let socket = github.dir().join("github.sock");
        runtime.spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(pass_on(stream, tls.clone(), socket.clone()));
            }
        });
        Self {
            github,
            home,
            proxy,
            _runtime: runtime,
        }
    }

    pub fn home(&self) -> &Path {
        self.home.path()
    }

    /// Prepares a command that this person runs.
    pub fn command(&self, args: &[&str]) -> Fartlek {
        let text = |path: &Path| path.to_str().expect("a path that is text").to_owned();
        fartlek(args)
            .home(self.home())
            .env("SSL_CERT_FILE", &text(&self.home().join("trusted.pem")))
            .env("HTTPS_PROXY", &self.proxy)
    }
}

async fn pass_on(mut client: TcpStream, tls: TlsAcceptor, github: PathBuf) -> io::Result<()> {
    let mut asked = Vec::new();
    while !asked.ends_with(b"\r\n\r\n") {
        asked.push(client.read_u8().await?);
    }
    if !asked.starts_with(format!("CONNECT {HOST}:443 ").as_bytes()) {
        return client.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n").await;
    }
    client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?;
    let mut client = tls.accept(client).await?;
    let mut github = UnixStream::connect(github).await?;
    copy_bidirectional(&mut client, &mut github).await?;
    Ok(())
}
