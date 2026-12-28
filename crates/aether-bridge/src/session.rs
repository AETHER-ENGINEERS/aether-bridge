//! One Bedrock player. Two modes:
//! - **own world** (Phase 1): a flat world the bridge makes up itself;
//! - **bridge** (Phase 2): the player is also a Java player on the NeoForge server, and the
//!   session translates between the two.
//!
//! Join order (each step answers what the client sent):
//! RequestNetworkSettings → NetworkSettings; Login → PlayStatus LoginSuccess, ResourcePacksInfo
//! (and, in bridge mode, the Java login starts); ResourcePackClientResponse "have all packs" →
//! ResourcePackStack; "completed" → StartGame, ItemRegistry, JigsawStructureData, VoxelShapes;
//! RequestChunkRadius → ChunkRadiusUpdated, NetworkChunkPublisherUpdate, chunks, PlayStatus
//! PlayerSpawn; SetLocalPlayerAsInitialized.

use crate::java::{self, JavaEvent, JavaOut};
use crate::relay::{Bridge, Relay};
use ab_bedrock::Compression;
use ab_bedrock::batch::{Framing, Packet};
use ab_bedrock::schema::Schemas;
use ab_bedrock::world::{self, Section};
use ab_nethernet::rtc::Peer;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const COMPRESSION_THRESHOLD: usize = 256;
/// Own world: spawn on top of the floor at y = 0 (Bedrock positions are at eye height).
const SPAWN: (f32, f32, f32) = (0.5, 2.62, 0.5);
const MAX_RADIUS: i32 = 8;
/// Resource pack download chunk.
const PACK_CHUNK: usize = 256 * 1024;

fn generated(ss: &Session) -> Option<&crate::custom::Generated> {
    ss.bridge.as_ref()?.generated.as_ref()
}

/// ResourcePacksInfo: the generated pack, if any, required.
fn packs_info(ss: &Session) -> Value {
    let Some(g) = generated(ss) else { return json!({}) };
    let (msb, lsb) = g.uuid_parts();
    json!({
        "Resource Pack Required": true,
        "Resource Packs": [{
            "Pack Id Version": {"Pack UUID": {"Most Significant Bits": msb, "Least Significant Bits": lsb}, "Pack Version": {"Version": g.version}},
            "Pack Size": g.pack.zip.len(),
            "Content Key": "",
            "Subpack Name": "",
            "Content Identity": {"Identity": ""},
            "Has Scripts": false,
            "Is Addon Pack": false,
            "Is Ray Tracing Capable": false,
            "CDN URL": "",
        }],
    })
}

pub struct Session {
    pub peer: Peer,
    pub s: Arc<Schemas>,
    framing: Framing,
    pub who: String,
    name: String,
    xuid: u64,
    bridge: Option<Arc<Bridge>>,
    java_pending: Option<Receiver<std::io::Result<(JavaOut, Receiver<JavaEvent>)>>>,
    relay: Option<Relay>,
}

impl Session {
    pub fn send(&mut self, packets: &[(&str, Value)]) {
        let mut out = Vec::new();
        for (name, v) in packets {
            match (self.s.id(name), self.s.encode(name, v)) {
                (Ok(id), Ok(payload)) => out.push(Packet { id, payload }),
                (a, b) => eprintln!("{}: can't build {name}: {:?} {:?}", self.who, a.err(), b.err()),
            }
        }
        self.send_raw(out);
    }

    pub fn send_raw(&mut self, packets: Vec<Packet>) {
        if packets.is_empty() {
            return;
        }
        let batch = self.framing.encode(&packets);
        let _ = self.peer.outgoing.send(batch);
    }

    pub fn disconnect(&mut self, message: &str) {
        self.send(&[("Disconnect", json!({"Reason": 0, "Messages": {"variant": 0, "value": {"Message": message, "Filtered Message": message}}}))]);
    }
}

