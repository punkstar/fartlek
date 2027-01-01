//! Where a guest may connect to (LNX-23, LNX-24).

use std::fmt;
use std::net::{Ipv4Addr, SocketAddrV4};

/// Every block that is not part of the public internet: IANA's registry of special IPv4 addresses,
/// multicast, and what is reserved.
const NOT_PUBLIC: [(Ipv4Addr, u32); 15] = [
    (Ipv4Addr::new(0, 0, 0, 0), 8),
    (Ipv4Addr::new(10, 0, 0, 0), 8),
    (Ipv4Addr::new(100, 64, 0, 0), 10),
    (Ipv4Addr::new(127, 0, 0, 0), 8),
    (Ipv4Addr::new(169, 254, 0, 0), 16),
    (Ipv4Addr::new(172, 16, 0, 0), 12),
    (Ipv4Addr::new(192, 0, 0, 0), 24),
    (Ipv4Addr::new(192, 0, 2, 0), 24),
    (Ipv4Addr::new(192, 88, 99, 0), 24),
    (Ipv4Addr::new(192, 168, 0, 0), 16),
    (Ipv4Addr::new(198, 18, 0, 0), 15),
    (Ipv4Addr::new(198, 51, 100, 0), 24),
    (Ipv4Addr::new(203, 0, 113, 0), 24),
    (Ipv4Addr::new(224, 0, 0, 0), 4),
    (Ipv4Addr::new(240, 0, 0, 0), 4),
];

const MAIL: u16 = 25;

/// Why the gateway did not open a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refusal {
    /// The address is not one of the public internet.
    NotPublic,
    /// It is an address of this Mac.
    ThisMac,
    /// The port is the one on which mail servers take mail from each other.
    Mail,
    /// It could not be found out which addresses this Mac has.
    Unsure,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotPublic => "it is not a public address",
            Self::ThisMac => "it is an address of this Mac",
            Self::Mail => "port 25 is for sending mail",
            Self::Unsure => "the addresses of this Mac could not be read",
        })
    }
}

pub(crate) fn is_public(address: Ipv4Addr) -> bool {
    !NOT_PUBLIC.iter().any(|(block, length)| {
        let mask = u32::MAX << (32 - length);
        u32::from(address) & mask == u32::from(*block)
    })
}

/// Whether a guest may connect to `to`, on a Mac that has the addresses `own`.
pub(crate) fn allowed(
    to: SocketAddrV4,
    own: std::io::Result<Vec<Ipv4Addr>>,
) -> Result<(), Refusal> {
    if !is_public(*to.ip()) {
        return Err(Refusal::NotPublic);
    }
    if to.port() == MAIL {
        return Err(Refusal::Mail);
    }
    match own {
        Err(_) => Err(Refusal::Unsure),
        Ok(own) if own.contains(to.ip()) => Err(Refusal::ThisMac),
        Ok(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn to(address: &str, port: u16) -> Result<(), Refusal> {
        let own = vec![Ipv4Addr::LOCALHOST, Ipv4Addr::new(81, 2, 69, 142)];
        allowed(
            SocketAddrV4::new(address.parse().expect("an address"), port),
            Ok(own),
        )
    }

    #[test]
    fn lnx_23_only_public_addresses() {
        for address in [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "10.255.255.255",
            "100.64.0.1",
            "100.127.255.255",
            "127.0.0.1",
            "127.8.8.8",
            "169.254.169.254",
            "172.16.0.1",
            "172.31.255.255",
            "192.0.0.1",
            "192.0.2.1",
            "192.88.99.1",
            "192.168.0.1",
            "192.168.255.255",
            "198.18.0.1",
            "198.19.255.255",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.251",
            "239.255.255.250",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert_eq!(to(address, 443), Err(Refusal::NotPublic), "{address}");
        }
        for address in [
            "1.1.1.1",
            "9.255.255.255",
            "11.0.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "126.255.255.255",
            "128.0.0.0",
            "172.15.255.255",
            "172.32.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "223.255.255.255",
        ] {
            assert_eq!(to(address, 443), Ok(()), "{address}");
        }
    }

    #[test]
    fn lnx_23_not_this_macs_own_public_address() {
        assert_eq!(to("81.2.69.142", 443), Err(Refusal::ThisMac));
        let unsure = allowed(
            SocketAddrV4::new(Ipv4Addr::new(1, 1, 1, 1), 443),
            Err(std::io::Error::other("no list")),
        );
        assert_eq!(unsure, Err(Refusal::Unsure));
    }

    #[test]
    fn lnx_24_no_mail() {
        assert_eq!(to("1.1.1.1", 25), Err(Refusal::Mail));
        assert_eq!(to("1.1.1.1", 587), Ok(()));
    }
}
