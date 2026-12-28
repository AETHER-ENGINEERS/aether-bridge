//! Java block states → Bedrock network IDs (hashes), built at start-up from two inputs:
//! - the companion's `export/blockstates.json`: every Java state ID with its block and properties,
//!   modded blocks included;
//! - Mojang's Bedrock block metadata (`mojang-blocks.json` from Mojang/bedrock-samples, a local copy
//!   the operator downloads; it isn't in this repository): every Bedrock block and its states.
//!
//! Each Java state becomes a Bedrock block (same name, or a renamed one from [`bedrock_name`]) with
//! every Bedrock state filled from the Java properties ([`state_value`]) or its first value. A Java
//! block with no Bedrock counterpart gets a stand-in and is counted, so the gap stays visible.

use ab_bedrock::world::{StateValue, block_hash};
use serde_json::Value;
use std::collections::HashMap;

#[derive(Clone, Debug)]
enum Kind {
    Bool(Vec<bool>),
    Int(Vec<i32>),
    Str(Vec<String>),
}

pub struct BlockTable {
    /// Bedrock network ID per Java state ID.
    pub ids: Vec<i32>,
    pub exact_name: usize,
    pub renamed: usize,
    pub stand_in: usize,
    /// Java blocks that got a stand-in, with how many states each.
    pub missing: Vec<(String, usize)>,
    /// The Java state IDs (with their properties) of each stand-in block, so a generated Bedrock
    /// block can take them over.
    pub stand_in_states: HashMap<String, Vec<(u32, serde_json::Map<String, Value>)>>,
    /// Java block name → its first (default) state ID.
    pub first_state: HashMap<String, u32>,
    pub air: i32,
}

#[derive(Debug)]
pub enum TableError {
    Io(String, std::io::Error),
    Json(String, serde_json::Error),
}

fn load(path: &std::path::Path) -> Result<Value, TableError> {
    let t = std::fs::read_to_string(path).map_err(|e| TableError::Io(path.display().to_string(), e))?;
    serde_json::from_str(&t).map_err(|e| TableError::Json(path.display().to_string(), e))
}

/// Java names whose Bedrock block has another name. Patterns are tried after this list.
pub const RENAMES: &[(&str, &str)] = &[
    ("cave_air", "air"),
    ("void_air", "air"),
    ("moving_piston", "air"),
    ("bricks", "brick_block"),
    ("cobblestone_stairs", "stone_stairs"),
    ("magma_block", "magma"),
    ("melon", "melon_block"),
    ("nether_bricks", "nether_brick"),
    ("red_nether_bricks", "red_nether_brick"),
    ("dirt_path", "grass_path"),
    ("lily_pad", "waterlily"),
    ("jack_o_lantern", "lit_pumpkin"),
    ("cobweb", "web"),
    ("dead_bush", "deadbush"),
    ("kelp_plant", "kelp"),
    ("light_gray_glazed_terracotta", "silver_glazed_terracotta"),
    ("end_stone_bricks", "end_bricks"),
    ("end_stone_brick_stairs", "end_brick_stairs"),
    ("nether_quartz_ore", "quartz_ore"),
    ("note_block", "noteblock"),
    ("chain", "iron_chain"),
    ("comparator", "unpowered_comparator"),
    ("repeater", "unpowered_repeater"),
    ("attached_melon_stem", "melon_stem"),
    ("attached_pumpkin_stem", "pumpkin_stem"),
    ("beetroots", "beetroot"),
    ("big_dripleaf_stem", "big_dripleaf"),
    ("cave_vines_plant", "cave_vines_body_with_berries"),
    ("frogspawn", "frog_spawn"),
    ("flowering_azalea_leaves", "azalea_leaves_flowered"),
    ("water_cauldron", "cauldron"),
    ("lava_cauldron", "cauldron"),
    ("powder_snow_cauldron", "cauldron"),
    ("nether_portal", "portal"),
    ("piston_head", "piston_arm_collision"),
    ("oak_button", "wooden_button"),
    ("oak_door", "wooden_door"),
    ("oak_fence_gate", "fence_gate"),
    ("oak_pressure_plate", "wooden_pressure_plate"),
    ("oak_trapdoor", "trapdoor"),
    ("oak_sign", "standing_sign"),
    ("oak_wall_sign", "wall_sign"),
    ("terracotta", "hardened_clay"),
    ("slime_block", "slime"),
    ("snow_block", "snow"),
    ("snow", "snow_layer"),
    ("sugar_cane", "reeds"),
    ("spawner", "mob_spawner"),
    ("stonecutter", "stonecutter_block"),
    ("tripwire", "trip_wire"),
    ("powered_rail", "golden_rail"),
    ("prismarine_brick_stairs", "prismarine_bricks_stairs"),
    ("rooted_dirt", "dirt_with_roots"),
    ("twisting_vines_plant", "twisting_vines"),
    ("weeping_vines_plant", "weeping_vines"),
    ("tall_seagrass", "seagrass"),
    ("small_dripleaf", "small_dripleaf_block"),
    ("shulker_box", "undyed_shulker_box"),
    ("waxed_copper_block", "waxed_copper"),
    ("wall_torch", "torch"),
    ("soul_wall_torch", "soul_torch"),
    ("redstone_wall_torch", "redstone_torch"),
    ("stone_slab", "normal_stone_slab"),
    ("dark_oak_sign", "darkoak_standing_sign"),
    ("dark_oak_wall_sign", "darkoak_wall_sign"),
];

