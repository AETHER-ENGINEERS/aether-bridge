//! Wire basics shared by both protocols, written by us.
//!
//! Both editions use LEB128-style variable-length integers. Java's `VarInt`/`VarLong` encode the two's-complement
//! bits of a signed number unchanged, so -1 takes 5 bytes. Bedrock uses unsigned `varuint32/64` plus ZigZag-encoded
//! signed `varint32/64`.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    /// Ran out of bytes; `needed` more were wanted.
    Eof { needed: usize },
    /// A variable-length integer was longer than its type allows.
    VarIntTooLong,
    /// A length prefix was negative or larger than the bytes left.
    BadLength(i64),
    /// A string was not valid UTF-8.
    Utf8,
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Eof { needed } => write!(f, "unexpected end of data ({needed} more bytes needed)"),
            Self::VarIntTooLong => write!(f, "variable-length integer too long"),
            Self::BadLength(n) => write!(f, "bad length prefix {n}"),
            Self::Utf8 => write!(f, "string is not valid UTF-8"),
        }
    }
}

impl std::error::Error for WireError {}

pub type Result<T> = std::result::Result<T, WireError>;

/// A read cursor over a byte slice.
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.remaining() < n {
            return Err(WireError::Eof { needed: n - self.remaining() });
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    fn leb128(&mut self, max_bytes: u32) -> Result<u64> {
        let mut value: u64 = 0;
        for i in 0..max_bytes {
            let b = self.u8()?;
            value |= ((b & 0x7F) as u64) << (7 * i);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(WireError::VarIntTooLong)
    }

    /// Java `VarInt` (up to 5 bytes, two's complement).
    pub fn java_varint(&mut self) -> Result<i32> {
        Ok(self.leb128(5)? as u32 as i32)
    }

    /// Java `VarLong` (up to 10 bytes, two's complement).
    pub fn java_varlong(&mut self) -> Result<i64> {
        Ok(self.leb128(10)? as i64)
    }

    /// Bedrock `varuint32`.
    pub fn varu32(&mut self) -> Result<u32> {
        Ok(self.leb128(5)? as u32)
    }

    /// Bedrock `varuint64`.
    pub fn varu64(&mut self) -> Result<u64> {
        self.leb128(10)
    }

    /// Bedrock `varint32` (ZigZag).
    pub fn vari32(&mut self) -> Result<i32> {
        let u = self.varu32()?;
        Ok(((u >> 1) as i32) ^ -((u & 1) as i32))
    }

    /// Bedrock `varint64` (ZigZag).
    pub fn vari64(&mut self) -> Result<i64> {
        let u = self.varu64()?;
        Ok(((u >> 1) as i64) ^ -((u & 1) as i64))
    }

    /// Java string: VarInt byte length, then UTF-8.
    pub fn java_string(&mut self) -> Result<&'a str> {
        let n = self.java_varint()?;
        if n < 0 || n as usize > self.remaining() {
            return Err(WireError::BadLength(n as i64));
        }
        std::str::from_utf8(self.bytes(n as usize)?).map_err(|_| WireError::Utf8)
    }

    /// Bedrock string: varuint32 byte length, then UTF-8.
    pub fn bedrock_string(&mut self) -> Result<&'a str> {
        let n = self.varu32()? as usize;
        if n > self.remaining() {
            return Err(WireError::BadLength(n as i64));
        }
        std::str::from_utf8(self.bytes(n)?).map_err(|_| WireError::Utf8)
    }
}

