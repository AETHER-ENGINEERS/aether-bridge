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

/// One look of a custom block: a model with its rotation.
#[derive(Debug, Clone)]
pub struct Variant {
    /// Geometry identifier: `minecraft:geometry.full_block` or a generated one in the pack.
    pub geometry: String,
    /// Material instance name → texture key. For full blocks the names are faces (and `*`); for
    /// generated geometry they're texture keys the geometry's faces name.
    pub materials: BTreeMap<String, String>,
    /// `opaque`, `alpha_test` or `blend`.
    pub render_method: &'static str,
    /// Java's variant rotation in degrees (x, y).
    pub rotation: (i32, i32),
    /// Collision and selection box in block units 0..16: (min, max).
    pub bounds: ([f32; 3], [f32; 3]),
}

/// One generated custom block.
#[derive(Debug, Clone)]
pub struct CustomBlock {
    /// Java and Bedrock identifier (the same, e.g. `mekanism:block_steel`).
    pub name: String,
    pub variants: Vec<Variant>,
    /// Java state ID → variant index.
    pub states: HashMap<u32, usize>,
    /// Texture key in `terrain_texture.json` per face of the first variant (kept for item icons).
    pub faces: BTreeMap<String, String>,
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
    /// Texture keys that point at Bedrock's own vanilla textures.
    pub vanilla_textures: usize,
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

/// Follow a model's parents, merging textures and noting the render type.
fn resolve_model(jars: &Jars, model: &str) -> (Map<String, Value>, Option<String>) {
    let (t, r, _) = resolve_full(jars, model);
    (t, r)
}

/// Like [`resolve_model`], also returning the first `elements` list in the chain (the shape).
fn resolve_full(jars: &Jars, model: &str) -> (Map<String, Value>, Option<String>, Option<Vec<Value>>) {
    let mut textures = Map::new();
    let mut render_type = None;
    let mut elements = None;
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
        if elements.is_none() {
            elements = j.get("elements").and_then(Value::as_array).cloned();
        }
        current = j.get("parent").and_then(Value::as_str).map(String::from);
    }
    (textures, render_type, elements)
}

/// A blockstate's variants: (property conditions, model, x, y). Multipart: the first part only.
fn variants(bs: &Value) -> Vec<(Vec<(String, String)>, String, i32, i32)> {
    let one = |v: &Value| -> Option<(String, i32, i32)> {
        let v = match v {
            Value::Array(a) => a.first()?,
            o => o,
        };
        Some((v.get("model")?.as_str()?.to_string(), v["x"].as_i64().unwrap_or(0) as i32, v["y"].as_i64().unwrap_or(0) as i32))
    };
    let mut out = Vec::new();
    if let Some(vars) = bs.get("variants").and_then(Value::as_object) {
        for (key, v) in vars {
            let conds = key
                .split(',')
                .filter(|s| !s.is_empty())
                .filter_map(|kv| kv.split_once('=').map(|(a, b)| (a.to_string(), b.to_string())))
                .collect();
            if let Some((m, x, y)) = one(v) {
                out.push((conds, m, x, y));
            }
        }
    } else if let Some(part) = bs.get("multipart").and_then(Value::as_array).and_then(|a| a.first()) {
        if let Some((m, x, y)) = part.get("apply").and_then(one) {
            out.push((Vec::new(), m, x, y));
        }
    }
    out
}

fn f3(v: &Value) -> [f32; 3] {
    let g = |i: usize| v.get(i).and_then(Value::as_f64).unwrap_or(0.0) as f32;
    [g(0), g(1), g(2)]
}

