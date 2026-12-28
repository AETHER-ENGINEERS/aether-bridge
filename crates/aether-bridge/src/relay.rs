//! Bridge mode: one player's play traffic between the Java server and the Bedrock client.
//!
//! Java → Bedrock: chunks (block states through the [`BlockTable`]), block updates, teleports,
//! system chat, disconnects. Bedrock → Java: movement (PlayerAuthInput) and commands.

use crate::java::{JavaConfig, JavaEvent, JavaOut, nbt_text};
use crate::session::{Session, level_chunk};
use ab_bedrock::batch::Packet;
use ab_bedrock::world::{self, Section};
use ab_translate::blocks::BlockTable;
use ab_wire::{Reader, Writer};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::{Duration, Instant};

/// Everything shared by all players in bridge mode.
pub struct Bridge {
    pub java: JavaConfig,
    pub blocks: BlockTable,
    pub block_states: usize,
    pub biomes: usize,
    /// Dimension type registry ID → (name, min y, height).
    pub dims: HashMap<i32, (String, i32, i32)>,
    /// Keys that verify Xbox Live sign-ins.
    pub keys: crate::auth::Keys,
    pub entities: crate::entities::EntityTable,
    pub items: ab_translate::items::ItemTable,
    pub biome_table: ab_translate::biomes::BiomeTable,
    /// Registry ID of `minecraft:custom_data`, the one component the companion sends bridge players.
    pub custom_data_type: i32,
    /// The pack and custom blocks generated from the server's mods (`AB_MODS_DIR`).
    pub generated: Option<crate::custom::Generated>,
    /// Java menu type ID → name.
    pub menus: Vec<String>,
    pub sounds: crate::sounds::SoundTable,
    /// The CraftingData packet, built once.
    pub crafting: Value,
    pub dimensions: crate::dimensions::Dimensions,
}

