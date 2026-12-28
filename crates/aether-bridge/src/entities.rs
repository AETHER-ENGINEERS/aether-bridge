//! Java entities → Bedrock actors: spawn, move, turn, remove. Other players come from
//! `player_info_update` (names) and `add_entity` (type player).
//!
//! Java entity types map by name to Mojang's Bedrock entity list (`mojang-entities.json`, a local
//! copy), with [`RENAMES`] for the ones Bedrock calls differently. Types with no Bedrock actor
//! (displays, markers, mod entities until Phase 3) aren't shown, and are counted.

use crate::session::Session;
use ab_wire::Reader;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;

const RENAMES: &[(&str, &str)] = &[
    ("end_crystal", "ender_crystal"),
    ("evoker", "evocation_illager"),
    ("evoker_fangs", "evocation_fang"),
    ("experience_bottle", "xp_bottle"),
    ("experience_orb", "xp_orb"),
    ("eye_of_ender", "eye_of_ender_signal"),
    ("firework_rocket", "fireworks_rocket"),
    ("fishing_bobber", "fishing_hook"),
    ("potion", "splash_potion"),
    ("trident", "thrown_trident"),
    ("tropical_fish", "tropicalfish"),
    ("wind_charge", "wind_charge_projectile"),
    ("breeze_wind_charge", "breeze_wind_charge_projectile"),
    ("zombified_piglin", "zombie_pigman"),
    ("spectral_arrow", "arrow"),
    ("furnace_minecart", "minecart"),
    ("spawner_minecart", "minecart"),
];

/// Mod entities shown as the nearest vanilla actor until Phase 3 generates their own (counted as
/// stand-ins). Matched on the path after the namespace, with `camp` and `drowned` prefixes folded.
fn stand_in(name: &str) -> Option<&'static str> {
    let (ns, path) = name.split_once(':')?;
    let base = path.trim_start_matches("camp");
    Some(match (ns, base) {
        ("minecolonies", "citizen" | "visitor") => "villager_v2",
        ("minecolonies", b) if b.starts_with("drowned") => "drowned",
        ("minecolonies", b) if b.contains("archer") && b.contains("mummy") => "stray",
        ("minecolonies", b) if b.contains("archer") => "pillager",
        ("minecolonies", "mummy") => "husk",
        ("minecolonies", "pharao") => "wither_skeleton",
        ("minecolonies", "barbarian" | "chiefbarbarian" | "pirate" | "chiefpirate" | "amazon" | "amazonspearman" | "amazonchief"
            | "shieldmaiden" | "norsemenchief" | "mercenary") => "vindicator",
        ("minecolonies", "cavalry_horse") => "horse",
        ("minecolonies", "mcminecart") => "minecart",
        ("minecolonies", "firearrow" | "mcnormalarrow") => "arrow",
        ("minecolonies", "spear") => "thrown_trident",
        ("minecolonies", "fishhook") => "fishing_hook",
        ("minecolonies", "druidpotion") => "splash_potion",
        ("mekanismadditions", "obsidian_tnt") => "tnt",
        ("mekanismadditions", b) if b.starts_with("baby_") => return baby(b),
        ("create", "potato_projectile") => "snowball",
        _ => return None,
    })
}

fn baby(b: &str) -> Option<&'static str> {
    Some(match b {
        "baby_bogged" => "bogged",
        "baby_creeper" => "creeper",
        "baby_enderman" => "enderman",
        "baby_skeleton" => "skeleton",
        "baby_stray" => "stray",
        "baby_wither_skeleton" => "wither_skeleton",
        _ => return None,
    })
}

/// Java entity type ID → Bedrock actor identifier (None: not shown).
pub struct EntityTable {
    pub kinds: Vec<Option<String>>,
    pub player: i32,
    pub shown: usize,
    pub stand_ins: usize,
    pub hidden: Vec<String>,
}

