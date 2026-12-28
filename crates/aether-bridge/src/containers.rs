//! Open containers (chests, furnaces, hoppers, mod machines) and moving items, Java ↔ Bedrock.
//!
//! Java opens a window (`open_screen`: window ID, menu type, title) and fills it
//! (`container_set_content`: the container's slots, then the player's 27 + 9). Bedrock shows a
//! container UI only for a container block it can see, so the bridge puts one where the player
//! clicked (a chest, or a furnace, hopper or dispenser when the menu is one), opens the UI on it,
//! and puts the real block back when the window closes. Mod menus show as a chest holding the
//! menu's slots in order (a double chest above 27).
//!
//! Moves come from Bedrock as item stack requests (take, place, swap, drop). Each becomes a Java
//! `container_click`; the server stays the truth and answers with the slots as they now are. We
//! answer the request with an error, so the client drops its own guess and shows the server's.

use crate::session::Session;
use ab_wire::{Reader, Writer};
use serde_json::{Value, json};

/// Bedrock window IDs for containers we open (1..=99; 0 is the player inventory).
fn bedrock_window(java: i32) -> u32 {
    (java.rem_euclid(99) + 1) as u32
}

#[derive(Clone, Copy, PartialEq)]
enum Ui {
    Merchant,
    Enchant,
    Anvil,
    Chest,
    Furnace(u32, &'static str),
    Hopper,
    Dispenser,
}

impl Ui {
    fn for_menu(name: &str) -> Ui {
        match name {
            "minecraft:furnace" => Ui::Furnace(2, "minecraft:furnace"),
            "minecraft:blast_furnace" => Ui::Furnace(27, "minecraft:blast_furnace"),
            "minecraft:smoker" => Ui::Furnace(28, "minecraft:smoker"),
            "minecraft:hopper" => Ui::Hopper,
            "minecraft:generic_3x3" => Ui::Dispenser,
            "minecraft:merchant" => Ui::Merchant,
            "minecraft:enchantment" => Ui::Enchant,
            "minecraft:anvil" => Ui::Anvil,
            _ => Ui::Chest,
        }
    }

    fn container_type(self) -> u32 {
        match self {
            Ui::Merchant => 15,
            Ui::Enchant => 3,
            Ui::Anvil => 5,
            Ui::Chest => 0,
            Ui::Furnace(t, _) => t,
            Ui::Hopper => 8,
            Ui::Dispenser => 6,
        }
    }

    fn block(self) -> &'static str {
        match self {
            Ui::Merchant | Ui::Chest => "minecraft:chest",
            Ui::Enchant => "minecraft:enchanting_table",
            Ui::Anvil => "minecraft:anvil",
            Ui::Furnace(_, b) => b,
            Ui::Hopper => "minecraft:hopper",
            Ui::Dispenser => "minecraft:dispenser",
        }
    }

    fn container_name(self) -> &'static str {
        match self {
            Ui::Merchant => "TradeIngredient1Container",
            Ui::Enchant => "EnchantingInputContainer",
            Ui::Anvil => "AnvilInputContainer",
            Ui::Chest => "LevelEntityContainer",
            Ui::Furnace(..) => "FurnaceIngredientContainer",
            Ui::Hopper => "LevelEntityContainer",
            Ui::Dispenser => "LevelEntityContainer",
        }
    }
}

pub struct Open {
    java: i32,
    ui: Ui,
    title: String,
    size: usize,
    positions: Vec<(i32, i32, i32)>,
    shown: bool,
    /// What the Bedrock side holds, per Java slot: (bedrock item, count).
    slots: Vec<(i16, i32)>,
}

pub struct Containers {
    /// Bedrock item ID → name, and Java item ID → Bedrock item ID (for trades).
    pub item_name: Box<dyn Fn(i16) -> String + Send>,
    pub java_item: Box<dyn Fn(i32) -> i16 + Send>,
    pub open: Option<Open>,
    state_id: i32,
    /// The block the player last clicked, and when.
    pub last_click: Option<((i32, i32, i32), std::time::Instant)>,
    /// The entity the player last used (a villager, a citizen, a shopkeeper), as a Bedrock ID.
    pub last_entity: Option<u64>,
    request_warned: bool,
    /// Enchanting: the level cost of each of the three choices (Java window properties 0–2).
    enchant_costs: [i32; 3],
}

