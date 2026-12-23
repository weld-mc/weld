# Step 9: the full API, every kind of mod possible

Draft 1 (2026-12-20): the outline. The finish line, the mods it is measured against, what each kind of mod needs,
what Weld and SteelMC have today, and the order of the sub-steps. Each sub-step gets the full treatment (today /
options / design / budget / bugs / questions) when it is next, as 8's did in `client.md`.

Facts about SteelMC are checked against `steel-work` (upstream `b28464f2a` woven, December 2026) unless marked
**(unverified)**. What a Fabric mod uses is from knowing those mods, not from reading their source: **(from
knowledge)** throughout; the review rounds check the load-bearing ones.

## 1. The goal and the finish line

**Goal** (Sjims, 2026-12-12): every kind of mod is possible with `weld_api`, in both forms (woven and WebAssembly):
all hooks, events, registries and data.

**Finish line:** the server side of the **top 100 Fabric mods that need the server** (Modrinth, by downloads,
`server_side: required`, fetched 2026-12-20) could be written against `weld_api`, except:

- **engine changes** (optimisation and rule changes inside the server: C2ME, Very Many Players, ServerCore,
  Alternate Current, Ksyxis, Structure Layout Optimizer): woven mods, and step 10 (performance);
- **libraries for Java mods** (Architectury, Forge Config API Port, Puzzles Lib, owo-lib, Bookshelf, Fzzy Config,
  Moonlight, Iceberg, Resourceful Lib, ...): what they give Java mods, `weld_api` gives Weld mods; running the Java
  mods themselves is Phase 4;
- **what's blocked upstream**: listed (§5), not worked around.

"Could be written" means: every server-side thing the mod does has a `weld_api` call, in both forms, with a test,
and the families' example content (§6) shows it working in game. Client-side looks (entity models, renderers)
count where Weld Client has to show what the server sends (an entity type), not a mod's own client polish.

## 2. The mods, by what they need

The top 100, each in the family it needs most (many need several; the second need is in brackets). Downloads
in millions.

| Family | Mods (top 100) | Count |
|---|---|---|
| **A. Data files** (tags, recipes, loot tables, advancements, structures, template pools, processors, worldgen) | Terralith 25.9, Dungeons and Taverns 22.8, Towns and Towers 19.5, Tectonic 18.5, YUNG's (9 mods, 13.7–24.8) [+ code], Repurposed Structures 15.4, Trek 13.2, Lithostitched 27.2 (a worldgen library) | 16 |
| **B. Biomes and dimensions** (biome placement, new biomes, a new dimension) | TerraBlender 45.4 (library), Biomes O' Plenty 39.9 [C, A], BetterEnd 16.4, BetterNether 14.0, Deeper and Darker 16.8 [E], Aether-like (top 200) | 5 |
| **C. New blocks and items with behaviour** (block entities, containers, wood sets, food, tools) | Supplementaries 30.3, Handcrafted 28.6, Chipped 24.6, Comforts 25.3, Another Furniture 17.1, Farmer's Delight 17.7 [D recipes], MmmMmmMmmMmm 14.0, Tom's Storage 22.0, Traveler's Backpack 22.7 [F], Sophisticated (2) 14.2, Create: Steam 'n' Rails 13.9, Artifacts 14.9 [F], Advanced Netherite (top 200), Dynamic Trees 14.3 | 14 |
| **D. Recipes and crafting** (recipe types, workstations) | Visual Workbench 28.1, Polymorph 27.6, Easy Anvils 18.3, Easy Magic 15.0, Farmer's Delight [C] | 4 |
| **E. Entities** (mobs with AI, spawning, projectiles, vehicles) | Cobblemon 37.9 [A, C], Cobblemon: Mega Showdown 13.6, Immersive Aircraft 16.0, Exposure 15.4 [C], Friends&Foes, Naturalist (top 200) | 4 |
| **F. Data on players and things** (extra slots, attached data, saved world data) | Curios 35.3, Trinkets 26.0, Accessories 16.1, Elytra Slot 15.2, Cardinal Components 16.4, Waystones 29.4 [C, G], Lootr 25.2 [C], Open Parties and Claims 24.8 [G] | 8 |
| **G. Commands and permissions** | Open Parties and Claims [F], WorldEdit (top 200), Carpet (top 200), Waystones [F] | 1+ |
| **H. Game rules through events** (break, use, death, spawn, despawn, portals, trades, enchantments) | VeinMiner 115.0, VeinMiner Enchantment 19.1, Carry On 29.3, Nature's Compass 28.7, NetherPortalFix 26.8, Let Me Despawn 26.6, AttributeFix 24.2, Leaves Be Gone 14.0, RightClickHarvest 13.9, FallingTree 13.6, Smarter Farmers 13.5, Explorer's Compass 13.2, Better Combat 18.1 [I], Yeetus Experimentus 21.0 | 14 |
| **I. Client-heavy with a server side** (animations, emotes, pings, what-others-do) | playerAnimator 29.6, Watut 16.5, Ping Wheel 15.3, EnhancedVisuals 20.8, Better Combat [H], e4mc 28.0 (a tunnel; outside) | 5 |
| **J. Config** (files the server reads, synced to clients) | through every library above; Forge Config API Port 74.8, Fzzy Config 47.3, Resourceful Config 28.5 | (all) |
| Engine changes (out: woven, step 10) | C2ME 44.3, ServerCore 20.5, Very Many Players 19.2, Structure Layout Optimizer (top 200), Ksyxis (top 200), Alternate Current (top 200) | 3 |
| Libraries for Java mods (out: Phase 4) | Architectury 113.6, Forge Config API Port, Puzzles Lib 69.3, owo-lib 53.1, Bookshelf 50.9, Fzzy Config, Moonlight 45.3, Iceberg 39.5, Resourceful Lib 39.0, YUNG's API 38.1, Patchouli 38.4, CoroUtil 33.5, GlitchCore 26.4, MRU 22.9, Cristel Lib, SuperMartijn642's Core, ShatterLib, JamLib, CorgiLib, TxniLib, Prickle, Necronomicon, Sophisticated Core, BCLib | 24 |

What this says:
- **Data files (A) are the biggest single win**: a dozen of the top mods are data alone (no code), and every
  content mod ships tags, recipes and loot tables as files. Weld today has none of it as files.
- **Events (H) are next by downloads**: VeinMiner alone is the most downloaded server mod. Most of them need only
  a few more events and world calls than Weld has.
- **Entities (E) are the most work** (a registry, AI, spawning, saving, and Weld Client showing a new type) and few
  mods need *only* them; they come after the rest.
- Configs (J) and attached data (F) are what the libraries mostly provide: Weld's own versions make many mods
  simpler to write, and Phase 4 maps the Java libraries onto them.

## 3. What Weld has today

| Area | Weld today (`weld_api`, both forms unless said) |
|---|---|
| Blocks | `reg.block`: settings (strength, friction, light, sound, mined_with), `copy_of`/`looks_like`, hooks `on_used`, `on_drops`, `on_placed`, `on_neighbor_changed`, `on_scheduled_tick`, `on_random_tick`; `block_behavior` (woven only); migrations; tags by call |
| Items | `reg.item`: `copy_of`, `looks_like`, `model`, `stack_size`, `durability`, `food`, `fire_resistant`; `item_behavior` (woven only); tags by call; a creative tab |
| Loot | declared drops (`Loot` model), `change_drops` on others' blocks, `on_loot` for chests |
| Events | block break (cancellable), broken, placed; player joined, left; loot |
| World | read and set blocks, block properties, schedule ticks, drop items, enchantment level, tags |
| Players | name, id, position, chat line, give items, HUD elements, keys, mod screens, client code and messages |
| State | `ModState<T>` (in memory only: nothing a mod keeps survives a restart) |
| Saving and removal | the content list and the start check; removing a mod's blocks and items from a world (7f) |

Missing everything else: data files, entities, block entities (a mod's block can't hold items or data), commands,
configs, saved data, sounds, particles, enchantments, effects, attributes, recipes (even by call), biomes,
dimensions, structures, villager trades, and the events beyond the six.

## 4. What SteelMC has (and how it holds it)

The key fact for every family: **SteelMC turns vanilla's data into Rust at build time** (`steel-registry/build`,
`steel-registry/src/generated/vanilla_*.rs`) and has **no datapack loader** (`steel-core/src/server/resources/
mod.rs:6`: "Steel has no event system or datapack loader yet"). At runtime the registries are Rust values; Weld
already adds blocks and items to them during registration, before they're frozen.

| Area | SteelMC | Where |
|---|---|---|
| Tags | registries with tags; Weld's `block_tag` adds to them | `steel-registry`, `modify_tag` |
| Recipes | a recipe registry with crafting, smelting-like, smithing kinds; `RecipeRegistry::register` | `steel-registry/src/recipe/registry.rs:197` |
| Loot tables | vanilla's as generated code; Weld's `Loot` model wraps blocks' drops | `steel-core/src/loot` |
| Advancements | a registry and a command | `steel-registry/src/advancement`, `command/builtins/advancement.rs` |
| Structures | jigsaw, template pools, processors, vanilla's structure pieces; templates loaded from bundled NBT through a cache, by a general NBT loader | `steel-worldgen/src/structure`, `steel-core/src/worldgen/template/loading.rs:18,35` |
| Features, biomes, noise | configured and placed features, biome placement and noise as generated code | `steel-worldgen`, `vanilla_configured_features.rs` |
| Block entities | ~25 vanilla kinds (chest, barrel, furnace, sign, ...), a registry and saving | `steel-core/src/block_entity` |
| Entities | mobs: bat, blaze, endermite, chicken, cow, mooshroom, pig, sheep, squid; projectiles, items, displays; AI goals, navigation, pathfinding | `steel-core/src/entity`, `entity/ai` |
| Commands | Brigadier, ~45 builtins, permissions | `steel-core/src/command`, `permission` |
| Enchantments, effects, attributes | registries (vanilla data) | `steel-registry/src/enchantment`, `mob_effect`, `attribute.rs` |
| Villagers | professions and types as registries **(unverified: trades)** | `villager_profession.rs` |
| Sounds, particles | registries (vanilla data) | `sound_event.rs`, `particle_type.rs` |

So: most registries exist and take values; adding to them from a mod is the same kind of work as blocks (register
before the freeze, send to clients, keep in the content list). What SteelMC doesn't have yet (most mobs, a
datapack loader, events) is either upstream's work (§5) or Weld's to add through its own hooks.

## 5. Blocked upstream (listed, not worked around)

To be checked per sub-step; known now:
1. **Most vanilla mobs** aren't in SteelMC yet (9 of ~80). A mod's new mob can still be made (Weld's own entity
   type on SteelMC's entity base), but one that copies a vanilla mob's AI waits for that mob.
2. **Villager trades** **(unverified)**: no trading yet would block trade mods (Smarter Farmers, Custom Villager
   Trades).
3. **Runtime worldgen data**: noise and biome placement are compiled; a datapack's (Terralith, Tectonic) needs
   Weld to feed it into SteelMC's build step (a rebuild), or a runtime loader upstream. Structures look loadable at
   runtime (above).

## 6. The order: sub-steps

Each sub-step: both forms, a WIT version, the example mod gaining something that uses it, tested in game.
Ordered by what most mods need and what later steps build on.

| | Sub-step | What it brings | Example content |
|---|---|---|---|
| 9a | **Data files** I: tags, recipes, loot tables from `data/<mod>/...` in Fabric's layout (vanilla's JSON) | most content mods' data; recipes for Weld's own blocks | ruby recipes (crafting, smelting), a ruby tag, the ore's loot as a file |
| 9b | **Events** II: item use, entity damage and death, player tick, respawn, chat, block interact before `on_used`, server tick and start/stop | VeinMiner-like, Starter Kit-like, Hardcore Revival-like | ruby pickaxe vein-mines ruby ore |
| 9c | **Saved data**: per player, per world, per chunk, per block; kept in the save, removed with the mod | Waystones, OPAC, Lootr, Curios' slots | the polisher keeps its progress; a player's ruby count |
| 9d | **Commands and permissions** | OPAC, WorldEdit-like, every mod's `/mod reload` | `/gems` |
| 9e | **Config** ([step9e.md](step9e.md)): a mod's settings file, checked, reloaded, synced to Weld Client | every mod | ruby sense radius as a setting |
| 9f | **Block entities** ([step9f.md](step9f.md)): a block that holds items and data, ticks, has a screen (8c's screens on top) | Supplementaries, storage mods, Farmer's Delight | the polisher as a block entity (its items stay when closed) |
| 9g | **Registries** I: sounds, particles, effects, attributes by call; enchantments, damage types and trims as **data files** (they are in 26.3), on 9a's reader | Easy Magic, VeinMiner Enchantment, AttributeFix | a "ruby sight" effect; a polish sound |
| 9h | **Data files** II: structures (templates, pools, processors, structure sets), features (a modded ore generates), advancements | YUNG's, Dungeons and Taverns, Towns and Towers; every ore mod | ruby ore generates; a small ruby shrine |
| 9i | **Entities**: a new entity type (look-alike for vanilla clients, a model in Weld Client), AI goals, spawning, saving | Cobblemon-like, Friends&Foes, Immersive Aircraft | a ruby golem |
| 9j | **Biomes and dimensions**: new biomes into vanilla's placement (TerraBlender's job), a new dimension; worldgen datapacks through the build | BoP, Terralith, Tectonic, BetterEnd | a ruby cave biome |
| 9k | **Extra slots and attached data** (Curios/Trinkets kind) on 9c and 8's screens | Curios, Trinkets, Accessories | a ruby ring slot |
| 9l | Check against the list: each top-100 mod marked done or blocked, the gaps closed | the finish line | |

Why this order: data files and events cost little and reach the most mods; saved data, commands and config are
what nearly every mod needs once it does anything; block entities need saved data; structures and features need
data files and are what an ore mod needs to be whole; entities and biomes are the largest and come last, when
the rest is solid.

Also in step 9, placed when their sub-step needs them: block and item behaviours for the WebAssembly form (today
`block_behavior`/`item_behavior` are woven only), and `loot-node-v2` for guests building 9a's new loot kinds in
code. 9l's check starts early: during 9a, a sample of real mod jars from the list is opened to see what their
`data/` folders really hold, and the list is corrected as sub-steps finish, not only at the end.

## 9a. Data files I: tags, recipes, loot tables

A mod ships `data/<namespace>/...` beside its `assets/`, in Fabric's layout and vanilla 26.3's formats, and the
server reads them at start: no code needed for a recipe, a tag or a block's drops. Both forms (woven mods embed
the files; packages carry them). Nothing here is saved in the world, so 9a has no data-lifecycle rows.

### What exists today

- **Registration** (`weld_api/src/lib.rs:1201` `register_all`, once at start, on the main thread, inside
  `init_vanilla_registry` between `Registry::new_vanilla()` and `registry.freeze()`, `steel-registry/src/registry/
  mod.rs:124-126`): every woven mod's `register`, then the packages, then client code, then the late pass
  (`changes::run_late`), then the loot check; every mistake is collected and the start stops with the whole list
  (a panic on the main thread before any world loads: nothing to lose).
- **Tags**: SteelMC keeps a tag as a **flat list of entries** (`impl_tagged_registry!`, `steel-registry/src/
  macros.rs:146`; `modify_tag` at `:166` replaces a tag's list, skipping ids the registry doesn't know with a log
  line). Vanilla's `#` references are flattened at build time (`build/tags/block.rs:29` reads
  `steel-utils/build_assets/builtin_datapacks/minecraft/tags/block`). 22 registries have tags (block, item,
  entity type, fluid, enchantment, biome, structure, damage type, ...). `Tag::new(key)` makes a tag.
- **Bug today**: Weld's tag writes don't propagate to tags that include the written one. `minecraft:logs`
  includes `#logs_that_burn`, so a block put in `logs_that_burn` (or `oak_logs`) by `reg.block_tag` is missing from
  `logs`. Three paths write tags: `block_tag` (`lib.rs:607-619`) and `item_tag` (`:701-713`), which refuse a tag that
  doesn't exist yet (so does a menu slot's tag, `menus.rs:176`), and `mined_with` (`lib.rs:944-955`), which calls
  `modify_tag` directly on the mineable, `needs_*` and `incorrect_for_*` tags. The `incorrect_for_*` ones are
  added by hand on purpose: vanilla has **no `needs_netherite_tool`** and `incorrect_for_diamond_tool` is empty, so
  a Netherite-tier block reaches them only that way. The late pass reads the flat lists (`changes.rs:137-153`).