/// Bedrock geometry for a Java model's elements. Bedrock block geometry is centred on x and z and
/// mirrored on x, so a Java box from..to becomes origin (8 − to.x, from.y, from.z − 8). East and
/// west faces swap with the mirror. Returns the geometry JSON and the material names it uses.
fn geometry(id: &str, elements: &[Value], textures: &Map<String, Value>) -> (Value, BTreeMap<String, String>) {
    let mut materials = BTreeMap::new();
    let mut cubes = Vec::new();
    for e in elements {
        let (from, to) = (f3(&e["from"]), f3(&e["to"]));
        let origin = [8.0 - to[0], from[1], from[2] - 8.0];
        let size = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
        let mut uv = Map::new();
        for (java_face, bedrock_face) in [("north", "north"), ("south", "south"), ("east", "west"), ("west", "east"), ("up", "up"), ("down", "down")] {
            let Some(face) = e.get("faces").and_then(|f| f.get(java_face)) else { continue };
            let tex = face.get("texture").and_then(Value::as_str).map(|t| t.trim_start_matches('#').to_string());
            let Some(tex_id) = tex.and_then(|t| lookup(textures, &t).or_else(|| (t.contains(':') || t.contains('/')).then_some(t))) else { continue };
            let key = texture_key(&tex_id);
            materials.insert(key.clone(), key.clone());
            let u = face.get("uv").and_then(Value::as_array).map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect::<Vec<_>>());
            let [u1, v1, u2, v2] = match u.as_deref() {
                Some([a, b, c, d]) => [*a, *b, *c, *d],
                _ => match java_face {
                    "up" | "down" => [from[0], from[2], to[0], to[2]],
                    "north" | "south" => [from[0], 16.0 - to[1], to[0], 16.0 - from[1]],
                    _ => [from[2], 16.0 - to[1], to[2], 16.0 - from[1]],
                },
            };
            uv.insert(bedrock_face.into(), json!({"uv": [u1, v1], "uv_size": [u2 - u1, v2 - v1], "material_instance": key}));
        }
        let mut cube = json!({"origin": origin, "size": size, "uv": uv});
        if let Some(r) = e.get("rotation") {
            let angle = r["angle"].as_f64().unwrap_or(0.0) as f32;
            let o = f3(&r["origin"]);
            let rot = match r["axis"].as_str() {
                Some("x") => [angle, 0.0, 0.0],
                Some("y") => [0.0, -angle, 0.0],
                _ => [0.0, 0.0, -angle],
            };
            cube["rotation"] = json!(rot);
            cube["pivot"] = json!([8.0 - o[0], o[1], o[2] - 8.0]);
        }
        cubes.push(cube);
    }
    let g = json!({
        "format_version": "1.12.0",
        "minecraft:geometry": [{
            "description": {"identifier": id, "texture_width": 16, "texture_height": 16},
            "bones": [{"name": "root", "pivot": [0, 0, 0], "cubes": cubes}],
        }],
    });
    (g, materials)
}

