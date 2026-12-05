//! Links: relays in front of a server that a lockstep pumps, so the network conditions
//! they simulate count in frames, not in wall time.

use std::{
    collections::VecDeque,
    io::{ErrorKind, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket},
    time::Duration,
};

use crate::DriveError;

/// The largest datagram UDP carries.
const MAX_DATAGRAM: usize = 65_536;

/// Options for a [`Link`], from [`Link::to`].
#[derive(Clone, Debug)]
pub struct LinkBuilder {
    server: SocketAddr,
    tcp: bool,
    conditions: Conditions,
    seed: u64,
}

/// The conditions a link simulates, in frames of the lockstep that pumps it.
#[derive(Clone, Copy, Debug)]
struct Conditions {
    delay: u64,
    jitter: u64,
    loss: f64,
    stall: u64,
}

impl LinkBuilder {
    /// Also relays TCP, on the same port as UDP. Without it, the link relays UDP only.
    pub fn tcp(mut self) -> Self {
        self.tcp = true;
        self
    }

    /// Holds traffic `frames` frames in each direction: what a driver sends during
    /// lockstep frame F reaches the other side's step in frame F + `frames`. It is 0
    /// unless set, which adds no frames.
    pub fn delay(mut self, frames: u32) -> Self {
        self.conditions.delay = frames.into();
        self
    }

    /// Varies each delay by up to `frames` either way, never below zero. UDP datagrams
    /// can overtake each other, while TCP bytes keep their order, so a late chunk holds
    /// back the ones behind it. It is 0 unless set.
    pub fn jitter(mut self, frames: u32) -> Self {
        self.conditions.jitter = frames.into();
        self
    }

    /// Loses `fraction` of the traffic. A UDP datagram is dropped. A TCP chunk cannot be
    /// dropped without corrupting the stream, so it stalls instead, with everything
    /// behind it, for [`LinkBuilder::stall`] frames, as a retransmission would. It is 0
    /// unless set.
    ///
    /// Panics when `fraction` is outside 0 to 1.
    pub fn loss(mut self, fraction: f64) -> Self {
        assert!((0.0..=1.0).contains(&fraction), "a link's loss is a fraction from 0 to 1, not {fraction}");
        self.conditions.loss = fraction;
        self
    }

    /// Sets how many frames a lost TCP chunk stalls. It is 12 unless set, about the
    /// 200 ms minimum retransmission timeout of Linux at 60 frames a second.
    pub fn stall(mut self, frames: u32) -> Self {
        self.conditions.stall = frames.into();
        self
    }

    /// Seeds the choice of which traffic is lost and how much each delay varies. Traffic
    /// that arrives in the same order sees the same choices. It is 0 unless set.
    pub fn seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    /// Binds the link on loopback, on one free port for each protocol it relays, and
    /// returns it. Fails with [`DriveError::Io`] when no free port can be bound.
    pub fn bind(self) -> Result<Link, DriveError> {
        let loopback = match self.server.ip() {
            IpAddr::V4(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
            IpAddr::V6(_) => IpAddr::V6(Ipv6Addr::LOCALHOST),
        };
        // A server bound to every interface is reached on loopback. Windows cannot send
        // to the unspecified address itself.
        let server = if self.server.ip().is_unspecified() { SocketAddr::new(loopback, self.server.port()) } else { self.server };
        let io = |e: std::io::Error| DriveError::Io(format!("cannot bind a link: {e}"));
        // TCP must take the port UDP got, which another socket can hold, so a few ports
        // are tried.
        for _ in 0..16 {
            let front = UdpSocket::bind((loopback, 0)).map_err(io)?;
            let address = front.local_addr().map_err(io)?;
            let tcp = if self.tcp {
                match TcpListener::bind(address) {
                    Ok(listener) => Some(Tcp { listener, pairs: Vec::new() }),
                    Err(_) => continue,
                }
            } else {
                None
            };
            front.set_nonblocking(true).map_err(io)?;
            if let Some(tcp) = &tcp { tcp.listener.set_nonblocking(true).map_err(io)?; }
            let udp = Udp { front, upstream: Vec::new(), queue: Vec::new(), sequence: 0, buf: vec![0; MAX_DATAGRAM] };
            let barrier = Barrier::bind(loopback).map_err(io)?;
            return Ok(Link { server, address, conditions: self.conditions, random: Random(self.seed), frame: 0, udp, tcp, barrier });
        }
        Err(DriveError::Io("cannot bind a link: no port was free for both UDP and TCP".into()))
    }
}

/// A relay in front of a server, which a [`crate::Lockstep`] pumps after every driver's
/// step, so the delay, jitter, and loss it simulates count in lockstep frames. Network
/// libraries simulate conditions on the wall clock, which a driven run does not keep, so
/// their delays last a different number of frames on every machine; a link's do not.
///
/// Clients connect to [`Link::address`] instead of the server. Each client gets a socket
/// of its own toward the server, so the server still tells clients apart, though it sees
/// them at the link's ports. A protocol that checks the address its clients dialled, such
/// as netcode's connect token, needs the client to send to the link while naming the
/// server. Traffic that never passes through a local socket, such as WebRTC's peer paths,
/// Steam's relays, or an in-memory transport, cannot be linked.
#[derive(Debug)]
pub struct Link {
    server: SocketAddr,
    address: SocketAddr,
    conditions: Conditions,
    random: Random,
    /// The lockstep frame running, counted from 1 at the first.
    frame: u64,
    udp: Udp,
    tcp: Option<Tcp>,
    barrier: Barrier,
}

impl Link {
    /// Starts a link to the server at `server`, relaying UDP with no conditions until
    /// they are set.
    pub fn to(server: SocketAddr) -> LinkBuilder {
        LinkBuilder { server, tcp: false, conditions: Conditions { delay: 0, jitter: 0, loss: 0.0, stall: 12 }, seed: 0 }
    }

