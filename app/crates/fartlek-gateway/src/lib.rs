//! The network of a Linux machine (LNX-22 to LNX-25).
//!
//! The guest's one network device ends here, in a process of the Mac that has no special rights.
//! Nothing is passed on. The gateway ends each of the guest's connections itself, and opens one of
//! its own to the same address if the guest may connect there. So the guest never puts a packet on
//! a real network, and nothing on one can reach the guest.
//!
//! All of it is one future, which owns everything and is bounded in all that it keeps.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use rustix::net::SendFlags;
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::socket::tcp::{Socket, SocketBuffer, State};
use smoltcp::wire::{HardwareAddress, IpCidr, IpListenEndpoint, Ipv4Cidr};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpStream, UdpSocket, UnixDatagram};
use tokio::task::JoinSet;
use tokio::time::Sleep;

mod address;
mod guest;
mod names;
mod outside;
mod packet;
#[cfg(test)]
mod tests;

pub use address::Refusal;
pub use outside::{Internet, Outside};

use guest::{Sent, Wire};
use names::{Asked, Question};
use packet::Heard;

/// The gateway's address, which is also the guest's name server.
pub const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 1);
/// The only address that the guest has, in a network of 24 bits.
pub const GUEST: Ipv4Addr = Ipv4Addr::new(10, 77, 0, 2);
pub const GATEWAY_MAC: [u8; 6] = [0x02, 0x66, 0x6c, 0x6b, 0x00, 0x01];
/// The address that the guest's network device must be given.
pub const GUEST_MAC: [u8; 6] = [0x02, 0x66, 0x6c, 0x6b, 0x00, 0x02];

/// The largest IP packet, as on an ethernet.
pub(crate) const LARGEST_PACKET: usize = 1500;

const NAMES: u16 = 53;
const MOST_TCP: usize = 512;
const MOST_UDP: usize = 256;
const MOST_LOOK_UPS: usize = 32;
/// How much of a connection is kept in each direction.
const BUFFER: usize = 128 * 1024;
const CONNECT_LIMIT: Duration = Duration::from_secs(30);
const LOOK_UP_LIMIT: Duration = Duration::from_secs(10);
const UDP_IDLE: Duration = Duration::from_secs(120);
/// A guest that answers nothing for this long has forgotten its connection.
const TCP_SILENCE: smoltcp::time::Duration = smoltcp::time::Duration::from_secs(120);
const TCP_ASKS: smoltcp::time::Duration = smoltcp::time::Duration::from_secs(30);
const TIDY: Duration = Duration::from_secs(5);
const TRY_AGAIN: Duration = Duration::from_millis(1);
/// How often it goes around before other work on the same thread gets a turn.
const ROUNDS: usize = 16;
/// How many different refusals are told. A scan would otherwise fill the log.
const MOST_TOLD: usize = 50;

/// A connection that the guest asked for and did not get.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Refused {
    pub to: SocketAddrV4,
    pub why: Refusal,
}

/// Serves the guest whose network device is the other end of `guest`. It returns only when that
/// socket fails, with the reason, and the guest has no network any more.
///
/// `tell` hears of the first refusals, each once.
pub async fn serve(
    guest: UnixDatagram,
    outside: impl Outside,
    tell: impl FnMut(Refused) + Send,
) -> io::Error {
    let mut gateway = match Gateway::new(guest, outside, tell) {
        Ok(gateway) => gateway,
        Err(error) => return error,
    };
    std::future::poll_fn(|context| gateway.poll(context)).await
}

/// A connection, by the guest's port and where it goes to.
type Flow = (u16, SocketAddrV4);

enum Tcp {
    /// The gateway is connecting. The guest's first packet waits for how that goes.
    Connecting(Vec<u8>),
    Open(Open),
}

struct Open {
    handle: SocketHandle,
    stream: TcpStream,
    /// The other side has said all it has to say.
    outside_ended: bool,
    /// The guest has, and the other side knows.
    guest_ended: bool,
}

struct Udp {
    socket: UdpSocket,
    used: Instant,
}

enum Done {
    Connected(Flow, io::Result<TcpStream>),
    LookedUp(u16, Question, io::Result<Vec<Ipv4Addr>>),
}

struct Gateway<O, T> {
    wire: Wire,
    outside: O,
    tell: T,
    told: BTreeSet<Refused>,
    interface: Interface,
    sockets: SocketSet<'static>,
    tcp: HashMap<Flow, Tcp>,
    udp: HashMap<Flow, Udp>,
    working: JoinSet<Done>,
    looking_up: usize,
    began: Instant,
    tidied: Instant,
    alarm: Pin<Box<Sleep>>,
    buffer: Vec<u8>,
}

