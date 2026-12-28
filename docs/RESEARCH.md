# Research summary: Java ↔ Bedrock, December 2026

Studied for knowledge only. No outside code is copied into this repo. Every fact below carries its source. **Verified** means
read on the page cited. **To verify** means a claim we still need to check against a primary source (or by capture on the
Xbox) before we build on it.

Snapshot date: 2026-12-26.

## 1. Versions in play

| What | Version | Protocol | Source |
|---|---|---|---|
| Our pack's Java server (ATM10, NeoForge) | 1.21.1 | **767** (same number as 1.21) | [minecraft.wiki: Protocol version](https://minecraft.wiki/w/Protocol_version) |
| Latest Java release | 26.4.1 (Mojang moved to year-based numbers in 2026) | 779 | same |
| Latest Bedrock release | 1.26.71 (released 2026-12-15) | **2259** (1.26.70 is also 2259, with 35 packet changes) | [Mojang protocol changelog](https://mojang.github.io/bedrock-protocol-docs/changelog/) |
| Bedrock 1.26.60 (2026-10-27) | | 2225 | same |
| Latest Bedrock preview | 1.27.0-preview.22 (2026-12-09) | 2272 | same |

**What this means for us:** the Java side stays pinned to protocol 767, because that's what our pack runs. The Bedrock side
moves every few weeks, because the Xbox auto-updates. So the Bedrock codec has to be data-driven and versioned (see DESIGN
§3.3). Mojang publishes the Bedrock protocol per release at [Mojang/bedrock-protocol-docs](https://github.com/Mojang/bedrock-protocol-docs),
generated from release metadata. Its README says the protocol "is subject to change release over release". **To verify:** the
licence of the machine-readable schemas in that repo, and whether we may generate our codec tables from them.

## 2. Bedrock transport: RakNet is gone, NetherNet is in

This is the biggest change since Geyser began, and it shapes the whole design.

- **Bedrock 1.26.60 (27 Oct 2026) removed RakNet from the game client.** Sources: [BedrockConnect issue #723](https://github.com/Pugmatt/BedrockConnect/issues/723)
  and [bedrockproxy PR #3](https://github.com/paddedhelmets/bedrockproxy/pull/3). The wiki says NetherNet became the default for
  dedicated servers in 26.50 and RakNet was deprecated in 26.60 ([minecraft.wiki: Bedrock Edition protocol](https://minecraft.wiki/w/Bedrock_Edition_protocol)).
  The protocol overview from the Geyser team: [opencollaboration.dev: NetherNet](https://opencollaboration.dev/articles/nethernet).
- **NetherNet is WebRTC.** Mojang's own spec: [NetherNet onboarding guide](https://mojang.github.io/bedrock-protocol-docs/guides/nether-net-onboarding-guide/) (verified):
  - Signalling is plain HTTP(S) over TCP on the server's port. `GET {server}/v1/join` checks capability (any 2xx = yes) and returns
    JSON with name, protocol, version, level, players, maxPlayers and gameType. `POST {server}/v1/join/{networkId}` carries the
    client's full SDP offer (`application/sdp`), and the server answers with its SDP. There is exactly one request per attempt
    and no retries.
  - Full ICE with trickle off. The client gathers host candidates only, with no STUN or TURN. **The server must offer a
    candidate the client can reach.**
  - Two SCTP data channels. `ReliableDataChannel` is ordered and reliable, and fragments. `UnreliableDataChannel` is unordered
    with maxRetransmits 0 and doesn't fragment. Every message starts with a 1-byte header: 0 means complete (or the last
    fragment), N means N fragments still to come.
  - Identity: an `a=identity` attribute holding base64 JSON (an idp plus an assertion). The assertion carries a GameServerToken
    JWT and a detached **ES384** JWS over the DTLS fingerprints, in both the offer and the answer. Over HTTPS, TLS is the trust
    anchor. Over plain HTTP, the client trusts the operator key on first use (TOFU). Players joining by IP see a trust prompt
    ([Bytearium guide](https://bytearium.com/en/guides/bedrock-players-java-server-geyser-nethernet); a third-party guide).
  - NetworkID is an opaque string, currently a decimal uint64.
- **Above the transport:** on NetherNet there's no 0xFE batch byte and no Bedrock-level encryption; DTLS does that job
  ([minecraft.wiki: Bedrock Edition protocol](https://minecraft.wiki/w/Bedrock_Edition_protocol)). Compression IDs: 0x00 raw
  DEFLATE (the wiki says no zlib header; wiki.bedrock.dev says "Zlib", **to verify by capture**), 0x01 Snappy, 0xFF none. The
  packet header is a VarInt with a 10-bit packet ID and two 2-bit sub-client IDs (same page).
- **NetherNet External Signalling (NXS):** this lets a provider run signalling. Tickets expire 120 s after they're issued
  ([opencollaboration.dev](https://opencollaboration.dev/articles/nethernet)).
- **LAN (how consoles find a game on the home network):** since 26.60, LAN discovery uses NetherNet broadcasts on **UDP 7551**,
  with WebRTC joins signalled over the same port. From 26.70, consoles send LAN signals in reliable packets (ID 3) that must
  be acknowledged (ID 4). Sources: [bedrock-lan-relay v1.2 release notes](https://github.com/7ucg/bedrock-lan-relay/releases/tag/v1.2)
  and [bedrockproxy PR #3](https://github.com/paddedhelmets/bedrockproxy/pull/3). Both are community projects. **To verify:** the
  discovery packet format and any encryption. The community spec named by wiki.bedrock.dev is [df-mc/nethernet-spec](https://github.com/df-mc/nethernet-spec)
  (not read yet; read it next, and capture real Xbox traffic to confirm).
- **Xbox Live friend joins (signalling over Microsoft's service):** wiki.bedrock.dev calls NetherNet "the main protocol used for
  xbox live sessions" ([wiki.bedrock.dev/servers/nethernet](https://wiki.bedrock.dev/servers/nethernet)). **To verify:** the
  Microsoft signalling websocket and the session-directory flow.

## 3. Bedrock login and session

Verified on [minecraft.wiki: Login sequence](https://minecraft.wiki/w/Bedrock_Edition_protocol/Login_Sequence) (schema 2193):
RequestNetworkSettings → NetworkSettings (compression, threshold) → Login → ServerToClientHandshake → ClientToServerHandshake →
PlayStatus(LoginSuccess) → ResourcePacksInfo → ResourcePackClientResponse → ResourcePackStack → StartGame →
SetLocalPlayerAsInitialized → PlayStatus(PlayerSpawn). The two handshake steps apply to RakNet's app-level encryption. **To
verify** whether NetherNet sessions skip them.

- The Login packet (ID 1) carries the client network version (big-endian int32) and a connection request string
  ([Mojang docs: LoginPacket](https://mojang.github.io/bedrock-protocol-docs/latest/packets/login-packet/)). That string holds a
  JSON array of 1–3 JWTs. One isn't Xbox-authenticated; two and three appear only when signed in to Xbox Live. A separate raw
  token carries client data: skin, DeviceOS, ClientRandomId and so on ([wiki.bedrock.dev/servers/bedrock](https://wiki.bedrock.dev/servers/bedrock)).
- **To verify:** the newer "multiplayer token" or OIDC path. Another project checks such tokens against Minecraft's auth service
  and requires the XUID to match the signed chain ([helix-bedrock PR #11](https://github.com/helix-bedrock/protocol/pull/11); knowledge only).
- The Mojang docs say NetworkSettings gained an "SCTP Recovery Profile" field (Default/Fast/Balanced) in 1.26.70
  ([changelog](https://mojang.github.io/bedrock-protocol-docs/changelog/)).
- Geyser hardened its login after an early-packet DoS ([GeyserMC blog](https://geysermc.org/blog/early-packet-handling-attack/))
  and after education-edition token bypasses (Geyser PR #6719). **Lesson for us:** strict state-machine gating, with nothing
  handled before the login completes.

- **Verifying the sign-in** (2026-12-28). The connection request is `i32 LE length | JSON | i32 LE length | client data JWT`.
  The JSON has `AuthenticationType`, `Certificate` (a JSON string holding the legacy `chain`) and `Token`, the multiplayer
  token. Minecraft's service discovery (`client.discovery.minecraft-services.net/api/v1.0/discovery/MinecraftPE/builds/<version>`,
  `serviceEnvironments.auth.prod.issuer`) names the issuer `https://authorization.franchise.minecraft-services.net`. Its
  `/.well-known/openid-configuration` gives a `jwks_uri` with RSA keys (three when checked). Token claims: `xid` (XUID),
  `xname`, `cpk` (the client's P-384 key, which signs the client data), audience `api://auth-minecraft-services/multiplayer`.
  Mojang's own docs link the connection-request diagram to a page that returns 404. The format as other servers read it:
  [gophertunnel login/request.go](https://github.com/Sandertv/gophertunnel/blob/master/minecraft/protocol/login/request.go)
  (MIT, read for facts).

## 4. StartGame, blocks, items, chunks

- StartGame (0x0B) fields that matter to us ([minecraft.wiki: Packets](https://minecraft.wiki/w/Bedrock_Edition_protocol/Packets)):
  `Block Properties` (ServerBlockProperty[], which is how **custom blocks** are declared to the client), `Server Block Type
  Registry Checksum`, `BlockNetworkIds Are Hashes`, `Movement Settings`, `Enable Item Stack Net Manager`. **To verify:** the hash
  function (believed to be FNV-1a 32 over the canonical block-state NBT; confirm by computing it against a capture).
- Items: `ItemRegistryPacket` (162) sends item data with components. That's how **custom items** reach the client
  ([Mojang docs index](https://mojang.github.io/bedrock-protocol-docs/latest/)).
- Entities: `AvailableActorIdentifiers` (119) sends the whole actor list at game start. `AddActor` carries the type string. A
  custom entity's *look* has to live in a resource pack the client has.
- Chunks (verified on [Mojang: sub-chunk request system](https://mojang.github.io/bedrock-protocol-docs/guides/sub-chunk-request-system-v1-18-10/)):
  the world runs from y −64 to 319. LevelChunk sends a skeleton with the sub-chunk count set to 0xFFFFFFFF (request mode), or
  0xFFFFFFFE plus the highest non-air index. The client then sends SubChunkRequest packets (a centre plus int8 offsets), and the
  server answers with SubChunk results (codes 0–6), a 16×16 int8 heightmap and optional blob-cache IDs. The client ignores
  repeats until the chunk is re-marked. **To verify:** the paletted sub-chunk storage layout (v8/v9) and the network varint palette.
  The minecraft.wiki sub-chunk page we tried is a 404.

## 5. Custom content on Bedrock

- **Packs on a server:** ResourcePacksInfo (0x06) and ResourcePackStack (0x07) declare resource *and behaviour* packs, flags
  for "has scripts" and "has addon packs", and experiments. Packs stream in chunks over the connection
  (ResourcePackDataInfo 0x52, ChunkData 0x53, ChunkRequest 0x54) ([minecraft.wiki: Packets](https://minecraft.wiki/w/Bedrock_Edition_protocol/Packets)).
- **Data-driven blocks:** components, permutations, geometry, material instances, collision and selection boxes. The
  multi-block trait arrived in 1.26.40 ([Microsoft Learn 1.26.40 notes](https://learn.microsoft.com/en-us/minecraft/creator/documents/update1.26.40)).
  Format 1.26.0 ([wiki.bedrock.dev blocks](https://wiki.bedrock.dev/blocks/blocks-intro)).
- **Script API:** `@minecraft/server` 2.7.0 ([Microsoft Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server/minecraft-server)).
  Breaking changes are frequent ([wiki.bedrock.dev](https://wiki.bedrock.dev/scripting/script-server)). Scripts run where the
  *world* runs. With a proxy in front, the "world" is our bridge, so client-side scripting isn't ours to use. **To verify:**
  whether a server-sent behaviour pack's scripts run on a client connected to a remote server. We assume they don't, and
  design so we never need them.
- **Forms:** ModalFormRequest/Response packets show server-driven UI. That's our path for modded menus Bedrock can't draw
  natively (DESIGN §4).

What Geyser's custom-content API supports (knowledge, [Geyser custom blocks](https://geysermc.org/wiki/geyser/custom-blocks/),
[custom items](https://geysermc.org/wiki/geyser/custom-items/)):

- Collision boxes fit within [−8,0,−8]–[8,24,8], and selection boxes are capped at 16 high.
- Rotations come only in 90° steps.
- Light emission and dampening run from 0 to 15.
- States are mapped per Java block-state string into permutations.
- Items: Bedrock can't modify item properties at runtime, can't extend vanilla items, and can't stack wearables (MCPE-176931).
- Geyser "does not convert resource packs from Java Edition, and also does not generate custom block mappings automatically".
  A separate tool, Rainbow, does some of that.

## 6. How others approach it (knowledge only)

- **Geyser:** a protocol translator, now on Bedrock 26.40–26.71 and Java 26.4.1 ([geysermc.org wiki](https://geysermc.org/wiki/geyser/)).
  Geyser 1.72.0 (27 Oct) added NetherNet as the default ([freaksmc guide](https://freaksmc.com/blog/geyser-nethernet-bedrock-update-fix)).
  It no longer targets 1.21.1. **This is why we can't simply use it for ATM10: current Geyser speaks the newest Java, and our
  pack is pinned to 1.21.1.**
- **Hydraulic:** a server-side companion mod (Fabric and NeoForge modules) that works alongside Geyser. MIT licence, and "very
  early development". By the README, it needs Java 25 ([GeyserMC/Hydraulic](https://github.com/GeyserMC/Hydraulic)). Its
  custom-entity work ([PR #128](https://github.com/GeyserMC/Hydraulic/pull/128), merged 2026-12-19) reads mod client jars
  without loading them and converts GeckoLib and Blockbench models, because they're "nearly the same" as Bedrock's. The PR
  calls itself "not entirely comprehensive", and complex entities "are unlikely to work". Open issues include Bedrock players
  being unable to craft. It follows current Java (26.3), not 1.21.1. **Lesson for us:** a server-side mod that can *see* the
  registries and client assets is the right idea. It's also the only way to learn what a modded block looks like.
- **java2bedrock.sh:** a bash converter that turns Java item-model predicates into Bedrock geometry, attachables and Geyser
  mappings (AGPL-3.0, [Kas-tle/java2bedrock.sh](https://github.com/Kas-tle/java2bedrock.sh)). It doesn't run on Windows.
  Bedrock won't load blocks larger than about 1.9 blocks (MCPE-152191). **Lesson for us:** model conversion is mechanical
  (cuboids, UVs, rotations). We write our own converter from the Java model spec.
- **Console joining today:**
  - [MCXboxBroadcast](https://github.com/MCXboxBroadcast/Broadcaster) puts the server on a bot Xbox account's friends list, so it
    appears in the Friends tab. Tokens can expire ([guide](https://xgamingserver.com/docs/minecraft/install-mcxbox-broadcast)).
  - BedrockTogether is a phone app that makes a server show up as a LAN game ([Geyser: consoles](https://wiki.geysermc.org/geyser/using-geyser-with-consoles)).
  - Since 26.60, LAN relays have to speak NetherNet: [bedrock-lan-relay](https://github.com/7ucg/bedrock-lan-relay),
    [BedrockBridge](https://github.com/SkryxDev/BedrockBridge) and [bedrock-lan-proxy](https://github.com/glenndixon/bedrock-lan-proxy).
    **To verify:** whether BedrockTogether has been updated for 26.60.

## 7. Java side (protocol 767 plus NeoForge)

- Login and encryption ([minecraft.wiki: Encryption](https://minecraft.wiki/w/Java_Edition_protocol/Encryption)): Handshake →
  Login Start → Encryption Request (1024-bit RSA, DER SPKI) → Encryption Response (PKCS#1 v1.5) → Login Success. The cipher is
  AES-128/CFB8 with key = IV = the shared secret. Online-mode auth uses sessionserver `join`/`hasJoined` with Minecraft's
  signed-hex SHA-1. Encryption has been allowed in offline mode since 1.20.5.
- Configuration phase (1.20.2+): Select Known Packs → Registry Data (one packet per registry) → Update Tags → Finish
  Configuration ([wiki.vg Registry Data](https://wiki.vg/Registry_Data); the [minecraft.wiki draft](https://minecraft.wiki/w/User:LassiPulkkinen/sandbox/Java_Edition_protocol/Registry_data)).
- NeoForge 1.21.1 ([docs.neoforged.net 1.21.1 networking](https://docs.neoforged.net/docs/1.21.1/networking/)):
  - Mod payloads ride vanilla custom-payload packets and are versioned per mod, with a 1 MiB clientbound and 32 KiB serverbound
    cap.
  - Configuration tasks must be acknowledged, or "the server will wait forever".
  - Synced registries use integer IDs ([registries](https://docs.neoforged.net/docs/1.21.1/concepts/registries)).
  - **So our bridge has to act as a NeoForge client:** answer the channel negotiation, acknowledge every configuration task,
    and take the modded registry sync. **To verify:** the exact `neoforge:` handshake channels for 1.21.1. That means reading
    NeoForge's source for the facts and copying none of it.
  - The older FML2 handshake (Forge, 1.13+) used a `\0FML2\0` address marker and login-plugin messages
    ([wiki.vg merge: Forge handshake](https://minecraft.wiki/w/Minecraft_Wiki:Projects/wiki.vg_merge/Minecraft_Forge_Handshake)).
    That's history now, but it's useful for knowing what NeoForge moved away from.
- **Create, Mekanism and Minecolonies payloads aren't documented anywhere we read.** We'll learn them from each mod's source (all
  three are open source; check each licence) and from the companion mod's view inside the server (DESIGN §4).

## 8. Rust building blocks (for the stack choice)

| Crate | Licence | State | Source |
|---|---|---|---|
| str0m (sans-IO WebRTC: ICE, DTLS, SCTP) | MIT OR Apache-2.0 | 0.26.0, 2026-11-22 | [github](https://github.com/algesten/str0m) |
| webrtc (webrtc-rs) | MIT/Apache-2.0 | 0.21.5 / 0.22 alpha, active | [github](https://github.com/webrtc-rs/webrtc) |
| tokio | MIT | 1.55.0, 2026-12-20 | [github](https://github.com/tokio-rs/tokio) |
| azalea (Java client/bot) | MIT | follows 26.4.1, not 1.21.1 | [github](https://github.com/azalea-rs/azalea) |
| valence (Java server) | MIT | stale on crates.io (1.20.1) | [github](https://github.com/valence-rs/valence) |
| bedrock-rs | Apache-2.0 | git only | [github](https://github.com/bedrock-crustaceans/bedrock-rs) |
| Rust NetherNet crates | various | bedrock-crustaceans/nethernet and others, small | [github search](https://github.com/search?q=nethernet+rust&type=repositories) |

None of the Minecraft-specific crates targets *both* Java 767 and Bedrock 2259. That supports writing our own protocol layers.
We'd depend only on general-purpose plumbing: async I/O, crypto, WebRTC's DTLS and SCTP. See DESIGN §6.

## 9. Bedrock's add-on system: the backbone for mod content

The guiding idea: know the official Minecraft APIs intimately. They've changed a lot to make mod-making easier, and the new
add-on methods have produced some rather faithful ports.

### 9.1 Script API

- **Module versions:**
  - `@minecraft/server` stable **2.12.0** (beta 2.14.0) ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server/minecraft-server), updated 2026-12-09).
  - `@minecraft/server-ui` stable **2.4.0** ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server-ui/minecraft-server-ui)).
  - `server-net` ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server-net/minecraft-server-net)),
    `server-admin` ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server-admin/minecraft-server-admin))
    and `server-gametest` are pre-release only. server-net and server-admin work only on Bedrock Dedicated Server: the docs
    say they don't function in the game client or on Realms.
- **Manifest:** scripts are a `"script"` module in the BP manifest, with module dependencies by `module_name` and version
  ([Learn: scripting intro](https://learn.microsoft.com/minecraft/creator/documents/scripting/introduction)).
- **Where scripts run:** the docs call `@minecraft/server` server-side ([wiki.bedrock.dev](https://wiki.bedrock.dev/scripting/api-modules)).
  BDS controls allowed modules in `config/default/permissions.json` ([Learn: BDS scripting](https://learn.microsoft.com/minecraft/creator/documents/bedrockserver/scripting)).
  **No page we read says outright that a client joining a remote server never runs pack scripts.** We'll test it with BDS.
- **Custom components (V2):**
  - Registered in `system.beforeEvents.startup` through `blockComponentRegistry` / `itemComponentRegistry`. Parameters come
    from the JSON and reach the hook as `.params`. Components are stateless and can be shared across packs. The flattened V2
    form needs the Beta APIs and Custom Components V2 experiments
    ([Learn: custom components](https://learn.microsoft.com/minecraft/creator/documents/customcomponents),
    [Learn: V2 overview](https://learn.microsoft.com/minecraft/creator/documents/scripting/v2-overview)).
  - Block hooks: beforeOnPlayerPlace, onBlockStateChange, onBreak, onEntity, onEntityFallOn, onNamedTick, onNeighborChanged,
    onPlace, onPlayerBreak, onPlayerInteract, onRandomTick, onRedstoneUpdate, onStepOff, onStepOn and onTick
    ([Learn: BlockCustomComponent](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server/blockcustomcomponent)).
  - Item hooks: onBeforeDurabilityDamage, onCompleteUse, onConsume, onHitEntity, onMineBlock, onUse and onUseOn
    ([jaylydev docs](https://jaylydev.github.io/scriptapi-docs/features/custom-components.html)).
- **Tools for porting machines:**
  - `BlockPermutation.withState` / `setPermutation` ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server/blockpermutation)).
  - Dynamic properties, with strings up to 32,767 characters ([wiki.bedrock.dev](https://wiki.bedrock.dev/scripting/script-server)).
  - `BlockInventoryComponent`, documented for chest-like blocks; custom-block support isn't stated ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server/blockinventorycomponent)).
  - Pre-release `VirtualContainerManager` (in-memory script containers) ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server/virtualcontainermanager))
    and `BlockEntityStorageComponent` ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server/blockentitystoragecomponent)).
  - Custom commands (`CustomCommandRegistry.registerCommand`) ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server/customcommandregistry)).
  - Scheduling: run, runInterval, runTimeout and runJob.
- **Forms:**
  - `ActionFormData`, `MessageFormData` and `ModalFormData`. ModalFormData has divider, dropdown, header, label, slider,
    textField and toggle ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server-ui/modalformdata)).
  - The new data-driven **`CustomForm` (DDUI)** has buttons, images, sliders, toggles, dropdowns, text fields, rows of up to 3
    buttons, and controls bound to `Observable` values ([Learn](https://learn.microsoft.com/minecraft/creator/scriptapi/minecraft/server-ui/customform)).
    **To verify:** whether DDUI has a network packet a proxy could send.

### 9.2 Custom blocks, items and entities

- **Blocks** ([wiki.bedrock.dev block components](https://wiki.bedrock.dev/blocks/block-components), format 1.26.70):
  - Components include geometry, material_instances, collision_box, selection_box, light_emission/dampening,
    destructible_by_mining/explosion, flammable, friction, map_color, loot, tick, redstone_conductivity, redstone_consumer and
    redstone_producer, placement_filter, connection_rule, crafting_table, embedded_visual, item_visual, liquid_detection,
    movable, support, replaceable, tags and transformation.
  - Limits: `collision_box` takes **an array of up to 32 boxes**. Geometry is capped at **30×30×30 px**. Light runs 0–15,
    and the tick queue holds up to 100 per chunk per tick.
- **States:** boolean, integer, string or range, with **up to 16 values per state** ([block states](https://wiki.bedrock.dev/blocks/block-states)).
  We found no total-permutation cap stated.
- **Traits:** `placement_direction` (cardinal, facing, corner, 16-way), `placement_position` (block face, vertical half),
  `connection` (cardinal connections) and `multi_block` (2–4 parts) ([block traits](https://wiki.bedrock.dev/blocks/block-traits);
  multi-block arrived in 1.26.40, [Learn notes](https://learn.microsoft.com/en-us/minecraft/creator/documents/update1.26.40)).
- **No documented custom container screen for custom blocks.** `minecraft:crafting_table` gives a working crafting UI. The
  JSON UI docs list only hard-coded screens ([JSON UI](https://wiki.bedrock.dev/json-ui/json-ui-documentation)).
- **Items** ([item components](https://wiki.bedrock.dev/items/item-components)): icon, durability, food + use_modifiers,
  cooldown, digger, enchantable, repairable, rarity, glint, max_stack_size, block_placer, entity_placer, shooter, projectile,
  throwable, dyeable, wearable and storage_item (up to 64 slots). **Attachables** give held 3D models bound to the hand bones
  ([attachables](https://wiki.bedrock.dev/items/attachables)).
- **Entities:**
  - Properties are `bool`/`enum`/`float`/`int`, and `client_sync` makes them readable in the RP through `q.property`
    ([entity properties](https://wiki.bedrock.dev/entities/entity-properties)).
  - Render controllers choose geometry and textures from arrays indexed by Molang, with layered textures. Geometry can't be
    layered ([render controllers](https://wiki.bedrock.dev/entities/render-controllers)).
- **On the network:**
  - StartGame carries `Block Properties` as (name, definition) pairs. Mojang's docs give the definition only as "Map of
    block states. { key (component name):[label,value] }" with type `unknown`
    ([StartGamePacket](https://mojang.github.io/bedrock-protocol-docs/latest/packets/start-game-packet/)).
  - ItemRegistry (162) must follow StartGame for primary clients. Each entry has a name, an int16 ID, a component-based flag,
    a version and `Item Component Data` (type `unknown`) ([ItemRegistryPacket](https://mojang.github.io/bedrock-protocol-docs/latest/packets/item-registry-packet/)).
  - **That's why we use BDS as an oracle (DESIGN §4):** let Mojang's server encode our add-on, then read the bytes.

### 9.3 How the faithful ports were built (knowledge only)

- **Mekanism port** by Nyx77: unofficial, based on Java 1.21.1 v10.7.19.85, MIT, and it keeps Mekanism's copyright notice.
  It covers machines, energy cubes, cables, pipes, tubes, generators, the fission reactor, turbine, MekaSuit, QIO and
  radiation, with the original textures ([CurseForge](https://www.curseforge.com/minecraft-bedrock/addons/mekanism-port)).
  The page doesn't state the techniques.
- **Farmer's Delight: Bedrock** by Pupy200mine: unofficial, MIT, credits Vectorwing, and needs no experiments. It has a
  cooking pot with a custom UI, a skillet and a cutting board ([CurseForge](https://www.curseforge.com/minecraft-bedrock/addons/farmer-s-delight-bedrock-unofficial-port)).
- **Create-style recreations, none faithful:**
  - [create-bedrock-mechanics](https://github.com/heavenly-Devine-Demon-Cult/create-bedrock-mechanics) (MIT): server 2.0.0
    plus server-ui. Custom components, and a BFS network solver for RPM and stress. Rotation is shown with **8-frame
    flipbook textures**. Wrench status **forms**, and machines keep virtual item buffers in script state. By its own README
    it has "not been run inside an actual Minecraft Bedrock client".
  - [Steam & Gears](https://www.curseforge.com/minecraft-bedrock/addons/steam-gears) (EPL-2.0, alpha): server 2.6.0-beta,
    no experiments, array collision for pipes, an animated blaze entity, fluids, steam engines and vaults.
  - [Invent: Aeronautics](https://www.curseforge.com/minecraft-bedrock/addons/invent-aeronautics-add-on) (All Rights
    Reserved) claims contraptions, but doesn't say how.
- **Minecolonies:** no port. There are only original colony add-ons ([Minecraft Colonies](https://minercamp.com/addons/minecraft-colonies/),
  [Jerry's Colonies](https://for-minecraft.com/mods-for-minecraft-pocket-edition/6909-jerrys-colonies-be-addon-for-minecraft-bedrock.html)).
- **Conversion tools:**
  - [PortKit v2](https://github.com/anchapin/portkit-v2) (licence not stated): converts a mod jar to an .mcaddon. Deterministic
    converters do textures, recipes, lang and sounds. A validator is the oracle. An LLM agent handles only the "residue".
    It's guarded against invented stats or states, and "declined" is a valid outcome. Its
    [Create analysis (#173)](https://github.com/anchapin/portkit-v2/issues/173) counts about 334 own recipes across 17
    machine types, 1,239 unclaimed models and 9 entity types. It concludes that block-entity renderers drive rotation, that
    stress lives in code, and that contraptions have "no practical Bedrock equivalent".
  - [Rainbow](https://github.com/GeyserMC/Rainbow) (LGPL-3.0, a Fabric client mod, experimental) generates Geyser mappings
    and Bedrock resource packs, converting 3D item models into attachables.
  - Mojang's [Minecraft Creator Tools](https://learn.microsoft.com/en-us/minecraft/creator/documents/mctoolsoverview) (open
    source, `@minecraft/creator-tools`): validation, plus a CLI that renders model geometry to PNG.
- **Lessons:**
  - Faithful ports exist where the mod's content is mostly blocks, items and machines (Mekanism, Farmer's Delight).
  - Kinetics are done with flipbooks or entities.
  - Machine UIs use forms or crafting-table-style screens.
  - Contraptions are the unsolved piece everywhere.
  - Deterministic conversion plus a validator plus AI-for-residue is the method that scales.

## 10. Java's data-driven and modding APIs (1.21.1 plus NeoForge)

- **Data components (1.20.5+):** typed, namespaced entries on item stacks. Stacks store only non-default values, and `!`
  removes one. Defaults come from the item type ([minecraft.wiki: Data component format](https://minecraft.wiki/w/Data_component_format)).
  Components relevant to translation: custom_name, item_name, lore, enchantments, damage, max_damage, max_stack_size,
  dyed_color, potion_contents, trim, food, custom_data, container, bundle_contents and custom_model_data. Wire format: to
  verify.
- **Datapack registries:** enchantment (data-driven since 1.21), painting_variant, jukebox_song, damage_type,
  dimension_type, trim_material/pattern and worldgen ([minecraft.wiki: Identifier](https://minecraft.wiki/w/Identifier),
  [Data pack](https://minecraft.wiki/w/Data_pack)). They're sent in the configuration phase (§7).
- **Models** ([minecraft.wiki: Model](https://minecraft.wiki/w/Model)):
  - Cuboid elements run from −16 to 32. On 1.21.1, rotation is on one axis in 22.5° steps (block) or within ±45° (item).
    Later versions lift both limits.
  - Faces carry UV, cullface, a rotation in 90° steps, and tintindex. Display transforms go per context.
  - On 1.21.1, item overrides and predicates are still used. Item model definitions came in 1.21.4
    ([Items model definition](https://minecraft.wiki/w/Items_model_definition)).
- **Blockstates:** variants or multipart with `when`/`apply`, random weights and uvlock
  ([Blockstates definition](https://minecraft.wiki/w/Blockstates_definition)). Multipart maps onto Bedrock bone visibility
  and permutations.
- **NeoForge 1.21.1:**
  - Payloads and configuration tasks (§7), and synced registries ([NeoForge registries](https://docs.neoforged.net/docs/1.21.1/concepts/registries)).
  - **To read next:** data maps, datagen providers, menus and data slots, block-entity sync, capabilities, model loaders,
    and server-side access to mod-file resources. The NeoForge 1.21.1 docs index returned 404 to our fetcher, so those
    pages need direct URLs.

## 11. PlayStation (PS5 and PS4) on a locally hosted server

The target: a PS5 on the same home network joins a server the operator hosts there, next to the Xbox.

- **No server address on consoles.** PlayStation Bedrock, like Xbox, can't add a server by IP. Joins go through the
  Friends tab: LAN games, or a friend's joinable session ([Geyser wiki: Using Geyser with consoles](https://wiki.geysermc.org/geyser/using-geyser-with-consoles);
  [Apex Hosting: joining a Bedrock server on PlayStation](https://apexminecrafthosting.com/guides/general/how-to-join-a-bedrock-edition-server-on-playstation/),
  a host's guide).
- **LAN discovery is the same mechanism on every console since 26.60.** The game finds LAN worlds by NetherNet broadcasts
  on UDP 7551 and joins over WebRTC, signalled on the same port. Community projects that make a server show as a LAN game
  treat PlayStation as the same path as Xbox:
  - [SkryxDev/BedrockBridge](https://github.com/SkryxDev/BedrockBridge): Xbox works (tried on 26.71). PlayStation is "to be
    tried", noted as the same LAN mechanism from 26.60. Switch is the same from 26.70.
  - [FlowLabsWorks/NetherNetProxy](https://github.com/FlowLabsWorks/NetherNetProxy): aims at Xbox, PlayStation and Switch
    through the LAN list (UDP 7551). Only Xbox and Windows PC have been tested. PlayStation and Switch are untested.
  - [7ucg/bedrock-lan-relay](https://github.com/7ucg/bedrock-lan-relay/releases) v1.2 and v1.2.1 (bundling NetherNetProxy):
    "Tested end to end with a PS5 (Bedrock 1.26.71)". The PS5 joined the NetherNet LAN entry and was then transferred to a
    real server.
  - **So:** a PS5 on 26.71 does see and join a third-party NetherNet LAN entry, the same mechanism the bridge uses. Our own
    PS5 test is still Phase 1b (open question 14).
- **HTTPS is for remote joins, not LAN ones.** NetherNetProxy's notes (as of 2026-12-12) say "some devices need HTTPS" from
  26.70, and an Xbox on 26.70 connects with HTTPS only. bedrock-lan-relay v1.2.3 says consoles only join servers over HTTPS
  with a certificate for a host name. Both are about the HTTP signalling (`/v1/join`) a console uses for a *remote* server,
  after a Transfer packet. A LAN join is signalled over UDP 7551 itself (below), with no HTTP at all. Since the bridge is the
  LAN world, it needs no HTTPS for consoles at home. HTTPS matters for Phase 8 (away from home).
- **LAN signalling details** (FlowLabsWorks/NetherNetProxy [HOW-IT-WORKS](https://github.com/FlowLabsWorks/NetherNetProxy/blob/main/docs/HOW-IT-WORKS.md),
  observed on 26.60 and 26.70; MIT, read for facts):
  - the discovery header carries a u64 version after the sender ID: 1 since 26.70, 0 before;
  - kind 3 (reliable: recipient, nonce, sequence, then a whole kind-2 payload) and kind 4 (acknowledgement) since 26.70;
  - the world card is version 7: name, protocol, version, level, players, max, game type, editor, hardcore, two auth flags,
    a nonce and connection type 4 (LAN);
  - a LAN offer has no `a=identity`, and an answer over about 1,140 bytes is silently dropped by the console;
  - the console is the controlling ICE agent, so the host can be ICE-lite.
  Our implementation matches these and joins our own probe client end to end (`aether-bridge probe`).
- **Friend-join (Xbox Live session announce) covers PlayStation too.** Bedrock on PlayStation signs in with a Microsoft account
  for cross-play, and the Friends tab's joinable sessions come from Xbox Live. [MCXboxBroadcast](https://github.com/MCXboxBroadcast/Broadcaster)
  publishes a server as a session that the bot account's friends can join. Hosting guides say PlayStation players use it the
  same way ([Geyser wiki](https://wiki.geysermc.org/geyser/using-geyser-with-consoles)). One community report says PlayStation players
  reached the session but timed out on "connecting to external server" ([Geyser support thread on Answer Overflow](https://www.answeroverflow.com/m/1412584549375807611)).
  Its README names no NetherNet or 26.60+ support. For a PS5 at home, the LAN announce is the main path. Friend-join is for
  away from home.
- **PlayStation Plus.** The PlayStation Store listing says "PS Plus required for online play" ([PlayStation Store: Minecraft](https://store.playstation.com/concept/212779)).
  Older Mojang bug reports conflict on whether LAN play asks for it (one PS4 report of a PS Plus prompt on a local server;
  [MCPE-169380](https://bugs-legacy.mojang.com/browse/MCPE-169380), which didn't load when checked). A Microsoft account sign-in is
  needed for cross-play. **To verify** on the PS5: whether a LAN join to the bridge needs PS Plus.

## 12. World height: tall Java dimensions on Bedrock

Some world specs ask for Java dimensions spanning Y −512..512 (1,024 blocks, 1:1 vertical scale) with no sky ceiling, so
airships can climb far up. Java allows this: `dimension_type` takes `min_y` from −2032 to 2031 and `height` up to 4064, in
multiples of 16 ([minecraft.wiki: Tutorial: Adding a new dimension](https://minecraft.wiki/w/Tutorial:Adding_a_new_dimension)).

- **Vanilla Bedrock heights are fixed.** The Overworld is 384 blocks (−64..320). The Nether and End don't take custom heights
  ([Microsoft Learn: Creating custom dimensions](https://learn.microsoft.com/en-us/minecraft/creator/documents/scripting/custom-dimension-api-tutorial?view=minecraft-bedrock-stable),
  updated 2026-11-06; [minecraft.wiki: Dimension](https://minecraft.wiki/w/Dimension)). An older add-on component,
  `minecraft:dimension_bounds`, let a pack move the Overworld's limits to any multiple of 16 in −512..512
  ([Microsoft Learn: Data-driven overworld height](https://learn.microsoft.com/en-us/minecraft/creator/documents/datadrivenoverworldheight), 2023).
  The wiki's history says that from Preview 26.50.25 "vanilla dimensions can no longer be modified"
  ([minecraft.wiki: Dimension definition](https://minecraft.wiki/w/Dimension_definition)).
- **Custom dimensions are in stable Bedrock now, and reach exactly −512..512.** History per the wiki: a scripting registry
  behind Beta APIs in 26.20, stable from Preview 26.30.29, JSON dimension files in 26.50 (briefly capped at 384), and the full
  −512..512 range again from 26.50.26. The current component is `minecraft:dimension_height`:
  - `min_y` takes a multiple of 16, at least −512.
  - `height_range` takes a multiple of 16 from 16 to 1024.
  - `min_y + height_range` may not pass 512, and the top is exclusive.
  - So `min_y: -512, height_range: 1024` is the largest dimension Bedrock allows, and it matches the −512..512 spec block for block.
  - Generation is void only. A bridge doesn't need terrain generation, since it sends every chunk.
  - Players travel by `/execute in <id> run tp` or the Script API's `player.teleport` with a dimension. There's no portal system.
  - Sources: [Microsoft Learn tutorial](https://learn.microsoft.com/en-us/minecraft/creator/documents/scripting/custom-dimension-api-tutorial?view=minecraft-bedrock-stable)
    (the JSON path needs 1.26.50) and [minecraft.wiki: Dimension definition](https://minecraft.wiki/w/Dimension_definition).
- **How a client learns a dimension's height.** Bedrock has `DimensionDataPacket` (ID 180), described as "data-driven
  dimension properties": a map from dimension identifier to a definition holding height bounds and generator type
  ([Mojang protocol docs: DimensionDataPacket](https://mojang.github.io/bedrock-protocol-docs/latest/packets/dimension-data-packet/),
  protocol 2272). The page doesn't list the nested fields. Geyser models a Bedrock dimension as a minimum Y plus a height,
  and warns when a Java dimension is taller than Bedrock accepts ([Geyser commit](https://gitdab.com/GeyserMC/Geyser/commit/cf8114543e38032e02f27d672f8f98c919e2c112);
  knowledge only). **To verify** by the BDS oracle: load a pack with a −512..512 JSON dimension, join, and capture what the
  server sends (DimensionData, StartGame, ChangeDimension) and how the client names a custom dimension on the wire.
- **Sky.** The wiki notes the Overworld has sky features and atmospherics, and the End has a black sky. Custom biomes can set
  fog and sky colours (Microsoft Learn tutorial). Custom dimensions get a `minecraft:clouds` component from 26.60, with a cloud
  height in −512..512 ([minecraft.wiki: Dimension definition](https://minecraft.wiki/w/Dimension_definition)). Fog and
  atmospherics come from the resource pack. **To verify:** how dark a "space" sky can get on a custom dimension, by
  resource pack alone.
- **Other paths, rejected or kept as fallbacks** (our own reasoning, §3.5 of DESIGN):
  - a sliding vertical window inside a 384-block dimension;
  - stacked dimensions with handoff, which puts a loading screen at every seam.

## 13. Packet layouts from Mojang's schemas

[Mojang/bedrock-protocol-docs](https://github.com/Mojang/bedrock-protocol-docs) publishes a JSON schema per packet and type
for each release (1,036 files for 2259, updated 2026-12-15 for 1.26.71). Each packet's ID is in `$metaProperties
["[cereal:packet]"]`, and fields carry `x-ordinal-index`, `x-underlying-type` and `x-serialization-options` (`Compression`
= varint, `Big Endian`, `No size compression`, `Enum-as-Value`). The repository is "(c) Mojang AB. All rights reserved"
under the Minecraft EULA, so the schemas are **not** copied into this repository: `ab-bedrock::schema` reads a local copy
the operator downloads (`AB_PROTOCOL_DOCS`). The wire rules the schemas leave out (presence bytes for non-required fields,
varuint lengths, `oneOf` as a varuint index, untyped fields as network NBT) are ours, checked by decoding real server
packets for StartGame, ResourcePackStack and JigsawStructureData with no bytes left over. Where a schema's conditions
can't be expressed (LevelChunk's request-mode limit and cache list), the bridge writes the packet by hand.

## 14. Offline checks before the first real client (2026-12-28)

What could be settled without a console, against Mojang's schemas and notes:

- **Constant-led `oneOf` alternatives are their own discriminator.** Where every alternative's first field is a constant
  (item stack request actions, entity data entries, recipe item descriptors), the wire has that one byte and no separate
  index. Mojang's description of ItemStackRequest actions says so ("Each entry starts with an ItemStackRequestActionType
  byte"), and the entity data entry format (`key | type | value`) matches. The codec follows this rule now; before, entity
  data didn't encode at all.
- **Bare `integer` fields are signed varints.** `ItemStackNetIdVariant` has no size; Mojang's developer note on it says it
  projects to "its canonical single signed-VarInt encoding". The codec reads and writes bare integers that way.
- **Item moves:** a request built from the schema reads the same with the bridge's own reader (a test in
  `containers.rs`). What a real client sends still decides it.
- **Entity flag bits:** Mojang's notes name `ActorFlags` and `ActorDataIDs` entries but publish no values, so the bit
  numbers (baby 11, show name 14 and 15, breathing 35, gravity 48) and data keys (name 4, variant 2, scale 38) stay to
  confirm on a real client.
- **Still for a real client:** the custom block and item definition NBT, which sign-in form a LAN join sends, and how big a
  StartGame a console accepts (ours is about 7 MB before compression with every mod block's looks).

## 15. Consoles joining by address since 26.60 (phone apps) (2026-12-28)

Consoles can't type a server address, so players use a phone app. Since 26.60 the client has no RakNet, so the old apps
that showed a RakNet LAN game (BedrockTogether, Phantom, MCCompanion) no longer work for consoles
([DoomHosting: 26.60](https://www.doomhosting.com/blog/minecraft-bedrock-26-60-nethernet-replaces-raknet);
[Connect Hosting](https://connecthosting.net/blog/minecraft-nethernet-error-bedrock); BedrockTogether's own
[site](https://bedrocktogether.net/) still describes the RakNet method).

- **What works now:** an app shows a **NetherNet** LAN game (UDP 7551), lets the console join an empty world, and sends a
  Bedrock Transfer packet with the real server's address. The console then joins that address as a remote server:
  `GET /v1/join` and `POST /v1/join/{id}` on the server's TCP port, then WebRTC
  ([FlowLabsWorks/NetherNetProxy](https://github.com/FlowLabsWorks/NetherNetProxy) and its
  [HOW-IT-WORKS](https://github.com/FlowLabsWorks/NetherNetProxy/blob/main/docs/HOW-IT-WORKS.md); the Android app
  [7ucg/bedrock-lan-relay](https://github.com/7ucg/bedrock-lan-relay/releases) bundles it; a PS5 on 26.71 joined this way).
- **HTTPS:** a 26.70 console does those two requests over HTTPS only, with a publicly trusted certificate for a host name
  (bedrock-lan-relay v1.2 and v1.2.3; NetherNetProxy's README). A bare IP is HTTP only, which current consoles refuse;
  bedrock-lan-relay offers an optional relay service that gives a server a name with a certificate.
- **Other routes:** BedrockConnect 1.72.0 added NetherNet ([release](https://github.com/Pugmatt/BedrockConnect/releases/tag/1.72.0));
  DNS redirects stopped working on consoles with 1.26.70 ([BedrockDNS](https://bedrockdns.com/en/)); Friends-tab
  announcing needs an Xbox account (MCXboxBroadcast), which this project doesn't use.
- **The server's side** (Mojang's [NetherNet onboarding guide](https://mojang.github.io/bedrock-protocol-docs/guides/nether-net-onboarding-guide/)):
  the answer must carry `a=identity`, a base64 JSON envelope whose assertion holds a self-issued JWT with the operator's
  long-lived public key (`cpk`, a JWK) signed by it, and a detached ES384 JWS over the answer's fingerprint lines. Over
  plain HTTP the client pins `cpk` on first use and shows the player its fingerprint once; over HTTPS the certificate is
  the anchor. Full ICE, no trickle; the answer must hold a candidate the client can reach (a public address for players
  outside the network).

## Open questions, in order

1. The NetherNet LAN discovery format and the 26.70 reliable/ack signals: implemented from the sources (§11). Confirm with
   `aether-bridge listen` and a join from a real client.
2. Whether NetherNet skips the Bedrock handshake and encryption: capture.
3. The block-hash function and the sub-chunk palette layout: FNV-1a 32 over little-endian NBT `{name, states}` gives the
   known `minecraft:air` hash; states ordering and the palette layout to confirm on a real client.
4. NeoForge 1.21.1 handshake channels: NeoForge source.
5. The Login multiplayer-token verification path: answered (§3). Still to check on a real client: which form a LAN join
   sends (token, chain or both).
6. Whether Mojang's protocol-docs schemas are licensed for code generation.
7. Xbox Live session announce (friends-tab joins): the flow and terms of use.
8. Do clients ever run behaviour-pack scripts when joined to a remote server? Test with BDS.
9. Does the DDUI `CustomForm` have a packet a proxy can send, or is it script-only?
10. Can a custom block open a container screen without scripts (bridge mode)?
11. BDS licence terms for local use as a test oracle. Mojang Creator Tools' licence.
12. Licences per mod (Create, Minecolonies and the rest) before any standalone add-on is shared.
13. NeoForge: reading mod jar assets from a dedicated server; data maps, menus, capabilities.
14. PS5: it joins third-party NetherNet LAN entries on 26.71 (§11). Still to check on ours: the whole join, and whether it
    asks for PS Plus.
15. Tall worlds: does a 26.7x client joined to a remote server accept a custom dimension of −512..512 from the bridge
    (DimensionData plus ChangeDimension), with no add-on installed beyond the streamed packs? How heavy is a 1,024-block
    column on an Xbox and a PS5 (memory, frame time, sub-chunk requests)? Check with the BDS oracle, then on the consoles (§12).
