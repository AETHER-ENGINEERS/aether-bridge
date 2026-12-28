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
| `crates/ab-bedrock` | Bedrock protocol: schema-driven codec, batches, the flat world (2259 today) |
| `crates/ab-nethernet` | NetherNet: LAN discovery and signalling, WebRTC sessions, fragment framing |
| `crates/ab-translate` | the neutral world model and translators (`mods::<modid>`) |
| `crates/ab-packgen` | content manifest → a real Bedrock add-on per mod (BP + RP) and mapping tables |
| `crates/aether-bridge` | the proxy binary |
| `companion/` | aether-companion, the small NeoForge 1.21.1 mod (Java) that exports content data |
| `mappings/<modid>/` | per-mod mapping data (generated, then reviewed) |

## Build

Rust (edition 2024). On Windows use the MSVC toolchain (`rustup default stable-x86_64-pc-windows-msvc`). From the repo root:

```
cargo test --workspace
```

If you build on a machine you're also playing or streaming on, run heavy builds at low priority.

## Run (Phase 1: the bridge's own world)

1. Get Mojang's protocol schemas. They're Mojang's, under the Minecraft EULA, so they aren't in this repo:
   `git clone --depth 1 https://github.com/Mojang/bedrock-protocol-docs`, then set `AB_PROTOCOL_DOCS` to its `json/`
   folder. Match its version to your clients (1.26.71, protocol 2259, today).
2. `cargo run --release -p aether-bridge -- serve`. The bridge answers LAN discovery on UDP 7551, and each player gets a UDP
   port of their own. Allow `aether-bridge` through the firewall for UDP on private networks.
3. On a console, phone or PC on the same network: Play → Friends → LAN Games → "Aether Bridge". `AB_SERVER_NAME` changes
   the name.

### Bridge mode (Phase 2: a real Java server)

1. Put the companion (`companion/`, built with `gradlew build`) in the NeoForge server's `mods/` and start the server once.
   It writes `aether-companion/secret.txt` and `aether-companion/export/`.
2. Get Mojang's two other data files (also theirs, also kept out of this repo): the Java packet report, made by the 1.21.1
   server jar (`java -DbundlerMainClass=net.minecraft.data.Main -jar server.jar --reports`, giving `reports/packets.json`),
   and `metadata/vanilladata_modules/mojang-blocks.json` from Mojang/bedrock-samples.
3. Set `AB_JAVA_SERVER` (host:port), `AB_COMPANION_DIR` (the server's `aether-companion` folder, or a copy of it),
   `AB_JAVA_REPORTS` (the `packets.json`) and `AB_BEDROCK_BLOCKS` (the `mojang-blocks.json`), then `serve` as above.
   Bedrock players join from LAN Games and arrive on the Java server.

Mod content: set `AB_MODS_DIR` to the server's `mods/` folder and the bridge builds a Bedrock resource pack from the mods'
own block models and textures at start, sends it to each Bedrock player, and defines a Bedrock block for each mod block
(textured full cubes for now). The pack holds the mods' textures, so it's built on your machine and never published;
`AB_OUT_DIR` saves a copy (`aether-bridge-content.mcpack`) to look at. Faces that use vanilla Java textures point at the
client's own Bedrock textures by path: put Mojang's `resource_pack/blocks.json` (as `bedrock-blocks-rp.json`) and
`resource_pack/textures/terrain_texture.json` from Mojang/bedrock-samples next to `mojang-blocks.json`.

### Consoles joining by address (phone apps, and players away from home)

Consoles can't type an address, so players use a phone app that shows a LAN game and hands the console the server's
address (since Bedrock 26.60 that's a NetherNet app, such as bedrock-lan-relay's console mode; RakNet-era apps no longer
work). The bridge answers those joins too: NetherNet signalling on TCP `AB_SIGNAL_PORT` (default 19132), then WebRTC on
the UDP ports in `AB_RTC_PORTS` (for example `19133-19163`).

- Its operator identity (the key consoles pin) is made on first start in `AB_VAULT_DIR` (default
  `aether-bridge-vault/`, ignored by git). Back it up and keep it private: a new key makes every player confirm again. The
  bridge prints the key's fingerprint, so players can check the console's one-time prompt.
- Consoles from 26.70 sign in to remote servers over HTTPS only, with a certificate for a host name. Give the bridge
  `AB_TLS_CERT` and `AB_TLS_KEY` (PEM files for your host name); without them it serves plain HTTP, which works for
  clients that accept it.
- For players outside your network: forward TCP `AB_SIGNAL_PORT` and the UDP range to the bridge's machine, and set
  `AB_PUBLIC_ADDR` to your public IP (the address the console's app is given should be your host name).

AutoModpack: the bridge answers AutoModpack's login check (its handshake, and "nothing to install"), so a server with
`requireAutoModpackOnClient: true` keeps that setting for Java players and still lets Bedrock players in.

Sign-ins: in bridge mode the bridge checks each Bedrock player's Xbox Live sign-in (the multiplayer token from Minecraft's
authorization service, or the older chain rooted in Mojang's key) before vouching for them, and turns away any it can't
verify. It fetches the signing keys at start, so it needs internet then. `AB_ALLOW_UNVERIFIED=1` lets unverified sign-ins in
(for tests, or a LAN party with no internet); only set it on a network you trust.

`aether-bridge probe [host]` plays a client's part against any LAN host and reports each step. `aether-bridge listen` logs
the decrypted discovery traffic on the network. `aether-bridge decode <Packet> <hex>` decodes one payload.

## License

AETHER-ENGINEERS multiversal license ([LICENSE.md](LICENSE.md)). This code is ours, written from scratch. Outside libraries we
depend on keep their own licence notices, listed in [THIRD-PARTY.md](THIRD-PARTY.md). Other projects (Geyser, Hydraulic,
converters) were studied for knowledge only, and none of their code is here.