/// Net IDs for enchanting choices (above any trade's).
const ENCHANT_NET_ID: u32 = 100_000;

fn block_pos(p: (i32, i32, i32)) -> Value {
    json!({"X": p.0, "Y": p.1, "Z": p.2})
}

impl Containers {
    pub fn new(item_name: Box<dyn Fn(i16) -> String + Send>, java_item: Box<dyn Fn(i32) -> i16 + Send>) -> Containers {
        Containers { item_name, java_item, open: None, state_id: 0, last_click: None, last_entity: None, request_warned: false, enchant_costs: [0; 3] }
    }

    /// Java → Bedrock. `menu_name` maps a Java menu type ID to its name; `restore` gives the block
    /// that's really at a position (to put back after a fake container block).
    #[allow(clippy::too_many_arguments)]
    pub fn from_java(
        &mut self,
        ss: &mut Session,
        name: &str,
        p: &[u8],
        menu_name: &dyn Fn(i32) -> String,
        read_slot: &mut dyn FnMut(&[u8], &mut Reader) -> Option<(i16, i32)>,
        player_pos: (i32, i32, i32),
        restore: &dyn Fn((i32, i32, i32)) -> i32,
    ) -> bool {
        match name {
            "open_screen" => {
                let mut r = Reader::new(p);
                let java = r.java_varint().unwrap_or(0);
                let menu = r.java_varint().unwrap_or(0);
                let start = r.position();
                let _ = ab_java::chunk::skip_network_nbt(&mut r);
                let title = crate::java::nbt_text(&p[start..r.position()]);
                self.close_bedrock(ss, restore, false);
                let ui = Ui::for_menu(&menu_name(menu));
                // Where the UI block goes: the block just clicked, or above the player's head.
                let base = match self.last_click {
                    Some((pos, t)) if t.elapsed().as_secs() < 3 => pos,
                    _ => (player_pos.0, player_pos.1 + 2, player_pos.2),
                };
                self.open = Some(Open { java, ui, title, size: 0, positions: vec![base], shown: false, slots: Vec::new() });
                true
            }
            "container_set_content" => {
                let mut r = Reader::new(p);
                let window = r.u8().unwrap_or(0) as i32;
                self.state_id = r.java_varint().unwrap_or(self.state_id);
                let Some(open) = self.open.as_mut().filter(|o| o.java == window && window != 0) else { return window != 0 };
                let n = r.java_varint().unwrap_or(0).max(0) as usize;
                let mut all = Vec::with_capacity(n);
                for _ in 0..n {
                    match read_slot(p, &mut r) {
                        Some(s) => all.push(s),
                        None => return true,
                    }
                }
                open.size = n.saturating_sub(36);
                open.slots = all[..open.size].to_vec();
                if !open.shown {
                    self.show(ss);
                }
                self.send_contents(ss);
                true
            }
            "container_set_slot" => {
                let mut r = Reader::new(p);
                let window = r.u8().unwrap_or(0) as i8 as i32;
                self.state_id = r.java_varint().unwrap_or(self.state_id);
                let slot = r.bytes(2).map(|b| i16::from_be_bytes(b.try_into().unwrap())).unwrap_or(-1) as i32;
                if window == -1 && slot == -1 {
                    // The cursor.
                    if let Some(s) = read_slot(p, &mut r) {
                        ss.send(&[(
                            "InventorySlot",
                            json!({"Container Id": 124, "Slot": 0, "Full Container Name": {"Container Name": "CursorContainer"}, "Item": crate::inventory::descriptor(s.0, s.1)}),
                        )]);
                    }
                    return true;
                }
                let Some(open) = self.open.as_mut().filter(|o| o.java == window && window != 0) else { return window != 0 };
                let Some(s) = read_slot(p, &mut r) else { return true };
                let slot = slot.max(0) as usize;
                if slot < open.size {
                    open.slots[slot] = s;
                    let cname = open.ui.container_name();
                    let win = bedrock_window(open.java);
                    ss.send(&[(
                        "InventorySlot",
                        json!({"Container Id": win, "Slot": slot, "Full Container Name": {"Container Name": cname}, "Item": crate::inventory::descriptor(s.0, s.1)}),
                    )]);
                }
                true
            }
            "container_set_data" => {
                // Enchanting table: properties 0–2 are the three choices' level costs.
                let mut r = Reader::new(p);
                let window = r.u8().unwrap_or(0) as i32;
                let prop = r.bytes(2).map(|b| i16::from_be_bytes(b.try_into().unwrap())).unwrap_or(-1);
                let value = r.bytes(2).map(|b| i16::from_be_bytes(b.try_into().unwrap())).unwrap_or(0);
                let enchanting = self.open.as_ref().map(|o| o.java == window && o.ui == Ui::Enchant).unwrap_or(false);
                if enchanting && (0..3).contains(&prop) {
                    self.enchant_costs[prop as usize] = value as i32;
                    self.enchant_options(ss);
                }
                true
            }
            "merchant_offers" => {
                self.trade_screen(ss, p, read_slot);
                true
            }
            "container_close" => {
                self.close_bedrock(ss, restore, true);
                true
            }
            _ => false,
        }
    }