impl<O: Outside, T: FnMut(Refused)> Gateway<O, T> {
    fn new(guest: UnixDatagram, outside: O, tell: T) -> io::Result<Self> {
        let mut wire = Wire::new(guest);
        let mut config = Config::new(HardwareAddress::Ip);
        // Where its sequence numbers begin.
        config.random_seed = getrandom::u64().map_err(io::Error::other)?;
        let mut interface = Interface::new(config, &mut wire, smoltcp::time::Instant::ZERO);
        interface.update_ip_addrs(|addresses| {
            // There is room for it: the list is empty.
            let _ = addresses.push(IpCidr::Ipv4(Ipv4Cidr::new(GATEWAY, 24)));
        });
        interface.set_any_ip(true);
        interface
            .routes_mut()
            .add_default_ipv4_route(GATEWAY)
            .map_err(io::Error::other)?;
        let now = Instant::now();
        Ok(Self {
            wire,
            outside,
            tell,
            told: BTreeSet::new(),
            interface,
            sockets: SocketSet::new(Vec::new()),
            tcp: HashMap::new(),
            udp: HashMap::new(),
            working: JoinSet::new(),
            looking_up: 0,
            began: now,
            tidied: now,
            alarm: Box::pin(tokio::time::sleep(TIDY)),
            buffer: vec![0; 65536],
        })
    }

    fn now(&self) -> smoltcp::time::Instant {
        let micros = self.began.elapsed().as_micros();
        smoltcp::time::Instant::from_micros(i64::try_from(micros).unwrap_or(i64::MAX))
    }

    fn poll(&mut self, context: &mut Context<'_>) -> Poll<io::Error> {
        for _ in 0..ROUNDS {
            let mut moved = match self.hear_guest(context) {
                Ok(moved) => moved,
                Err(error) => return Poll::Ready(error),
            };
            while let Poll::Ready(Some(done)) = self.working.poll_join_next(context) {
                moved = true;
                // A task that was not finished had no more to say than one that failed, and its
                // connection is tidied away with the others.
                if let Ok(done) = done {
                    self.take(done);
                }
            }
            moved |= self.hear_udp(context);
            let now = self.now();
            self.interface.poll(now, &mut self.wire, &mut self.sockets);
            moved |= self.carry(context);
            let now = self.now();
            self.interface.poll(now, &mut self.wire, &mut self.sockets);
            self.tidy();
            let sent = match self.wire.send_waiting(context) {
                Ok(sent) => sent,
                Err(error) => return Poll::Ready(error),
            };
            if !moved {
                return self.rest(context, &sent);
            }
        }
        context.waker().wake_by_ref();
        Poll::Pending
    }

    /// Sets the alarm for when something is due without anybody saying so.
    fn rest(&mut self, context: &mut Context<'_>, sent: &Sent) -> Poll<io::Error> {
        let due = self
            .interface
            .poll_delay(self.now(), &self.sockets)
            .map_or(TIDY, Duration::from);
        let wait = match sent {
            Sent::All => due.min(TIDY),
            // What is due cannot be sent before the guest has taken more, and that wakes it.
            Sent::Later => due.clamp(TRY_AGAIN, TIDY),
            Sent::TryAgain => TRY_AGAIN,
        };
        self.alarm
            .as_mut()
            .reset(tokio::time::Instant::now() + wait);
        if self.alarm.as_mut().poll(context).is_ready() {
            context.waker().wake_by_ref();
        }
        Poll::Pending
    }

    fn hear_guest(&mut self, context: &mut Context<'_>) -> io::Result<bool> {
        let mut heard = false;
        let mut buffer = std::mem::take(&mut self.buffer);
        let result = loop {
            if !self.wire.takes_more() {
                break Ok(());
            }
            match self.wire.poll_receive(context, &mut buffer) {
                Poll::Pending => break Ok(()),
                Poll::Ready(Err(error)) => break Err(error),
                Poll::Ready(Ok(0)) => break Err(io::ErrorKind::UnexpectedEof.into()),
                Poll::Ready(Ok(length)) => {
                    heard = true;
                    self.take_frame(&buffer[..length]);
                }
            }
        };
        self.buffer = buffer;
        result.map(|()| heard)
    }

    fn take_frame(&mut self, frame: &[u8]) {
        match packet::read(frame) {
            None => {}
            Some(Heard::WhoIs(answer)) => self.wire.send(answer),
            Some(Heard::Udp { from, to, data }) => self.take_udp((from, to), data),
            Some(Heard::Tcp {
                from,
                to,
                opens,
                packet,
            }) => match self.tcp.get(&(from, to)) {
                None if opens => self.open_tcp((from, to), packet),
                // It is asked again while the first packet waits.
                Some(Tcp::Connecting(_)) => {}
                // smoltcp answers one that belongs to no connection by saying so.
                _ => self.wire.hand_over(packet),
            },
        }
    }

