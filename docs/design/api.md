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
| 9e | **Config**: a mod's settings file, checked, reloaded, synced to Weld Client | every mod | ruby sense radius as a setting |
| 9f | **Block entities**: a block that holds items and data, ticks, has a screen (8c's screens on top) | Supplementaries, storage mods, Farmer's Delight | the polisher as a block entity (its items stay when closed) |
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
  `loot-node` as it is. A `loot-node-v2` (for guests that build the new kinds in code) waits until a mod needs it.
- Predicate files (`"condition": "minecraft:tool/can_silk_touch"`): vanilla's `predicate/` files are embedded and
  read the same way; a mod's own `data/<mod>/predicate/` files too.
- `copy_components` (71 uses: banners, beds, shulker boxes, beehives) and the `dynamic` entry need block entities:
  refused until 9f, by name. Other conditions are refused by name; each later sub-step that needs one adds it.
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
  (2), `dynamic` (1); all refused by name, for 9f.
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
| 2026-12-20 | Finish line: the top 100 Fabric mods needing the server, minus engine changes and Java libraries | Sjims's "every kind of mod" made measurable; engine changes are woven or step 10, Java libraries Phase 4 |
