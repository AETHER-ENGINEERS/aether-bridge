//! One NetherNet connection: ICE-lite, DTLS and SCTP from str0m (MIT OR Apache-2.0), driven by
//! us on a UDP socket of its own.
//!
//! The client is the controlling ICE agent and sends the connectivity checks. It opens
//! `ReliableDataChannel` and `UnreliableDataChannel`. Only the reliable one carries the game:
//! each SCTP message is one byte counting the fragments still to come, then a slice of one
//! Bedrock batch.

use crate::{RELIABLE_CHANNEL, Reassembler, fragment};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};
use str0m::change::SdpOffer;
use str0m::channel::ChannelId;
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};

/// Batches larger than this are split into fragments (df-mc/nethernet-spec: 10,000 bytes).
pub const FRAGMENT_SIZE: usize = 10_000;

/// The application side of a connection: whole batches in and out.
pub struct Peer {
    pub incoming: Receiver<Vec<u8>>,
    pub outgoing: Sender<Vec<u8>>,
    pub remote: Option<SocketAddr>,
}

#[derive(Debug)]
pub enum RtcSetupError {
    Io(std::io::Error),
    Offer(String),
}

/// Accept a client's SDP offer: bind a UDP socket on `local_ip`, answer, and run the connection
/// on its own thread. Returns the SDP answer to send back and the application side.
pub fn accept(offer: &str, local_ip: IpAddr) -> Result<(String, Peer), RtcSetupError> {
    accept_with(offer, local_ip, None, None)
}

/// Like [`accept`], with a UDP port from `ports` (so a host can forward a fixed range) and, for
/// players outside the network, the host's public address as a server-reflexive candidate.
pub fn accept_with(
    offer: &str,
    local_ip: IpAddr,
    ports: Option<std::ops::RangeInclusive<u16>>,
    public: Option<SocketAddr>,
) -> Result<(String, Peer), RtcSetupError> {
    let socket = match ports {
        Some(range) => range
            .clone()
            .find_map(|p| UdpSocket::bind(SocketAddr::new(local_ip, p)).ok())
            .ok_or_else(|| RtcSetupError::Io(std::io::Error::other(format!("no free UDP port in {range:?}"))))?,
        None => UdpSocket::bind(SocketAddr::new(local_ip, 0)).map_err(RtcSetupError::Io)?,
    };
    let local = socket.local_addr().map_err(RtcSetupError::Io)?;
    let mut rtc = RtcConfig::new()
        .set_crypto_provider(Arc::new(str0m_rust_crypto::default_provider()))
        .set_ice_lite(true)
        .build(Instant::now());
    let candidate = Candidate::host(local, "udp").map_err(|e| RtcSetupError::Offer(e.to_string()))?;
    rtc.add_local_candidate(candidate);
    if let Some(p) = public {
        // The public side of the host's forwarded port.
        let public = SocketAddr::new(p.ip(), if p.port() == 0 { local.port() } else { p.port() });
        if let Ok(c) = Candidate::server_reflexive(public, local, "udp") {
            rtc.add_local_candidate(c);
        }
    }
    let offer = SdpOffer::from_sdp_string(offer).map_err(|e| RtcSetupError::Offer(e.to_string()))?;
    let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| RtcSetupError::Offer(e.to_string()))?;
    let (in_tx, in_rx) = mpsc::channel();
    let (out_tx, out_rx) = mpsc::channel();
    std::thread::Builder::new()
        .name(format!("nethernet {local}"))
        .spawn(move || run(rtc, socket, local, in_tx, out_rx))
        .map_err(RtcSetupError::Io)?;
    Ok((answer.to_sdp_string(), Peer { incoming: in_rx, outgoing: out_tx, remote: None }))
}

