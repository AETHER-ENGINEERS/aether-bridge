//! Java levels → Bedrock dimensions (docs/DESIGN.md §3.5).
//!
//! The vanilla Overworld, Nether and End keep Bedrock's own dimensions 0, 1 and 2 when their
//! heights are vanilla. Every other level (and a vanilla one made taller, such as OneMoment's
//! −512..512 worlds) becomes a Bedrock custom dimension with the same bounds: a definition in
//! DimensionData (bounds, void generator, a runtime ID from 10 up, the generated pack's UUID, a
//! default biome, clouds), sent before StartGame. Bedrock allows −512..512 at most.

use serde_json::{Map, Value, json};

#[derive(Clone, Debug)]
pub struct Level {
    pub name: String,
    pub min_y: i32,
    pub height: i32,
    /// Bedrock dimension runtime ID.
    pub bedrock: i32,
    pub custom: bool,
    pub effects: String,
}

pub struct Dimensions {
    pub levels: Vec<Level>,
}

impl Dimensions {
    pub fn load(levels_json: &Value) -> Dimensions {
        let mut levels = Vec::new();
        let mut next = 10;
        for l in levels_json.as_array().into_iter().flatten() {
            let name = l["name"].as_str().unwrap_or("").to_string();
            let min_y = l["min_y"].as_i64().unwrap_or(-64) as i32;
            let height = l["height"].as_i64().unwrap_or(384) as i32;
            let effects = l["effects"].as_str().unwrap_or("minecraft:overworld").to_string();
            let vanilla = match name.as_str() {
                "minecraft:overworld" if (min_y, height) == (-64, 384) => Some(0),
                "minecraft:the_nether" => Some(1),
                "minecraft:the_end" => Some(2),
                _ => None,
            };
            let (bedrock, custom) = match vanilla {
                Some(v) => (v, false),
                None => {
                    next += 1;
                    (next - 1, true)
                }
            };
            // Bedrock's limit: −512..512.
            let min_y = min_y.max(-512);
            let height = height.min(512 - min_y);
            levels.push(Level { name, min_y, height, bedrock, custom, effects });
        }
        Dimensions { levels }
    }

    pub fn by_name(&self, name: &str) -> Option<&Level> {
        self.levels.iter().find(|l| l.name == name)
    }

    /// The DimensionData packet: every custom dimension.
    pub fn packet(&self, pack: Option<(u64, u64)>) -> Value {
        let (msb, lsb) = pack.unwrap_or((0, 0));
        let mut defs = Map::new();
        for l in self.levels.iter().filter(|l| l.custom) {
            let space = l.effects == "minecraft:the_end";
            defs.insert(
                l.name.clone(),
                json!({
                    "Minimum Y": l.min_y,
                    "Height Range": l.height,
                    "Generator Type": "Void",
                    "Dimension Type": {"value": l.bedrock},
                    "Pack Id": {"Most Significant Bits": msb, "Least Significant Bits": lsb},
                    "Default Biome": if space { "minecraft:the_end" } else { "minecraft:plains" },
                    "Cloud Height": 192,
                    "Render Clouds": !space,
                }),
            );
        }
        json!({"Definitions": defs})
    }

    /// Sections Bedrock keeps for a level: all of a custom one; Bedrock's own heights otherwise
    /// (the Nether 0..128, the End 0..256, the Overworld −64..320).
    pub fn bedrock_sections(&self, l: &Level) -> usize {
        match (l.custom, l.bedrock) {
            (true, _) => (l.height / 16).max(1) as usize,
            (_, 1) => 8,
            (_, 2) => 16,
            _ => 24,
        }
    }
}
