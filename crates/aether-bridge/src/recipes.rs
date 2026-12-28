//! The server's crafting recipes for Bedrock's crafting grids (CraftingData), from the companion's
//! `export/crafting_recipes.json` (shaped and shapeless crafting; special recipes stay the server's).
//! Bedrock needs them to show a grid's result; the crafting itself is still the server's.

use ab_translate::items::ItemTable;
use serde_json::{Value, json};

fn uuid(id: &str) -> Value {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(id.as_bytes());
    json!({"Most Significant Bits": u64::from_be_bytes(h[..8].try_into().unwrap()), "Least Significant Bits": u64::from_be_bytes(h[8..16].try_into().unwrap())})
}

/// The CraftingData packet's value, and how many recipes it holds.
pub fn crafting_data(recipes: &Value, items: &ItemTable) -> (Value, usize) {
    let name_of = |id: i16| items.registry.iter().find(|i| i.id == id).map(|i| i.name.clone());
    let ingredient = |alts: &Value| -> Option<Value> {
        let list = alts.as_array()?;
        if list.is_empty() {
            return Some(json!({"Item Descriptor": {"variant": 0, "value": {}}, "StackSize": 0}));
        }
        let name = list.iter().filter_map(|j| j.as_i64()).map(|j| items.get(j as i32)).find(|&b| b != 0).and_then(name_of)?;
        Some(json!({"Item Descriptor": {"variant": 1, "value": {"Full Name": name, "Aux Value": 0}}, "StackSize": 1}))
    };
    let (mut shaped, mut shapeless) = (Vec::new(), Vec::new());
    let mut net = 1u32;
    for r in recipes.as_array().into_iter().flatten() {
        let id = r["id"].as_str().unwrap_or("");
        let result = items.get(r["result"].as_i64().unwrap_or(0) as i32);
        if result == 0 {
            continue;
        }
        let Some(ings) = r["ingredients"].as_array().map(|a| a.iter().map(ingredient).collect::<Option<Vec<_>>>()).flatten() else { continue };
        let results = json!([{"Id": result, "Stack size": r["count"].as_i64().unwrap_or(1), "Aux value": 0, "Block Runtime Id": 0, "User Data Buffer": {"hex": "00000000000000000000"}}]);
        let common = |extra: Value| {
            let mut v = json!({
                "Recipe Id": id,
                "Ingredients": ings,
                "Results": results,
                "UUID": uuid(id),
                "Tag": "crafting_table",
                "Priority": 0,
                "Unlocking Requirement": {"Unlocking Context": "AlwaysUnlocked"},
                "Net Id": {"Raw Id": net},
            });
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            v
        };
        match r["type"].as_str() {
            Some("shaped") => shaped.push(common(json!({"Width": r["width"], "Height": r["height"], "Assume Symmetry": true}))),
            Some("shapeless") => shapeless.push(common(json!({}))),
            _ => continue,
        }
        net += 1;
    }
    let n = shaped.len() + shapeless.len();
    (json!({"Shaped Recipes": shaped, "Shapeless Recipes": shapeless, "Clear Recipes": true}), n)
}
