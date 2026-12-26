# Aether Bridge

A Java ↔ Bedrock bridge, written from scratch. It lets Bedrock players (Xbox first) join modded Minecraft Java servers
(NeoForge 1.21.1, with big packs like ATM10 as the target) and see the modded content properly: Create, Mekanism and
Minecolonies first, then the rest of a pack, translated mod by mod with an AI-assisted pipeline. It's for mod creators,
modpack curators and server hosts who want console and phone players in their modded worlds, straight from GitHub. Part of
#OneMoment.

- [docs/RESEARCH.md](docs/RESEARCH.md): where the protocols stand in December 2026, with sources. In short: Bedrock dropped
  RakNet for NetherNet (WebRTC) in 1.26.60.
- [docs/DESIGN.md](docs/DESIGN.md): the architecture, vanilla translation, console joining, testing and the stack. Mod
  content is the backbone: each Java mod becomes a real generated Bedrock add-on (behaviour pack plus resource pack) that the
  bridge serves, validated with Mojang's own tools and BDS.
- [docs/ROADMAP.md](docs/ROADMAP.md): phases across 2027.

## Layout

| Path | What |
|---|---|
| `crates/ab-wire` | variable-length integers, strings and buffers shared by both protocols |
| `crates/ab-java` | Java protocol 767 and NeoForge client emulation |
| `crates/ab-bedrock` | Bedrock protocol, versioned tables (2259 today) |
| `crates/ab-nethernet` | NetherNet: HTTP signalling, fragment framing, LAN discovery |
| `crates/ab-translate` | the neutral world model and translators (`mods::<modid>`) |
| `crates/ab-packgen` | content manifest → a real Bedrock add-on per mod (BP + RP) and mapping tables |
| `crates/aether-bridge` | the proxy binary |
| `companion/` | aether-companion, the small NeoForge 1.21.1 mod (Java) that exports content data |
| `mappings/<modid>/` | per-mod mapping data (generated, then reviewed) |

## Build

Rust (edition 2024). From the repo root:

```
cargo test --workspace
```

If you build on a machine you're also playing or streaming on, run heavy builds at low priority.

## License

AETHER-ENGINEERS multiversal license ([LICENSE.md](LICENSE.md)). This code is ours, written from scratch. Outside libraries we
depend on keep their own licence notices, listed in [THIRD-PARTY.md](THIRD-PARTY.md). Other projects (Geyser, Hydraulic,
converters) were studied for knowledge only, and none of their code is here.
