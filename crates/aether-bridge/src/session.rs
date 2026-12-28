//! One Bedrock player in the bridge's own flat world (Phase 1): the join sequence, then chunks.
//!
//! Order (each step answers what the client sent):
//! RequestNetworkSettings → NetworkSettings; Login → PlayStatus LoginSuccess, ResourcePacksInfo;
//! ResourcePackClientResponse "have all packs" → ResourcePackStack; "completed" → StartGame,
//! ItemRegistry, JigsawStructureData, VoxelShapes; RequestChunkRadius → ChunkRadiusUpdated,
//! NetworkChunkPublisherUpdate, chunks, PlayStatus PlayerSpawn; SetLocalPlayerAsInitialized.

use ab_bedrock::batch::{Framing, Packet};
use ab_bedrock::schema::Schemas;
use ab_bedrock::world::{self, Section};
use ab_bedrock::Compression;
use ab_nethernet::rtc::Peer;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

const COMPRESSION_THRESHOLD: usize = 256;
/// Spawn on top of the floor at y = 0.
const SPAWN: (f32, f32, f32) = (0.5, 2.62, 0.5);
const MAX_RADIUS: i32 = 8;

struct Session {
    peer: Peer,
    s: Arc<Schemas>,
    framing: Framing,
    who: String,
}

impl Session {
    fn send(&mut self, packets: &[(&str, Value)]) {
        let mut out = Vec::new();
        for (name, v) in packets {
            match (self.s.id(name), self.s.encode(name, v)) {
                (Ok(id), Ok(payload)) => out.push(Packet { id, payload }),
                (a, b) => eprintln!("{}: can't build {name}: {:?} {:?}", self.who, a.err(), b.err()),
            }
        }
        self.send_raw(out);
    }

    fn send_raw(&mut self, packets: Vec<Packet>) {
        let batch = self.framing.encode(&packets);
        let _ = self.peer.outgoing.send(batch);
    }
}

pub fn run(peer: Peer, s: Arc<Schemas>, client: SocketAddr) {
    let mut ss = Session { peer, s, framing: Framing::INITIAL, who: client.to_string() };
    loop {
        let batch = match ss.peer.incoming.recv_timeout(Duration::from_secs(120)) {
            Ok(b) => b,
            Err(_) => {
                eprintln!("{}: connection closed.", ss.who);
                return;
            }
        };
        let packets = match ss.framing.decode(&batch) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("{}: unreadable batch: {e:?}", ss.who);
                continue;
            }
        };
        for p in packets {
            handle(&mut ss, p);
        }
    }
}

fn handle(ss: &mut Session, p: Packet) {
    let name = ss.s.name(p.id).unwrap_or("?").to_string();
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
            let who = login_name(&p.payload).unwrap_or_else(|| "a player".into());
            eprintln!("{}: login as {who}.", ss.who);
            ss.who = format!("{} ({who})", ss.who);
            ss.send(&[("PlayStatus", json!({"Status": "LoginSuccess"})), ("ResourcePacksInfo", json!({}))]);
        }
        "ResourcePackClientResponse" => {
            // A varuint code (0 refused, 1 send packs, 2 all downloaded, 3 completed), then names.
            match p.payload.first().copied().unwrap_or(0) {
                3 => start_game(ss),
                0 => eprintln!("{}: refused the packs.", ss.who),
                _ => ss.send(&[(
                    "ResourcePackStack",
                    json!({"Base Game Version": crate::GAME_VERSION, "Experiments": {"Toggles": [], "ExperimentsEverToggled": false}}),
                )]),
            }
        }
        "RequestChunkRadius" => {
            let v = ss.s.decode("RequestChunkRadius", &p.payload).unwrap_or(Value::Null);
            let want = v["Chunk Radius"].as_i64().unwrap_or(4) as i32;
            let radius = want.clamp(1, MAX_RADIUS);
            send_chunks(ss, radius);
        }
        "SetLocalPlayerAsInitialized" => eprintln!("{}: in the world.", ss.who),
        _ => {}
    }
}

fn start_game(ss: &mut Session) {
    let (x, y, z) = SPAWN;
    let start = json!({
        "Entity ID": {"Actor Unique ID": 1},
        "Runtime ID": {"Actor Runtime ID": 1},
        "Game Type": "Creative",
        "Position": {"X": x, "Y": y, "Z": z},
        "Rotation": {"X": 0.0, "Y": 0.0},
        "Settings": {
            "Game Type": "Creative",
            "Game Difficulty": "Peaceful",
            "Generator Type": "Flat",
            "Commands Enabled": true,
            "LAN Broadcast Intent": true,
            "Multiplayer Game Intent": true,
            "Xbox Live Broadcast Setting": "NoMultiPlay",
            "Platform Broadcast Setting": "NoMultiPlay",
            "Player Permissions": "Member",
            "Achievements Disabled": "True",
            "Spawn Settings": {"Spawn Biome Type": "Default"},
            "Editor World Type": "NonEditor",
            "Server Editor Connection Policy": "MatchWorldType",
            "Editor Level Migration Version": "Legacy",
        },
        "Level ID": "aether-bridge",
        "Level Name": "Aether Bridge",
        "Multiplayer Correlation Id": "00000000-0000-4000-8000-000000000000",
        "Server Version": crate::GAME_VERSION,
        "BlockNetworkIds Are Hashes": true,
    });
    let jigsaw = json!({"nbt": empty_jigsaw_nbt()});
    ss.send(&[
        ("StartGame", start),
        ("ItemRegistry", json!({})),
        ("JigsawStructureData", json!({"Jigsaw Structure Data Tag": jigsaw})),
        ("VoxelShapes", json!({})),
    ]);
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

fn send_chunks(ss: &mut Session, radius: i32) {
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
            batch.push(Packet { id, payload: level_chunk(cx, cz, sections.len() as u32, &payload) });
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
fn level_chunk(cx: i32, cz: i32, count: u32, data: &[u8]) -> Vec<u8> {
    let mut w = ab_wire::Writer::new();
    w.vari32(cx);
    w.vari32(cz);
    w.vari32(0); // Overworld
    w.varu32(count);
    w.u8(0); // cache disabled
    w.varu32(data.len() as u32);
    w.bytes(data);
    w.u8(0); // not a client biome update
    w.into_inner()
}

/// The player's display name, read from the login request's JWTs (unverified in Phase 1).
fn login_name(payload: &[u8]) -> Option<String> {
    use base64::Engine;
    let text = String::from_utf8_lossy(payload);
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
            if let Some(n) = v.pointer(path).and_then(Value::as_str) {
                return Some(n.to_string());
            }
        }
    }
    None
}