    fn may_connect(&mut self, to: SocketAddrV4) -> bool {
        let Err(why) = address::allowed(to, self.outside.own_addresses()) else {
            return true;
        };
        let refused = Refused { to, why };
        if self.told.len() < MOST_TOLD && self.told.insert(refused) {
            (self.tell)(refused);
        }
        false
    }

    fn open_tcp(&mut self, flow: Flow, packet: &[u8]) {
        if self.tcp.len() >= MOST_TCP || !self.may_connect(flow.1) {
            self.refuse_tcp(packet.to_vec());
            return;
        }
        self.tcp.insert(flow, Tcp::Connecting(packet.to_vec()));
        let outside = self.outside.clone();
        self.working.spawn(async move {
            let stream = tokio::time::timeout(CONNECT_LIMIT, outside.tcp(flow.1))
                .await
                .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
            Done::Connected(flow, stream)
        });
    }

    /// Answers a first packet as a closed port does.
    fn refuse_tcp(&mut self, packet: Vec<u8>) {
        // No socket listens now, and that is what smoltcp does then.
        self.take_alone(packet);
    }

    fn take_alone(&mut self, packet: Vec<u8>) {
        let now = self.now();
        let (interface, sockets) = (&mut self.interface, &mut self.sockets);
        self.wire.hand_over_alone(packet, |wire| {
            interface.poll_ingress_single(now, wire, sockets);
        });
    }

    fn take(&mut self, done: Done) {
        match done {
            Done::LookedUp(to, question, found) => {
                self.looking_up = self.looking_up.saturating_sub(1);
                self.answer_question(to, &question.answer(found));
            }
            Done::Connected(flow, stream) => {
                let Some(Tcp::Connecting(packet)) = self.tcp.remove(&flow) else {
                    return;
                };
                match stream {
                    Err(_) => self.refuse_tcp(packet),
                    Ok(stream) => self.accept_tcp(flow, packet, stream),
                }
            }
        }
    }

    fn accept_tcp(&mut self, flow: Flow, packet: Vec<u8>, stream: TcpStream) {
        let mut socket = Socket::new(
            SocketBuffer::new(vec![0; BUFFER]),
            SocketBuffer::new(vec![0; BUFFER]),
        );
        socket.set_nagle_enabled(false);
        socket.set_timeout(Some(TCP_SILENCE));
        socket.set_keep_alive(Some(TCP_ASKS));
        let listened = socket.listen(IpListenEndpoint {
            addr: Some((*flow.1.ip()).into()),
            port: flow.1.port(),
        });
        if listened.is_err() {
            self.refuse_tcp(packet);
            return;
        }
        // It listens for exactly this one packet: nothing else is handed over meanwhile.
        let handle = self.sockets.add(socket);
        self.take_alone(packet);
        if self.sockets.get::<Socket>(handle).state() != State::SynReceived {
            self.sockets.remove(handle);
            return;
        }
        self.tcp.insert(
            flow,
            Tcp::Open(Open {
                handle,
                stream,
                outside_ended: false,
                guest_ended: false,
            }),
        );
    }

    /// Carries what there is between each connection's two halves.
    fn carry(&mut self, context: &mut Context<'_>) -> bool {
        let mut moved = false;
        let sockets = &mut self.sockets;
        self.tcp.retain(|_, tcp| {
            let Tcp::Open(open) = tcp else { return true };
            let socket = sockets.get_mut::<Socket>(open.handle);
            let over = match socket.state() {
                // It listens again when the guest takes back its first packet.
                State::Closed | State::Listen => true,
                State::TimeWait => open.guest_ended,
                _ => false,
            };
            if over {
                sockets.remove(open.handle);
                moved = true;
                return false;
            }
            match open.carry(socket, context) {
                Ok(any) => moved |= any,
                // The guest hears that it broke, and the next round puts it away.
                Err(_) => {
                    socket.abort();
                    moved = true;
                }
            }
            true
        });
        moved
    }