pub fn run(peer: Peer, s: Arc<Schemas>, client: SocketAddr, bridge: Option<Arc<Bridge>>) {
    let mut ss = Session {
        peer,
        s,
        framing: Framing::INITIAL,
        who: client.to_string(),
        name: String::new(),
        xuid: 0,
        bridge,
        java_pending: None,
        relay: None,
    };
    let mut last_bedrock = Instant::now();
    loop {
        // Bedrock side.
        match ss.peer.incoming.recv_timeout(Duration::from_millis(5)) {
            Ok(batch) => {
                last_bedrock = Instant::now();
                match ss.framing.decode(&batch) {
                    Ok(packets) => {
                        for p in packets {
                            handle(&mut ss, p);
                        }
                    }
                    Err(e) => eprintln!("{}: unreadable batch: {e:?}", ss.who),
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                eprintln!("{}: connection closed.", ss.who);
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                if last_bedrock.elapsed() > Duration::from_secs(120) {
                    eprintln!("{}: no traffic for two minutes, closing.", ss.who);
                    return;
                }
            }
        }
        // Java side.
        if let Some(mut relay) = ss.relay.take() {
            let alive = relay.pump(&mut ss);
            if alive {
                ss.relay = Some(relay);
            } else {
                return;
            }
        }
    }
}

fn handle(ss: &mut Session, p: Packet) {
    let name = ss.s.name(p.id).unwrap_or("?").to_string();
    if let Some(mut relay) = ss.relay.take() {
        let handled = relay.from_bedrock(ss, &name, &p.payload);
        ss.relay = Some(relay);
        if handled {
            return;
        }
    }
    match name.as_str() {
        "RequestNetworkSettings" => {
            let protocol = p.payload.get(..4).map(|b| i32::from_be_bytes(b.try_into().unwrap())).unwrap_or(0);
            eprintln!("{}: protocol {protocol}.", ss.who);
            ss.send(&[(
                "NetworkSettings",
                json!({"Compression Threshold": COMPRESSION_THRESHOLD, "CompressionAlgorithm": "ZLib"}),
            )]);
            ss.framing = Framing { compression: Some(Compression::Deflate), threshold: COMPRESSION_THRESHOLD };
        }
        "Login" => {
            let (mut name, mut xuid) = login_identity(&p.payload);
            if let Some(b) = ss.bridge.clone() {
                // The Java server sees only who the bridge vouches for, so check the Xbox Live signature.
                let request = connection_request(&p.payload).unwrap_or_default();
                match b.keys.verify(&request) {
                    Ok(id) => {
                        eprintln!("{}: Xbox Live sign-in verified ({}).", ss.who, id.via);
                        name = Some(id.name);
                        xuid = Some(id.xuid);
                    }
                    Err(e) if b.keys.allow_unverified => eprintln!("{}: sign-in not verified ({e:?}); let in because AB_ALLOW_UNVERIFIED=1.", ss.who),
                    Err(e) => {
                        eprintln!("{}: sign-in not verified ({e:?}); turned away.", ss.who);
                        ss.disconnect("Aether Bridge couldn't verify your Xbox Live sign-in.");
                        return;
                    }
                }
            }
            eprintln!("{}: login as {}.", ss.who, name.as_deref().unwrap_or("a player"));
            ss.name = name.unwrap_or_else(|| "Bedrock".into());
            // Without a verified XUID (AB_ALLOW_UNVERIFIED), a stable one from the name, so the same
            // player keeps the same Java UUID between joins.
            ss.xuid = xuid.unwrap_or_else(|| {
                use sha2::{Digest, Sha256};
                let h = Sha256::digest(ss.name.as_bytes());
                u64::from_be_bytes(h[..8].try_into().unwrap()) >> 12
            });
            ss.who = format!("{} ({})", ss.who, ss.name);
            if let Some(b) = ss.bridge.clone() {
                let (tx, rx) = std::sync::mpsc::channel();
                let (name, xuid) = (ss.name.clone(), ss.xuid);
                std::thread::spawn(move || {
                    let _ = tx.send(java::connect(&b.java, &name, xuid));
                });
                ss.java_pending = Some(rx);
            }
            let info = packs_info(ss);
            ss.send(&[("PlayStatus", json!({"Status": "LoginSuccess"})), ("ResourcePacksInfo", info)]);
        }
        "ResourcePackClientResponse" => match p.payload.first().copied().unwrap_or(0) {
            3 => start_game(ss),
            0 => eprintln!("{}: refused the packs.", ss.who),
            1 if generated(ss).is_some() => {
                let g = generated(ss).unwrap();
                let chunks = g.pack.zip.len().div_ceil(PACK_CHUNK);
                let info = json!({
                    "Resource Name": g.resource_name,
                    "Chunk Size": PACK_CHUNK,
                    "Number of Chunks": chunks,
                    "File Size": g.pack.zip.len(),
                    "File Hash": {"hex": ab_bedrock::schema::hex(&g.sha256)},
                    "Is Premium Pack": false,
                    "Pack Type": 6,
                });
                eprintln!("{}: downloading the generated pack ({chunks} chunks).", ss.who);
                ss.send(&[("ResourcePackDataInfo", info)]);
            }
            _ => {
                let list: Vec<Value> = generated(ss)
                    .map(|g| vec![json!({"Pack ID": ab_packgen::uuid_string(&g.pack.uuid), "Version": g.version, "Sub Pack Name": ""})])
                    .unwrap_or_default();
                let required = !list.is_empty();
                ss.send(&[(
                    "ResourcePackStack",
                    json!({"Texture Pack Required": required, "Texture Pack List": list, "Base Game Version": crate::GAME_VERSION, "Experiments": {"Toggles": [], "ExperimentsEverToggled": false}}),
                )]);
            }
        },
        "ResourcePackChunkRequest" => {
            let v = match ss.s.decode("ResourcePackChunkRequest", &p.payload) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("{}: unreadable pack chunk request: {e}", ss.who);
                    Value::Null
                }
            };
            let Some(g) = generated(ss) else { return };
            let i = v["Chunk"].as_i64().unwrap_or(0).max(0) as usize;
            let start = (i * PACK_CHUNK).min(g.pack.zip.len());
            let end = (start + PACK_CHUNK).min(g.pack.zip.len());
            let data = ab_bedrock::schema::hex(&g.pack.zip[start..end]);
            let name = g.resource_name.clone();
            ss.send(&[("ResourcePackChunkData", json!({"Resource Name": name, "Chunk ID": i, "Byte Offset": start, "Chunk Data": {"hex": data}}))]);
        }
        "RequestChunkRadius" => {
            let v = ss.s.decode("RequestChunkRadius", &p.payload).unwrap_or(Value::Null);
            let want = v["Chunk Radius"].as_i64().unwrap_or(4) as i32;
            send_own_chunks(ss, want.clamp(1, MAX_RADIUS));
        }
        "SetLocalPlayerAsInitialized" => eprintln!("{}: in the world.", ss.who),
        _ => {}
    }
}