fn run(mut rtc: Rtc, socket: UdpSocket, local: SocketAddr, to_app: Sender<Vec<u8>>, from_app: Receiver<Vec<u8>>) {
    let mut buf = vec![0u8; 2048];
    let mut reliable: Option<ChannelId> = None;
    let mut reassembler = Reassembler::default();
    let mut queued: Vec<Vec<u8>> = Vec::new();
    let started = Instant::now();
    loop {
        // Drain the engine until it names its next deadline.
        let deadline = loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => break t,
                Ok(Output::Transmit(t)) => {
                    let _ = socket.send_to(&t.contents, t.destination);
                }
                Ok(Output::Event(e)) => match e {
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => return,
                    Event::ChannelOpen(id, label) if label == RELIABLE_CHANNEL => reliable = Some(id),
                    Event::ChannelData(d) if Some(d.id) == reliable => match reassembler.push(&d.data) {
                        Ok(Some(batch)) => {
                            if to_app.send(batch).is_err() {
                                return;
                            }
                        }
                        Ok(None) => {}
                        Err(_) => {}
                    },
                    Event::ChannelClose(id) if Some(id) == reliable => return,
                    _ => {}
                },
                Err(_) => return,
            }
        };
        if !rtc.is_alive() {
            return;
        }
        if reliable.is_none() && started.elapsed() > Duration::from_secs(30) {
            return; // never connected
        }

        // One mutation per drain: an outgoing batch, an incoming datagram, or the timeout.
        if let Some(id) = reliable {
            if queued.is_empty() {
                match from_app.try_recv() {
                    Ok(batch) => queued = fragment(&batch, FRAGMENT_SIZE),
                    Err(TryRecvError::Disconnected) => return,
                    Err(TryRecvError::Empty) => {}
                }
            }
            if !queued.is_empty() {
                // write() returns false when the send buffer is full: keep the fragment and let the
                // network drain it (reading input below) before trying again.
                let sent = rtc.channel(id).map(|mut ch| ch.write(true, &queued[0]).unwrap_or(false)).unwrap_or(false);
                if sent {
                    queued.remove(0);
                    continue;
                }
            }
        }
        let wait = deadline.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), Duration::from_millis(5));
        let _ = socket.set_read_timeout(Some(wait));
        let input = match socket.recv_from(&mut buf) {
            Ok((n, source)) => match Receive::new(Protocol::Udp, source, local, &buf[..n]) {
                Ok(r) => Input::Receive(Instant::now(), r),
                Err(_) => continue,
            },
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                Input::Timeout(Instant::now())
            }
            Err(_) => Input::Timeout(Instant::now()),
        };
        if rtc.handle_input(input).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use str0m::change::SdpAnswer;

    /// A stand-in console: offers like a Bedrock client, opens the reliable channel, sends one
    /// batch and expects one back.
    #[test]
    fn loopback_join_carries_batches() {
        let ip: IpAddr = "127.0.0.1".parse().unwrap();
        let sock = UdpSocket::bind((ip, 0)).unwrap();
        let local = sock.local_addr().unwrap();
        let mut client = RtcConfig::new()
            .set_crypto_provider(Arc::new(str0m_rust_crypto::default_provider()))
            .build(Instant::now());
        client.add_local_candidate(Candidate::host(local, "udp").unwrap());
        let mut api = client.sdp_api();
        let ch = api.add_channel(RELIABLE_CHANNEL.to_string());
        let (offer, pending) = api.apply().unwrap();
        let (answer, peer) = accept(&offer.to_sdp_string(), ip).unwrap();
        assert!(answer.len() < 1140, "LAN answers over ~1140 bytes are dropped: {}", answer.len());
        assert!(!answer.contains("a=identity"));
        client.sdp_api().accept_answer(pending, SdpAnswer::from_sdp_string(&answer).unwrap()).unwrap();

        let big: Vec<u8> = (0..25_000u32).map(|i| i as u8).collect();
        let mut sent = false;
        let mut got_back = false;
        let mut buf = vec![0u8; 2048];
        let mut reasm = Reassembler::default();
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end && !got_back {
            let deadline = loop {
                match client.poll_output().unwrap() {
                    Output::Timeout(t) => break t,
                    Output::Transmit(t) => {
                        sock.send_to(&t.contents, t.destination).unwrap();
                    }
                    Output::Event(Event::ChannelOpen(id, _)) if id == ch && !sent => {
                        for f in fragment(&big, FRAGMENT_SIZE) {
                            client.channel(id).unwrap().write(true, &f).unwrap();
                        }
                        sent = true;
                    }
                    Output::Event(Event::ChannelData(d)) => {
                        if let Ok(Some(m)) = reasm.push(&d.data) {
                            assert_eq!(m, b"hello back");
                            got_back = true;
                        }
                    }
                    _ => {}
                }
            };
            if let Ok(batch) = peer.incoming.try_recv() {
                assert_eq!(batch, big);
                peer.outgoing.send(b"hello back".to_vec()).unwrap();
            }
            let wait = deadline.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), Duration::from_millis(5));
            sock.set_read_timeout(Some(wait)).unwrap();
            let input = match sock.recv_from(&mut buf) {
                Ok((n, from)) => Input::Receive(Instant::now(), Receive::new(Protocol::Udp, from, local, &buf[..n]).unwrap()),
                Err(_) => Input::Timeout(Instant::now()),
            };
            client.handle_input(input).unwrap();
        }
        assert!(got_back, "no round trip within 10 s");
    }
}
