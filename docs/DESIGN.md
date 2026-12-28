# Aether Bridge: design

A Java ↔ Bedrock bridge, written from scratch, under the AETHER-ENGINEERS licence. Its first job: let Bedrock players
(Xbox Series X first, then PS5) join modded 1.21.1 NeoForge servers (ATM10-sized packs), and see the modded content
*properly*. Create, Mekanism and Minecolonies come first. Facts and their sources are in [RESEARCH.md](RESEARCH.md); the plan
over the year is in [ROADMAP.md](ROADMAP.md).

## 1. Shape

```
 Xbox / PS5 / phone / PC (Bedrock 1.26.7x)
        │  NetherNet: HTTP signalling + WebRTC (DTLS/SCTP), LAN discovery on UDP 7551
        ▼
 ┌──────────────────────────── aether-bridge (Rust) ────────────────────────────┐
 │ edge/      NetherNet listener, LAN announcer, (later) Xbox session announcer  │
 │ bedrock/   versioned Bedrock codec, login, per-player session state machine   │
 │ world/     the bridge's own model of each player's view: chunks, entities,    │
 │            inventories, windows, in the bridge's neutral vocabulary            │
 │ translate/ vanilla rules + per-mod translators (data first, code only if needed)│
 │ java/      protocol 767 codec, NeoForge client handshake, config phase        │
 └───────────────────────────────────────────────────────────────────────────────┘
        │  Java TCP, one connection per Bedrock player (offline-mode behind the bridge)
        ▼
 NeoForge 1.21.1 server  ◄── aether-companion (small NeoForge mod, Java)
                               exports registries, components, models, textures,
                               menus and entity models at startup; streams the state
                               a vanilla packet can't carry (contraptions, colonists)

 ab-packgen: content manifest ──► a real Bedrock add-on per mod (behaviour + resource pack),
             served to Bedrock players by the bridge, validated by Mojang's tools and BDS
```

There are two moving parts:

1. **aether-bridge** is a standalone proxy. It runs on the same machine as the server or beside it, and it holds no mod code.
2. **aether-companion** is a tiny server-side mod. It's the bridge's eyes inside the server. Hydraulic proved the idea: only
   something inside the server can see what a modded block *is*. Ours differs in three ways. It talks only to our bridge. It
   exports data, not behaviour. And it targets the exact version we run (1.21.1).

The bridge also works without the companion on a vanilla server. Modded content then falls back to stand-ins.

## 2. Sessions and identity

- One Bedrock player gets one Java connection. The Java server keeps `online-mode=true` for Java players. The bridge vouches
  for each Bedrock player with a token in the handshake's host name, signed with the companion's secret (HMAC-SHA256, two
  minutes, single use). The companion skips Mojang's session check for a valid token only, so nobody can bypass the bridge and
  claim a name (companion/README.md). *(Built.)* Before vouching, the bridge verifies the Bedrock sign-in: the RS256
  multiplayer token against the issuer's published keys (issuer, audience, expiry, then the client data's ES384 signature by
  the token's `cpk`), or the legacy ES384 chain rooted in Mojang's key. Unverified sign-ins are turned away unless the
  operator sets `AB_ALLOW_UNVERIFIED=1`. *(Built; RESEARCH §3.)*
- The bridge isn't a NeoForge client. It gets IDs from the companion's export, so for bridge connections the companion passes
  NeoForge's checks for NeoForge clients and drops mod payloads the bridge has no channel for. *(Built.)*
- Each player gets a stable Java UUID derived from their XUID, plus a name with a prefix that can't clash with Java names (the
  prefix is configurable). Skins: we convert Bedrock skin data to the nearest Java skin and serve it through the companion.
- The login state machine is strict. Before Login completes, every packet is dropped except the few the step allows. This is
  the lesson from Geyser's early-packet DoS (RESEARCH §3).

## 3. The vanilla protocol

### 3.1 Two codecs, one neutral middle

We never translate packet to packet. Each side decodes into the **world model**, the bridge's own neutral types:
`BlockState(id)`, `ChunkColumn`, `Entity`, `ItemStack`, `Window` and `Player`. Each side then encodes from that model. This
means three things:

- A Java change and a Bedrock change never touch the same code.
- Per-mod translators work on the neutral model and never see a packet. The mod *content* itself comes from generated add-ons (§4).
- AI-generated translations (§4.4) are small and checkable, because they map *things*, not bytes.