    /// Where clients connect to reach the server through the link.
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Starts the next lockstep frame and relays what is due in it, before any driver
    /// steps, so traffic due in frame F reaches every driver's step in F.
    pub(crate) fn begin_frame(&mut self) {
        self.frame += 1;
        self.pump();
    }

    /// Reads everything waiting on either side, holds it as the conditions say, and sends
    /// what is due. Traffic due now leaves in the same pump that read it, so a link
    /// without conditions adds no frames.
    pub(crate) fn pump(&mut self) {
        let Link { server, conditions, random, frame, udp, tcp, barrier, .. } = self;
        // Before reading, so what the drivers sent has arrived, and after sending, so
        // what the link sent reaches the next driver before it steps.
        barrier.cross();
        let mut timing = Timing { frame: *frame, conditions: *conditions, random };
        udp.pump(*server, &mut timing);
        if let Some(tcp) = tcp { tcp.pump(*server, &mut timing); }
        barrier.cross();
    }
}

/// When traffic read in the current frame is due.
struct Timing<'a> {
    frame: u64,
    conditions: Conditions,
    random: &'a mut Random,
}

impl Timing<'_> {
    /// Whether the next piece of traffic is lost.
    fn lost(&mut self) -> bool {
        self.random.chance(self.conditions.loss)
    }

    /// The frame traffic read now is due in, jittered.
    fn due(&mut self) -> u64 {
        let Conditions { delay, jitter, .. } = self.conditions;
        let shortest = delay.saturating_sub(jitter);
        self.frame + shortest + self.random.below(delay + jitter - shortest + 1)
    }
}

/// How long a link waits to connect a TCP client's own connection to the server.
const CONNECT_LIMIT: Duration = Duration::from_millis(100);

/// How long a link waits for its own barrier datagram before relaying anyway.
const BARRIER_LIMIT: Duration = Duration::from_secs(1);

/// A socket that sends a datagram to itself, to wait out loopback traffic still in
/// flight. Linux delivers a loopback datagram before `send` returns, but macOS queues it
/// for later, so a link could read a datagram a frame late, which made seeded loss and
/// frame-counted delays differ between runs. Loopback delivers in the order sent, so once
/// the barrier's datagram arrives, everything sent before it has arrived too. A fixed wait
/// instead cost every frame its length and still missed late datagrams.
#[derive(Debug)]
struct Barrier {
    socket: UdpSocket,
    /// The last token sent, so a token left over from a crossing that timed out is
    /// skipped.
    token: u64,
}

impl Barrier {
    fn bind(loopback: IpAddr) -> std::io::Result<Self> {
        let socket = UdpSocket::bind((loopback, 0))?;
        socket.connect(socket.local_addr()?)?;
        socket.set_read_timeout(Some(BARRIER_LIMIT))?;
        Ok(Barrier { socket, token: 0 })
    }