    fn show(&mut self, ss: &mut Session) {
        let Some(open) = self.open.as_mut() else { return };
        if open.ui == Ui::Merchant {
            open.shown = true; // the trade screen opens with the offers (merchant_offers)
            return;
        }
        let base = open.positions[0];
        let double = open.ui == Ui::Chest && open.size > 27;
        if double {
            open.positions.push((base.0 + 1, base.1, base.2));
        }
        let id = ab_bedrock::world::block_hash(open.ui.block(), &[]);
        for &pos in &open.positions {
            ss.send(&[("UpdateBlock", json!({"Block Position": block_pos(pos), "Block Runtime ID": id as u32, "Flags": 3, "Layer": 0}))]);
        }
        // Name the container (and pair a double chest) through its block entity data.
        let mut tags = vec![("id", ab_bedrock::nbt::Tag::String(if open.ui == Ui::Chest { "Chest" } else { "Furnace" }.into()))];
        tags.push(("CustomName", ab_bedrock::nbt::Tag::String(open.title.clone())));
        if double {
            tags.push(("pairx", ab_bedrock::nbt::Tag::Int(base.0 + 1)));
            tags.push(("pairz", ab_bedrock::nbt::Tag::Int(base.2)));
            tags.push(("pairlead", ab_bedrock::nbt::Tag::Byte(1)));
        }
        let mut entries: Vec<(String, ab_bedrock::nbt::Tag)> = tags.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        entries.push(("x".into(), ab_bedrock::nbt::Tag::Int(base.0)));
        entries.push(("y".into(), ab_bedrock::nbt::Tag::Int(base.1)));
        entries.push(("z".into(), ab_bedrock::nbt::Tag::Int(base.2)));
        let nbt = ab_bedrock::nbt::Tag::Compound(entries).to_network();
        ss.send(&[
            ("BlockActorData", json!({"Block Position": block_pos(base), "Actor Data Tags": {"nbt": ab_bedrock::schema::hex(&nbt)}})),
            (
                "ContainerOpen",
                json!({"Container Id": bedrock_window(open.java), "Container Type": open.ui.container_type(), "Position": block_pos(base), "Target Actor ID": {"Actor Unique ID": -1}}),
            ),
        ]);
        open.shown = true;
    }

    /// The enchanting choices Java offers, as Bedrock's enchant options (Bedrock shows the cost;
    /// the enchantment itself is decided by the server when chosen).
    fn enchant_options(&self, ss: &mut Session) {
        let options: Vec<Value> = self
            .enchant_costs
            .iter()
            .enumerate()
            .filter(|(_, c)| **c > 0)
            .map(|(i, &c)| {
                json!({
                    "Cost": c.clamp(0, 255),
                    "Enchants": {"Slot": i as i32, "ItemEnchants": [[], [], []]},
                    "Enchant Name": format!("Choice {}", i + 1),
                    "Enchant Net Id": {"Raw Id": ENCHANT_NET_ID + i as u32},
                })
            })
            .collect();
        ss.send(&[("PlayerEnchantOptions", json!({"Options": options}))]);
    }