- **The tool rule**: SteelMC skips a block's loot when it's mined without the correct tool, except for blocks
  with declared or changed drops (`loot.rs:409-412`): their `Loot` decides, through `correct_tool()`, which
  `itself`, `ore` and `like` add (`loot_model.rs:271-295`). Vanilla's JSON tables carry no tool condition.
- **Recipes**: `Registry::recipes` (`RecipeRegistry`, `steel-registry/src/recipe/registry.rs:178`) holds
  `&'static Recipe<D, I>`: `register` (`:197`, panics on a duplicate key), `replace` (`:221`), no remove; `freeze`
  sorts and rebuilds `by_key` and `by_type` (`:271-279`). Kinds: shaped, shapeless, transmute, cooking (smelting,
  blasting, smoking, campfire), stonecutting, smithing transform and trim, and vanilla's special ones.
  `Ingredient` is `Empty`, `Item`, `Tag(TagRef)`, `Choice(&'static [ItemRef])` (`ingredient.rs:12`); tag
  ingredients are looked up when matched, so file tags work in recipes. Result components the generator accepts:
  `suspicious_stew_effects` and `potion_contents` (`build/recipes/shared.rs:55-63`). Brewing recipes are skipped
  on purpose ("once brewing stands are implemented", `build/recipes/mod.rs:31`).
- **SteelMC sends no recipes to clients**: no recipe book or `update_recipes` packet exists. So recipes change
  crafting only, and no modded id reaches a vanilla client through them. steel-core has **no stonecutter or
  smithing table menu**: those recipes are held but unused in game.
- **Tags do reach clients**: the tags packet is built from `REGISTRY` after the freeze (`registry_cache.rs:110`),
  so file tags reach clients with no extra work. Modded ids in tags go unfiltered, as today (look-alike
  translation of tags isn't built; not new in 9a).
- **Loot tables**: SteelMC's are compiled code per table (`steel-core/src/loot/table_registry.rs:13`, frozen in a
  `LazyLock`, "TODO: allow loot table customization"). Weld's own `Loot` model (`loot_model.rs`) gives a mod's
  blocks their drops and wraps vanilla blocks' (`change_drops`). Its test harness `same_as_vanilla`
  (`loot.rs:541-561`) runs a compiled table and a `Loot` on the same seed, tool, enchantments and explosion and
  checks the same drops **and the same next random number**: Weld's evaluator already draws in vanilla's order.
  It passes no tool rule (`mined_with: None`, `loot.rs:552`).
- **Vanilla's data as JSON is in SteelMC's source**: `steel-utils/build_assets/builtin_datapacks/minecraft/` (29
  MB): 1,763 recipes plus 279 brewing ones, 1,201 block loot tables, every tag with its `#` references (1.6 MB).
  26.3's loot format: functions are `modifier` (one object or a list) keyed by `type`, on an entry, a pool (7)
  or a whole table (9: beetroots, carrots, ...); 14 tables have no `pools`; a `condition` is an object
  or the name of a `predicate/` file; every table has `type` and `random_sequence`; all `rolls` are 1.
- **Packages** accept only `data/<id>/...` (`package.rs:213`, reserved, unread), at most 4,096 files, 32 MiB each,
  128 MiB in all (`:66-68`), and need `mod.wasm`. A package's version: `mod.toml`'s `weld_api` (the minor,
  `"0.1"`, compared for equality, `:237`) and the newest `weld:api` patch its code imports (a server refuses a
  newer one, `:266`). The patch follows the WIT the guest crate was built against. Woven mods' `assets/` are embedded by the weave (`src/generate.rs:106`, own namespace only).

What vanilla's files use (counted 2026-12-20), so the readers know their target:
- recipes: shaped 827, shapeless 375, stonecutting 351, smelting 73, transmute 33, blasting 25, smithing trim 18,
  transform 12, campfire 9, smoking 9, 31 special ones (banner duplicate 16, dye 6, ...), brewing 279.
- block loot modifiers: `set_count` 274, `explosion_decay` 190, `copy_components` 71, `apply_bonus` 32 (`ore_drops`,
  `uniform_bonus_count`, and `binomial_with_bonus_count` in 4 crops), `copy_state` 10, `limit_count` 6.
- block loot conditions: `survives_explosion` 894, `match_block` (its `state` key: a crop's `age`, a slab's `type`)
  280, predicate files (`tool/can_silk_touch` 123, `tool/can_shear` 14), `all_of` 29, `any_of` 23, `table_bonus` 20,
  `inverted` 16, `random_chance` (5 files), `location_check` (2: tall grass, large fern), `entity_properties` (2:
  snow, chorus flower), `match_tool` 1; entries `item`, `alternatives`, `dynamic` (1).

### Options

1. **Read the files at start, into SteelMC's own types** (chosen for tags and recipes): serde over vanilla's JSON,
   building `Recipe` values and tag lists inside `register_all`. Build-free for packages, the same path for both
   forms, errors at start with the file named. Cost: Weld owns a reader per format, which vanilla's own files test
   completely.
2. **Feed them into SteelMC's build generator** (`steel-registry/build`): upstream's own reader, native code.
   Rejected for 9a: a package's recipe would need a server rebuild (against the WebAssembly promise), and the
   generator panics on what it doesn't know instead of naming the mod. (Kept for worldgen noise, 9j.)
3. **Loot files into SteelMC's loot types**: none to read into; its tables are code. So loot files go into Weld's
   `Loot` (chosen), which grows the few pieces vanilla's block tables use and it lacks.
4. **Calls instead of files** (`reg.recipe(..)` builders): Fabric mods ship files (often from their datagen), so
   files come first. Calls later if a WebAssembly mod needs to compute recipes.

### Chosen design

**Where files come from.**
- Woven mods: the weave embeds `mods/<server>/<id>/data/**` as `DATA: &[(&str /*mod*/, &str /*path*/, &[u8])]`
  (as `ASSETS`), sorted by path.
- Packages: `data/**` entries, read with the package. `package.rs`'s rule changes from "`data/<id>/` only" to the
  namespace rule below.
- **A data-only mod** (Family A's structure and tag packs have no code): a package with `mod.toml` and `data/`
  and no `mod.wasm` loads (today `mod.wasm` is required).
- **Versioning**: 9a is WIT patch 0.1.13 with **no new functions** (an interface version bump only), so a package
  built with the new crate imports `@0.1.13` and an older server refuses it by name. `mod.toml`'s `weld_api` may
  carry the patch (`"0.1.13"`): a data-only package must, since it imports nothing; the server refuses a newer
  patch. An older server refuses such a package already (`"0.1.13"` isn't `"0.1"`), so nothing loads half.
  The new rules in `package.rs`: `weld_api` is `"0.1"` or `"0.1.P"`; the minor must equal the server's
  (`:237`); the package's patch is the larger of mod.toml's and its code's imports (`:284` compares minors only,
  so `"0.1.13"` with code importing `@0.1.12` is fine); a patch above the server's is refused by name.
  wasm.md's versioning section gains this data-only exception ("the version comes from the component").
- Old packages (below 0.1.13) with files under `data/<id>/`: today accepted and ignored; the new server reads
  them but only **warns** about folders it doesn't handle, so a package that loads today still loads.
- Namespaces: recipes and loot tables live under the mod's own namespace, **or** under another's to override it
  (`data/minecraft/recipe/stick.json` replaces vanilla's stick); tags may name any namespace
  (`data/minecraft/tags/block/mineable/pickaxe.json`, `data/c/tags/item/gems.json`).
- Folders 9a reads: `recipe/`, `loot_table/blocks/`, `predicate/`, and `tags/<registry>/` for the 22 registries
  SteelMC tags (by vanilla's folder names: `point_of_interest_type`, ...; tags for others, such as `game_event` or
  `worldgen/feature`, are refused by name), worldgen ones under 26.3's paths (`tags/worldgen/biome/`, `tags/worldgen/structure/`: structure mods
  add biomes to `has_structure/*`). Subfolders are part of the key (`recipe/tools/x.json` is `gems:tools/x`).
  Anything else under `data/` (advancements, worldgen, structures, other loot tables: later sub-steps) is refused
  by name, so a mod doesn't silently lose a file. Brewing recipes are refused by name until SteelMC brews.
- Limits: the package limits for both forms (4,096 files, 32 MiB a file, 128 MiB in all); JSON depth 64.

**When.** In `register_all`, after the packages load:

```text
register_all:
    mods' register (woven, then packages)        // blocks, items; tag calls, mined_with, menu tags record sources
    files = woven DATA ++ packages' data           // all collected first, then sorted: owner's (or vanilla's)
                                                   // file is the base, other mods' overrides after it
    tags::read(files)                              // conditions: mod-loaded kinds only (no tags_populated)
    tags::resolve_and_write                        // 1st: the late pass sees mined_with and file tags
    changes::run_each                              // run_late's first half: may add items, blocks, tag sources
    tags::resolve_and_write                        // 2nd: late-pass tag calls count; deferred tag checks here
    loot::apply(files)                             // conditions now; into declared drops / the override map
    changes::apply_changes                         // run_late's second half: change_drops on top of overrides
    recipes::apply(files)                          // may name late-pass items; conditions now
    recipes::check_tags                            // a missing tag is an error, an empty one a warning
    loot::check_declared; build_tabs; stop on any error
```

`run_late` (`changes.rs:163-197`) is split in two, so loot and recipe conditions see the same state (the late
pass's items and the final tags). The late pass sees a snapshot (the first write), so it's deterministic. Every error goes to `reg.errors` as `mod `gems`: data/gems/recipe/ruby_block.json: key "#" names unknown item
gems:rubby`, so one start lists them all.

**1. Tags** (`data.rs::tags`).
- The graph: for each tagged registry, each tag's **sources**: values and `#` includes. Vanilla's come from a table
  the weave generates from SteelMC's `builtin_datapacks` tag files (compact Rust data, nothing parsed at start).
  Mods' files, `block_tag`/`item_tag` calls **and `mined_with`** add sources, in load order; nothing calls
  `modify_tag` directly any more. `mined_with` keeps today's set (mineable, `needs_*`, and the `incorrect_for_*`
  tags by hand, which Netherite needs); the resolved lists have no duplicates.
- A tag call or file may name a tag nothing else has (a mod's own `c:` tag): it's created. A call naming an
  unknown tag is checked at resolve time, after files, so a mod's call and its own file can work together; a tag
  that no source ever fills is a warning. A menu slot's tag is checked the same way.
- `"replace": true` drops the sources before it (Fabric's rule), with a warning naming the mod when it drops
  another mod's or vanilla's.
- Values: `"id"`, `"#tag"`, or `{"id": "...", "required": false}`, where the id may be a `#tag` too (a missing
  optional id or include is skipped; a missing
  required one is an error naming the file).
- Resolve: depth-first over includes, with a cycle check (an error naming the cycle), into each tag's flat list;
  then `modify_tag` writes **every tag whose list changed**, its includers too: a block in `logs_that_burn` is in
  `logs`, a modded ore in `c:ores_in_ground/deepslate` is in `c:ores`.
- The no-change check: with no mods, the resolved lists equal SteelMC's built-in ones for every tag (15 of the 22
  registries have vanilla tags). This catches any difference between Weld's reading of the files and SteelMC's generator.
- **Fabric's conventional tags** (`c:`): SteelMC has them (`steel-registry/build_assets/tags.json`: 128 block and
  263 item tags) but flattened, with no includes. Weld ships the include structure of Fabric API's conventional tag
  files (Apache-2.0, `fabric-convention-tags-v2`'s `data/c/tags`), checked by the same no-change test; where they
  differ, SteelMC's extra entries become direct values of that tag (so its lists win), and the differences are
  listed in the test's output.

**2. Recipes** (`data.rs::recipes`).
- One serde type per kind, as vanilla's codecs read them (26.3): shaped (`pattern`, `key`), shapeless
  (`ingredients`), transmute, cooking ×4 (`ingredient`, `result`, `experience`, `cookingtime`), stonecutting,
  smithing transform and trim; `category`, `group`, `show_notification` kept in `RecipeProperties`. Ingredients:
  `"item"`, `"#tag"`, `["a", "b"]` (a leaked `Choice`). Results: `{"id", "count", "components"}` with the two
  components SteelMC's recipes carry; others refused by name (9g adds more).
- Keys: the file's path. A key vanilla has is a `replace`; one another mod already replaced stops the start
  naming both (as `change_drops` does; Fabric would let the last win).
- **Load conditions** apply to every 9a file (tags and loot too, not only recipes):
  - `fabric:load_conditions`: `fabric:all_mods_loaded`, `any_mods_loaded`, `tags_populated`, `registry_contains`,
    `features_enabled`, `not`, `and`, `or`, `true` **(from knowledge; checked against Fabric API's
    `ResourceConditions` in 9a-1)**. "Mods loaded" means Weld mods by id, with `-` read as `_` (Weld ids have no
    `-`). An unknown `fabric:` condition is an error.
  - `neoforge:conditions` (multi-loader files): `mod_loaded`, `item_exists`, `tag_empty`, `not`, `and`, `or`, `true`,
    `false`, read the same way (ignoring them would load a file for an absent mod and fail on its items). An
    unknown `neoforge:` condition is a warning and the file loads (Fabric ignores that key altogether).
  - When: on tag files, mod-loaded kinds only (`tags_populated` there is an error); on loot and recipe files,
    after the tags are resolved (the When block).
  - A file whose conditions fail is skipped; a skipped recipe or loot override that names an existing key
    **removes** it (the "disable a recipe" idiom; a removed block table drops nothing) **(Fabric's rule, from
    knowledge; checked in 9a-1)**; a skipped tag file just adds nothing.
- Remove: `RecipeRegistry` has none; Weld adds one by `[[insert]]` in `steel-registry/src/recipe/registry.rs`
  (before the freeze, by key). `freeze` already sorts and rebuilds both maps, so it only takes the entry out.
- Special kinds (`crafting_special_*`, `crafting_dye`, `crafting_decorated_pot`, `crafting_imbue`): accepted only
  under their vanilla keys; a mod's own one is refused (they're code).
- The test that makes it trustworthy: **every one of vanilla's 1,763 recipe files reads into a value equal to
  SteelMC's compiled one** (`Recipe` is `Debug`, `types.rs:127`; the data types are checked to be too, or get a
  comparison helper), in `weld_api`'s tests.

**3. Loot tables** (`data.rs::loot`, into `Loot`).
- `data/<mod>/loot_table/blocks/<block>.json` gives the mod's block its drops, exactly as `.drops(..)` would;
  both on one block is an error.
- **The tool rule**: a table read from a file is wrapped in `correct_tool()` when its block requires the correct
  tool, so an ore mined by hand drops nothing, as in vanilla (vanilla's JSON leaves that rule to the block). Other tables (chests, entities, gameplay) are refused until 9h and 9i (chest loot
  stays `on_loot`).
- `data/<other>/loot_table/blocks/<b>.json` (vanilla's or another mod's block) **replaces** its table. Overrides are the base: they
  apply before every mod's `change_drops` (as Fabric applies a replaced table first, with code changes on top),
  so `Loot::current()` sees the file. `Loot::like("minecraft:b")` and blocks made with `copy_of` follow the
  override too: `Rule::Like` (`loot.rs:257`) reads the **override map** (file tables only) and falls back to the
  compiled table, never the final changed drops (`reg.out.changed`), which may contain `Like(self)` as
  `current()` (`changes.rs:233`): reading those would loop. An override counts as a
  replacer in `change_drops`' rule (`changes.rs:213-221`; `loot::apply` seeds `apply_changes`' `replaced` map with
  the overriding mod; the block's owner stays its own mod): a mod's `change_drops` that drops `current()` on an
  overridden block stops the start naming both, and so do two overrides of one table (Fabric: last wins).
