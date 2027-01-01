//! The metrics that Prometheus reads: where they may be served, what they count, and the page itself
//! (`specs/metrics/spec.md`).

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use crate::Invalid;

mod counts;
mod page;

pub use counts::Counts;
pub use page::{Page, RunnerCounted, StorageSeen, write};

/// Where metrics are served unless somebody says otherwise (MET-2).
pub const USUAL: Listen = Listen(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 10062));

/// An address at which metrics may be served.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listen(SocketAddr);

impl Listen {
    /// Reads an IP address and a port (MET-2).
    pub fn parse(text: &str) -> Result<Self, Invalid> {
        let address = address(text)?;
        if address.port() < 1024 {
            return Err(invalid(format!(
                "{} is not a port that metrics can have",
                address.port()
            )));
        }
        Ok(Self(address))
    }

    /// Reads one that is for a real or for a pretend machine. [`check`](Self::check) says whether it is for
    /// this one.
    pub fn parse_for_any(text: &str) -> Result<Self, Invalid> {
        match address(text)? {
            any_port if any_port.port() == 0 && is_this_machine(any_port.ip()) => {
                Ok(Self(any_port))
            }
            _ => Self::parse(text),
        }
    }

    /// The same for a pretend machine, which keeps to the machine that it runs on, and may leave the port to
    /// the system (MET-40).
    pub fn parse_simulated(text: &str) -> Result<Self, Invalid> {
        let listen = Self::parse_for_any(text)?;
        listen.check(true)?;
        Ok(listen)
    }

    /// Whether a machine can have it, which may be a pretend one.
    pub fn check(self, simulated: bool) -> Result<(), Invalid> {
        if !simulated {
            return Self::parse(&self.to_string()).map(drop);
        }
        if self.is_reachable_by_others() {
            return Err(Invalid {
                next: format!("Use an address such as {USUAL}."),
                ..invalid(
                    "a pretend machine is reached only from the machine it runs on".to_owned(),
                )
            });
        }
        Ok(())
    }

    pub fn address(self) -> SocketAddr {
        self.0
    }

    /// Whether it is not only for programs on this machine.
    pub fn is_reachable_by_others(self) -> bool {
        !is_this_machine(self.0.ip())
    }

    /// Whether a request whose `Host` says this is answered (MET-13). A website can have a browser ask, but
    /// what the browser then says is the website's name.
    pub fn answers_to(self, host: Option<&str>) -> bool {
        self.is_reachable_by_others() || host.is_some_and(means_this_machine)
    }
}

impl fmt::Display for Listen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

fn address(text: &str) -> Result<SocketAddr, Invalid> {
    text.parse()
        .map_err(|_| invalid(format!("{text:?} is not an IP address and a port")))
}

fn invalid(why: String) -> Invalid {
    Invalid {
        field: "listen",
        why,
        next: format!(
            "Use an IP address and a port from 1024 to 65535, such as {USUAL} or [::1]:{}.",
            USUAL.0.port()
        ),
    }
}

/// An IPv4 address can also be written as an IPv6 one.
fn is_this_machine(ip: IpAddr) -> bool {
    ip.to_canonical().is_loopback()
}

/// Whether a `Host` header is an address that only this machine can reach, or `localhost`, with or without
/// a port.
fn means_this_machine(host: &str) -> bool {
    if let Ok(address) = host.parse::<SocketAddr>() {
        return is_this_machine(address.ip());
    }
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|c| c.is_ascii_digit()) && !name.contains(':') => {
            name
        }
        _ => host,
    };
    let bare = name.strip_prefix('[').and_then(|it| it.strip_suffix(']'));
    let ip = bare.unwrap_or(name).parse();
    name.eq_ignore_ascii_case("localhost") || ip.is_ok_and(is_this_machine)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn met_2_an_address_and_a_port_are_taken_and_nothing_else() {
        for good in [
            "127.0.0.1:10062",
            "0.0.0.0:1024",
            "[::1]:65535",
            "192.168.1.7:9100",
        ] {
            assert_eq!(Listen::parse(good).unwrap().to_string(), good);
        }
        for bad in [
            "",
            "localhost:10062",
            "mini.local:10062",
            "127.0.0.1",
            "10062",
            ":10062",
            "::1:10062",
            "127.0.0.1:0",
            "127.0.0.1:80",
            "127.0.0.1:1023",
            "127.0.0.1:65536",
            "http://127.0.0.1:10062",
        ] {
            let refused = Listen::parse(bad).expect_err(bad);
            assert_eq!(refused.field, "listen");
            assert!(refused.next.contains("127.0.0.1:10062"), "{refused:?}");
        }
        assert!(!USUAL.is_reachable_by_others());
        assert_eq!(Listen::parse(&USUAL.to_string()), Ok(USUAL));
    }

    #[test]
    fn met_3_an_address_that_others_can_reach_is_known_as_one() {
        let others = |text| Listen::parse(text).unwrap().is_reachable_by_others();
        for only_here in [
            "127.0.0.1:2000",
            "127.9.9.9:2000",
            "[::1]:2000",
            "[::ffff:127.0.0.1]:2000",
        ] {
            assert!(!others(only_here), "{only_here}");
        }
        for everywhere in [
            "0.0.0.0:2000",
            "[::]:2000",
            "192.168.1.7:2000",
            "[fe80::1]:2000",
        ] {
            assert!(others(everywhere), "{everywhere}");
        }
    }

    #[test]
    fn met_40_a_pretend_machine_stays_on_its_own_and_may_leave_the_port_to_the_system() {
        for good in ["127.0.0.1:0", "[::1]:0", "127.0.0.1:10062"] {
            assert!(Listen::parse_simulated(good).is_ok(), "{good}");
        }
        for bad in ["0.0.0.0:0", "0.0.0.0:10062", "127.0.0.1:80", "localhost:0"] {
            assert!(Listen::parse_simulated(bad).is_err(), "{bad}");
        }
        let any_port = Listen::parse_for_any("127.0.0.1:0").unwrap();
        assert!(any_port.check(true).is_ok() && any_port.check(false).is_err());
        let everywhere = Listen::parse_for_any("0.0.0.0:10062").unwrap();
        assert!(everywhere.check(true).is_err() && everywhere.check(false).is_ok());
    }

    #[test]
    fn met_13_only_what_means_this_machine_is_answered_where_only_it_can_ask() {
        for host in [
            "127.0.0.1",
            "127.0.0.1:10062",
            "localhost",
            "LocalHost:10062",
            "[::1]",
            "[::1]:10062",
        ] {
            assert!(USUAL.answers_to(Some(host)), "{host}");
        }
        for host in [
            "",
            "example.com",
            "example.com:10062",
            "localhost.example.com",
            "127.0.0.1.example.com",
            "localhost@example.com",
            "192.168.1.7:10062",
            "0.0.0.0:10062",
        ] {
            assert!(!USUAL.answers_to(Some(host)), "{host}");
        }
        assert!(!USUAL.answers_to(None));
        let everywhere = Listen::parse("0.0.0.0:10062").unwrap();
        assert!(everywhere.answers_to(Some("mini.local:10062")));
    }
}
