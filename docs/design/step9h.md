# 9h. Data files II: ores and other features, structures, chest loot, advancements

**Draft 2, ready to build** (2026-12-23): the self-review and one review round are folded in, and the three mechanisms the
round doubted were tried in code (9h-0). Written during the holiday; the choices marked *(Claude's)* are easy to change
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
  (`steel-registry/build/features/data.rs`, 1,900 lines, plain serde), with two files it leans on. The runtime types
  (`registry/feature/data.rs`) are the same shapes with names replaced by references. The processor lists' runtime type
  can read JSON too, but its helper there doesn't know the short form (`"state": "minecraft:stone"`) most vanilla files
  use; only the build script's helper does.
- **A reference to a feature is followed in two places**: `worldgen/feature/configured.rs:69` and `placed.rs:535`. Pools
  (`placed.rs:558`) and pale moss (`tree/decorators.rs:808`) look one up by name.
- **The freeze checks references** (`registry/mod.rs`, `validate_references`): every feature named must exist. It stops
  at the first mistake, and doesn't see mods' pools.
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
  loop in the feature order too (`sorter.rs`); also a `minecraft:biome` rule on a placed feature inside another
  (`predicates.rs:29`), any rule but `offset` inside `randomly_selected` (`placed.rs:470`), a template feature without templates,
  weights or rotations (`configured.rs:395-453`), fossils' names (`fossil.rs:129-139`), a fluid's properties
  (`state.rs:25-65`), and exclusion zones in a circle (`gen/generator.rs:855`). A pool that doesn't exist just ends that
  branch.
- **Saved chunks** keep a structure's pieces by template and processor name until all their chunks are done
  (`chunk_saver/storage/structures.rs`).
- **Chest loot** is a name in the chest, rolled at first opening (`randomizable_container/storage.rs:218`) from
  `LOOT_TABLES`, which is made of compiled functions (`loot/table.rs`, `emit_raw`). Weld reads and rolls block tables
  itself (`data/loot.rs`) and refuses the others.
- **`LOOT_TABLES` is filled at its first use**, by a closure in the static, and Weld's own reader uses it while mods
  register: earlier than mods' tables are known.
- **Advancements** (`registry/advancement/`): the tree, the packets, saving, rewards (experience and loot; recipes and
  functions not) and `/advancement` work. **No condition does**: every criterion is read as "impossible", so nobody
  earns one by playing. **`award` runs with the player's advancements locked**, and gives the rewards inside: loot (which
  calls mods' `on_loot`) and items (which change slots). Any look at the advancements from there hangs the server. They can be registered at any time; `/reload` publishes the tree and *then* resets it to
  vanilla, so a second `/reload` would drop a mod's.
- **Weld today**: refuses all these folders by name (`data/mod.rs`, `classify`).

### Options

| | How | For | Against |
|---|---|---|---|
| **Reading features** | | | |
| F1 | Our own reader, as for loot | errors in our words | 2,000 lines, to be kept equal to SteelMC's |
| **F2** | Compile SteelMC's build-time reader into the server, and turn its values into the runtime ones | nothing to keep equal; a changed field stops the build instead of the server | errors are serde's: we add the file and what was being read |
| **Reading structures, sets, pools** | | | |
| S1 | F2 again | | its build readers stop at a mistake, read only what vanilla's files happen to use, and write Rust text directly |
| **S2** | Our own reader for these three (about 400 lines), compared with what SteelMC compiled for all of vanilla's 318 files | errors in our words | to be kept equal: the comparison shows when it isn't |
| **Adding an ore to biomes** | | | |
| B1 | Replace the biome file, as a datapack does | vanilla's way | two mods can't both; every biome by hand |
| B2 | NeoForge's `biome_modifier` files | known to modders | a second loader's format, for one line |
| **B3** | One call: which feature, which biomes, which step | one line, mods add up | a pack without code can't do it, see question 1 |
| **Order of features** | | | |
| O1 | Put them into the biomes and let SteelMC sort | simple | every seed's vanilla trees and ores move when a mod is added |
| **O2** | SteelMC sorts the vanilla ones, ours go after them in the same step | a seed gives the same vanilla world with mods | our own list beside it |

Chosen: **F2, S2, B3, O2**.

### Chosen design: features

**Files**: `data/<mod>/worldgen/feature/<name>.json` and `data/<mod>/worldgen/placed_feature/<name>.json`, vanilla's
format, all kinds SteelMC has. Mod blocks can be used wherever a block can. Another mod's or vanilla's file replaces
that entry (one replacer per entry, like recipes), including where vanilla refers to it.

**An ore in one call:**

```rust
reg.ore("ruby_ore")
    .replaces("#minecraft:stone_ore_replaceables", "ruby_ore")
    .replaces("#minecraft:deepslate_ore_replaceables", "deepslate_ruby_ore")
    .vein(5).per_chunk(6).between(-48, 32)             // most halfway between; .even() for as many everywhere
    .register();                                       // also .one_in(chunks), .hidden(chance), .in_biomes(..)
```

It makes both entries, named like the ore. `.in_biomes("#minecraft:is_overworld")` is the default *(Claude's)*. A file
of the same name wins over the call, so a server owner can change it.

**Any placed feature:**

```rust
reg.generate("ruby_geode", Step::LocalModifications, "#minecraft:is_overworld");
```

- `Step` is vanilla's 11 steps. The biomes are a name or a `#tag`, and the call again for more; `#` tags are the merged ones, so a mod's
  biome tag file counts.
- `reg.dont_generate("minecraft:ore_diamond", "#minecraft:is_overworld")` takes one away. A removed vanilla feature
  keeps its place in the order and is skipped, so the others draw the same random numbers.
- With mods, a seed gives the same vanilla *numbers*, not the same blocks everywhere: a spring that comes after our ore
  may find ruby ore where it found stone.

**How.** `FeatureSorter::build` is untouched. A `tail` hook on `FeatureDecorationRunner::new`, whose result knows the
generator's biomes, adds ours at the end of each step (making the step when the biomes have none there), in mod order, then
in the order the mod asked for them; a feature that step already has is used again, not added twice.
`biome_allows_feature` gets a hook that also knows the added and removed ones. Both read one table per biome, made once the
tags are final. A replaced feature takes the old one's slot in the registry; whatever points straight at the old one (vanilla's other
features, saplings) gets the new one from two hooks that look by the old one's address.

**Mistakes** are listed all at once: unknown blocks, properties, tags, features, a rule that only works at the top, and the
other stops named above are found while reading, before SteelMC's own check at the freeze can stop at the first.

### Chosen design: structures

**Files**, all vanilla's formats: `structure/<name>.nbt` (what a structure block saves), `worldgen/template_pool/`,
`worldgen/processor_list/`, `worldgen/structure/`, `worldgen/structure_set/`. A mod's structure is a `minecraft:jigsaw`;
the other 15 types are vanilla's own buildings written in code, and are refused until someone needs one *(Claude's)*. Also
refused, by name, is what SteelMC's jigsaw doesn't do: a start height other than a fixed or an even one
between two numbers, and separate distances for sideways and up.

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

