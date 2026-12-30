//! IPv4 UDP and TCP on the real stack.
//!
//! Punch datagrams and the byte pipe use these sockets. The Mizar WebSocket
//! pump still drives `ScriptedSocket` and does not dial a p2p route from here.
//! IPv4 only, matching the phone socket.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

/// One UDP datagram and the IPv4 peer it came from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UdpDatagram {
    /// Payload.
    pub bytes: Vec<u8>,
    /// Dotted quad.
    pub ip: String,
    /// Host byte order.
    pub port: u16,
}

/// A bound IPv4 UDP socket.
pub struct BoundUdp {
    socket: UdpSocket,
}

impl BoundUdp {
    /// Bind `0.0.0.0:port`. Port 0 asks the OS for a free port.
    pub fn bind(port: u16) -> io::Result<Self> {
        let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))?;
        Ok(Self { socket })
    }

    /// The port the OS actually bound.
    pub fn local_port(&self) -> io::Result<u16> {
        Ok(self.socket.local_addr()?.port())
    }

    /// Send one datagram to an IPv4 address.
    pub fn send_to(&self, bytes: &[u8], ip: &str, port: u16) -> io::Result<usize> {
        let address = parse_v4(ip, port)?;
        self.socket.send_to(bytes, address)
    }

    /// Wait up to `timeout` for one datagram. `Ok(None)` is a timeout.
    pub fn recv(&self, timeout: Duration) -> io::Result<Option<UdpDatagram>> {
        self.socket.set_read_timeout(Some(timeout))?;
        let mut buffer = [0u8; 2048];
        match self.socket.recv_from(&mut buffer) {
            Ok((count, SocketAddr::V4(peer))) => Ok(Some(UdpDatagram {
                bytes: buffer[..count].to_vec(),
                ip: peer.ip().to_string(),
                port: peer.port(),
            })),
            Ok(_) => Err(io::Error::new(
                ErrorKind::InvalidData,
                "only ipv4 datagrams are accepted",
            )),
            Err(error) if is_timeout(error.kind()) => Ok(None),
            Err(error) => Err(error),
        }
    }
}

/// A listening IPv4 TCP socket on loopback.
pub struct BoundTcp {
    listener: TcpListener,
}

/// One accepted TCP stream.
pub struct TcpPipe {
    stream: TcpStream,
}

impl BoundTcp {
    /// Bind `127.0.0.1:port`. Port 0 asks the OS for a free port.
    pub fn bind(port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        Ok(Self { listener })
    }

    /// The port the OS actually bound.
    pub fn local_port(&self) -> io::Result<u16> {
        Ok(self.listener.local_addr()?.port())
    }

    /// Accept one connection. `Ok(None)` means the wait elapsed.
    pub fn accept(&self, timeout: Duration) -> io::Result<Option<TcpPipe>> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    stream.set_read_timeout(Some(timeout))?;
                    stream.set_write_timeout(Some(timeout))?;
                    return Ok(Some(TcpPipe { stream }));
                }
                Err(error) if is_timeout(error.kind()) => {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => return Err(error),
            }
        }
    }
}

impl TcpPipe {
    /// Connect to an IPv4 host.
    pub fn connect(ip: &str, port: u16, timeout: Duration) -> io::Result<Self> {
        let address = parse_v4(ip, port)?;
        let stream = TcpStream::connect_timeout(&SocketAddr::V4(address), timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        stream.set_write_timeout(Some(timeout))?;
        Ok(Self { stream })
    }

    /// Write the whole buffer.
    pub fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)
    }

    /// Read until `bytes.len()` arrives or the peer closes.
    pub fn read_exact(&mut self, bytes: &mut [u8]) -> io::Result<()> {
        self.stream.read_exact(bytes)
    }
}

fn parse_v4(ip: &str, port: u16) -> io::Result<SocketAddrV4> {
    let address: Ipv4Addr = ip.parse().map_err(|_| {
        io::Error::new(
            ErrorKind::InvalidInput,
            "only dotted ipv4 addresses are accepted",
        )
    })?;
    Ok(SocketAddrV4::new(address, port))
}

fn is_timeout(kind: ErrorKind) -> bool {
    kind == ErrorKind::WouldBlock || kind == ErrorKind::TimedOut
}