### 3.2 Java side (fixed: protocol 767)

- Hand-written codec for 767: VarInt/VarLong, NBT (network form, nameless root), the packet table per state (handshake, login,
  configuration, play), CFB8 encryption and zlib compression.
- **NeoForge client emulation:** answer channel registration, acknowledge each configuration task, receive modded registry
  sync (integer IDs per synced registry), Registry Data and Tags. Unknown mod payloads go to the matching per-mod translator,
  or get logged and dropped.

### 3.3 Bedrock side (moving: 2259 today, more every 5–6 weeks)

- The codec is **table-driven by protocol version**. Packet IDs and field layouts live in one versioned table per release.
  Packets that didn't change between versions share code. A new Bedrock release then means adding a table (ideally generated
  from Mojang's published protocol docs, if their licence allows; RESEARCH open question 6), plus fixes where semantics
  changed. The Xbox updates itself, so the bridge has to accept a new version within days.
- Transport is NetherNet first: HTTP signalling, WebRTC data channels and the 1-byte fragment header. We'll add RakNet only if
  we someday need older clients. Today's clients have none (RESEARCH §2).
- Compression comes from NetworkSettings (DEFLATE or Snappy). There's no Bedrock-level encryption on NetherNet (to verify).

### 3.4 What gets translated (vanilla)

| Area | Java → Bedrock | Notes |
|---|---|---|
| Chunks | Java paletted sections → Bedrock sub-chunks, on demand | Use the SubChunk request system. Keep a per-player cache. Translate lazily per section. Block entities go with the sub-chunk. |
| Block states | Java state ID → our neutral ID → Bedrock runtime ID or hash | Generated mapping tables, `mappings/vanilla/`. Turn on hashed IDs (`BlockNetworkIds Are Hashes`) so custom blocks get stable IDs. |
| Items | Java item + data components → Bedrock item + NBT | ItemRegistry packet carries custom items. Stack-request net manager for inventories. |
| Entities | Java spawn/meta/move → AddActor/SetActorData/Move | Coordinate offsets per entity type. Metadata translators per type. |
| Movement | Bedrock PlayerAuthInput → Java move packets | Server-authoritative on Java. The bridge corrects drift. Bedrock tick and input mapping. |
| Inventories and windows | Java container menus ↔ Bedrock containers, or forms | Vanilla menus map 1:1. Modded menus: §4. |
| Chat, commands, scoreboard, bossbar, titles, sounds, particles | name tables plus small adapters | Commands: send the Java command tree as Bedrock AvailableCommands. |

### 3.5 Tall worlds (Java −512..512 on Bedrock)

Some world specs want Java dimensions of −512..512 with no sky ceiling (airships up into space). Bedrock's vanilla
dimensions are fixed (the Overworld is −64..320), but stable Bedrock custom dimensions reach exactly −512..512
(RESEARCH §12). Three ways to carry a tall Java dimension, best first:

1. **One custom Bedrock dimension per tall Java dimension (the plan; built 2026-12-28).** The bridge declares a Bedrock custom dimension with
   `min_y` −512 and `height_range` 1024, void generation, and sends every chunk itself. The generated behaviour pack for the
   world carries the dimension definition, and the DimensionData packet tells a joined client its bounds. Mojang's schema
   settles most of open question 15: each definition carries its own runtime ID (ours start at 10), its bounds, generator,
   the UUID of the pack that registered it, a default biome and clouds, and ChangeDimension uses that ID. The companion
   exports every level; Java's respawn packet becomes ChangeDimension at gateways and launchpads. Even a Java "overworld" that tall becomes a custom dimension on Bedrock.
   - Chunk resends: none from climbing. Y passes straight through.
   - Cost: a column is 64 sub-chunks instead of 24. The sub-chunk request system means the client asks only for what's near
     it, so sending scales with what the player sees, not the whole column. Console memory and frame time get measured.
   - Lighting: Bedrock clients light their own sub-chunks, so nothing changes in translation.
   - Entities: coordinates pass through unchanged, so tracking stays exact at any height.
   - Sky: the custom dimension's own sky, fog and clouds (resource pack plus `minecraft:clouds`). Make it darken toward space
     with fog and biome sky colours by height band. How far this goes is to verify.
   - Crossing between realms (gateways, waypoint crystals) maps onto Bedrock dimension changes, which show a loading
     screen. That's fine at a gateway, and the world spec already treats realms as separate places.
