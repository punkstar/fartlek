//! What the gateway asks of the Mac.

use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddrV4};

use tokio::net::{TcpStream, UdpSocket};

/// The Mac's side of the gateway. The gateway asks it to connect only to where a guest may.
pub trait Outside: Clone + Send + 'static {
    /// Every IPv4 address that this Mac has now, on any interface.
    fn own_addresses(&self) -> io::Result<Vec<Ipv4Addr>>;

    fn look_up(&self, name: String) -> impl Future<Output = io::Result<Vec<Ipv4Addr>>> + Send;

    fn tcp(&self, to: SocketAddrV4) -> impl Future<Output = io::Result<TcpStream>> + Send;

    /// A socket that sends to `to` and hears from nobody else.
    fn udp(&self, to: SocketAddrV4) -> io::Result<UdpSocket>;
}

/// The real network.
#[derive(Clone)]
pub struct Internet {
    own_addresses: fn() -> io::Result<Vec<Ipv4Addr>>,
}

impl Internet {
    /// `own_addresses` finds this Mac's addresses, which only the platform seam may ask for.
    pub fn new(own_addresses: fn() -> io::Result<Vec<Ipv4Addr>>) -> Self {
        Self { own_addresses }
    }
}

impl Outside for Internet {
    fn own_addresses(&self) -> io::Result<Vec<Ipv4Addr>> {
        (self.own_addresses)()
    }

    async fn look_up(&self, name: String) -> io::Result<Vec<Ipv4Addr>> {
        // The last dot keeps the Mac from adding its own network's name to it.
        let found = tokio::net::lookup_host((format!("{name}."), 0)).await?;
        Ok(found
            .filter_map(|address| match address.ip() {
                IpAddr::V4(address) => Some(address),
                IpAddr::V6(_) => None,
            })
            .collect())
    }

    async fn tcp(&self, to: SocketAddrV4) -> io::Result<TcpStream> {
        let stream = TcpStream::connect(to).await?;
        stream.set_nodelay(true)?;
        Ok(stream)
    }

    fn udp(&self, to: SocketAddrV4) -> io::Result<UdpSocket> {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.connect(to)?;
        socket.set_nonblocking(true)?;
        UdpSocket::from_std(socket)
    }
}
