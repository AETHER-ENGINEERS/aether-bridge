//! Bedrock batches as NetherNet carries them: one batch per reliable-channel message, no `0xFE`
//! prefix and no encryption. Inside, each packet is `varuint length | varuint header | payload`.
//!
//! Before NetworkSettings the batch is the packets as they are. After it, the batch starts with
//! the compression byte: `0x00` raw deflate, `0x01` snappy, `0xFF` none.

use crate::{Compression, Header};
use ab_wire::{Reader, Writer};
use flate2::Compression as Level;
use flate2::read::{DeflateDecoder, DeflateEncoder};
use std::io::Read;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub id: u32,
    pub payload: Vec<u8>,
}

#[derive(Debug)]
pub enum BatchError {
    Wire(ab_wire::WireError),
    Inflate(std::io::Error),
    UnsupportedCompression(u8),
    Empty,
}

impl From<ab_wire::WireError> for BatchError {
    fn from(e: ab_wire::WireError) -> Self {
        BatchError::Wire(e)
    }
}

/// How one side of a connection frames its batches.
#[derive(Debug, Clone, Copy)]
pub struct Framing {
    /// `None` until NetworkSettings has been exchanged.
    pub compression: Option<Compression>,
    /// Batches smaller than this go uncompressed (`0xFF`).
    pub threshold: usize,
}

impl Framing {
    pub const INITIAL: Framing = Framing { compression: None, threshold: 0 };

    pub fn decode(&self, batch: &[u8]) -> Result<Vec<Packet>, BatchError> {
        let body: Vec<u8> = match self.compression {
            None => batch.to_vec(),
            Some(_) => {
                let (&algo, rest) = batch.split_first().ok_or(BatchError::Empty)?;
                match algo {
                    0xFF => rest.to_vec(),
                    0x00 => {
                        let mut out = Vec::new();
                        DeflateDecoder::new(rest).read_to_end(&mut out).map_err(BatchError::Inflate)?;
                        out
                    }
                    other => return Err(BatchError::UnsupportedCompression(other)),
                }
            }
        };
        let mut r = Reader::new(&body);
        let mut out = Vec::new();
        while r.remaining() > 0 {
            let len = r.varu32()? as usize;
            let packet = r.bytes(len)?;
            let mut pr = Reader::new(packet);
            let header = Header::from_u32(pr.varu32()?);
            let at = pr.position();
            out.push(Packet { id: header.packet_id as u32, payload: packet[at..].to_vec() });
        }
        Ok(out)
    }

    pub fn encode(&self, packets: &[Packet]) -> Vec<u8> {
        let mut w = Writer::new();
        for p in packets {
            let mut hw = Writer::new();
            hw.varu32(Header { packet_id: p.id as u16, sender_sub_client: 0, target_sub_client: 0 }.to_u32());
            let header = hw.into_inner();
            w.varu32((header.len() + p.payload.len()) as u32);
            w.bytes(&header);
            w.bytes(&p.payload);
        }
        let body = w.into_inner();
        match self.compression {
            None => body,
            Some(_) if body.len() < self.threshold => {
                let mut out = Vec::with_capacity(body.len() + 1);
                out.push(0xFF);
                out.extend(body);
                out
            }
            Some(_) => {
                let mut out = vec![0x00];
                DeflateEncoder::new(&body[..], Level::fast()).read_to_end(&mut out).expect("in-memory deflate");
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batches_round_trip_both_ways() {
        let packets = vec![
            Packet { id: 2, payload: vec![0, 0, 0, 0] },
            Packet { id: 313, payload: vec![9; 900] },
        ];
        for f in [
            Framing::INITIAL,
            Framing { compression: Some(Compression::Deflate), threshold: 256 },
            Framing { compression: Some(Compression::Deflate), threshold: 100_000 },
        ] {
            assert_eq!(f.decode(&f.encode(&packets)).unwrap(), packets);
        }
    }
}
