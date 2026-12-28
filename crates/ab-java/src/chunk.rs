//! Reading `level_chunk_with_light` (1.21.1): column position, heightmaps, sections, block entities.
//!
//! Each section is `i16 block count | block states | biomes`, both paletted containers:
//! `u8 bits | palette | varint long count | longs`. Blocks use 4–8 bits with a palette and, above 8,
//! the global ID space directly; biomes 1–3 with a palette, above that directly. A long holds
//! `64 / bits` entries and none spans two longs. Block index order is `(y << 8) | (z << 4) | x`.

use ab_wire::{Reader, WireError};

pub struct Column {
    pub x: i32,
    pub z: i32,
    /// One entry per section from the bottom of the dimension.
    pub sections: Vec<Section>,
    pub block_entities: Vec<BlockEntity>,
}

pub struct Section {
    pub block_count: i16,
    /// Global block-state IDs, index `(y << 8) | (z << 4) | x`.
    pub states: Vec<u32>,
    /// Global biome IDs, 4×4×4, index `(y << 4) | (z << 2) | x`.
    pub biomes: Vec<u32>,
}

pub struct BlockEntity {
    pub x: u8,
    pub y: i16,
    pub z: u8,
    pub kind: i32,
    /// Java network NBT, as sent.
    pub nbt: Vec<u8>,
}

fn be_i32(r: &mut Reader) -> Result<i32, WireError> {
    Ok(i32::from_be_bytes(r.bytes(4)?.try_into().unwrap()))
}

fn be_u16(r: &mut Reader) -> Result<u16, WireError> {
    Ok(u16::from_be_bytes(r.bytes(2)?.try_into().unwrap()))
}

/// Skip one Java network NBT value: a type byte, then (since 1.20.2) a nameless root.
pub fn skip_network_nbt(r: &mut Reader) -> Result<(), WireError> {
    let t = r.u8()?;
    if t == 0 {
        return Ok(());
    }
    skip_payload(r, t)
}

fn skip_payload(r: &mut Reader, t: u8) -> Result<(), WireError> {
    match t {
        1 => drop(r.bytes(1)?),
        2 => drop(r.bytes(2)?),
        3 | 5 => drop(r.bytes(4)?),
        4 | 6 => drop(r.bytes(8)?),
        7 => {
            let n = be_i32(r)?.max(0) as usize;
            r.bytes(n)?;
        }
        8 => {
            let n = be_u16(r)? as usize;
            r.bytes(n)?;
        }
        9 => {
            let et = r.u8()?;
            let n = be_i32(r)?.max(0);
            for _ in 0..n {
                skip_payload(r, et)?;
            }
        }
        10 => loop {
            let ct = r.u8()?;
            if ct == 0 {
                break;
            }
            let n = be_u16(r)? as usize;
            r.bytes(n)?;
            skip_payload(r, ct)?;
        },
        11 => {
            let n = be_i32(r)?.max(0) as usize;
            r.bytes(n * 4)?;
        }
        12 => {
            let n = be_i32(r)?.max(0) as usize;
            r.bytes(n * 8)?;
        }
        _ => return Err(WireError::BadLength(t as i64)),
    }
    Ok(())
}

fn paletted(r: &mut Reader, entries: usize, max_indirect: u8, min_bits: u8, global_bits: u8) -> Result<Vec<u32>, WireError> {
    let bits = r.u8()?;
    let palette: Option<Vec<u32>> = if bits == 0 {
        let v = r.java_varint()? as u32;
        let longs = r.java_varint()?;
        r.bytes(longs.max(0) as usize * 8)?;
        return Ok(vec![v; entries]);
    } else if bits <= max_indirect {
        let n = r.java_varint()?.max(0) as usize;
        Some((0..n).map(|_| r.java_varint().map(|v| v as u32)).collect::<Result<_, _>>()?)
    } else {
        None
    };
    let bits = match palette {
        Some(_) => bits.max(min_bits),
        None => global_bits.max(bits),
    } as usize;
    let longs = r.java_varint()?.max(0) as usize;
    let data = r.bytes(longs * 8)?;
    let per = 64 / bits;
    let mask = (1u64 << bits) - 1;
    let mut out = Vec::with_capacity(entries);
    'outer: for l in data.chunks(8) {
        let word = u64::from_be_bytes(l.try_into().unwrap());
        for i in 0..per {
            if out.len() == entries {
                break 'outer;
            }
            let ix = ((word >> (i * bits)) & mask) as u32;
            out.push(match &palette {
                Some(p) => p.get(ix as usize).copied().unwrap_or(0),
                None => ix,
            });
        }
    }
    out.resize(entries, 0);
    Ok(out)
}

/// Bits for a global ID space of `n` entries.
pub fn global_bits(n: usize) -> u8 {
    (usize::BITS - (n.max(2) - 1).leading_zeros()) as u8
}

/// Parse the payload of `level_chunk_with_light`. `section_count` comes from the dimension's
/// height; the global bit widths from the number of block states and biomes.
pub fn parse(payload: &[u8], section_count: usize, block_states: usize, biomes: usize) -> Result<Column, WireError> {
    let mut r = Reader::new(payload);
    let x = be_i32(&mut r)?;
    let z = be_i32(&mut r)?;
    skip_network_nbt(&mut r)?; // heightmaps
    let size = r.java_varint()?.max(0) as usize;
    let data = r.bytes(size)?;
    let mut d = Reader::new(data);
    let (bb, gb) = (global_bits(block_states), global_bits(biomes));
    let mut sections = Vec::with_capacity(section_count);
    for _ in 0..section_count {
        let block_count = i16::from_be_bytes(d.bytes(2)?.try_into().unwrap());
        let states = paletted(&mut d, 4096, 8, 4, bb)?;
        let biomes = paletted(&mut d, 64, 3, 1, gb)?;
        sections.push(Section { block_count, states, biomes });
    }
    let n = r.java_varint()?.max(0);
    let mut block_entities = Vec::new();
    for _ in 0..n {
        let xz = r.u8()?;
        let y = i16::from_be_bytes(r.bytes(2)?.try_into().unwrap());
        let kind = r.java_varint()?;
        let start = r.position();
        skip_network_nbt(&mut r)?;
        let nbt = payload[start..r.position()].to_vec();
        block_entities.push(BlockEntity { x: xz >> 4, y, z: xz & 15, kind, nbt });
    }
    Ok(Column { x, z, sections, block_entities })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_bit_widths() {
        assert_eq!(global_bits(2), 1);
        assert_eq!(global_bits(27_000), 15);
        assert_eq!(global_bits(40_000), 16);
        assert_eq!(global_bits(64), 6);
    }

    #[test]
    fn single_value_sections() {
        // x, z, empty heightmaps (TAG_End), one section: count 0, air (bits 0, value 0, 0 longs),
        // biome bits 0 value 3, 0 longs; then 0 block entities and no light data.
        let mut p = vec![0, 0, 0, 1, 0, 0, 0, 2, 0];
        let section = [0u8, 0, 0, 0, 0, 0, 3, 0];
        p.push(section.len() as u8);
        p.extend(section);
        p.push(0);
        let c = parse(&p, 1, 27_000, 64).unwrap();
        assert_eq!((c.x, c.z), (1, 2));
        assert!(c.sections[0].states.iter().all(|&s| s == 0));
        assert!(c.sections[0].biomes.iter().all(|&b| b == 3));
    }
}
