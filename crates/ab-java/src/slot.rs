//! Java item stacks on the wire (1.21.1): `varint count`, then if above 0 `varint item | varint
//! components added | varint components removed | each added: varint type, data | each removed:
//! varint type`. For bridge players the companion sends only `minecraft:custom_data` (NBT), so
//! that's the one component read here; any other is an error, because its size is unknown.

use ab_wire::{Reader, WireError};

#[derive(Debug, Clone, Default)]
pub struct Slot {
    pub count: i32,
    pub item: i32,
    /// The custom_data NBT as sent (Java network NBT), if present.
    pub custom_data: Option<Vec<u8>>,
}

#[derive(Debug)]
pub enum SlotError {
    Wire(WireError),
    /// A component other than custom_data: the companion isn't simplifying stacks.
    UnknownComponent(i32),
}

impl From<WireError> for SlotError {
    fn from(e: WireError) -> Self {
        SlotError::Wire(e)
    }
}

/// Read one stack. `buf` is the buffer `r` reads from (to keep the NBT's bytes).
pub fn read(buf: &[u8], r: &mut Reader, custom_data_type: i32) -> Result<Slot, SlotError> {
    let count = r.java_varint()?;
    if count <= 0 {
        return Ok(Slot::default());
    }
    let item = r.java_varint()?;
    let added = r.java_varint()?;
    let removed = r.java_varint()?;
    let mut custom_data = None;
    for _ in 0..added {
        let t = r.java_varint()?;
        if t != custom_data_type {
            return Err(SlotError::UnknownComponent(t));
        }
        let start = r.position();
        crate::chunk::skip_network_nbt(r)?;
        custom_data = Some(buf[start..r.position()].to_vec());
    }
    for _ in 0..removed {
        r.java_varint()?;
    }
    Ok(Slot { count, item, custom_data })
}
