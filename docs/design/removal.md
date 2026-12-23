# Removing mods from a world (Phase 2, step 7f)

Status: **built in v0.2.10, 2026-12-19** (as-built notes in place; ready to build 2026-12-18, draft 4): draft 1, its self-review, and review rounds 1 to 3 folded in
(Sjims approved every finding, round 2's two ideas, and the recommended answers). Round 3 judged it ready after
small fixes, which are in; no further round. The design pass cross-cutting §3
("Removing content: the startup question") asked for before 7f is built; that section stays the summary, this
page is the detail. Facts about SteelMC carry `file:line` (SteelMC 0.17.2, MC 26.3); unchecked ones say so.

## The goal

An admin removes a mod the usual way: takes it out of the folder and starts the server. Weld sees that the world
has content this server no longer has, **asks** on the console (or follows `missing_mods`), and on yes **backs up
and converts** every saved file holding that content: its blocks become air, its items disappear. Then the start
goes on and the world is clean, so re-adding the mod later is a fresh install. Never: a silently deleted chunk or
item, a half-converted world, a start that loops.

## What exists today (checked in code)

- **The start check**, `weld_api/src/content.rs:182` (`check`): compares `weld-content.toml` at the save root
  (a union of everything ever registered) with this server's content and returns `Err(message)` on any problem.
  It runs from an `after` hook on `resolve_worlds` in `Server::new_with_commands` (`weld_api/mod.toml:298-315`,
  `lib.rs:1018-1040`), before any world or region file is opened; `main.rs:350` exits cleanly on the `Err`.
  `new_with_commands` runs on the main thread inside `main_runtime.block_on` (`main.rs:181-191,344`,
  `steel/src/lib.rs:114`; not a runtime worker, so blocking there is allowed) and is given the server's
  `CancellationToken` (`server/mod.rs:662`).
- **World paths**: `steel:disk` worlds take an optional `path` relative to the save root
  (`chunk_saver/registry.rs:154-171`); the default is `<save root>/<domain>/worlds/<name>`, region files in its
  `region/`. An absolute `path` lands anywhere, even on another drive (`registry.rs:160-163`). The `after` hook
  on `resolve_worlds` sees the resolved `WorldStorageOutput { storage, level_data_path }` (`registry.rs:15-20`):
  the exact paths, but no height. A world's `min_y` comes from its generator config's dimension type
  (`generator_config.dimension_type()`), in the `ResolvedWorldsConfig` the `arg` hook already receives
  (`lib.rs:1020`); `start_check` is generic over the result (`lib.rs:1028`) and gets the concrete type.
- **The load path** (step 3b): an unknown name keeps a chunk on disk, unloaded (`weld_api/src/load.rs`).
- **The world tools** (step 3c), `weld_api/src/world.rs`: `check_saves` walks the default world folders only and
  guesses `min_y` from the name (`world.rs:133-134`); `discard_chunk` writes through a temporary file and a
  rename, with no sync (`world.rs:228-230`); `read_header` doesn't check the version (`world.rs:239-245`).
- **The chunk format**, `chunk_saver/format.rs:366-396` (`PersistentChunk`): a chunk-wide palette of block states
  by name and properties, sections indexing into it, biomes by name, block entities (`entity_type`, NBT bytes),
  entities (`entity_type`, NBT bytes, passengers), block and fluid ticks (`tick_type`), heightmaps, light (v20),
  postprocessing, structures, POIs (`format.rs:1152`). Region file: `STLR`, `FORMAT_VERSION` 24 at bytes 4..6
  (`region_manager.rs:179`), a 1024-entry table (offset, size, status), data from sector 3, each chunk wincode
  then zstd level 3 (`region_manager.rs:410-425`). A region of another version is renamed to `.v{n}.bak` and
  recreated by SteelMC (`region_manager.rs:125-137`).
- **Player files**, `player/player_data_storage/mod.rs:69-143` (private: Weld needs `[[widen]]`):
  `PlayerDataFile` (wincode, `encode_player_file` at `:565`) with `inventory` and `ender_items` as
  `SlotFile { slot, item_nbt }`, plus `root_vehicle` and `ender_pearls` holding whole `PersistentEntity`s. Data at
  `<save root>/<domain>/players/data/<uuid>`, stats at `players/stats/<uuid>.toml` (`file_storage.rs:351-362`);
  `global/players` holds only the last domain (`mod.rs:146-149`). **Every save keeps the previous version**:
  `write_atomic_path_locked` copies the old file to `<file>.old` / `<file>.toml_old` before replacing it, and a
  missing file is restored from that copy (`file_storage.rs:398-412,428-443`); a leftover `.tmp` is deleted, never
  used (`:466-476`). Writes are synced (`:488-507`).
- **Items in NBT**: a stack is a compound with `id`, `count`, `components` (`steel-registry/src/item_stack.rs:
  1020-1063`); block-entity containers keep flat `Items: [{Slot, id, count, ...}]`
  (`randomizable_container/storage.rs:142-150`); the `minecraft:container` component holds `[{slot, item}]`;
  bundles and `charged_projectiles` lists of stacks; an item frame's `Item` (`item_frame/entity_impl.rs:191`), an
  item entity's `Item` (`item_entity.rs:762`), brushable blocks' and item displays' `item`, and `equipment.<slot>`
  (`living_entity.rs:210-220`) are fields. **An item SteelMC can't read is dropped silently** (`item_stack.rs:1053-1060`: a
  component that fails to load drops the whole stack), which the load path records only while a decode scope is
  open.
