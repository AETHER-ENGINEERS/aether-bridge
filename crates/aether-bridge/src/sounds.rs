//! Java sounds and particles → Bedrock's own vanilla ones.
//!
//! Bedrock plays a vanilla sound from a sound event name (`hurt`, `break`, `ambient`, …) plus the
//! mob or block it's about (LevelSoundEvent), and picks the right file from its own definitions.
//! So a Java sound event `entity.<mob>.<kind>` becomes `<kind>` for that mob, and
//! `block.<block>.<kind>` becomes `<kind>` with the block's ID. A short table covers the rest
//! (doors, chests, explosions, thunder, level-ups, pickups, clicks). Mod sounds: their recorded
//! files come later; a mod mob's sounds play as its stand-in's.
//!
//! Particles: Java `level_particles` names its particle type last, so the type is read without
//! knowing its options. Common ones map to Bedrock's vanilla particle effects.

use crate::session::Session;
use ab_wire::Reader;
use serde_json::{Value, json};
use std::collections::HashSet;

pub struct SoundTable {
    /// Java sound event registry ID → name.
    pub sounds: Vec<String>,
    /// Java particle type registry ID → name.
    pub particles: Vec<String>,
    /// Bedrock sound event names.
    pub bedrock_events: HashSet<String>,
}

fn names(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for e in v.as_array().into_iter().flatten() {
        let (Some(id), Some(n)) = (e["id"].as_u64(), e["name"].as_str()) else { continue };
        if out.len() <= id as usize {
            out.resize(id as usize + 1, String::new());
        }
        out[id as usize] = n.to_string();
    }
    out
}

impl SoundTable {
    pub fn load(export: &std::path::Path, protocol_docs: &std::path::Path) -> SoundTable {
        let read = |p: std::path::PathBuf| std::fs::read_to_string(p).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
        let sounds = names(&read(export.join("sound_events.json")));
        let particles = names(&read(export.join("particle_types.json")));
        let bedrock_events = read(protocol_docs.join("LevelSoundEvent.json"))["enum"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(String::from))
            .collect();
        SoundTable { sounds, particles, bedrock_events }
    }
}

/// Fixed Java sounds → (Bedrock level sound event, or PlaySound name).
const SPECIAL: &[(&str, Kind)] = &[
    ("entity.generic.explode", Kind::Event("explode")),
    ("entity.lightning_bolt.thunder", Kind::Event("thunder")),
    ("entity.player.levelup", Kind::Event("levelup")),
    ("entity.experience_orb.pickup", Kind::Named("random.orb")),
    ("entity.item.pickup", Kind::Named("random.pop")),
    ("ui.button.click", Kind::Named("random.click")),
    ("block.chest.open", Kind::Event("chest.open")),
    ("block.chest.close", Kind::Event("chest.closed")),
    ("block.ender_chest.open", Kind::Event("ender.chest.open")),
    ("block.ender_chest.close", Kind::Event("ender.chest.closed")),
    ("entity.arrow.shoot", Kind::Event("bow")),
    ("entity.arrow.hit", Kind::Event("bow.hit")),
    ("entity.generic.splash", Kind::Event("splash")),
    ("block.fire.extinguish", Kind::Event("extinguish.fire")),
    ("item.flintandsteel.use", Kind::Event("ignite")),
    ("entity.tnt.primed", Kind::Event("fuse")),
];

