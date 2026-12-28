//! A packet codec driven by Mojang's published protocol schemas (docs/DESIGN.md §3.3).
//!
//! Mojang publishes one JSON schema per packet and type for each protocol version in
//! `Mojang/bedrock-protocol-docs` (`json/`). The schemas are Mojang's and are not part of this
//! repository: point [`Schemas::open`] at a local copy of that folder. They give the fields, their
//! order (`x-ordinal-index`) and types. The wire rules below are ours, written from the observed
//! format (and checked against captures):
//!
//! - integers are little endian at their size, unless `Compression` (varint, zigzag when signed)
//!   or `Big Endian`; floats and doubles are little endian; booleans are one byte;
//! - strings and arrays carry a varuint count, or a `u32` with `No size compression`;
//! - a property missing from an object's `required` list has a presence byte before it;
//! - `oneOf` is a varuint index followed by the chosen alternative;
//! - an object with `additionalProperties` is a counted list of entries;
//! - a node with no type is one network NBT tag, kept as raw bytes.
//!
//! Values are `serde_json::Value`: objects by property name, `null` for an absent optional field,
//! `{"variant": i, "value": v}` for a `oneOf`, `{"nbt": "<hex>"}` for NBT, enum values as their
//! name or number. A field missing from a value is written as its zero value, so a packet can be
//! built from only the fields that matter.

use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Debug)]
pub enum SchemaError {
    Io(String, std::io::Error),
    Json(String, serde_json::Error),
    Eof { needed: usize, at: usize },
    Unsupported(String),
    BadValue(String),
    Leftover(usize),
    NoPacket(String),
}

impl std::fmt::Display for SchemaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for SchemaError {}

type Result<T> = std::result::Result<T, SchemaError>;

/// The schemas of one protocol version.
pub struct Schemas {
    dir: PathBuf,
    cache: Mutex<HashMap<String, Value>>,
    ids: HashMap<String, u32>,
    names: HashMap<u32, String>,
    pub protocol: u32,
}