- `Loot` grows what vanilla's block tables use and it lacks: **block-state conditions** (`match_block`'s `state`),
  **`copy_state`**, **`limit_count`**, **`set_count` with binomial and uniform counts**, the **`binomial_with_bonus_count`**
  bonus, **`location_check`** (the block below, for tall grass), **`entity_properties`** (the breaker is a player,
  for snow), and explicit **`survives_explosion` / `explosion_decay`** per entry, pool or table (today one
  `explosion_proof` flag), with modifiers at all three levels. Each is a new node in `Loot`, used by the file reader.
- **No new WIT functions or types in 9a** (only the version bump above): files are read on the host. Packages' `drops`/`change-drops` keep
  `loot-node` as it is. A `loot-node-v2` (for guests that build the new kinds in code) comes later in step 9 (see the order above).
- Predicate files (`"condition": "minecraft:tool/can_silk_touch"`): vanilla's `predicate/` files are embedded and
  read the same way; a mod's own `data/<mod>/predicate/` files too.
- `copy_components` (71 uses: banners, beds, shulker boxes, beehives) and the `dynamic` entry need block entities:
  refused until 9f, by name (built in 9f-5, but for `dynamic`). Other conditions are refused by name; each later sub-step that needs one adds it.
- The test, with the existing `same_as_vanilla` harness (extended to a chosen block state): **every vanilla block
  table without `copy_components` or `dynamic` reads, and gives exactly the same drops and the same next random
  number as SteelMC's compiled table** for every state, tool (hand, the right tier, shears, silk touch), fortune 0
  to 3, and exploded or not, over 300 seeds; **with the tool rule on** (the harness gains `mined_with`), so a
  hand-mined ore read from a file is compared with vanilla's skipped loot.

**Errors and messages.** Every message names the mod, the file and the JSON path (`pools[0].entries[1].name`).
Unknown fields are refused (`deny_unknown_fields`), except those vanilla or the loaders define and Weld ignores on
purpose (`random_sequence`, `__comment`, ...), listed in one place.

### Performance budget

- Start: reading and resolving all of vanilla's tags plus a big mod's data (Farmer's Delight ships ~600 files)
  under **300 ms** on Sjims's PC, measured by a test that reads vanilla's files (recipes, block loot, tags) as if a
  mod shipped them. Nothing at play: the results are SteelMC's own structures.
- Crafting and drops cost what vanilla's do (the same types); loot through `Loot` costs what declared drops do
  today (measured in step 6).

### Bugs we could cause, and the tests

| # | Bug | Consequence | Test (sub-step) |
|---|---|---|---|
| D1 | A tag written doesn't reach tags that include it | a modded log isn't in `logs`, a modded ore isn't in `c:ores` | `logs_that_burn` → `logs`; `c:` → `c:ores` (9a-1) |
| D2 | Weld's tag reading differs from SteelMC's generator | vanilla behaviour changes with Weld installed | no-change check over 22 registries (9a-1) |
| D3 | An include cycle loops forever at start | the server hangs at start | cycle test (9a-1) |
| D4 | A tag write skips the graph (`mined_with`, a late-pass call) | the next resolve drops or doubles it | `mined_with` and a late-pass `item_tag` survive the write (9a-1) |
| D4b | Netherite-tier blocks reach no `incorrect_for_*` tag | any pickaxe gets their drops | a Netherite-tier modded block with an iron pickaxe drops nothing (9a-1) |
| D4c | The late pass doesn't see file or `mined_with` tags | `blocks().with_tag` misses blocks; tiers read wrong | `changes.rs:350`'s `c:ores` test still passes; a file-tag `with_tag` test (9a-1) |
| D5 | A tag call or menu slot names a tag the mod's own file creates | a start error for a correct mod | call + file and menu + file tests (9a-1) |
| D5b | An override is read before the owner's file | the override is lost or called a conflict | a mod loading before the one it overrides (9a-1) |
| D6 | A file the reader doesn't handle is ignored | content silently missing | unknown folder, brewing file, unknown field refused (9a-1) |
| D7 | A huge or deep file at start | memory, a stack overflow at start | limits test (9a-1) |
| D8 | A package with data loads on an older server, or a patched mod.toml is refused by a new one | content missing without a word; a correct package refused | the 0.2.15 server (release build) refuses a 0.1.13 package, checked by hand once; the new server accepts `"0.1.13"` with code at `@0.1.12` and refuses a newer patch (9a-1) |
| D9 | A file for an absent mod loads | a start error for a pack that's fine | `fabric` and `neoforge` conditions tests (9a-1) |
| D10 | A recipe reads differently from vanilla's | crafting differs | 1,763 vanilla recipes equal SteelMC's (9a-2) |
| D11 | Two mods replace one recipe, last silently wins | a pack's recipes depend on load order | conflict test (9a-2) |
| D12 | A disabled recipe stays | the "disable" idiom does nothing | remove test (9a-2) |
| D13 | A recipe names a missing tag | an uncraftable recipe without a word | missing = error, empty = warning (9a-2) |
| D13b | A recipe names an item the late pass registers | a start error for a correct mod | recipe for a late-pass item (9a-2) |
| D14 | A block's loot file and `.drops()` both apply | double drops | error test (9a-3) |
| D15 | A loot file reads, but drops differ from vanilla's (incl. table- and pool-level modifiers) | ores, crops, slabs drop wrong | exact `same_as_vanilla` over vanilla's tables (9a-3) |
| D15b | File loot ignores the tool rule | an ore mined by hand drops its loot | the same test with the tool rule on, by hand (9a-3) |
| D16 | A file override and a mod's `change_drops` in the wrong order, or one discarding the other | a change silently lost | override + `change_drops` with and without `current()` (9a-3) |
| D17 | `like` / `copy_of` ignore an override, or loop on a changed block | look-alike blocks drop the old way; a hang at the first drop | `like` after override; `change_drops(current())` on a block with no override (9a-3) |
| D18 | A loot override's condition read before the late pass | a correct override skipped, the table emptied | override conditioned on a late-pass item (9a-3) |
| D19 | An old package's ignored `data/<id>/` stops a new server | a pack that loads today fails | 0.1.12 package with an unknown data folder: a warning (9a-1) |
| D20 | Smaller rules untested | wrong tags or recipes without a word | `replace: true` and its warning; optional values and includes; an include of a missing tag; a skipped loot override emptying the table; a data-only package loading; a special recipe kind under a mod's key refused (9a-1 to 9a-3) |

### Build order

1. **9a-1** files, tags and conditions: `DATA` in the weave, packages' `data/` and data-only packages, folder and
   namespace rules, limits; load conditions; the tag graph (generated vanilla sources, includes, `replace`,
   optional values), `block_tag`/`item_tag`/`mined_with` through it, the write after the late pass; the no-change
   check and the `c:` includes. Example Gems: `data/c/tags/item/gems.json` and its ore in
   `c:ores_in_ground/stone`.
2. **9a-2** recipes: the readers, overrides, the remove insert; the 1,763-file test. Example Gems: a ruby block (9
   rubies, shaped) and back (shapeless), smelting ruby ore. Stonecutting and smithing are read and tested against
   vanilla's files, but can't be tried in game (SteelMC has neither menu).
3. **9a-3** loot files: the new `Loot` nodes, predicate files, overrides as the base, the exact test. Example Gems:
   the ore's drops move from code to `loot_table/blocks/ruby_ore.json`. Then the release, tested in game.

### As built: 9a-1, files, tags and conditions

- **Files.** The weave embeds each mod's `data/**` as `DATA` (any namespace, must be under one). Vanilla's tag
  files are embedded as `VANILLA_DATA` by weld_api's build-script insert (`write_vanilla_data`, after
  `loot_tables::build` in steel-core's build script), not by the weave: SteelMC extracts them from the server jar
  in steel-utils' build script (a build dependency of steel-core), so a fresh checkout has none when the weave
  runs (CI failed on that with a `vanilla_data` setting in weld.toml, since removed). **Changed from the design:**
  vanilla's files are embedded as JSON and read by the same reader as mods' (not a generated table): one reader,
  which the no-change test then checks on all of vanilla's files. Vanilla's tags for registries SteelMC keeps
  none for (`game_event`, `villager_trade`) are skipped.
- **Packages** keep `data/<any namespace>/...`; `mod.wasm` is optional when `mod.toml` says `weld_api = "0.1.13"`
  or newer; a patch above the server's is refused by name; the CLI packs `data/` too. WIT and `API_PATCH` are
  0.1.13 with no new functions. An old package's (below 0.1.13) unread data file is a warning.
- **Fabric's conventional tags**: `mods/steel/weld_api/data/c/tags/` (526 files from Fabric API `0.169.0+26.3`,
  Apache-2.0, `THIRD_PARTY.md`), read as weld_api's own data files. Measured before building: with them,
  366 of SteelMC's 391 `c:` tags resolve to its exact list; the other 25 only gain newer entries (poplar fences,
  concrete slabs: SteelMC's list is older). So the server's list is the base and Fabric's includes go on top.
