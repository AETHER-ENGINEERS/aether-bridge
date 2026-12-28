//! NetherNet LAN discovery on UDP 7551 (docs/RESEARCH.md §2, §11).
//!
//! Every packet is `HMAC-SHA256(payload) || AES-256-ECB(PKCS#7(payload))`, with the key
//! `SHA-256(little-endian u64 0xdeadbeef)`, the application ID vanilla uses. The payload is
//! `u16 length | u16 kind | u64 sender | u64 version | body`, all little endian, where `length`
//! counts the whole payload. The version is 1 from Bedrock 26.70 on, 0 before.
//!
//! Kinds: 0 request (empty), 1 response (hex text of a [`ServerData`] card), 2 message
//! (signalling text for one recipient), 3 reliable (a message that must be acknowledged, 26.70+),
//! 4 acknowledgement. Sources: df-mc/nethernet-spec and FlowLabsWorks/NetherNetProxy's
//! HOW-IT-WORKS (both read for facts; this code is our own).

use aes::Aes256;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit, generic_array::GenericArray};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

const BLOCK: usize = 16;
const MAC_LEN: usize = 32;
const HEADER: usize = 2 + 2 + 8 + 8;

/// Discovery format version: 1 since 26.70.
pub const VERSION_26_70: u64 = 1;

fn key() -> [u8; 32] {
    Sha256::digest(0xdead_beef_u64.to_le_bytes()).into()
}

/// One discovery packet, decrypted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub sender: u64,
    pub version: u64,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    Request,
    /// Hex text of a [`ServerData`] card, as sent on the wire.
    Response { card_hex: String },
    Message { recipient: u64, data: String },
    /// A message that the receiver acknowledges with [`Body::Ack`] (same nonce and sequence).
    Reliable { recipient: u64, nonce: u64, sequence: u64, data: String },
    Ack { recipient: u64, nonce: u64, sequence: u64 },
    Unknown { kind: u16, body: Vec<u8> },
}

