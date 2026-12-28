//! Java packet framing over TCP: `varint length | varint id | payload`, and once compression is
//! set, `varint length | varint uncompressed length (0 = not compressed) | zlib data`.

use flate2::Compression;
use flate2::read::{ZlibDecoder, ZlibEncoder};
use std::io::{self, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

/// Compression threshold shared by both halves; negative = off.
pub type Threshold = Arc<AtomicI32>;

pub fn new_threshold() -> Threshold {
    Arc::new(AtomicI32::new(-1))
}

pub fn read_varint(r: &mut impl Read) -> io::Result<i32> {
    let mut v: u32 = 0;
    for i in 0..5 {
        let mut b = [0u8];
        r.read_exact(&mut b)?;
        v |= ((b[0] & 0x7f) as u32) << (7 * i);
        if b[0] & 0x80 == 0 {
            return Ok(v as i32);
        }
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "varint too long"))
}

fn varint(out: &mut Vec<u8>, v: i32) {
    let mut v = v as u32;
    loop {
        if v & !0x7f == 0 {
            out.push(v as u8);
            return;
        }
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
}

pub struct JavaReader {
    r: BufReader<TcpStream>,
    threshold: Threshold,
}

pub struct JavaWriter {
    w: TcpStream,
    threshold: Threshold,
}

pub fn split(stream: TcpStream) -> io::Result<(JavaReader, JavaWriter)> {
    stream.set_nodelay(true)?;
    let t = new_threshold();
    Ok((JavaReader { r: BufReader::new(stream.try_clone()?), threshold: t.clone() }, JavaWriter { w: stream, threshold: t }))
}

impl JavaReader {
    pub fn read(&mut self) -> io::Result<(i32, Vec<u8>)> {
        let len = read_varint(&mut self.r)? as usize;
        let mut frame = vec![0u8; len];
        self.r.read_exact(&mut frame)?;
        let mut cur = io::Cursor::new(frame);
        let body = if self.threshold.load(Ordering::Relaxed) >= 0 {
            let data_len = read_varint(&mut cur)? as usize;
            let at = cur.position() as usize;
            let rest = cur.into_inner().split_off(at);
            if data_len == 0 {
                rest
            } else {
                let mut out = Vec::with_capacity(data_len);
                ZlibDecoder::new(&rest[..]).read_to_end(&mut out)?;
                out
            }
        } else {
            cur.into_inner()
        };
        let mut c = io::Cursor::new(&body[..]);
        let id = read_varint(&mut c)?;
        Ok((id, body[c.position() as usize..].to_vec()))
    }

    pub fn set_threshold(&self, t: i32) {
        self.threshold.store(t, Ordering::Relaxed);
    }
}

impl JavaWriter {
    pub fn write(&mut self, id: i32, payload: &[u8]) -> io::Result<()> {
        let mut body = Vec::with_capacity(payload.len() + 5);
        varint(&mut body, id);
        body.extend_from_slice(payload);
        let t = self.threshold.load(Ordering::Relaxed);
        let mut frame = Vec::with_capacity(body.len() + 10);
        if t >= 0 {
            let mut inner = Vec::new();
            if body.len() >= t as usize {
                varint(&mut inner, body.len() as i32);
                ZlibEncoder::new(&body[..], Compression::fast()).read_to_end(&mut inner)?;
            } else {
                varint(&mut inner, 0);
                inner.extend(body);
            }
            varint(&mut frame, inner.len() as i32);
            frame.extend(inner);
        } else {
            varint(&mut frame, body.len() as i32);
            frame.extend(body);
        }
        self.w.write_all(&frame)
    }
}
