//! The guest's packets, as far as the gateway reads and writes them itself. All of TCP is left to
//! smoltcp.

use std::net::{Ipv4Addr, SocketAddrV4};

use smoltcp::phy::ChecksumCapabilities;
use smoltcp::wire::{IpAddress, IpProtocol, Ipv4Packet, Ipv4Repr, TcpPacket, UdpPacket, UdpRepr};

use crate::{GATEWAY, GATEWAY_MAC, GUEST, GUEST_MAC, LARGEST_PACKET};

pub(crate) const ETHERNET: usize = 14;
const IPV4: [u8; 2] = [0x08, 0x00];
const ARP: [u8; 2] = [0x08, 0x06];
const UDP_HEADER: usize = 8;

/// What the gateway makes of one frame from the guest.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Heard<'a> {
    /// The guest asks which device has the gateway's address. This is the answer, a whole frame.
    WhoIs(Vec<u8>),
    Tcp {
        from: u16,
        to: SocketAddrV4,
        /// It asks for a new connection.
        opens: bool,
        packet: &'a [u8],
    },
    Udp {
        from: u16,
        to: SocketAddrV4,
        data: &'a [u8],
    },
}

/// Reads a frame. Whatever is not exactly what this gateway deals with is nothing: IPv6, parts of
/// packets, and anything that does not come from the guest's one address.
pub(crate) fn read(frame: &[u8]) -> Option<Heard<'_>> {
    let (header, rest) = frame.split_at_checked(ETHERNET)?;
    if header[12..] == ARP {
        return who_is(rest);
    }
    if header[12..] != IPV4 {
        return None;
    }
    let ip = Ipv4Packet::new_checked(rest).ok()?;
    if ip.version() != 4
        || ip.src_addr() != GUEST
        || ip.more_frags()
        || ip.frag_offset() != 0
        || usize::from(ip.header_len()) < 20
    {
        return None;
    }
    let to = ip.dst_addr();
    let length = usize::from(ip.total_len());
    match ip.next_header() {
        IpProtocol::Tcp => {
            let tcp = TcpPacket::new_checked(ip.payload()).ok()?;
            Some(Heard::Tcp {
                from: tcp.src_port(),
                to: SocketAddrV4::new(to, tcp.dst_port()),
                opens: tcp.syn() && !tcp.ack() && !tcp.rst() && !tcp.fin(),
                packet: rest.get(..length)?,
            })
        }
        IpProtocol::Udp => {
            let udp = UdpPacket::new_checked(ip.payload()).ok()?;
            Some(Heard::Udp {
                from: udp.src_port(),
                to: SocketAddrV4::new(to, udp.dst_port()),
                data: udp.payload(),
            })
        }
        _ => None,
    }
}

fn who_is(request: &[u8]) -> Option<Heard<'static>> {
    const ASKS: [u8; 8] = [0, 1, 8, 0, 6, 4, 0, 1];
    const ANSWERS: [u8; 8] = [0, 1, 8, 0, 6, 4, 0, 2];
    if request.get(..8)? != ASKS || request.get(24..28)? != GATEWAY.octets() {
        return None;
    }
    let mut frame = header(ARP);
    frame.extend(ANSWERS);
    frame.extend(GATEWAY_MAC);
    frame.extend(GATEWAY.octets());
    frame.extend(GUEST_MAC);
    frame.extend(GUEST.octets());
    Some(Heard::WhoIs(frame))
}

fn header(kind: [u8; 2]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(64);
    frame.extend(GUEST_MAC);
    frame.extend(GATEWAY_MAC);
    frame.extend(kind);
    frame
}

/// A frame for the guest with room for an IP packet of `length` bytes.
pub(crate) fn frame(length: usize) -> Vec<u8> {
    let mut frame = header(IPV4);
    frame.resize(ETHERNET + length, 0);
    frame
}

/// A UDP packet for the guest, or nothing if it does not fit into one.
pub(crate) fn udp(from: SocketAddrV4, to: u16, data: &[u8]) -> Option<Vec<u8>> {
    let ip = Ipv4Repr {
        src_addr: *from.ip(),
        dst_addr: GUEST,
        next_header: IpProtocol::Udp,
        payload_len: UDP_HEADER + data.len(),
        hop_limit: 64,
    };
    let length = ip.buffer_len() + ip.payload_len;
    if length > LARGEST_PACKET {
        return None;
    }
    let mut frame = frame(length);
    let checksums = ChecksumCapabilities::default();
    let mut packet = Ipv4Packet::new_unchecked(&mut frame[ETHERNET..]);
    ip.emit(&mut packet, &checksums);
    UdpRepr {
        src_port: from.port(),
        dst_port: to,
    }
    .emit(
        &mut UdpPacket::new_unchecked(packet.payload_mut()),
        &IpAddress::Ipv4(*from.ip()),
        &IpAddress::Ipv4(Ipv4Addr::from(GUEST.octets())),
        data.len(),
        |payload| payload.copy_from_slice(data),
        &checksums,
    );
    Some(frame)
}
