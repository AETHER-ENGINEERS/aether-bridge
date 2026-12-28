//! NetherNet transport (docs/RESEARCH.md §2, docs/DESIGN.md §3.3), written by us on top of a sans-IO
//! WebRTC library for ICE/DTLS/SCTP (planned: str0m, MIT OR Apache-2.0; see THIRD-PARTY.md once added).
//!
//! Ours: LAN discovery on UDP 7551 ([`discovery`]), signalling text ([`signal`]), the 1-byte
//! fragment header, and (later) HTTP signalling (`GET /v1/join`, `POST /v1/join/{networkId}`).

pub mod discovery;
pub mod http;
pub mod identity;
pub mod rtc;
pub mod signal;

/// Names of the two data channels the client opens (Mojang NetherNet onboarding guide).
pub const RELIABLE_CHANNEL: &str = "ReliableDataChannel";
pub const UNRELIABLE_CHANNEL: &str = "UnreliableDataChannel";

/// LAN discovery port used since Bedrock 26.60 (community sources; to verify by capture).
pub const LAN_DISCOVERY_PORT: u16 = 7551;

/// Split one message into reliable-channel fragments. Each fragment starts with a byte saying how many
/// fragments still follow (0 = last or only). `max_payload` is the room left after that byte.
pub fn fragment(message: &[u8], max_payload: usize) -> Vec<Vec<u8>> {
    assert!(max_payload > 0);
    let parts: Vec<&[u8]> = if message.is_empty() { vec![&[][..]] } else { message.chunks(max_payload).collect() };
    let n = parts.len();
    assert!(n <= 256, "message needs more than 256 fragments");
    parts
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            let mut f = Vec::with_capacity(p.len() + 1);
            f.push((n - 1 - i) as u8);
            f.extend_from_slice(p);
            f
        })
        .collect()
}

/// Reassembles reliable-channel fragments into whole messages.
#[derive(Default)]
pub struct Reassembler {
    buf: Vec<u8>,
    expect: Option<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum FragmentError {
    Empty,
    OutOfOrder { expected: u8, got: u8 },
}

impl Reassembler {
    /// Feed one fragment; returns a whole message when the last fragment arrives.
    pub fn push(&mut self, fragment: &[u8]) -> Result<Option<Vec<u8>>, FragmentError> {
        let (&remaining, body) = fragment.split_first().ok_or(FragmentError::Empty)?;
        if let Some(expected) = self.expect {
            if remaining != expected {
                self.buf.clear();
                self.expect = None;
                return Err(FragmentError::OutOfOrder { expected, got: remaining });
            }
        }
        self.buf.extend_from_slice(body);
        if remaining == 0 {
            self.expect = None;
            Ok(Some(std::mem::take(&mut self.buf)))
        } else {
            self.expect = Some(remaining - 1);
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fragments_round_trip() {
        let msg: Vec<u8> = (0..1000u32).map(|i| i as u8).collect();
        let frags = fragment(&msg, 300);
        assert_eq!(frags.len(), 4);
        assert_eq!(frags[0][0], 3);
        assert_eq!(frags[3][0], 0);
        let mut r = Reassembler::default();
        let mut out = None;
        for f in &frags {
            out = r.push(f).unwrap();
        }
        assert_eq!(out.unwrap(), msg);
    }

    #[test]
    fn single_message_is_one_fragment() {
        let frags = fragment(b"hi", 1200);
        assert_eq!(frags, vec![vec![0, b'h', b'i']]);
    }

    #[test]
    fn out_of_order_is_an_error() {
        let mut r = Reassembler::default();
        assert_eq!(r.push(&[2, 1]).unwrap(), None);
        assert!(matches!(r.push(&[0, 2]), Err(FragmentError::OutOfOrder { expected: 1, got: 0 })));
    }
}
