//! A pretend guest talks to the gateway over the same kind of socket as a real one.

use std::sync::{Arc, Mutex};

use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

use super::*;

const PUBLIC: Ipv4Addr = Ipv4Addr::new(1, 1, 1, 1);
const OWN: Ipv4Addr = Ipv4Addr::new(81, 2, 69, 142);

/// Every connection ends at a program of the test, and is written down.
#[derive(Clone, Default)]
struct Pretend {
    tcp: Option<SocketAddrV4>,
    udp: Option<SocketAddrV4>,
    asked: Arc<Mutex<Vec<SocketAddrV4>>>,
}

impl Pretend {
    fn note(&self, to: SocketAddrV4) {
        self.asked.lock().expect("the list").push(to);
    }

    fn asked(&self) -> Vec<SocketAddrV4> {
        self.asked.lock().expect("the list").clone()
    }
}

impl Outside for Pretend {
    fn own_addresses(&self) -> io::Result<Vec<Ipv4Addr>> {
        Ok(vec![OWN])
    }

    async fn look_up(&self, name: String) -> io::Result<Vec<Ipv4Addr>> {
        match name.as_str() {
            "public.example.com" => Ok(vec![PUBLIC]),
            "trap.example.com" => Ok(vec![Ipv4Addr::new(192, 168, 1, 1)]),
            _ => Err(io::ErrorKind::NotFound.into()),
        }
    }

    async fn tcp(&self, to: SocketAddrV4) -> io::Result<TcpStream> {
        self.note(to);
        let to = self.tcp.ok_or(io::ErrorKind::ConnectionRefused)?;
        TcpStream::connect(to).await
    }

    fn udp(&self, to: SocketAddrV4) -> io::Result<UdpSocket> {
        self.note(to);
        let to = self.udp.ok_or(io::ErrorKind::ConnectionRefused)?;
        let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
        socket.connect(to)?;
        socket.set_nonblocking(true)?;
        UdpSocket::from_std(socket)
    }
}

/// The guest: the same wire as the gateway's, seen from the other end.
struct Guest {
    wire: Wire,
    interface: Interface,
    sockets: SocketSet<'static>,
    began: Instant,
    told: Arc<Mutex<Vec<Refused>>>,
}

fn start(outside: Pretend) -> Guest {
    let (ours, theirs) = UnixDatagram::pair().expect("two ends");
    let told = Arc::new(Mutex::new(Vec::new()));
    let tell = {
        let told = told.clone();
        move |refused| told.lock().expect("the list").push(refused)
    };
    tokio::spawn(serve(theirs, outside, tell));
    let mut wire = Wire::new(ours);
    let mut interface = Interface::new(
        Config::new(HardwareAddress::Ip),
        &mut wire,
        smoltcp::time::Instant::ZERO,
    );
    interface.update_ip_addrs(|addresses| {
        let _ = addresses.push(IpCidr::Ipv4(Ipv4Cidr::new(GUEST, 24)));
    });
    interface
        .routes_mut()
        .add_default_ipv4_route(GATEWAY)
        .expect("a route");
    Guest {
        wire,
        interface,
        sockets: SocketSet::new(Vec::new()),
        began: Instant::now(),
        told,
    }
}