/// The Bedrock name for a Java block, if Bedrock has one.
fn bedrock_name(java: &str, known: &HashMap<String, Vec<(String, Kind)>>, props: &serde_json::Map<String, Value>) -> Option<(String, bool)> {
    let (ns, path) = java.split_once(':').unwrap_or(("minecraft", java));
    if known.contains_key(java) {
        return Some((java.to_string(), false));
    }
    if ns != "minecraft" {
        return None;
    }
    let lit = props.get("lit").and_then(Value::as_str) == Some("true");
    let powered = props.get("powered").and_then(Value::as_str) == Some("true");
    let mut candidates: Vec<String> = Vec::new();
    if let Some((_, b)) = RENAMES.iter().find(|(j, _)| *j == path) {
        let b = match (*b, lit, powered) {
            ("redstone_torch", false, _) => "unlit_redstone_torch",
            ("unpowered_repeater", _, true) => "powered_repeater",
            ("unpowered_comparator", _, true) => "powered_comparator",
            (b, _, _) => b,
        };
        candidates.push(b.to_string());
    }
    if let Some(w) = path.strip_suffix("_wall_hanging_sign") {
        candidates.push(format!("{w}_hanging_sign"));
    } else if let Some(w) = path.strip_suffix("_wall_sign") {
        candidates.push(format!("{w}_wall_sign"));
    } else if let Some(w) = path.strip_suffix("_sign") {
        candidates.push(format!("{w}_standing_sign"));
    }
    if path.ends_with("_wall_banner") {
        candidates.push("wall_banner".into());
    } else if path.ends_with("_banner") {
        candidates.push("standing_banner".into());
    }
    if path.ends_with("_bed") {
        candidates.push("bed".into());
    }
    if path.starts_with("potted_") {
        candidates.push("flower_pot".into());
    }
    if let Some(h) = path.strip_suffix("_wall_head").or_else(|| path.strip_suffix("_wall_skull")) {
        candidates.push(format!("{h}_head"));
        candidates.push(format!("{h}_skull"));
    }
    if path == "light" {
        let level = props.get("level").and_then(Value::as_str).unwrap_or("15");
        candidates.push(format!("light_block_{level}"));
    }
    candidates.into_iter().map(|c| format!("minecraft:{c}")).find(|c| known.contains_key(c)).map(|c| (c, true))
}

fn facing6(f: &str) -> Option<i32> {
    Some(match f {
        "down" => 0,
        "up" => 1,
        "north" => 2,
        "south" => 3,
        "west" => 4,
        "east" => 5,
        _ => return None,
    })
}

fn facing4(f: &str) -> Option<i32> {
    // Bedrock "direction": south 0, west 1, north 2, east 3.
    Some(match f {
        "south" => 0,
        "west" => 1,
        "north" => 2,
        "east" => 3,
        _ => return None,
    })
}