impl Bridge {
    /// Read the companion's export folder and Mojang's Bedrock block metadata.
    pub fn load(java: JavaConfig, export: &Path, bedrock_blocks: &Path) -> Result<Bridge, String> {
        let mut blocks = BlockTable::build(&export.join("blockstates.json"), bedrock_blocks).map_err(|e| format!("{e:?}"))?;
        let mut items = ab_translate::items::ItemTable::build(&export.join("items.json"), &bedrock_blocks.with_file_name("mojang-items.json"))?;
        // Mod blocks: generate Bedrock blocks from the server's mod jars, when we can see them.
        let generated = match std::env::var("AB_MODS_DIR") {
            Ok(dir) => {
                let mut names: Vec<ab_packgen::ModBlock> = blocks
                    .stand_in_states
                    .iter()
                    .map(|(n, s)| ab_packgen::ModBlock { name: n.clone(), states: s.clone() })
                    .collect();
                names.sort_by(|a, b| a.name.cmp(&b.name));
                let mut item_names = items.missing.clone();
                item_names.sort();
                let vanilla = bedrock_blocks.parent().and_then(ab_packgen::Vanilla::load);
                if vanilla.is_none() {
                    eprintln!("No Bedrock bedrock-blocks-rp.json / terrain_texture.json next to the block list: faces with vanilla textures stay blank.");
                }
                let pack = ab_packgen::generate(dir.as_ref(), &names, &item_names, "Aether Bridge content", vanilla.as_ref())
                    .map_err(|e| format!("generating the pack: {e}"))?;
                eprintln!("Vanilla textures used through Bedrock's own copies: {}.", pack.vanilla_textures);
                let mut moved = 0;
                let mut variants = 0;
                for b in &pack.blocks {
                    let n = b.variants.len();
                    variants += n;
                    moved += blocks.take_over(&b.name, &|state| crate::custom::variant_hash(&b.name, b.states.get(&state).copied().unwrap_or(0), n));
                }
                eprintln!("Generated block looks: {variants} (model and rotation pairs).");
                let missing_ids = items.missing_ids.clone();
                let mut custom_items = 0;
                for (i, it) in pack.items.iter().enumerate() {
                    let id = crate::custom::FIRST_ITEM_ID + i as i16;
                    if items.add_custom(&missing_ids, &it.name, id, crate::custom::item_definition(it, id).to_network()) {
                        custom_items += 1;
                    }
                }
                eprintln!("Generated items: {custom_items} with icons.");
                eprintln!(
                    "Generated pack: {} custom blocks ({moved} Java states), {} textures, {} KiB; {} mod blocks without a model.",
                    pack.blocks.len(),
                    pack.textures,
                    pack.zip.len() / 1024,
                    pack.without_model.len()
                );
                if let Ok(out) = std::env::var("AB_OUT_DIR") {
                    let _ = std::fs::create_dir_all(&out);
                    let _ = std::fs::write(std::path::Path::new(&out).join("aether-bridge-content.mcpack"), &pack.zip);
                    let made: Vec<&str> = pack.blocks.iter().map(|b| b.name.as_str()).collect();
                    let _ = std::fs::write(std::path::Path::new(&out).join("generated-blocks.txt"), made.join("\n"));
                    let _ = std::fs::write(std::path::Path::new(&out).join("blocks-without-model.txt"), pack.without_model.join("\n"));
                }
                Some(crate::custom::Generated::new(pack))
            }
            Err(_) => None,
        };
        let read = |f: &str| -> Result<Value, String> {
            let t = std::fs::read_to_string(export.join(f)).map_err(|e| format!("{f}: {e}"))?;
            serde_json::from_str(&t).map_err(|e| format!("{f}: {e}"))
        };
        let biomes = read("biomes.json")?.as_array().map(Vec::len).unwrap_or(64);
        let mut dims = HashMap::new();
        for d in read("dimension_types.json")?.as_array().into_iter().flatten() {
            dims.insert(
                d["id"].as_i64().unwrap_or(-1) as i32,
                (d["name"].as_str().unwrap_or("").to_string(), d["min_y"].as_i64().unwrap_or(-64) as i32, d["height"].as_i64().unwrap_or(384) as i32),
            );
        }
        let block_states = blocks.ids.len();
        // Mojang's Bedrock entity list sits next to the block list.
        let entities = crate::entities::EntityTable::build(&export.join("entity_types.json"), &bedrock_blocks.with_file_name("mojang-entities.json"))?;
        let custom_data_type = read("data_component_types.json")?
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["name"] == "minecraft:custom_data")
            .and_then(|c| c["id"].as_i64())
            .ok_or("the export has no minecraft:custom_data component type: update the companion")? as i32;
        let biome_table = ab_translate::biomes::BiomeTable::build(&export.join("biomes.json"), &bedrock_blocks.with_file_name("mojang-biomes.json"))?;
        let dimensions = crate::dimensions::Dimensions::load(&read("levels.json").unwrap_or(Value::Null));
        eprintln!(
            "Dimensions: {} Java levels, {} as Bedrock custom dimensions.",
            dimensions.levels.len(),
            dimensions.levels.iter().filter(|l| l.custom).count()
        );
        let (crafting, n) = crate::recipes::crafting_data(&read("crafting_recipes.json").unwrap_or(Value::Null), &items);
        eprintln!("Crafting: {n} recipes for Bedrock's grids.");
        let docs = std::env::var("AB_PROTOCOL_DOCS").unwrap_or_default();
        let sounds = crate::sounds::SoundTable::load(export, docs.as_ref());
        let mut menus = Vec::new();
        for m in read("menu_types.json").unwrap_or(Value::Null).as_array().into_iter().flatten() {
            let (Some(id), Some(n)) = (m["id"].as_u64(), m["name"].as_str()) else { continue };
            if menus.len() <= id as usize {
                menus.resize(id as usize + 1, String::new());
            }
            menus[id as usize] = n.to_string();
        }
        Ok(Bridge { java, blocks, block_states, biomes, dims, keys: crate::auth::Keys::load(), entities, items, biome_table, custom_data_type, generated, menus, sounds, crafting, dimensions })
    }
}

pub struct SpawnInfo {
    pub pos: (f64, f64, f64),
    pub yaw: f32,
    pub pitch: f32,
    pub game_type: &'static str,
    pub dimension: i32,
}

pub struct Relay {
    b: Arc<Bridge>,
    out: JavaOut,
    rx: Receiver<JavaEvent>,
    held: Vec<(String, Vec<u8>)>,
    min_y: i32,
    sections: usize,
    bedrock_dim: i32,
    spawned: bool,
    view: i32,
    last_move: Instant,
    on_ground: bool,
    ents: crate::entities::Entities,
    inv: crate::inventory::Inventory,
    /// Java's block-change sequence (acknowledged by the server).
    sequence: i32,
    /// The Java level the player is in.
    level: String,
    debug_counts: std::collections::BTreeMap<String, usize>,
    debug_at: Instant,
    /// Sections the Bedrock dimension keeps (all of a custom one).
    keep_sections: usize,
    containers: crate::containers::Containers,
    /// Each loaded Java chunk as sent, and blocks changed since, so a fake block can be put back.
    chunks: HashMap<(i32, i32), Vec<u8>>,
    changed: HashMap<(i32, i32, i32), u32>,
    feet: (i32, i32, i32),
    auth_input_warned: bool,
}

fn game_type(mode: u8) -> &'static str {
    match mode {
        1 => "Creative",
        2 => "Adventure",
        3 => "Spectator",
        _ => "Survival",
    }
}

