//! aether-bridge: Bedrock client <-> bridge <-> Java (NeoForge 1.21.1) server. See docs/DESIGN.md.
//!
//! Commands:
//! - `aether-bridge decode <Packet> <hex>`: decode one Bedrock payload with the schemas.
//! - `aether-bridge listen`: log NetherNet LAN discovery traffic on UDP 7551, decrypted.
//! - `aether-bridge probe [host]`: act as a client against a LAN host and report each step.
//! - `aether-bridge serve`: announce on the LAN and let Bedrock clients join the bridge's own world.
//!
//! Mojang's protocol schemas are read from `AB_PROTOCOL_DOCS` (the `json/` folder of a local copy
//! of Mojang/bedrock-protocol-docs).

mod auth;
mod containers;
mod custom;
mod dimensions;
mod entities;
mod inventory;
mod java;
mod listen;
mod probe;
mod recipes;
mod relay;
mod serve;
mod session;
mod sounds;

/// The Bedrock release the schemas and the world card name.
pub const GAME_VERSION: &str = "1.26.71";

pub fn schemas() -> ab_bedrock::schema::Schemas {
    let dir = std::env::var("AB_PROTOCOL_DOCS").unwrap_or_else(|_| {
        eprintln!("Set AB_PROTOCOL_DOCS to the json/ folder of a local Mojang/bedrock-protocol-docs copy.");
        std::process::exit(2)
    });
    ab_bedrock::schema::Schemas::open(dir).unwrap_or_else(|e| {
        eprintln!("Can't read the schemas: {e}");
        std::process::exit(2)
    })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("decode") if args.len() == 3 => {
            let s = schemas();
            let bytes = ab_bedrock::schema::unhex(&args[2]).expect("hex");
            match s.decode(&args[1], &bytes) {
                Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap()),
                Err(e) => {
                    eprintln!("decode failed: {e}");
                    std::process::exit(1)
                }
            }
        }
        Some("listen") => listen::run(),
        Some("blocks") if args.len() == 3 => {
            let t = ab_translate::blocks::BlockTable::build(args[1].as_ref(), args[2].as_ref()).expect("block table");
            println!(
                "{} Java states: {} same name, {} renamed, {} stand-ins",
                t.ids.len(),
                t.exact_name,
                t.renamed,
                t.stand_in
            );
            for (name, n) in &t.missing {
                println!("  stand-in: {name} ({n} states)");
            }
        }
        Some("probe") => probe::run(args.get(1).cloned()),
        Some("serve") => serve::run(serve::Config {
            server_name: std::env::var("AB_SERVER_NAME").unwrap_or_else(|_| "Aether Bridge".into()),
            level_name: "Aether Bridge".into(),
            max_players: 10,
        }),
        _ => println!(
            "aether-bridge {}: Java protocol {}, Bedrock protocols {:?}.\nCommands: decode <Packet> <hex> | listen | serve | probe [host]",
            env!("CARGO_PKG_VERSION"),
            ab_java::PROTOCOL_VERSION,
            ab_bedrock::KNOWN_PROTOCOLS
        ),
    }
}
