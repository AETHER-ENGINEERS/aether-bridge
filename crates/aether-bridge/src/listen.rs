//! Passive LAN discovery logger: shows what Bedrock clients and hosts on this network broadcast on
//! UDP 7551, decrypted. Useful to check the discovery format against real devices.

use ab_nethernet::discovery::{Body, Packet};
use std::net::UdpSocket;

pub fn run() {
    let sock = UdpSocket::bind(("0.0.0.0", ab_nethernet::LAN_DISCOVERY_PORT)).unwrap_or_else(|e| {
        eprintln!("Can't bind UDP {}: {e}", ab_nethernet::LAN_DISCOVERY_PORT);
        std::process::exit(1)
    });
    eprintln!("Listening for NetherNet discovery on UDP {}.", ab_nethernet::LAN_DISCOVERY_PORT);
    let mut buf = [0u8; 2048];
    loop {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        match Packet::open(&buf[..n]) {
            Ok(p) => {
                let what = match &p.body {
                    Body::Request => "request".to_string(),
                    Body::Response { card_hex } => format!("response, card {} bytes", card_hex.len() / 2),
                    Body::Message { data, .. } => format!("message: {}", data.split(' ').next().unwrap_or("")),
                    Body::Reliable { data, sequence, .. } => {
                        format!("reliable #{sequence}: {}", data.split(' ').next().unwrap_or(""))
                    }
                    Body::Ack { sequence, .. } => format!("ack #{sequence}"),
                    Body::Unknown { kind, .. } => format!("unknown kind {kind}"),
                };
                println!("{from} sender {:016x} v{}: {what}", p.sender, p.version);
            }
            Err(e) => println!("{from}: {n} bytes, not readable ({e:?})"),
        }
    }
}
