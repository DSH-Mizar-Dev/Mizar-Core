//! Loopback checks for the real IPv4 sockets.

use std::thread;
use std::time::Duration;

use mizar_runtime::{BoundTcp, BoundUdp, TcpPipe};

#[test]
fn udp_carries_a_datagram_between_two_bound_ports() {
    let left = BoundUdp::bind(0).unwrap();
    let right = BoundUdp::bind(0).unwrap();
    let right_port = right.local_port().unwrap();
    left.send_to(b"mizar-udp", "127.0.0.1", right_port).unwrap();
    let datagram = right.recv(Duration::from_secs(2)).unwrap().unwrap();
    assert_eq!(datagram.bytes, b"mizar-udp");
    assert_eq!(datagram.ip, "127.0.0.1");
    assert_eq!(datagram.port, left.local_port().unwrap());
    assert!(left.recv(Duration::from_millis(50)).unwrap().is_none());
    assert!(left.send_to(b"nope", "not-an-ip", 9).is_err());
}

#[test]
fn tcp_carries_bytes_across_loopback() {
    let listener = BoundTcp::bind(0).unwrap();
    let port = listener.local_port().unwrap();
    let join = thread::spawn(move || {
        let mut client = TcpPipe::connect("127.0.0.1", port, Duration::from_secs(2)).unwrap();
        client.write_all(b"mizar-tcp").unwrap();
    });
    let mut accepted = listener
        .accept(Duration::from_secs(2))
        .unwrap()
        .expect("a client");
    let mut buffer = [0u8; 9];
    accepted.read_exact(&mut buffer).unwrap();
    assert_eq!(&buffer, b"mizar-tcp");
    join.join().unwrap();
    assert!(listener
        .accept(Duration::from_millis(30))
        .unwrap()
        .is_none());
}