impl Schemas {
    /// Open a `json/` folder from Mojang's protocol docs. Reads every `*Packet.json` for its ID.
    pub fn open(dir: impl AsRef<Path>) -> Result<Schemas> {
        let dir = dir.as_ref().to_path_buf();
        let mut ids = HashMap::new();
        let mut names = HashMap::new();
        let mut protocol = 0;
        let rd = std::fs::read_dir(&dir).map_err(|e| SchemaError::Io(dir.display().to_string(), e))?;
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(stem) = name.strip_suffix("Packet.json") else { continue };
            let v = read_json(&entry.path())?;
            if let Some(id) = v.pointer("/$metaProperties/[cereal:packet]").and_then(Value::as_u64) {
                ids.insert(stem.to_string(), id as u32);
                names.insert(id as u32, stem.to_string());
            }
            if protocol == 0 {
                protocol = v.get("x-protocol-version").and_then(Value::as_u64).unwrap_or(0) as u32;
            }
        }
        Ok(Schemas { dir, cache: Mutex::new(HashMap::new()), ids, names, protocol })
    }

    /// Packet ID by name without the `Packet` suffix, e.g. `StartGame`.
    pub fn id(&self, packet: &str) -> Result<u32> {
        self.ids.get(packet).copied().ok_or_else(|| SchemaError::NoPacket(packet.into()))
    }

    pub fn name(&self, id: u32) -> Option<&str> {
        self.names.get(&id).map(String::as_str)
    }

    fn load(&self, file: &str) -> Result<Value> {
        if let Some(v) = self.cache.lock().unwrap().get(file) {
            return Ok(v.clone());
        }
        let v = read_json(&self.dir.join(file))?;
        self.cache.lock().unwrap().insert(file.to_string(), v.clone());
        Ok(v)
    }

    /// Resolve `$ref`: the referenced schema with the node's own keys laid over it.
    fn resolve(&self, node: &Value) -> Result<Value> {
        let Some(r) = node.get("$ref").and_then(Value::as_str) else { return Ok(node.clone()) };
        let file = r.trim_start_matches("./").split('#').next().unwrap_or("");
        let file = percent_decode(file);
        let base = self.resolve(&self.load(&file)?)?;
        let mut out = base.as_object().cloned().unwrap_or_default();
        for (k, v) in node.as_object().into_iter().flatten() {
            if k != "$ref" {
                out.insert(k.clone(), v.clone());
            }
        }
        Ok(Value::Object(out))
    }

    /// The constant first field of an object alternative (its discriminator) and its value.
    fn discriminator(&self, alt: &Value) -> Option<(Value, Value)> {
        let (_, first) = fields(alt).into_iter().next()?;
        let first = self.resolve(&first).ok()?;
        let c = first.get("const")?.clone();
        Some((first, c))
    }

    fn packet_schema(&self, packet: &str) -> Result<Value> {
        self.resolve(&json!({"$ref": format!("./{packet}Packet.json")}))
    }

    /// Encode a packet payload (no header) from a value.
    pub fn encode(&self, packet: &str, value: &Value) -> Result<Vec<u8>> {
        let schema = self.packet_schema(packet)?;
        let mut out = Vec::new();
        self.enc(&schema, value, &mut out)?;
        Ok(out)
    }

    /// Decode a packet payload (no header) into a value; fails on leftover bytes.
    pub fn decode(&self, packet: &str, payload: &[u8]) -> Result<Value> {
        let schema = self.packet_schema(packet)?;
        let mut r = Rd { b: payload, i: 0 };
        let v = self.dec(&schema, &mut r)?;
        if r.i != payload.len() {
            return Err(SchemaError::Leftover(payload.len() - r.i));
        }
        Ok(v)
    }

    fn dec(&self, node: &Value, r: &mut Rd) -> Result<Value> {
        let n = self.resolve(node)?;
        let u = s(&n, "x-underlying-type");
        let typ = s(&n, "type");
        let opts = options(&n);
        if let Some(alts) = n.get("oneOf").and_then(Value::as_array) {
            // Alternatives that start with a constant field carry their own discriminator: read it
            // in place and pick the alternative whose constant it is.
            let resolved: Vec<Value> = alts.iter().map(|a| self.resolve(a)).collect::<Result<_>>()?;
            if resolved.iter().all(|a| self.discriminator(a).is_some()) {
                let at = r.i;
                for (idx, alt) in resolved.iter().enumerate() {
                    let (field, want) = self.discriminator(alt).unwrap();
                    let mut probe = Rd { b: r.b, i: at };
                    let got = self.dec(&field, &mut probe)?;
                    let same = match (got.as_str(), want.as_str()) {
                        (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                        _ => got == want,
                    };
                    if same || int_value(&field, &got).ok() == int_value(&field, &want).ok() {
                        r.i = at;
                        let value = self.dec(alt, r)?;
                        return Ok(json!({"variant": idx, "value": value}));
                    }
                }
                return Err(SchemaError::BadValue("no oneOf alternative matches its discriminator".into()));
            }
            let idx = r.varuint()? as usize;
            let alt = alts.get(idx).ok_or_else(|| SchemaError::BadValue(format!("oneOf index {idx}")))?;
            let alt = self.resolve(alt)?;
            let value = if s(&alt, "type") == "null" { Value::Null } else { self.dec(&alt, r)? };
            return Ok(json!({"variant": idx, "value": value}));
        }
        if u == "boolean" || typ == "boolean" {
            return Ok(Value::Bool(r.take(1)?[0] != 0));
        }
        match u {
            "float" => return Ok(json!(f32::from_le_bytes(r.take(4)?.try_into().unwrap()) as f64)),
            "double" => return Ok(json!(f64::from_le_bytes(r.take(8)?.try_into().unwrap()))),
            "" | "object" => {}
            _ => {
                let (size, signed) = int_info(u).ok_or_else(|| SchemaError::Unsupported(u.into()))?;
                let v = read_int(r, size, signed, &opts)?;
                return Ok(enum_name(&n, &v).unwrap_or(v));
            }
        }
        match typ {
            // A bare integer (no size): a signed varint (Mojang's note on ItemStackNetIdVariant).
            "integer" => {
                let v = r.varuint()?;
                Ok(json!(((v >> 1) as i64) ^ -((v & 1) as i64)))
            }
            "string" => {
                let len = length(r, &opts)?;
                Ok(Value::String(String::from_utf8_lossy(r.take(len)?).into_owned()))
            }
            "array" => {
                let count = length(r, &opts)?;
                let items = n.get("items").cloned().unwrap_or(Value::Null);
                (0..count).map(|_| self.dec(&items, r)).collect::<Result<Vec<_>>>().map(Value::Array)
            }
            "object" if n.get("properties").is_some() => {
                let mut out = Map::new();
                for (name, f) in fields(&n) {
                    if optional(&n, &name) && r.take(1)?[0] == 0 {
                        out.insert(name, Value::Null);
                        continue;
                    }
                    out.insert(name, self.dec(&f, r)?);
                }
                Ok(Value::Object(out))
            }
            "object" if n.get("additionalProperties").is_some() && n.get("propertyNames").is_some() => {
                // A map with string keys: count, then `string key | value` per entry.
                let count = length(r, &opts)?;
                let entry = n["additionalProperties"].clone();
                let mut out = Map::new();
                for _ in 0..count {
                    let len = length(r, &[])?;
                    let k = String::from_utf8_lossy(r.take(len)?).into_owned();
                    out.insert(k, self.dec(&entry, r)?);
                }
                Ok(Value::Object(out))
            }
            "object" if n.get("additionalProperties").is_some() => {
                let count = length(r, &opts)?;
                let entry = n["additionalProperties"].clone();
                (0..count).map(|_| self.dec(&entry, r)).collect::<Result<Vec<_>>>().map(Value::Array)
            }
            "" => {
                let start = r.i;
                skip_nbt_tag(r)?;
                Ok(json!({"nbt": hex(&r.b[start..r.i])}))
            }
            other => Err(SchemaError::Unsupported(format!("type {other:?}"))),
        }
    }

    fn enc(&self, node: &Value, v: &Value, out: &mut Vec<u8>) -> Result<()> {
        let n = self.resolve(node)?;
        let u = s(&n, "x-underlying-type");
        let typ = s(&n, "type");
        let opts = options(&n);
        if let Some(alts) = n.get("oneOf").and_then(Value::as_array) {
            let idx = v.get("variant").and_then(Value::as_u64).unwrap_or(0) as usize;
            let alt = alts.get(idx).ok_or_else(|| SchemaError::BadValue(format!("oneOf index {idx}")))?;
            let alt = self.resolve(alt)?;
            // An alternative with a constant first field is its own discriminator: no index.
            if self.discriminator(&alt).is_none() {
                put_varuint(out, idx as u64);
            }
            if s(&alt, "type") != "null" {
                self.enc(&alt, v.get("value").unwrap_or(&Value::Null), out)?;
            }
            return Ok(());
        }
        if u == "boolean" || typ == "boolean" {
            out.push(v.as_bool().unwrap_or(false) as u8);
            return Ok(());
        }
        match u {
            "float" => {
                out.extend((v.as_f64().unwrap_or(0.0) as f32).to_le_bytes());
                return Ok(());
            }
            "double" => {
                out.extend(v.as_f64().unwrap_or(0.0).to_le_bytes());
                return Ok(());
            }
            "" | "object" => {}
            _ => {
                let (size, signed) = int_info(u).ok_or_else(|| SchemaError::Unsupported(u.into()))?;
                let x = int_value(&n, v)?;
                write_int(out, x, size, signed, &opts);
                return Ok(());
            }
        }
        match typ {
            "integer" => {
                let x = v.as_i64().unwrap_or(0);
                put_varuint(out, ((x << 1) ^ (x >> 63)) as u64);
                Ok(())
            }
            "string" => {
                // {"hex": "..."} writes raw bytes (strings that carry binary data, like item user data).
                if let Some(h) = v.get("hex").and_then(Value::as_str) {
                    let bytes = unhex(h)?;
                    put_length(out, bytes.len(), &opts);
                    out.extend(bytes);
                    return Ok(());
                }
                let st = v.as_str().unwrap_or("");
                put_length(out, st.len(), &opts);
                out.extend(st.as_bytes());
                Ok(())
            }
            "array" => {
                let items = v.as_array().map(Vec::as_slice).unwrap_or(&[]);
                put_length(out, items.len(), &opts);
                let item_schema = n.get("items").cloned().unwrap_or(Value::Null);
                items.iter().try_for_each(|it| self.enc(&item_schema, it, out))
            }
            "object" if n.get("properties").is_some() => {
                if let Some(obj) = v.as_object() {
                    let props = n["properties"].as_object().unwrap();
                    if let Some(k) = obj.keys().find(|k| !props.contains_key(*k)) {
                        return Err(SchemaError::BadValue(format!("unknown field {k:?}")));
                    }
                }
                for (name, f) in fields(&n) {
                    let fv = v.get(&name).unwrap_or(&Value::Null);
                    if optional(&n, &name) {
                        if fv.is_null() {
                            out.push(0);
                            continue;
                        }
                        out.push(1);
                    }
                    self.enc(&f, fv, out)?;
                }
                Ok(())
            }
            "object" if n.get("additionalProperties").is_some() && n.get("propertyNames").is_some() => {
                let empty = Map::new();
                let m = v.as_object().unwrap_or(&empty);
                put_length(out, m.len(), &opts);
                let entry = n["additionalProperties"].clone();
                for (k, x) in m {
                    put_length(out, k.len(), &[]);
                    out.extend(k.as_bytes());
                    self.enc(&entry, x, out)?;
                }
                Ok(())
            }
            "object" if n.get("additionalProperties").is_some() => {
                let items = v.as_array().map(Vec::as_slice).unwrap_or(&[]);
                put_length(out, items.len(), &opts);
                let entry = n["additionalProperties"].clone();
                items.iter().try_for_each(|it| self.enc(&entry, it, out))
            }
            "" => {
                match v.get("nbt").and_then(Value::as_str) {
                    Some(h) => out.extend(unhex(h)?),
                    None => out.extend([0x0a, 0x00, 0x00]), // an empty compound
                }
                Ok(())
            }
            other => Err(SchemaError::Unsupported(format!("type {other:?}"))),
        }
    }
}