2. **Sliding vertical window (fallback, if custom dimensions can't reach a remote client).** The client stays in a 384-block
   dimension, and the bridge keeps an offset so Bedrock Y = Java Y − offset. Climbing near the window's top re-bases it.
   - Chunk resends: on every re-base, every sub-chunk in view moves. At render distance 16 that's about 1,000 columns × 24
     sub-chunks, sent again. Use large steps (about 192 blocks) with hysteresis, so a re-base happens rarely and never
     flickers at a boundary.
   - Lighting: the client relights everything resent. Skylight is wrong near the window's top: a sky-lit column whose upper
     part is cut off reads as open sky, and things above the window cast no shadow. Mostly invisible in open air, wrong
     under tall overhangs.
   - Entities: each re-base moves every tracked entity (the bridge re-sends positions) and teleports the player by the
     offset, with a small hitch. Projectiles and airships crossing the seam need care.
   - Sky: the horizon and cloud height jump at each re-base unless the bridge hides them with fog.
3. **Stacked dimensions with handoff (rejected for travel).** Split −512..512 into layers, each its own Bedrock dimension,
   and switch when the player crosses. Every seam is a dimension change, which means a loading screen, a reloaded view and
   entities lost across the seam, all mid-flight. An airship can't fly through that. It's worse than the window in every
   column above, so we don't build it.

The bridge reads the Java dimension's height from the registry data in the configuration phase, picks path 1 when the
Bedrock client supports it, and falls back to path 2 only for taller-than-1,024 or unsupported cases.

## 4. Mod content: generate real Bedrock add-ons

**The backbone:** become intimately familiar with the official Minecraft APIs on both sides.
Bedrock's add-on system has grown far enough that faithful ports are now built with it: Mekanism and Farmer's Delight have
both been ported as add-ons, and several Create-style recreations exist (RESEARCH §9). So the mod half of the bridge doesn't
invent a private format. **For each Java mod it generates a real Bedrock add-on (behaviour pack plus resource pack), built
from Mojang's documented components.** The bridge then serves that add-on to Bedrock players while the Java server stays the
truth.

The same add-on is used three ways:

1. **Bridge mode (the main path).** The client downloads the generated **resource pack** at login. The bridge turns the
   generated **behaviour pack's** block and item definitions into what a Bedrock server would send for them: StartGame block
   properties, the ItemRegistry component data, and actor identifiers. Gameplay logic stays on Java, and the bridge
   translates its results. Bedrock clients don't run behaviour-pack scripts for a remote server. Scripts run where the world
   runs (to verify by a test; RESEARCH §9).
2. **BDS as the oracle (for testing and encoding).** Mojang's own Bedrock Dedicated Server loads the generated add-on. Our
   headless test client connects to it and records exactly how BDS encodes those blocks and items on the network. Mojang's
   docs list the StartGame "Block Definition" and ItemRegistry "Item Component Data" fields with type `unknown`, so letting
   Mojang's server encode our add-on is how we learn that encoding as fact rather than guesswork. It also checks that the
   add-on itself is valid. BDS runs on our own machine as a test target (to verify: BDS licence terms for this use).
3. **Standalone add-on (later).** With a generated Script API layer for the logic, the same add-on plays in a local Bedrock
   world, BDS or a Realm with no Java server at all. This lets console players play the mods offline on the Xbox. It's also a second
   home for the logic once the bridge is solid (ROADMAP Phase 9).

### 4.1 The companion's export (Java side)

At server start, the companion writes a **content manifest**, `export/<modid>.json` plus assets, using NeoForge's and
vanilla's own data-driven formats (RESEARCH §10):

- **Registries:** blocks with their full state lists, items with their default **data components** (1.20.5+), entity types,
  menu types, and the datapack registries (enchantments, paintings, jukebox songs, damage types, trims).
- **Blockstates definitions** (variants and multipart) and **models** (cuboid elements, faces, UVs, rotations, display
  transforms; parents resolved). On 1.21.1, item overrides and predicates with `custom_model_data` are still used.
- Textures (including animated `.mcmeta` strips), GeckoLib/Blockbench entity models and animations, and lang files.
- **Behaviour data the client never sees:** collision and selection shapes per state, light, hardness and tool, loot tables,
  recipes (including mod recipe types), tags, menu slot layouts and data slots, and NeoForge capabilities (energy, fluid,
  item handlers per side). This is what a faithful port needs, and only the server knows it.

Mod jars' client assets are read *as files* from the jar, never loaded as classes (how to reach them from a dedicated server:
to verify in NeoForge's mod-file API).

### 4.2 The converter (`ab-packgen`): deterministic first

Taking the lesson from PortKit's design (RESEARCH §9): **pure deterministic converters first, a validator as the oracle, and
AIs only for what the converters return as unhandled. No invented stats or states.**

| Java (from the manifest) | Bedrock add-on output | Notes |
|---|---|---|
| Block + its states | BP `blocks/<id>.json`: `minecraft:geometry`, `material_instances`, `collision_box` (an array of up to 32 boxes), `selection_box`, `light_emission`/`light_dampening`, `destructible_by_mining`, `friction`, `map_color`, `loot`, `tags`, `redstone_*` | Bedrock allows 16 values per state (a range of ≤15). Bigger Java properties split into several states, or into the bridge's visual/logical split. |
| Facing, half, connections | **Block traits**: `placement_direction`, `placement_position`, `connection` (cardinal connections) | Native traits instead of hand-rolled states, wherever a Java property means the same thing. |
| Multi-block structures (doors, tall machines) | the `multi_block` trait (2–4 parts) | |
| Block model (cuboids, ±45° single-axis rotations on 1.21.1) | RP geometry (bones and cubes), with bone pivots taking the rotation | Rotations convert losslessly. Bedrock block geometry is capped at 30×30×30 px, so bigger Java elements (−16..32 = 48 px) split across helper parts. |
| Item + data components | BP `items/<id>.json`: `icon`, `max_stack_size`, `durability`, `food` + `use_modifiers`, `digger`, `enchantable`, `repairable`, `wearable`, `block_placer`, `throwable`/`projectile`, `cooldown`, `rarity`, `storage_item` | Java components map to Bedrock components one by one. Anything unmapped is flagged, never dropped silently. |
| 3D item models | RP **attachables** (held geometry bound to the hand bones) | |
| Entity (GeckoLib/Blockbench) | BP entity + RP client entity, geometry, animations, **render controllers**; variants through texture and geometry arrays indexed by **entity properties** (`int`/`float`/`enum`/`bool`, `client_sync`) | GeckoLib's formats are close to Bedrock's (Hydraulic PR #128). |
| Recipes (vanilla types) | BP recipes | Mod recipe types: see the per-mod plans. |
| Lang | RP `texts/*.lang` | |

The validator is Mojang's own **Minecraft Creator Tools** (`mct validate`, open source). Our own checks run alongside it.
Creator Tools can also render model geometry to PNG, which is our render diff's Bedrock half.

### 4.3 Per-mod plans

Each mod gets `mappings/<modid>/`: the converter's output, reviewed overrides, and a translator module
(`ab-translate/src/mods/<modid>.rs`) for the live state that bridge mode has to carry. Each declares the mod version it was
made for.

**Mekanism** (the closest to "just an add-on"; a fan port of 1.21.1 v10.7.19.85 already exists, RESEARCH §9):

- Machines are custom blocks with `placement_direction` and an active state.
- Cables, pipes and tubes use `connection` traits plus the **array collision** that 1.26.0 added.
- Menus: Bedrock has no documented custom container screen for custom blocks. The pre-release `VirtualContainerManager`
  only works for scripts. So, in bridge mode:
  - Slots map onto a standard Bedrock container the bridge opens.
  - Energy, gas and progress show through **forms**. The newer data-driven `CustomForm` has images, sliders, toggles and
    live-bound values, which suits gauges and side configuration (to verify: whether it has a network packet a proxy can
    send, or is script-only). `ModalForm`/`ActionForm` (stable, packet-based) are the fallback.
- Energy and gas network logic stays on Java.

**Minecolonies** (no Bedrock port exists, only original colony add-ons):

- Colonists become one generated entity with job, gender and skin variants through entity properties and render-controller
  arrays.
- Held items and armour use equipment packets.
- Town hall and hut menus become form trees fed by the companion's colony export.
- The build tool's preview uses a generated preview entity (below).

**Create** (the hardest one; recreations exist, but none is faithful):

- *Kinetics:* each rotating part becomes a generated entity whose animation spins at a rate read from a synced float entity
  property (`q.property`). The bridge sets that property from the Java block entity's speed. This is purely data-driven, so
  it works in bridge mode with no scripts. Belts use animated texture strips (flipbooks), the way the recreations do.
- *Contraptions:* PortKit's analysis agrees they have "no practical Bedrock equivalent" as blocks. Ours become a group of
  generated **block-display entities**, one geometry per block model, chosen through a render-controller geometry array.
  They move in lockstep from the companion's contraption stream. Merging them into chunked meshes per contraption is the
  optimisation once it works. Standing on them uses temporary barrier blocks and position correction from the bridge.
- *Processing recipes:* mod recipe types stay on Java in bridge mode. For standalone mode they'd need a scripted runtime.
  That's months of work by PortKit's estimate, so it comes after the bridge, faithful to Create's own numbers (read from its
  data and source), never invented.

**Everything else:** cubes, flat items, simple models and ordinary entities convert deterministically, and that's most of
ATM10. Custom block-entity renderers and unusual menus are "residue" and go to the AI pipeline.

### 4.4 Stand-ins and honesty

When something can't be shown yet, the Bedrock player sees a labelled stand-in (the mod's icon and the block's name), never
the wrong block. Interactions still pass through to Java. The admin view's status board shows each mod as **exact**,
**static**, **stand-in** or **missing**.

### 4.5 The AI-assisted pipeline

1. **Export:** the companion writes the manifest for the exact pack.
2. **Convert:** `ab-packgen` builds the add-on and lists residue, each item with a reason (block-entity renderer, more than
   16 values in a state, geometry over the size limit, custom menu, mod recipe type, scripted behaviour).
3. **Draft:** an AI worker drafts each residue item from three sources: the manifest slice, the mod's own open-source code
   (read for facts; we check each mod's licence), and Mojang's component and Script API docs. The output is add-on JSON,
   overrides, or a translator module. A worker may answer "declined: can't be done faithfully". That's a valid result, and
   the item stays a stand-in. Workers can be any AI agents, or local models for bulk passes.
4. **Check:**
   - **Schema check:** `mct validate` plus our own schema checks.
   - **BDS oracle load:** the add-on loads, and our test client captures how BDS encodes its definitions.
   - **Render diff:** the Java model rendered from the manifest against Bedrock geometry from Creator Tools, same camera.
   - **Behaviour replay:** recorded Java traces through the bridge translator.
5. **Review** with the diff images side by side, then merge. The status board updates.
6. **On a mod update:** re-export, re-diff, and send only what changed back to step 3.

Our converter, translators and mapping data are ours, under our licence. Mod assets (textures, models, sounds) belong to the
mod authors. They're packed locally from the server's own jars, go to players only as part of playing on our server, and are
never committed or published here. Before any standalone add-on is shared, check each mod's licence. Mekanism and
Farmer's Delight are MIT; others need checking.

## 5. Console joining

Consoles can't type a server address: Xbox and PS5 are the targets, both joining a server hosted on the same local network.
In order of how much we own:

1. **LAN announce (ours, first).** The bridge broadcasts NetherNet LAN discovery on UDP 7551 on the home network, and answers
   LAN signalling there. The Xbox or PS5 then sees the world in its Friends tab under LAN games, with no accounts and no phone.
   This works when the bridge and the console share a LAN, which is the usual case for a family or LAN party. Since 26.60
   every console uses this same NetherNet mechanism, so one announcer serves both. Whether a PS5 joins exactly like the Xbox
   is still to confirm on real hardware (RESEARCH §11, open question 14). A LAN join is signalled over UDP 7551 itself,
   so no HTTPS is involved; HTTPS (a certificate for a host name) is for remote joins in §5.3. Format: RESEARCH §11.
2. **Phone LAN relay.** Apps like BedrockTogether make a remote server look like LAN to the console. It's a fallback for
   playing away from home. Check 26.60 support first.
3. **Xbox Live session (ours, later).** The bridge signs in as a bot Microsoft account the operator creates and owns
   (the token stays in the bridge's own vault, and only the operator handles it). It publishes a
   joinable session, so friends of the bot see it in the Friends tab from anywhere. PlayStation players sign in with a
   Microsoft account for cross-play, so this reaches a PS5 too (RESEARCH §11). This is the most work and depends on
   Microsoft's terms (RESEARCH open question 7).

## 6. Language and stack

**The bridge is in Rust (edition 2024, toolchain 1.99 already installed here). The companion is in Java 21, as NeoForge 1.21.1
requires.**

Why Rust:

- **Performance per player:** chunk translation is the hot path (palette re-encoding, NBT, compression). Rust has no garbage
  collector, so there are no GC pauses and no frame hitches for players. It runs comfortably at low priority beside the
  server.
- **Concurrency:** one async task per session (tokio), with shared read-only mapping tables (`Arc`) and per-session state owned
  by the task. Data races are compile errors. That matters with dozens of translators written partly by AIs: the compiler
  catches the mistakes reviewers miss.
- **Writing the protocols ourselves:** byte-level codecs, state machines and versioned tables are what Rust is best at. The
  type system lets the per-version Bedrock tables be checked at compile time.
- **One binary, any OS:** it runs on the Windows host now and on Linux or a Mac later. That means one build for every host.

Why not the others:

- **Java** (Geyser's choice) would share a language with the companion, but brings JVM memory and GC pauses, and pulls us
  towards reusing Geyser libraries, which we chose not to do: this bridge is written from scratch.
- **Go** is good at networking (gophertunnel is Go), but its GC and weaker type system make it worse for big hand-written
  codecs.
- **JavaScript** is easy to write, but is too slow for chunk translation for many players.

### What we write and what we depend on

| Layer | Ours | Outside (licence notice kept beside it, in `THIRD-PARTY.md`) |
|---|---|---|
| VarInt, NBT, Java codec, Bedrock codec, packet tables | ours | |
| NeoForge client handshake, config phase | ours | |
| NetherNet signalling (HTTP), fragment framing, LAN discovery | ours | `hyper` or a small HTTP server (MIT) |
| ICE, DTLS, SCTP (WebRTC) | **not ours, on purpose** | `str0m` (MIT OR Apache-2.0), sans-IO, so we own the event loop |
| Crypto primitives (AES-CFB8, RSA, ECDSA P-384/ES384, SHA) | not ours | RustCrypto crates (MIT/Apache-2.0) |
| Compression (DEFLATE, Snappy) | not ours | `flate2` / `miniz_oxide`, `snap` (MIT/Apache-2.0) |
| Async runtime | not ours | `tokio` (MIT) |
| Translation, world model, mod translators, add-on generator | ours | |
| Add-on validation, geometry rendering (tools, not linked in) | | Mojang's Minecraft Creator Tools (`mct`), BDS as a local test target |
| Companion mod | ours | NeoForge (LGPL-2.1, as a dependency only) |

Writing our own DTLS or crypto would be the one place where "our own" makes things *less* safe. Those stay well-reviewed
libraries. Everything that makes it a Minecraft bridge is ours.

## 7. Testing

- **Unit tests:** every codec type round-trips. Packet tables check that IDs are unique per version.
- **Golden captures:** record real sessions between the Xbox (and the PS5) and a vanilla Bedrock dedicated server (Mojang's BDS, as a test
  target only), and between a Java client and our NeoForge server, on a local network. Decode every captured packet in CI and
  re-encode it to identical bytes. Captures stay local (they hold account tokens) and are never committed. Only scrubbed
  fixtures go in.
- **Soak:** a headless Bedrock test client (ours, built from the same codec) logs in, walks, opens menus and places blocks
  through the bridge. It can run at low priority beside a game or a stream.
- **On the consoles:** a checklist per phase (`docs/CONSOLE-CHECKLIST.md` once Phase 1 starts), run on the Xbox and the PS5. Join from LAN, walk 1,000 blocks,
  place and break, open a chest, then the per-mod items. Players play-test when the operator says so. Logging is
  bridge-side only, with no captures from their sessions.
- **Mods:** `mct validate`, the BDS oracle load, render diff and behaviour replay from §4.5, per mod and per version.

## 8. Beyond Java and Bedrock

- **Server-side systems:** the bridge doesn't run game systems. A server's own rules (datapacks, KubeJS, mods) stay on the
  Java server. The bridge just makes sure Bedrock players see quests, shops and custom UI as well as Java players do. Forms are
  a natural fit for quest boards and custom tables.
- **Other engines:** the neutral world model is deliberately engine-neutral. Later, the same model can bridge players of
  other voxel engines into Java worlds, or Java and Bedrock players into a new engine.
