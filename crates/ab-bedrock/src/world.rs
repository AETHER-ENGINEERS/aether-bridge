//! The bridge's own world: flat Overworld chunks built directly (docs/ROADMAP.md Phase 1).
//!
//! Block IDs are hashes (StartGame `BlockNetworkIds Are Hashes`): FNV-1a 32 over the little-endian
//! NBT compound `{name, states}` of the block state, states in name order. That gives
//! `minecraft:air` = −604749536, the value other implementations use, so the scheme holds for
//! blocks without states. Blocks with states are to be checked by capture (open question 3).
//!
//! Chunk payload (no sub-chunk requests, no cache): `count` sub-chunks from the bottom, each
//! version 9 (`9 | storages | y index | storages…`), then one biome storage per section of the
//! dimension, then a border-block count of 0.

use ab_wire::Writer;

/// Overworld height: −64..320, 24 sections of 16.
pub const OVERWORLD_MIN_Y: i32 = -64;
pub const OVERWORLD_SECTIONS: usize = 24;

/// Plains (the vanilla biome ID).
pub const BIOME_PLAINS: i32 = 1;

fn le_nbt_string(out: &mut Vec<u8>, s: &str) {
    out.extend((s.len() as u16).to_le_bytes());
    out.extend(s.as_bytes());
}

/// A block state's value, for hashing.
pub enum StateValue<'a> {
    Bool(bool),
    Int(i32),
    Str(&'a str),
}

/// The network ID of a block state when IDs are hashes.
pub fn block_hash(name: &str, states: &[(&str, StateValue)]) -> i32 {
    let mut sorted: Vec<&(&str, StateValue)> = states.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut b = vec![0x0a];
    le_nbt_string(&mut b, "");
    b.push(0x08);
    le_nbt_string(&mut b, "name");
    le_nbt_string(&mut b, name);
    b.push(0x0a);
    le_nbt_string(&mut b, "states");
    for (k, v) in sorted {
        match v {
            StateValue::Bool(x) => {
                b.push(0x01);
                le_nbt_string(&mut b, k);
                b.push(*x as u8);
            }
            StateValue::Int(x) => {
                b.push(0x03);
                le_nbt_string(&mut b, k);
                b.extend(x.to_le_bytes());
            }
            StateValue::Str(x) => {
                b.push(0x08);
                le_nbt_string(&mut b, k);
                le_nbt_string(&mut b, x);
            }
        }
    }
    b.push(0x00);
    b.push(0x00);
    let mut h: u32 = 0x811c_9dc5;
    for x in b {
        h ^= x as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h as i32
}

/// One 16×16×16 section with a palette of network IDs and an index per block (x, z, y order:
/// index = (x << 8) | (z << 4) | y).
pub struct Section {
    pub palette: Vec<i32>,
    pub indices: Vec<u16>,
}

impl Section {
    pub fn filled(id: i32) -> Section {
        Section { palette: vec![id], indices: vec![0; 4096] }
    }

    pub fn set(&mut self, x: usize, y: usize, z: usize, id: i32) {
        let p = match self.palette.iter().position(|&q| q == id) {
            Some(p) => p,
            None => {
                self.palette.push(id);
                self.palette.len() - 1
            }
        };
        self.indices[(x << 8) | (z << 4) | y] = p as u16;
    }

    fn write_storage(&self, w: &mut Writer) {
        let needed = usize::BITS - (self.palette.len().max(1) - 1).leading_zeros();
        let bits = [0u32, 1, 2, 3, 4, 5, 6, 8, 16].into_iter().find(|&b| b >= needed).unwrap_or(16);
        w.u8(((bits as u8) << 1) | 1); // runtime (network) IDs
        if bits > 0 {
            let per_word = 32 / bits as usize;
            for word in self.indices.chunks(per_word) {
                let mut v: u32 = 0;
                for (i, &ix) in word.iter().enumerate() {
                    v |= (ix as u32) << (i * bits as usize);
                }
                w.bytes(&v.to_le_bytes());
            }
            w.vari32(self.palette.len() as i32);
        }
        for &id in &self.palette {
            w.vari32(id);
        }
    }
}

/// Serialize an Overworld chunk column: `sections` from the bottom (index 0 = y −64).
pub fn chunk_payload(sections: &[Section], biome: i32) -> Vec<u8> {
    chunk_payload_from(sections, OVERWORLD_MIN_Y >> 4, biome, OVERWORLD_SECTIONS)
}

/// Serialize a chunk column whose lowest section has index `first` (y / 16), with biomes for all
/// `total` sections of the dimension.
pub fn chunk_payload_from(sections: &[Section], first: i32, biome: i32, total: usize) -> Vec<u8> {
    let mut w = Writer::new();
    for (i, s) in sections.iter().enumerate() {
        w.u8(9);
        w.u8(1);
        w.u8((first + i as i32) as i8 as u8);
        s.write_storage(&mut w);
    }
    for _ in 0..total {
        w.u8(1); // 0 bits per entry, runtime flag: one palette value
        w.vari32(biome);
    }
    w.u8(0); // border blocks
    w.into_inner()
}

/// Like [`chunk_payload_from`], with biomes per section: each entry is 64 biome IDs for the
/// section's 4×4×4 cells, index `(y << 4) | (z << 2) | x` (Java's order). Sections past the list
/// get `fill`.
pub fn chunk_payload_biomes(sections: &[Section], first: i32, biomes: &[Vec<i32>], fill: i32, total: usize) -> Vec<u8> {
    let mut w = Writer::new();
    for (i, s) in sections.iter().enumerate() {
        w.u8(9);
        w.u8(1);
        w.u8((first + i as i32) as i8 as u8);
        s.write_storage(&mut w);
    }
    for i in 0..total {
        match biomes.get(i) {
            Some(cells) if cells.iter().any(|&b| b != cells[0]) => {
                // Bedrock stores a biome per block: spread each 4×4×4 cell over its 64 blocks.
                let mut sec = Section::filled(cells[0]);
                for x in 0..16 {
                    for z in 0..16 {
                        for y in 0..16 {
                            sec.set(x, y, z, cells[((y >> 2) << 4) | ((z >> 2) << 2) | (x >> 2)]);
                        }
                    }
                }
                sec.write_storage(&mut w);
            }
            Some(cells) => {
                w.u8(1);
                w.vari32(cells[0]);
            }
            None => {
                w.u8(1);
                w.vari32(fill);
            }
        }
    }
    w.u8(0);
    w.into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn air_hash_matches_known_value() {
        assert_eq!(block_hash("minecraft:air", &[]), -604_749_536);
    }

    #[test]
    fn single_block_section_has_no_index_words() {
        let p = chunk_payload(&[Section::filled(7)], BIOME_PLAINS);
        // 9, 1 storage, y index -4, header 0b1, palette entry 7 (zigzag 14)
        assert_eq!(&p[..5], &[9, 1, 0xFC, 0x01, 14]);
    }
}
