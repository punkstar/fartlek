//! The gateway as the guest's name server (LNX-24).
//!
//! It reads one question, asks the Mac for the name's addresses, and writes an answer of its own.
//! No byte of the guest's goes any further than the name, and no address of the local network comes
//! back.

use std::net::Ipv4Addr;

use crate::address::is_public;

const HEADER: usize = 12;
const ADDRESS: u16 = 1;
const INTERNET: u16 = 1;
const MOST_ADDRESSES: usize = 16;
const SECONDS: u32 = 30;

const FORMAT_ERROR: u8 = 1;
const FAILED: u8 = 2;
const NO_SUCH_NAME: u8 = 3;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Asked {
    /// The name has to be looked up.
    LookUp(Question),
    /// This can be answered at once.
    Answer(Vec<u8>),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Question {
    pub(crate) name: String,
    id: [u8; 2],
    /// The question as it was asked: the name, the type and the class.
    asked: Vec<u8>,
}

/// Reads what the guest sent to the name server. `None` is no question at all.
pub(crate) fn read(packet: &[u8]) -> Option<Asked> {
    let header = packet.get(..HEADER)?;
    let id = [header[0], header[1]];
    let is_answer = header[2] & 0x80 != 0;
    if is_answer {
        return None;
    }
    let plain = header[2] & 0x78 == 0 && header[4..6] == [0, 1];
    let Some((name, length)) = plain.then(|| name(&packet[HEADER..])).flatten() else {
        return Some(Asked::Answer(answer(id, &[], FORMAT_ERROR, &[])));
    };
    let asked = packet.get(HEADER..HEADER + length + 4)?.to_vec();
    let kind = u16::from_be_bytes([asked[length], asked[length + 1]]);
    let class = u16::from_be_bytes([asked[length + 2], asked[length + 3]]);
    let question = Question { name, id, asked };
    if is_local(&question.name) {
        return Some(Asked::Answer(question.answer_with(NO_SUCH_NAME, &[])));
    }
    if kind != ADDRESS || class != INTERNET {
        // The name may well exist. It has nothing of this kind.
        return Some(Asked::Answer(question.answer_with(0, &[])));
    }
    Some(Asked::LookUp(question))
}

/// A name that only the local network could know. The Mac would ask around for it.
fn is_local(name: &str) -> bool {
    match name.rsplit_once('.') {
        None => true,
        Some((_, last)) => ["local", "localhost", "arpa", "internal", "lan", "home"]
            .iter()
            .any(|local| last.eq_ignore_ascii_case(local)),
    }
}

/// Reads a name, and says how many bytes it took.
fn name(bytes: &[u8]) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut at = 0;
    loop {
        let length = usize::from(*bytes.get(at)?);
        at += 1;
        if length == 0 {
            break;
        }
        let label = bytes.get(at..at + length)?;
        let plain = label
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
        if length > 63 || !plain {
            return None;
        }
        if !name.is_empty() {
            name.push('.');
        }
        name.extend(label.iter().map(|byte| char::from(*byte)));
        at += length;
        if name.len() > 253 {
            return None;
        }
    }
    Some((name, at))
}

impl Question {
    /// Answers with what the Mac found. Addresses that the guest may not connect to are left out.
    pub(crate) fn answer(&self, found: std::io::Result<Vec<Ipv4Addr>>) -> Vec<u8> {
        let Ok(mut found) = found else {
            return self.answer_with(FAILED, &[]);
        };
        found.retain(|address| is_public(*address));
        found.truncate(MOST_ADDRESSES);
        let code = if found.is_empty() { NO_SUCH_NAME } else { 0 };
        self.answer_with(code, &found)
    }

    fn answer_with(&self, code: u8, addresses: &[Ipv4Addr]) -> Vec<u8> {
        answer(self.id, &self.asked, code, addresses)
    }
}

