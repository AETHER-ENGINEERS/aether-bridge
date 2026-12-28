//! Java items → Bedrock items, and the ItemRegistry the Bedrock client needs.
//!
//! Built at start-up from the companion's `export/items.json` (every Java item ID, modded ones
//! included) and Mojang's Bedrock item metadata (`mojang-items.json`, a local copy): each Bedrock
//! item's name and network ID. Java items with no Bedrock counterpart get a stand-in (a barrier
//! for now) and are counted, until Phase 3 generates them.

use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// Item renames beyond the block ones in [`crate::blocks::RENAMES`].
const ITEM_RENAMES: &[(&str, &str)] = &[
    ("item_frame", "frame"),
    ("glow_item_frame", "glow_frame"),
    ("map", "empty_map"),
    ("tipped_arrow", "arrow"),
    ("spectral_arrow", "arrow"),
    ("zombified_piglin_spawn_egg", "zombie_pigman_spawn_egg"),
    ("furnace_minecart", "minecart"),
    ("written_book", "writable_book"),
    ("knowledge_book", "book"),
];

pub struct BedrockItem {
    pub name: String,
    pub id: i16,
    /// Network NBT of a data-driven (custom) item's components; None for vanilla items.
    pub components: Option<Vec<u8>>,
}

pub struct ItemTable {
    /// Bedrock network ID per Java item ID (0 = air / nothing).
    pub ids: Vec<i16>,
    /// Every Bedrock item, for the ItemRegistry packet.
    pub registry: Vec<BedrockItem>,
    pub same_name: usize,
    pub renamed: usize,
    pub stand_in: usize,
    pub missing: Vec<String>,
    /// Java item name → Java item ID, for the stand-ins only.
    pub missing_ids: HashMap<String, usize>,
}

fn read(p: &Path) -> Result<Value, String> {
    serde_json::from_str(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?).map_err(|e| e.to_string())
}

impl ItemTable {
    pub fn build(export_items: &Path, bedrock_items: &Path) -> Result<ItemTable, String> {
        let b = read(bedrock_items)?;
        let mut by_name: HashMap<String, i16> = HashMap::new();
        let mut registry = Vec::new();
        for it in b["data_items"].as_array().into_iter().flatten() {
            let (Some(name), Some(id)) = (it["name"].as_str(), it["raw_id"].as_i64()) else { continue };
            by_name.insert(name.to_string(), id as i16);
            registry.push(BedrockItem { name: name.to_string(), id: id as i16, components: None });
        }
        let stand_in = by_name.get("minecraft:barrier").copied().unwrap_or(0);
        let java = read(export_items)?;
        let java = java.as_array().cloned().unwrap_or_default();
        let max = java.iter().filter_map(|e| e["id"].as_i64()).max().unwrap_or(0) as usize;
        let mut t = ItemTable { ids: vec![0; max + 1], registry, same_name: 0, renamed: 0, stand_in: 0, missing: Vec::new(), missing_ids: HashMap::new() };
        for e in &java {
            let (Some(id), Some(name)) = (e["id"].as_i64(), e["name"].as_str()) else { continue };
            if name == "minecraft:air" {
                continue;
            }
            if let Some(&b) = by_name.get(name) {
                t.ids[id as usize] = b;
                t.same_name += 1;
                continue;
            }
            let path = name.strip_prefix("minecraft:").unwrap_or("");
            let renamed = ITEM_RENAMES
                .iter()
                .chain(crate::blocks::RENAMES.iter())
                .filter(|(j, _)| *j == path)
                .map(|(_, b)| format!("minecraft:{b}"))
                .chain(
                    [
                        path.ends_with("_bed").then(|| "minecraft:bed".to_string()),
                        path.ends_with("_banner").then(|| "minecraft:banner".to_string()),
                    ]
                    .into_iter()
                    .flatten(),
                )
                .find_map(|c| by_name.get(&c).copied());
            match renamed {
                Some(b) => {
                    t.ids[id as usize] = b;
                    t.renamed += 1;
                }
                None => {
                    t.ids[id as usize] = stand_in;
                    t.stand_in += 1;
                    t.missing.push(name.to_string());
                    t.missing_ids.insert(name.to_string(), id as usize);
                }
            }
        }
        Ok(t)
    }

    /// Add a generated item and show `java_item` (a Java item name) as it.
    pub fn add_custom(&mut self, java_items: &HashMap<String, usize>, name: &str, id: i16, components: Vec<u8>) -> bool {
        let Some(&j) = java_items.get(name) else { return false };
        self.ids[j] = id;
        self.registry.push(BedrockItem { name: name.to_string(), id, components: Some(components) });
        self.stand_in -= 1;
        self.missing.retain(|m| m != name);
        true
    }

    pub fn get(&self, java_item: i32) -> i16 {
        self.ids.get(java_item.max(0) as usize).copied().unwrap_or(0)
    }
}
