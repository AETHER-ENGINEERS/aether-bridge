//! Mod jars → a Bedrock resource pack and custom block definitions (docs/DESIGN.md §4.2).
//! Our own converter, written from the Java block-model format.
//!
//! For each mod block (from the companion's export): its blockstate file names a model (the first
//! variant, or the first multipart part); the model's `parent` chain is followed and its `textures`
//! merged (a child's entries win, `#name` references resolve within the map). Face textures come
//! from the per-face names (`north`, `up`, …) or the usual ones (`all`, `side`, `end`, `top`,
//! `bottom`, `front`, `particle`). Version 1 makes every mod block a textured full cube: right for
//! plain blocks (steel, casings, bricks, plastics), a stand-in shape for the rest until geometry is
//! generated.
//!
//! The pack holds the mods' own textures, so it's built on the operator's machine from the server's
//! jars and never published.

use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub const FACES: [&str; 6] = ["north", "south", "east", "west", "up", "down"];

/// One generated custom block.
#[derive(Debug, Clone)]
pub struct CustomBlock {
    /// Java and Bedrock identifier (the same, e.g. `mekanism:block_steel`).
    pub name: String,
    /// Texture key in `terrain_texture.json` per face.
    pub faces: BTreeMap<String, String>,
    /// `opaque`, `alpha_test` or `blend`.
    pub render_method: &'static str,
}

/// One generated custom item.
#[derive(Debug, Clone)]
pub struct CustomItem {
    pub name: String,
    /// Texture key in `item_texture.json`.
    pub icon: String,
    pub display_name: String,
}

pub struct Pack {
    pub items: Vec<CustomItem>,
    pub uuid: [u8; 16],
    pub version: [u32; 3],
    pub zip: Vec<u8>,
    pub blocks: Vec<CustomBlock>,
    pub textures: usize,
    pub without_model: Vec<String>,
}

struct Jars {
    /// Asset path → (jar number, entry name).
    index: HashMap<String, (usize, String)>,
    /// Each jar, opened once.
    open: Vec<std::cell::RefCell<zip::ZipArchive<std::fs::File>>>,
}

impl Jars {
    fn open(mods: &Path) -> std::io::Result<Jars> {
        let mut index = HashMap::new();
        let mut open = Vec::new();
        let mut paths: Vec<PathBuf> = std::fs::read_dir(mods)?.flatten().map(|e| e.path()).collect();
        paths.sort();
        for p in paths {
            if p.extension().and_then(|x| x.to_str()) != Some("jar") {
                continue;
            }
            let Ok(f) = std::fs::File::open(&p) else { continue };
            let Ok(z) = zip::ZipArchive::new(f) else { continue };
            let n = open.len();
            for name in z.file_names() {
                if name.starts_with("assets/") {
                    index.entry(name.to_string()).or_insert((n, name.to_string()));
                }
            }
            open.push(std::cell::RefCell::new(z));
        }
        Ok(Jars { index, open })
    }

    fn read(&self, asset: &str) -> Option<Vec<u8>> {
        let (jar, name) = self.index.get(asset)?;
        let mut z = self.open[*jar].borrow_mut();
        let mut e = z.by_name(name).ok()?;
        let mut out = Vec::new();
        e.read_to_end(&mut out).ok()?;
        Some(out)
    }

    fn json(&self, asset: &str) -> Option<Value> {
        serde_json::from_slice(&self.read(asset)?).ok()
    }
}

/// `ns:path` (namespace defaults to minecraft) → (ns, path).
fn split_id(id: &str) -> (&str, &str) {
    id.split_once(':').unwrap_or(("minecraft", id))
}

/// The first model a blockstate file names.
fn first_model(bs: &Value) -> Option<String> {
    let pick = |v: &Value| -> Option<String> {
        match v {
            Value::Array(a) => a.first()?.get("model")?.as_str().map(String::from),
            o => o.get("model")?.as_str().map(String::from),
        }
    };
    if let Some(vars) = bs.get("variants").and_then(Value::as_object) {
        return vars.values().find_map(pick);
    }
    bs.get("multipart")?.as_array()?.iter().find_map(|part| pick(part.get("apply")?))
}

