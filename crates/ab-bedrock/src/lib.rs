//! Bedrock Edition protocol, table-driven by protocol version (docs/DESIGN.md §3.3), written by us.
//!
//! The Xbox auto-updates every few weeks, so each release gets its own table of packet ids and layouts;
//! unchanged packets share code between versions.

/// Bedrock protocol versions this bridge knows. 2259 = 1.26.70 / 1.26.71 (Mojang changelog, Dec 2026).
pub mod batch;
pub mod login;
pub mod nbt;
pub mod schema;
pub mod world;

pub const KNOWN_PROTOCOLS: &[u32] = &[2259];

/// Compression algorithm chosen in NetworkSettings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    /// id 0x00
    Deflate,
    /// id 0x01
    Snappy,
    /// id 0xFF
    None,
}

impl Compression {
    pub fn from_id(id: u8) -> Option<Self> {
        match id {
            0x00 => Some(Self::Deflate),
            0x01 => Some(Self::Snappy),
            0xFF => Some(Self::None),
            _ => None,
        }
    }
}

/// Bedrock game-packet header: a VarInt with a 10-bit packet id and two 2-bit sub-client ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub packet_id: u16,
    pub sender_sub_client: u8,
    pub target_sub_client: u8,
}

impl Header {
    pub fn to_u32(self) -> u32 {
        (self.packet_id as u32 & 0x3FF)
            | ((self.sender_sub_client as u32 & 0x3) << 10)
            | ((self.target_sub_client as u32 & 0x3) << 12)
    }

    pub fn from_u32(v: u32) -> Self {
        Self {
            packet_id: (v & 0x3FF) as u16,
            sender_sub_client: ((v >> 10) & 0x3) as u8,
            target_sub_client: ((v >> 12) & 0x3) as u8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_round_trips() {
        let h = Header { packet_id: 0x0B, sender_sub_client: 1, target_sub_client: 2 };
        assert_eq!(Header::from_u32(h.to_u32()), h);
    }
}
