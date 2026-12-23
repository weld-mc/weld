# 9h. Data files II: ores and other features, structures, chest loot, advancements

**Draft 1, self-reviewed** (2026-12-23), written during the holiday; the choices marked *(Claude's)* are easy to change
later and wait for Sjims's look. What a mod adds to the *world*: things that generate, and goals for the player. The
files are vanilla 26.3's own formats; the two most common cases (an ore, one small building) also have a short call.
Both forms, one source. Built after 9g. Its place in the outline: `api.md` §6.

Facts about SteelMC are from `steel-work` (upstream `b28464f2a`, woven): `registry/` is `steel-registry/src`,
`worldgen/` is `steel-core/src/worldgen`, `gen/` is `steel-worldgen/src/structure`; Weld's own files are in
`mods/steel/weld_api/src`.

### What exists today

- **Features** ("place this here": an ore vein, a tree). `registry/feature/`: configured features (*what*, about 60
  kinds) and placed features (*where*, 15 kinds of rule). 26.3 keeps the first in `worldgen/feature/`, not
  `configured_feature/`. Both registries are open until the freeze and take `'static` entries.
- **There is a complete reader of vanilla's JSON, but only in SteelMC's build script**
  (`steel-registry/build/features/data.rs`, 1,900 lines, plain serde). It uses only `steel_utils` and two small types
  that also exist at runtime under the same path (`crate::shared_structs`). The runtime types
  (`registry/feature/data.rs`) are the same shapes with names replaced by references.
- **A reference to a feature is followed in two places only**: `worldgen/feature/configured.rs:69` and
  `placed.rs:535`.
- **Biomes** hold lists of placed features, 11 steps (`registry/biome.rs`). They're read by the sorter
  (`worldgen/feature/sorter.rs`) and the "is this biome right" rule (`predicates.rs:14`). A feature's random numbers
  come from **its place in the sorted list** (`runner.rs`, `set_feature_seed`): inserting one in the middle changes
  every vanilla feature after it.
- **Structures**: definitions in a registry (`registry/structure/mod.rs`), with their biomes already resolved from tags.
  Pools, templates and sets aren't registries: `StructureGeneratorAssets::vanilla()` (`gen/generator.rs`) and
  `load_vanilla_structure_sets()` (`gen/placement.rs:449`) give them to each world's generator, and to the check of
  flat worlds' settings. Templates' blocks come from `StructureTemplate::load_vanilla` (`worldgen/template/loading.rs`).
  Processor lists are a registry, and their type reads itself from JSON at runtime.
- **Bad data stops the server while a chunk generates**: an unknown processor list, template, block or feature is a
  `panic!` (`piece_placer/pool_element.rs:126, 162`, `template_piece.rs:50`, `placed.rs:559`, `feature/state.rs`), a
  loop in the feature order too (`sorter.rs`). A pool that doesn't exist just ends that branch.
- **Saved chunks** keep a structure's pieces by template and processor name until all their chunks are done
  (`chunk_saver/storage/structures.rs`).
- **Chest loot** is a name in the chest, rolled at first opening (`randomizable_container/storage.rs:218`) from
  `LOOT_TABLES`, which is made of compiled functions (`loot/table.rs`, `emit_raw`). Weld reads and rolls block tables
  itself (`data/loot.rs`) and refuses the others.
- **Advancements** (`registry/advancement/`): the tree, the packets, saving, rewards (experience and loot; recipes and
  functions not) and `/advancement` work. **No condition does**: every criterion is read as "impossible", so nobody
  earns one by playing. They can be registered at any time; `/reload` publishes the tree and *then* resets it to
  vanilla, so a second `/reload` would drop a mod's.
- **Weld today**: refuses all these folders by name (`data/mod.rs`, `classify`).

### Options

| | How | For | Against |
|---|---|---|---|
| **Reading features** | | | |
| F1 | Our own reader, as for loot | errors in our words | 2,000 lines, to be kept equal to SteelMC's |
| **F2** | Compile SteelMC's build-time reader into the server, and turn its values into the runtime ones | nothing to keep equal; a changed field stops the build instead of the server | errors are serde's: we add the file and what was being read |
| **Adding an ore to biomes** | | | |
| B1 | Replace the biome file, as a datapack does | vanilla's way | two mods can't both; every biome by hand |
| B2 | NeoForge's `biome_modifier` files | known to modders | a second loader's format, for one line |
| **B3** | One call: which feature, which biomes, which step | one line, mods add up | a pack without code can't do it, see question 1 |
| **Order of features** | | | |
| O1 | Put them into the biomes and let SteelMC sort | simple | every seed's vanilla trees and ores move when a mod is added |
| **O2** | SteelMC sorts the vanilla ones, ours go after them in the same step | a seed gives the same vanilla world with mods | our own list beside it |

Chosen: **F2, B3, O2**.

### Chosen design: features

**Files**: `data/<mod>/worldgen/feature/<name>.json` and `data/<mod>/worldgen/placed_feature/<name>.json`, vanilla's
format, all kinds SteelMC has. Mod blocks can be used wherever a block can. Another mod's or vanilla's file replaces
that entry (one replacer per entry, like recipes), including where vanilla refers to it.

**An ore in one call:**

```rust
reg.ore("ruby_ore", |o| o
    .replaces("#minecraft:stone_ore_replaceables", "ruby_ore")
    .replaces("#minecraft:deepslate_ore_replaceables", "deepslate_ruby_ore")
    .vein(5).per_chunk(6).between(-48, 32));          // .even() | .most_in_the_middle() (default)
```

It makes both entries, named like the ore. `.in_biomes("#minecraft:is_overworld")` is the default *(Claude's)*. A file
of the same name wins over the call, so a server owner can change it.

**Any placed feature:**

```rust
reg.generate("ruby_geode", Step::LocalModifications, "#minecraft:is_overworld");
```

- `Step` is vanilla's 11 steps. The biomes are a name, a `#tag`, or several; `#` tags are the merged ones, so a mod's
  biome tag file counts.
- `reg.dont_generate("minecraft:ore_diamond", "#minecraft:is_overworld")` takes one away. A removed vanilla feature
  keeps its place in the order and is skipped, so the rest of the world stays as it was.

**How.** `FeatureSorter::build` is untouched. A `tail` hook adds ours at the end of each step, in mod order, then in
the order the mod asked for them. `biome_allows_feature` gets a hook that also knows the added and removed ones. Both
read one table per biome, made at the freeze.

### Chosen design: structures

**Files**, all vanilla's formats: `structure/<name>.nbt` (what a structure block saves), `worldgen/template_pool/`,
`worldgen/processor_list/`, `worldgen/structure/`, `worldgen/structure_set/`. All 16 structure types SteelMC has can
be used by a mod's `worldgen/structure` file; `minecraft:jigsaw` is the one that matters.

**One building in one call:**

```rust
reg.building("ruby_shrine", |b| b.in_biomes("#minecraft:is_forest").every(24));   // data/<mod>/structure/ruby_shrine.nbt
```

It makes the structure, its pool and its set. `.every(chunks)` is the average distance; `.underground(min, max)`,
`.sunk(blocks)`, `.processors("..")` are the rest. The set's `salt`, which vanilla asks the author to invent, comes from
the name.

**Adding to vanilla's buildings** (a new house in villages):

```rust
reg.add_to_pool("minecraft:village/plains/houses", "gem_cutter_house", 3);      // the weight
```

Files would have to replace the pool, so two mods couldn't both.

- **Templates saved by older versions** use `Name`/`Properties` where 26.3 uses `id`/`properties`: Weld reads both. A
  block that was renamed since isn't translated; the error names it.
- **Everything is checked at start**: each template is read, each block, pool, processor list, loot table and feature
  a structure can reach must exist, and a template larger than the reach (128 blocks from the centre) is refused.
  A pool that doesn't exist is an error in a mod's file (vanilla ignores it), as it's always a typing mistake.
- `/locate structure` and `/place`, where SteelMC has them, work by themselves: they use the registry.

**How.** `tail` hooks on `StructureGeneratorAssets::vanilla` and `load_vanilla_structure_sets`, a `head` hook on
`load_vanilla`. Structure entries are registered last, so vanilla's keep their place in the order and their random
numbers.

### Chosen design: chest and other loot tables

`data/<mod>/loot_table/<any path>.json` is read, by the reader block tables have. A mod's or replaced table is rolled by
Weld (`head` hook on `emit_raw`; new names are added to `LOOT_TABLES`), so every place that rolls a table by name can
use it: chests in structures, brushing, spawners, advancement rewards, a vanilla table that refers to it, and a mob's own
table. `/loot` and a mod's `ctx.roll_loot("example_gems:chests/shrine", pos)` too. A table's `type` says what it may use;
a condition that needs something its type doesn't have is an error at start.

For adding to a vanilla table without replacing it, 9b's `reg.change_drops` gets a sister for any table:
`reg.change_loot("minecraft:chests/village/village_weaponsmith", |l| l.add(Drops::item("ruby").chance(0.2)))`.

### Chosen design: advancements

`data/<mod>/advancement/<path>.json`, vanilla's format: display, parent (also a vanilla one), requirements, rewards.
Titles and descriptions are texts in the language files, as in vanilla. **It reaches players without anything new in
Weld Client**; the icon can be a mod's item, as items are known there already.

**The conditions Weld makes work** *(the list is Claude's)*, each from an event Weld already has:

| Trigger | Conditions read |
|---|---|
| `minecraft:impossible` | none; the way for "only my code gives it" |
| `minecraft:tick` | none (the usual root) |
| `minecraft:inventory_changed` | `items` |
| `minecraft:consume_item`, `minecraft:using_item` (at the end of use) | `item` |
| `minecraft:placed_block`, `minecraft:item_used_on_block` | `location` (block, its state, dimension, biome), item |
| `minecraft:player_killed_entity`, `minecraft:entity_killed_player` | `entity` |
| `minecraft:recipe_crafted` | `recipe_id` |
| `minecraft:changed_dimension` | `from`, `to` |
| `minecraft:location`, `minecraft:slept_in_bed` | dimension, biome, structure |

Any other trigger in a mod's file is **refused at start**, with the words "SteelMC doesn't have this yet; use
`minecraft:impossible` and `player.award(..)`". This also holds for a condition field that isn't read. In code:

```rust
player.award("example_gems:first_ruby");              // all of it; .award_part(name, "criterion") for one
player.has_advancement("example_gems:first_ruby")
reg.on_advancement(|ctx, ev| ..);                     // ev.player(), ev.name()
```

- **Vanilla's own advancements stay as SteelMC has them** (not earned by playing). Making them work belongs in SteelMC;
  Weld's triggers only listen for mods' files *(Claude's)*. Replacing a vanilla advancement by a file is allowed, and then
  its triggers work.
- A reward's `recipes` are unlocked if SteelMC has a recipe book by then, otherwise refused; `function` is refused.
- `location` is checked once a second per player, as in vanilla; `inventory_changed` when a slot changed, once per tick.

### What Weld Client needs

Nothing: features and structures exist on the server only, advancements and loot are sent as vanilla does. The bundle
format stays 16.

### Execution context, failures

- Files are read at start, on the main thread, before the freeze: features after blocks, then processor lists,
  templates, pools, structures, sets, loot tables, advancements. All errors are collected and shown together; one
  stops the start, as for the other files. Packages built before 9h get a warning and are skipped (`lenient`).
- **Mods' code never runs in world generation.** It runs on worker threads, for many chunks at once, and a wasm call there would
  be slow and could wait for the main thread. A feature made by code is a later question (2).
- `on_advancement` runs like other events; `award` from inside a handler is queued until SteelMC's lock on the player's
  advancements is free, because `award` holds it while giving the reward.

### Data lifecycle

- **Adding a mod**: new ore and buildings appear in chunks made from then on. Said in the guide, with the vanilla
  answer (explore further, or delete region files).
- **Removing a mod**: finished chunks hold only blocks, which the existing handling of removed blocks covers. A building that was half done
  names templates that are gone: its pieces are skipped with one log line per structure. `/locate` no longer knows it.
- **Changing an ore's numbers**: only new chunks; no error at the borders.
- **Removed advancement**: SteelMC drops its progress with a log line at each login. Weld keeps it aside and puts it back if the
  mod returns, as with items.
- `weld remove` needs nothing new: the blocks are covered, the rest is not in the world.

### Performance budget

| What | Budget |
|---|---|
| Generating chunks, no mod using 9h | no measurable difference (under 1 %) |
| Generating chunks, one ore of `per_chunk(6)` | at most what vanilla's gold ore takes |
| The biome rule for vanilla features | one array read more |
| `inventory_changed`, 20 advancements | under 2 µs per changed slot, nothing when nothing changed |
| Reading 100 structure files at start | under 300 ms |

Measured with SteelMC's chunk generation test (`chunk_stage_hashes.rs`), on a quiet PC.

### Bugs we could cause, and the tests

| Bug | How it's prevented, and the test |
|---|---|
| A mod's ore changes vanilla's world for the same seed | O2; SteelMC's own chunk hash test must pass unchanged with a mod's feature placed in a step no hashed block comes from, and with none |
| A bad file stops the server hours later, in a chunk far away | everything reachable is checked at start; a test per `panic!` named above, with a file that would reach it |
| The start check says yes but a kind has a rule of its own that panics (weights of 0, spacing not above separation) | the asserts of `validate_structure_sets` and the weight sums are made into errors; every vanilla file is read through our path and compared with SteelMC's compiled entry (by `Debug` text), so a reading difference shows |
| Replaced features aren't used where vanilla refers to them | hooks at both places; a test through a `random_selector` |
| Blocks that refer to a feature directly (saplings, mushrooms) | they use the same two places for what's inside; the sapling's own feature goes through `place_configured_feature`, tested with a replaced oak |
| A half-built structure of a removed mod | pieces skipped; test: save, unload the files, load, finish the chunk |
| Two mods with the same salt put their buildings on each other | salt from the full name; the files' own salts are compared, a clash is a warning |
| A second `/reload` drops mods' advancements | `tail` on `reset_to_vanilla` puts them back; test with two reloads |
| Awarding inside `on_advancement` waits for itself | queued; a test awards a second one from the handler |
| An advancement whose parent is missing vanishes silently | our own check of parents, loops too |
| Loot rolled for a chest inside world generation | SteelMC rolls at opening; a test opens a shrine's chest |
| A loot table that names itself through another mod's | `visited` exists in Weld's roller; the hook must pass SteelMC's list on, tested across the two |
| A tag used for biomes isn't final when structures are registered | structures and the biome table are made after the tags are merged |

### Build order

1. ⬜ **9h-1 Features**: the reader, the two files, `ore`, `generate`, `dont_generate`. Example Gems: ruby ore generates.
2. ⬜ **9h-2 Loot tables of every kind**: reading, `emit_raw`, `change_loot`, `roll_loot`. Before structures, as their chests need it.
3. ⬜ **9h-3 Structures**: files, `building`, `add_to_pool`, the check at start. Example Gems: a small ruby shrine with a chest.
4. ⬜ **9h-4 Advancements**: the file, the triggers, `award`. Example Gems: "First ruby", "Shrine finder".

Each: both forms, tests, Example Gems, docs, commit.

### Changes to other documents when built

`api.md` §6 row 9h and the two notes on loot tables (9b), the README's list of what a mod can add, the prelude's doc
comments (they are the guide for mod authors; old chunks belong there), `CHANGELOG`, `docs/holiday.md` (in-game tests).

### Open questions

1. **Should a mod without code add its ore to biomes?** Recommended: no, not now. A woven or wasm mod always has the one line.
   If packs without code come, NeoForge's `biome_modifier` files could be read then.
2. **Features written in code** (a mod decides block by block)? Recommended: later, with the performance work; ores,
   trees, patches and buildings are covered by files.
3. **Vanilla's advancements**: leave them to SteelMC? Recommended: yes, as above.
