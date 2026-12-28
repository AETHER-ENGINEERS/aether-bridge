//! Generated content for Bedrock: the resource pack built from the server's mod jars, and the custom
//! block definitions StartGame carries (docs/DESIGN.md §4).
//!
//! Each custom block's definition is network NBT: `components` (material instances per face,
//! full-block geometry, collision and selection boxes, mining time), `menu_category`,
//! `molangVersion`, empty `permutations` and `properties`, and `vanilla_block_data.block_id`
//! (custom IDs start at 10000). The layout follows what servers send today (Geyser's custom block
//! code, MIT, read for the format only).

use ab_bedrock::nbt::{Tag, compound};
use ab_packgen::{CustomBlock, Pack};
use serde_json::{Value, json};

pub struct Generated {
    pub pack: Pack,
    /// "uuid_version", as packs are named on the wire.
    pub resource_name: String,
    pub version: String,
    pub sha256: Vec<u8>,
    /// StartGame Block Properties entries.
    pub block_properties: Vec<Value>,
}

fn material(texture: &str, render_method: &str) -> Tag {
    compound([
        ("ambient_occlusion", Tag::Float(1.0)),
        ("packed_bools", Tag::Byte(1)), // face dimming
        ("render_method", Tag::String(render_method.into())),
        ("texture", Tag::String(texture.into())),
    ])
}

fn floats(v: [f32; 3]) -> Tag {
    Tag::List(5, v.into_iter().map(Tag::Float).collect())
}

pub fn definition(b: &CustomBlock, index: u32) -> Tag {
    let any = b.faces.get("north").or_else(|| b.faces.values().next()).cloned().unwrap_or_default();
    let mut materials = vec![("*".to_string(), material(&any, b.render_method))];
    for (face, tex) in &b.faces {
        if *tex != any {
            materials.push((face.clone(), material(tex, b.render_method)));
        }
    }
    let components = compound([
        ("minecraft:material_instances", compound([("mappings", Tag::Compound(vec![])), ("materials", Tag::Compound(materials))])),
        ("minecraft:geometry", compound([("identifier", Tag::String("minecraft:geometry.full_block".into()))])),
        (
            "minecraft:collision_box",
            compound([
                ("enabled", Tag::Byte(1)),
                (
                    "boxes",
                    Tag::List(
                        10,
                        vec![compound([
                            ("minX", Tag::Float(0.0)),
                            ("minY", Tag::Float(0.0)),
                            ("minZ", Tag::Float(0.0)),
                            ("maxX", Tag::Float(16.0)),
                            ("maxY", Tag::Float(16.0)),
                            ("maxZ", Tag::Float(16.0)),
                        ])],
                    ),
                ),
            ]),
        ),
        ("minecraft:selection_box", compound([("enabled", Tag::Byte(1)), ("origin", floats([-8.0, 0.0, -8.0])), ("size", floats([16.0, 16.0, 16.0]))])),
        ("minecraft:destructible_by_mining", compound([("value", Tag::Float(1.5))])),
    ]);
    compound([
        ("components", components),
        ("menu_category", compound([("category", Tag::String("none".into())), ("group", Tag::String(String::new())), ("is_hidden_in_commands", Tag::Byte(0))])),
        ("molangVersion", Tag::Int(1)),
        ("permutations", Tag::List(10, vec![])),
        ("properties", Tag::List(10, vec![])),
        ("vanilla_block_data", compound([("block_id", Tag::Int(10_000 + index as i32))])),
    ])
}

/// A custom item's components: icon, name, stack size (Geyser's custom item layout, read for the
/// format only).
pub fn item_definition(item: &ab_packgen::CustomItem, id: i16) -> Tag {
    let props = compound([
        ("minecraft:icon", compound([("textures", compound([("default", Tag::String(item.icon.clone()))]))])),
        ("creative_category", Tag::Int(4)),
        ("max_stack_size", Tag::Int(64)),
        ("allow_off_hand", Tag::Byte(1)),
        ("hand_equipped", Tag::Byte(0)),
    ]);
    compound([
        ("name", Tag::String(item.name.clone())),
        ("id", Tag::Int(id as i32)),
        (
            "components",
            compound([
                ("item_properties", props),
                ("minecraft:display_name", compound([("value", Tag::String(item.display_name.clone()))])),
                ("minecraft:max_stack_size", compound([("value", Tag::Byte(64))])),
            ]),
        ),
    ])
}

/// Custom item IDs (above every vanilla one).
pub const FIRST_ITEM_ID: i16 = 20_000;

impl Generated {
    pub fn new(pack: Pack) -> Generated {
        use sha2::{Digest, Sha256};
        let version = format!("{}.{}.{}", pack.version[0], pack.version[1], pack.version[2]);
        let resource_name = format!("{}_{version}", ab_packgen::uuid_string(&pack.uuid));
        let sha256 = Sha256::digest(&pack.zip).to_vec();
        let block_properties = pack
            .blocks
            .iter()
            .enumerate()
            .map(|(i, b)| json!({"Block Name": b.name, "Block Definition": {"nbt": ab_bedrock::schema::hex(&definition(b, i as u32).to_network())}}))
            .collect();
        Generated { pack, resource_name, version, sha256, block_properties }
    }

    pub fn uuid_parts(&self) -> (u64, u64) {
        let u = &self.pack.uuid;
        (u64::from_be_bytes(u[..8].try_into().unwrap()), u64::from_be_bytes(u[8..].try_into().unwrap()))
    }
}