impl EntityTable {
    pub fn build(export_entity_types: &Path, bedrock_entities: &Path) -> Result<EntityTable, String> {
        let read = |p: &Path| -> Result<Value, String> {
            serde_json::from_str(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?).map_err(|e| e.to_string())
        };
        let bedrock: HashSet<String> =
            read(bedrock_entities)?["data_items"].as_array().into_iter().flatten().filter_map(|e| e["name"].as_str().map(String::from)).collect();
        let java = read(export_entity_types)?;
        let java = java.as_array().cloned().unwrap_or_default();
        let max = java.iter().filter_map(|e| e["id"].as_i64()).max().unwrap_or(0) as usize;
        let mut t = EntityTable { kinds: vec![None; max + 1], player: -1, shown: 0, stand_ins: 0, hidden: Vec::new() };
        for e in &java {
            let (Some(id), Some(name)) = (e["id"].as_i64(), e["name"].as_str()) else { continue };
            if name == "minecraft:player" {
                t.player = id as i32;
                continue;
            }
            let path = name.strip_prefix("minecraft:");
            let candidate = match path {
                Some(p) => RENAMES.iter().find(|(j, _)| *j == p).map(|(_, b)| format!("minecraft:{b}")).unwrap_or_else(|| name.to_string()),
                None => name.to_string(),
            };
            if bedrock.contains(&candidate) {
                t.kinds[id as usize] = Some(candidate);
                t.shown += 1;
            } else if let Some(si) = stand_in(name).map(|b| format!("minecraft:{b}")).filter(|b| bedrock.contains(b)) {
                t.kinds[id as usize] = Some(si);
                t.stand_ins += 1;
            } else {
                t.hidden.push(name.to_string());
            }
        }
        Ok(t)
    }
}

struct Actor {
    runtime: u64,
    player: bool,
    pos: (f64, f64, f64),
    yaw: u8,
    pitch: u8,
    head: u8,
}

#[derive(Default)]
pub struct Entities {
    actors: HashMap<i32, Actor>,
    names: HashMap<u128, String>,
}

fn rid(java_id: i32) -> u64 {
    java_id as u32 as u64 + 100
}

fn f64be(r: &mut Reader) -> f64 {
    r.bytes(8).map(|b| f64::from_be_bytes(b.try_into().unwrap())).unwrap_or(0.0)
}

fn angle(a: u8) -> f32 {
    a as f32 * 360.0 / 256.0
}

impl Entities {
    pub fn handle(&mut self, ss: &mut Session, table: &EntityTable, name: &str, p: &[u8]) -> bool {
        match name {
            "player_info_update" => self.player_info(p),
            "add_entity" => self.add(ss, table, p),
            "remove_entities" => {
                let mut r = Reader::new(p);
                let n = r.java_varint().unwrap_or(0);
                for _ in 0..n {
                    let Ok(id) = r.java_varint() else { break };
                    if self.actors.remove(&id).is_some() {
                        ss.send(&[("RemoveActor", json!({"Target Actor ID": {"Actor Unique ID": rid(id) as i64}}))]);
                    }
                }
            }
            "move_entity_pos" | "move_entity_pos_rot" | "move_entity_rot" => {
                let mut r = Reader::new(p);
                let id = r.java_varint().unwrap_or(0);
                let Some(a) = self.actors.get_mut(&id) else { return true };
                if name != "move_entity_rot" {
                    let mut d = || r.bytes(2).map(|b| i16::from_be_bytes(b.try_into().unwrap()) as f64 / 4096.0).unwrap_or(0.0);
                    let (dx, dy, dz) = (d(), d(), d());
                    a.pos = (a.pos.0 + dx, a.pos.1 + dy, a.pos.2 + dz);
                }
                if name != "move_entity_pos" {
                    a.yaw = r.u8().unwrap_or(a.yaw);
                    a.pitch = r.u8().unwrap_or(a.pitch);
                }
                let ground = r.u8().unwrap_or(0) == 1;
                let (rt, pos, pl, yaw, pitch, head) = (a.runtime, a.pos, a.player, a.yaw, a.pitch, a.head);
                send_move(ss, rt, pos, pl, pitch, yaw, head, ground, false);
            }
            "teleport_entity" => {
                let mut r = Reader::new(p);
                let id = r.java_varint().unwrap_or(0);
                let Some(a) = self.actors.get_mut(&id) else { return true };
                a.pos = (f64be(&mut r), f64be(&mut r), f64be(&mut r));
                a.yaw = r.u8().unwrap_or(a.yaw);
                a.pitch = r.u8().unwrap_or(a.pitch);
                let ground = r.u8().unwrap_or(0) == 1;
                let (rt, pos, pl, yaw, pitch, head) = (a.runtime, a.pos, a.player, a.yaw, a.pitch, a.head);
                send_move(ss, rt, pos, pl, pitch, yaw, head, ground, true);
            }
            "rotate_head" => {
                let mut r = Reader::new(p);
                let id = r.java_varint().unwrap_or(0);
                let Some(a) = self.actors.get_mut(&id) else { return true };
                a.head = r.u8().unwrap_or(a.head);
                let (rt, pos, pl, yaw, pitch, head) = (a.runtime, a.pos, a.player, a.yaw, a.pitch, a.head);
                send_move(ss, rt, pos, pl, pitch, yaw, head, false, false);
            }
            _ => return false,
        }
        true
    }