- **Blocks in entity NBT**: falling blocks (`entity/entities/objects/items/falling_block.rs`), block displays,
  minecarts' display block, primed TNT, arrows' `inBlockState` (`arrow.rs:840`). `block_state_nbt::save` writes a
  default state as a **bare string** `"mod:block"` and other states as `{id, properties}`
  (`block_state_nbt.rs:15-35`).
- **Names in item components**: holder sets (`can_place_on`, `can_break`, `repairable`, `tool` rules,
  `pot_decorations`) list item and block ids as plain strings; one unknown entry drops the whole stack
  (`patch_persistence.rs:201`, `holder_set.rs:224`). Unimplemented block entities keep their NBT raw and never
  decode their `Items` (`unimplemented.rs:69-77`); `block_entity_data`, `entity_data` and `custom_data` aren't
  decoded as stacks. Nothing counts the stacks SteelMC loads (the decode scope only notes unknown ids,
  `steel-utils weld.rs:42-56`).
- **Entities that don't exist in SteelMC yet**: villagers, horses, armour stands (`mobs/passive` has chicken,
  cow, mooshroom, pig, sheep, squid). Their tests wait until they exist.
- **Other saved data**: scoreboards (criteria like `minecraft.mined:gems.ruby_ore`), command storage (any NBT,
  items too), random sequences and maps (`server/mod.rs:923-929`).
- **The console**: SteelMC's reader starts in `init_tracing` (`main.rs:201`), before `SteelServer::new`
  (`:344`). Each line goes to `dispatch_command` (`steel/src/logger/input.rs:421`), which sends it on only if
  `SERVER` is set (`:423`, set at `main.rs:359`): during the start a typed line is echoed and dropped. With a
  plain stdin (a pipe, systemd, Docker without `-i`) the reader is `plain_input_main` (`input.rs:49-65`): its
  loop runs inside a closure given to `spawn_blocking`, and at end of input (or a non-UTF-8 line) it stops
  silently. Region files are written **in place** (`region_manager.rs:107-111,198,308`). Ctrl-C (a signal, or a key in raw mode, `input.rs:316`) cancels the server's token.
- **No session lock**: nothing stops a second server on the same save (round 1, grep).
- **Not yet in Weld**: modded block-entity and entity types; every block entity and entity in a save is
  vanilla's, possibly holding modded items or block states.

## Options

### When to convert

| Option | Pros | Cons |
|---|---|---|
| A. **At the start, the whole world at once** (chosen in cross-cutting §3) | the world is clean when the server opens; re-adding the mod is a fresh install everywhere | the start takes as long as the scan |
| B. Chunk by chunk as they load | no long start | unvisited chunks keep the content; re-adding brings it back. Rejected (Sjims, 2026-12-12) |
| C. An offline command | explicit | a step admins don't know to take. Replaced by the question (Sjims) |

### How to convert a chunk

| Option | Pros | Cons |
|---|---|---|
| A. SteelMC's decode, change, encode | its own code | the decode refuses these names and drops what it doesn't understand. Rejected |
| B. **Edit `PersistentChunk` and the NBT bytes directly** (chosen) | touches only what's removed; keeps what SteelMC doesn't read | must keep up with the format: pinned by a byte-for-byte round-trip test |

### How to replace files safely

| Option | Pros | Cons |
|---|---|---|
| A. Dry-run convert and verify everything, then convert again and write (draft 1) | memory stays small | converts twice; verifies different bytes than it writes |
| B. **Write every converted file beside its original, verify it from disk, then swap** (round 1, chosen) | converts once; verifies the exact bytes; resuming is "finish the swaps" | needs disk space for the new files (checked first) |

### What a removed item inside NBT becomes

