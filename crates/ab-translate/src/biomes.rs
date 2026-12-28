//! Java biomes → Bedrock biome IDs, from the companion's `export/biomes.json` and Mojang's Bedrock
//! biome list (`mojang-biomes.json`, a local copy). Mod biomes and unknown ones get plains.

use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

const RENAMES: &[(&str, &str)] = &[
    ("badlands", "mesa"),
    ("dark_forest", "roofed_forest"),
    ("end_barrens", "the_end"),
    ("end_highlands", "the_end"),
    ("end_midlands", "the_end"),
    ("small_end_islands", "the_end"),
    ("the_void", "the_end"),
    ("eroded_badlands", "mesa_bryce"),
    ("ice_spikes", "ice_plains_spikes"),
    ("mushroom_fields", "mushroom_island"),
    ("nether_wastes", "hell"),
    ("old_growth_birch_forest", "birch_forest_mutated"),
    ("old_growth_pine_taiga", "mega_taiga"),
    ("old_growth_spruce_taiga", "redwood_taiga_mutated"),
    ("snowy_beach", "cold_beach"),
    ("snowy_plains", "ice_plains"),
    ("snowy_taiga", "cold_taiga"),
    ("soul_sand_valley", "soulsand_valley"),
    ("sparse_jungle", "jungle_edge"),
    ("stony_shore", "stone_beach"),
    ("swamp", "swampland"),
    ("windswept_forest", "extreme_hills_plus_trees"),
    ("windswept_gravelly_hills", "extreme_hills_mutated"),
    ("windswept_hills", "extreme_hills"),
    ("windswept_savanna", "savanna_mutated"),
    ("wooded_badlands", "mesa_plateau_stone"),
];

pub struct BiomeTable {
    pub ids: Vec<i32>,
    pub plains: i32,
    pub mapped: usize,
    pub fallback: usize,
}

fn read(p: &Path) -> Result<Value, String> {
    serde_json::from_str(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?).map_err(|e| e.to_string())
}

impl BiomeTable {
    pub fn build(export_biomes: &Path, bedrock_biomes: &Path) -> Result<BiomeTable, String> {
        let b: HashMap<String, i32> = read(bedrock_biomes)?["data_items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| Some((x["name"].as_str()?.to_string(), x["id"].as_i64()? as i32)))
            .collect();
        let plains = b.get("minecraft:plains").copied().unwrap_or(1);
        let java = read(export_biomes)?;
        let java = java.as_array().cloned().unwrap_or_default();
        let max = java.iter().filter_map(|e| e["id"].as_i64()).max().unwrap_or(0) as usize;
        let mut t = BiomeTable { ids: vec![plains; max + 1], plains, mapped: 0, fallback: 0 };
        for e in &java {
            let (Some(id), Some(name)) = (e["id"].as_i64(), e["name"].as_str()) else { continue };
            let renamed = name
                .strip_prefix("minecraft:")
                .and_then(|p| RENAMES.iter().find(|(j, _)| *j == p))
                .map(|(_, r)| format!("minecraft:{r}"));
            match b.get(name).or_else(|| renamed.as_ref().and_then(|r| b.get(r))) {
                Some(&bid) => {
                    t.ids[id as usize] = bid;
                    t.mapped += 1;
                }
                None => t.fallback += 1,
            }
        }
        Ok(t)
    }

    pub fn get(&self, java: u32) -> i32 {
        self.ids.get(java as usize).copied().unwrap_or(self.plains)
    }
}