- **Conditions, as Fabric reads them** (checked in Fabric API's source, `fabric-resource-conditions-api-v1`):
  the dispatch key is `condition`; a single condition or a list; `fabric:true`, `false`, `not`, `and`, `or`,
  `all_mods_loaded`, `any_mods_loaded`, `tags_populated`, `features_enabled`, `registry_contains` (the
  registry defaults to items). **Changed from the design:** an unknown or unreadable condition counts as met with
  a warning (Fabric's rule: "Unknown/invalid conditions will be skipped and considered successful"), for both
  loaders; not an error. Fabric applies conditions to recipes, loot tables and other JSON files, **not to tag
  files**; Weld reads them on tag files too (mod-loaded kinds; a tag condition there warns). A skipped file is
  absent, so a lower pack's file with its id isn't used (the removal rule, for 9a-2 and 9a-3).
- **Tags.** `data::tags::Graph`; `block_tag`, `item_tag`, `mined_with` and menu slots go through it; resolved by
  `data_and_late_pass` before and after `run_late` (not split yet: loot files come in 9a-3). A call alone doesn't
  create a tag (a typo is still an error); a file does. JSON depth: serde_json's own limit (128).
- **Tests** (14 new): the no-change check (every vanilla tag in all 22 registries equals SteelMC's), includes
  (`logs_that_burn` → `logs` → `completes_find_tree_tutorial`), created tags and `replace`, missing and optional
  entries, cycles, strict reading, conditions of both loaders, Netherite tier, a call and a menu naming a file's
  tag, data-only packages and patches, old packages' files, paths; end to end, Example Gems' ore in `c:ores`
  through `#c:ores/ruby`. Example Gems' `c:ores` call became files (`data/c/tags/...`).

### As built: 9a-2, recipes

- **Reader** (`data::recipes`): every kind vanilla 26.3's files use, mirroring SteelMC's build generator
  (`steel-registry/build/recipes`) field for field, defaults included (cooking times 200/100, `show_notification`
  true, transmute 1..1, book cloning 0..1). Strict: unknown fields, the pre-1.21.2 `{"item": ...}` ingredient,
  unequal pattern rows, unused keys, counts outside 1 to 99 are errors naming the field. **Changed from the
  design:** a shaped pattern's surrounding spaces are kept as written, not trimmed: SteelMC keeps vanilla's
  (`mace`, `spyglass`, `creaking_heart` and four more are padded), and the test demands equality.
- **The test**: all 1,763 vanilla recipe files read into exactly SteelMC's compiled recipe (compared by `Debug`,
  wrapper name aside); the 279 brewing files are refused by name.
- **Results** with components (suspicious stew, potion) go through two helpers in weld's steel-registry insert,
  since `ItemStackTemplate::from_extracted` and the component hash are crate-private.
- **Applying**, after the late pass and the last tag resolve: mods' own recipes first, then overrides of other
  namespaces. An override replaces; a file whose conditions fail removes the recipe (`weld::remove_recipe`, by
  widening `RecipeRegistry`'s three fields to the crate and rebuilding its maps); a second mod overriding the
  same key is an error naming both; a special kind under a mod's own namespace is refused. Tag ingredients must
  name an existing item tag (an empty one warns). Old packages' recipe mistakes are warnings (D19).
- **Example Gems**: a ruby block (copy of the emerald block, looking like redstone's, registered last so earlier
  ids stay), its `c:storage_blocks` tags, and four recipe files: nine rubies (`#c:gems/ruby`) to the block, back
  to nine, and smelting and blasting the ore (`#c:ores/ruby`). Tested by matching real crafting and smelting
  inputs against the registry.

### As built: 9a-3, block loot tables

- **Changed from the design: one new rule, not a dozen.** 26.3's tables (one `condition` and one `modifier` per
  pool, entry or table, not lists) are read into a vanilla-shaped tree (`data::loot`: pools, entries,
  conditions, modifiers, number providers), run by an interpreter that mirrors SteelMC's loot compiler
  (`steel-core/build/loot_tables`) step for step: candidate expansion and weighted selection (a single entry
  draws nothing), alternatives and sequences short-circuiting, modifiers innermost first, stack splitting. `Loot`
  gains only `Rule::File(key)` (`Loot::file`, hidden; the WIT is unchanged, and the guest side's conversion
  can't meet one). Growing `Loot`'s own nodes to cover pools and weights would have made matching vanilla's
  random numbers a second design; mirroring the compiler gives it by construction, as recipes did.
- **The test**: all 1,154 vanilla block tables Weld reads give the same drops and leave the random source in
  the same place as SteelMC's compiled ones, over up to 8 states per block, 7 tools (hand, shears, a pickaxe,
  Silk Touch, Fortune 1 to 3), with and without an explosion, 16 seeds: 1.16 million runs (the design said 300
  seeds; 16 over every state and tool covers more paths in 2 s). The 47 refused are exactly the ones SteelMC
  only fails on when run: `copy_components` beyond the custom name (36), `copy_state` (8), `location_check`
  (2), `dynamic` (1); all refused by name, for 9f. Since 9f-5 only `dynamic` is (step9f.md, "As built: 9f-5").
- **Supported**: entries `item`, `empty`, `tag` (named tags, `expand`), `loot_table` (by key or inline),
  `alternatives`, `sequence`, `group`; conditions `survives_explosion`, `killed_by_player`, `match_block`
  (with state), `match_tool` (items, count, enchantments, component presence), `random_chance`, `table_bonus`,
  `random_chance_with_enchanted_bonus`, `inverted`, `any_of`, `all_of`, `entity_properties` (type and flags),
  and predicate files by id (vanilla's, embedded with the tags, and mods' `data/<ns>/predicate/`); modifiers
  `set_count`, `explosion_decay`, `discard`, `apply_bonus` (all three formulas), `enchanted_count_increase`,
  `limit_count`, `furnace_smelt`, `filtered`, `sequence`, `copy_components` (the block entity's name); numbers
  `constant`, `uniform`, `binomial`. Anything else is an error naming the JSON path.
- **Applying** (after the first tag resolve, before the late pass): a mod's own `blocks/<b>` table is its block's
  drops (an error next to `.drops(..)`); another namespace's overrides (vanilla's through `changed`, a mod's in
  place, its owner kept); both are wrapped in `correct_tool()`. `Loot::like` follows an override. An override
  seeds `change_drops`' replaced map, so a replacing change on it stops the start naming both, as do two
  overrides. A file whose conditions fail removes the table (the block drops nothing). Only block tables are
  read; others are refused until 9h/9i.
- **Example Gems**: the ruby block's drops became `data/example_gems/loot_table/blocks/ruby_block.json`.

### Open questions

1. Is a mod allowed to `replace: true` a vanilla tag? Fabric allows it; it can break vanilla behaviour. Proposed:
   allowed with a warning.
2. Which Fabric API version's conventional tags match SteelMC's flat `c:` lists? The no-change test decides.

## 9b. Events II: using, damage and death, ticks, respawn, chat, the server

Draft 4 (2026-12-20, after review rounds 1 to 3; round 3 found nothing needing another round: the 9b-1
spike settles the weaving details). Builds on 7b's events (`events.md` C: before events decide, after events react, one
registration function and one WebAssembly export per event, handlers in load order, world writes queued per
handler). What Fabric mods use is **(from knowledge)**: Fabric API's `UseItemCallback`, `UseBlockCallback`,
`UseEntityCallback`, `ServerLivingEntityEvents.ALLOW_DAMAGE` and `AFTER_DEATH`, `ServerPlayerEvents.AFTER_RESPAWN`,
`ServerMessageEvents.ALLOW_CHAT_MESSAGE`, `ServerTickEvents` and `ServerLifecycleEvents`.

### What exists today

SteelMC `steel-work` (woven), `steel-core/src` unless said. **Threads (corrected, reviews 1 and 2):** play packets run
on `PacketProcessor`'s packet workers (`config.packet_workers` blocking threads, `server/run_loop.rs:37-50`),
between ticks only (`close_for_tick` / `open_after_tick`), not on the network thread and not on a world's tick
worker. Each packet has a concurrency class (`player/connection/java.rs:164-235`): **Serialized** (`UseItem`,
`UseItemOn`, `Chat`, block breaking, movement, container clicks: never overlap each other, in submission order),
**Exclusive** (`Attack`, `Interact`, `CustomPayload`: a global barrier), and **PlayerLocal** (player-owned work:
`ClientCommand`, `ChatCommand`, inputs), the only class that may overlap another player's handler. World
writes are only safe in SteelMC's serialized world-mutation phase (`world/block_updates/mod.rs:171,221`):
Serialized and Exclusive packets, world ticks and the main loop qualify.

| Event | Where SteelMC does it | Thread, how often |
|---|---|---|
| Use an item (right-click air) | `player/game_mode/item_interaction.rs:154` `use_item`: spectator check, then the item behaviour's `use_item`; called by `handle_use_item` (`:200`) for the packet's hand | a packet worker; per click |
| Use a block (right-click a block) | `item_interaction.rs:21` `use_item_on`: spectator check, sneak suppression, the block's `use_item_on`, `use_without_item`, then the item's `use_on` (placing); `handle_use_item_on` then always sends the block and its neighbour on the face (`block_interaction.rs:84`) | a packet worker; per click, per hand |
| Use an entity (right-click a mob) | `player/game_mode/entity_interaction.rs:795` `Player::interact_on`: spectator check, `entity.interact`, then equippables and the item | a packet worker; per click |
| Damage | `entity/living_entity.rs:708` `LivingEntity::hurt_server`, a **trait default method** (the only definition today; `Player::hurt`, `player/mod.rs:843`, does its prechecks and difficulty scaling and calls it at `:891`; `Entity::kill` and void damage come through `hurt` with `GENERIC_KILL` / `OUT_OF_WORLD`); its body is `default_hurt_server` (`:721`), whose first refusals are invulnerability, already dying and fire resistance, then `is_sleeping`, then the damage cooldown | an attack, a player's fall: a packet worker (Exclusive `Attack`, Serialized movement); `/kill`: the main loop (commands run there); fire, mobs: the world's worker; lava, fire and cactus try every tick and the cooldown refuses most |
| Death | the only `die` call is in `default_hurt_server` (`:813`), after the totem check; `die` is a trait default (`:1305`) that `Player` overrides (`player/mod.rs:955`, not calling the base); both return early if removed or already processed. Mobs below the world are discarded, not killed (`entity/mod.rs:1144`) | as damage; per death |
| Player tick | `Player::tick_living_entity`; Weld already hooks it after `tick_ack_block_changes` (`player/mod.rs:1892`: `tick_keys`, `resend_kept_block_entities`), where `block_breaking` is not locked | the player's world worker; per player per tick |
| Respawn | `player/lifecycle/respawn.rs:543` `finish_respawn_replacement`: a **new `Player`** replaces the dead one (`replacement`), installed, bound to the session, then `server.resend_player_context(&replacement)` (`:656`); also for leaving the End (`RespawnRequestKind::EndCredits`); the transition is still pending there (`finish_respawn_request` follows) | a server job's poll (`tick_jobs`, after the worlds' tick is awaited), on the main loop; per respawn |
| Chat | `player/chat/mod.rs:504` `handle_chat`: last-seen, characters, visibility, signature checks, then `self.server().queue_player_chat(self, outgoing)` (`:567`), its only caller (`server/mod.rs:960`) | a packet worker; per message |
| Server tick | `server/run_loop.rs:190` `run_game_tick` (takes `self` by value): `advance_server_tick` (Weld's `next_tick` at its head), commands, `tick_worlds_game` (all worlds in parallel on `WorldTickWorkers`, awaited), jobs, joins, world changes, then `tick_command_data_autosave` (`:391`, `&Arc<Self>`) with packets still closed | the main loop (a tokio task); once a tick |
| Server started | `steel/src/lib.rs` `SteelServer::start`; Weld already has a `head` there (`capture_server`), after Weld's init and before `server.run` is spawned | main, once |
| Server stopping | `server/run_loop.rs:94` `save_and_shutdown`: required jobs, disconnects, then saves; chunk generation is stopped before the first save | main loop, once |

**Weld's weaver can't reach trait default methods** (`src/inject.rs:72-110` `collect_fns` walks `fn` items and
`impl` blocks only, not `trait` items). Damage and death need it: the one shared body is a trait default.

### Options

**Damage and death sites**

| | How | For | Against |
|---|---|---|---|
| D1 | Teach the weaver `Trait::method` (a default body): `target = "LivingEntity::default_hurt_server"` | one site for every living entity, players included; the tool gap is small and Weld's own | a weaver change (tested by unit tests, not reviews) |
| D2 | Hook every caller of `hurt_server` (attacks, fire, fall, projectiles, ...) | no weaver change | dozens of sites, and new ones upstream are missed |
| D3 | Hook `Player::hurt` and each mob's `hurt` | no weaver change | covers only what has an override; mobs without one are missed |

**Chosen: D1.** The death event is an `after` on the `die` call inside `default_hurt_server`, which covers players
(dispatching to `Player::die`) and every mob, and runs only for a real death (not a totem save).

**Breaking more blocks from a handler (the vein-miner example)**

| | How | For | Against |
|---|---|---|---|
| V1 | Call `destroy_block` again inside the broken event (the hook holds the manager) | same call | reentrancy inside SteelMC's function: the thread-local wrong-tool flag (`destroy_block_ended` clears it) and the drops' marks are per break (review 1: the lock itself isn't the problem, the hook has `&self`) |
| V2 | A **player action** queued by the handler, run at the player's next tick spot (`tick_keys`, lock free) through SteelMC's own `destroy_block` | vanilla's path for each block (tool damage, Fortune, stats, events, drops); no reentrancy | up to one tick later (50 ms) |
| V3 | Weld does the break itself (set air, drops, damage the tool) | immediate | copies vanilla's steps, drifts as upstream changes |

**Chosen: V2.** Each queued break fires the break events again (so a protection mod can cancel it); a vein miner
tells its own breaks apart with `ev.by_mod()` (true for a break a mod queued). A cap per player per tick
(`events.player_breaks_per_tick`, default 64, the rest carried to the next tick) bounds the work. Each entry
keeps its world and the state it expects (review 1): it is skipped if the player is in another world or the
block changed, and it checks `world.may_interact` (spawn protection, the border), which the packet path checks
before `destroy_block` (`block_breaking.rs:244-270`). The queue is cleared on death, a world change and leaving.
`destroy_block` is private: a `[[widen]]`. The breaker gets the break's particles and sound (SteelMC leaves the
breaker out, `destroy_block_effect(.., Some(player.id()))`, since their client predicted it): an `arg` hook on
that argument (`block_breaking.rs:449`) passes `None` during a queued break (review 3; it only runs for a real
removal). Review 2
adds: an entry is skipped for an unbreakable block (`destroy_time < 0`, unless the player can instabuild:
`destroy_block` has no hardness check, the packet path's progress counter is what stops bedrock), and when the
held item changed since it was queued (a broken or switched pickaxe would break ore for nothing): compared by
item type and selected slot only, since `destroy_block` damages the tool after the broken event queued the
entries (review 3). Unbreakable is judged as the packet path does: `destroy_time < 0` and not Creative. The queue
lives per player (by profile id). Entries are popped one at a time, the queue's lock not held during
`destroy_block` (break handlers queue more); the runner locks `player.block_breaking` itself (free at the spot), and run outside any `ModRef::enter` (a WebAssembly mod's own break
handler would deadlock on its instance lock).

**Before events' answers**

| | How | For | Against |
|---|---|---|---|
| A1 | `Verdict` (`Allow`, `Cancel`) as 7b | one shape for every before event | a mod can't say "handled, succeed" |
| A2 | Fabric's `ActionResult` (`Pass`, `Success`, `Fail`, ...) | richer | a second shape; `Success` without doing anything confuses clients |

**Chosen: A1** for damage and chat, with `Cancel` meaning "nothing happens, and the client is put back"
(below). The use events get their own answer (reviews 1 and 2), `UseVerdict { Pass, Cancel, Handled }`:
`Handled` means the mod did the work, SteelMC returns `SuccessServer` (review 3: only that one swings the
player's own arm, `swing.rs:36`, since their client predicted a pass; no resync), for a wand or a right-click
harvest. So use handlers may queue world writes and player breaks (safe: the use packets are
Serialized); they apply after the dispatch unless the final answer is `Cancel`, which drops them. Under `Pass` they land
before SteelMC's own handling, so vanilla sees the mod's result (documented). Item use doesn't fire for an
empty hand (`handle_use_item` returns first, `item_interaction.rs:222`). The first
`Cancel` or `Handled` ends the dispatch; later mods aren't asked.

### Chosen design

```rust
// Uses: Pass, Cancel or Handled; the first Cancel or Handled ends it. Writes queued, dropped on Cancel.
reg.on_item_use(|ev: &ItemUseEvent| -> UseVerdict)      // right-click air: hand, held item
reg.on_block_use(|ev: &BlockUseEvent| -> UseVerdict)    // right-click a block, before its on_used: pos, face, hand, held
reg.on_entity_use(|ev: &EntityUseEvent| -> UseVerdict)  // right-click an entity: the entity, hand, held
// Before (decide): first Cancel wins, later mods aren't asked. No world writes; tell_player, hud, values.
reg.on_entity_damage(|ev: &DamageEvent| -> Verdict)    // any living entity: the entity, damage type, amount, attacker
reg.on_entity_damaged(|ev: &DamagedEvent| ..)          // after: the hit landed (after `actually_hurt`), the amount taken
reg.on_chat(|ev: &ChatEvent| -> Verdict)               // a player's chat line: the text (read only: it is signed)

// After (react): world writes, queued per handler as 7b.
reg.on_entity_death(|ev: &DeathEvent| ..)              // after die: the entity, damage type, killer
reg.on_player_tick(|ev: &PlayerTickEvent| ..)          // every player, every tick
reg.on_player_respawned(|ev: &RespawnEvent| ..)        // the new player is in the world
reg.on_server_tick(|ev: &ServerTickEvent| ..)          // the end of each server tick (worlds idle)
reg.on_server_started(|ev: &ServerEvent| ..)           // once, at the end of the first tick, before any join completes
reg.on_server_stopping(|ev: &ServerEvent| ..)          // once, after players left, before their data and the world are saved

// New on the contexts with a player (break, broken, placed, joined, tick, respawn, use):
ev.break_block_as_player(pos)    // queued; the player's next tick spot runs vanilla's destroy_block (V2)
ev.by_mod() -> bool              // on break/broken: this break was queued by a mod
```

- **Entities in the API** (new, small): an `EntityView` borrowed for the call, with methods `kind()`, `uuid()`,
  `pos()`, `player()` (name and id), `health()`; read only when asked (review 1: copying three entities per hit
  per handler adds up), copied for WebAssembly. 9i gives entities their own calls. Damage gives `damage_type()`
  (`minecraft:fall`), `amount()` and `set_amount(f32)` (free at this site: the hook has `&mut amount`; NaN and
  negatives become 0, since SteelMC turns NaN into `f32::MAX`, an instant kill),
  `attacker()` (the causing entity) and `direct()` (the arrow).
- **Sites** (each a `count = 1` spike first):
  - item use: `head` on `use_item` (`item_interaction.rs:154`), before SteelMC's spectator check, as Fabric's
    callback comes first **(from knowledge)**; a spectator's use is passed to mods too. A cancel returns
    `Some(InteractionResult::Fail)` and resends the held slot (`broadcast_inventory_changes` sends only slots the
    server changed).
  - block use: `head` on `use_item_on` (`:21`), so a cancel also stops placing (`use_on`), as Fabric's. Fires per
    hand, as SteelMC calls it; the context says which. A cancel returns `Fail` and resends the slot; the block and
    its neighbour are sent by SteelMC anyway (`block_interaction.rs:84`), and a block entity goes through 7b's
    `resend_kept_block_entities` (the client rebuilds a predicted block with an empty one at the ack). Using a
    block with an item that also works on air (an ender pearl) sends a second packet: a protection mod cancels
    both `on_block_use` and `on_item_use` (documented, as Fabric's).
  - entity use: `head` on `Player::interact_on` (`entity_interaction.rs:795`); a cancel returns `Fail` and
    resends the slot.
  - damage (review 1): `before` on the `is_sleeping` call in `LivingEntity::default_hurt_server` (D1, `count = 1`,
    `fn_args_mut`), after SteelMC's cheap refusals and before any side effect; a cancel returns `Some(false)` (no
    damage, knockback or sound), what SteelMC returns for invulnerability. The damage cooldown can still swallow
    a hit after the event (documented: a mod counting hits uses death or its own timer). The amount is after
    difficulty scaling for players, raw for mobs (documented). **Not asked** when the source bypasses
    invulnerability (`/kill`, the void): nothing should cancel those.
  - death (review 2): `after` on the `die` call in `default_hurt_server` (`:813`), `call_args` for the source, and
    a `before` on the same call that records in a thread-local whether this call will process the death
    (`!is_removed()` and not yet `death_processed`, `living_base/mod.rs:1998`): after the call both cases look the
    same. The after hook fires only when the before said so; the marks are a small stack, in case a death
    happens inside another's `die` (review 3).
  - The hooks in a trait default take `&Self` with `Self: ?Sized` (SteelMC's note, `living_entity.rs:1315`): they
    are generic, `fn hurt<E: LivingEntity + ?Sized>(e: &E, ..)`, and use `e.as_living_entity()`. A Weld test scans
    `steel-core/src` (review 2): `default_hurt_server` is never overridden, every `fn hurt_server` override calls
    it (the Ender Dragon's is described as doing so; its amount is then per part, documented), and `die` is
    overridden only by `Player` (an upstream change that bypasses the events fails the test, not silently).
  - player tick: in Weld's existing `tick_keys` spot (`player/mod.rs:1892`): the queued player actions run
    first, then the handlers. A dead player (`is_dead_or_dying`) isn't ticked by mods.
  - respawn: `after` on `resend_player_context` in `finish_respawn_replacement` (`respawn.rs:656`, `call_args`:
    the replacement), so the new player is fully in the world when handlers give items or set HUD lines.
    `ev.after_death()` is false for leaving the End (Fabric's `alive`), from `kind`, so the injection also takes
    `fn_args` (the spike checks every parameter can be borrowed there). The transition is still pending, so a
    handler that teleports may be refused: tested, and documented if so. It runs on the main loop with packets
    closed, so writes are safe.
  - chat (review 1): `head` on `Server::queue_player_chat` (`server/mod.rs:960`, its one caller is `handle_chat`
    after every check): the hook has the player and `&mut` the message. A cancel returns `Some(Ok(()))`; the
    sender sees nothing go out (Fabric's behaviour; a mod tells them why). `/me`, `/say` and `/msg` are commands,
    not chat, and don't fire it (as Fabric; documented).
  - server tick (review 1): `head` on `Server::tick_command_data_autosave` (`run_loop.rs:391`): every tick, after
    joins and world changes, worlds idle and packets closed, so writes apply at once to any world (the chunk
    sending task runs alongside; chunks are locked). It runs while `/tick freeze` is on too (documented).
  - started (reviews 2 and 3): once, `before` the `process_player_joins` call in the first `run_game_tick`
    (`run_loop.rs:276`): after the first world tick (at `SteelServer::start` no chunk is known to be loaded, and
    `set_block_with_limit` drops a write to an unloaded chunk, `block_updates/mod.rs:203-211`), and before any
    join completes (the accept loop starts with `server.run`, so a join can be waiting). Worlds idle, packets
    closed: the server events' one thread and write rule.
  - stopping (reviews 2 and 3): `before` the one `Vec::new` call in `save_and_shutdown` (`run_loop.rs:119`,
    `count = 1`; calls inside its loops would fire per player or world): after the disconnect loop and before the
    players' data is captured (`PersistentPlayerData::from_player`, `:123`), so changes to players and blocks are
    both saved. Players are still online then, so `ev.players()` works. Writes land in loaded chunks only
    (generation has stopped; documented); the spike checks a `set_block` there needs no chunk task.
    **Spike:** whether 7b's leave events run at shutdown at all (`reserve_player_disconnect`, `:104`, may skip
    them), which 7b claimed.
- **Server contexts** have no world of their own: `ev.world("minecraft:overworld")` gives a `World` for a
  dimension, `ev.players()` the online players (name, id, dimension, pos), `ev.tell(player_id, text)`.
- **Threads** (rewritten, reviews 1 and 2): use, chat and break events run in Serialized packets, attacks and
  entity uses in Exclusive ones, between ticks; ticks, fire and mob damage on their world's worker, worlds in
  parallel; server events on the main loop while worlds are idle. So a native mod's state must be `Sync`
  (`ModState` is: worlds tick in parallel), and a WebAssembly mod's calls are serialised by its instance lock
  (`ModRef::enter`). **Rule: no Weld hook that applies world writes fires from a PlayerLocal packet** (the
  existing ones comply; 9b's do). Nothing runs on the network thread.
- **Failures**: a failing before handler counts as `Allow`, an after handler's writes are dropped, and
  `on_mod_failure` applies (7b's rule). A damage handler that panics doesn't stop the damage.
- **Recursion**: a queued player break fires break/broken again; `by_mod()` lets a mod ignore its own, and the
  per-tick cap bounds a mod that doesn't (review 1: a depth rule on top added nothing).
- **WebAssembly**: WIT `weld:api@0.1.14`: one `on-<event>(hook)` and one `call-<event>` export each, an `entity`
  record, `break-block-as-player` and `by-mod`; `weld-mod` wraps them. Copies in, results out, as 7b.
- **Example Gems**: a **ruby pickaxe** (`copy_of("minecraft:iron_pickaxe")`, its own look and recipe as data
  files, `c:tools/pickaxe`) that vein-mines: breaking ruby ore with it queues the connected ruby ore (up to 16).

### Performance budget

- No handlers: one length check per site (7b's rule), including the damage and player-tick sites.
- A slow use or chat handler holds up every Serialized packet on the server, not only its player's (review 2):
  the docs say so, and 7b's per-call time limit applies. The CI
  benchmarks (chunk encoding) don't cover these paths; a unit bench times `hurt_server` and the player tick
  with no handlers against the unhooked code (within noise).
- Player tick with handlers: a native handler is a function call; a WebAssembly one a guest call (about a
  microsecond each, measured in 7b's spike): 100 players and 3 mods are 300 calls a tick, well under 1 ms. The
  docs say so, and that `on_server_tick` with a loop is the cheaper way to do a slow check.
- Damage with handlers: per hit, not per tick.

### Bugs we could cause, and the tests

| Bug | Consequence | Test | Step |
|---|---|---|---|
| The weaver changes a trait default wrongly (generics, `?Sized` self, a body that's a single expression) | the build fails or the hook misses | unit tests in `src/inject.rs` for trait defaults: head, before a call, after, with `fn_args` | 9b-1 |
| A trait default named like an inherent method (`Player::hurt` vs `LivingEntity::hurt`) is picked | the wrong function is hooked | unit: an ambiguous target is an error naming both | 9b-1 |
| Damage cancel still knocks back or plays a sound | looks like a hit | unit: a cancelled hit leaves health, velocity and the hurt time unchanged | 9b-2 |
| A mod cancels `/kill` or the void (review 1) | unkillable players | unit: `kill` and `OUT_OF_WORLD` ask no handler | 9b-2 |
| An upstream `hurt_server` or `die` override skips the events (review 1) | silent: no events for that mob | unit: the source scan finds one of each | 9b-2 |
| `set_amount` on a refused hit, or a negative amount | odd damage | unit: the set amount is what `actually_hurt` gets; negative becomes 0 (SteelMC's rule after the site) | 9b-2 |
| Death fires for a totem save, twice, or for an entity already removed | mods count wrong | unit: a totem save fires nothing; a death fires once, for a player and a mob | 9b-2 |
| Reading the attacker deadlocks on a lock the attack holds (review 1, speculative) | hang | unit: a player hits a player, the handler reads both | 9b-2 |
| A write-applying hook fires from a PlayerLocal packet (review 2) | a world write outside the mutation phase | review of every 9b site's packet class (table above); unit: a use handler's write lands | 9b-3 |
| A use handler's writes or breaks survive a later mod's Cancel (review 2) | half a cancelled action | unit: mod A queues a write and passes, mod B cancels, nothing changes | 9b-3 |
| Death fires when `die` returned early (review 2) | false deaths | unit: a removed entity hurt to death fires nothing | 9b-2 |
| `set_amount(NaN)` kills (review 2) | instant deaths | unit: NaN becomes 0 | 9b-2 |
| A cancelled block use leaves a ghost block or a wrong item count on the client | desync | unit: the block, its neighbour on the face and the slot are sent; in game: cancel a placement, nothing stays | 9b-3 |
| A cancelled use still places, opens a chest or uses the item | the cancel does nothing | unit: cancel on a chest, a placement, an ender pearl | 9b-3 |
| A queued player break deadlocks or runs while `block_breaking` is locked | server hangs | unit: queue a break from `on_block_broken`, it runs at the next tick spot | 9b-4 |
| Vein mining loops (a break queues breaks forever) | the server stalls | unit: the per-tick cap and depth 1; in game: a big vein spreads over ticks | 9b-4 |
| A queued break ignores protection or the tool | griefing past a protection mod, free drops | unit: a mod's `on_block_break` cancel stops a queued break, spawn protection stops one; the tool takes damage | 9b-4 |
| A queued break runs in the wrong world, on a changed block, or after death (review 1) | breaks elsewhere, events on air | unit: queue, change world or the block, nothing breaks; death clears the queue | 9b-4 |
| Vein-mined blocks vanish without effects for the breaker (review 1) | looks broken | in game: particles and sound on each | 9b-4 |
| A queued break breaks bedrock, or breaks ore after the pickaxe broke (review 2) | griefing, lost ore | unit: bedrock is skipped in survival; a changed held item skips the rest | 9b-4 |
| A WebAssembly mod's break handler deadlocks on its own queued break (review 2) | hang | unit: a WebAssembly mod queues a break from `on_block_broken` and handles the next break | 9b-4 |
| Started writes are lost (unloaded chunks), stopping loses player changes (review 2) | silent loss | unit: a started write near spawn lands; an item given on stopping is in the saved player | 9b-6 |
| A respawn kit is given on leaving the End (review 1) | free items | unit: `after_death()` is false for an End exit | 9b-5 |
| The respawn event sees the dead player (items given are lost) | lost items | unit and in game: an item given on respawn is in the new inventory | 9b-5 |
| Chat cancel still sends, or a handler's work runs on the network thread | spam, thread rule broken | unit: a cancelled line isn't queued; the handler runs on a packet worker | 9b-5 |
| Server tick writes race a world tick | corrupt chunks | design: the site is outside `tick_worlds_game`; unit: a write from `on_server_tick` lands | 9b-6 |
| Stopping writes miss the final save | lost changes | unit: a write from `on_server_stopping` is in the saved chunk | 9b-6 |
| A respawned or reconnected player's HUD, keys or client code is keyed by the old `Player` | lost HUD lines | check: Weld keys players by profile id (`keys.rs:413`); a unit test respawns with a HUD line | 9b-5 |

### Build order

Two sub-steps, each ending in one in-game test (Sjims, 2026-12-20: six thin stages became two). The bug table's
step column maps onto them: its 9b-2 and 9b-6 rows are 9b-1's, its 9b-3, 9b-4 and 9b-5 rows 9b-2's.

1. **9b-1: the weaver, entity and server events.** The weaver learns trait default methods
   (`syn::TraitItem::Fn` with a body; one without is refused by name; unit tests). Then a spike weaves every 9b
   site, 9b-2's included, with an empty hook (`count = 1`) and builds, before any event is written (review 1: two
   sites in draft 1 couldn't be woven). Then damage (`set_amount`), after-damage and death with `EntityView`;
   server tick, started and stopping; both forms. Example Gems: a ruby in the off hand halves fall damage, a
   death message, a log line on start and stop.
2. **9b-2: player events and vein mining.** Item, block and entity use (`UseVerdict`, the client resync); chat;
   respawn; player tick; `break_block_as_player` and `by_mod`; Example Gems' ruby pickaxe vein-mines ruby ore.
   WIT 0.1.14 finished; the release.

### As built: 9b-1, entity and server events

- **The weaver** hooks trait default methods (`Trait::method`); a method without a default body is refused with
  a hint to hook each type's own. The spike wove all 13 sites, 9b-2's too; "started" became a head on
  `Server::process_player_joins` (the same moment: `before` is refused in `run_game_tick`, which takes `self`).
- **`events_ii`** holds the new events: `on_entity_damage` (a `Verdict`, `set_amount`), `on_entity_damaged`,
  `on_entity_death` (the killing hit's amount, kept from `actually_hurt`), `on_server_tick`, `on_server_started`,
  `on_server_stopping`. `EntityView` gains `main_hand` and `off_hand` (Example Gems needs the off hand);
  `tell(player_id, msg)` sits on the events, not the view, so both forms match.
- **WIT 0.1.14** has `entity-info` and `online-player` records and `damage-event`, `hurt-event` and `server-event`
  resources; a WebAssembly handler's amount and messages are copied back after the call. 9b-2 adds its events to
  the same 0.1.14.
- **Tests**: a cancel takes no health; `set_amount`, with NaN and negatives as 0; `/kill` and the void not asked;
  a death once with its killing hit; a totem save and a removed entity are no death; held items; a source scan
  that fails when SteelMC adds a `hurt_server` override or calls `die` elsewhere. Server events are checked in
  game (they need a running server).

### As built: 9b-2, player events and vein mining

- **Uses** share one type, `UseEvent` (`ItemUseEvent`, `BlockUseEvent` and `EntityUseEvent` are its names), with
  `block()`, `face()`, `state()` and `entity()` set for their kind; WebAssembly mods have one `use-event` and one
  `call-use` list. A handler's world changes, gifts and breaks are held until every mod answered and dropped on a
  `Cancel`; `tell_player` and the HUD go out at once, so a protection mod can say why. A cancel resends the held
  slot, and for a block use keeps a block entity's data (7b's resend after the acknowledgement).
- **Chat** fires only for players' signed lines (`OutgoingChatMessage::Player`); **respawn** reads SteelMC's
  private `RespawnRequestKind` by its `Debug` name rather than widening two private modules.
- **Queued breaks** (`player_breaks.rs`): `break_block_as_player` on break, broken, placed, joined, use, tick and
  respawn contexts, `by_mod()` on break and broken. They run first in the player's tick spot, then
  `on_player_tick`; each is checked again (world, block, item and slot, `may_interact`, bedrock outside Creative);
  64 wait at most per player; leaving drops them. The breaker sees the particles (`break_effect_viewer`).
- **Example Gems**: the ruby pickaxe (an iron pickaxe copy, its texture, recipe, `minecraft:pickaxes` and
  `c:tools/mining_tool` tags as files; the design's `c:tools/pickaxe` isn't a convention tag) mines up to 16
  connected ruby ore.
- **Tests**: a cancel drops another mod's write, gift and break; the use verdicts' results; a queued break runs at
  the next tick with `by_mod`, and is skipped for a changed block, bedrock, another item, a protection cancel, and
  past the cap; a respawn kit only after death; a chat filter; a player hitting a player reads both; and
  `hello_wasm` does the same as WebAssembly (a stacked sea lantern broken from its own break handler, a cancelled
  use's gift dropped, chat, respawn, fall damage).

### Open questions

1. **Entity use is added to the outline**: **decided, yes** (Sjims, 2026-12-20: "the less a dev has to do a
   woven mod the better"; Carry On, leads and saddles need it). In 9b-2.
2. **Breaks from a handler run up to one tick late** (V2): **accepted** (Sjims, 2026-12-20). Vein mining and tree
   felling don't notice (FallingTree does the same); a mod needing the same tick has no way yet.
3. **Damage amounts can be changed** (`set_amount`): **decided, yes** (Sjims, as 1).
4. **Chat text can't be changed** (signed messages); a mod that rewrites chat sends its own system message.
5. **An after-damage event** (`on_entity_damaged`, after `actually_hurt`, Fabric's `AFTER_DAMAGE`):
   **decided, yes** (Sjims, 2026-12-20), in 9b-1.

## 9c. Saved data

**Draft 4** (2026-12-20; reviews 1 to 3 folded in, changes marked "(review N)"). A mod keeps values that outlive a
restart: per player (a ruby count, a home), per world (a dimension's beacons), per server (a waystone list), per
chunk (a claim) and per block (a machine's progress, for blocks without a block entity; 9f's block entities build
on this). Both forms. Kept in the save, removed with the mod (7f).

### What exists today

- **`ModState<T>`** (`weld_api/src/state.rs`): one value per mod, in memory, lost at a restart.
- **When SteelMC saves** (review 1): there is **no periodic save of chunks, players or level data**. Chunks are
  saved when they unload (`chunk/chunk_map/persistence.rs:155`, from `process_unloads` `:127`) and at shutdown
  (`save_all_chunks`, `world/mod.rs:509`); players on leaving (`player_admission.rs:621`), on a domain switch
  (`jobs/domain_switch.rs:87`) and at shutdown (`server/run_loop.rs:123`); `LevelData` at world creation and in
  `cleanup` (`world/mod.rs:398, 494`). Only command data has an autosave (5 minutes,
  `run_loop.rs:370`, hooked by Weld already for `on_server_tick`). A crash loses what a loaded chunk or an online
  player gained since loading: SteelMC's own behaviour, which Weld's data shares.
- **Player saves**: `PersistentPlayerData` (`player/player_data.rs:37`), a fixed wincode struct behind a magic and
  version (`player_data_storage/mod.rs:565`), per **domain** at `<root>/<domain>/players/data/<uuid>`
  (`file_storage.rs:351-356`), written atomically (temp, backup, rename) under a per-path lock released inside
  the write. `GlobalPlayerData` is the cross-domain part. The snapshot is taken by
  `PersistentPlayerData::from_player` (`run_loop.rs:123`, `domain_switch.rs:314`, the disconnect path).
- **Chunks**: `PersistentChunk` (`chunk_saver/format.rs:366`), a fixed wincode struct, zstd, in region files
  (`STLR`, 32×32 chunks) written **in place** (`region_manager.rs:301-327`); the header is written lazily, at
  `release_chunk` and `close_all` (`:587, 668`; `flush_all` is never called outside tests). A chunk being unloaded can be **revived**
  without loading again (`generation_readiness.rs:120-124`). `ChunkStorage::prepare_chunk_save` (`storage/mod.rs:
  560`) runs on the encoding pool inside a `'static` closure. RAM-only worlds (`WorldStorageConfig::RamOnly`,
  `world/mod.rs:379`) and the in-memory player storage have no files.
- **`SavedDataManager`** (`steel-utils/src/saved_data.rs:125`): named files in `<world>/data/`, wincode with a
  magic and version, written atomically (temp and rename, `:286-292`), `None` for RAM-only worlds.
- **Removal** (7f, `removal.rs`, `convert.rs`, `swap.rs`): finds and converts a removed mod's content in saves.
- No SteelMC format has a spare field: wincode structs are positional, so **any field Weld adds makes every save
  unreadable by SteelMC without Weld**, mods or not.

### Options

1. **A field in SteelMC's formats.** Atomic with SteelMC's data. **Rejected**: every save changes format even
   with no mods; SteelMC without Weld can't read it; SteelMC's format changes collide with the weave.
2. **Side files, kept in step with SteelMC's saves** (chosen). SteelMC's files stay byte for byte what SteelMC
   writes; deleting the side files is "Weld was never here". Not one atomic write with SteelMC's (below).
3. **One database per world** (redb). Transactions, no read-modify-write races. **Rejected for now**: a new
   dependency and format for what region-lifetime files (below) also solve; reconsidered if they don't.
4. **Only block entity and entity NBT.** Nothing for players, chunks, the server or plain blocks. **Rejected** as
   the base; 9f's block entities keep their own NBT.

### Chosen design

```rust
// Declared in register (a key may be declared once; 7f knows its owner). serde in both forms.
let rubies = reg.player_data::<u32>("rubies");        // per player, per domain (as SteelMC's player file)
let beacons = reg.world_data::<Vec<Pos>>("beacons");  // per world (dimension)
let stones = reg.server_data::<Vec<Stone>>("stones"); // per server (domain): every world of it
let claim = reg.chunk_data::<Claim>("claim");         // per chunk
let progress = reg.block_data::<u16>("progress");     // per block position, tied to the block there

// Used through a hook's context: the scope comes from it.
rubies.update(&ev.player_data(), |n| *n.get_or_insert(0) += 1);
progress.set(&ctx.world(), ctx.pos(), 40);
let n = rubies.get(&ev.player_data());                // Option<T>
```

- **Values** are `serde_json` bytes under `<mod>:<key>`, the same in both forms (a WebAssembly mod's weld-mod
  does the serde; the WIT carries `list<u8>`). A new field must be `Option` or `#[serde(default)]` to read old
  values (documented). A value that no longer decodes is reported once, reads as unset, and **its bytes are kept
  until the mod sets a new value** (review 1). Files are wincode maps of keys to those bytes behind a Weld magic
  and version.
- **Changes go through 7b's write queue** (review 2): a `set` or `remove` is a queued change, applied in order with
  the hook's block writes once the hook returns; a failing hook drops them, and so does a cancelled use (as its
  world writes). Within the same call a `get` sees the call's own pending changes. So a hook that places a machine
  and sets its progress gets both, in that order. Where no queue is open (before events, loot, chat, `on_drops`, a
  nested call) a change applies at once: there's no world write to order it against (review 3). When applying
  stops early (the mod switched off, the update limit), the call's later data changes go too (documented).
- **Player** (review 2): live entries sit in one map keyed by **(domain, uuid)**; `ev.player_data()` resolves
  through the player's current domain (`player.get_world().domain()`, as SteelMC's own saves do,
  `run_loop.rs:122`). An `async` head hook on `load_domain_player_data` (`file_storage.rs:148`, it has `domain` and
  `uuid`) reads `<domain>/players/data/<uuid>.weld` into the map; one on `save_domain_player_data` (`:62`) writes
  the map's entry for that (domain, uuid) atomically (temp, rename, Weld's own lock, async IO). A domain switch
  needs no copying: each domain's entry is saved under its own key, whatever domain the player is in by then. A
  load **overwrites** the entry from the file (review 3), so a stale entry from a failed join is replaced at the
  next one (a load can't run while that player is online, `player_admission.rs:327-334`). Every (·, uuid) entry
  is dropped by a `before` hook on the leave path's `release_player_admission` (`player_admission.rs:640`, after
  the leave save; a rejoin waits for it). Memory player storage, where neither hook runs: entries are made on first
  use and kept for the server's life, nothing is written.
- **World and server** (review 2): wincode through `SavedDataManager::save_wincode` (async, atomic; `weld.bin` in
  each world's `data/`, and the domain's default world's for server data, as SteelMC's scoreboard does,
  `scoreboard.rs:562`), saved by an `async` head hook on `save_command_data` (`server/mod.rs:923`: the 5-minute
  autosave and shutdown, after the tick trackers are waited). World data is loaded at `World::new` beside
  `ChunkTicketStorage::load` (`world/mod.rs:400`); server data beside `DomainScoreboards::load` (`server/mod.rs:
  829`, and the second constructor's `:215`), where each domain's default world is known (review 3). Every world is
  built at start (`server/mod.rs:800-825`). RAM-only worlds: memory only (`SavedDataManager` gives `None`).
- **Chunk and block, by region** (reviews 1 to 3): Weld keeps one map per **region** (32×32 chunks) per world,
  with the **set** of its chunks in use. An `async` head hook on `ChunkHolder::apply_empty_step`
  (`chunk/chunk_holder.rs:937`, which every chunk goes through, generated or loaded, RAM-only too; it has the
  position, and the world through its context) reads the region's side file `<world>/weld/r.<x>.<z>.weld` the first
  time (once per region, however many chunks load at once) and counts a pending load; a `tail` on it ends the
  pending load when it returns an error (a cancel or a failed load). The chunk joins the set at
  `on_entity_chunk_loaded` (`world/entity_management.rs:348`; it fires again on level changes and revival,
  `generation_readiness.rs:153`, so it's an insert) and leaves it at `on_entity_chunk_unload_finalized` (`:391`,
  after the chunk's own save; a revived chunk never reaches it). A region with an empty set and no pending load is
  written, if changed (temp and rename, a per-region lock, on `spawn_blocking`), and dropped; changed open regions
  are also written on the 5-minute autosave and at shutdown (the `save_command_data` head; the chunk tasks are
  stopped by then, `run_loop.rs:113-130`). A region reopened while its write is pending is served from memory.
  Nothing runs under SteelMC's region lock. A chunk counts as loaded while it is in the set; a `set` for any other
  chunk is refused with one warning per mod. RAM-only worlds: never read or written, kept while the world lives.
- **Per block**: a queued `set` records the key of the block at the position when it **applies** (after the
  call's own `set_block`s). The `set_block` hooks 7b has (`writes.rs`) drop an entry when the block there becomes a
  different block (same block, new state: kept), and a read checks the key too (worldgen and direct chunk writes
  skip the hooks). Pistons don't carry it, as vanilla doesn't carry plain blocks' state. A corrupt chunk that is
  regenerated keeps its chunk entries (documented; block entries fail the key check).
- **Crashes**, both directions: SteelMC writes a chunk in place when it unloads and players when they leave, with
  no periodic save. Weld's side files are written at those moments and on the 5-minute autosave, so a long-open
  region loses at most five minutes, but after a crash a side file may be older **or newer** than the chunk or
  player it belongs to: a claim may cover a chunk that rolled back, a counter may be ahead. The per-block key
  check keeps a value off a different block. Documented.
- **A missing mod's entries are kept**, whichever way the mod went (Sjims, 2026-12-20): written back unchanged, so
  re-adding it finds its data. 7f's removal keeps them too by default: its question gets a third answer, `all`
  ("also delete its saved data"), and `weld_api.toml` gets `remove_mod_data = false` beside `missing_mods` for
  starts nobody answers. A mod that left only data (no blocks or items, so 7f never asks) has its data deleted
  offline by `weld steel world forget <mod>` (the world tools' lock, a backup first). A key no longer declared by
  a present mod is listed by `weld steel world check`.
- **Threads**: player entries under one lock per (domain, uuid); region maps under one lock each, held only to copy
  a value; world and server entries under one lock each. All file IO is async or on `spawn_blocking`, never on a
  world worker or under a SteelMC lock; shutdown awaits it (the command-data save is awaited before
  `world.cleanup`, `run_loop.rs:130-148`).
- **Out of scope**: offline players (an admin command reading another player's data), per-entity data (9i).

### Performance budget

- No mod declares data: no side files, one check per hook site.
- A read or write: a lock, a hash lookup and a serde step (well under a microsecond for small values).
- A region with entries: one file write when SteelMC closes or flushes it.

### Bugs we could cause, and the tests

| Bug | Consequence | Test | Step |
|---|---|---|---|
| A player value is lost at a rejoin or restart | the feature doesn't work | unit: set, save, load, read | 9c-1 |
| A domain switch saves the target domain's entries under the source | data swaps between domains | unit: switch, each domain has its own | 9c-1 |
| A failed join leaves a stale entry (review 3) | wrong data at the next join | unit: load, fail, load: the file's entry | 9c-1 |
| A successful domain switch loses the target's entries (review 3) | data gone | unit: switch, read the target's | 9c-1 |
| Memory player storage loses entries (review 3) | data gone at a rejoin | unit: memory storage, rejoin, read | 9c-1 |
| A `set` where no queue is open is lost (review 3) | silent loss | unit: `set` in a before event applies | 9c-1 |
| An undecodable value is overwritten | silent loss | unit: bad bytes read as unset, kept on save, replaced by a `set` | 9c-1 |
| A missing mod's data is dropped | lost when a mod is off for a while | unit: unknown keys written back unchanged | 9c-1 |
| Two mods declare one key | one overwrites the other | unit: a duplicate key is a registration error | 9c-1 |
| SteelMC's own files change | the way out breaks | unit: no data, no side files, SteelMC's bytes the same | 9c-1 |
| The forms read values differently | lost on a form change | unit: a value written natively reads the same through weld-mod's serde | 9c-1 |
| World or server data isn't saved before a crash | lost since start | unit: the autosave writes it | 9c-1 |
| World or server data isn't loaded at start (review 2) | empty after restart | unit: save, new `World`, read | 9c-1 |
| A hook that fails after `set` keeps the change (review 2) | half-done | unit: panic after `set`: unchanged | 9c-1 |
| A cancelled use keeps a data change (review 2) | half a cancelled action | unit: mod A sets, mod B cancels: unset | 9c-1 |
| A failed domain switch saves source entries under the target (review 2) | data moves domains | unit: the failure path (`domain_switch.rs:314`) | 9c-1 |
| A revived chunk loses its entries | lost data | unit: set, start unloading, revive, read | 9c-2 |
| A region's entries are lost at close | lost data | unit: set, close the region, reopen, read | 9c-2 |
| A value stays on a changed block | data on the wrong block | unit: set, break, place the same block: unset | 9c-2 |
| A write to an unloaded chunk | data nobody loads | unit: refused, one warning | 9c-2 |
| A RAM-only world writes side files | junk files | unit: none written | 9c-2 |
| A long-open region loses its data in a crash (review 2) | lost since load | unit: the autosave writes a changed open region | 9c-2 |
| A region reopened while its write is pending reads the old file (review 2) | lost changes | unit: close, reopen before the write: memory | 9c-2 |
| A queued `set_block` wipes a `set` from the same hook (review 2) | a new machine without progress | unit: place and set in one hook: kept | 9c-2 |
| A generated chunk's region overwrites its side file (review 3) | every entry of the region lost | unit: side file on disk, generate a chunk there, close: entries kept | 9c-2 |
| A level change or revival counts a chunk twice (review 3) | a region never closes | unit: repeated load events, one finalize: closed | 9c-2 |
| A cancelled or failed load pins its region (review 3) | a region never closes | unit: failing load: pending ended | 9c-2 |
| 7f's plain `yes` deletes a mod's data | lost on a re-add | unit: `yes` keeps `<mod>:` entries | 9c-3 |
| `all`, `remove_mod_data` or `forget` leaves entries | junk forever | unit: each drops every `<mod>:` entry, with a backup | 9c-3 |

### Build order

1. **9c-1: player, world and server data**, both forms. Example Gems: a player's mined ruby count, told on joining.
2. **9c-2: chunk and block data** by region. Example Gems: the ruby polisher keeps its progress.
3. **9c-3: removal**: the `all` answer and `remove_mod_data`, `weld steel world forget`, `world check` listing
   undeclared keys and the size of each mod's data.

### Decisions (Sjims, 2026-12-20)

1. A missing mod's data is kept, both when the mod is just taken out and by 7f's `yes`; `all`,
   `remove_mod_data = true` and `weld steel world forget` delete it.
2. Scopes: player (per domain), world, server (per domain), chunk, block. A cross-domain player scope waits for a
   mod that needs it.
3. Values are serde_json.

Status: **ready to build** (draft 4; review 3 judged it ready once its findings were in).

**As built: 9c-1** (`weld_api/src/saved.rs`, WIT 0.1.15). Where it differs from the plan above:
- **API**: `reg.player_data::<T>(key)`, `world_data`, `server_data` give `Copy` handles with `get`, `set`, `update`,
  `remove`. Player values go by the player's id (`ev.player_id()`, so every event and context that names a player
  works, and WebAssembly needs only two functions); world and server values by a hook's world (`ev.world()`). A
  key name may be used once **per scope** (Example Gems counts `rubies_mined` per player and per server).
- **Player hooks**: `async` hooks *before* the `player_data_file` call in `load_domain_player_data` and the
  `write_atomic_player_data` call in `save_domain_player_data` (their arguments hold the domain's player folder;
  `FilePlayerDataStorage` sits in a private module, so a hook can't call its methods). The side file is written
  on `spawn_blocking` (temp, sync, rename; tokio's file handle made Windows refuse the rename). An unreadable side
  file is kept as `<uuid>.weld.bad` and the player starts empty.
- **World and server data are read the first time they're used**, not at `World::new`: one small read, and it
  covers every world without a second hook. Saved by the `save_command_data` head as planned; a failed write is
  retried at the next save.
- 7f's player scan skips Weld's `.weld` files. RAM-only worlds and memory player storage keep values in memory.

**As built: 9c-2** (chunk and block data, `saved.rs`; WIT `declare-place-data` and four `world` methods, a
separate `place-scope` enum so `data-scope` stays the same for 0.1.15 mods). Where it differs:
- **API**: `reg.chunk_data::<T>(key)` and `reg.block_data::<T>(key)`; `get`, `set`, `update`, `remove` take a
  hook's world and a position (any position in the chunk, for chunk data).
- **A chunk is in use** from the `async` head of `ChunkHolder::apply_empty_step` (its region read once, then the
  chunk added to the region's set; a cancelled or failed load still reaches its finalize, so no pending count is
  needed) to `on_entity_chunk_unload_finalized` (a head hook). Both are no-ops until a mod declares chunk or
  block data.
- **Regions are written on the five-minute autosave and at shutdown only** (`save_command_data`), not when
  their last chunk unloads: an unused region stays in memory until then, is written if changed and dropped. So a
  region reopened soon after is still in memory (no "pending write"), a crash loses at most five minutes as for
  open regions, and nothing writes from the chunk tasks. Files: `<world>/weld/r.<x>.<z>.weld` (the world folder
  from `LevelDataManager::path`, widened to the crate), written on `spawn_blocking` one at a time; an empty
  region's file is removed.
- **Block entries** are checked against the block on every read, and dropped by the `set_block` heads when the
  block becomes another one (one atomic check per `set_block` until a block entry exists).

**As built: 9c-3** (removal; `saved.rs`'s offline part, `question.rs`, `world.rs`). Where it differs:
- **The answers**: the removal question offers `all` only when a mod is gone entirely (`missing`); a mod that's
  still installed and only stopped making a block keeps its data whatever the answer. With
  `remove_mod_data = true` the question says the data goes too and offers yes or no. That setting also applies
  when the removed content is nowhere in the world (no question, the names leave the list, the data goes).
- **Deleting** runs after the content swap, offline (before any world loads, under the save's lock): every
  Weld data file of the save (players' `.weld`, each world's `data/weld.bin` and `weld_server.bin`, its
  `weld/r.*.weld`) loses the mod's `<mod>:` entries. The changed files are copied to
  `backups/weld-forgot-<time>/` first, then replaced through a temporary file, or deleted once empty. A failure
  there is logged, not a reason to stop (the content is already gone); running `forget` finishes it, since a
  second run finds what's left. Unreadable files are left as they are and named.
- **`weld steel world forget <saves folder> <mod>`** refuses a mod that's installed. **`world check`** adds a
  "Saved mod data" section: each mod's keys, bytes and places, mods not installed (with the `forget` line), and
  keys an installed mod no longer declares (by key and scope). It doesn't change `check`'s exit code.
- The world tools find world folders under `<domain>/worlds/` only, as `check` does; the start uses the
  configured worlds too.

## 9d. Commands and permissions

**Draft 6** (2026-12-21; self-review and reviews 1 to 4 folded in; status: ready to build once Sjims answers the
open questions, marked "(self-review)", "(review N)"). A mod adds commands (`/gems`, `/claim`, `/home`, a mod's `/<mod> reload` in 9e) with
arguments, tab completion and permissions, and checks permissions anywhere else (may this player claim, vein-mine,
break here). Both forms. Nothing is saved, so the data-lifecycle list is short (below).

### What exists today

- **SteelMC has a public command API made for this** (`command/api.rs`, "Public startup command-registration
  API"): `CommandRegistration::new(id, factory)` with `alias`, `default_access`, `permission`,
  `subcommand_permission` (`:46-86`); `CommandRegistry` with `register` and `declare_permission` (`:88-126`);
  `CommandNode` with `literal`, `argument`, `then`, `executes`, `executes_suspended`, `requires`, `suggests`
  (`:159-245`); `CommandContext` getters (`boolean`, `integer`, `long`, `float`, `double`, `string`, `world`,
  `player`, `players`, `entity`, `entities`, `:310-396`); `CommandSource` (`player`, `entity`, `world`, `server`,
  `position`, `rotation`, `permission_state`, `send_success`, `send_failure`, `:398-460`); argument kinds
  (`boolean`, `integer(min, max)`, `long`, `float`, `double`, `word`, `string`, `greedy_string`, `entity`,
  `entities`, `player`, `players`, `domain`, `world`, `custom`, `:519-637`). No block-position argument in the
  public API (only through `custom`).
- **Where the registry goes in**: `SteelServer::new_with_commands` (`steel/src/lib.rs:88`) takes a
  `CommandRegistry` (`SteelServer::new` passes an empty one, `:82`) and hands it to `Server::new_with_commands`
  (`server/mod.rs:661`), which runs `init_globals()` (`:670`, where Weld's registration runs) and only much later
  builds the dispatcher: `create_registered_dispatcher(command_registry)` (`:845`). The built-ins are registered
  first, then `builder.extend(extension_commands)` (`command/builtins/mod.rs:130`). An error there stops the start
  ("failed to register commands", on the main thread before any player).
- **Names and collisions** (`command/registration/mod.rs:250-312`): a command's root literal must equal its id's
  path (`RootDoesNotMatchId`); the same id twice is an error (`DuplicateCommandId`, `:212`). Two commands
  claiming one root are **not** an error: the first registered (built-ins before extensions) keeps the bare name,
  and every one that collided is also registered as `/<namespace>:<name>`.
- **Permissions** (`permission/`): groups in `config/groups.toml` (`default` for everyone, `op` with `*`,
  `groups.rs:28-44`), per-player overrides and metadata, per-world contexts. A command's permission is derived
  from its id: `<namespace>.command.<path>` (`registration/mod.rs:419-428`); unset means denied unless the
  registration has `default_access` (an explicit deny still wins); `subcommand_permission(path)` adds a grant
  for one literal path (`<ns>.command.<path>.<sub>`), as a **scoped** key (`PermissionExpr::ScopedKey`,
  `permission/set.rs:364-396`): allowing the parent allows the child unless the child is denied more
  specifically, which is how `/perms` and the built-ins work (review 1). A plain rule matches its key exactly,
  or every key under it when it ends in `.*` (`permission/key.rs:77-88`). Outside commands: `Player::has_permission(&PermissionExpr)`
  and `permission_state` (`player/permissions.rs:97-130`, a `parking_lot` lock per player, any thread). Declared
  keys are only used for `/perms` suggestions (`server/mod.rs:602`): a key in `groups.toml` that nothing declares
  is harmless.
- **Where commands run** (`server/run_loop.rs:256-257`, `:430-520`): on the main loop, after the packet close and
  before the world ticks, every world idle: the same moment as 9b's server events. Up to
  `COMMAND_REQUESTS_PER_TICK` (128) per tick. The dispatcher's read lock is held only while parsing
  (`:513-515`); the executor runs after. Console lines, players' commands and `/execute ... run` all go through
  it; SteelMC has no command blocks or functions. **Off the main loop** (review 1): the chat packet handler
  parses for signed arguments (`server/mod.rs:1076-1099`), and the command tree packet evaluates every node's
  requirement (`broadcasting.rs:227`), both under the dispatcher's read lock: requirements must stay pure and
  fast. The dispatcher is never rebuilt after the start, so `/reload` keeps mods' commands.
- **A command's permissions are the initiator's** (`execution/source.rs:190-230`): captured when it starts, kept
  through `/execute as`; the console is allowed everything (review 1).
- **Weld's hook runner**: `ModRef::enter` treats a hook's `Err` as a mod failure (`hooks.rs:1030`): a
  command's own error must not reach it as one (review 1). `enter` returns `None` alike for "inside another
  hook", "switched off", "failed now" and "over budget"; `is_off()` tells them apart. The per-tick limit
  (`tick_limit_ms`, `hooks.rs:780-792`) is a failure when a mod's hooks add up past it in one tick. Release builds
  abort on a panic (`panic = "abort"`, SteelMC's `Cargo.toml:151`; Weld keeps it for woven mods, `wasm.md`
  2026-12-11): a native hook's panic is caught only in dev, test and CI builds; a package's trap always is
  (review 2).
- **Suggestions** (review 2): the public `SuggestionProvider` gets a `CommandParserSource` with world, player and
  group names but **not the asking player**; the internal `brigadier::SuggestionProvider` gets the
  `CommandSource` (through `CommandNodeBuilder::suggests_arc`). They run on the main loop under the dispatcher's
  read lock (`run_loop.rs:481-492, 537-566`), synchronously. `SuggestionsBuilder::suggest` doesn't filter by what
  was typed (`suggestion.rs:280-286`); `suggest_list` does (`execution/suggestions.rs:64`). **The console's tab
  completion runs on the logger's thread** on every keystroke, while worlds tick
  (`steel/src/logger/suggestions.rs:85`) (review 3).
- **Limits on one call** (review 3): `enter_writing` caps a call at `MAX_WRITES` (4096, `writes.rs:31`), over it a
  mod failure; a package's misuse (`state.misuse`) becomes the call's `Err`, a failure (`package.rs:2049`).
- **SteelMC's own tests** assert the exact list of root commands (`builtins/mod.rs:153`, after
  `init_vanilla_registry`, which runs mods' registration) (review 3).
- **Weld today**: no command API. The console question (7f) hooks the console's `dispatch_command` only while a
  question is open. 9b's server events give mods every world at once (`events_ii.rs:230`).

### Options

1. **Hand mods SteelMC's API** (woven mods can already: it's `pub`). No work, but nothing for packages, no Weld
   failure handling (a panicking executor takes the main loop down), and woven mods would tie themselves to
   SteelMC's types. **Rejected** as the API; it's what Weld builds on.
2. **Weld's own builder, built into SteelMC's internal registration at the dispatcher** (chosen). Mods describe a
   tree at registration (data, so packages can too); an `arg` hook on `builder.extend(...)` inside
   `create_registered_dispatcher` (`command/builtins/mod.rs:130`; the argument is the internal
   `CommandDispatcherBuilder<CommandSource>`) registers every mod's command with SteelMC's internal
   `CommandRegistration` and `CommandNodeBuilder`. The internal types give suggestions the asking player and take
   `Arc`s (no leaks); the public API gains nothing, since Weld lives in the crate. The function also runs for
   SteelMC's test servers and `create_dispatcher` tests, so tests run the real path (reviews 1 and 2). Executors run through Weld's hook runner
   (time budget, `on_mod_failure`, a switched-off mod).
3. **Weld's own parser on chat commands** (a `head` hook on dispatch). Full control, but no client-side tree (no
   tab completion, red text on every mod command), and `/execute ... run` wouldn't reach it. **Rejected.**

### Chosen design

```rust
// Native form (weld_api / weld-mod): a tree, described at registration.
pub fn register(reg: &mut Registrar) {
    let mined = reg.player_data::<u32>("rubies_mined");
    reg.command("gems")                         // /gems; permission example_gems.command.gems
        .everyone()                             // allowed unless a group denies it (default: ops and groups given it)
        .alias("rubies")
        .executes(move |cmd| {
            let n = cmd.player_id().and_then(|id| mined.get(&id)).unwrap_or(0);   // cmd: &CommandEvent
            cmd.reply(&format!("You've mined {n} rubies."));
            Ok(n as i32)                        // the result /execute store sees
        })
        .then(literal("reset").needs_permission()          // example_gems.command.gems.reset (scoped)
            .then(argument("player", Arg::player()).executes(move |cmd| {
                let who = cmd.player("player")?;            // OnlinePlayer; an error replies in red
                mined.remove(&who.id);
                cmd.reply(&format!("Reset {}'s rubies.", who.name));
                Ok(1)
            })))
        .register();
    let vein = reg.permission("vein_mine").everyone();     // example_gems.vein_mine; unset: allowed
    // ...in an event with a player:  if ev.allowed(&vein) { ... }
}
```

- **The builder** stores a plain tree (`CommandSpec { name, everyone, aliases, root: NodeSpec }`, `NodeSpec {
  kind: Literal(name) | Argument(name, Arg), executes: Option<Hook>, needs_permission, suggest: Vec<String>,
  children }`). `reg.command(name)` checks the name (it's always a permission segment, `<mod>.command.<name>`:
  lowercase `a-z0-9_-`, `key.rs:141`) and every literal under a `needs_permission`, and refuses a second command of
  the same name, or an alias equal to another of the mod's names (registration errors, listed with the rest).
  `needs_permission` goes on any literal: its path is the literals from the root, skipping arguments (SteelMC's
  `literal_path_match_count` steps through them, `builder.rs:215-235`); refused on an argument node, and when two
  of the command's literals give the same path (SteelMC's `AmbiguousSubcommandPermissionPath`). The id is
  `<mod>:<name>`; `.alias(name)` adds a root (aliases collide like names) (reviews 1 and 2).
- **Arguments** (v1): `Arg::bool()`, `int(min, max)`, `double(min, max)`, `word()`, `text()` (quoted or one
  word), `rest()` (greedy, the rest of the line), `player()`, `players()`, `world()`. `.suggest(["a", "b"])` on an
  argument gives fixed completions; `.suggest_with(|s| ...)` gives them from code (your homes, warps), with a
  `SuggestContext` (the asking player's id, what's typed so far, the arguments before it), run through the hook
  runner on the main loop. A mod returns every candidate: Weld filters by what's typed (`suggest_list`). A
  switched-off mod's `suggest_with` returns nothing without being called (reviews 1 and 2). `.optional()` on the
  last argument of a path builds both paths (`/hello` and `/hello <name>`) for one executor, which reads it with
  `cmd.opt_string("name")` (review 2); refused when the argument has children or its parent has its own
  executor; a plain `string("name")` on it when it's absent is an `Err` naming it (review 3).
- **Every argument kind SteelMC has, in 9d-1** (Sjims, 2026-12-21: step 9 adds all it can, not what the first mods
  need). Building on the internal API gives SteelMC's own crate-internal parsers (`execution/argument.rs:190-412`),
  so each comes with vanilla's parsing, client highlighting and suggestions; Weld only maps the parsed value to a
  Weld type, read with a getter (and an `opt_` one):
  - numbers and text: `boolean`, `integer`/`long`/`float`/`double` (with bounds), `word`, `string`,
    `greedy_string`, `message` (with selectors resolved), `int_range` (`(Option<i32>, Option<i32>)`), `time`
    (ticks);
  - places: `block_pos` (a `Pos`, relative `~` and local `^` resolved from the source), `vec3`, `vec2`,
    `rotation`, `swizzle`, `heightmap`, `entity_anchor`, `world`, `domain`;
  - things: `entity`, `entities`, `player`, `players`, `game_profile` (name and id, offline players too),
    `score_holder(s)` and `objective` (as names), `summonable_entity`, `entity_tag`;
  - blocks and items: `block_state` (block id and properties, the shape Weld's `State` takes),
    `block_predicate` (a value with `matches(world, pos)`), `item_stack` (item id, count, components as SNBT),
    `item_predicate` (a value with `matches(held)`), `component`, `compound_tag` and `nbt_path` (SNBT text);
  - registry ids: `biome_or_tag`, `structure_or_tag_key`, `enchantment`, `mob_effect`, `damage_type`, `sound`,
    `advancement`, `world_clock`, `timeline`, `time_marker`, `storage_key`, `game_mode`, `swing_animation`
    (each a `namespace:path` string, or an enum where the set is fixed).
  - Not offered: the permission kinds (`permission_rule` and the rest), which belong to SteelMC's `/perms`.
  - Packages: one `arg-kind` variant in WIT, and a getter per value shape (`get-pos`, `get-vec3`, `get-id`,
    `get-block-state`, `get-item-stack`, `get-snbt`, `get-range`, `get-profile`, plus the existing ones); the two
    predicates become resources with `matches`.
- **Building** (the `arg` hook, on the start task's thread, before any player; rebuilt from the stored specs on
  each call): each spec becomes an internal `CommandRegistration` (`default_access` from `everyone`; each `needs_permission` literal
  path becomes `subcommand_permission(path)`, which declares its key, sets the client tree's restricted flag and
  SteelMC's traversal rules). An `arg` hook can't return an error: a registration error is kept and the `tail`
  hook puts it in the function's `&mut Result` (`CommandRegistrationError` is in the crate), so the start stops
  with it as today. The `tail` hook takes (clears) the stored error on every call, so a failed test build can't
  leave one for the next (review 4). Every variant names the command's id (`<mod>:<name>`) except `InvalidGraph`, which Weld
  prefixes with the mods that registered commands (reviews 1 and 3; no scratch build needed).
- **Tests** (reviews 2 and 3): under `cfg(test)` the hook adds only the specs a test set through a thread-local
  override, and **nothing when none is set** (not the global list), so SteelMC's own tests (the exact root list)
  see no mod commands. Tests that use it run on a current-thread runtime.
- **Running**: SteelMC calls the executor on the main loop with every world idle. Weld's wrapper runs the mod's
  hook through the hook runner (`enter_writing`, `on_mod_failure`). **The command's own result is the hook's
  value**: `Ok(Ok(n))` succeeds, `Ok(Err(e))` (a mistyped player name, `fail`; `CommandSyntaxError::dynamic`,
  `error.rs:242`) is a red reply and nothing more;
  the changes it made before failing are kept, as in vanilla (a command that fails partway keeps what it did)
  (reviews 1 and 2). A package's trap, and a native panic in dev, test and CI builds, is a failure: it replies
  "The command failed (example_gems)." in red and is handled like any failing hook; in release a native panic
  aborts the server, as for every woven hook (review 2). The wrapper checks `is_off()` before the call (the
  existing switched-off line, returned as an `Err`, so `/execute store` sees a failure) and after (the failure
  line). Called from inside another mod's hook (a woven mod dispatching a command), it replies that a mod's
  command can't run there. A switched-off mod's commands stay in the tree (tab completion still offers them).
  Inside an `/execute` fork an error is silent, as in vanilla (`source.rs:573-576`). **Too many changes** in one
  command (over `MAX_WRITES`) are dropped with a red reply ("too many changes in one command"), not a failure;
  big work goes through `on_server_tick` (review 3). Changes apply at once, as in server events
  (loaded chunks only); the saved-data queue is the same as there (`events_ii.rs:519`'s `after` runner).
- **Time** (reviews 2 and 3): **executors** don't add to the per-tick total (`/execute as @e run` runs one per
  entity in one tick, and an admin's big command mustn't fail the mod); each call has its own limit,
  `tick_limit_ms` (a package is stopped at it, by its epoch deadline, `package.rs:2007`; a native mod is judged
  after it returns, a failure over it), and over `tick_budget_ms` a warning, with its own line (the per-call path
  does only these two checks, not the "over budget N ticks in a row" rule, which would count every slow command
  as a first; review 4). **Suggestion hooks**: the package's deadline stays `tick_limit_ms` (a trap there is a
  real failure); `tick_budget_ms` per call is **judged after the call returns** (over it: that call's suggestions
  are dropped, a warning once a minute); and a per-tick total of `tick_budget_ms` across the mod's suggestion
  calls is a **check before each call** (over it: the hook isn't called this tick). So tab spam can't stall the
  loop or switch a mod off (review 4). The console's completions don't call `suggest_with` hooks (they'd run on the logger's thread while
  worlds tick): fixed suggestions only (review 3). A command that does a lot (a large fill) spreads its work
  over ticks (`on_server_tick`) for now; SteelMC's `executes_suspended` is the later way (self-review).
- **`CommandEvent`** is a server event with arguments (review 1): what `ServerEvent` has (`world(dimension)`,
  `players()`, `tell(player_id, text)`), plus the source: `player_id()`, `player_name()` (`None` for the console or
  a non-player `/execute as`), `world()` (the source's world, a `World` handle), `pos()`; the arguments by name
  (`int`, `double`, `bool`, `string`, `player`, `players`, `world`, and `opt_*` for an optional one; a wrong name is a mod bug: a red
  reply and one error in the log naming it, not a failure); `reply(text)` (to the sender; the console gets a log
  line), `reply_admins(text)` (vanilla's "[Admin: ...]" broadcast too), `fail(text)` (an `Err`, red),
  `allowed(&perm)` through **`CommandSource::permission_state`** (the initiator's, as above). The executor
  returns `Result<i32, CommandError>` (`?` on the getters).
- **Permissions elsewhere**: `reg.permission(name)` declares `<mod>.<name>` (each dot-separated part checked as a
  `PermissionSegment`; a name may not start with `command.`, which the commands' keys use) and returns a `Permission`; `.everyone()` makes unset mean allowed,
  as on commands (review 1). The player-carrying events and contexts gain `allowed(&perm) -> bool` (`Allow` →
  true, `Deny` → false, unset → the permission's default), through `Player::permission_state` in the player's
  world. Docs for admins: subcommand keys are scoped, so allowing `example_gems.command.gems` for `default` (to
  let everyone use `/gems`) allows `/gems reset` too; `.everyone()` in the mod is the way to open only the root
  (review 3).
- **Collisions**: the first mod in load order keeps the bare name; vanilla's commands always win; every
  colliding one, the winner too, is also `/<mod>:<name>` (SteelMC's rule; an alias collides too, but only
  `<mod>:<name>` is added). Weld warns once per lost root, from a `tail` hook on the same
  `create_registered_dispatcher` (its `&mut Result<RegisteredCommandDispatcher, _>`). Who won needs the roots
  claimed before Weld's. A `before` hook can't reach `extend`'s receiver (it gets the function's `self`, and this
  is a free function), so the `tail` hook builds the dispatcher once more with a thread-local "no mods" flag set
  (the `arg` hook adds nothing, the `tail` hook returns at once; a drop guard clears the flag; skipped when the
  Result is already an error) and reads that one's roots: about a millisecond, once at start (self-review of
  review 3, review 4). The rebuild passes an empty registry, so a non-Weld extension's roots (none today:
  `SteelServer::new` passes an empty one) aren't seen. Then: a root claimed before Weld was lost to vanilla; else one an earlier mod
  in load order claims was lost to that mod (reviews 1 to 3; `Server::command_dispatcher` is a private field,
  `server/mod.rs:525`).
- **WebAssembly** (WIT 0.1.16): the registrar gains a `command-builder` resource with `constructor(name)` (as
  `block-builder` has), `node(parent: u32, kind: node-kind) -> u32` (0 is the root; `node-kind` is
  `literal(string)` or `argument(tuple<string, arg-kind>)`), `executes(node, hook: u32)`, `needs-permission(node)`,
  `optional(node)`, `suggest(node, list<string>)`, `suggest-with(node, hook: u32)`, `alias(name)`, `everyone()`,
  `register()`; and `declare-permission(name, everyone: bool)`. The guest exports `call-command(hook, cmd:
  borrow<command-event>) -> result<s32, string>` (an `err` is the red reply, like `Ok(Err)` natively; a trap is
  the failure) and `call-suggest(hook, ctx: borrow<suggest-context>) -> list<string>`. Both resources are owned
  copies, as every call resource is (`ServerCall`, `LootCall`): **the host resolves the node path's arguments
  before the call** (each wrapper knows its path, so which arguments exist and their kinds), so a bad player name
  is a red reply before the guest runs; natively the same check happens at the getter, with the same reply (the
  forms answer alike for a mod that reads its arguments first, which is what the test compares; one that replies
  first and reads after answers differently, documented). Replies and `tell`s are buffered and sent after the
  call, as `tells` are today; a trap drops them with the rest (and they count toward `MAX_SENDS`, checked when
  building). The getters return `result<option<T>, string>`: `ok(none)` for an absent optional argument,
  `err` for a wrong name or kind (one log line, **not** pushed as misuse, which would be a failure), so
  `weld-mod` gives the native red reply for it (reviews 3 and 4). `command-event` has the getters above (`opt-int(name) -> result<option<s32>, string>` and so on) and the
  server event's; `suggest-context` has `player-id`, `typed` and the earlier arguments (review 2). `allowed(name: string)`
  joins the contexts that have a player, taking the permission's short name (as declared; an undeclared one is
  `false` and one log line); `declare-permission` returns nothing (review 3). `weld-mod` wraps it in the native builder's shape, so one source builds both ways.

### Execution context, failures

| Where | Thread, locks | A failure |
|---|---|---|
| Registration (`reg.command`) | main, registration window | a registration error, listed with the rest; the start stops |
| Building (the `arg` and `tail` hooks) | main, before any world ticks or player joins | SteelMC's error, naming the mod; the start stops (nothing to lose) |
| An executor | main loop, every world idle, no SteelMC lock | its `Err`: a red reply only. A trap (or a native panic outside release): red reply, then `on_mod_failure` (stop saves and stops cleanly, from the main loop). A native panic in release: the process aborts, as for every woven hook |
| A `suggest_with` hook | main loop, under the dispatcher's read lock (never written after the start) | nothing suggested; a trap or panic as above |
| SteelMC's requirements (`everyone`, subcommand keys) | main loop, and the packet handler and tree packet under the dispatcher's read lock | none: SteelMC's own checks, no mod code (review 1) |
| `allowed` | any thread; the player's permission lock, briefly | none (a read) |

### Data lifecycle

Commands and permissions aren't saved by Weld. An admin's `groups.toml` rules naming a removed mod's
permissions stay, harmless (SteelMC only uses declared keys for suggestions). A command a mod drops simply
disappears from the tree.

### Performance budget

- No mod adds a command: the `arg` and `tail` hooks are one call each at start (plus the attribution rebuild
  when a mod adds one: about a millisecond).
- A command: SteelMC's parse plus one hook call. `allowed`: one lock and a lookup, as SteelMC's own checks.

### Bugs we could cause, and the tests

| Bug | Consequence | Test | Step |
|---|---|---|---|
| A mod's command isn't in the tree | no completion, "unknown command" | unit: build with a mod's spec, parse `/gems` | 9d-1 |
| A `needs_permission` path runs without it | a player resets others' data | unit: source without the key: refused; with it: runs; the parent allowed: runs (scoped); the child denied: refused | 9d-1 |
| A command's `Err` counts as a mod failure (review 1) | a typo stops the server | unit: `fail` and a bad player name: red reply, the mod still on | 9d-1 |
| `allowed` in a command reads the target, not the initiator (review 1) | `/execute as` borrows rights | unit: `/execute as` another player: the initiator's state | 9d-1 |
| Console and non-player sources break a command (review 1) | a crash or a wrong reply | unit: from the console and `/execute as` an entity: `player_id` is `None`, replies reach the log | 9d-1 |
| A collision with vanilla goes unnoticed (review 1) | a mod's `/list` is only `/<mod>:list` | unit: the warning names vanilla | 9d-1 |
| `everyone` ignores an explicit deny | a server can't take it away | unit: a group denies the key: refused | 9d-1 |
| Mod commands appear in SteelMC's own tests (review 3) | `weld steel check` fails | no override: no mod commands; the exact-root-list test passes woven | 9d-1 |
| A registration error is lost in the `arg` hook (review 3) | a mod's command silently missing | unit: an invalid spec stops the build with an error naming it | 9d-1 |
| Tab spam stalls the main loop (review 3) | lag | unit: suggestion calls over the per-tick total are skipped | 9d-1 |
| A command over the change cap fails the mod (review 3) | an admin command stops the server | unit: 5000 changes: red reply, nothing applied, the mod on | 9d-1 |
| A failing executor takes the main loop down | the server crashes | unit (tests unwind; release aborts on a native panic, as every woven hook): a panic replies in red, `on_mod_failure` runs; a package's trap the same | 9d-1 |
| `/execute as @e run` fails the mod on time (review 2) | an admin command stops the server | unit: many calls in one tick: no failure; one call over the limit: a failure | 9d-1 |
| Suggestions miss who's asking (review 2) | `/home` can't list your homes | unit: `suggest_with` sees the player; output filtered by what's typed | 9d-1 |
| Mod specs leak between tests (review 2) | flaky collision tests | the thread-local override; SteelMC's own tests unchanged | 9d-1 |
| A switched-off mod's command still runs | a broken mod keeps acting | unit: switched off: the reply says so, the hook isn't called | 9d-1 |
| Two mods' `/home` | one is unreachable | unit: both reachable, `/<mod>:home` | 9d-1 |
| An argument read by the wrong name | a confusing panic | unit: an error naming the argument | 9d-1 |
| The forms parse arguments differently | a mod behaves differently as a package | unit: the same command, both forms, same results | 9d-1 |
| `allowed` reads the wrong world's rules | per-world rules ignored | unit: a world-context deny | 9d-2 |
| A command's changes are dropped or half-applied | lost work | unit: a command that sets a block and data; one that sets a block, then `fail`s: the block stays (vanilla) | 9d-1 |

### Build order

1. **9d-1: commands**, both forms (WIT 0.1.16). Example Gems: `/gems` (your ruby count and the server's) and
   `/gems reset <player>` (needs its permission). `hello_wasm`: `/hello [name]` (an optional argument) with
   suggestions from code.
2. **9d-2: permissions elsewhere**: `reg.permission`, `allowed` in events, both forms. Example Gems: the ruby
   pickaxe vein-mines only with `example_gems.vein_mine` (allowed unless denied).

### As built: 9d-1, commands

- **SteelMC's own registration**: each mod command becomes a `CommandRegistration` (id `<mod>:<name>`, its aliases,
  `default_access` for `.everyone()`, a `subcommand_permission` per `needs_permission` literal), added by an `arg`
  hook on `create_registered_dispatcher`'s `extend`. A `tail` hook on the same function returns a stored
  registration error (an `arg` hook can't), and builds the tree again without mods to see who lost a name: the
  warning names vanilla or the earlier mod. `/<mod>:<name>` exists only when the bare name is taken (SteelMC's rule).
- **Every argument kind** but the permission ones, resolved before the hook (a bad player name or position is
  SteelMC's own red reply, and the hook isn't called), so both forms behave the same. `profiles` resolves online
  players with their id and others by name only (SteelMC's lookup is async).
- **Timing**: a command call is judged alone (`PerCall`: over the limit fails, over the budget warns at most once a
  minute), so `/execute as @e run` doesn't add up; suggestions share a per-tick budget, skipped past it, and a slow
  answer is dropped. Too many changes (over 4096) are the command's red reply, nothing applied, the mod on.
- **`SuggestContext`** has the player's id and name, `input` (the whole line so far, so the earlier arguments are
  in it) and `typed`; not parsed earlier arguments, as the design said. Never run for the console.
- **WIT 0.1.16**: `command-builder` sends the tree as numbered nodes (`node(parent, kind)`, then flags on the
  node); `command-event` has the getters as `result<option<T>, string>`; `block-test` and `item-test` resources;
  `call-command` and `call-suggest` exports.
- **Tests**: 11 in `commands.rs` on SteelMC's test server (in the tree, aliases, ops only, `everyone` and a deny,
  a path's own key and the command's, a red reply, `/execute as`, the console, the change cap, a panic and a
  switched-off mod, suggestions, two mods' `/home`, collisions, a bad spec and a build error), 2 timing ones in
  `hooks.rs`, and `hello_wasm`'s `/hello` through its instance.

### As built: 9d-2, permissions elsewhere

- **`reg.permission(name)`** returns a `Permission` (a small `Copy` value) in both forms; `.everyone()` sets its
  default. `allowed(&perm)` is on every hook context that has a player, commands and suggestions included, and
  **`perm.allows(player_id)`** asks about any other player (an attacker, one of `players()`), offline ones too.
- **Asked by id in packages**: WIT 0.1.16 has one `player-allowed(player-id, name)` instead of a method per
  context, and `allowed` on `command-event` only (the initiator's rights). Both answer `none` when nothing sets it
  and the guest applies the default, so `declare-permission` takes only the name. `use-context` and `menu-context`
  gained `player-id`, in both forms.
- A player not in a world (leaving, or offline) is answered from the server's groups and rules, outside any world.
- Declared permissions are added to the dispatcher's list, so `/perms` suggests them.
- **Tests**: the default, ops, a deny, a `.*` grant, a deny in this world and in another, `/execute as`, the
  console; each in a command, by an event's player and by id; bad and repeated names; `hello_wasm`'s
  `/hello loud` as a package.

### Open questions

1. ✅ Answered (Sjims, 2026-12-21): ops only. A command's default: **ops only** unless the mod says `.everyone()` (SteelMC's own default, and vanilla's for
   most commands) or everyone unless the mod says otherwise? Recommended: ops only; mods opt in with one call.
2. ~~Position, item and block arguments now or later~~: answered (Sjims, 2026-12-21): every kind, in 9d-1.

## 7. Cross-cutting, for every sub-step

- **Both forms, always**: each call in `weld_api` and in WIT (a patch version per sub-step), `weld-mod` wrapping it.
- **Weld Client**: anything new a vanilla client can't show (an entity type, a sound, a particle, a biome's colours)
  goes in the bundle, with a look-alike for vanilla clients where one exists (8's rule). A bundle format per
  sub-step that changes it.
- **Saving and removal**: everything a mod adds that a save keeps (saved data, block entities, entities, biomes)
  goes in the content list, and removal (7f) learns to take it out. Each sub-step's design has its
  data-lifecycle list (add, rename, remove, inside containers).
- **Data files are data**: read strictly, with errors naming the mod and the file; a file that fails stops the
  server at start (as a bad layout does), never at play.
- **Threads**: hooks run where the game runs them today (the world's tick); nothing a mod does runs on the
  network thread.

## 8. Open questions

1. **Data files at runtime or at build?** SteelMC compiles vanilla's data at build time. Reading mods' JSON at
   start (serde into SteelMC's types) keeps WebAssembly mods build-free but needs a reader per format; feeding it
   into SteelMC's build generator reuses upstream's code but needs a rebuild. Decided in 9a's design; the
   **Decided (9a's design): at start** for tags, recipes and loot; the build stays for noise and biome placement
   (9j).
2. **The order** (§6): **confirmed by Sjims** (2026-12-20).
3. **Which example content**: Example Gems grows (one mod showing everything), or a second example mod per family.
4. **The top-100 list is from knowledge**: the review checks a sample of mods' source for what they really use.

## Decision log

| Date | Decision | Why |
|---|---|---|
| 2026-12-20 | 9a reads data files at start into SteelMC's types (tags, recipes) and Weld's `Loot` (block loot); WIT 0.1.13 is a version bump with no new functions | build-free for packages; files are read on the host, so guests need no new types; the bump dates packages (review rounds 1–2) |
| 2026-12-20 | 9b: damage and death through the weaver learning trait defaults (D1); breaks from handlers queued to the player's tick (V2); `Cancel` plus `Handled` for uses; chat and server tick at `head`s of `queue_player_chat` and `tick_command_data_autosave`; `/kill` and the void not asked; `set_amount` (review 1) | one site for every entity; no reentrancy in `destroy_block`; the draft's sites couldn't be woven (by-value `self`, a receiver with a call) |
| 2026-12-20 | Finish line: the top 100 Fabric mods needing the server, minus engine changes and Java libraries | Sjims's "every kind of mod" made measurable; engine changes are woven or step 10, Java libraries Phase 4 |
| 2026-12-22 | 9e: settings are declared in code (C3), not in a `config.toml`; that stays for woven mods without the API | one source for both forms, checked and shown by Weld |
| 2026-12-22 | 9e: a mistake in a settings file stops the start (B1), listing all | a server never runs on values nobody chose |
| 2026-12-22 | 9e: `/weld config` for every mod and `/reload` for edited files; a package keeps its own copy of a value (W2) | no mod writes a reload command, and `get` costs the same in both forms |
| 2026-12-22 | 9e: message channels starting with `weld:` are reserved | synced settings use `weld:settings` |
| 2026-12-22 | 9f: a block keeps what its screen shows (D2), in one block entity type for all of them, `weld:block` (T2) | a slot is described once; a rename or a removal has no second name to follow |
| 2026-12-22 | 9f: locks are taken containers first, then the mod; everything else a hook asked for happens after both are let go | players' packets run at once, so any other order can wait forever |
