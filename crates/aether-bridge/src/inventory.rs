//! The player's own inventory, Java → Bedrock, and the held slot both ways.
//!
//! Java window 0: 0 crafting result, 1–4 crafting grid, 5–8 armour (head to feet), 9–35 main,
//! 36–44 hotbar, 45 off hand. Bedrock: container 0 holds the hotbar (0–8) and main (9–35),
//! container 120 the armour (0–3), container 119 the off hand (0).

use crate::session::Session;
use ab_translate::items::ItemTable;
use ab_wire::Reader;
use serde_json::{Value, json};

pub const INVENTORY: u32 = 0;
pub const ARMOR: u32 = 120;
pub const OFFHAND: u32 = 119;

/// No NBT, nothing it can be placed on or break (`i16 0 | i32 0 | i32 0`).
const NO_USER_DATA: &str = "00000000000000000000";

pub fn descriptor(id: i16, count: i32) -> Value {
    if id == 0 || count <= 0 {
        return json!({"Id": 0, "Stack size": 0, "Aux value": 0, "Block Runtime Id": 0, "User Data Buffer": {"hex": ""}});
    }
    json!({"Id": id, "Stack size": count.min(u16::MAX as i32), "Aux value": 0, "Block Runtime Id": 0, "User Data Buffer": {"hex": NO_USER_DATA}})
}

/// The ItemRegistry packet: every Bedrock item by name and network ID.
pub fn registry(items: &ItemTable) -> Value {
    let list: Vec<Value> = items
        .registry
        .iter()
        .map(|i| match &i.components {
            None => json!({"Item Name": i.name, "Item Id": i.id, "Is Component Based": false, "Item Version": "Legacy", "Item Component Data": {"nbt": "0a0000"}}),
            Some(nbt) => json!({"Item Name": i.name, "Item Id": i.id, "Is Component Based": true, "Item Version": "DataDriven", "Item Component Data": {"nbt": ab_bedrock::schema::hex(nbt)}}),
        })
        .collect();
    json!({"Item Data": list})
}

/// Where a Java window-0 slot goes on Bedrock: (container, slot, container name).
fn bedrock_slot(java: i32) -> Option<(u32, u32, &'static str)> {
    Some(match java {
        5..=8 => (ARMOR, (java - 5) as u32, "ArmorContainer"),
        9..=35 => (INVENTORY, java as u32, "CombinedHotbarAndInventoryContainer"),
        36..=44 => (INVENTORY, (java - 36) as u32, "CombinedHotbarAndInventoryContainer"),
        45 => (OFFHAND, 0, "OffhandContainer"),
        _ => return None,
    })
}

pub struct Inventory {
    pub custom_data_type: i32,
    warned: bool,
}

impl Inventory {
    pub fn new(custom_data_type: i32) -> Inventory {
        Inventory { custom_data_type, warned: false }
    }

    fn read(&mut self, buf: &[u8], r: &mut Reader, items: &ItemTable) -> Option<(i16, i32)> {
        match ab_java::slot::read(buf, r, self.custom_data_type) {
            Ok(s) if s.count > 0 => Some((items.get(s.item), s.count)),
            Ok(_) => Some((0, 0)),
            Err(e) => {
                if !self.warned {
                    eprintln!("Can't read a Java item stack ({e:?}): is the companion up to date on the server?");
                    self.warned = true;
                }
                None
            }
        }
    }

    pub fn handle(&mut self, ss: &mut Session, items: &ItemTable, name: &str, p: &[u8]) -> bool {
        match name {
            "container_set_content" => {
                let mut r = Reader::new(p);
                let window = r.u8().unwrap_or(255);
                let _state = r.java_varint();
                if window != 0 {
                    return true; // open containers: later
                }
                let n = r.java_varint().unwrap_or(0);
                let mut main = vec![descriptor(0, 0); 36];
                let mut armor = vec![descriptor(0, 0); 4];
                let mut off = vec![descriptor(0, 0); 1];
                for java in 0..n {
                    let Some((id, count)) = self.read(p, &mut r, items) else { return true };
                    match bedrock_slot(java) {
                        Some((INVENTORY, s, _)) => main[s as usize] = descriptor(id, count),
                        Some((ARMOR, s, _)) => armor[s as usize] = descriptor(id, count),
                        Some((OFFHAND, _, _)) => off[0] = descriptor(id, count),
                        _ => {}
                    }
                }
                let empty = descriptor(0, 0);
                ss.send(&[
                    ("InventoryContent", json!({"Container Id": INVENTORY, "Slots": main, "Full Container Name": {"Container Name": "CombinedHotbarAndInventoryContainer"}, "Storage Item": empty})),
                    ("InventoryContent", json!({"Container Id": ARMOR, "Slots": armor, "Full Container Name": {"Container Name": "ArmorContainer"}, "Storage Item": empty})),
                    ("InventoryContent", json!({"Container Id": OFFHAND, "Slots": off, "Full Container Name": {"Container Name": "OffhandContainer"}, "Storage Item": empty})),
                ]);
            }
            "container_set_slot" => {
                let mut r = Reader::new(p);
                let window = r.u8().unwrap_or(255) as i8;
                let _state = r.java_varint();
                let slot = r.bytes(2).map(|b| i16::from_be_bytes(b.try_into().unwrap())).unwrap_or(-1) as i32;
                if window != 0 {
                    return true;
                }
                let Some((id, count)) = self.read(p, &mut r, items) else { return true };
                if let Some((container, s, cname)) = bedrock_slot(slot) {
                    ss.send(&[(
                        "InventorySlot",
                        json!({"Container Id": container, "Slot": s, "Full Container Name": {"Container Name": cname}, "Item": descriptor(id, count)}),
                    )]);
                }
            }
            "set_carried_item" => {
                let slot = p.first().copied().unwrap_or(0) as u32;
                ss.send(&[("PlayerHotbar", json!({"Selected Slot": slot, "Container ID": 0, "Should select slot?": true}))]);
            }
            _ => return false,
        }
        true
    }
}
