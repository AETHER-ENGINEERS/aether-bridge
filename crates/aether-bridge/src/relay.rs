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
    /// Registry ID of `minecraft:custom_data`, the one component the companion sends bridge players.
    pub custom_data_type: i32,
}

impl Bridge {
    /// Read the companion's export folder and Mojang's Bedrock block metadata.
    pub fn load(java: JavaConfig, export: &Path, bedrock_blocks: &Path) -> Result<Bridge, String> {
        let blocks = BlockTable::build(&export.join("blockstates.json"), bedrock_blocks).map_err(|e| format!("{e:?}"))?;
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
        let items = ab_translate::items::ItemTable::build(&export.join("items.json"), &bedrock_blocks.with_file_name("mojang-items.json"))?;
        let custom_data_type = read("data_component_types.json")?
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["name"] == "minecraft:custom_data")
            .and_then(|c| c["id"].as_i64())
            .ok_or("the export has no minecraft:custom_data component type: update the companion")? as i32;
        Ok(Bridge { java, blocks, block_states, biomes, dims, keys: crate::auth::Keys::load(), entities, items, custom_data_type })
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
        Relay {
            inv: crate::inventory::Inventory::new(b.custom_data_type),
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
            ents: crate::entities::Entities::default(),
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
        let (min_y, height) = self.b.dims.get(&dim_type).map(|d| (d.1, d.2)).unwrap_or((-64, 384));
        self.min_y = min_y;
        self.sections = (height / 16).max(1) as usize;
        self.bedrock_dim = bedrock_dimension(&dim_name);
        Some((mode, self.bedrock_dim))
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
        match name {
            "level_chunk_with_light" => self.chunk(ss, p),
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
                ss.send_raw(vec![Packet { id: ss.s.id("MovePlayer").unwrap(), payload: move_player((x as f32, y as f32 + 1.62, z as f32), pitch, yaw) }]);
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
                if !self.inv.handle(ss, &b.items, name, p) {
                    self.ents.handle(ss, &b.entities, name, p);
                }
            }
        }
    }

    fn update_block(&self, ss: &mut Session, x: i32, y: i32, z: i32, state: u32) {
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
        // Bedrock's Nether is 0..128 and its End 0..256; the Overworld matches Java's -64..320.
        let keep = match self.bedrock_dim {
            1 => 8,
            2 => 16,
            _ => 24,
        }
        .min(col.sections.len());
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
        let payload = world::chunk_payload_from(&sections, self.min_y.max(-64) >> 4, world::BIOME_PLAINS, self.bedrock_sections());
        let pk = Packet { id: ss.s.id("LevelChunk").unwrap(), payload: level_chunk(col.x, col.z, self.bedrock_dim, sections.len() as u32, &payload) };
        ss.send_raw(vec![pk]);
    }

    fn bedrock_sections(&self) -> usize {
        match self.bedrock_dim {
            1 => 8,
            2 => 16,
            _ => 24,
        }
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
                if self.spawned && self.last_move.elapsed() >= Duration::from_millis(45) {
                    self.last_move = Instant::now();
                    self.send_move((x as f64, y as f64 - 1.62, z as f64), yaw, pitch, self.on_ground);
                }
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
                    ss.send(&[(
                        "Text",
                        json!({"Localize?": false, "Body": {"variant": 0, "value": {"Message Type": "raw", "Message": "Chat from Bedrock isn't bridged yet; commands (/...) are."}}}),
                    )]);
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

/// MovePlayer in reset mode (no teleport data), written by hand: its teleport block is
/// conditional on the mode, which the schema doesn't express.
fn move_player(pos: (f32, f32, f32), pitch: f32, yaw: f32) -> Vec<u8> {
    let mut w = Writer::new();
    w.varu64(1); // runtime ID
    for v in [pos.0, pos.1, pos.2, pitch, yaw, yaw] {
        w.bytes(&v.to_le_bytes());
    }
    w.u8(1); // reset
    w.u8(0); // not on ground
    w.varu64(0); // not riding
    w.varu64(0); // tick
    w.into_inner()
}