fn read_json(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path).map_err(|e| SchemaError::Io(path.display().to_string(), e))?;
    serde_json::from_str(&text).map_err(|e| SchemaError::Json(path.display().to_string(), e))
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 3 <= b.len() {
            if let Ok(x) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(x);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn s<'a>(n: &'a Value, key: &str) -> &'a str {
    n.get(key).and_then(Value::as_str).unwrap_or("")
}

fn options(n: &Value) -> Vec<String> {
    n.get("x-serialization-options")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}

fn has(opts: &[String], o: &str) -> bool {
    opts.iter().any(|x| x == o)
}

/// An object's properties in wire order.
fn fields(n: &Value) -> Vec<(String, Value)> {
    let mut f: Vec<(String, Value)> =
        n.get("properties").and_then(Value::as_object).into_iter().flatten().map(|(k, v)| (k.clone(), v.clone())).collect();
    let ord = |v: &Value| v.get("x-ordinal-index").and_then(Value::as_f64).unwrap_or(0.0);
    f.sort_by(|a, b| ord(&a.1).partial_cmp(&ord(&b.1)).unwrap().then(a.0.cmp(&b.0)));
    f
}

/// A property outside a present `required` list is written behind a presence byte.
fn optional(n: &Value, name: &str) -> bool {
    match n.get("required").and_then(Value::as_array) {
        Some(req) => !req.iter().any(|r| r.as_str() == Some(name)),
        None => false,
    }
}