Files would have to replace the pool, so two mods couldn't both. This does change villages of a given seed: the houses are
drawn from a longer list. In the same way, `reg.add_to_set("minecraft:villages", "desert_town", 1)` lets a mod's structure
stand where a village would, and `reg.dont_generate_structure("minecraft:mansion")` turns one off.

- **Templates saved by older versions** use `Name`/`Properties` where 26.3 uses `id`/`properties`: Weld reads both. A
  block that was renamed since isn't translated; the error names it.
- **Everything is checked at start**: each template is read, each block, pool, processor list, loot table and feature
  a structure can reach must exist, and a template larger than the reach (128 blocks from the centre) is refused.
  A pool that doesn't exist is an error in a mod's file (vanilla ignores it), as it's always a typing mistake.
- `/locate structure` and `/place`, where SteelMC has them, work by themselves: they use the registry.

**How.** `tail` hooks on `StructureGeneratorAssets::vanilla` and `load_vanilla_structure_sets`, from a module inserted in
`steel-worldgen` (it can't see `steel-core`, so our tables lie there), and a `head` hook on `load_vanilla`. Each template is
kept twice, as SteelMC does: the size and jigsaws for planning, the blocks for building. Structure entries are registered last,
so vanilla's keep their place in the order and their random numbers.

**Tags.** A structure's biomes are a flat list, so structures are registered after the first resolve of the tags (which has
the biomes) and before the last (which has the structures). Vanilla's lists were made flat when SteelMC was built: where a mod changed the
tag behind one (`#minecraft:has_structure/village_plains`), Weld makes that structure's list again.

### Chosen design: chest and other loot tables