#[derive(Clone, Copy)]
enum Kind {
    Event(&'static str),
    Named(&'static str),
}

/// Java sound kinds → Bedrock sound event names.
fn kind(java: &str) -> &str {
    match java {
        "attack" => "attack.strong",
        "big_fall" => "fall.big",
        "small_fall" => "fall.small",
        k => k,
    }
}

pub struct Sounds;

impl Sounds {
    #[allow(clippy::too_many_arguments)]
    pub fn handle(
        ss: &mut Session,
        t: &SoundTable,
        name: &str,
        p: &[u8],
        entity_pos: &dyn Fn(i32) -> Option<(f64, f64, f64)>,
        mob: &dyn Fn(&str) -> Option<String>,
        block: &dyn Fn(&str) -> Option<i32>,
    ) -> bool {
        match name {
            "sound" | "sound_entity" => {
                let mut r = Reader::new(p);
                let holder = r.java_varint().unwrap_or(0);
                let sound = if holder == 0 {
                    let n = r.java_string().unwrap_or("").to_string();
                    if r.u8().unwrap_or(0) == 1 {
                        let _ = r.bytes(4);
                    }
                    n
                } else {
                    t.sounds.get((holder - 1) as usize).cloned().unwrap_or_default()
                };
                let _category = r.java_varint();
                let pos = if name == "sound" {
                    let i = |r: &mut Reader| r.bytes(4).map(|b| i32::from_be_bytes(b.try_into().unwrap()) as f64 / 8.0).unwrap_or(0.0);
                    (i(&mut r), i(&mut r), i(&mut r))
                } else {
                    let id = r.java_varint().unwrap_or(0);
                    match entity_pos(id) {
                        Some(p) => p,
                        None => return true,
                    }
                };
                let f = |r: &mut Reader| r.bytes(4).map(|b| f32::from_be_bytes(b.try_into().unwrap())).unwrap_or(1.0);
                let (volume, pitch) = (f(&mut r), f(&mut r));
                play(ss, t, &sound, pos, volume, pitch, mob, block);
                true
            }
            "level_event" => {
                // 2001: a block broke (data = its state): Bedrock's particles for it.
                let mut r = Reader::new(p);
                let ev = r.bytes(4).map(|b| i32::from_be_bytes(b.try_into().unwrap())).unwrap_or(0);
                let Ok(pb) = r.bytes(8) else { return true };
                let packed = i64::from_be_bytes(pb.try_into().unwrap());
                let data = r.bytes(4).map(|b| i32::from_be_bytes(b.try_into().unwrap())).unwrap_or(0);
                if ev == 2001 {
                    let (x, y, z) = ((packed >> 38) as i32, (packed << 52 >> 52) as i32, (packed << 26 >> 38) as i32);
                    let id = block(&format!("#state:{data}")).unwrap_or(0);
                    ss.send(&[("LevelEvent", json!({"Event Id": 2001, "Position": {"X": x as f32 + 0.5, "Y": y as f32 + 0.5, "Z": z as f32 + 0.5}, "Data": id}))]);
                }
                true
            }
            "level_particles" => {
                let mut r = Reader::new(p);
                let _long = r.u8();
                let d = |r: &mut Reader| r.bytes(8).map(|b| f64::from_be_bytes(b.try_into().unwrap())).unwrap_or(0.0);
                let (x, y, z) = (d(&mut r), d(&mut r), d(&mut r));
                let _ = r.bytes(4 * 4); // offsets, speed
                let count = r.bytes(4).map(|b| i32::from_be_bytes(b.try_into().unwrap())).unwrap_or(1);
                let ty = r.java_varint().unwrap_or(-1);
                let pname = t.particles.get(ty.max(0) as usize).cloned().unwrap_or_default();
                if let Some(effect) = particle(&pname) {
                    for _ in 0..count.clamp(1, 4) {
                        ss.send(&[(
                            "SpawnParticleEffect",
                            json!({"Dimension Id": 0, "Actor Id": {"Actor Unique ID": -1}, "Position": {"X": x, "Y": y, "Z": z}, "Effect Name": effect}),
                        )]);
                    }
                }
                true
            }
            _ => false,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn play(
    ss: &mut Session,
    t: &SoundTable,
    sound: &str,
    pos: (f64, f64, f64),
    volume: f32,
    pitch: f32,
    mob: &dyn Fn(&str) -> Option<String>,
    block: &dyn Fn(&str) -> Option<i32>,
) {
    let short = sound.strip_prefix("minecraft:").unwrap_or(sound);
    let event = |ss: &mut Session, ev: &str, data: i32, actor: &str| {
        ss.send(&[(
            "LevelSoundEvent",
            json!({
                "Sound Event": ev,
                "Position": {"X": pos.0, "Y": pos.1, "Z": pos.2},
                "Data": data,
                "Actor Identifier": actor,
                "Is Baby": false,
                "Is Global": false,
                "Actor Unique Id": -1,
            }),
        )]);
    };
    if let Some((_, k)) = SPECIAL.iter().find(|(j, _)| *j == short) {
        match *k {
            Kind::Event(e) => event(ss, e, -1, ""),
            Kind::Named(n) => ss.send(&[(
                "PlaySound",
                json!({"Name": n, "Position": {"X": (pos.0 * 8.0) as i32, "Y": (pos.1 * 8.0) as i32, "Z": (pos.2 * 8.0) as i32}, "Volume": volume, "Pitch": pitch}),
            )]),
        }
        return;
    }
    let parts: Vec<&str> = short.split('.').collect();
    match parts.as_slice() {
        ["entity", m, k @ ..] if !k.is_empty() => {
            let joined = k.join(".");
            let k = kind(&joined);
            if let (Some(actor), true) = (mob(&format!("minecraft:{m}")), t.bedrock_events.contains(k)) {
                event(ss, k, -1, &actor);
            }
        }
        ["block", b, k @ ..] if !k.is_empty() => {
            let joined = k.join(".");
            let k = kind(&joined);
            if t.bedrock_events.contains(k) {
                let id = block(&format!("minecraft:{b}")).unwrap_or(-1);
                event(ss, k, id, "");
            }
        }
        _ => {}
    }
}

/// Java particle types → Bedrock vanilla particle effects.
fn particle(java: &str) -> Option<&'static str> {
    Some(match java.strip_prefix("minecraft:").unwrap_or(java) {
        "flame" => "minecraft:basic_flame_particle",
        "soul_fire_flame" => "minecraft:blue_flame_particle",
        "smoke" | "large_smoke" => "minecraft:basic_smoke_particle",
        "campfire_cosy_smoke" | "campfire_signal_smoke" => "minecraft:campfire_smoke_particle",
        "heart" => "minecraft:heart_particle",
        "explosion" | "explosion_emitter" => "minecraft:huge_explosion_emitter",
        "poof" | "cloud" => "minecraft:explosion_particle",
        "crit" | "enchanted_hit" => "minecraft:critical_hit_emitter",
        "splash" => "minecraft:water_splash_particle",
        "bubble" => "minecraft:basic_bubble_particle",
        "portal" => "minecraft:basic_portal_particle",
        "note" => "minecraft:note_particle",
        "happy_villager" => "minecraft:villager_happy",
        "angry_villager" => "minecraft:villager_angry",
        "dust" => "minecraft:redstone_wire_dust_particle",
        "lava" => "minecraft:lava_particle",
        "drip_water" | "dripping_water" => "minecraft:water_drip_particle",
        "dripping_lava" => "minecraft:lava_drip_particle",
        "enchant" => "minecraft:enchanting_table_particle",
        "end_rod" => "minecraft:endrod",
        "totem_of_undying" => "minecraft:totem_particle",
        "witch" => "minecraft:witchspell_emitter",
        "snowflake" => "minecraft:snowflake_particle",
        "electric_spark" => "minecraft:electric_spark_particle",
        _ => return None,
    })
}