fn bedrock_dimension(name: &str) -> i32 {
    match name {
        "minecraft:the_nether" => 1,
        "minecraft:the_end" => 2,
        _ => 0,
    }
}

impl Relay {
    pub fn new(b: Arc<Bridge>, out: JavaOut, rx: Receiver<JavaEvent>) -> Relay {
        let containers_for = |b: &Arc<Bridge>| {
            let (b1, b2) = (b.clone(), b.clone());
            crate::containers::Containers::new(
                Box::new(move |id| b1.items.registry.iter().find(|i| i.id == id).map(|i| i.name.clone()).unwrap_or_else(|| "minecraft:air".into())),
                Box::new(move |j| b2.items.get(j)),
            )
        };
        let containers = containers_for(&b);
        Relay {
            inv: crate::inventory::Inventory::new(b.custom_data_type),
            ents: crate::entities::Entities::new(b.clone()),
            b,
            out,
            rx,
            held: Vec::new(),
            min_y: -64,
            sections: 24,
            bedrock_dim: 0,
            spawned: false,
            view: 8,
            last_move: Instant::now(),
            on_ground: true,
            sequence: 0,
            level: String::new(),
            debug_counts: Default::default(),
            debug_at: Instant::now(),
            keep_sections: 24,
            containers,
            chunks: HashMap::new(),
            changed: HashMap::new(),
            feet: (0, 0, 0),
            auth_input_warned: false,
        }
    }

