# Roadmap: about a year, January to December 2027

Each phase ends in something a Bedrock player can do on the Xbox, and on the PS5 from Phase 1b. One test build at the end of each
phase, tested on real hardware before it's released. Bedrock updates land every 5–6 weeks across the year. Keeping the Bedrock
table current is a standing chore in every phase, not a phase of its own.

## Phase 0: ground truth (January, about 3 weeks)
- Close RESEARCH open questions 1–4: read df-mc/nethernet-spec and NeoForge's handshake source (for facts only), and capture
  Xbox ↔ BDS, PS5 ↔ BDS and Java client ↔ ATM10 sessions on the LAN.
- Wire basics: VarInt, NBT, buffers (`ab-wire`), with round-trip tests. *(Scaffold started.)*
- **Done when:** every packet in both captures decodes into named fields with our own codec.

## Phase 1: hello, Xbox (February to March)
*Status (2026-12-27): built ahead of schedule and passing end to end against our own probe client; waiting for the first
join from a real Bedrock client.*
- NetherNet edge: SDP answer, str0m data channels (ICE-lite), fragment framing. *(Done.)* HTTP `/v1/join` waits for Phase 8.
- LAN discovery on 7551 with the 26.70 reliable/ack signals, so the Xbox sees "Aether Bridge" under LAN games. *(Done.)*
- Bedrock login, then StartGame into a flat world the bridge makes up itself, with no Java server yet. *(Done: a grass floor
  at y = 0, creative, hashed block IDs.)*
- `aether-bridge probe`, a client of our own that runs every step and reports it, and `aether-bridge listen`, which logs
  decrypted LAN traffic. *(Done.)*
- **Done when:** the Xbox joins from the LAN list and stands in the bridge's own world. First console checklist.

## Phase 1b: hello, PS5 (March, alongside Phase 2)
- The same LAN announce and NetherNet edge, tried from a PS5 on the same network. Capture its discovery and signalling
  and fix any difference from the Xbox.
- Check whether the LAN join asks for PlayStation Plus, and write the answer into the README.
- **Done when:** the PS5 joins from the LAN list and stands in the bridge's own world. From here every console checklist runs
  on both the Xbox and the PS5.

## Phase 2: vanilla Java world (March to May)
*Status (2026-12-28): the path works end to end. A Bedrock client (our probe) joins through the bridge to a NeoForge 21.1.269
server with Create, Mekanism, MineColonies and AutoModpack, logs in through the companion, and spawns in the real world with
translated chunks. Built: Java 767 login, compression, configuration (known packs, keep-alives), play; chunks (paletted
sections, 82,194 block states), block updates, teleports both ways, movement, system chat, time, game mode, commands. Vanilla
blocks: 26,643 of 26,684 Java states map to a real Bedrock block; mod blocks are stone stand-ins until Phase 3.*

*Since then (2026-12-28): AutoModpack's login check answered; Xbox Live sign-ins verified; entities (115 Java types as
themselves, 54 mod types as vanilla stand-ins); the item registry, the player's inventory, armour, off hand and held slot;
breaking and placing (block actions and item use, with Java's sequence numbers); chat both ways (bridge players' chat is
unsigned, through the companion); biomes per block. Not yet: open containers (chests, furnaces, mod menus), attacking
entities, entity metadata (names, babies, armour on others), item names and lore on Bedrock, sounds and particles.*
- Java 767 codec, offline-mode login, configuration phase, then play.
- Chunks through the sub-chunk request system, block mapping tables (generated), entities, movement, chat, vanilla
  inventories and crafting.
- **Done when:** Bedrock players can play survival on a *vanilla* 1.21.1 server through the bridge: walk, mine, build, open a chest,
  craft, die and respawn.

## Phase 2b: the add-on generator and the BDS oracle (alongside Phase 2, April to May)
- `ab-packgen` v0: hand-written test add-ons (a cube block, a block with traits, an item, a property-driven spinning entity),
  checked with `mct validate` and loaded in BDS. Our test client records how BDS encodes their definitions (StartGame block
  properties, ItemRegistry). That gives us the encoding as fact.
- Answer RESEARCH open questions 8–10 (scripts on clients, DDUI packets, custom-block containers) by testing.

## Phase 3: NeoForge, the companion, and generated add-ons (May to June)
- NeoForge client emulation: channels, configuration tasks, registry sync.
- aether-companion v1: content manifest export, shared-secret login check, Bedrock skins.
- `ab-packgen` v1: a real Bedrock add-on per mod from the manifest (blocks with traits, items with components, models to
  geometry, attachables, simple entities, lang). It's validated, and in bridge mode the resource pack streams at login while
  the behaviour pack's definitions are encoded the way BDS does.
- The status board: exact / static / stand-in / missing per mod.
- **Done when:** the full ATM10 pack loads for a Bedrock player, with most blocks and items looking right and labelled
  stand-ins for the rest.

## Phase 4: Mekanism (July to August)
- Machine blocks and states, menus (slots, display-slot gauges, side-config forms), pipes and cables (visual/logical split).
- Behaviour replays for the main machine lines (ore processing, energy, gas).
- **Done when:** a Bedrock player runs an ore-processing line and an energy setup from start to finish.

## Phase 5: Minecolonies (August to September)
- Colonist entities with variants and equipment, town-hall and hut menus as form trees, the build-tool preview and placement,
  requests and deliveries.
- **Done when:** a Bedrock player founds a colony, places huts, hires colonists and fills requests.

## Phase 6: Create (September to November)
- Kinetic blocks with display-entity rotation, belts and depots, then contraptions with runtime geometry and standing on
  moving structures, then trains.
- **Done when:** a Bedrock player builds a working Create factory and rides an elevator and a train.

## Phase 7: the rest of the pack, with AIs (runs alongside from Phase 3; the main push November to December)
- The AI pipeline (DESIGN §4.4) works through flagged mods in order of what the worlds use most. This follows the core three's
  helpers: Project MMO, Mystical Agriculture, Botania, ProjectE when it lands, Iron's Spellbooks, and so on.
- Render-diff and replay checks in the loop, and the status board climbing towards "exact".

## Phase 8: away from home (December, or earlier if wanted)
*Status (2026-12-28): no Xbox account or session announce: players use a phone app that hands the console the server's
address. Built: remote-server NetherNet signalling (HTTP or HTTPS) with a self-issued operator identity kept in the
bridge's vault, a fixed UDP port range, and the public address as a candidate. Probe-tested by address; HTTPS untested
without a real certificate.*
- Xbox Live session announce (a bot account owned by the operator, its keys in the bridge's own vault), so friends can join from their own
  homes, on Xbox or PS5.
- Hardening: login fuzzing, flood limits *only* on the pre-login path (which is what attacks hit), and auto-reconnect.

## Phase 9: standalone add-ons (after the bridge is solid)
- A generated Script API layer (custom components, forms, virtual containers) so a mod's add-on plays with no Java server:
  offline on the Xbox, on BDS or on a Realm. Faithful to each mod's own numbers, read from its data and source. Mekanism first.
- Check each mod's licence before any standalone add-on is shared.

## After the year
- Bridge other voxel engines through the same neutral world model.
- Multiple Java backends (themed worlds) behind one bridge, with transfers between them.