impl Body {
    fn kind(&self) -> u16 {
        match self {
            Body::Request => 0,
            Body::Response { .. } => 1,
            Body::Message { .. } => 2,
            Body::Reliable { .. } => 3,
            Body::Ack { .. } => 4,
            Body::Unknown { kind, .. } => *kind,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum DiscoveryError {
    BadLength,
    BadPadding,
    Checksum,
    Truncated,
    BadReliable,
    Utf8,
}

fn payload(kind: u16, sender: u64, version: u64, body: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(HEADER + body.len());
    p.extend_from_slice(&((HEADER + body.len()) as u16).to_le_bytes());
    p.extend_from_slice(&kind.to_le_bytes());
    p.extend_from_slice(&sender.to_le_bytes());
    p.extend_from_slice(&version.to_le_bytes());
    p.extend_from_slice(body);
    p
}

fn message_body(recipient: u64, data: &str) -> Vec<u8> {
    let mut b = Vec::with_capacity(12 + data.len());
    b.extend_from_slice(&recipient.to_le_bytes());
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(data.as_bytes());
    b
}

fn triple(a: u64, b: u64, c: u64) -> Vec<u8> {
    let mut v = Vec::with_capacity(24);
    for x in [a, b, c] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    v
}

impl Packet {
    /// The plaintext payload of this packet.
    pub fn payload(&self) -> Vec<u8> {
        let body = match &self.body {
            Body::Request => Vec::new(),
            Body::Response { card_hex } => {
                let mut b = (card_hex.len() as u32).to_le_bytes().to_vec();
                b.extend_from_slice(card_hex.as_bytes());
                b
            }
            Body::Message { recipient, data } => message_body(*recipient, data),
            Body::Reliable { recipient, nonce, sequence, data } => {
                let mut b = triple(*recipient, *nonce, *sequence);
                b.extend(payload(2, self.sender, self.version, &message_body(*recipient, data)));
                b
            }
            Body::Ack { recipient, nonce, sequence } => triple(*recipient, *nonce, *sequence),
            Body::Unknown { body, .. } => body.clone(),
        };
        payload(self.body.kind(), self.sender, self.version, &body)
    }

    /// Encrypt and sign for the wire.
    pub fn seal(&self) -> Vec<u8> {
        let plain = self.payload();
        let k = key();
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&k).expect("any key length");
        mac.update(&plain);
        let mut out = mac.finalize().into_bytes().to_vec();
        let pad = BLOCK - plain.len() % BLOCK;
        let mut padded = plain;
        padded.resize(padded.len() + pad, pad as u8);
        let cipher = Aes256::new(GenericArray::from_slice(&k));
        for chunk in padded.chunks_mut(BLOCK) {
            cipher.encrypt_block(GenericArray::from_mut_slice(chunk));
        }
        out.extend(padded);
        out
    }

    /// Check, decrypt and parse one datagram.
    pub fn open(datagram: &[u8]) -> Result<Packet, DiscoveryError> {
        if datagram.len() < MAC_LEN + BLOCK || (datagram.len() - MAC_LEN) % BLOCK != 0 {
            return Err(DiscoveryError::BadLength);
        }
        let k = key();
        let cipher = Aes256::new(GenericArray::from_slice(&k));
        let mut plain = datagram[MAC_LEN..].to_vec();
        for chunk in plain.chunks_mut(BLOCK) {
            cipher.decrypt_block(GenericArray::from_mut_slice(chunk));
        }
        let pad = *plain.last().unwrap() as usize;
        if pad == 0 || pad > BLOCK || pad > plain.len() || plain[plain.len() - pad..].iter().any(|&b| b as usize != pad) {
            return Err(DiscoveryError::BadPadding);
        }
        plain.truncate(plain.len() - pad);
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&k).expect("any key length");
        mac.update(&plain);
        mac.verify_slice(&datagram[..MAC_LEN]).map_err(|_| DiscoveryError::Checksum)?;
        Self::parse(&plain)
    }

    fn parse(p: &[u8]) -> Result<Packet, DiscoveryError> {
        let mut r = Cursor(p);
        r.take(2)?; // length
        let kind = r.u16()?;
        let sender = r.u64()?;
        let version = r.u64()?;
        let body = match kind {
            0 => Body::Request,
            1 => {
                let n = r.u32()? as usize;
                Body::Response { card_hex: r.string(n)? }
            }
            2 => {
                let (recipient, data) = r.message()?;
                Body::Message { recipient, data }
            }
            3 => {
                let (recipient, nonce, sequence) = (r.u64()?, r.u64()?, r.u64()?);
                r.take(2)?;
                let inner_kind = r.u16()?;
                let inner_sender = r.u64()?;
                r.u64()?;
                if inner_kind != 2 || inner_sender != sender {
                    return Err(DiscoveryError::BadReliable);
                }
                let (_, data) = r.message()?;
                Body::Reliable { recipient, nonce, sequence, data }
            }
            4 => Body::Ack { recipient: r.u64()?, nonce: r.u64()?, sequence: r.u64()? },
            _ => Body::Unknown { kind, body: r.0.to_vec() },
        };
        Ok(Packet { sender, version, body })
    }
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], DiscoveryError> {
        if self.0.len() < n {
            return Err(DiscoveryError::Truncated);
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u16(&mut self) -> Result<u16, DiscoveryError> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    fn u32(&mut self) -> Result<u32, DiscoveryError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, DiscoveryError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn string(&mut self, n: usize) -> Result<String, DiscoveryError> {
        String::from_utf8(self.take(n)?.to_vec()).map_err(|_| DiscoveryError::Utf8)
    }
    fn message(&mut self) -> Result<(u64, String), DiscoveryError> {
        let recipient = self.u64()?;
        let n = self.u32()? as usize;
        Ok((recipient, self.string(n)?))
    }
}

/// The world card shown in the LAN list ("ServerData", version 7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerData {
    pub server_name: String,
    pub protocol: i32,
    pub version: String,
    pub level_name: String,
    pub players: i32,
    pub max_players: i32,
    pub game_type: i32,
    pub editor_world: bool,
    pub hardcore: bool,
    pub accepts_online_auth: bool,
    pub accepts_self_signed_auth: bool,
    pub nonce: String,
    /// 4 = LAN.
    pub connection_type: i32,
}

impl ServerData {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = ab_wire::Writer::new();
        w.u8(7);
        w.bedrock_string(&self.server_name);
        w.vari32(self.protocol);
        w.bedrock_string(&self.version);
        w.bedrock_string(&self.level_name);
        w.vari32(self.players);
        w.vari32(self.max_players);
        w.vari32(self.game_type);
        for b in [self.editor_world, self.hardcore, self.accepts_online_auth, self.accepts_self_signed_auth] {
            w.u8(b as u8);
        }
        w.bedrock_string(&self.nonce);
        w.vari32(self.connection_type);
        w.into_inner()
    }

    pub fn to_hex(&self) -> String {
        self.encode().iter().map(|b| format!("{b:02x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(p: Packet) {
        let sealed = p.seal();
        assert_eq!(Packet::open(&sealed).unwrap(), p);
    }

    #[test]
    fn every_kind_round_trips() {
        round(Packet { sender: 7, version: 1, body: Body::Request });
        round(Packet { sender: 7, version: 1, body: Body::Response { card_hex: "07aa".into() } });
        round(Packet { sender: 7, version: 0, body: Body::Message { recipient: 9, data: "CONNECTREQUEST 1 v=0".into() } });
        round(Packet { sender: 7, version: 1, body: Body::Reliable { recipient: 9, nonce: 3, sequence: 4, data: "x".into() } });
        round(Packet { sender: 7, version: 1, body: Body::Ack { recipient: 9, nonce: 3, sequence: 4 } });
    }

    #[test]
    fn tampering_is_caught() {
        let mut s = Packet { sender: 1, version: 1, body: Body::Request }.seal();
        s[0] ^= 1;
        assert_eq!(Packet::open(&s), Err(DiscoveryError::Checksum));
    }

    #[test]
    fn length_counts_whole_payload() {
        let p = Packet { sender: 1, version: 1, body: Body::Request }.payload();
        assert_eq!(p.len(), 20);
        assert_eq!(u16::from_le_bytes([p[0], p[1]]), 20);
    }

    #[test]
    fn card_starts_with_version_7() {
        let c = ServerData {
            server_name: "Aether Bridge".into(),
            protocol: 2259,
            version: "1.26.71".into(),
            level_name: "Bridge".into(),
            players: 0,
            max_players: 10,
            game_type: 1,
            editor_world: false,
            hardcore: false,
            accepts_online_auth: true,
            accepts_self_signed_auth: true,
            nonce: String::new(),
            connection_type: 4,
        };
        assert!(c.to_hex().starts_with("070d"));
    }
}