fn int_info(u: &str) -> Option<(usize, bool)> {
    Some(match u {
        "int8" => (1, true),
        "uint8" => (1, false),
        "int16" => (2, true),
        "uint16" => (2, false),
        "int32" => (4, true),
        "uint32" => (4, false),
        "int64" => (8, true),
        "uint64" => (8, false),
        _ => return None,
    })
}

fn enum_name(n: &Value, v: &Value) -> Option<Value> {
    let names = n.get("enum")?.as_array()?;
    let values = n.get("x-enum-binary-value")?.as_array()?;
    let x = v.as_i64().or_else(|| v.as_u64().map(|u| u as i64))?;
    let i = values.iter().position(|b| b.as_i64() == Some(x))?;
    names.get(i).cloned()
}

fn int_value(n: &Value, v: &Value) -> Result<i128> {
    if let Some(name) = v.as_str() {
        let names = n.get("enum").and_then(Value::as_array);
        let values = n.get("x-enum-binary-value").and_then(Value::as_array);
        if let (Some(names), Some(values)) = (names, values) {
            if let Some(i) = names.iter().position(|x| x.as_str().map(|x| x.eq_ignore_ascii_case(name)).unwrap_or(false)) {
                return Ok(values[i].as_i64().unwrap_or(0) as i128);
            }
        }
        return Err(SchemaError::BadValue(format!("enum value {name:?}")));
    }
    if v.is_null() {
        if let Some(c) = n.get("const") {
            if c.is_string() {
                return int_value(n, c);
            }
        }
        return Ok(0);
    }
    if let Some(b) = v.as_bool() {
        return Ok(b as i128);
    }
    v.as_i64().map(i128::from).or_else(|| v.as_u64().map(i128::from)).ok_or_else(|| SchemaError::BadValue(v.to_string()))
}