    /// Java `merchant_offers` → Bedrock's trade screen (UpdateTrade) with the offers as NBT.
    fn trade_screen(&mut self, ss: &mut Session, p: &[u8], read_slot: &mut dyn FnMut(&[u8], &mut Reader) -> Option<(i16, i32)>) {
        use ab_bedrock::nbt::{Tag, compound};
        let Some(open) = &self.open else { return };
        let mut r = Reader::new(p);
        let _window = r.java_varint();
        let n = r.java_varint().unwrap_or(0);
        let item_name = &self.item_name;
        let java_item = &self.java_item;
        let item = |id: i16, count: i32| {
            compound([
                ("Name", Tag::String(item_name(id))),
                ("Count", Tag::Byte(count.clamp(0, 127) as i8)),
                ("Damage", Tag::Int(0)),
            ])
        };
        let cost = |r: &mut Reader| -> Option<(i16, i32)> {
            let id = r.java_varint().ok()?;
            let count = r.java_varint().ok()?;
            let preds = r.java_varint().ok()?;
            if preds != 0 {
                return None; // the companion strips them; without it, we can't read on
            }
            Some((java_item(id), count))
        };
        let mut recipes = Vec::new();
        for i in 0..n {
            let Some((a, ac)) = cost(&mut r) else { return };
            let Some((s, sc)) = read_slot(p, &mut r) else { return };
            let b = if r.u8().unwrap_or(0) == 1 {
                let Some(b) = cost(&mut r) else { return };
                Some(b)
            } else {
                None
            };
            let _out_of_stock = r.u8();
            let i4 = |r: &mut Reader| r.bytes(4).map(|x| i32::from_be_bytes(x.try_into().unwrap())).unwrap_or(0);
            let (uses, max_uses, xp, special) = (i4(&mut r), i4(&mut r), i4(&mut r), i4(&mut r));
            let mult = r.bytes(4).map(|x| f32::from_be_bytes(x.try_into().unwrap())).unwrap_or(0.0);
            let demand = i4(&mut r);
            let mut entries = vec![
                ("buyA".to_string(), item(a, ac + special)),
                ("buyCountA".to_string(), Tag::Int(ac + special)),
                ("sell".to_string(), item(s, sc)),
                ("uses".to_string(), Tag::Int(uses)),
                ("maxUses".to_string(), Tag::Int(max_uses)),
                ("traderExp".to_string(), Tag::Int(xp)),
                ("rewardExp".to_string(), Tag::Byte(1)),
                ("priceMultiplierA".to_string(), Tag::Float(mult)),
                ("priceMultiplierB".to_string(), Tag::Float(0.0)),
                ("demand".to_string(), Tag::Int(demand)),
                ("tier".to_string(), Tag::Int(0)),
                ("netId".to_string(), Tag::Int(i + 1)),
            ];
            if let Some((bi, bc)) = b {
                entries.push(("buyB".into(), item(bi, bc)));
                entries.push(("buyCountB".into(), Tag::Int(bc)));
            }
            recipes.push(Tag::Compound(entries));
        }
        let level = r.java_varint().unwrap_or(1).max(1);
        let data = compound([("Recipes", Tag::List(10, recipes)), ("TierExpRequirements", Tag::List(10, vec![compound([("0", Tag::Int(0))])]))]);
        let villager = self.last_entity.unwrap_or(0) as i64;
        ss.send(&[(
            "UpdateTrade",
            json!({
                "Container Id": bedrock_window(open.java),
                "Type": 15,
                "Size": 0,
                "Trader Tier": level - 1,
                "Entity Unique Id": {"Actor Unique ID": villager},
                "Last Trading Player": {"Actor Unique ID": 1},
                "Display Name": open.title,
                "Use New Trade Screen": true,
                "Using Economy Trade": true,
                "Data": {"nbt": ab_bedrock::schema::hex(&data.to_network())},
            }),
        )]);
    }