    fn take_udp(&mut self, flow: Flow, data: &[u8]) {
        let (from, to) = flow;
        if *to.ip() == GATEWAY {
            if to.port() == NAMES {
                self.take_question(from, data);
            }
            return;
        }
        if !self.udp.contains_key(&flow) {
            if !self.may_connect(to) {
                return;
            }
            if self.udp.len() >= MOST_UDP {
                let oldest = self.udp.iter().min_by_key(|(_, udp)| udp.used);
                if let Some(oldest) = oldest.map(|(flow, _)| *flow) {
                    self.udp.remove(&oldest);
                }
            }
            let Ok(socket) = self.outside.udp(to) else {
                return;
            };
            let used = Instant::now();
            self.udp.insert(flow, Udp { socket, used });
        }
        if let Some(udp) = self.udp.get_mut(&flow) {
            udp.used = Instant::now();
            // One that cannot be sent is lost, as on any network. The socket is asked itself: tokio
            // would say of a new one that it takes nothing yet.
            let _ = rustix::net::send(&udp.socket, data, SendFlags::DONTWAIT);
        }
    }

    fn hear_udp(&mut self, context: &mut Context<'_>) -> bool {
        let mut moved = false;
        self.udp.retain(|(from, to), udp| {
            while !self.wire.is_full() {
                let mut buffer = ReadBuf::new(&mut self.buffer);
                match udp.socket.poll_recv(context, &mut buffer) {
                    Poll::Pending => break,
                    // Nobody is there. What the guest sends next gets a new socket.
                    Poll::Ready(Err(_)) => return false,
                    Poll::Ready(Ok(())) => {
                        moved = true;
                        udp.used = Instant::now();
                        if let Some(frame) = packet::udp(*to, *from, buffer.filled()) {
                            self.wire.send(frame);
                        }
                    }
                }
            }
            true
        });
        moved
    }

    fn take_question(&mut self, from: u16, data: &[u8]) {
        match names::read(data) {
            None => {}
            Some(Asked::Answer(answer)) => self.answer_question(from, &answer),
            Some(Asked::LookUp(question)) => {
                // The guest asks again after a while.
                if self.looking_up >= MOST_LOOK_UPS {
                    return;
                }
                self.looking_up += 1;
                let outside = self.outside.clone();
                self.working.spawn(async move {
                    let look_up = outside.look_up(question.name.clone());
                    let found = tokio::time::timeout(LOOK_UP_LIMIT, look_up)
                        .await
                        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()));
                    Done::LookedUp(from, question, found)
                });
            }
        }
    }

    fn answer_question(&mut self, to: u16, answer: &[u8]) {
        if let Some(frame) = packet::udp(SocketAddrV4::new(GATEWAY, NAMES), to, answer) {
            self.wire.send(frame);
        }
    }

    fn tidy(&mut self) {
        if self.tidied.elapsed() < TIDY {
            return;
        }
        self.tidied = Instant::now();
        self.udp.retain(|_, udp| udp.used.elapsed() < UDP_IDLE);
    }
}

impl Open {
    fn carry(&mut self, socket: &mut Socket<'_>, context: &mut Context<'_>) -> io::Result<bool> {
        let mut moved = false;
        while socket.can_recv() {
            let stream = Pin::new(&mut self.stream);
            let written = socket
                .recv(|data| match stream.poll_write(context, data) {
                    Poll::Ready(Ok(length)) => (length, Poll::Ready(Ok(length))),
                    other => (0, other),
                })
                .map_err(io::Error::other)?;
            match written {
                Poll::Pending => break,
                Poll::Ready(Ok(0)) => return Err(io::ErrorKind::WriteZero.into()),
                Poll::Ready(result) => {
                    result?;
                    moved = true;
                }
            }
        }
        let said_all = socket.state() != State::SynReceived && !socket.may_recv();
        if said_all && !self.guest_ended {
            // For a TCP stream this is never pending.
            if let Poll::Ready(result) = Pin::new(&mut self.stream).poll_shutdown(context) {
                // The other side may have gone first.
                if result.is_err() && !self.outside_ended {
                    result?;
                }
                self.guest_ended = true;
                moved = true;
            }
        }
        while !self.outside_ended && socket.can_send() {
            let stream = Pin::new(&mut self.stream);
            let read = socket
                .send(|room| {
                    let mut room = ReadBuf::new(room);
                    match stream.poll_read(context, &mut room) {
                        Poll::Ready(Ok(())) => {
                            let length = room.filled().len();
                            (length, Poll::Ready(Ok(length)))
                        }
                        Poll::Ready(Err(error)) => (0, Poll::Ready(Err(error))),
                        Poll::Pending => (0, Poll::Pending),
                    }
                })
                .map_err(io::Error::other)?;
            match read {
                Poll::Pending => break,
                Poll::Ready(result) => {
                    moved = true;
                    if result? == 0 {
                        self.outside_ended = true;
                        socket.close();
                    }
                }
            }
        }
        Ok(moved)
    }
}