/// Follow a model's parents, merging textures and noting the render type.
fn resolve_model(jars: &Jars, model: &str) -> (Map<String, Value>, Option<String>) {
    let mut textures = Map::new();
    let mut render_type = None;
    let mut current = Some(model.to_string());
    for _ in 0..16 {
        let Some(m) = current.take() else { break };
        let (ns, path) = split_id(&m);
        let Some(j) = jars.json(&format!("assets/{ns}/models/{path}.json")) else { break };
        if let Some(t) = j.get("textures").and_then(Value::as_object) {
            for (k, v) in t {
                textures.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        if render_type.is_none() {
            render_type = j.get("render_type").and_then(Value::as_str).map(String::from);
        }
        current = j.get("parent").and_then(Value::as_str).map(String::from);
    }
    (textures, render_type)
}

fn lookup(textures: &Map<String, Value>, key: &str) -> Option<String> {
    let mut v = textures.get(key)?.as_str()?.to_string();
    for _ in 0..8 {
        match v.strip_prefix('#') {
            Some(r) => v = textures.get(r)?.as_str()?.to_string(),
            None => return Some(v),
        }
    }
    None
}

fn face_texture(textures: &Map<String, Value>, face: &str) -> Option<String> {
    let order: &[&str] = match face {
        "up" => &["up", "top", "end", "all", "side", "particle"],
        "down" => &["down", "bottom", "end", "all", "side", "particle"],
        "north" => &["north", "front", "side", "all", "particle"],
        _ => &[face, "side", "all", "particle"],
    };
    order.iter().find_map(|k| lookup(textures, k))
}

fn texture_key(id: &str) -> String {
    let (ns, path) = split_id(id);
    format!("ab_{ns}_{}", path.replace(['/', '.'], "_"))
}

/// A stable UUID from a name (version-4 layout, from a hash of the name).
fn uuid_from(name: &str) -> [u8; 16] {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(name.as_bytes());
    let mut u = [0u8; 16];
    u.copy_from_slice(&h[..16]);
    u[6] = (u[6] & 0x0f) | 0x40;
    u[8] = (u[8] & 0x3f) | 0x80;
    u
}

pub fn uuid_string(u: &[u8; 16]) -> String {
    let h: String = u.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Only the first frame of an animated texture (a vertical strip), so Bedrock doesn't squash it.
fn first_frame(png_bytes: &[u8]) -> Vec<u8> {
    let decoder = png::Decoder::new(png_bytes);
    let Ok(mut reader) = decoder.read_info() else { return png_bytes.to_vec() };
    let info = reader.info().clone();
    if info.height <= info.width || info.height % info.width != 0 {
        return png_bytes.to_vec();
    }
    let mut buf = vec![0; reader.output_buffer_size()];
    let Ok(frame) = reader.next_frame(&mut buf) else { return png_bytes.to_vec() };
    let row = frame.line_size;
    let keep = &buf[..row * info.width as usize];
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, info.width, info.width);
        enc.set_color(frame.color_type);
        enc.set_depth(frame.bit_depth);
        if let Some(p) = &info.palette {
            enc.set_palette(p.to_vec());
        }
        if let Some(t) = &info.trns {
            enc.set_trns(t.to_vec());
        }
        let Ok(mut w) = enc.write_header() else { return png_bytes.to_vec() };
        if w.write_image_data(keep).is_err() {
            return png_bytes.to_vec();
        }
    }
    out
}

/// Build the pack. `mod_blocks` are the Java block names that need a Bedrock block (the ones with
/// no vanilla counterpart), in a stable order.
/// The icon texture of an item model: `layer0` for flat items, or a face of the block model it
/// inherits from.
fn item_icon(jars: &Jars, name: &str) -> Option<String> {
    let (ns, path) = split_id(name);
    let (tex, _) = resolve_model(jars, &format!("{ns}:item/{path}"));
    lookup(&tex, "layer0").or_else(|| face_texture(&tex, "north"))
}

fn display_name(name: &str) -> String {
    let path = split_id(name).1;
    path.split('_').map(|w| {
        let mut c = w.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    }).collect::<Vec<_>>().join(" ")
}

pub fn generate(mods_dir: &Path, mod_blocks: &[String], mod_items: &[String], pack_name: &str) -> std::io::Result<Pack> {
    let jars = Jars::open(mods_dir)?;
    let mut textures: BTreeMap<String, String> = BTreeMap::new(); // key → texture id (ns:block/x)
    let mut blocks = Vec::new();
    let mut without_model = Vec::new();
    for name in mod_blocks {
        let (ns, path) = split_id(name);
        let model = jars.json(&format!("assets/{ns}/blockstates/{path}.json")).and_then(|bs| first_model(&bs));
        let Some(model) = model else {
            without_model.push(name.clone());
            continue;
        };
        let (tex, render_type) = resolve_model(&jars, &model);
        let mut faces = BTreeMap::new();
        for f in FACES {
            if let Some(t) = face_texture(&tex, f) {
                let key = texture_key(&t);
                textures.insert(key.clone(), t);
                faces.insert(f.to_string(), key);
            }
        }
        if faces.is_empty() {
            without_model.push(name.clone());
            continue;
        }
        let render_method = match render_type.as_deref() {
            Some(r) if r.ends_with("translucent") => "blend",
            Some(r) if r.contains("cutout") => "alpha_test",
            _ => "opaque",
        };
        blocks.push(CustomBlock { name: name.clone(), faces, render_method });
    }

    let mut item_textures: BTreeMap<String, String> = BTreeMap::new();
    let mut items = Vec::new();
    for name in mod_items {
        let Some(t) = item_icon(&jars, name) else { continue };
        let key = texture_key(&t);
        item_textures.insert(key.clone(), t);
        items.push(CustomItem { name: name.clone(), icon: key, display_name: display_name(name) });
    }

    // Write the pack.
    let uuid = uuid_from(&format!("{pack_name}/resources"));
    let module = uuid_from(&format!("{pack_name}/resources/module"));
    let version = [0, 1, 0];
    let manifest = json!({
        "format_version": 2,
        "header": {"name": pack_name, "description": "Generated by Aether Bridge from this server's mods", "uuid": uuid_string(&uuid), "version": version, "min_engine_version": [1, 21, 0]},
        "modules": [{"type": "resources", "uuid": uuid_string(&module), "version": version}],
    });
    let mut terrain = Map::new();
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let mut written = 0;
    for (key, tid) in &textures {
        let (ns, path) = split_id(tid);
        let Some(png) = jars.read(&format!("assets/{ns}/textures/{path}.png")) else { continue };
        let file = format!("textures/blocks/{key}.png");
        zip.start_file(&file, opts).map_err(std::io::Error::other)?;
        zip.write_all(&first_frame(&png))?;
        terrain.insert(key.clone(), json!({"textures": format!("textures/blocks/{key}")}));
        written += 1;
    }
    let terrain = json!({"resource_pack_name": pack_name, "texture_name": "atlas.terrain", "padding": 8, "num_mip_levels": 4, "texture_data": terrain});
    let mut item_data = Map::new();
    for (key, tid) in &item_textures {
        let (ns, path) = split_id(tid);
        let Some(png) = jars.read(&format!("assets/{ns}/textures/{path}.png")) else { continue };
        zip.start_file(format!("textures/items/{key}.png"), opts).map_err(std::io::Error::other)?;
        zip.write_all(&first_frame(&png))?;
        item_data.insert(key.clone(), json!({"textures": format!("textures/items/{key}")}));
    }
    let item_atlas = json!({"resource_pack_name": pack_name, "texture_name": "atlas.items", "texture_data": item_data});
    for (file, v) in [("manifest.json", &manifest), ("textures/terrain_texture.json", &terrain), ("textures/item_texture.json", &item_atlas)] {
        zip.start_file(file, opts).map_err(std::io::Error::other)?;
        zip.write_all(serde_json::to_string_pretty(v).unwrap().as_bytes())?;
    }
    let zip = zip.finish().map_err(std::io::Error::other)?.into_inner();
    // Drop faces whose texture file was missing.
    let have: std::collections::HashSet<String> = terrain["texture_data"].as_object().unwrap().keys().cloned().collect();
    for b in &mut blocks {
        b.faces.retain(|_, k| have.contains(k));
    }
    blocks.retain(|b| !b.faces.is_empty());
    let have_items: std::collections::HashSet<String> = item_atlas["texture_data"].as_object().unwrap().keys().cloned().collect();
    items.retain(|i| have_items.contains(&i.icon));
    Ok(Pack { items, uuid, version, zip, blocks, textures: written, without_model })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_references_resolve() {
        let t: Map<String, Value> = serde_json::from_str(r##"{"all": "#side", "side": "mod:block/x", "particle": "mod:block/p"}"##).unwrap();
        assert_eq!(face_texture(&t, "up").as_deref(), Some("mod:block/x"));
        assert_eq!(texture_key("mod:block/x"), "ab_mod_block_x");
    }

    #[test]
    fn uuids_are_stable_and_v4() {
        let a = uuid_from("x");
        assert_eq!(a, uuid_from("x"));
        assert_eq!(a[6] >> 4, 4);
    }
}