fn read_int(r: &mut Rd, size: usize, signed: bool, opts: &[String]) -> Result<Value> {
    if has(opts, "Compression") {
        let v = r.varuint()?;
        return Ok(if signed { json!(((v >> 1) as i64) ^ -((v & 1) as i64)) } else { json!(v) });
    }
    let b = r.take(size)?;
    let mut v: u64 = 0;
    if has(opts, "Big Endian") {
        for &x in b {
            v = v << 8 | x as u64;
        }
    } else {
        for &x in b.iter().rev() {
            v = v << 8 | x as u64;
        }
    }
    if signed {
        let shift = 64 - 8 * size as u32;
        Ok(json!(((v << shift) as i64) >> shift))
    } else {
        Ok(json!(v))
    }
}

fn write_int(out: &mut Vec<u8>, x: i128, size: usize, signed: bool, opts: &[String]) {
    if has(opts, "Compression") {
        let v = if signed {
            let x = x as i64;
            ((x << 1) ^ (x >> 63)) as u64
        } else {
            x as u64
        };
        put_varuint(out, v);
        return;
    }
    let bytes = (x as u64).to_le_bytes();
    if has(opts, "Big Endian") {
        out.extend(bytes[..size].iter().rev());
    } else {
        out.extend(&bytes[..size]);
    }
}

fn length(r: &mut Rd, opts: &[String]) -> Result<usize> {
    if has(opts, "No size compression") {
        return Ok(u32::from_le_bytes(r.take(4)?.try_into().unwrap()) as usize);
    }
    let v = r.varuint()?;
    if v > r.b.len() as u64 {
        return Err(SchemaError::BadValue(format!("length {v} longer than the payload")));
    }
    Ok(v as usize)
}

fn put_length(out: &mut Vec<u8>, n: usize, opts: &[String]) {
    if has(opts, "No size compression") {
        out.extend((n as u32).to_le_bytes());
    } else {
        put_varuint(out, n as u64);
    }
}

pub(crate) fn put_varuint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

struct Rd<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Rd<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.i + n > self.b.len() {
            return Err(SchemaError::Eof { needed: n, at: self.i });
        }
        let out = &self.b[self.i..self.i + n];
        self.i += n;
        Ok(out)
    }
    fn varuint(&mut self) -> Result<u64> {
        let mut v = 0u64;
        for shift in (0..70).step_by(7) {
            let b = self.take(1)?[0];
            v |= ((b & 0x7f) as u64) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(SchemaError::BadValue("varint too long".into()))
    }
}

/// Skip one network NBT tag (type byte, name, payload). Ints and longs are zigzag varints,
/// string and array lengths are varuints, list and array counts zigzag varints.
fn skip_nbt_tag(r: &mut Rd) -> Result<()> {
    let t = r.take(1)?[0];
    if t == 0 {
        return Ok(());
    }
    let n = r.varuint()? as usize;
    r.take(n)?;
    skip_nbt_payload(r, t)
}

fn zz_len(v: u64) -> u64 {
    let n = ((v >> 1) as i64) ^ -((v & 1) as i64);
    n.max(0) as u64
}

