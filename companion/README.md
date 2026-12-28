# Aether Companion

A small NeoForge 1.21.1 mod for the Java server (Java 21): the bridge's helper inside the server (docs/DESIGN.md §1, §2
and §4.1). Java players don't need it: it's marked so clients with or without it can join.

What it does now (0.1.0):

- **Lets bridge players in.** The bridge adds a token to the handshake's host name: `AB1|name|xuid|time|nonce|HMAC`, signed
  with the companion's secret. A valid token (within two minutes, never reused) skips Mojang's session check for that
  connection, so the server keeps `online-mode=true` for Java players. The player gets UUID `0:xuid` and a name with a prefix
  (default `.`, set in `settings.properties`).
- **Lets bridge players past NeoForge's checks for NeoForge clients.** The bridge isn't a NeoForge client: it gets every ID it
  needs from the export below, and translates what the server sends. For bridge connections only, the companion passes
  channel negotiation, the mandatory data-map, extensible-enum and feature-flag checks, and drops mod payloads on channels the
  bridge doesn't have. Java players go through every check as before.
- **Sends item stacks in a form the bridge reads.** For bridge players, each stack goes out as its item and count with one
  `minecraft:custom_data` component: the original custom data, plus name, lore, damage and glint. The server keeps the real
  stacks.
- **Takes bridge players' chat unsigned.** They have no Mojang chat key, so with `enforce-secure-profile=true` their chat
  would be refused. Java players keep signed chat; Java clients show bridge players' lines as not secure.
- **Exports the server's registries** at each start, to `aether-companion/export/`: every block state with its ID, block and
  properties (modded ones included), items, entity types, data component types, biomes and dimension types.

Files, in `aether-companion/` in the server folder:

- `secret.txt`: made on first start. Give it to the bridge (point `AB_COMPANION_DIR` at this folder, or copy the file into
  the bridge's own vault). Keep it private: with it, anyone who can reach the server could log in as any bridge player.
- `settings.properties`: `namePrefix`.
- `export/`: rewritten on every start.

Build: `gradlew build` (Java 21; the first build sets up NeoForge and takes a while). The jar is `build/libs/`.

Next (docs/ROADMAP.md Phase 3): models, textures, menus and entity models for the add-on generator; a channel for state
vanilla packets can't carry (contraptions, colony data).