/// The StartGame both modes share; `pos` at eye height.
pub fn start_game_packets(ss: &mut Session, pos: (f32, f32, f32), rot: (f32, f32), game_type: &str, dimension: i32, items: Value) {
    let block_properties: Vec<Value> = generated(ss).map(|g| g.block_properties.clone()).unwrap_or_default();
    let start = json!({
        "Entity ID": {"Actor Unique ID": 1},
        "Runtime ID": {"Actor Runtime ID": 1},
        "Game Type": game_type,
        "Position": {"X": pos.0, "Y": pos.1, "Z": pos.2},
        "Rotation": {"X": rot.0, "Y": rot.1},
        "Settings": {
            "Game Type": game_type,
            "Game Difficulty": "Normal",
            "Generator Type": "Overworld",
            "Commands Enabled": true,
            "LAN Broadcast Intent": true,
            "Multiplayer Game Intent": true,
            "Xbox Live Broadcast Setting": "NoMultiPlay",
            "Platform Broadcast Setting": "NoMultiPlay",
            "Player Permissions": "Member",
            "Achievements Disabled": "True",
            "Spawn Settings": {"Spawn Biome Type": "Default", "Dimension": dimension},
            "Editor World Type": "NonEditor",
            "Server Editor Connection Policy": "MatchWorldType",
            "Editor Level Migration Version": "Legacy",
        },
        "Level ID": "aether-bridge",
        "Level Name": "Aether Bridge",
        "Multiplayer Correlation Id": "00000000-0000-4000-8000-000000000000",
        "Server Version": crate::GAME_VERSION,
        "BlockNetworkIds Are Hashes": true,
        "Block Properties": block_properties,
    });
    let jigsaw = json!({"nbt": empty_jigsaw_nbt()});
    ss.send(&[
        ("StartGame", start),
        ("ItemRegistry", items),
        ("JigsawStructureData", json!({"Jigsaw Structure Data Tag": jigsaw})),
        ("VoxelShapes", json!({})),
    ]);
}

fn start_game(ss: &mut Session) {
    let Some(pending) = ss.java_pending.take() else {
        start_game_packets(ss, SPAWN, (0.0, 0.0), "Creative", 0, json!({}));
        return;
    };
    let bridge = ss.bridge.clone().unwrap();
    let joined = match pending.recv_timeout(Duration::from_secs(20)) {
        Ok(Ok(x)) => x,
        Ok(Err(e)) => {
            eprintln!("{}: the Java server refused: {e}", ss.who);
            ss.disconnect(&format!("The server refused: {e}"));
            return;
        }
        Err(_) => {
            eprintln!("{}: the Java server didn't answer.", ss.who);
            ss.disconnect("The Java server didn't answer.");
            return;
        }
    };
    let mut relay = Relay::new(bridge, joined.0, joined.1);
    match relay.wait_for_spawn_info(Duration::from_secs(20)) {
        Some(info) => {
            eprintln!("{}: on the Java server at {:.1} {:.1} {:.1}.", ss.who, info.pos.0, info.pos.1, info.pos.2);
            let items = crate::inventory::registry(&ss.bridge.as_ref().unwrap().items);
            // Custom dimensions first, so StartGame can name one.
            let dims = {
                let b = ss.bridge.as_ref().unwrap();
                b.dimensions.packet(b.generated.as_ref().map(|g| g.uuid_parts()))
            };
            ss.send(&[("DimensionData", dims)]);
            start_game_packets(ss, (info.pos.0 as f32, info.pos.1 as f32 + 1.62, info.pos.2 as f32), (info.pitch, info.yaw), info.game_type, info.dimension, items);
            let crafting = ss.bridge.as_ref().unwrap().crafting.clone();
            ss.send(&[("CraftingData", crafting)]);
            ss.relay = Some(relay);
        }
        None => {
            ss.disconnect("The Java server didn't send a spawn point.");
        }
    }
}