    /// Returns once everything sent on loopback before the call has been delivered, or
    /// after [`BARRIER_LIMIT`].
    fn cross(&mut self) {
        self.token += 1;
        if self.socket.send(&self.token.to_le_bytes()).is_err() { return; }
        let mut buf = [0; 8];
        while let Ok(len) = self.socket.recv(&mut buf) {
            if len == buf.len() && u64::from_le_bytes(buf) == self.token { return; }
        }
    }
}

/// The UDP side of a link.
#[derive(Debug)]
struct Udp {
    /// The socket clients send to.
    front: UdpSocket,
    /// Each client's socket toward the server, in the order the link first heard from
    /// the client. Answers are read in this order and draw their loss and jitter in it,
    /// so it must not depend on the clients' addresses: a hash map's order changes
    /// between runs, and sorting by address follows ephemeral ports, which change too.
    upstream: Vec<Upstream>,
    queue: Vec<Datagram>,
    /// Counts datagrams read, so those due together leave in the order they came.
    sequence: u64,
    /// Room for the largest datagram, kept between pumps, since a lockstep pumps after
    /// every driver's step.
    buf: Vec<u8>,
}

/// A client's socket toward the server.
#[derive(Debug)]
struct Upstream {
    client: SocketAddr,
    socket: UdpSocket,
}

/// A datagram the link holds.
#[derive(Debug)]
struct Datagram {
    due: u64,
    sequence: u64,
    /// The client it came from or goes to.
    client: SocketAddr,
    to_server: bool,
    data: Vec<u8>,
}

impl Upstream {
    /// The socket toward the server of the client at `client`, if the link has heard from
    /// it. A link serves a handful of clients, so a scan is cheap and spares a second
    /// index that would have to stay in step with the list.
    fn of(upstream: &[Upstream], client: SocketAddr) -> Option<&UdpSocket> {
        upstream.iter().find(|upstream| upstream.client == client).map(|upstream| &upstream.socket)
    }
}

impl Udp {
    fn pump(&mut self, server: SocketAddr, timing: &mut Timing) {
        let buf = &mut self.buf;
        let mut read = Vec::new();
        loop {
            match self.front.recv_from(buf) {
                Ok((len, client)) => read.push((client, true, buf[..len].to_vec())),
                // Windows reports a client's closed port as an error on the next read.
                Err(e) if e.kind() == ErrorKind::ConnectionReset => continue,
                Err(_) => break,
            }
        }
        let local = self.front.local_addr().map_or(server.ip(), |address| address.ip());
        for (client, _, _) in &read {
            if Upstream::of(&self.upstream, *client).is_none() && let Some(socket) = upstream_socket(local, server) {
                self.upstream.push(Upstream { client: *client, socket });
            }
        }
        for Upstream { client, socket } in &self.upstream {
            loop {
                match socket.recv(buf) {
                    Ok(len) => read.push((*client, false, buf[..len].to_vec())),
                    // A connected socket reports the server's closed port on its next read.
                    Err(e) if matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::ConnectionReset) => continue,
                    Err(_) => break,
                }
            }
        }
        for (client, to_server, data) in read {
            if timing.lost() { continue; }
            self.sequence += 1;
            self.queue.push(Datagram { due: timing.due(), sequence: self.sequence, client, to_server, data });
        }
        self.queue.sort_by_key(|datagram| (datagram.due, datagram.sequence));
        let ready = self.queue.partition_point(|datagram| datagram.due <= timing.frame);
        for datagram in self.queue.drain(..ready) {
            // UDP promises nothing, so a datagram that cannot be sent is lost like any other.
            if datagram.to_server {
                if let Some(socket) = Upstream::of(&self.upstream, datagram.client) { let _ = socket.send(&datagram.data); }
            } else {
                let _ = self.front.send_to(&datagram.data, datagram.client);
            }
        }
    }
}

/// A socket on `local` that sends to and hears from `server` alone.
fn upstream_socket(local: IpAddr, server: SocketAddr) -> Option<UdpSocket> {
    let socket = UdpSocket::bind((local, 0)).ok()?;
    socket.connect(server).ok()?;
    socket.set_nonblocking(true).ok()?;
    Some(socket)
}

/// The TCP side of a link.
#[derive(Debug)]
struct Tcp {
    listener: TcpListener,
    pairs: Vec<Pair>,
}

/// A client's connection through the link and the link's connection to the server.
#[derive(Debug)]
struct Pair {
    client: TcpStream,
    server: TcpStream,
    to_server: Flow,
    to_client: Flow,
}