    fn send_contents(&self, ss: &mut Session) {
        let Some(open) = &self.open else { return };
        let slots: Vec<Value> = open.slots.iter().map(|&(id, c)| crate::inventory::descriptor(id, c)).collect();
        ss.send(&[(
            "InventoryContent",
            json!({"Container Id": bedrock_window(open.java), "Slots": slots, "Full Container Name": {"Container Name": open.ui.container_name()}, "Storage Item": crate::inventory::descriptor(0, 0)}),
        )]);
    }

    fn close_bedrock(&mut self, ss: &mut Session, restore: &dyn Fn((i32, i32, i32)) -> i32, server: bool) {
        let Some(open) = self.open.take() else { return };
        if open.shown && server {
            ss.send(&[("ContainerClose", json!({"Container Id": bedrock_window(open.java), "Container Type": open.ui.container_type(), "Server Initiated Close": true}))]);
        }
        for pos in open.positions {
            let id = restore(pos);
            ss.send(&[("UpdateBlock", json!({"Block Position": block_pos(pos), "Block Runtime ID": id as u32, "Flags": 3, "Layer": 0}))]);
        }
    }

    /// The player closed the container on Bedrock.
    pub fn closed_by_player(&mut self, ss: &mut Session, out: &crate::java::JavaOut, restore: &dyn Fn((i32, i32, i32)) -> i32) {
        if let Some(open) = &self.open {
            let mut w = Writer::new();
            w.java_varint(open.java);
            out.send("container_close", &w.into_inner());
        }
        self.close_bedrock(ss, restore, false);
    }

    /// Java slot index in the open window (or the player inventory) for a Bedrock (container name, slot).
    fn java_slot(&self, container: u8, slot: u8) -> Option<i32> {
        let size = self.open.as_ref().map(|o| o.size as i32);
        let s = slot as i32;
        // Container names by value: 12 combined hotbar+inventory, 28 hotbar, 29 inventory,
        // 6 armour, 34 off hand, 7 level entity (chest), 24–26 furnace parts, 59 cursor.
        match (container, size) {
            (12 | 28 | 29, Some(n)) => Some(if s < 9 { n + 27 + s } else { n + s - 9 }),
            (12 | 28 | 29, None) => Some(if s < 9 { 36 + s } else { s }),
            (6, None) => Some(5 + s),
            (13, None) if (28..=31).contains(&s) => Some(1 + s - 28), // the inventory's 2×2 crafting grid
            (60, None) => Some(0),                                    // its result
            (34, None) => Some(45),
            (59, _) => None, // the cursor itself
            (22, Some(_)) | (0, Some(_)) => Some(0), // enchanting / anvil input
            (23, Some(_)) | (1, Some(_)) => Some(1), // enchanting lapis / anvil material
            (_, Some(_)) => Some(s),
            _ => None,
        }
    }