    /// Wait for the Java `login` and first `player_position`, holding everything else for later.
    pub fn wait_for_spawn_info(&mut self, limit: Duration) -> Option<SpawnInfo> {
        let end = Instant::now() + limit;
        let (mut game, mut dim, mut pos) = (None, 0, None);
        while Instant::now() < end {
            let ev = match self.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(e) => e,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return None,
            };
            match ev {
                JavaEvent::Closed(reason) => {
                    eprintln!("Java server closed the connection: {reason}");
                    return None;
                }
                JavaEvent::Play(name, p) => match name.as_str() {
                    "login" => {
                        if let Some((mode, d)) = self.read_login(&p) {
                            game = Some(mode);
                            dim = d;
                        }
                    }
                    "player_position" => {
                        let mut r = Reader::new(&p);
                        let f = |r: &mut Reader| r.bytes(8).map(|b| f64::from_be_bytes(b.try_into().unwrap())).unwrap_or(0.0);
                        let (x, y, z) = (f(&mut r), f(&mut r), f(&mut r));
                        let g = |r: &mut Reader| r.bytes(4).map(|b| f32::from_be_bytes(b.try_into().unwrap())).unwrap_or(0.0);
                        let (yaw, pitch) = (g(&mut r), g(&mut r));
                        let _flags = r.u8();
                        let id = r.java_varint().unwrap_or(0);
                        self.confirm_teleport(id, (x, y, z), yaw, pitch);
                        pos = Some(((x, y, z), yaw, pitch));
                    }
                    _ => self.held.push((name, p)),
                },
            }
            if let (Some(mode), Some((p, yaw, pitch))) = (game, pos) {
                return Some(SpawnInfo { pos: p, yaw, pitch, game_type: game_type(mode), dimension: dim });
            }
        }
        None
    }

    /// Read `login` (1.21.1): returns (game mode, Bedrock dimension) and sets the section layout.
    fn read_login(&mut self, p: &[u8]) -> Option<(u8, i32)> {
        let mut r = Reader::new(p);
        r.bytes(4).ok()?; // entity id
        r.u8().ok()?; // hardcore
        let n = r.java_varint().ok()?;
        for _ in 0..n {
            r.java_string().ok()?;
        }
        r.java_varint().ok()?; // max players
        self.view = r.java_varint().ok()?.clamp(2, 32);
        r.java_varint().ok()?; // simulation distance
        r.bytes(3).ok()?; // reduced debug, respawn screen, limited crafting
        let dim_type = r.java_varint().ok()?;
        let dim_name = r.java_string().ok()?.to_string();
        r.bytes(8).ok()?; // hashed seed
        let mode = r.u8().ok()?;
        self.enter_level(dim_type, &dim_name);
        self.level = dim_name;
        Some((mode, self.bedrock_dim))
    }

    /// Set the section layout and Bedrock dimension for a Java level.
    fn enter_level(&mut self, dim_type: i32, dim_name: &str) {
        let (min_y, height) = self.b.dims.get(&dim_type).map(|d| (d.1, d.2)).unwrap_or((-64, 384));
        self.min_y = min_y;
        self.sections = (height / 16).max(1) as usize;
        match self.b.dimensions.by_name(dim_name) {
            Some(l) => {
                self.bedrock_dim = l.bedrock;
                self.keep_sections = self.b.dimensions.bedrock_sections(l);
            }
            None => {
                self.bedrock_dim = bedrock_dimension(dim_name);
                self.keep_sections = match self.bedrock_dim {
                    1 => 8,
                    2 => 16,
                    _ => 24,
                };
            }
        }
    }

    fn confirm_teleport(&self, id: i32, pos: (f64, f64, f64), yaw: f32, pitch: f32) {
        let mut w = Writer::new();
        w.java_varint(id);
        self.out.send("accept_teleportation", &w.into_inner());
        self.send_move(pos, yaw, pitch, true);
    }

    fn send_move(&self, pos: (f64, f64, f64), yaw: f32, pitch: f32, on_ground: bool) {
        let mut w = Writer::new();
        for v in [pos.0, pos.1, pos.2] {
            w.bytes(&v.to_be_bytes());
        }
        w.bytes(&yaw.to_be_bytes());
        w.bytes(&pitch.to_be_bytes());
        w.u8(on_ground as u8);
        self.out.send("move_player_pos_rot", &w.into_inner());
    }

    /// Handle what Java sent since the last call. Returns false when the Java side is gone.
    pub fn pump(&mut self, ss: &mut Session) -> bool {
        for (name, p) in std::mem::take(&mut self.held) {
            self.from_java(ss, &name, &p);
        }
        for _ in 0..256 {
            match self.rx.try_recv() {
                Ok(JavaEvent::Play(name, p)) => self.from_java(ss, &name, &p),
                Ok(JavaEvent::Closed(reason)) => {
                    eprintln!("{}: Java side closed: {reason}", ss.who);
                    ss.disconnect(&reason);
                    return false;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return false,
            }
        }
        true
    }

    fn from_java(&mut self, ss: &mut Session, name: &str, p: &[u8]) {
        if std::env::var("AB_DEBUG").is_ok() {
            *self.debug_counts.entry(name.to_string()).or_insert(0) += 1;
            if self.debug_at.elapsed() > Duration::from_secs(5) {
                eprintln!("{}: Java packets in the last 5 s: {:?}", ss.who, self.debug_counts);
                self.debug_counts.clear();
                self.debug_at = Instant::now();
            }
        }
        match name {
            "level_chunk_with_light" => {
                if p.len() >= 8 {
                    let x = i32::from_be_bytes(p[0..4].try_into().unwrap());
                    let z = i32::from_be_bytes(p[4..8].try_into().unwrap());
                    self.chunks.insert((x, z), p.to_vec());
                    self.changed.retain(|k, _| (k.0 >> 4, k.2 >> 4) != (x, z));
                }
                self.chunk(ss, p)
            }
            "forget_level_chunk" => {
                if p.len() >= 8 {
                    let z = i32::from_be_bytes(p[0..4].try_into().unwrap());
                    let x = i32::from_be_bytes(p[4..8].try_into().unwrap());
                    self.chunks.remove(&(x, z));
                    self.changed.retain(|k, _| (k.0 >> 4, k.2 >> 4) != (x, z));
                }
            }
            "chunk_batch_finished" if !self.spawned => {
                self.spawned = true;
                ss.send(&[("PlayStatus", json!({"Status": "PlayerSpawn"}))]);
            }
            "set_chunk_cache_center" => {
                let mut r = Reader::new(p);
                let (cx, cz) = (r.java_varint().unwrap_or(0), r.java_varint().unwrap_or(0));
                ss.send(&[(
                    "NetworkChunkPublisherUpdate",
                    json!({"New position for view": {"X": cx * 16 + 8, "Y": 0, "Z": cz * 16 + 8}, "New radius for view": self.view * 16}),
                )]);
            }
            "block_update" => {
                let mut r = Reader::new(p);
                let Ok(b) = r.bytes(8) else { return };
                let packed = i64::from_be_bytes(b.try_into().unwrap());
                let state = r.java_varint().unwrap_or(0) as u32;
                let (x, y, z) = ((packed >> 38) as i32, (packed << 52 >> 52) as i32, (packed << 26 >> 38) as i32);
                self.update_block(ss, x, y, z, state);
            }
            "section_blocks_update" => {
                let mut r = Reader::new(p);
                let Ok(b) = r.bytes(8) else { return };
                let sp = i64::from_be_bytes(b.try_into().unwrap());
                let (sx, sy, sz) = ((sp >> 42) as i32, (sp << 44 >> 44) as i32, (sp << 22 >> 42) as i32);
                let n = r.java_varint().unwrap_or(0);
                for _ in 0..n {
                    let Ok(e) = r.java_varlong() else { break };
                    let state = (e >> 12) as u32;
                    let (lx, lz, ly) = (((e >> 8) & 15) as i32, ((e >> 4) & 15) as i32, (e & 15) as i32);
                    self.update_block(ss, sx * 16 + lx, sy * 16 + ly, sz * 16 + lz, state);
                }
            }
            "player_position" => {
                let mut r = Reader::new(p);
                let f = |r: &mut Reader| r.bytes(8).map(|b| f64::from_be_bytes(b.try_into().unwrap())).unwrap_or(0.0);
                let (x, y, z) = (f(&mut r), f(&mut r), f(&mut r));
                let g = |r: &mut Reader| r.bytes(4).map(|b| f32::from_be_bytes(b.try_into().unwrap())).unwrap_or(0.0);
                let (yaw, pitch) = (g(&mut r), g(&mut r));
                let _flags = r.u8();
                let id = r.java_varint().unwrap_or(0);
                self.confirm_teleport(id, (x, y, z), yaw, pitch);
                ss.send(&[(
                    "MovePlayer",
                    json!({
                        "Player Runtime ID": {"Actor Runtime ID": 1},
                        "Position": {"X": x, "Y": y + 1.62, "Z": z},
                        "Rotation": {"X": pitch, "Y": yaw},
                        "Y-Head Rotation": yaw,
                        "Position Mode": 1, // reset
                        "On Ground": false,
                        "Riding Runtime ID": {"Actor Runtime ID": 0},
                        "Teleport Data": null,
                        "Tick": {"Input tick": 0},
                    }),
                )]);
            }
            "player_chat" => {
                if let Some((name, text)) = player_chat(p) {
                    ss.send(&[("Text", json!({"Localize?": false, "Body": {"variant": 1, "value": {"Message Type": "chat", "Player Name": name, "Message": text}}}))]);
                }
            }
            "disguised_chat" => {
                let mut r = Reader::new(p);
                let start = r.position();
                let _ = ab_java::chunk::skip_network_nbt(&mut r);
                let text = nbt_text(&p[start..r.position()]);
                let _ = r.java_varint();
                let ns = r.position();
                let _ = ab_java::chunk::skip_network_nbt(&mut r);
                let name = nbt_text(&p[ns..r.position()]);
                ss.send(&[("Text", json!({"Localize?": false, "Body": {"variant": 1, "value": {"Message Type": "chat", "Player Name": name, "Message": text}}}))]);
            }
            "respawn" => {
                let mut r = Reader::new(p);
                let dim_type = r.java_varint().unwrap_or(0);
                let dim_name = r.java_string().unwrap_or("").to_string();
                let before = self.bedrock_dim;
                let level_before = self.level.clone();
                self.enter_level(dim_type, &dim_name);
                self.level = dim_name.clone();
                if before != self.bedrock_dim || level_before != dim_name {
                    // A new world: Bedrock changes dimension and waits for its chunks.
                    self.chunks.clear();
                    self.changed.clear();
                    self.ents.clear(ss);
                    self.spawned = false;
                    let (x, y, z) = self.feet;
                    ss.send(&[(
                        "ChangeDimension",
                        json!({"Dimension ID": {"value": self.bedrock_dim}, "Position": {"X": x as f32 + 0.5, "Y": y as f32 + 1.62, "Z": z as f32 + 0.5}, "Respawn": false}),
                    )]);
                    eprintln!("{}: to {dim_name} (Bedrock dimension {}).", ss.who, self.bedrock_dim);
                }
            }
            "system_chat" => {
                let overlay = p.last().copied().unwrap_or(0) == 1;
                let text = nbt_text(&p[..p.len().saturating_sub(1)]);
                let kind = if overlay { "tip" } else { "raw" };
                ss.send(&[("Text", json!({"Localize?": false, "Body": {"variant": 0, "value": {"Message Type": kind, "Message": text}}}))]);
            }
            "game_event" => {
                // 3 = change game mode.
                if p.first() == Some(&3) && p.len() >= 5 {
                    let mode = f32::from_be_bytes(p[1..5].try_into().unwrap()) as u8;
                    ss.send(&[("SetPlayerGameType", json!({"Player Game Type": game_type(mode)}))]);
                }
            }
            "set_time" => {
                if p.len() >= 16 {
                    let time = i64::from_be_bytes(p[8..16].try_into().unwrap());
                    ss.send(&[("SetTime", json!({"Time": (time.rem_euclid(24000)) as i32}))]);
                }
            }
            _ => {
                let b = self.b.clone();
                {
                    let ents = &self.ents;
                    let entity_pos = |id: i32| ents.pos(id);
                    let mob = |n: &str| b.entities.by_name.get(n).cloned();
                    let block = |n: &str| -> Option<i32> {
                        match n.strip_prefix("#state:") {
                            Some(s) => s.parse::<u32>().ok().map(|s| b.blocks.get(s)),
                            None => b.blocks.first_state.get(n).map(|&s| b.blocks.get(s)),
                        }
                    };
                    if crate::sounds::Sounds::handle(ss, &b.sounds, name, p, &entity_pos, &mob, &block) {
                        return;
                    }
                }
                let menus = |id: i32| b.menus.get(id.max(0) as usize).cloned().unwrap_or_default();
                let cd = b.custom_data_type;
                let items = &b.items;
                let mut read_slot = |buf: &[u8], r: &mut Reader| -> Option<(i16, i32)> {
                    ab_java::slot::read(buf, r, cd).ok().map(|s| if s.count > 0 { (items.get(s.item), s.count) } else { (0, 0) })
                };
                let (chunks, changed, blocks, sections, min_y) = (&self.chunks, &self.changed, &b.blocks, self.sections, self.min_y);
                let bs = b.block_states;
                let biomes = b.biomes;
                let restore = |pos: (i32, i32, i32)| -> i32 {
                    if let Some(&s) = changed.get(&pos) {
                        return blocks.get(s);
                    }
                    let Some(raw) = chunks.get(&(pos.0 >> 4, pos.2 >> 4)) else { return blocks.air };
                    let Ok(col) = ab_java::chunk::parse(raw, sections, bs, biomes) else { return blocks.air };
                    let si = ((pos.1 - min_y) >> 4) as usize;
                    let Some(sec) = col.sections.get(si) else { return blocks.air };
                    let (x, y, z) = ((pos.0 & 15) as usize, ((pos.1 - min_y) & 15) as usize, (pos.2 & 15) as usize);
                    blocks.get(sec.states[(y << 8) | (z << 4) | x])
                };
                if self.containers.from_java(ss, name, p, &menus, &mut read_slot, self.feet, &restore) {
                    return;
                }
                if !self.inv.handle(ss, &b.items, name, p) {
                    self.ents.handle(ss, &b.entities, name, p);
                }
            }
        }
    }

    fn update_block(&mut self, ss: &mut Session, x: i32, y: i32, z: i32, state: u32) {
        self.changed.insert((x, y, z), state);
        let id = self.b.blocks.get(state) as u32;
        ss.send(&[("UpdateBlock", json!({"Block Position": {"X": x, "Y": y, "Z": z}, "Block Runtime ID": id, "Flags": 3, "Layer": 0}))]);
    }

    fn chunk(&mut self, ss: &mut Session, p: &[u8]) {
        let col = match ab_java::chunk::parse(p, self.sections, self.b.block_states, self.b.biomes) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{}: unreadable chunk: {e:?}", ss.who);
                return;
            }
        };
        // Bedrock's Nether is 0..128 and its End 0..256; the Overworld matches Java's -64..320;
        // a custom dimension keeps every section.
        let keep = self.keep_sections.min(col.sections.len());
        let used = col.sections[..keep].iter().rposition(|s| s.block_count > 0 || s.states.iter().any(|&x| x != 0)).map(|i| i + 1).unwrap_or(0);
        let mut sections = Vec::with_capacity(used);
        for s in &col.sections[..used] {
            let mut sec = Section::filled(self.b.blocks.air);
            let mut cache: HashMap<u32, i32> = HashMap::new();
            for (i, &st) in s.states.iter().enumerate() {
                let id = *cache.entry(st).or_insert_with(|| self.b.blocks.get(st));
                let (x, z, y) = (i & 15, (i >> 4) & 15, i >> 8);
                if id != self.b.blocks.air {
                    sec.set(x, y, z, id);
                }
            }
            sections.push(sec);
        }
        let biomes: Vec<Vec<i32>> =
            col.sections[..keep].iter().map(|s| s.biomes.iter().map(|&b| self.b.biome_table.get(b)).collect()).collect();
        let first = if self.bedrock_dim >= 10 { self.min_y.max(-512) } else { self.min_y.max(-64) } >> 4;
        let payload = world::chunk_payload_biomes(&sections, first, &biomes, self.b.biome_table.plains, self.bedrock_sections());
        let pk = Packet { id: ss.s.id("LevelChunk").unwrap(), payload: level_chunk(col.x, col.z, self.bedrock_dim, sections.len() as u32, &payload) };
        ss.send_raw(vec![pk]);
    }

    fn bedrock_sections(&self) -> usize {
        self.keep_sections
    }

    /// Bedrock → Java. Returns true when the packet was handled here.
    pub fn from_bedrock(&mut self, ss: &mut Session, name: &str, p: &[u8]) -> bool {
        match name {
            "PlayerAuthInput" => {
                // Rotation (pitch, yaw) and position (eye height) lead the packet.
                if p.len() < 20 {
                    return true;
                }
                let f = |i: usize| f32::from_le_bytes(p[i..i + 4].try_into().unwrap());
                let (pitch, yaw, x, y, z) = (f(0), f(4), f(8), f(12), f(16));
                self.feet = (x.floor() as i32, (y - 1.62).floor() as i32, z.floor() as i32);
                if self.spawned && self.last_move.elapsed() >= Duration::from_millis(45) {
                    self.last_move = Instant::now();
                    self.send_move((x as f64, y as f64 - 1.62, z as f64), yaw, pitch, self.on_ground);
                }
                match ss.s.decode("PlayerAuthInput", p) {
                    Ok(v) => self.actions(&v, yaw, pitch),
                    Err(e) if !self.auth_input_warned => {
                        self.auth_input_warned = true;
                        eprintln!("{}: can't read PlayerAuthInput past movement ({e}); breaking and placing won't reach the server.", ss.who);
                    }
                    Err(_) => {}
                }
                true
            }
            "ItemStackRequest" => {
                self.containers.requests(ss, &self.out, p);
                true
            }
            "ContainerClose" => {
                let b = self.b.clone();
                let (chunks, changed, blocks, sections, min_y, bs, biomes) = (&self.chunks, &self.changed, &b.blocks, self.sections, self.min_y, b.block_states, b.biomes);
                let restore = |pos: (i32, i32, i32)| -> i32 {
                    if let Some(&s) = changed.get(&pos) {
                        return blocks.get(s);
                    }
                    let Some(raw) = chunks.get(&(pos.0 >> 4, pos.2 >> 4)) else { return blocks.air };
                    let Ok(col) = ab_java::chunk::parse(raw, sections, bs, biomes) else { return blocks.air };
                    let Some(sec) = col.sections.get(((pos.1 - min_y) >> 4) as usize) else { return blocks.air };
                    let (x, y, z) = ((pos.0 & 15) as usize, ((pos.1 - min_y) & 15) as usize, (pos.2 & 15) as usize);
                    blocks.get(sec.states[(y << 8) | (z << 4) | x])
                };
                self.containers.closed_by_player(ss, &self.out, &restore);
                true
            }
            "InventoryTransaction" => {
                // Attacking or using an entity: transaction variant 3 (item use on actor).
                let Ok(v) = ss.s.decode("InventoryTransaction", p) else { return true };
                if v["Transaction"]["variant"] != 3 {
                    return true;
                }
                let t = &v["Transaction"]["value"];
                let runtime = t["Runtime Id"]["Actor Runtime ID"].as_u64().unwrap_or(0);
                let Some(java_id) = runtime.checked_sub(100).map(|x| x as u32 as i32) else { return true };
                self.containers.last_entity = Some(runtime);
                let mut w = Writer::new();
                w.java_varint(java_id);
                match t["Action Type"].as_str().unwrap_or("") {
                    "Attack" => w.java_varint(1),
                    _ => {
                        w.java_varint(0); // interact
                        w.java_varint(0); // main hand
                    }
                }
                w.u8(0); // not sneaking
                self.out.send("interact", &w.into_inner());
                true
            }
            "Animate" => {
                let mut w = Writer::new();
                w.java_varint(0);
                self.out.send("swing", &w.into_inner());
                true
            }
            "Text" => {
                let v = ss.s.decode("Text", p).unwrap_or(Value::Null);
                let msg = v.pointer("/Body/value/Message").and_then(Value::as_str).unwrap_or("").to_string();
                if let Some(cmd) = msg.strip_prefix('/') {
                    let mut w = Writer::new();
                    w.java_string(cmd);
                    self.out.send("chat_command", &w.into_inner());
                } else if !msg.is_empty() {
                    // Unsigned chat (the companion takes it unsigned from bridge players).
                    let mut w = Writer::new();
                    w.java_string(&msg.chars().take(256).collect::<String>());
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0);
                    w.bytes(&now.to_be_bytes());
                    w.bytes(&rand::random::<i64>().to_be_bytes());
                    w.u8(0); // no signature
                    w.java_varint(0); // last-seen offset
                    w.bytes(&[0, 0, 0]); // last-seen acknowledgements (20 bits)
                    self.out.send("chat", &w.into_inner());
                }
                true
            }
            "CommandRequest" => {
                let v = ss.s.decode("CommandRequest", p).unwrap_or(Value::Null);
                if let Some(cmd) = v.get("Command").and_then(Value::as_str) {
                    let mut w = Writer::new();
                    w.java_string(cmd.trim_start_matches('/'));
                    self.out.send("chat_command", &w.into_inner());
                }
                true
            }
            "RequestChunkRadius" => {
                ss.send(&[("ChunkRadiusUpdated", json!({"Chunk Radius": self.view}))]);
                true
            }
            "MobEquipment" => {
                // The player picked another hotbar slot.
                let v = ss.s.decode("MobEquipment", p).unwrap_or(Value::Null);
                if let Some(slot) = v["Selected Slot"].as_u64().filter(|&s| s < 9) {
                    self.out.send("set_carried_item", &(slot as i16).to_be_bytes());
                }
                true
            }
            _ => false,
        }
    }
}

