//! Writing Bedrock network NBT (little endian, ints and longs as zigzag varints, string and name
//! lengths as varuints, list counts as zigzag varints). Enough for block definitions.

use crate::schema::put_varuint;

#[derive(Debug, Clone)]
pub enum Tag {
    Byte(i8),
    Int(i32),
    Float(f32),
    String(String),
    List(u8, Vec<Tag>),
    Compound(Vec<(String, Tag)>),
}

impl Tag {
    fn id(&self) -> u8 {
        match self {
            Tag::Byte(_) => 1,
            Tag::Int(_) => 3,
            Tag::Float(_) => 5,
            Tag::String(_) => 8,
            Tag::List(..) => 9,
            Tag::Compound(_) => 10,
        }
    }

    fn payload(&self, out: &mut Vec<u8>) {
        match self {
            Tag::Byte(b) => out.push(*b as u8),
            Tag::Int(i) => put_varuint(out, (((*i) << 1) ^ ((*i) >> 31)) as u32 as u64),
            Tag::Float(f) => out.extend(f.to_le_bytes()),
            Tag::String(s) => {
                put_varuint(out, s.len() as u64);
                out.extend(s.as_bytes());
            }
            Tag::List(t, items) => {
                out.push(if items.is_empty() && *t == 0 { 0 } else { *t });
                let n = items.len() as i32;
                put_varuint(out, ((n << 1) ^ (n >> 31)) as u32 as u64);
                for i in items {
                    i.payload(out);
                }
            }
            Tag::Compound(entries) => {
                for (k, v) in entries {
                    out.push(v.id());
                    put_varuint(out, k.len() as u64);
                    out.extend(k.as_bytes());
                    v.payload(out);
                }
                out.push(0);
            }
        }
    }

    /// The tag as a nameless root (`type | "" | payload`).
    pub fn to_network(&self) -> Vec<u8> {
        let mut out = vec![self.id(), 0];
        self.payload(&mut out);
        out
    }
}

/// `compound![("a", Tag::Int(1)), ...]`.
pub fn compound<const N: usize>(entries: [(&str, Tag); N]) -> Tag {
    Tag::Compound(entries.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_compound() {
        assert_eq!(Tag::Compound(vec![]).to_network(), vec![0x0a, 0x00, 0x00]);
    }

    #[test]
    fn int_is_zigzag() {
        let t = compound([("x", Tag::Int(-1))]);
        assert_eq!(t.to_network(), vec![0x0a, 0x00, 0x03, 0x01, b'x', 0x01, 0x00]);
    }
}