    /// Bedrock ItemStackRequest → Java clicks; answers each request with an error so the client
    /// takes the server's slots.
    pub fn requests(&mut self, ss: &mut Session, out: &crate::java::JavaOut, p: &[u8]) {
        let parsed = parse_requests(p);
        let Some(reqs) = parsed else {
            if !self.request_warned {
                self.request_warned = true;
                eprintln!("{}: an item stack request we can't read yet: {}", ss.who, ab_bedrock::schema::hex(&p[..p.len().min(96)]));
            }
            return;
        };
        let window = self.open.as_ref().map(|o| o.java).unwrap_or(0);
        let mut responses = Vec::new();
        for req in reqs {
            for a in &req.actions {
                let click = |slot: i32, button: i8, mode: i32| {
                    let mut w = Writer::new();
                    w.java_varint(window);
                    w.java_varint(self.state_id);
                    w.bytes(&(slot as i16).to_be_bytes());
                    w.u8(button as u8);
                    w.java_varint(mode);
                    w.java_varint(0); // no slot predictions: the server tells us
                    w.java_varint(0); // carried: empty guess
                    out.send("container_click", &w.into_inner());
                };
                match a.kind {
                    // Take: source → cursor. Place: cursor → destination. Swap: the two.
                    0 => {
                        if let Some(s) = self.java_slot(a.src.0, a.src.1) {
                            click(s, if a.amount_is_half { 1 } else { 0 }, 0);
                        }
                    }
                    1 => {
                        if let Some(d) = self.java_slot(a.dst.0, a.dst.1) {
                            if a.amount <= 1 {
                                click(d, 1, 0);
                            } else {
                                click(d, 0, 0);
                            }
                        }
                    }
                    2 => {
                        if let Some(s) = self.java_slot(a.src.0, a.src.1) {
                            click(s, 0, 0);
                        }
                    }
                    12 if self.open.as_ref().map(|o| o.ui == Ui::Enchant).unwrap_or(false) => {
                        // A choice at the enchanting table: Java's menu buttons 0–2.
                        let button = a.net.saturating_sub(ENCHANT_NET_ID) as i32;
                        let mut w = Writer::new();
                        w.java_varint(window);
                        w.java_varint(button);
                        out.send("container_button_click", &w.into_inner());
                        break;
                    }
                    15 if self.open.as_ref().map(|o| o.ui == Ui::Anvil).unwrap_or(false) => {
                        // The anvil's result: rename first if the player typed a name, then take it.
                        if let Some(name) = req.strings.first() {
                            let mut w = Writer::new();
                            w.java_string(name);
                            out.send("rename_item", &w.into_inner());
                        }
                        click(2, 0, 1);
                        break;
                    }
                    12 if self.open.is_none() => {
                        // The inventory's 2×2 grid: the items are already in Java's grid (the
                        // client's place actions); take the server's result, once per craft.
                        for _ in 0..a.times.max(1) {
                            click(0, 0, 0);
                        }
                        break;
                    }
                    12 if self.open.as_ref().map(|o| o.ui == Ui::Merchant).unwrap_or(false) => {
                        // A trade: choose it, then take the result into the inventory, once per craft.
                        let mut w = Writer::new();
                        w.java_varint(a.net as i32 - 1);
                        out.send("select_trade", &w.into_inner());
                        for _ in 0..a.times.max(1) {
                            click(2, 0, 1);
                        }
                        break;
                    }
                    3 => match self.java_slot(a.src.0, a.src.1) {
                        Some(s) => click(s, if a.amount > 1 { 1 } else { 0 }, 4),
                        None => click(-999, 0, 0), // drop what's on the cursor
                    },
                    _ => {}
                }
            }
            responses.push(json!({"Result": "Error", "Client Request Id": {"ID": req.id}}));
        }
        if !responses.is_empty() {
            ss.send(&[("ItemStackResponse", json!({"Responses": responses}))]);
        }
    }
}

struct Action {
    kind: u8,
    amount: u8,
    /// For crafts: the recipe network ID and how many times.
    net: u32,
    times: u8,
    amount_is_half: bool,
    src: (u8, u8),
    dst: (u8, u8),
}

struct Request {
    id: i32,
    actions: Vec<Action>,
    /// Text the client sent with the request (an anvil's new name).
    strings: Vec<String>,
}

fn zz(r: &mut Reader) -> Option<i32> {
    r.vari32().ok()
}

/// Slot info: `u8 container | optional u32 dynamic ID | u8 slot | signed varint net ID`.
fn slot_info(r: &mut Reader) -> Option<(u8, u8)> {
    let c = r.u8().ok()?;
    if r.u8().ok()? == 1 {
        r.bytes(4).ok()?;
    }
    let s = r.u8().ok()?;
    zz(r)?;
    Some((c, s))
}