fn answer(id: [u8; 2], asked: &[u8], code: u8, addresses: &[Ipv4Addr]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(512);
    packet.extend(id);
    // An answer, to a question that wanted it looked up, by a server that does that.
    packet.extend([0x81, 0x80 | code]);
    packet.extend([0, u8::from(!asked.is_empty())]);
    let count = u16::try_from(addresses.len()).unwrap_or(0);
    packet.extend(count.to_be_bytes());
    packet.extend([0; 4]);
    packet.extend(asked);
    for address in addresses.iter().take(count.into()) {
        // The name is the one that begins after the header.
        packet.extend([0xc0, 0x0c]);
        packet.extend(ADDRESS.to_be_bytes());
        packet.extend(INTERNET.to_be_bytes());
        packet.extend(SECONDS.to_be_bytes());
        packet.extend([0, 4]);
        packet.extend(address.octets());
    }
    packet
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn ask(name: &str, kind: u16) -> Vec<u8> {
        let mut packet = vec![7, 9, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            packet.push(u8::try_from(label.len()).expect("a short label"));
            packet.extend(label.as_bytes());
        }
        packet.push(0);
        packet.extend(kind.to_be_bytes());
        packet.extend([0, 1]);
        packet
    }

    fn code(packet: &[u8]) -> u8 {
        packet[3] & 15
    }

    #[test]
    fn lnx_24_a_name_is_looked_up() {
        let Some(Asked::LookUp(question)) = read(&ask("api.github.com", ADDRESS)) else {
            panic!("nothing to look up")
        };
        assert_eq!(question.name, "api.github.com");
        let answer = question.answer(Ok(vec![Ipv4Addr::new(140, 82, 121, 6)]));
        assert_eq!(answer[..8], [7, 9, 0x81, 0x80, 0, 1, 0, 1]);
        assert_eq!(answer[answer.len() - 4..], [140, 82, 121, 6]);
        assert_eq!(
            code(&question.answer(Err(std::io::Error::other("no")))),
            FAILED
        );
    }

    #[test]
    fn lnx_23_a_name_never_gives_away_a_local_address() {
        let Some(Asked::LookUp(question)) = read(&ask("nas.example.com", ADDRESS)) else {
            panic!("nothing to look up")
        };
        let answer = question.answer(Ok(vec![Ipv4Addr::new(192, 168, 1, 9)]));
        assert_eq!(code(&answer), NO_SUCH_NAME);
        assert_eq!(answer[6..8], [0, 0]);
        for local in [
            "nas",
            "nas.local",
            "printer.LOCAL",
            "1.0.168.192.in-addr.arpa",
            "a.lan",
        ] {
            let Some(Asked::Answer(answer)) = read(&ask(local, ADDRESS)) else {
                panic!("{local} would be looked up")
            };
            assert_eq!(code(&answer), NO_SUCH_NAME, "{local}");
        }
    }

    #[test]
    fn lnx_24_other_kinds_of_record_are_empty() {
        let Some(Asked::Answer(answer)) = read(&ask("github.com", 28)) else {
            panic!("IPv6 would be looked up")
        };
        assert_eq!((code(&answer), &answer[6..8]), (0, &[0, 0][..]));
    }

    #[test]
    fn lnx_25_a_broken_question_goes_nowhere() {
        let good = ask("github.com", ADDRESS);
        for length in 0..good.len() {
            assert!(!matches!(read(&good[..length]), Some(Asked::LookUp(_))));
        }
        let mut pointer = good.clone();
        pointer[HEADER] = 0xc0;
        assert!(!matches!(read(&pointer), Some(Asked::LookUp(_))));
        let long = vec!["a".repeat(60); 5].join(".");
        assert!(!matches!(
            read(&ask(&long, ADDRESS)),
            Some(Asked::LookUp(_))
        ));
        assert!(!matches!(
            read(&ask("a b.com", ADDRESS)),
            Some(Asked::LookUp(_))
        ));
        assert!(!matches!(
            read(&ask("a\0.com", ADDRESS)),
            Some(Asked::LookUp(_))
        ));
    }
}