/// A growable write buffer.
#[derive(Default, Debug, Clone)]
pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn into_inner(self) -> Vec<u8> {
        self.buf
    }

    pub fn u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn bytes(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    fn leb128(&mut self, mut v: u64) {
        loop {
            let b = (v & 0x7F) as u8;
            v >>= 7;
            if v == 0 {
                self.buf.push(b);
                return;
            }
            self.buf.push(b | 0x80);
        }
    }

    pub fn java_varint(&mut self, v: i32) {
        self.leb128(v as u32 as u64);
    }

    pub fn java_varlong(&mut self, v: i64) {
        self.leb128(v as u64);
    }

    pub fn varu32(&mut self, v: u32) {
        self.leb128(v as u64);
    }

    pub fn varu64(&mut self, v: u64) {
        self.leb128(v);
    }

    pub fn vari32(&mut self, v: i32) {
        self.varu32(((v << 1) ^ (v >> 31)) as u32);
    }

    pub fn vari64(&mut self, v: i64) {
        self.varu64(((v << 1) ^ (v >> 63)) as u64);
    }

    pub fn java_string(&mut self, s: &str) {
        self.java_varint(s.len() as i32);
        self.bytes(s.as_bytes());
    }

    pub fn bedrock_string(&mut self, s: &str) {
        self.varu32(s.len() as u32);
        self.bytes(s.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn java_varint_bytes(v: i32) -> Vec<u8> {
        let mut w = Writer::new();
        w.java_varint(v);
        w.into_inner()
    }

    #[test]
    fn java_varint_known_values() {
        // Values from the Java protocol's VarInt definition.
        assert_eq!(java_varint_bytes(0), [0x00]);
        assert_eq!(java_varint_bytes(1), [0x01]);
        assert_eq!(java_varint_bytes(127), [0x7f]);
        assert_eq!(java_varint_bytes(128), [0x80, 0x01]);
        assert_eq!(java_varint_bytes(255), [0xff, 0x01]);
        assert_eq!(java_varint_bytes(25565), [0xdd, 0xc7, 0x01]);
        assert_eq!(java_varint_bytes(2147483647), [0xff, 0xff, 0xff, 0xff, 0x07]);
        assert_eq!(java_varint_bytes(-1), [0xff, 0xff, 0xff, 0xff, 0x0f]);
        assert_eq!(java_varint_bytes(i32::MIN), [0x80, 0x80, 0x80, 0x80, 0x08]);
    }

    #[test]
    fn varints_round_trip() {
        let ints = [0, 1, -1, 63, -64, 64, 300, -300, i32::MAX, i32::MIN];
        let longs = [0i64, 1, -1, i64::MAX, i64::MIN, 1 << 40];
        let mut w = Writer::new();
        for &v in &ints {
            w.java_varint(v);
            w.vari32(v);
            w.varu32(v as u32);
        }
        for &v in &longs {
            w.java_varlong(v);
            w.vari64(v);
            w.varu64(v as u64);
        }
        let bytes = w.into_inner();
        let mut r = Reader::new(&bytes);
        for &v in &ints {
            assert_eq!(r.java_varint().unwrap(), v);
            assert_eq!(r.vari32().unwrap(), v);
            assert_eq!(r.varu32().unwrap(), v as u32);
        }
        for &v in &longs {
            assert_eq!(r.java_varlong().unwrap(), v);
            assert_eq!(r.vari64().unwrap(), v);
            assert_eq!(r.varu64().unwrap(), v as u64);
        }
        assert_eq!(r.remaining(), 0);
    }

    #[test]
    fn zigzag_is_small_for_small_negatives() {
        let mut w = Writer::new();
        w.vari32(-1);
        assert_eq!(w.into_inner(), [0x01]);
    }

    #[test]
    fn too_long_and_eof_are_errors() {
        assert_eq!(Reader::new(&[0xff; 6]).java_varint(), Err(WireError::VarIntTooLong));
        assert_eq!(Reader::new(&[0x80]).java_varint(), Err(WireError::Eof { needed: 1 }));
    }

    #[test]
    fn strings_round_trip() {
        let mut w = Writer::new();
        w.java_string("Hydraulic? No: ours.");
        w.bedrock_string("Aether Bridge ✦");
        let b = w.into_inner();
        let mut r = Reader::new(&b);
        assert_eq!(r.java_string().unwrap(), "Hydraulic? No: ours.");
        assert_eq!(r.bedrock_string().unwrap(), "Aether Bridge ✦");
    }
}
