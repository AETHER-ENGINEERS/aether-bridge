//! aether-bridge: Bedrock client <-> bridge <-> Java (NeoForge 1.21.1) server. See docs/DESIGN.md.

fn main() {
    println!(
        "aether-bridge {}: Java protocol {}, Bedrock protocols {:?}. Nothing to run yet (Phase 0).",
        env!("CARGO_PKG_VERSION"),
        ab_java::PROTOCOL_VERSION,
        ab_bedrock::KNOWN_PROTOCOLS
    );
}