fn skip_nbt_payload(r: &mut Rd, t: u8) -> Result<()> {
    match t {
        1 => drop(r.take(1)?),
        2 => drop(r.take(2)?),
        3 | 4 => drop(r.varuint()?),
        5 => drop(r.take(4)?),
        6 => drop(r.take(8)?),
        7 | 11 | 12 => {
            let n = zz_len(r.varuint()?);
            for _ in 0..n {
                if t == 7 {
                    r.take(1)?;
                } else {
                    r.varuint()?;
                }
            }
        }
        8 => {
            let n = r.varuint()? as usize;
            r.take(n)?;
        }
        9 => {
            let et = r.take(1)?[0];
            let n = zz_len(r.varuint()?);
            for _ in 0..n {
                skip_nbt_payload(r, et)?;
            }
        }
        10 => loop {
            let ct = r.take(1)?[0];
            if ct == 0 {
                break;
            }
            let n = r.varuint()? as usize;
            r.take(n)?;
            skip_nbt_payload(r, ct)?;
        },
        _ => return Err(SchemaError::BadValue(format!("NBT tag {t}"))),
    }
    Ok(())
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn unhex(h: &str) -> Result<Vec<u8>> {
    if h.len() % 2 != 0 {
        return Err(SchemaError::BadValue("odd hex length".into()));
    }
    (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).map_err(|_| SchemaError::BadValue("hex".into()))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests run against a local copy of Mojang's schemas when AB_PROTOCOL_DOCS points at its
    /// `json/` folder; without it they are skipped (the schemas are not in this repository).
    fn schemas() -> Option<Schemas> {
        std::env::var("AB_PROTOCOL_DOCS").ok().map(|d| Schemas::open(d).expect("schemas"))
    }

    #[test]
    fn network_settings_layout() {
        let Some(s) = schemas() else { return };
        let v = json!({"Compression Threshold": 256, "CompressionAlgorithm": 0});
        let b = s.encode("NetworkSettings", &v).unwrap();
        // threshold u16, algorithm u16, throttle bool, threshold u8, scalar f32, SCTP profile u8
        assert_eq!(b, vec![0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(s.id("NetworkSettings").unwrap(), 143);
    }

    #[test]
    fn start_game_defaults_round_trip() {
        let Some(s) = schemas() else { return };
        let b = s.encode("StartGame", &json!({"Level Name": "Bridge"})).unwrap();
        let v = s.decode("StartGame", &b).unwrap();
        assert_eq!(v["Level Name"], "Bridge");
        assert_eq!(s.encode("StartGame", &v).unwrap(), b);
    }
}

#[cfg(test)]
mod auth_input_tests {
    use super::*;

    #[test]
    fn player_auth_input_with_block_action_round_trips() {
        let Ok(d) = std::env::var("AB_PROTOCOL_DOCS") else { return };
        let s = Schemas::open(d).unwrap();
        let v = json!({
            "Player Rotation": {"X": 10.0, "Y": 90.0},
            "Position": {"X": 1.5, "Y": 70.62, "Z": -2.5},
            "Player Block Actions": [{"Player Action Type": "StartDestroyBlock", "Position": {"X": 1, "Y": 69, "Z": -3}, "Facing": 1}],
        });
        let b = s.encode("PlayerAuthInput", &v).unwrap();
        // Rotation and position lead the packet, as the bridge reads them.
        assert_eq!(f32::from_le_bytes(b[8..12].try_into().unwrap()), 1.5);
        let back = s.decode("PlayerAuthInput", &b).unwrap();
        assert_eq!(back["Player Block Actions"][0]["Player Action Type"], "StartDestroyBlock");
        assert_eq!(back["Player Block Actions"][0]["Position"]["Y"], 69);
    }
}

#[cfg(test)]
mod map_tests {
    use super::*;

    #[test]
    fn dimension_data_round_trips() {
        let Ok(d) = std::env::var("AB_PROTOCOL_DOCS") else { return };
        let s = Schemas::open(d).unwrap();
        let v = json!({"Definitions": {"onemoment:together": {
            "Minimum Y": -512, "Height Range": 1024, "Generator Type": "Void", "Dimension Type": {"value": 10},
            "Pack Id": {"Most Significant Bits": 1, "Least Significant Bits": 2}, "Default Biome": "minecraft:plains",
            "Cloud Height": 192, "Render Clouds": true,
        }}});
        let b = s.encode("DimensionData", &v).unwrap();
        let back = s.decode("DimensionData", &b).unwrap();
        assert_eq!(back["Definitions"]["onemoment:together"]["Height Range"], 1024);
        assert_eq!(b[0], 1); // one entry
        assert_eq!(&b[1..20], b"\x12onemoment:together");
    }
}

#[cfg(test)]
mod discriminator_tests {
    use super::*;

    /// A DataItem entry is `varuint key | type byte | value`: the payload's constant type field is
    /// the discriminator, with no separate oneOf index.
    #[test]
    fn data_item_entry_bytes() {
        let Ok(d) = std::env::var("AB_PROTOCOL_DOCS") else { return };
        let s = Schemas::open(d).unwrap();
        let v = json!({"Target Runtime ID": {"Actor Runtime ID": 5}, "Actor Data": {"Data": [
            {"ID": 4, "Payload": {"variant": 4, "value": {"Value": "Hi"}}},
        ]}});
        let b = s.encode("SetActorData", &v).unwrap();
        // runtime 5, one entry: key 4, type 4 (string), "Hi"
        assert_eq!(&b[..6], &[5, 1, 4, 4, 2, b'H']);
        let back = s.decode("SetActorData", &b).unwrap();
        assert_eq!(back["Actor Data"]["Data"][0]["Payload"]["value"]["Value"], "Hi");
    }
}