/// `player_chat` (1.21.1): sender, index, optional signature, body (message, time, salt, previous
/// signatures), optional unsigned content, filter, chat type, sender name, optional target. Returns
/// (sender name, text), preferring the unsigned content when the server sent one.
fn player_chat(p: &[u8]) -> Option<(String, String)> {
    let mut r = Reader::new(p);
    r.bytes(16).ok()?;
    r.java_varint().ok()?;
    if r.u8().ok()? == 1 {
        r.bytes(256).ok()?;
    }
    let mut text = r.java_string().ok()?.to_string();
    r.bytes(16).ok()?; // timestamp, salt
    let n = r.java_varint().ok()?;
    for _ in 0..n {
        if r.java_varint().ok()? == 0 {
            r.bytes(256).ok()?;
        }
    }
    if r.u8().ok()? == 1 {
        let s = r.position();
        ab_java::chunk::skip_network_nbt(&mut r).ok()?;
        text = nbt_text(&p[s..r.position()]);
    }
    if r.java_varint().ok()? == 2 {
        let longs = r.java_varint().ok()?.max(0) as usize;
        r.bytes(longs * 8).ok()?;
    }
    let chat_type = r.java_varint().ok()?;
    if chat_type == 0 {
        return Some(("?".into(), text)); // an inline chat type: rare, not read here
    }
    let s = r.position();
    ab_java::chunk::skip_network_nbt(&mut r).ok()?;
    Some((nbt_text(&p[s..r.position()]), text))
}

