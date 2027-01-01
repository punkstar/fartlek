//! The wire to the guest: frames in, frames out, and never more than a fixed number of them waiting.

use std::collections::VecDeque;
use std::io;
use std::task::{Context, Poll, ready};

use smoltcp::phy::{Checksum, ChecksumCapabilities, Device, DeviceCapabilities, Medium};
use smoltcp::time::Instant;
use tokio::io::ReadBuf;
use tokio::net::UnixDatagram;

use crate::LARGEST_PACKET;
use crate::packet::{self, ETHERNET};

/// How many frames may wait for the guest, and how many of its own may wait for smoltcp.
const MOST_WAITING: usize = 256;

pub(crate) struct Wire {
    socket: UnixDatagram,
    /// IP packets for smoltcp.
    received: VecDeque<Vec<u8>>,
    /// Frames for the guest.
    sending: VecDeque<Vec<u8>>,
    /// Lets smoltcp take a packet even when there is no room for its answer.
    regardless: bool,
}

/// How sending went.
pub(crate) enum Sent {
    All,
    /// Some wait until the socket says that it takes more.
    Later,
    /// Some wait, and the socket will not say when it takes more. macOS does that.
    TryAgain,
}

impl Wire {
    pub(crate) fn new(socket: UnixDatagram) -> Self {
        Self {
            socket,
            received: VecDeque::new(),
            sending: VecDeque::new(),
            regardless: false,
        }
    }

    pub(crate) fn is_full(&self) -> bool {
        self.sending.len() >= MOST_WAITING
    }

    pub(crate) fn takes_more(&self) -> bool {
        self.received.len() < MOST_WAITING && !self.is_full()
    }

    /// Puts a frame in the queue. One that finds no room is lost, as on any network.
    pub(crate) fn send(&mut self, frame: Vec<u8>) {
        if !self.is_full() {
            self.sending.push_back(frame);
        }
    }

    #[cfg(test)]
    pub(crate) fn forget_sending(&mut self) {
        self.sending.clear();
    }

    pub(crate) fn hand_over(&mut self, packet: &[u8]) {
        self.received.push_back(packet.to_vec());
    }

    /// Has `act` see this packet before all others, and nothing else if it takes only one.
    pub(crate) fn hand_over_alone(&mut self, packet: Vec<u8>, act: impl FnOnce(&mut Self)) {
        let others = std::mem::take(&mut self.received);
        self.received.push_back(packet);
        self.regardless = true;
        act(self);
        self.regardless = false;
        self.received = others;
    }

    pub(crate) fn poll_receive(
        &self,
        context: &mut Context<'_>,
        buffer: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        let mut buffer = ReadBuf::new(buffer);
        ready!(self.socket.poll_recv(context, &mut buffer))?;
        Poll::Ready(Ok(buffer.filled().len()))
    }

    pub(crate) fn send_waiting(&mut self, context: &mut Context<'_>) -> io::Result<Sent> {
        while let Some(frame) = self.sending.front() {
            match self.socket.poll_send(context, frame) {
                Poll::Pending => return Ok(Sent::Later),
                Poll::Ready(Ok(_)) => {
                    self.sending.pop_front();
                }
                Poll::Ready(Err(error))
                    if rustix::io::Errno::from_io_error(&error)
                        == Some(rustix::io::Errno::NOBUFS) =>
                {
                    return Ok(Sent::TryAgain);
                }
                Poll::Ready(Err(error)) => return Err(error),
            }
        }
        Ok(Sent::All)
    }
}

pub(crate) struct Received(Vec<u8>);

impl smoltcp::phy::RxToken for Received {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

pub(crate) struct Sending<'a>(&'a mut VecDeque<Vec<u8>>);

impl smoltcp::phy::TxToken for Sending<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, length: usize, f: F) -> R {
        let mut frame = packet::frame(length);
        let result = f(&mut frame[ETHERNET..]);
        self.0.push_back(frame);
        result
    }
}

impl Device for Wire {
    type RxToken<'a> = Received;
    type TxToken<'a> = Sending<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Received, Sending<'_>)> {
        if self.is_full() && !self.regardless {
            return None;
        }
        let packet = self.received.pop_front()?;
        Some((Received(packet), Sending(&mut self.sending)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Sending<'_>> {
        if self.is_full() {
            return None;
        }
        Some(Sending(&mut self.sending))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ip;
        capabilities.max_transmission_unit = LARGEST_PACKET;
        // A guest may leave the sums to a network card. Nothing is lost between the two memories.
        let mut sums = ChecksumCapabilities::default();
        sums.ipv4 = Checksum::Tx;
        sums.tcp = Checksum::Tx;
        capabilities.checksum = sums;
        capabilities
    }
}