impl Guest {
    /// Runs the guest until `done` has an answer.
    async fn until<R>(&mut self, mut done: impl FnMut(&mut SocketSet<'static>) -> Option<R>) -> R {
        let limit = Instant::now() + Duration::from_secs(30);
        let mut buffer = vec![0; 65536];
        loop {
            std::future::poll_fn(|context| {
                while self.wire.takes_more() {
                    let Poll::Ready(length) = self.wire.poll_receive(context, &mut buffer) else {
                        break;
                    };
                    let length = length.expect("the wire");
                    self.wire.hand_over(&buffer[ETHERNET..length]);
                }
                let micros = self.began.elapsed().as_micros();
                let now = smoltcp::time::Instant::from_micros(
                    i64::try_from(micros).expect("a short test"),
                );
                self.interface.poll(now, &mut self.wire, &mut self.sockets);
                self.wire.send_waiting(context).expect("the wire");
                Poll::Ready(())
            })
            .await;
            if let Some(result) = done(&mut self.sockets) {
                return result;
            }
            assert!(Instant::now() < limit, "nothing happened");
            tokio::time::sleep(Duration::from_micros(200)).await;
        }
    }

    fn connect(&mut self, to: SocketAddrV4, from: u16) -> SocketHandle {
        let mut socket = Socket::new(
            SocketBuffer::new(vec![0; BUFFER]),
            SocketBuffer::new(vec![0; BUFFER]),
        );
        let to = (*to.ip(), to.port());
        socket
            .connect(self.interface.context(), to, from)
            .expect("a free socket");
        self.sockets.add(socket)
    }

    /// Whether the connection was made.
    async fn connected(&mut self, handle: SocketHandle) -> bool {
        self.until(|sockets| match sockets.get::<Socket>(handle).state() {
            State::SynSent => None,
            state => Some(state != State::Closed),
        })
        .await
    }

    async fn say(&mut self, frame: Vec<u8>) {
        self.wire.send(frame);
        self.until(|_| Some(())).await;
    }

    /// The next frame from the gateway.
    async fn hear(&self) -> Vec<u8> {
        let mut buffer = vec![0; 65536];
        let heard = std::future::poll_fn(|context| self.wire.poll_receive(context, &mut buffer));
        let length = tokio::time::timeout(Duration::from_secs(30), heard)
            .await
            .expect("an answer in time")
            .expect("the wire");
        buffer.truncate(length);
        buffer
    }
}

use packet::ETHERNET;

fn to(address: Ipv4Addr, port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(address, port)
}

/// A UDP packet from the guest, made from the gateway's own kind of packet.
fn udp_from_guest(from: u16, to: SocketAddrV4, data: &[u8]) -> Vec<u8> {
    let mut frame = packet::udp(to, from, data).expect("a small packet");
    let ip = &mut frame[ETHERNET..];
    ip[12..16].copy_from_slice(&GUEST.octets());
    ip[16..20].copy_from_slice(&to.ip().octets());
    ip[20..22].copy_from_slice(&from.to_be_bytes());
    ip[22..24].copy_from_slice(&to.port().to_be_bytes());
    frame
}

fn udp_data(frame: &[u8]) -> &[u8] {
    &frame[ETHERNET + 28..]
}

async fn echo() -> (SocketAddrV4, JoinHandle<()>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("a port");
    let std::net::SocketAddr::V4(address) = listener.local_addr().expect("its address") else {
        panic!("not IPv4")
    };
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut reader, mut writer) = stream.split();
                let _ = tokio::io::copy(&mut reader, &mut writer).await;
                let _ = writer.shutdown().await;
            });
        }
    });
    (address, task)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lnx_22_tcp_goes_through_whole_and_ends() {
    let (address, _echo) = echo().await;
    let outside = Pretend {
        tcp: Some(address),
        ..Pretend::default()
    };
    let mut guest = start(outside.clone());
    let handle = guest.connect(to(PUBLIC, 443), 40001);
    assert!(guest.connected(handle).await);
    let sent: Vec<u8> = (0..3_000_000_u32).map(|n| (n % 251) as u8).collect();
    let (mut said, mut heard) = (0, Vec::new());
    guest
        .until(|sockets| {
            let socket = sockets.get_mut::<Socket>(handle);
            if said < sent.len() && socket.can_send() {
                said += socket
                    .send_slice(&sent[said..])
                    .expect("an open connection");
                if said == sent.len() {
                    socket.close();
                }
            }
            while socket.can_recv() {
                socket
                    .recv(|data| {
                        heard.extend_from_slice(data);
                        (data.len(), ())
                    })
                    .expect("an open connection");
            }
            matches!(socket.state(), State::TimeWait | State::Closed).then_some(())
        })
        .await;
    assert!(heard == sent, "{} of {} bytes", heard.len(), sent.len());
    assert_eq!(outside.asked(), [to(PUBLIC, 443)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lnx_22_connections_to_one_place_are_kept_apart() {
    let (address, _echo) = echo().await;
    let mut guest = start(Pretend {
        tcp: Some(address),
        ..Pretend::default()
    });
    let handles: Vec<_> = (0..20_u16)
        .map(|n| guest.connect(to(PUBLIC, 443), 41000 + n))
        .collect();
    for (n, handle) in (0_u8..).zip(&handles) {
        assert!(guest.connected(*handle).await);
        let socket = guest.sockets.get_mut::<Socket>(*handle);
        socket.send_slice(&[n; 10]).expect("an open connection");
    }
    for (n, handle) in (0_u8..).zip(&handles) {
        let heard = guest
            .until(|sockets| {
                let socket = sockets.get_mut::<Socket>(*handle);
                let mut data = [0; 10];
                (socket.recv_queue() == 10).then(|| {
                    socket.recv_slice(&mut data).expect("an open connection");
                    data
                })
            })
            .await;
        assert_eq!(heard, [n; 10]);
    }
}

#[tokio::test]
async fn lnx_23_nothing_is_opened_to_what_is_not_public() {
    let (address, _echo) = echo().await;
    let outside = Pretend {
        tcp: Some(address),
        udp: Some(address),
        ..Pretend::default()
    };
    let mut guest = start(outside.clone());
    let refused = [
        to(Ipv4Addr::new(192, 168, 1, 1), 443),
        to(Ipv4Addr::new(127, 0, 0, 1), 22),
        to(Ipv4Addr::new(169, 254, 169, 254), 80),
        to(Ipv4Addr::new(100, 64, 0, 7), 22),
        to(OWN, 22),
        to(PUBLIC, 25),
        to(GATEWAY, 53),
        to(GATEWAY, 22),
    ];
    for (n, to) in (0_u16..).zip(refused) {
        let handle = guest.connect(to, 42000 + n);
        assert!(!guest.connected(handle).await, "{to}");
        guest.sockets.remove(handle);
        if *to.ip() != GATEWAY {
            guest.say(udp_from_guest(5000, to, b"hello")).await;
        }
    }
    // An answer to something later shows that all of it was read.
    guest
        .say(udp_from_guest(
            5001,
            to(GATEWAY, 53),
            &names::tests::ask("nas", 1),
        ))
        .await;
    guest.hear().await;
    assert_eq!(outside.asked(), []);
    let told = guest.told.lock().expect("the list").clone();
    // Each once, though the guest tried TCP and UDP.
    assert_eq!(told.len(), refused.len());
    assert!(told.contains(&Refused {
        to: to(OWN, 22),
        why: Refusal::ThisMac
    }));
}

#[tokio::test]
async fn lnx_24_a_closed_port_looks_closed() {
    let outside = Pretend::default();
    let mut guest = start(outside.clone());
    let handle = guest.connect(to(PUBLIC, 81), 43000);
    assert!(!guest.connected(handle).await);
    assert_eq!(outside.asked(), [to(PUBLIC, 81)]);
}

#[tokio::test]
async fn lnx_24_udp_and_names() {
    let server = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("a port");
    let std::net::SocketAddr::V4(address) = server.local_addr().expect("its address") else {
        panic!("not IPv4")
    };
    let mut guest = start(Pretend {
        udp: Some(address),
        ..Pretend::default()
    });
    guest
        .say(udp_from_guest(5000, to(PUBLIC, 443), b"ping"))
        .await;
    let mut buffer = [0; 100];
    let (length, from) = server.recv_from(&mut buffer).await.expect("a packet");
    assert_eq!(&buffer[..length], b"ping");
    // One that is too large for the guest is lost, and does no harm.
    server.send_to(&[1; 5000], from).await.expect("sent");
    server.send_to(b"pong", from).await.expect("sent");
    let heard = guest.hear().await;
    assert_eq!(udp_data(&heard), b"pong");
    assert_eq!(heard[ETHERNET + 12..ETHERNET + 16], PUBLIC.octets());

    for (name, addresses, code) in [
        ("public.example.com", 1, 0),
        ("trap.example.com", 0, 3),
        ("gone.example.com", 0, 2),
    ] {
        guest
            .say(udp_from_guest(
                5001,
                to(GATEWAY, 53),
                &names::tests::ask(name, 1),
            ))
            .await;
        let heard = guest.hear().await;
        let answer = udp_data(&heard);
        assert_eq!((answer[7], answer[3] & 15), (addresses, code), "{name}");
    }
}

#[tokio::test]
async fn lnx_24_it_says_who_it_is() {
    let mut guest = start(Pretend::default());
    let mut request = vec![0xff; 6];
    request.extend(GUEST_MAC);
    request.extend([8, 6, 0, 1, 8, 0, 6, 4, 0, 1]);
    request.extend(GUEST_MAC);
    request.extend(GUEST.octets());
    request.extend([0; 6]);
    request.extend(GATEWAY.octets());
    guest.say(request).await;
    let answer = guest.hear().await;
    assert_eq!(answer[..6], GUEST_MAC);
    assert_eq!(answer[22..28], GATEWAY_MAC);
}

/// Numbers that look random and are the same in every run.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, limit: usize) -> usize {
        usize::try_from(self.next() % limit as u64).expect("a small number")
    }
}

#[tokio::test]
async fn lnx_25_made_up_packets_do_no_harm() {
    let (address, _echo) = echo().await;
    let mut gateway = Gateway::new(
        UnixDatagram::pair().expect("two ends").0,
        Pretend {
            tcp: Some(address),
            udp: Some(address),
            ..Pretend::default()
        },
        |_| {},
    )
    .expect("a gateway");
    let mut numbers = Numbers(0x1234_5678_9abc_def1);
    let mut first = packet::frame(60);
    first[ETHERNET..ETHERNET + 40].copy_from_slice(&[
        0x45, 0, 0, 60, 0, 0, 0, 0, 64, 6, 0, 0, 10, 77, 0, 2, 1, 1, 1, 1, 0x9c, 0x40, 1, 0xbb, 0,
        0, 0, 1, 0, 0, 0, 0, 0xa0, 2, 0xff, 0xff, 0, 0, 0, 0,
    ]);
    let question = udp_from_guest(
        5000,
        to(GATEWAY, 53),
        &names::tests::ask("a.example.com", 1),
    );
    for round in 0..60_000 {
        let mut frame = if round % 4 == 0 {
            question.clone()
        } else {
            first.clone()
        };
        for _ in 0..numbers.below(6) {
            // Mostly in the headers, where it matters.
            let at = 12 + numbers.below(frame.len() - 12);
            frame[at] = numbers.next().to_le_bytes()[0];
        }
        // Flags and ports, so that there are many connections in every state.
        frame[ETHERNET + 21] = numbers.next().to_le_bytes()[0];
        if round % 4 != 0 {
            frame[ETHERNET + 33] = numbers.next().to_le_bytes()[0];
        }
        if round % 50 == 0 {
            frame.truncate(numbers.below(frame.len()));
        }
        gateway.take_frame(&frame);
        if round % 20 == 0 {
            std::future::poll_fn(|context| {
                let _ = gateway.poll(context);
                Poll::Ready(())
            })
            .await;
            tokio::task::yield_now().await;
            gateway.wire.forget_sending();
        }
        assert!(gateway.tcp.len() <= MOST_TCP);
        assert!(gateway.udp.len() <= MOST_UDP);
        assert!(gateway.looking_up <= MOST_LOOK_UPS);
        assert!(gateway.sockets.iter().count() <= MOST_TCP);
    }
    assert!(gateway.tcp.len() > 50, "only {}", gateway.tcp.len());
}

#[tokio::test]
async fn lnx_25_there_is_a_limit_to_connections() {
    let outside = Pretend::default();
    let (wire, _guest) = UnixDatagram::pair().expect("two ends");
    let mut gateway = Gateway::new(wire, outside.clone(), |_| {}).expect("a gateway");
    for from in 0..2000 {
        gateway.take_udp((from, to(PUBLIC, 9)), b"x");
        gateway.open_tcp((from, to(PUBLIC, 9)), &[0; 40]);
    }
    assert_eq!(gateway.tcp.len(), MOST_TCP);
    assert!(gateway.udp.len() <= MOST_UDP);
}