/// A Bedrock state's value from the Java properties, or None to use the state's first value.
fn state_value(bedrock: &str, kind: &Kind, j: &serde_json::Map<String, Value>) -> Option<StateOwned> {
    let p = |k: &str| j.get(k).and_then(Value::as_str);
    let b = |k: &str| p(k).map(|v| v == "true");
    let int = |k: &str| p(k).and_then(|v| v.parse::<i32>().ok());
    let v = match bedrock {
        "pillar_axis" | "portal_axis" => StateOwned::Str(p("axis")?.to_string()),
        "facing_direction" | "minecraft:facing_direction" => match kind {
            Kind::Int(_) => StateOwned::Int(facing6(p("facing")?)?),
            _ => StateOwned::Str(p("facing")?.to_string()),
        },
        "minecraft:cardinal_direction" | "minecraft:block_face" => StateOwned::Str(p("facing")?.to_string()),
        "weirdo_direction" => StateOwned::Int(match p("facing")? {
            "east" => 0,
            "west" => 1,
            "south" => 2,
            "north" => 3,
            _ => return None,
        }),
        "direction" => StateOwned::Int(facing4(p("facing")?)?),
        "upside_down_bit" => StateOwned::Bool(p("half")? == "top"),
        "minecraft:vertical_half" => StateOwned::Str(match (p("half"), p("type")) {
            (Some("top"), _) | (_, Some("top")) => "top".into(),
            _ => "bottom".into(),
        }),
        "upper_block_bit" => StateOwned::Bool(p("half")? == "upper"),
        "door_hinge_bit" => StateOwned::Bool(p("hinge")? == "right"),
        "head_piece_bit" => StateOwned::Bool(p("part")? == "head"),
        "occupied_bit" => StateOwned::Bool(b("occupied")?),
        "open_bit" => StateOwned::Bool(b("open")?),
        "powered_bit" | "button_pressed_bit" => StateOwned::Bool(b("powered")?),
        "persistent_bit" => StateOwned::Bool(b("persistent")?),
        "lit" => StateOwned::Bool(b("lit")?),
        "hanging" => StateOwned::Bool(b("hanging")?),
        "attached_bit" => StateOwned::Bool(b("attached")?),
        "in_wall_bit" => StateOwned::Bool(b("in_wall")?),
        "age" | "growth" => StateOwned::Int(int("age")?),
        "liquid_depth" => StateOwned::Int(int("level")?),
        "redstone_signal" => StateOwned::Int(int("power")?),
        "height" => StateOwned::Int(int("layers")? - 1),
        "ground_sign_direction" | "minecraft:sixteen_way_rotation" => StateOwned::Int(int("rotation")?),
        "candles" => StateOwned::Int(int("candles")? - 1),
        "minecraft:connection_north" => StateOwned::Bool(b("north")?),
        "minecraft:connection_south" => StateOwned::Bool(b("south")?),
        "minecraft:connection_east" => StateOwned::Bool(b("east")?),
        "minecraft:connection_west" => StateOwned::Bool(b("west")?),
        "minecraft:connection_up" => StateOwned::Bool(b("up")?),
        "minecraft:connection_down" => StateOwned::Bool(b("down")?),
        "wall_post_bit" => StateOwned::Bool(b("up")?),
        "wall_connection_type_north" | "wall_connection_type_south" | "wall_connection_type_east" | "wall_connection_type_west" => {
            let side = bedrock.rsplit('_').next().unwrap();
            StateOwned::Str(match p(side)? {
                "low" => "short",
                "tall" => "tall",
                _ => "none",
            }
            .into())
        }
        "minecraft:corner" => StateOwned::Str(p("shape")?.replace("straight", "none")),
        _ => return None,
    };
    // Only keep values the Bedrock state allows.
    let ok = match (&v, kind) {
        (StateOwned::Bool(x), Kind::Bool(a)) => a.contains(x),
        (StateOwned::Int(x), Kind::Int(a)) => a.contains(x),
        (StateOwned::Str(x), Kind::Str(a)) => a.contains(x),
        _ => false,
    };
    ok.then_some(v)
}

#[derive(Clone, Debug)]
enum StateOwned {
    Bool(bool),
    Int(i32),
    Str(String),
}

fn first(kind: &Kind) -> StateOwned {
    match kind {
        Kind::Bool(v) => StateOwned::Bool(v.first().copied().unwrap_or(false)),
        Kind::Int(v) => StateOwned::Int(v.first().copied().unwrap_or(0)),
        Kind::Str(v) => StateOwned::Str(v.first().cloned().unwrap_or_default()),
    }
}

