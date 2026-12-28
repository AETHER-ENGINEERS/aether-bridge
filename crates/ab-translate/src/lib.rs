//! The neutral world model and the translators (docs/DESIGN.md §3.1, §4).
//!
//! Java and Bedrock each decode into these types and encode from them; per-mod translators
//! (`mods::<modid>`) work only on this model, never on packets.

pub mod biomes;
pub mod blocks;
pub mod items;

pub mod mods {
    //! One module per mod that needs code beyond its mapping data (mappings/<modid>/).
    //! First: create, mekanism, minecolonies.
}

/// A block state in the bridge's own numbering (built from the server's registries at startup).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlockState(pub u32);

/// How faithfully a mod's content shows on Bedrock (the status board, docs/DESIGN.md §4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fidelity {
    Exact,
    Static,
    StandIn,
    Missing,
}
