# aether-companion

A small NeoForge 1.21.1 server-side mod (Java 21): the bridge's eyes inside the server (docs/DESIGN.md §1 and §4.1).

- At startup it writes the content manifest: registries, block states and shapes, resolved models, textures, menus and entity
  models, one file per mod. Mod jars' client assets are read as files, never loaded as classes.
- At runtime it streams the state vanilla packets can't carry (contraption block snapshots, colony data for forms) to the
  bridge over its own channel.
- It checks the bridge's shared secret at login, so no one can bypass the bridge and claim a name.

Scaffolded in Phase 3 (docs/ROADMAP.md). No code yet.