fn block_pos(v: &Value) -> (i32, i32, i32) {
    let g = |k: &str| v[k].as_i64().unwrap_or(0) as i32;
    (g("X"), g("Y"), g("Z"))
}

fn packed(p: (i32, i32, i32)) -> i64 {
    ((p.0 as i64 & 0x3FF_FFFF) << 38) | ((p.2 as i64 & 0x3FF_FFFF) << 12) | (p.1 as i64 & 0xFFF)
}

impl Relay {
    fn next_sequence(&mut self) -> i32 {
        self.sequence += 1;
        self.sequence
    }

    /// Block actions and item use from a decoded PlayerAuthInput → Java.
    fn actions(&mut self, v: &Value, yaw: f32, pitch: f32) {
        for a in v["Player Block Actions"].as_array().into_iter().flatten() {
            let kind = a["Player Action Type"].as_str().unwrap_or("");
            let status = match kind {
                "StartDestroyBlock" | "CreativeDestroyBlock" => 0,
                "AbortDestroyBlock" => 1,
                "StopDestroyBlock" | "PredictDestroyBlock" => 2,
                _ => continue,
            };
            let pos = block_pos(&a["Position"]);
            let face = a["Facing"].as_i64().unwrap_or(1).clamp(0, 5) as u8;
            let seq = self.next_sequence();
            let mut w = Writer::new();
            w.java_varint(status);
            w.bytes(&packed(pos).to_be_bytes());
            w.u8(face);
            w.java_varint(seq);
            self.out.send("player_action", &w.into_inner());
        }
        let t = &v["Item Use Transaction"]["Item Use Transaction"];
        if t.is_null() {
            return;
        }
        match t["Action Type"].as_str().unwrap_or("") {
            "Place" => {
                let pos = block_pos(&t["Position"]);
                self.containers.last_click = Some((pos, Instant::now()));
                let face = t["Face"].as_i64().unwrap_or(1).clamp(0, 5) as i32;
                let c = &t["Click Position"];
                let f = |k: &str| c[k].as_f64().unwrap_or(0.5) as f32;
                let seq = self.next_sequence();
                let mut w = Writer::new();
                w.java_varint(0); // main hand
                w.bytes(&packed(pos).to_be_bytes());
                w.java_varint(face);
                for x in [f("X"), f("Y"), f("Z")] {
                    w.bytes(&x.to_be_bytes());
                }
                w.u8(0); // not inside the block
                w.java_varint(seq);
                self.out.send("use_item_on", &w.into_inner());
            }
            "Use" => {
                let seq = self.next_sequence();
                let mut w = Writer::new();
                w.java_varint(0);
                w.java_varint(seq);
                w.bytes(&yaw.to_be_bytes());
                w.bytes(&pitch.to_be_bytes());
                self.out.send("use_item", &w.into_inner());
            }
            _ => {}
        }
    }
}

