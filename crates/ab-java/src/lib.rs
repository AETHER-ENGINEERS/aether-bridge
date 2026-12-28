//! Java Edition protocol 767 (1.21 / 1.21.1), written by us.
//!
//! Packet IDs come from Mojang's own packet report (`packets.json`, made by the 1.21.1 server jar's
//! data generator: `java -DbundlerMainClass=net.minecraft.data.Main -jar server.jar --reports`). Like
//! Mojang's Bedrock schemas, the report isn't in this repository: point [`PacketIds::load`] at yours.
//! Field layouts are ours, from the protocol as documented on minecraft.wiki.

pub mod chunk;
pub mod conn;
pub mod slot;
pub mod token;

use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

/// The one Java protocol version this bridge speaks: our pack runs 1.21.1.
pub const PROTOCOL_VERSION: i32 = 767;

/// Connection states of the Java protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum State {
    Handshake,
    Status,
    Login,
    Configuration,
    Play,
}

impl State {
    fn key(self) -> &'static str {
        match self {
            State::Handshake => "handshake",
            State::Status => "status",
            State::Login => "login",
            State::Configuration => "configuration",
            State::Play => "play",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    Clientbound,
    Serverbound,
}

/// Packet IDs by state, direction and name (`level_chunk_with_light`, without `minecraft:`).
pub struct PacketIds {
    by_name: HashMap<(State, Dir, String), i32>,
    by_id: HashMap<(State, Dir, i32), String>,
}

impl PacketIds {
    pub fn load(packets_json: impl AsRef<Path>) -> std::io::Result<PacketIds> {
        let text = std::fs::read_to_string(packets_json)?;
        let v: Value = serde_json::from_str(&text).map_err(std::io::Error::other)?;
        let mut by_name = HashMap::new();
        let mut by_id = HashMap::new();
        for state in [State::Handshake, State::Status, State::Login, State::Configuration, State::Play] {
            for (dir, key) in [(Dir::Clientbound, "clientbound"), (Dir::Serverbound, "serverbound")] {
                let Some(m) = v.get(state.key()).and_then(|p| p.get(key)).and_then(Value::as_object) else { continue };
                for (name, info) in m {
                    let id = info["protocol_id"].as_i64().unwrap_or(-1) as i32;
                    let short = name.trim_start_matches("minecraft:").to_string();
                    by_id.insert((state, dir, id), short.clone());
                    by_name.insert((state, dir, short), id);
                }
            }
        }
        Ok(PacketIds { by_name, by_id })
    }

    pub fn id(&self, state: State, dir: Dir, name: &str) -> i32 {
        *self.by_name.get(&(state, dir, name.to_string())).unwrap_or_else(|| panic!("no Java packet {name} in {state:?} {dir:?}"))
    }

    pub fn name(&self, state: State, dir: Dir, id: i32) -> Option<&str> {
        self.by_id.get(&(state, dir, id)).map(String::as_str)
    }
}