    /// `player_info_update` (1.21.1): a byte of action bits, then entries `uuid | each action's data`.
    /// We keep the names from `add_player` and step over the rest.
    fn player_info(&mut self, p: &[u8]) {
        let mut r = Reader::new(p);
        let Ok(actions) = r.u8() else { return };
        let n = r.java_varint().unwrap_or(0);
        for _ in 0..n {
            let Ok(u) = r.bytes(16) else { return };
            let uuid = u128::from_be_bytes(u.try_into().unwrap());
            if actions & 0x01 != 0 {
                let Ok(name) = r.java_string() else { return };
                self.names.insert(uuid, name.to_string());
                let props = r.java_varint().unwrap_or(0);
                for _ in 0..props {
                    let _ = r.java_string();
                    let _ = r.java_string();
                    if r.u8().unwrap_or(0) == 1 {
                        let _ = r.java_string();
                    }
                }
            }
            if actions & 0x02 != 0 && r.u8().unwrap_or(0) == 1 {
                let _ = r.bytes(16 + 8);
                for _ in 0..2 {
                    let len = r.java_varint().unwrap_or(0).max(0) as usize;
                    let _ = r.bytes(len);
                }
            }
            if actions & 0x04 != 0 {
                let _ = r.java_varint();
            }
            if actions & 0x08 != 0 {
                let _ = r.u8();
            }
            if actions & 0x10 != 0 {
                let _ = r.java_varint();
            }
            if actions & 0x20 != 0 && r.u8().unwrap_or(0) == 1 {
                let _ = ab_java::chunk::skip_network_nbt(&mut r);
            }
        }
    }

    fn add(&mut self, ss: &mut Session, table: &EntityTable, p: &[u8]) {
        let mut r = Reader::new(p);
        let id = r.java_varint().unwrap_or(0);
        let uuid = r.bytes(16).map(|b| u128::from_be_bytes(b.try_into().unwrap())).unwrap_or(0);
        let kind = r.java_varint().unwrap_or(-1);
        let pos = (f64be(&mut r), f64be(&mut r), f64be(&mut r));
        let (pitch, yaw, head) = (r.u8().unwrap_or(0), r.u8().unwrap_or(0), r.u8().unwrap_or(0));
        let runtime = rid(id);
        if kind == table.player {
            let name = self.names.get(&uuid).cloned().unwrap_or_else(|| "Player".into());
            let msb = (uuid >> 64) as u64;
            let lsb = uuid as u64;
            ss.send(&[(
                "AddPlayer",
                json!({
                    "UUID": {"Most Significant Bits": msb, "Least Significant Bits": lsb},
                    "Player Name": name,
                    "Target Runtime ID": {"Actor Runtime ID": runtime},
                    "Position": {"X": pos.0, "Y": pos.1 + 1.62, "Z": pos.2},
                    "Rotation": {"X": angle(pitch), "Y": angle(yaw)},
                    "Y-Head Rotation": angle(head),
                    "Player Game Type": "Survival",
                    "Abilities Data": {"Target Player Raw Id": runtime as i64, "Player Permissions": 1, "Command Permissions": 0, "Layers": []},
                }),
            )]);
            self.actors.insert(id, Actor { runtime, player: true, pos, yaw, pitch, head });
            return;
        }
        let Some(Some(identifier)) = table.kinds.get(kind.max(0) as usize) else { return };
        ss.send(&[(
            "AddActor",
            json!({
                "Target Actor ID": {"Actor Unique ID": runtime as i64},
                "Target Runtime ID": {"Actor Runtime ID": runtime},
                "Actor Type": identifier,
                "Position": {"X": pos.0, "Y": pos.1, "Z": pos.2},
                "Rotation": {"X": angle(pitch), "Y": angle(yaw)},
                "Y Head Rotation": angle(head),
                "Y Body Rotation": angle(yaw),
            }),
        )]);
        self.actors.insert(id, Actor { runtime, player: false, pos, yaw, pitch, head });
    }
}

#[allow(clippy::too_many_arguments)]
fn send_move(ss: &mut Session, runtime: u64, pos: (f64, f64, f64), player: bool, pitch: u8, yaw: u8, head: u8, ground: bool, teleport: bool) {
    let y = if player { pos.1 + 1.62 } else { pos.1 };
    let header = (ground as u8) | ((teleport as u8) << 1);
    ss.send(&[(
        "MoveActorAbsolute",
        json!({"Move Data": {
            "ActorRuntimeID": {"Actor Runtime ID": runtime},
            "Header": header,
            "Position": {"X": pos.0, "Y": y, "Z": pos.2},
            "Rotation X": pitch,
            "Rotation Y": yaw,
            "Rotation Y Head": head,
        }}),
    )]);
}