/// `{processors: [], template_pools: [], jigsaws: [], structure_sets: []}` in network NBT.
fn empty_jigsaw_nbt() -> String {
    let mut b = vec![0x0a, 0x00];
    for name in ["processors", "template_pools", "jigsaws", "structure_sets"] {
        b.push(0x09);
        b.push(name.len() as u8);
        b.extend(name.as_bytes());
        b.push(0x0a);
        b.push(0x00);
    }
    b.push(0x00);
    ab_bedrock::schema::hex(&b)
}

fn send_own_chunks(ss: &mut Session, radius: i32) {
    let floor_id = world::block_hash("minecraft:grass_block", &[]);
    let air = world::block_hash("minecraft:air", &[]);
    let empty = || Section::filled(air);
    let mut sections: Vec<Section> = (0..4).map(|_| empty()).collect();
    let mut floor = empty();
    for x in 0..16 {
        for z in 0..16 {
            floor.set(x, 0, z, floor_id);
        }
    }
    sections.push(floor);
    let payload = world::chunk_payload(&sections, world::BIOME_PLAINS);
    ss.send(&[
        ("ChunkRadiusUpdated", json!({"Chunk Radius": radius})),
        (
            "NetworkChunkPublisherUpdate",
            json!({"New position for view": {"X": 0, "Y": 0, "Z": 0}, "New radius for view": radius * 16}),
        ),
    ]);
    let id = ss.s.id("LevelChunk").expect("LevelChunk");
    let mut batch = Vec::new();
    for cx in -radius..=radius {
        for cz in -radius..=radius {
            if cx * cx + cz * cz > radius * radius {
                continue;
            }
            batch.push(Packet { id, payload: level_chunk(cx, cz, 0, sections.len() as u32, &payload) });
            if batch.len() == 16 {
                ss.send_raw(std::mem::take(&mut batch));
            }
        }
    }
    ss.send_raw(batch);
    ss.send(&[("PlayStatus", json!({"Status": "PlayerSpawn"}))]);
}

/// LevelChunk without sub-chunk requests or the blob cache. Written by hand because two of its
/// fields are conditional in a way the schema doesn't express.
pub fn level_chunk(cx: i32, cz: i32, dimension: i32, count: u32, data: &[u8]) -> Vec<u8> {
    let mut w = ab_wire::Writer::new();
    w.vari32(cx);
    w.vari32(cz);
    w.vari32(dimension);
    w.varu32(count);
    w.u8(0); // cache disabled
    w.varu32(data.len() as u32);
    w.bytes(data);
    w.u8(0); // not a client biome update
    w.into_inner()
}

/// The connection request string inside a Login payload (after the big-endian protocol).
fn connection_request(payload: &[u8]) -> Option<Vec<u8>> {
    let mut r = ab_wire::Reader::new(payload.get(4..)?);
    let n = r.varu32().ok()? as usize;
    r.bytes(n).ok().map(<[u8]>::to_vec)
}

/// The player's display name and XUID from the login request's JWTs (not verified yet: the LAN
/// is trusted in Phase 2, and the Java server sees only what the companion vouches for).
fn login_identity(payload: &[u8]) -> (Option<String>, Option<u64>) {
    use base64::Engine;
    let text = String::from_utf8_lossy(payload);
    let (mut name, mut xuid) = (None, None);
    for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')) {
        let parts: Vec<&str> = token.split('.').collect();
        if parts.len() != 3 || parts[1].len() < 16 {
            continue;
        }
        let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(parts[1].trim_end_matches('=')) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else { continue };
        for path in ["/extraData/displayName", "/xname", "/ThirdPartyName", "/DisplayName"] {
            if name.is_none() {
                name = v.pointer(path).and_then(Value::as_str).map(String::from);
            }
        }
        for path in ["/extraData/XUID", "/xid"] {
            if xuid.is_none() {
                xuid = v.pointer(path).and_then(Value::as_str).and_then(|s| s.parse().ok());
            }
        }
    }
    (name, xuid)
}