/// The bytes one direction of a pair holds, in order.
#[derive(Debug, Default)]
struct Flow {
    chunks: VecDeque<Chunk>,
    /// When the last chunk is due, which no later chunk may precede.
    last_due: u64,
    /// Whether the sending side closed, so nothing more is read.
    read_closed: bool,
    /// Whether the close reached the receiving side.
    write_closed: bool,
    /// Whether either side failed, which tears the pair down at once, as a reset does.
    broken: bool,
}

#[derive(Debug)]
enum Chunk {
    Bytes { due: u64, data: Vec<u8>, written: usize },
    Close { due: u64 },
}

impl Chunk {
    fn due(&self) -> u64 {
        match self {
            Chunk::Bytes { due, .. } | Chunk::Close { due } => *due,
        }
    }
}

impl Tcp {
    fn pump(&mut self, server: SocketAddr, timing: &mut Timing) {
        while let Ok((client, _)) = self.listener.accept() {
            // A loopback connect to a listening server finishes at once. One to a closed
            // port is refused at once on Linux, but Windows retries it for about 2 s, so
            // the short limit keeps a client that came before its server from stalling
            // the step.
            let Ok(upstream) = TcpStream::connect_timeout(&server, CONNECT_LIMIT) else {
                let _ = client.shutdown(Shutdown::Both);
                continue;
            };
            let ready = [&client, &upstream].iter().all(|stream| stream.set_nonblocking(true).is_ok() && stream.set_nodelay(true).is_ok());
            if ready { self.pairs.push(Pair { client, server: upstream, to_server: Flow::default(), to_client: Flow::default() }); }
        }
        for pair in &mut self.pairs {
            pair.to_server.read_from(&mut pair.client, timing);
            pair.to_client.read_from(&mut pair.server, timing);
            pair.to_server.write_to(&mut pair.server, timing.frame);
            pair.to_client.write_to(&mut pair.client, timing.frame);
            if pair.to_server.broken || pair.to_client.broken {
                let _ = pair.client.shutdown(Shutdown::Both);
                let _ = pair.server.shutdown(Shutdown::Both);
            }
        }
        self.pairs.retain(|pair| !(pair.to_server.broken || pair.to_client.broken || pair.to_server.write_closed && pair.to_client.write_closed));
    }
}

impl Flow {
    /// Reads what `stream` has, each chunk due no earlier than the one before it, and a
    /// lost chunk stalled.
    fn read_from(&mut self, stream: &mut TcpStream, timing: &mut Timing) {
        let mut buf = [0; 16 * 1024];
        while !self.read_closed && !self.broken {
            match stream.read(&mut buf) {
                Ok(0) => {
                    self.read_closed = true;
                    let due = timing.due().max(self.last_due);
                    self.last_due = due;
                    self.chunks.push_back(Chunk::Close { due });
                }
                Ok(len) => {
                    let stall = if timing.lost() { timing.conditions.stall } else { 0 };
                    let due = timing.due().max(self.last_due) + stall;
                    self.last_due = due;
                    self.chunks.push_back(Chunk::Bytes { due, data: buf[..len].to_vec(), written: 0 });
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => self.broken = true,
            }
        }
    }

    /// Writes the chunks due by `frame` to `stream`, keeping what it cannot take yet.
    fn write_to(&mut self, stream: &mut TcpStream, frame: u64) {
        while let Some(chunk) = self.chunks.front_mut().filter(|chunk| chunk.due() <= frame) {
            match chunk {
                Chunk::Bytes { data, written, .. } => match stream.write(&data[*written..]) {
                    Ok(len) => {
                        *written += len;
                        if *written == data.len() { self.chunks.pop_front(); }
                    }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                    Err(_) => {
                        self.broken = true;
                        break;
                    }
                },
                Chunk::Close { .. } => {
                    let _ = stream.shutdown(Shutdown::Write);
                    self.write_closed = true;
                    self.chunks.pop_front();
                }
            }
        }
    }
}

/// SplitMix64, a small seeded generator, so a link's choices repeat with its seed
/// without a dependency.
#[derive(Clone, Debug)]
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A number below `bound`, which must not be zero.
    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    /// Whether an event of probability `p` happens. Draws nothing when it cannot, so a
    /// link without loss uses its seed for jitter alone.
    fn chance(&mut self, p: f64) -> bool {
        p > 0.0 && ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
}
