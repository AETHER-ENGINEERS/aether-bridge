//! Generated content for Bedrock: the resource pack built from the server's mod jars, and the custom
//! block definitions StartGame carries (docs/DESIGN.md §4).
//!
//! Each custom block's definition is network NBT: `components` (material instances per face,
//! full-block geometry, collision and selection boxes, mining time), `menu_category`,
//! `molangVersion`, empty `permutations` and `properties`, and `vanilla_block_data.block_id`
//! (custom IDs start at 10000). The layout follows what servers send today (Geyser's custom block
//! code, MIT, read for the format only).

use ab_bedrock::nbt::{Tag, compound};
use ab_packgen::{CustomBlock, Pack, Variant};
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

/// A variant's index as base-16 digits, one Bedrock property each (a property holds at most 16
/// values): `ab:v0`, `ab:v1`, …
pub fn digits(index: usize, count: usize) -> Vec<(String, i32)> {
    let mut n = 1;
    let mut places = 0;
    while n < count {
        n *= 16;
        places += 1;
    }
    (0..places).map(|j| (format!("ab:v{j}"), ((index / 16usize.pow(j as u32)) % 16) as i32)).collect()
}

/// The network ID of a custom block in a given variant.
pub fn variant_hash(name: &str, index: usize, count: usize) -> i32 {
    let d = digits(index, count);
    let states: Vec<(&str, ab_bedrock::world::StateValue)> = d.iter().map(|(k, v)| (k.as_str(), ab_bedrock::world::StateValue::Int(*v))).collect();
    ab_bedrock::world::block_hash(name, &states)
}

fn variant_components(v: &Variant) -> Tag {
    let materials: Vec<(String, Tag)> = v.materials.iter().map(|(k, t)| (k.clone(), material(t, v.render_method))).collect();
    // Bedrock mirrors x for block boxes: Java min..max x becomes 16 − max .. 16 − min.
    let (lo, hi) = v.bounds;
    let (min_x, max_x) = (16.0 - hi[0], 16.0 - lo[0]);
    let size = [max_x - min_x, hi[1] - lo[1], hi[2] - lo[2]];
    let quarter = |deg: i32| (deg.rem_euclid(360) / 90) as i32;
    compound([
        ("minecraft:material_instances", compound([("mappings", Tag::Compound(vec![])), ("materials", Tag::Compound(materials))])),
        ("minecraft:geometry", compound([("identifier", Tag::String(v.geometry.clone()))])),
        (
            "minecraft:collision_box",
            compound([
                ("enabled", Tag::Byte(1)),
                (
                    "boxes",
                    Tag::List(
                        10,
                        vec![compound([
                            ("minX", Tag::Float(min_x)),
                            ("minY", Tag::Float(lo[1])),
                            ("minZ", Tag::Float(lo[2])),
                            ("maxX", Tag::Float(max_x)),
                            ("maxY", Tag::Float(hi[1])),
                            ("maxZ", Tag::Float(hi[2])),
                        ])],
                    ),
                ),
            ]),
        ),
        ("minecraft:selection_box", compound([("enabled", Tag::Byte(1)), ("origin", floats([min_x - 8.0, lo[1], lo[2] - 8.0])), ("size", floats(size))])),
        (
            "minecraft:transformation",
            compound([
                ("RX", Tag::Int(quarter(v.rotation.0))),
                ("RY", Tag::Int(quarter(360 - v.rotation.1))),
                ("RZ", Tag::Int(0)),
                ("SX", Tag::Float(1.0)),
                ("SY", Tag::Float(1.0)),
                ("SZ", Tag::Float(1.0)),
                ("TX", Tag::Float(0.0)),
                ("TY", Tag::Float(0.0)),
                ("TZ", Tag::Float(0.0)),
            ]),
        ),
        ("minecraft:destructible_by_mining", compound([("value", Tag::Float(1.5))])),
    ])
}

pub fn definition(b: &CustomBlock, index: u32) -> Tag {
    let n = b.variants.len();
    let places = digits(0, n).len();
    let properties: Vec<Tag> = (0..places)
        .map(|j| {
            let max = ((n - 1) / 16usize.pow(j as u32)).min(15) as i32;
            compound([("name", Tag::String(format!("ab:v{j}"))), ("enum", Tag::List(3, (0..=max).map(Tag::Int).collect()))])
        })
        .collect();
    let permutations: Vec<Tag> = if n > 1 {
        b.variants
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let cond = digits(i, n).iter().map(|(k, d)| format!("q.block_state('{k}') == {d}")).collect::<Vec<_>>().join(" && ");
                compound([("condition", Tag::String(cond)), ("components", variant_components(v))])
            })
            .collect()
    } else {
        vec![]
    };
    compound([
        ("components", variant_components(&b.variants[0])),
        ("menu_category", compound([("category", Tag::String("none".into())), ("group", Tag::String(String::new())), ("is_hidden_in_commands", Tag::Byte(0))])),
        ("molangVersion", Tag::Int(1)),
        ("permutations", Tag::List(10, permutations)),
        ("properties", Tag::List(10, properties)),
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