`data/<mod>/loot_table/<any path>.json` is read, by the reader block tables have, which learns the functions chests use and it
lacks: `enchant_randomly`, `enchant_with_levels`, `set_damage`, `set_potion`, `set_stew_effect`, `set_ominous_bottle_amplifier`, `set_instrument`;
`exploration_map` if SteelMC has the maps, else refused. A mod's or replaced table is rolled by
Weld (`head` hook on `emit_raw`; new names are added by a hook in `LOOT_TABLES`' own set-up, and Weld's reader takes the vanilla
names from a list of its own, so the set-up doesn't run early), so every place that rolls a table by name can
use it: chests in structures, brushing, spawners, advancement rewards, a vanilla table that refers to it, and a mob's own
table. `/loot` and a mod's `ctx.roll_loot("example_gems:chests/shrine", pos)` too. A table's `type` says what it may use;
a condition that needs something its type doesn't have is an error at start.

For adding to a vanilla table without replacing it, 9b's `reg.change_drops` gets a sister for any table:
`reg.change_loot("minecraft:chests/village/village_weaponsmith", |l| l.add(Drops::item("ruby").chance(0.2)))`.

### Chosen design: advancements

`data/<mod>/advancement/<path>.json`, vanilla's format: display, parent (also a vanilla one), requirements, rewards.
Titles and descriptions are texts in the language files, as in vanilla. **It reaches players without anything new in
Weld Client**; the icon can be a mod's item, as items are known there already.

**The conditions Weld makes work** *(the list is Claude's)*:

| Trigger | Conditions read | From | Step |
|---|---|---|---|
| `minecraft:impossible` | none; the way for "only my code gives it" | | 9h-4 |
| `minecraft:tick` | none (the usual root) | the player's tick | 9h-4 |
| `minecraft:placed_block` | `location` (block, its state, dimension, biome), item | Weld's placed event | 9h-4 |
| `minecraft:player_killed_entity`, `minecraft:entity_killed_player` | `entity` | Weld's death event | 9h-4 |
| `minecraft:location` | dimension, biome, structure | the player's tick, once a second | 9h-4 |
| `minecraft:inventory_changed` | `items` | a new hook where the menu notices changed slots | 9h-4, as nearly every mod uses it |
| `minecraft:consume_item` | `item` | a new hook (`behavior/item.rs:621`) | 9h-5 |
| `minecraft:recipe_crafted` | `recipes`, `ingredients` | new hooks (`crafting_slots.rs:89`, `furnace_slots.rs:168`) | 9h-5 |
| `minecraft:changed_dimension` | `from`, `to` | a new hook | 9h-5 |
| `minecraft:slept_in_bed` | dimension, biome | a new hook (`sleep.rs:235`) | 9h-5 |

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
- **Everything about advancements waits for the lock.** `award`, the triggers' checks and `on_advancement` go into a queue per
  player that runs in the player's tick, when nothing is held; they never happen inside the call that caused them.
  `has_advancement` answers from Weld's own copy of what's done.

### Data lifecycle

- **Adding a mod**: new ore and buildings appear in chunks made from then on. Said in the guide, with the vanilla
  answer (explore further, or delete region files).
- **Removing a mod**: finished chunks hold only blocks, which the existing handling of removed blocks covers. A building that was half done
  only stays in the save: SteelMC goes through the structures it knows. **A vanilla village with a removed mod's house in it
  is the dangerous one** (and an update that drops a template): its saved pieces name a template that's gone, which stops
  the server. Weld skips such a piece, with one log line per structure.
- **Changing an ore's numbers**: only new chunks; no error at the borders.
- **Removed advancement**: SteelMC drops its progress with a log line at login (and at `/reload`). Weld keeps it aside, per
  world group as SteelMC does (`file_storage.rs:133`), and puts it back if the mod returns, as with items.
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
| A mod's ore changes vanilla's world for the same seed | O2. SteelMC's chunk hash tests run with mods' features and structures switched off (a switch for tests), and must pass. Another test makes the same chunks with and without the ore: every block that differs is ruby ore or was drawn by a later step |
| A bad file stops the server hours later, in a chunk far away | everything reachable is checked at start; a test per `panic!` named above, with a file that would reach it |
| The start check says yes but a kind has a rule of its own that panics (weights of 0, spacing not above separation) | the asserts of `validate_structure_sets` and the weight sums are made into errors; every vanilla file is read through our path and compared with SteelMC's compiled entry (by `Debug` text), so a reading difference shows |
| Replaced features aren't used where vanilla refers to them | hooks by address, where every feature is placed; tested by the addresses |
| Blocks that refer to a feature directly (saplings, mushrooms) | the same hook: they place the entry itself |
| A half-built village with a removed mod's house | the piece is skipped; test: save, take the template away, load, finish the chunk |
| Two mods with the same salt put their buildings on each other | salt from the full name; the files' own salts are compared, a clash is a warning |
| A second `/reload` drops mods' advancements | `tail` on `reset_to_vanilla` puts them back; test with two reloads |
| Awarding or asking while SteelMC holds the lock hangs the server | the queue; tests that award from `on_advancement`, and that ask and award from `on_loot` during a reward |
| An advancement whose parent is missing vanishes silently | our own check of parents, loops too |
| Loot rolled for a chest inside world generation | SteelMC rolls at opening; a test opens a shrine's chest |
| A loot table that names itself through another mod's | `visited` exists in Weld's roller; the hook must pass SteelMC's list on, tested across the two |
| A tag used for biomes isn't final when structures are registered | structures and the biome table are made after the tags are merged |

### Build order

0. ✅ **9h-0 Try-outs**: the weave can copy a server file with its paths renamed (`[[insert]] copy`), and hook a static's set-up;
   every vanilla feature, placed feature and processor list reads as SteelMC compiled it.
1. ✅ **9h-1 Features**: the reader, the two files, `ore`, `generate`, `dont_generate`. Example Gems: ruby ore generates.
2. ✅ **9h-2 Loot tables of every kind**: reading, `emit_raw`, `change_loot`, `roll_loot`. Before structures, as their chests need it.
3. ✅ **9h-3 Structures**: files, `building`, `add_to_pool`, the check at start. Example Gems: a small ruby shrine with a chest.
4. ✅ **9h-4 Advancements**: the file, the first triggers, `award`. Example Gems: "First ruby", "Shrine finder".
5. ✅ **9h-5 The other triggers.**

Each: both forms, tests, Example Gems, docs, commit.

### As built: 9h-1

- One generated file isn't needed: the build script's reader is copied in by `[[insert]] copy`, and `data/features.rs`
  turns its values into the runtime ones. When SteelMC changes a field, the build stops there.
- The reader's own words for a mistake deep in a file are "no variant fits". Weld then looks for the innermost part that
  can't be read, and names its place: `placement[1]: SteelMC has no "minecraft:in_circle" here`.
- Processor lists are read already (9h-3 uses them). A `minecraft:template` feature can name mods' templates since 9h-3.
- Measured on SteelMC's own samples: without mods' features every one of its 2,500 overworld chunks (and the other
  dimensions') is still vanilla's. In a cluster of 100 chunks with ruby ore, 1,562 blocks became ruby ore and 22 others changed,
  from later steps that met an ore. Not measured yet: the time an ore costs (budget above), for a quiet PC.
- An unknown feature, biome or biome tag in `generate` and `dont_generate` is an error with the nearest name; taking away a
  feature from biomes that don't have it does nothing.

### As built: 9h-2

- **`change_loot` takes the same `Loot` as `change_drops`**, not a closure: `Loot::current()` is the table as it stands, also
  for conflicts (two mods that both leave it out is an error). A level in it (`chance_by_level`) is the tool's, or without a tool the
  attacker's, so Looting works.
- **Vanilla's chests are empty in SteelMC today**: most use `enchant_randomly` or another function it doesn't have, and then the
  whole chest fails. Weld reads vanilla's own file for a table a mod changes or names, so that one is whole. It leaves the
  others to SteelMC *(Claude's)*, see question 4.
- `exploration_map` stays refused: SteelMC can't make such a map. Also what only mobs SteelMC doesn't have
  could be asked (a frog's kind, a slime's size, a raid's captain), item modifier files, `time_check`, `weather_check`.
- `roll_loot` became `world.drop_loot(pos, table)`: a list of names and counts would have lost the enchantments.
- SteelMC has no `/loot` command, so Example Gems has `/gems treasure`.
- The functions SteelMC does have are SteelMC's own here too (`modifiers.rs`, `predicates.rs`, widened), not copies.

### As built: 9h-3

- **`building` is a builder that ends in `.register()`**, as `ore` is, not a closure *(Claude's)*. Its set's separation is a
  quarter of `every`; its size is 7, so a building with jigsaw blocks grows from them. The three files it stands for can each be
  replaced by a file of the mod's own with that name.
- **A house added to a pool needs a jigsaw block** whose target its street has; without one it's an error, as it would never
  be built. A jigsaw's `final_state` must be a block (SteelMC would silently place air).
- `project_start_to_heightmap` can only be `WORLD_SURFACE_WG`: SteelMC takes that one whatever is written. Also refused:
  `override_liquid_settings`, and processors written inside a pool (put them in a file).
- Taking every structure out of a set takes the set out too; a flat world whose settings name it then doesn't start.
- **Vanilla's own files are the test of the reader**: every pool, jigsaw structure, set and template, read by ours, is equal
  to what SteelMC's build made of it. Another test plans a real world (seed 13579): 51 shrines at 278 places, and the stall in 24 of
  40 plains villages. The slow one builds shrines in a real forest. It needs `STEEL_HASH_DEBUG_STAGE=minecraft:features`: a building
  shapes the land, so SteelMC's test otherwise stops at the terrain, before any block of a building is placed.
- SteelMC has `/locate structure`, but no `/place`.

### As built: 9h-4

- `player.award(name)`, `.award_part(name, part)`, `.revoke(name)` and `.has_advancement(name)`, on every player a mod gets
  (`ctx.player()`, `ev.player()`). They are allowed where nothing may be changed, such as in `on_loot`: giving waits for the
  player's next tick anyway. `on_advancement` hears of vanilla's too, and of ones a command gave.
- **Every trigger also takes `player`**, a condition of the loot kind about the player and where they are, as in vanilla. Of
  the 2,087 conditions in vanilla's own files that use these six triggers, 2,084 can be read; the other three ask for something
  SteelMC doesn't have (`distance`, `stepping_on`, a banner's exact components).
- **The inventory is compared by Weld, once a tick**, slot by slot with a copy: SteelMC's own list of changed slots leaves out what
  the player moved themselves. The copy is only kept for a player who has such an advancement left to earn.
- A structure as a condition means inside one of its pieces, as in vanilla, not in the box round the whole.
- Checked at start, all together: names, parents (also circles, which SteelMC drops silently), requirements against
  the conditions, loot tables in the rewards, and a `background` for one without a parent, as it makes a tab.
- `recipes` in the rewards is refused, as SteelMC has no recipe book yet; `function` too.
- Progress in a removed mod's advancements stays in the player's file. `weld <server> world forget <mod>` takes it out, after a copy.
- Measured with 20 `inventory_changed` advancements: 0.97 µs for a changed slot (budget 2), and 0.6 µs a tick for a player when
  nothing changed, which is the comparing.
- SteelMC's build leaves an icon's components out (vanilla's decorated pot shows without its sherds). A mod's icon keeps them.

### As built: 9h-5

- Three hooks instead of five: eating and drinking, a result taken from a crafting grid, one taken from a furnace. **Sleeping and a change of
  dimension are seen in the player's tick**, by comparing with the last one. A respawn after a death isn't a journey, as in vanilla.
- 26.3's field is `recipes` (one name or a list), not `recipe_id`; a name that isn't there is an error at start. `ingredients` each
  need an item of their own, as in vanilla. A furnace counts for whoever empties it by hand.
- Moving into another group of worlds isn't counted: the player's advancements there are others.
- Of vanilla's 2,160 conditions with these ten triggers, 2,157 can be read; the same three as in 9h-4 can't.

### Changes to other documents when built

`api.md` §6 row 9h and the two notes on loot tables (9b), the README's list of what a mod can add, the prelude's doc
comments (they are the guide for mod authors; old chunks belong there), `CHANGELOG`, `docs/holiday.md` (in-game tests).

### What the review round changed

Sixteen points, all taken but two. The reader needs the build script's helpers as well; `LOOT_TABLES` fills too early; the
sorter's hook sat in a place that doesn't know the biomes; half the triggers had no event; the lock while awarding; the
order of tags and structures; readers for structures weren't designed; chests need more functions; the world test couldn't
work; more ways to stop the server; the wrong case of a removed mod. Added: `add_to_set`, `dont_generate_structure`. Kept against the advice:
`inventory_changed` stays in the first round, since "get your first ruby" is what most mods' advancements are.

### Open questions

1. **Should a mod without code add its ore to biomes?** Recommended: no, not now. A woven or wasm mod always has the one line.
   If packs without code come, NeoForge's `biome_modifier` files could be read then.
2. **Features written in code** (a mod decides block by block)? Recommended: later, with the performance work; ores,
   trees, patches and buildings are covered by files.
3. **Vanilla's advancements**: leave them to SteelMC? Recommended: yes, as above.
4. **Vanilla's empty chests**: should Weld fill them, by reading every vanilla table SteelMC can't roll? The code is there (9h-2), it's one
   switch. Recommended: yes, as a setting that's on, until SteelMC does it.
