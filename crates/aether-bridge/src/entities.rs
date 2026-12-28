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
    /// Java entity name → Bedrock identifier.
    pub by_name: HashMap<String, String>,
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
        let mut t = EntityTable { kinds: vec![None; max + 1], player: -1, shown: 0, stand_ins: 0, by_name: HashMap::new(), hidden: Vec::new() };
        for e in &java {
            let (Some(id), Some(name)) = (e["id"].as_i64(), e["name"].as_str()) else { continue };
            if name == "minecraft:player" {
                t.player = id as i32;
                continue;
            }
            if name == "minecraft:falling_block" {
                // Not in Bedrock's spawnable list, but an actor the protocol has (and how Create's
                // contraptions reach Bedrock, through the companion).
                t.kinds[id as usize] = Some(name.to_string());
                t.shown += 1;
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
        for e in &java {
            if let (Some(id), Some(name)) = (e["id"].as_i64(), e["name"].as_str()) {
                if let Some(Some(b)) = t.kinds.get(id as usize) {
                    t.by_name.insert(name.to_string(), b.clone());
                }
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
    /// The bridge's tables (items and the custom_data component ID), for equipment and metadata.
    pub bridge: Option<std::sync::Arc<crate::relay::Bridge>>,
}

impl Entities {
    /// Remove every actor (on a dimension change).
    pub fn clear(&mut self, ss: &mut Session) {
        for (_, a) in self.actors.drain() {
            ss.send(&[("RemoveActor", json!({"Target Actor ID": {"Actor Unique ID": a.runtime as i64}}))]);
        }
    }

    pub fn pos(&self, java_id: i32) -> Option<(f64, f64, f64)> {
        self.actors.get(&java_id).map(|a| a.pos)
    }

    pub fn new(bridge: std::sync::Arc<crate::relay::Bridge>) -> Entities {
        Entities { bridge: Some(bridge), ..Default::default() }
    }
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
            "set_entity_data" => self.metadata(ss, p),
            "set_equipment" => self.equipment(ss, p),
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

    /// Java `set_entity_data` → Bedrock SetActorData: name, name shown, baby size, on fire,
    /// crouching, sprinting, invisible. Java entries are `u8 index | varint serializer | value`,
    /// ending at 0xFF; we stop at a serializer whose size we don't read (after the ones we need).
    fn metadata(&mut self, ss: &mut Session, p: &[u8]) {
        let mut r = Reader::new(p);
        let id = r.java_varint().unwrap_or(0);
        let Some(a) = self.actors.get(&id) else { return };
        let runtime = a.runtime;
        let (mut flags, mut name, mut show, mut baby) = (None::<u8>, None::<String>, false, false);
        loop {
            let Ok(index) = r.u8() else { break };
            if index == 0xFF {
                break;
            }
            let Ok(kind) = r.java_varint() else { break };
            let ok = match kind {
                0 => r.u8().map(|b| if index == 0 { flags = Some(b) }).is_ok(),
                1 | 12 | 14 | 15 | 20 | 21 | 22 | 24 | 27 | 28 => r.java_varint().is_ok(),
                2 => r.java_varlong().is_ok(),
                3 => r.bytes(4).is_ok(),
                4 => r.java_string().is_ok(),
                5 | 16 => {
                    let s = r.position();
                    let ok = ab_java::chunk::skip_network_nbt(&mut r).is_ok();
                    let _ = s;
                    ok
                }
                6 => match r.u8() {
                    Ok(1) => {
                        let s = r.position();
                        let ok = ab_java::chunk::skip_network_nbt(&mut r).is_ok();
                        if index == 2 && ok {
                            name = Some(crate::java::nbt_text(&p[s..r.position()]));
                        }
                        ok
                    }
                    Ok(_) => true,
                    Err(_) => false,
                },
                7 => ab_java::slot::read(p, &mut r, self.bridge.as_ref().map(|b| b.custom_data_type).unwrap_or(-1)).is_ok(),
                8 => r.u8().map(|b| {
                    if index == 3 {
                        show = b == 1;
                    }
                    if index == 16 {
                        baby = b == 1;
                    }
                }).is_ok(),
                9 | 29 => r.bytes(12).is_ok(),
                10 => r.bytes(8).is_ok(),
                11 => matches!(r.u8(), Ok(0)) || r.bytes(8).is_ok(),
                13 => matches!(r.u8(), Ok(0)) || r.bytes(16).is_ok(),
                19 => r.java_varint().is_ok() && r.java_varint().is_ok() && r.java_varint().is_ok(),
                30 => r.bytes(16).is_ok(),
                _ => false, // particles, holders: stop here
            };
            if !ok {
                break;
            }
        }
        if flags.is_none() && name.is_none() && !show && !baby {
            return;
        }
        // Bedrock actor flags (bit numbers): 0 on fire, 1 sneaking, 3 sprinting, 5 invisible,
        // 11 baby, 14 show name, 15 always show name, 35 breathing, 48 has gravity.
        let f = flags.unwrap_or(0);
        let mut bits: i64 = (1 << 35) | (1 << 48);
        for (java, bedrock) in [(0x01u8, 0), (0x02, 1), (0x08, 3), (0x20, 5)] {
            if f & java != 0 {
                bits |= 1 << bedrock;
            }
        }
        if baby {
            bits |= 1 << 11;
        }
        if name.is_some() {
            bits |= 1 << 14;
            if show {
                bits |= 1 << 15;
            }
        }
        let mut data = vec![json!({"ID": 0, "Payload": {"variant": 7, "value": {"Value": bits}}})];
        if let Some(n) = name {
            data.push(json!({"ID": 4, "Payload": {"variant": 4, "value": {"Value": n}}}));
        }
        if baby {
            data.push(json!({"ID": 38, "Payload": {"variant": 3, "value": {"Value": 0.5}}}));
        }
        ss.send(&[("SetActorData", json!({"Target Runtime ID": {"Actor Runtime ID": runtime}, "Actor Data": {"Data": data}}))]);
    }

    /// Java `set_equipment` → Bedrock armour (MobArmorEquipment) and held item (MobEquipment).
    /// Entries are `u8 slot (0x80 = more follow) | item`; slots 0 main hand, 1 off hand, 2 feet,
    /// 3 legs, 4 chest, 5 head, 6 body.
    fn equipment(&mut self, ss: &mut Session, p: &[u8]) {
        let Some(bridge) = self.bridge.clone() else { return };
        let mut r = Reader::new(p);
        let id = r.java_varint().unwrap_or(0);
        let Some(a) = self.actors.get(&id) else { return };
        let runtime = a.runtime;
        let mut slots = [None::<Value>, None, None, None, None, None, None];
        loop {
            let Ok(b) = r.u8() else { break };
            let Ok(s) = ab_java::slot::read(p, &mut r, bridge.custom_data_type) else { break };
            let d = crate::inventory::descriptor(bridge.items.get(s.item), s.count);
            if let Some(x) = slots.get_mut((b & 0x7f) as usize) {
                *x = Some(d);
            }
            if b & 0x80 == 0 {
                break;
            }
        }
        let empty = crate::inventory::descriptor(0, 0);
        let g = |i: usize| slots[i].clone().unwrap_or_else(|| empty.clone());
        if slots[2..].iter().any(Option::is_some) {
            ss.send(&[(
                "MobArmorEquipment",
                json!({"Target Runtime ID": {"Actor Runtime ID": runtime}, "Head": g(5), "Torso": g(4), "Legs": g(3), "Feet": g(2), "Body": g(6)}),
            )]);
        }
        if let Some(main) = slots[0].clone() {
            ss.send(&[(
                "MobEquipment",
                json!({"Target Runtime ID": {"Actor Runtime ID": runtime}, "Item": main, "Slot": 0, "Selected Slot": 0, "Container ID": 0}),
            )]);
        }
    }

    fn add(&mut self, ss: &mut Session, table: &EntityTable, p: &[u8]) {
        let mut r = Reader::new(p);
        let id = r.java_varint().unwrap_or(0);
        let uuid = r.bytes(16).map(|b| u128::from_be_bytes(b.try_into().unwrap())).unwrap_or(0);
        let kind = r.java_varint().unwrap_or(-1);
        let pos = (f64be(&mut r), f64be(&mut r), f64be(&mut r));
        let (pitch, yaw, head) = (r.u8().unwrap_or(0), r.u8().unwrap_or(0), r.u8().unwrap_or(0));
        let data = r.java_varint().unwrap_or(0);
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
        if identifier == "minecraft:falling_block" {
            // Which block it is (actor data 2, the variant), and no gravity: it goes where the server says.
            let block = self.bridge.as_ref().map(|b| b.blocks.get(data as u32)).unwrap_or(0);
            ss.send(&[(
                "SetActorData",
                json!({"Target Runtime ID": {"Actor Runtime ID": runtime}, "Actor Data": {"Data": [
                    {"ID": 0, "Payload": {"variant": 7, "value": {"Value": 1i64 << 35}}},
                    {"ID": 2, "Payload": {"variant": 2, "value": {"Value": block}}},
                ]}}),
            )]);
        }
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