/// Requests: `varuint count`, each `zigzag id | varuint action count | actions | strings | i32 origin`.
/// Each action starts with its type byte (Mojang's description), then that action's fields.
fn parse_requests(p: &[u8]) -> Option<Vec<Request>> {
    let mut r = Reader::new(p);
    let n = r.varu32().ok()?;
    let mut out = Vec::new();
    for _ in 0..n {
        let id = zz(&mut r)?;
        let count = r.varu32().ok()?;
        let mut actions = Vec::new();
        for _ in 0..count {
            let kind = r.u8().ok()?;
            let a = match kind {
                0 | 1 => {
                    let amount = r.u8().ok()?;
                    let src = slot_info(&mut r)?;
                    let dst = slot_info(&mut r)?;
                    Action { kind, amount, net: 0, times: 1, amount_is_half: false, src, dst }
                }
                2 => {
                    let src = slot_info(&mut r)?;
                    let dst = slot_info(&mut r)?;
                    Action { kind, amount: 0, net: 0, times: 1, amount_is_half: false, src, dst }
                }
                3 => {
                    let amount = r.u8().ok()?;
                    let src = slot_info(&mut r)?;
                    r.u8().ok()?;
                    Action { kind, amount, net: 0, times: 1, amount_is_half: false, src, dst: (0, 0) }
                }
                4 | 5 => {
                    let amount = r.u8().ok()?;
                    let src = slot_info(&mut r)?;
                    Action { kind, amount, net: 0, times: 1, amount_is_half: false, src, dst: (0, 0) }
                }
                6 => {
                    r.u8().ok()?;
                    Action { kind, amount: 0, net: 0, times: 1, amount_is_half: false, src: (0, 0), dst: (0, 0) }
                }
                12 | 14 => {
                    let net = r.varu32().ok()?;
                    let times = r.u8().ok()?;
                    Action { kind, amount: 0, net, times, amount_is_half: false, src: (0, 0), dst: (0, 0) }
                }
                15 => {
                    let net = r.varu32().ok()?;
                    r.bytes(4).ok()?; // filtered string index
                    Action { kind, amount: 0, net, times: 1, amount_is_half: false, src: (0, 0), dst: (0, 0) }
                }
                _ => return None, // other crafts: not read yet
            };
            actions.push(a);
        }
        let n_strings = r.varu32().ok()?;
        let mut strings = Vec::new();
        for _ in 0..n_strings {
            strings.push(r.bedrock_string().ok()?.to_string());
        }
        r.bytes(4).ok()?;
        out.push(Request { id, actions, strings });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_take_request() {
        // 1 request, id 3 (zigzag 6), 1 action: take 1 from (7, 0) net 0 to cursor (59, 0) net 0,
        // no strings, origin 0.
        let p = [1, 6, 1, 0, 1, 7, 0, 0, 0, 59, 0, 0, 0, 0, 0, 0, 0, 0];
        let r = parse_requests(&p).unwrap();
        assert_eq!(r[0].id, 3);
        assert_eq!(r[0].actions[0].src, (7, 0));
        assert_eq!(r[0].actions[0].dst, (59, 0));
    }
}

#[cfg(test)]
mod schema_cross_check {
    use super::*;

    /// A request built from Mojang's schema (one-byte action types, as the discriminator rule
    /// gives) reads the same with our hand-written reader.
    #[test]
    fn schema_request_matches_reader() {
        let Ok(d) = std::env::var("AB_PROTOCOL_DOCS") else { return };
        let s = ab_bedrock::schema::Schemas::open(d).unwrap();
        let slot = |c: &str, n: u8| json!({"Full container name.": {"Container Name": c}, "Slot": n, "Net Id Variant": 0});
        let v = json!({"Requests": [{
            "Client Request Id": {"ID": -3},
            "Actions": [
                {"variant": 0, "value": {"Amount": 5, "Source": slot("LevelEntityContainer", 2), "Destination": slot("CursorContainer", 0)}},
                {"variant": 1, "value": {"Amount": 1, "Source": slot("CursorContainer", 0), "Destination": slot("CombinedHotbarAndInventoryContainer", 9)}},
            ],
            "Strings To Filter": ["New name"],
            "StringsToFilterOrigin": 0,
        }]});
        let b = s.encode("ItemStackRequest", &v).expect("the schema encodes the request");
        let r = parse_requests(&b).expect("our reader reads the schema's bytes");
        assert_eq!(r[0].id, -3);
        assert_eq!(r[0].actions.len(), 2);
        assert_eq!((r[0].actions[0].kind, r[0].actions[0].amount, r[0].actions[0].src), (0, 5, (7, 2)));
        assert_eq!(r[0].actions[1].dst, (12, 9));
        assert_eq!(r[0].strings, vec!["New name".to_string()]);
    }
}