| Option | Pros | Cons |
|---|---|---|
| A. Delete any compound whose `id` is a removed item (draft 1) | one rule | leaves invalid holders (a `{slot, item}` with no item, a trade without its price); `id` is a common key |
| B. A rule per known place | exact | misses places |
| C. **A stack is a compound with `id` and `count` or `components`; it goes with its holder** (round 1, chosen) | one rule, no invalid holders | a holder we don't know becomes a list element dropped whole (see below), which verification checks |

## Chosen design

### 1. Splitting the problems

The start check splits what it finds. **Not removable comes first**: if there is any, the start stops as today
before any scan, even when removable problems exist too (round 2).
- **Removable**: a missing mod's blocks and items; a present mod's blocks or items that are gone (this includes
  generated items no longer made, like `ore_pieces:tin_piece`: "ore_pieces no longer makes it"; no `from` set,
  Sjims 2026-12-18).
- **Not removable** (stop, as today): a property or value gone, a property added without `migrate_property`.

Removable problems and `missing_mods` (Weld API's config):
- `"stop"`: stop with today's message plus the setting's name; **no scan**.
- `"ask"` (default) or `"remove"`: scan (§2), then ask (§3) or go straight on.

**A lock** (round 2's idea): taken **first**, before leftovers are cleaned or a mark is read (round 3); held to
the server's exit; `weld steel world check` and `discard-chunk` take it too. `File::try_lock` on
`<save root>/weld.lock`; a second server on the same save, or a new one started while an old one is still
writing, is told and stops. (SteelMC has none.) The OS releases it if the process dies.

**Pending folders**: names whose content remains only in folders the server can't convert now (an unconfigured
world folder, a region with a damaged table) are kept in the content list as `pending = ["<folder>", ...]` under
their mod. The start check reports pending names in one log line and doesn't ask; they're converted the next time
a start has that folder configured (round 2). A pending name that is registered again loses its `pending` entry; a
damaged region in a configured world is retried at every removal and by `world check`, and stays pending until
the admin repairs or discards it (round 3).

### 2. The scan

Prints "Weld: scanning the world for removed content…" with progress every few seconds.
- **Worlds**: every world `resolve_worlds` resolved (exact region paths, each with its dimension's `min_y`), plus
  any folder under `<save root>/<domain>/worlds/` not configured now (its `min_y` is unknown: scanned and reported,
  **not converted**: its names become pending, §1).
- **Region files**: header version must be 24 (others are skipped and reported: SteelMC will rename them anyway);
  each chunk read to `PersistentChunk` only (zstd + wincode, no SteelMC decode), parallel per region file (rayon).
  Looked at: palette names; in block-entity and entity NBT (passengers too): item stacks (any compound with a
  string `id` naming an item, with or without `count`: SteelMC accepts both, `item_stack.rs:1064-1068`), block
  states (bare strings and `{id, properties}`) at the known keys `BlockState` (falling block), `block_state`
  (primed TNT, block display), `DisplayState` (minecart), `inBlockState` (arrow), `blockState` (moving piston,
  `piston_moving.rs:613,629`), ids in holder sets inside stacks; ticks. Free text (signs,
  names, books) is never scanned. A raw stack count per piece is kept for verification (§5).
- **Player files**: `players/data/<uuid>` and its `.old`, `players/stats/<uuid>.toml` and its `.toml_old`.
- **Command data** (scoreboards, command storage, maps): scanned for removed names and **reported only** (not
  converted; listed in the question so the admin knows).
- **Names the content list doesn't know** (an admin edited it, round 1): reported with `load::unknown_names`,
  never converted.

Result: the files holding removed content, with counts per name; chunks that already fail SteelMC's decode for
another reason are noted (they're left alone, §5). `weld steel world check` runs the same scan.

### 3. The question

```
Weld: this world has content this server doesn't have any more:
  - mod tin_mod 1.2.0 (not installed): 2 blocks, 3 items
  - ore_pieces:tin_piece (ore_pieces no longer makes it)
  Found in 214 chunks in 3 worlds and 2 player files (scanned 18,402 chunks in 6 s).
  Also named in: the scoreboard objective "tin_mined" (not changed).
Remove it from this world? Its blocks become air (with what's inside them), its items disappear.
Only the affected files are changed; they're backed up first to <path>.
Type yes to remove, no to stop. (missing_mods in config/weld/weld_api.toml answers this ahead of time.)
```

- **Reading the answer**: a `head` hook on `dispatch_command` (`input.rs:421`) sends the line to a waiting
  channel while a question is open, and returns (nothing else sees it).
- **No console**: an `arg` hook on the closure given to `spawn_blocking` in `plain_input_main` (`input.rs:52`)
  wraps it: run the reader, then mark "console closed" (round 2: a hook "after the loop" can't be expressed). If it's closed (or closes while waiting), the start stops: "nobody can answer on this console; set
  `missing_mods = "remove"` or `"stop"`".
- **The answer is echoed** (the hook skips SteelMC's echo, so it prints it itself).
- **The wait**: `recv_timeout(1 s)` in a loop (the main thread may block, round 2) that also checks the server's token, kept
  by an `arg` hook on `service_keys.start(cancel_token.clone())` (`server/mod.rs:682`). Ctrl-C stops the start.
  With a live console and no answer, it waits, repeating a one-line reminder every minute (Sjims, 2026-12-18:
  no crash loop under auto-restart).
- Answers: `yes`/`y` remove; `no`/`n` stop (nothing touched); anything else repeats the question.
- **Ctrl-C** later on: before the mark, the removal stops cleanly (new files deleted); during phase `"backup"`,
  the backup, the new files and the mark are deleted (as a resume of that phase would, §7); during the swap or a
  restore it finishes that first, then stops (a second Ctrl-C doesn't kill the process, `shutdown.rs:28-33`).

As built (7f-4): when the scan finds the removed content nowhere this server can convert, there's nothing to
ask: the names leave the content list (nothing found at all), or become pending (found only in folders this
server doesn't load), with a log line. Ctrl-C is checked while waiting for the answer and once more before the
mark; from the mark on, the removal runs to its end (it takes seconds, and a resume would finish it anyway).

### 4. Space

Before writing anything, **per volume** (world paths can be on other drives): free space must cover the new
files (about the size of the affected files) plus the backup copies of the files on that volume. Otherwise the
start stops, saying how much is needed where. A generated-ore mod can touch most region files, so this is a real case.

### 5. Converting and verifying (nothing replaced yet)

At start, with no mark, leftover `*.weld-new` files from a crash during this step are deleted first (round 2).

Each affected file is converted once, in memory, written **beside** the original as `<file>.weld-new`
(synced), then read back from disk and verified. Unchanged parts stay byte for byte.

**A piece** is one block entity, one entity (with its passengers), one player-file slot, or a chunk's block data
(palette, sections, ticks, POIs). Pieces the conversion doesn't edit are copied byte for byte; that's what lets
verification tell old damage from new (below).

**A chunk**:
- palette entries naming a removed block become `minecraft:air` (no properties; two air entries decode fine,
  tested). A waterlogged removed block becomes air too (water would be an idea for later);
- block entities at positions holding a removed block go (a modded chest's contents with it); positions come
  from the sections and the world's real `min_y`;
- a block that is still there but stopped keeping things (`keeps` in the content list, step9f.md) stays, and its
  `weld:block` entity goes with what's in it; the question says how many items that is;
- block ticks for removed blocks, and POIs and postprocessing entries at removed positions, go;
- the removed parts are always converted, even in a chunk that also names other unknown content (that content is
  left as it is and reported);
- light and heightmaps: the chunk's stored light is dropped so SteelMC relights it, if a spike shows it does
  (open question 1); heightmaps likewise.

**The stack rule** (round 2: explicit), in block-entity and entity NBT, passengers included:
- a **stack** is a compound with `id` and (`count` or `components`); free text is never looked at;
- a removed stack **inside a list** takes the nearest enclosing **list element** with it: a flat `Items` entry, a
  `{slot, item}` wrapper, a bundle or `charged_projectiles` entry (and, when they exist, a villager offer);
- a removed stack **in no list** loses its field: `Item` / `item` / `RecordItem`, `equipment.<slot>`, an arrow's
  `weapon` (`arrow.rs:879`), a firework's `FireworksItem` (`firework_rocket.rs:427`), throwables', fireballs' and
  the eye of ender's `Item`, a component value such as `use_remainder` (round 3);
- **goes whole** instead: an item entity (`minecraft:item`) or item display left without its item;
- names of anything else a mod registered (attributes, sounds, and from 9g-4 on effects, enchantments and the like) go out
  of kept stacks' components by the table in step9g.md, "Names on items"; also out of a placed banner's layers;
- inside kept stacks, holder-set entries (`can_place_on`, `can_break`, `repairable`, `tool` rules,
  `pot_decorations`) naming a removed block or item go; a holder set left empty is dropped with its rule (an
  empty `can_break` would mean "breaks nothing", the closest to the removed meaning). As built (7f-2): a pot's
  removed decoration becomes `minecraft:brick` instead, since its four sides are positions.

**Entities** (9i-5): one of a removed kind goes, alone: who rides it stays, at its own place. Kinds of mobs are also named by spawners
(`SpawnData`, `SpawnPotentials`), hives (`bees`), spawn eggs (`entity_data`) and the statistics `killed` and `killed_by`.

**Block states in entities**: a bare string or an `{id, ...}` compound naming a removed block, at the known keys:
a falling block, block display or primed TNT goes whole; a minecart's display block is removed (the field); an
arrow's `inBlockState` is removed (the arrow falls as if the block broke); a moving piston's `blockState`
becomes `"minecraft:air"` (its load already falls back to air, `piston_moving.rs:615`; round 3). NBT blobs holding
nothing removed are not re-serialized; NBT that doesn't parse is left as it is.

**A region file**: header rebuilt (each entry's status kept), chunks packed from sector 3, unchanged chunks
copied byte for byte. A region whose table is damaged (overlapping entries) is left untouched and its names
become pending (§1). A region of another version is skipped: SteelMC replaces it anyway.

**A player file** and its `.old`: inventory and ender-chest slots holding a removed stack go; other stacks by the
stack rule; `root_vehicle` and `ender_pearls` entities as chunk entities. Stats and their `.toml_old`: removed
keys go. Encoded with `encode_player_file`.

**Verification**, per new file, from its bytes on disk (round 2: draft 2's rules couldn't work, since every
affected chunk fails to decode before; round 3: item failures are recorded per chunk and thread
(`steel-utils/src/weld.rs:7-40`), so they're judged per stack, not read from the scope):
1. **No removed name is left** in the parts the scan looks at.
2. **Raw counts**: Weld's own walk counts stacks (nested ones too), block entities and entities per piece; the new
   file's counts equal the original's minus exactly the planned removals.
3. **Every kept stack behaves as before**: Weld's walk decodes each kept stack itself with
   `ItemStack::from_borrowed_compound`, in the original and in the new file. A stack that held nothing removed must
   give the same result (decodes, or fails) in both; a stack that held something removed (a cleaned holder set, a
   bundle that lost an entry) must decode afterwards.
4. **Edited pieces load**: the new chunk is decoded whole once (block data, with its world's `min_y` and height,
   `chunk.rs:384`, and `Weak::new()`, so POI restore is skipped, `chunk.rs:453`); then each **edited** block entity
   and entity is decoded on its own (`persistent_to_block_entity_at`, `persistent_to_entity_tree_at_level`,
   `entities.rs:239,284`; player-file entities with `persistent_to_entity_at_level`, `:333`; all need `[[widen]]`).
   An edited entity whose type SteelMC can't load at all (no load factory, `entity/registry.rs:250-263`; a horse
   today) is checked by rules 1-3 only. Player files: `decode_player_file`, then each slot and entity on its own
   (`into_persistent` fails the whole file on one bad slot, `player_data_storage/mod.rs:407-412,552-562`).
5. **Untouched pieces** are byte-identical to the original; old damage in them (or in kept stacks, rule 3) is
   noted in the report, never blocking.

Any failure in 1-4: every `.weld-new` is deleted, nothing was replaced, no mark exists; the start stops with the
list of what failed ("report this to Weld"). With `"ask"` the next start asks again; with `"remove"` and an
auto-restart, every start converts and fails again (accepted: it changes nothing, and the log says why).

### 6. Mark, backup, swap

Only after every new file is verified:
1. **Mark** (round 2: before the backup): `weld-removal.toml` (temporary file, sync, rename): the names removed,
   the backup folder, the `(original, new)` pairs as paths relative to the save root where possible (absolute
   for worlds elsewhere), each new file's SHA-256 (round 2's idea), `phase = "backup"`.
2. **Backup**: each original goes to `<save root's parent>/backups/weld-removed-<date>-<time>/` keeping its
   relative path (absolute ones under `outside/<drive>/...`), plus `weld-content.toml`. A hard link where the
   original's volume allows, else a synced copy. **`RESTORE.txt` is written last**: a backup without it is
   incomplete. Until the swap, a linked backup shares data with the live file; nothing runs in between (the lock),
   and §7 handles a crash there. Every complete backup is kept (Sjims); the log says where.
3. The mark's `phase` becomes `"swap"`.
4. **Swap**: each `<file>.weld-new` is renamed over its original after its hash is checked. On Windows a rename
   can fail while an indexer, a virus scanner or a panel's backup holds the file: retried with backoff for up to
   a minute, then the start stops naming the file (the mark stays, §7). On Unix each swapped file's folder is
   synced.
5. **Finish**: the content list drops the removed names, except pending ones (temporary file, sync, rename); then
   the mark is deleted; then the start check runs again (it must pass) and the start goes on.

Every write of Weld's own is synced before its rename, and the parent folder on Unix, as SteelMC does
(`file_storage.rs:488-507`); `discard_chunk` and `ContentList::write` get the same fix.

### 7. Resuming

A mark at start means a removal stopped after verification. Before anything else:
- **Phase `"backup"`** (a crash while backing up): the backup is incomplete or unproven; it's deleted, the mark
  is deleted, the `.weld-new` files are deleted, and the start begins again from §1 (nothing was replaced).
- **Phase `"swap"`**, and **any** of its names is registered again (the admin re-added the mod): it asks "a
  removal of X was interrupted, but X is installed again: finish removing it (yes), or keep it and cancel the
  removal (no)?". With no console it follows `missing_mods` (`"remove"` finishes, `"stop"` and `"ask"` stop with
  the question in the log). **"No"**: the mark's phase becomes `"restore"` first; then each pair whose original
  is **not the same file** as its backup (file id compared: a hard-linked, unswapped original is its backup, and
  copying a file onto itself empties it, round 3) is restored by copying the backup to a temporary file and
  renaming it over the original; `weld-content.toml` likewise; then the `.weld-new` files, the backup and the
  mark are deleted.
- **Phase `"restore"`** (a crash during "no"): the restore is finished as above, never anything else.
- **Phase `"swap"`** otherwise: it finishes the swaps. A pair counts as swapped when the original's hash equals the
  recorded new hash (a missing `.weld-new` proves nothing: round 3); a pair whose `.weld-new` hash doesn't match
  stops the start with the file named. Then §6.5. No new backup is made.

As built (7f-3): a restore never compares file ids. Each original is restored by writing the backup's bytes to
a temporary file renamed over it, which can't empty a hard-linked original, and a pair whose original already has
the backup's hash is skipped. The space check counts a backup copy on the backup folder's volume whenever hard
links don't work there (probed) or the file is on another volume. The pending-name test ("logged, not asked;
configuring the folder converts it") moves to 7f-4 with the start's question; 7f-3 keeps the names with their
folders (`pending`) and clears them when they're registered again.

Restoring a backup by hand: `RESTORE.txt` says to stop the server, copy the folder back over the save (and the
`outside/` files to their places), and delete `weld-removal.toml` if it's there.

### 8. While the server runs

Unchanged: nothing is removed while running.

## Performance budget

- The scan reads every chunk once, only when the start check found removable content (never on a normal start,
  never for `"stop"`). Budget: under 1 ms per chunk on one thread for zstd + wincode + the NBT walk, parallel per
  region file. Measured in 7f-1 on a generated test world (target: 20,000 chunks in under 10 s on Sjims's PC).
- Converting and verifying touch only affected files; hard-linked backups cost nothing.

## Bugs we could cause

| Bug | Consequence | Test | Step |
|---|---|---|---|
| A converted chunk doesn't decode | the chunk stays unloaded | verification; test: modded blocks, items in a chest, a shulker in a chest, a bundle: decodes, no unknown names | 7f-2 |
| A stack is dropped silently by SteelMC after conversion | item loss with verification passing | raw counts plus the per-stack decode (rule 3); test: a vanilla pickaxe whose `can_break` names a removed block survives, without that entry | 7f-2 |
| Every affected chunk counts as "already broken" | nothing converted | per-piece and per-stack rules; test: a chunk with a removed block and a removed item is converted and verified | 7f-2 |
| Old damage blocks the removal | removal impossible | untouched pieces byte-identical; test: a chunk with an unrelated broken block entity and a removed block converts, the broken piece unchanged | 7f-2 |
| A bare-string block state is missed | the entity fails to load | test: a falling block of a removed block in its default state (bare string) goes | 7f-2 |
| A `{slot, item}` left as `{slot}` | the container fails | test: the `container` component loses the whole wrapper | 7f-2 |
| A whole player file rejected for one slot | the player can't join | per-slot verification; test: a file with an old unreadable slot and a removed item converts | 7f-2 |
| A vanilla stack next to a removed one is lost | data loss | test: a shulker with diamonds and a ruby keeps the diamonds | 7f-2 |
| An invalid holder is left | the chunk or entity fails to load | tests: an item frame, mob equipment, an item entity, a brushable block, an item display (villager offers and armour stands when SteelMC has them) | 7f-2 |
| A block state in an entity is left | the entity fails to load | tests: falling block, block display, primed TNT, minecart, an arrow stuck in a removed block | 7f-2 |
| Wrong `min_y` | a vanilla chest beside a removed block is deleted | tests: overworld (-64), a custom dimension: the vanilla chest stays | 7f-2 |
| A damaged or otherwise unknown chunk blocks every removal | removal impossible | test: such a chunk is left byte for byte and noted; the removal finishes | 7f-2 |
| An unchanged chunk changes | silent format drift | test: decode and encode of an unchanged chunk is byte-identical | 7f-2 |
| A region of another version is rewritten | SteelMC can't read it | test: skipped and reported | 7f-1 |
| A world on a custom path is missed | content left; list drops it | test: a world with `storage.config.path` is converted | 7f-1 |
| An unconfigured world folder is converted with a guessed `min_y` | data loss | test: reported, not converted; the names become pending | 7f-1 |
| Pending names ask at every start | an endless question | test: a pending name is logged, not asked; configuring the folder converts it | 7f-3 |
| A world on another drive | backup paths, links and the space check wrong | test: an absolute world path: backed up under `outside/`, space checked per volume | 7f-3 |
| Removable and non-removable problems together | converted, then the final check fails | test: stops before scanning | 7f-1 |
| `.old` / `.toml_old` player files keep removed items | items come back after a lost file | test: both converted; SteelMC's restore from `.old` holds no removed item | 7f-2 |
| Verification fails and the next start loops | stuck server; a re-added mod's content removed | test: failure leaves no mark and no `.weld-new`; the next start asks again | 7f-3 |
| Mark present and the mod re-added | content of a present mod removed | test: asks; "no" copies every original back and deletes the backup | 7f-3 |
| A crash while backing up | a linked backup that changes with the live files | mark first, `RESTORE.txt` last; test: crash mid-backup, the next start deletes it and starts over | 7f-3 |
| "No" copies a hard-linked original onto itself | the file emptied | same-file check; test: "no" with linked, unswapped files keeps them intact | 7f-3 |
| A crash during "no", then yes | restored files counted as swapped, names dropped | `"restore"` phase, swapped judged by hash; test: crash mid-restore with linked backups, restart | 7f-3 |
| Old damage in a stack beside a removed one | removal blocked forever | per-stack rule 3; test: a chest with a removed ruby and an unreadable vanilla stack converts, the bad stack unchanged | 7f-2 |
| An edited horse can't be decoded | verification fails on a correct conversion | entities with no load factory checked by rules 1-3; test with a `root_vehicle` horse | 7f-2 |
| A stack in a field outside any list | invalid entity, or the stack left | tests: an arrow's weapon, a firework's item | 7f-2 |
| A moving piston pushing a removed block | the block comes back when the mod returns | test: its `blockState` becomes air | 7f-2 |
| A `.weld-new` changed between verification and swap | an unverified file swapped in | hashes in the mark; test: a tampered file stops the resume | 7f-3 |
| Leftover `.weld-new` files after a crash before the mark | clutter, confusion | deleted at start; test | 7f-3 |
| Ctrl-C during the swap | half-swapped world | the swap finishes first; test: cancel the token mid-swap | 7f-4 |
| A crash mid-write | SteelMC deletes chunks | new files beside the originals, synced, renamed; test: a crash before the swap leaves originals intact | 7f-3 |
| A crash mid-swap | half-converted world | test: resume finishes the swaps with the first backup | 7f-3 |
| Restoring the backup, then starting | the restored files converted again | `RESTORE.txt` says to delete the mark; test: restore with the mark deleted starts clean | 7f-3 |
| Disk full | partial files | space check; test: too little space stops before writing | 7f-3 |
| A locked file on Windows | the swap fails | retry, then a clear stop; test with a file held open | 7f-3 |
| A second server on the same save, or an old one still writing | two writers | the lock for the server's life; test: a second start on the same save stops with a message | 7f-3 |
| Content list drops names before files are swapped | unconverted files with no record | order: swap, list, mark; test: crash at each step | 7f-3 |
| Nobody can answer the console | waits forever | test: stdin at end of input stops with the `missing_mods` message | 7f-4 |
| Ctrl-C during the question doesn't stop | stuck process | manual, in the in-game test | 7f-4 |
| A line typed during the question also runs as a command | fragile | the hook consumes it; unit test | 7f-4 |
| "No" lets the start go on | a world with unknown content loads | test: "no" stops, nothing written | 7f-4 |
| A property loss offered as a removal | blocks converted for a mod update | test: a lost property still stops | 7f-1 |
| Scoreboards or command storage naming removed content are missed | surprising leftovers | test: reported in the question | 7f-1 |

## Data-lifecycle scenarios (each a test)

Added to cross-cutting §3's table: a mod's blocks in a chunk with vanilla blocks, a chest, a scheduled tick; its
items in a player's inventory, ender chest, a horse they ride, an ender pearl in flight, a `.old` player file;
two mods removed at once; one removed and one added at once; a removal interrupted at each step, then resumed; a
removal answered "no", then the mod re-added; an interrupted removal with the mod re-added; `missing_mods =
"remove"` with no console; several domains; a world on a custom path, one on another drive; an unconfigured
world folder, later configured; a removal and an unrelated property loss at once.

## Open questions

1. ~~**Light and heightmaps**~~ answered in 7f-2 from SteelMC's load code: a Full chunk's saved light is used as
   it is and missing sky sections become zero (`light.rs:59-76`), so nothing relights it: light is **kept** (a
   removed glowing block leaves stale light until a neighbour changes). Missing heightmaps are recomputed from
   the sections on load (`heightmap.rs:564`): they're **dropped** in chunks whose blocks changed.
2. **Hard links on Windows** (NTFS supports them; a panel's mounted volume may not): fall back to copying, so
   this only affects speed and space. Checked in 7f-3.

Answered (Sjims, 2026-12-18): wait for an answer on a live console; drop `from`; backups next to the save root,
all kept. Answered in round 1: Ctrl-C reaches the token in raw mode too; the player file layout.

## Build order

| Step | What | Done when |
|---|---|---|
| **7f-1** | Removable vs not; the scan (resolved worlds, unconfigured folders, region versions, chunks to `PersistentChunk`, NBT walk, player files and `.old`, command data reported); `world check` uses it; measured | scan tests on a test world with modded content in every place above |
| **7f-2** | Converting chunks, region files and player files to `.weld-new`; verification; the light spike | conversion tests (bug table) |
| **7f-3** | Space check, lock, backup, mark, swap, finish, resume; the sync fix for `discard_chunk` and the content list | crash-at-each-step tests |
| **7f-4** | The question: `missing_mods`, the console hooks, the wait | in game: remove `ore_pieces`, answer yes, pieces gone everywhere (chests, inventory, ender chest); re-add it: nothing comes back; answer no: stops cleanly |

One version (v0.2.10) when all four pass.

## Decision log

| Date | Decision | Why |
|---|---|---|
| 2026-12-12 | The startup question replaces `remove-mod`; air, not the look-alike; all at once | Sjims |
| 2026-12-18 | Edit saved data directly, not through SteelMC's decode | the decode refuses these names |
| 2026-12-18 | Property losses still stop; only missing blocks and items are removable | a lost property is a mod update |
| 2026-12-18 | Wait for an answer on a live console; stop when nobody can answer | no crash loop; no endless wait (round 1) |
| 2026-12-18 | No `from` on generated items | removal doesn't need it (Sjims) |
| 2026-12-18 | (review 1) Convert once beside the original, verify from disk, then back up, mark, swap | no loop on failure; verifies the bytes written |
| 2026-12-18 | (review 1) Verify by "no removed name left" plus "decoded before → decodes after, same counts minus removals" | SteelMC drops data silently; pre-existing damage mustn't block |
| 2026-12-18 | (review 1) A stack goes with its holder (list element or field) | no invalid holders |
| 2026-12-18 | (review 1) Keep every backup, hard links where possible | each backup holds only its own files |
| 2026-12-18 | (review 1) Convert `.old` player files; resolved world paths and real `min_y`; sync before rename; space check; a lock | each was a data-loss path |
| 2026-12-18 | (review 2) Verification per piece: no removed name; raw counts minus planned removals; edited pieces decode with no item `None`; untouched pieces byte-identical, their old damage noted | draft 2's rules couldn't work: affected chunks never decode before |
| 2026-12-18 | (review 2) An explicit stack rule: known fields drop the field, everywhere else the list element; holder-set entries cleaned; bare-string block states | `{slot, item}` would have been left as `{slot}` |
| 2026-12-18 | (review 2) Mark before backup, `RESTORE.txt` last, restore by copying every original, new files' hashes in the mark | hard-linked backups share data until the swap |
| 2026-12-18 | (review 3) Rule 3 per stack, edited pieces decoded one by one; a `"restore"` phase, swapped judged by hash, never copying a file onto itself; a stack in no list loses its field; the piston's `blockState`; the lock first | item failures can't be tied to a piece; a hard-linked restore emptied files |
| 2026-12-18 | (review 2) Pending folders in the content list; non-removable problems stop before any scan; per-volume space; the lock for the server's life | no question at every start; no conversion that can't finish |