/// The box around every element (0..16), or the full block when there are none.
fn bounds(elements: Option<&[Value]>) -> ([f32; 3], [f32; 3]) {
    let Some(es) = elements.filter(|e| !e.is_empty()) else { return ([0.0; 3], [16.0; 3]) };
    let mut lo = [16.0f32; 3];
    let mut hi = [0.0f32; 3];
    for e in es {
        let (f, t) = (f3(&e["from"]), f3(&e["to"]));
        for i in 0..3 {
            lo[i] = lo[i].min(f[i].min(t[i])).clamp(0.0, 16.0);
            hi[i] = hi[i].max(f[i].max(t[i])).clamp(0.0, 16.0);
        }
    }
    (lo, hi)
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
        // Vanilla templates the mod jars don't hold use these names too: walls (`wall`), panes
        // (`pane`, `edge`), plants (`cross`, `plant`, `crop`), torches, rails, carpets (`wool`).
        "up" => &["up", "top", "end", "all", "side", "wall", "pane", "texture", "wool", "cross", "plant", "crop", "rail", "torch", "particle"],
        "down" => &["down", "bottom", "end", "all", "side", "wall", "pane", "texture", "wool", "cross", "plant", "crop", "rail", "torch", "particle"],
        "north" => &["north", "front", "side", "all", "wall", "pane", "texture", "wool", "cross", "plant", "crop", "rail", "torch", "particle"],
        _ => &[face, "side", "all", "wall", "pane", "texture", "wool", "cross", "plant", "crop", "rail", "torch", "particle"],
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

/// Bedrock's own vanilla textures, by path, for faces that use a vanilla Java texture. From
/// Mojang's Bedrock resource pack `blocks.json` and `textures/terrain_texture.json` (local copies;
/// nothing of Mojang's goes in the generated pack, only the paths, which every client has).
pub struct Vanilla {
    blocks: Value,
    terrain: Map<String, Value>,
}

fn json_with_comments(p: &Path) -> Option<Value> {
    let t = std::fs::read_to_string(p).ok()?;
    let cleaned: String = t.lines().map(|l| match l.find("//") {
        Some(i) if !l[..i].contains('"') || l[..i].matches('"').count() % 2 == 0 => &l[..i],
        _ => l,
    }).collect::<Vec<_>>().join("\n");
    serde_json::from_str(&cleaned).ok()
}

impl Vanilla {
    pub fn load(dir: &Path) -> Option<Vanilla> {
        let blocks = json_with_comments(&dir.join("bedrock-blocks-rp.json"))?;
        let terrain = json_with_comments(&dir.join("terrain_texture.json"))?.get("texture_data")?.as_object()?.clone();
        Some(Vanilla { blocks, terrain })
    }

    fn key_path(&self, key: &str) -> Option<String> {
        let t = &self.terrain.get(key)?["textures"];
        let first = match t {
            Value::Array(a) => a.first()?,
            v => v,
        };
        match first {
            Value::String(s) => Some(s.clone()),
            o => o.get("path")?.as_str().map(String::from),
        }
    }

    /// The Bedrock texture path for a Java vanilla texture such as `minecraft:block/oak_log_top`.
    pub fn path(&self, java_texture: &str) -> Option<String> {
        let (ns, path) = split_id(java_texture);
        if ns != "minecraft" {
            return None;
        }
        let n = path.strip_prefix("block/")?;
        let (base, face) = [("_top", "up"), ("_bottom", "down"), ("_side", "side"), ("_end", "up")]
            .iter()
            .find_map(|(suf, f)| n.strip_suffix(suf).map(|b| (b, *f)))
            .unwrap_or((n, "side"));
        for (block, face) in [(n, "side"), (base, face)] {
            let Some(t) = self.blocks.get(block).map(|b| &b["textures"]) else { continue };
            let key = match t {
                Value::String(s) => Some(s.clone()),
                Value::Object(m) => m.get(face).or_else(|| m.get("side")).or_else(|| m.values().next()).and_then(Value::as_str).map(String::from),
                _ => None,
            };
            if let Some(p) = key.and_then(|k| self.key_path(&k)) {
                return Some(p);
            }
        }
        self.key_path(n)
    }
}

/// A mod block to generate: its Java name and every Java state (ID and properties).
pub struct ModBlock {
    pub name: String,
    pub states: Vec<(u32, Map<String, Value>)>,
}

pub fn generate(mods_dir: &Path, mod_blocks: &[ModBlock], mod_items: &[String], pack_name: &str, vanilla: Option<&Vanilla>) -> std::io::Result<Pack> {
    let jars = Jars::open(mods_dir)?;
    let mut textures: BTreeMap<String, String> = BTreeMap::new(); // key → texture id (ns:block/x)
    let mut geometries: BTreeMap<String, Value> = BTreeMap::new(); // file name → geometry JSON
    let mut blocks = Vec::new();
    let mut without_model = Vec::new();
    for mb in mod_blocks {
        let name = &mb.name;
        let (ns, path) = split_id(name);
        let Some(bs) = jars.json(&format!("assets/{ns}/blockstates/{path}.json")) else {
            without_model.push(name.clone());
            continue;
        };
        let vars = variants(&bs);
        if vars.is_empty() {
            without_model.push(name.clone());
            continue;
        }
        // Distinct looks (model + rotation), and which one each Java state wears.
        let mut looks: Vec<(String, i32, i32)> = Vec::new();
        let mut states = HashMap::new();
        for (id, props) in &mb.states {
            let hit = vars.iter().find(|(conds, ..)| conds.iter().all(|(k, v)| props.get(k).and_then(Value::as_str) == Some(v.as_str()))).unwrap_or(&vars[0]);
            let look = (hit.1.clone(), hit.2, hit.3);
            let i = looks.iter().position(|l| *l == look).unwrap_or_else(|| {
                looks.push(look);
                looks.len() - 1
            });
            states.insert(*id, i);
        }
        let mut variants_out = Vec::new();
        let mut first_faces = BTreeMap::new();
        for (vi, (model, x, y)) in looks.iter().enumerate() {
            let (tex, render_type, elements) = resolve_full(&jars, model);
            let render_method = match render_type.as_deref() {
                Some(r) if r.ends_with("translucent") => "blend",
                Some(r) if r.contains("cutout") => "alpha_test",
                _ => "opaque",
            };
            let mut faces = BTreeMap::new();
            for f in FACES {
                if let Some(t) = face_texture(&tex, f) {
                    let key = texture_key(&t);
                    textures.insert(key.clone(), t);
                    faces.insert(f.to_string(), key);
                }
            }
            let full = elements.as_ref().map(|e| {
                e.len() == 1 && f3(&e[0]["from"]) == [0.0; 3] && f3(&e[0]["to"]) == [16.0; 3] && e[0].get("rotation").is_none()
            });
            let (geometry_id, materials) = match (&elements, full) {
                (Some(es), Some(false)) if !es.is_empty() => {
                    let gid = format!("geometry.{}", texture_key(&format!("{name}_{vi}")));
                    let (g, mats) = geometry(&gid, es, &tex);
                    for e in es {
                        for f in e.get("faces").and_then(Value::as_object).into_iter().flat_map(|m| m.values()) {
                            if let Some(t) = f.get("texture").and_then(Value::as_str) {
                                let t = t.trim_start_matches('#');
                                if let Some(id) = lookup(&tex, t).or_else(|| (t.contains(':') || t.contains('/')).then(|| t.to_string())) {
                                    textures.insert(texture_key(&id), id);
                                }
                            }
                        }
                    }
                    geometries.insert(format!("{}.geo.json", texture_key(&format!("{name}_{vi}"))), g);
                    (gid, mats)
                }
                _ => {
                    let mut m = BTreeMap::new();
                    if let Some(any) = faces.get("north").or_else(|| faces.values().next()) {
                        m.insert("*".to_string(), any.clone());
                    }
                    for (f, k) in &faces {
                        if Some(k) != m.get("*") {
                            m.insert(f.clone(), k.clone());
                        }
                    }
                    ("minecraft:geometry.full_block".to_string(), m)
                }
            };
            if vi == 0 {
                first_faces = faces.clone();
            }
            if materials.is_empty() {
                continue;
            }
            variants_out.push(Variant {
                geometry: geometry_id,
                materials,
                render_method,
                rotation: (*x, *y),
                bounds: bounds(elements.as_deref()),
            });
        }
        if variants_out.len() != looks.len() || first_faces.is_empty() {
            without_model.push(name.clone());
            continue;
        }
        blocks.push(CustomBlock { name: name.clone(), variants: variants_out, states, faces: first_faces });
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
    let mut vanilla_faces = 0;
    for (key, tid) in &textures {
        let (ns, path) = split_id(tid);
        let Some(png) = jars.read(&format!("assets/{ns}/textures/{path}.png")) else {
            // A vanilla texture: point at Bedrock's own copy instead.
            if let Some(p) = vanilla.and_then(|v| v.path(tid)) {
                terrain.insert(key.clone(), json!({"textures": p}));
                vanilla_faces += 1;
            }
            continue;
        };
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
    for (file, g) in &geometries {
        zip.start_file(format!("models/blocks/{file}"), opts).map_err(std::io::Error::other)?;
        zip.write_all(serde_json::to_string(g).unwrap().as_bytes())?;
    }
    for (file, v) in [("manifest.json", &manifest), ("textures/terrain_texture.json", &terrain), ("textures/item_texture.json", &item_atlas)] {
        zip.start_file(file, opts).map_err(std::io::Error::other)?;
        zip.write_all(serde_json::to_string_pretty(v).unwrap().as_bytes())?;
    }
    let zip = zip.finish().map_err(std::io::Error::other)?.into_inner();
    // Drop faces whose texture file was missing.
    let have: std::collections::HashSet<String> = terrain["texture_data"].as_object().unwrap().keys().cloned().collect();
    for b in &mut blocks {
        b.faces.retain(|_, k| have.contains(k));
        for v in &mut b.variants {
            v.materials.retain(|_, k| have.contains(k));
        }
    }
    blocks.retain(|b| !b.faces.is_empty() && b.variants.iter().all(|v| !v.materials.is_empty()));
    let have_items: std::collections::HashSet<String> = item_atlas["texture_data"].as_object().unwrap().keys().cloned().collect();
    items.retain(|i| have_items.contains(&i.icon));
    Ok(Pack { items, uuid, version, zip, blocks, textures: written, vanilla_textures: vanilla_faces, without_model })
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