impl BlockTable {
    pub fn build(export_blockstates: &std::path::Path, bedrock_blocks: &std::path::Path) -> Result<BlockTable, TableError> {
        let b = load(bedrock_blocks)?;
        let mut kinds: HashMap<String, Kind> = HashMap::new();
        for p in b["block_properties"].as_array().into_iter().flatten() {
            let name = p["name"].as_str().unwrap_or("").to_string();
            let vals = p["values"].as_array().cloned().unwrap_or_default();
            let k = match p["type"].as_str() {
                Some("bool") => Kind::Bool(vals.iter().filter_map(|v| v["value"].as_bool()).collect()),
                Some("int") => Kind::Int(vals.iter().filter_map(|v| v["value"].as_i64().map(|x| x as i32)).collect()),
                _ => Kind::Str(vals.iter().filter_map(|v| v["value"].as_str().map(String::from)).collect()),
            };
            kinds.insert(name, k);
        }
        let mut known: HashMap<String, Vec<(String, Kind)>> = HashMap::new();
        for d in b["data_items"].as_array().into_iter().flatten() {
            let props = d["properties"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| p["name"].as_str())
                .filter_map(|n| kinds.get(n).map(|k| (n.to_string(), k.clone())))
                .collect();
            known.insert(d["name"].as_str().unwrap_or("").to_string(), props);
        }

        let states = load(export_blockstates)?;
        let states = states.as_array().cloned().unwrap_or_default();
        let max_id = states.iter().filter_map(|s| s["id"].as_u64()).max().unwrap_or(0) as usize;
        let air = block_hash("minecraft:air", &[]);
        let stand_in = block_hash("minecraft:stone", &[]);
        let mut t = BlockTable { ids: vec![air; max_id + 1], exact_name: 0, renamed: 0, stand_in: 0, missing: Vec::new(), stand_in_states: HashMap::new(), first_state: HashMap::new(), air };
        let mut missing: HashMap<String, usize> = HashMap::new();
        for s in &states {
            let id = s["id"].as_u64().unwrap_or(0) as usize;
            let jname = s["name"].as_str().unwrap_or("");
            let empty = serde_json::Map::new();
            let jprops = s["props"].as_object().unwrap_or(&empty);
            let e = t.first_state.entry(jname.to_string()).or_insert(id as u32);
            *e = (*e).min(id as u32);
            let Some((bname, renamed)) = bedrock_name(jname, &known, jprops) else {
                *missing.entry(jname.to_string()).or_default() += 1;
                t.stand_in_states.entry(jname.to_string()).or_default().push((id as u32, jprops.clone()));
                t.stand_in += 1;
                t.ids[id] = stand_in;
                continue;
            };
            if renamed {
                t.renamed += 1;
            } else {
                t.exact_name += 1;
            }
            let values: Vec<(String, StateOwned)> = known[&bname]
                .iter()
                .map(|(n, k)| (n.clone(), state_value(n, k, jprops).unwrap_or_else(|| first(k))))
                .collect();
            let refs: Vec<(&str, StateValue)> = values
                .iter()
                .map(|(n, v)| {
                    (
                        n.as_str(),
                        match v {
                            StateOwned::Bool(x) => StateValue::Bool(*x),
                            StateOwned::Int(x) => StateValue::Int(*x),
                            StateOwned::Str(x) => StateValue::Str(x),
                        },
                    )
                })
                .collect();
            t.ids[id] = block_hash(&bname, &refs);
        }
        let mut m: Vec<(String, usize)> = missing.into_iter().collect();
        m.sort();
        t.missing = m;
        Ok(t)
    }

    /// Show every state of a stand-in Java block as `bedrock` instead (a generated custom block).
    /// Returns how many states moved.
    pub fn take_over(&mut self, java_block: &str, bedrock: &dyn Fn(u32) -> i32) -> usize {
        let Some(states) = self.stand_in_states.remove(java_block) else { return 0 };
        for (s, _) in &states {
            self.ids[*s as usize] = bedrock(*s);
        }
        self.stand_in -= states.len();
        self.missing.retain(|(n, _)| n != java_block);
        states.len()
    }

    pub fn get(&self, java_state: u32) -> i32 {
        self.ids.get(java_state as usize).copied().unwrap_or(self.air)
    }
}
