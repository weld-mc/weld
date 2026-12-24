# 9j. Biomes and dimensions

**Draft 3** (2026-12-24; two review rounds folded in, see the end), written during the holiday; the choices marked *(Claude's)* are easy to change later and wait for
Sjims's look. A mod can add a biome to the world (what it looks like, what grows and lives there, what the ground is made of),
and a whole dimension with a portal to it. Both forms, one source. Built after 9i. Its place in the outline: `api.md` §6.

Facts about SteelMC are from `steel-work` (upstream `b28464f2a`, woven), `steel-core/src` unless said; Weld's own files are in
`mods/steel/weld_api/src`. "The game" is Minecraft 26.3's own classes and data, read with `javap` and from its jar.

### What exists today

**Biomes**
- **The registry** (`steel-registry/src/biome.rs:14`, `:295`): open until the freeze, `'static` entries: weather, colours, sounds, music,
  what spawns at world creation, carvers (caves), features per step. The number is a `u16`.
- **Which biome is where** (`steel-worldgen/src/biomes/biome_source.rs`): six climate numbers per 4×4×4 blocks, and the nearest of 7,594
  points in a tree (overworld), of 5 (Nether), by distance and noise (End), or one biome everywhere. The lists are **made when SteelMC is
  built** and live in a `LazyLock`. Asked 1,536 times for an overworld chunk, through `ChunkBiomeSampler::sample(x, y, z)`.
- **Under the ground** the same tree answers with one more number, depth: 0 at the surface, 1 at 128 blocks below. Cave biomes hold
  0.2 to 0.9, the deep dark 1.1; elsewhere the surface's biome goes all the way down.
- **What a source can give** (`possible_biome_refs`, `possible_biomes`) is asked for once per world, by: the order of features, which
  structures the world has, whether all biomes have the same caves, and two special surfaces (`worldgen/generator/vanilla.rs:255-264`).
- **The surface** (grass on dirt, sand, snow blocks) is a rule compiled per dimension that asks "is the biome one of these", by
  number. A biome it doesn't know gets the plain result: grass on dirt. The numbers come through `SurfaceQuartBiomes::biome_at`
  (`surface_biomes.rs`), and where a cave opens the ground, through `CarvingContext::top_material` (`worldgen/carver/mod.rs:471`).
- **Saved by name** (`chunk_saver/format.rs:374`). A chunk with an unknown biome is an error (`storage/chunk.rs:748`).
- **To players**: the whole registry is sent at joining, every entry with its data (`server/registry_cache.rs:52`), so a new biome needs no Weld
  Client part. **But the game reads the sky's colour, fog and music from `attributes`, and SteelMC writes them under `effects`**, where
  the game looks only for water, grass and leaf colours. So on SteelMC all biomes have the dimension's sky and fog.

**Dimensions**
- **Worlds are listed in `worlds.toml`** (`config.rs:207`): *domains* (separate groups of worlds with their own players' data), each
  with worlds that have a name, a generator, a seed. A world's key is `<domain>:<name>`; a name can't have `/` (`:743`).
- **Generators** are a table of names (`worldgen/generator/registry.rs:91`), private `register`. The generator says the dimension type.
  `VanillaGenerator<N>` is generic over the **landscape**, compiled from vanilla's noise files: overworld, Nether, End; then flat and empty.
- **The dimension type** (`dimension_type.rs:69`): a registry like the others, sent whole. Its light, sky, height, beds.
  SteelMC sends `fixed_time`; the game reads `has_fixed_time`.
- **Portals**: `PortalShape` takes a config with frame and portal block (`portal/portal_shape.rs:46`). What happens in a portal is an
  enum of three (`portal/mod.rs:38`). Making a portal on the other side and finding one use obsidian and the Nether portal's own point
  of interest, written into the functions (`world/portals.rs`).
- **Moving**: `world.queue_world_change(entity, WorldChangeRequest::Computed(TeleportTransition))` works for any entity and any two worlds of
  a domain; the change happens between ticks (`server/world_changes.rs:15`). A player whose saved world is missing appears at the spawn,
  with a warning (`server/player_lifecycle.rs:238`).
- **The seed**: none in `worlds.toml` means a random one at every start; a world's first is kept in its `level.toml` and wins from then on
  (`server/mod.rs:749`).
- **The order at start**: `validate_and_resolve` (an unknown generator is an error there, before Weld's question about removed mods),
  `resolve_worlds` (Weld's start check), then each world is made from the resolved list.
- **Time**: `fixed_time` makes it neither bright nor dark outside (`world/weather.rs:283`); the light itself comes from the dimension's
  clock and timelines (`world/environment.rs`).

### Options

**Putting a biome into the world**

| | How | For | Against |
|---|---|---|---|
| P1 | More points in the climate tree, as Fabric's Nether call does | the way of the format | the tree is laid out anew: ties between vanilla's own biomes fall differently; vanilla covers every climate already, so a new point wins only by standing on another's place |
| P2 | Regions that each have a whole list of points (TerraBlender) | mods don't fight over climates | each mod writes a whole overworld; half the world is then without other mods |
| **P3** | **Instead of a biome, in a share of its places** (Biolith's way): `.instead_of("minecraft:dark_forest", 0.3)` | one line; everything else stays exactly as vanilla; mods add up | no climate of its own |

**Chosen: P3.** After SteelMC has chosen a vanilla biome, Weld looks whether a mod wants a share of it. P2's climates could come later
as a condition on top (question 1).

**Describing a biome**

| | How | For | Against |
|---|---|---|---|
| D1 | Vanilla's JSON (`data/<mod>/worldgen/biome/<name>.json`) | Fabric mods have it | 150 lines for a new sky colour; a missing ore is easy to miss |
| **D2** | **"Like" a vanilla biome, and what differs** | three lines for a good biome; new vanilla ores come along | |

**Chosen: both.** The vanilla biome is the base, the calls change it, and a file of the biome's name, when there is one, wins over both
(as 9h's files do), field by field: what the file doesn't say stays.

**A new landscape**

| | How | For | Against |
|---|---|---|---|
| **L1** | **One of the landscapes SteelMC has**, with own biomes, blocks, seed and sky | works today, in both forms, at full speed | no floating islands with one's own shapes |
| L2 | A mod's noise files through SteelMC's own build | Tectonic, Terralith, any shape; full speed | a server build, so not for packages alone; the build makes three fixed dimensions |
| L3 | A mod's code makes the chunk's blocks | everything | per chunk a call with 98,304 blocks |

**Chosen: L1**, with the overworld, Nether and End. Flat and empty worlds take no biomes in SteelMC; they come when a mod needs them. **L2 is a step of its own, after 9l** *(Claude's)*: it changes SteelMC's build
scripts, and touches nothing designed here. L3 with it, if a mod needs it.

### Chosen design: what a modder writes

```rust
reg.biome("ruby_caves")
    .copy_of("minecraft:dripstone_caves")          // what isn't said is as there
    .in_caves(0.15)                                // under this share of the land
    .generate("ruby_cluster", Step::UndergroundDecoration)
    .replaces("minecraft:stone", "minecraft:tuff")
    .fog(0x3a0a18).water(0xc0304a).music("ruby_hum")
    .register();

reg.biome("ruby_grove")
    .copy_of("minecraft:birch_forest")
    .instead_of("#minecraft:is_forest", 0.1)       // a tenth of the forests
    .ground("example_gems:ruby_moss", "minecraft:dirt", 3)
    .grass(0xb04060)
    .register();

reg.dimension("ruby_depths")
    .land(Land::Overworld)                         // the shape: Overworld, Nether, End
    .biome("ruby_grove", 3).biome("minecraft:dark_forest", 1)    // by weight, on dry land
    .replaces("minecraft:stone", "example_gems:ruby_stone")
    .sky(0x200008).fog(0x401018).night()
    .portal(Portal::frame("example_gems:ruby_block").lit_with("example_gems:ruby").color(0xd02040))
    .register();
```

The words are the ones blocks, ores and buildings have: `copy_of`, `replaces`, `register`. A call said twice replaces the first, but `instead_of`,
`biome`, `replaces`, `generate`, `dont_generate`, `creature` and `in_tag` add up. In code: `w.send(entity, "example_gems:ruby_depths", ..)` ("Moving").

### The parts

**A biome's description.** Calls: `copy_of(biome)`; `rain(bool)`, `snow()`, `temperature(f32)`, `downfall(f32)`; `sky`, `fog`, `water`, `water_fog`,
`grass`, `leaves`, `dry_leaves` (colours); `music(sound)`, `hum(sound)` (always there), `cave_sound(sound)`, `particles(particle, chance)`; `generate` and
`dont_generate` (9h's words, for this biome); `creature(mob, weight, group)` and `no_creatures()` (what is there when land is
made); `ground`, `sea_floor`, `replaces`, `surface_of(biome)`; `in_tag("minecraft:is_forest")`. Mobs that come later are 9i's `.in_biomes(..)`.
Without `copy_of` it's an error: "a copy of which biome?".
- **Tags: the base's come along**, all of them, as a copy should be: structures, farm animals' colours, snow foxes. `is_overworld`, `is_nether` and `is_end` go by
  where it's placed. `.no_structures()` leaves the `has_structure/..` ones out (strongholds count by `is_overworld` and stay). More by `in_tag` or a tag file
  *(Claude's)*.
- **Caves** are the land's own: all of a land's biomes share one list of carvers, and a biome with another would make SteelMC ask 289 places per chunk.
- **Name** for commands and maps: `biome.example_gems.ruby_caves` in the mod's language file.

**Which place becomes ours: one table and one function** (`Placed`, in Weld's module inside `steel-worldgen`, as those samplers are
there). A row per (land, seed): the overworld's, Nether's and End's own rows hold what `instead_of` and `in_caves` ask; a mod's
dimension has a row of its own under its mixed seed, with its weighted list. The function gets the row, the place, SteelMC's choice and the depth, and says
the biome. No row, nothing changes.
- **Cells**: points about 400 blocks apart (`.size(blocks)`, 64 to 4,000), each moved within its square by a random number from the seed and the
  **biome's name** (the oldest one, when it was renamed); a place belongs to the nearest point, looked up a little beside itself by smooth noise so
  borders aren't straight. The cell's number between 0 and 1 is compared with the share: 0.1 is a tenth of the cells.
- `instead_of(biome or #tag, share)`: where SteelMC chose that vanilla biome; mods' biomes aren't meant, and a tag that has only those is an error.
- `in_caves(share)`: where depth is 0.2 to 0.9 and SteelMC didn't choose a cave biome (lush, dripstone, sulfur, deep dark) *(Claude's)*. In the overworld's land; with
  `.in_caves_of("ruby_depths", share)` in a mod's dimension.
- Two mods wanting the same place: by the biomes' names in alphabetical order, so the load order can change *(Claude's)*. Under the ground, `in_caves` goes before `instead_of`.
- **A dimension's list** covers dry land; oceans, rivers and beaches stay unless `.everywhere()`. On the Nether's and End's land it covers all but the
  End's middle island. A dimension without a list has the land's own biomes.

**Hooks for biomes**
1. **The overworld: `head` on `OverworldChunkBiomeSampler::sample`**: no row: `None`, SteelMC goes on. Else it makes SteelMC's own two calls (climate, tree), then
   asks the function. `tail` has no arguments and `after` comes too early. **Nether and End: `after` their `sample` calls** in `ChunkBiomeSampler::sample`, as
   depth isn't needed there. A one-biome world uses none of the three and gets no mods' biomes.
2. **`possible_biomes`, `tail`**: ours are added: structures, caves and special surfaces ask it. `possible_biome_refs` stays vanilla's, so the
   sorter lays the features as ever; for a mod's dimension that is the land's list too.
3. **Features**: 9h's `more_features` makes `source_biome_lookup` longer and marks our biomes of that land in it (the land is seen from the vanilla biomes marked; without it they'd be dropped as strangers), then gives each its whole list: a feature
   vanilla has at its number, another at the end.
4. **The surface's rule**: our number becomes that of `surface_of`'s biome (the base), at `biome_at` (`tail`) and at `top_material` (`head`).
5. **Our own ground**: `after` the call of `build_surface` in `build_terrain`: the chunk is in reach, before caves are cut. Which biome a block is in is asked as the
   surface does (the "fuzzed" border, not whole 4×4×4 pieces). `replaces` swaps blocks; `ground(top, under, depth)` lays `top` and `under` on the first floor
   below the sky, for an `in_caves` biome on every floor open to the air; `sea_floor` the same under water. Bedrock and fluids stay. Heights don't
   change, as solid stays solid (checked at start). Where a cave opens the ground later, `under` shows.
6. **Strongholds** look for biomes in a wide ring; they see SteelMC's own choice (a mark for the time of `find_biome_horizontal`), so they stay
   where they were in old and new worlds.
7. **To players**: SteelMC's own reading drops some of a biome (music under water, the Nether's particles, how far one sees under water), so our entry starts from
   **vanilla's own file** of the base, embedded as 9h's are; the calls and the mod's file go over it, and it is sent as data entries are today.
   `.snow()` and `temperature` don't reach the surface's rule, which asks the base. Vanilla's stay as SteelMC sends them (question 2).

A mod's stone that isn't in `#minecraft:stone_ore_replaceables` gets no ores, and none in `#minecraft:base_stone_overworld` no dripstone: a warning at start for each.

**Finding one**: `/weld locate biome <name>` (the nearest within 6,400 blocks) and `/weld go <dimension>`, for operators. SteelMC has neither.

**A dimension's description.** `land(..)`; `biome(name, weight)`, `everywhere()`; `replaces`; `sky`, `fog`, `light(0.0..=1.0)`, `day()`, `night()`, `no_sky()`,
`clouds(bool)`; `beds(bool)`, `anchors(bool)`, `water_evaporates()`, `scale(8.0)` as the Nether's; `no_structures()`; `portal(..)`. The
dimension type is the land's, with what differs; never a dragon fight. Not possible: another height, sea level or shape of land.
- `day()` and `night()` take the clock and timelines away and set light and colours, as `fixed_time` alone makes no night. Whether monsters see it as
  night is tried first.
- **Its world**: `after` on `validate_and_resolve`, into both the list of worlds and its domain's. In the default domain *(Claude's)*, as
  `minecraft:example_gems.ruby_depths` *(Claude's: SteelMC's keys have the domain in front, and no `/`)*. Weld's calls and commands take and give
  `example_gems:ruby_depths`; SteelMC's own commands need the long form. An admin who wants it in another domain or with another seed lists it in
  `worlds.toml` with `generator = "example_gems:ruby_depths"`; then nothing is added for that domain.
- **Its seed**: the default world's **saved** seed, mixed with the dimension's name, also when `worlds.toml` lists it (else the overworld would find the dimension's row); else it would be the overworld's own hills, or a random one.
- **Its generator** is registered by a hook on `new_with_builtins`, and its dimension type told by one on `fixed_generator_dimension_type`, which panics for
  names it doesn't know. The source is the land's own with the mixed seed; the table's row does the rest. Sea level is the land's.
- **A generator that is gone**: Weld looks at `worlds.toml` before SteelMC does and leaves out a world whose generator a removed mod had, saying which lines
  to take out. If it is the domain's default world, the start stops, in plain words.
- **Its sky**: a biome's colours go over the dimension's, as in vanilla, so a copied forest brings its own sky. Which should win is settled with a try-out in 9j-4.
- **Cost of one**: a world that ticks; without players it has no chunks loaded.

**Portal.** Weld registers one block per dimension with a portal, `example_gems:ruby_depths_portal`: it looks like the Nether portal in the
mod's colour (a model and a grey texture of Weld's own, tinted), can't be held, gives light 11, breaks when its frame does.
- **Lighting**: using `lit_with` (an item or `#tag`) on the inside of a frame of `frame` blocks, 2×3 to 21×21, in either world. A flint and steel wears,
  another item stays *(Claude's)*. Two portals with the same frame and item: an error at start naming both. In a domain without the dimension it doesn't
  light, and says so.
- **Going through**: standing in it 4 seconds, at once in Creative, as the Nether's; entities too, but no mobs with riders *(Claude's)*. Weld counts in the
  block's `entity_inside`, as `PortalKind` has no room for a fourth.
- **The other side**: the same x and z (times the scales' ratio). The nearest portal of the kind within 128 blocks, from a list in Weld's saved data per
  world (9c), each checked against the world; none: one is built on the nearest free ground within 16 blocks, with a floor where there's none.
- **Back** leads to the domain's default world, also for who came from the Nether *(Claude's)*.
- **An event**, `on_dimension_changed`, on 9h-5's hook, so a mod can greet or refuse.

**Moving.** `w.send(entity, dimension, pos)`, or `w.send_to_ground(entity, dimension, x, z)`: the highest free ground, generated first; where there's none, a
small platform as at the End. A `Computed` change after the hook. For packages the same in WIT. `err` when there's no such world.

**For admins**: `weld steel world delete <dimension>` and `reset <dimension>` (a new seed with `--new-seed`), with the server off and a backup first. A start never
deletes a dimension, whatever the settings say.

### Execution context, failures

- **The biome hooks run on the generation threads**, many at once, with nothing locked. They only read a `'static` table made before the first generator. A panic there
  loses the chunk and maybe the server, so they have no unwrap and no index that can miss.
- **Start**: everything is checked in `register_all`: an unknown biome, sound or block with the nearest name; shares 0 to 1; a dimension
  without biomes; a frame block that isn't a full block. Wrong means the server doesn't start and says so.
- **Making the portal on the other side** needs chunks: asked for with a ticket, looked at each tick, given up after 30 seconds with the
  player still where they were. Nothing waits on the world's thread.
- **The world list** is changed before files are opened; an error there stops the start as SteelMC's own do. The default world's saved seed is read from its
  `level.toml` when it's there.

### Data lifecycle

| What happens | What's done |
|---|---|
| A biome mod is added to an old world | old chunks stay; new ones may be ours; the border can be a line, as when vanilla adds one |
| A share changes | the same |
| **A biome is taken out** (mod removed or the biome dropped) | the removal tool writes its base biome's name into the chunks, kept in the world's list of content |
| A biome is renamed | `migrate_rename`, as for blocks; the cells keep the oldest name's places |
| The question about removed content | biomes are counted in it ("2 biomes in 214 chunks") |
| **A dimension is taken out** | its folder stays untouched, with everything in it and its saved values, said at start. Players in it appear at the spawn; a bed there no longer counts |
| What a player there was riding | the same as SteelMC does for a missing world: lost for the player; Weld keeps a copy of the player's file aside, said at start |
| The mod comes back | the dimension is as it was; players walk in themselves |
| A dimension is renamed (`migrate_rename`) | its folder is renamed at start, and the old name still understood in players' files, beds and lodestones |
| "Remove everything" | leaves the folder too: `weld steel world delete` |
| A dimension's `land` changes | another height is refused at start; the same height gives a warning, old chunks stay beside new ones |
| Another mod's block or biome in a dimension's description, and that mod is removed | with `.if_there()` on that call it's left out; without, the start says which mod needs which |
| Another mod's content inside a removed dimension | the list of content keeps each dimension's lowest height, so its folder can be converted like the others |
| The dimension moves to `worlds.toml` or another domain | a new world; a warning names the old folder |
| A portal in the overworld whose dimension is gone, or whose portal was dropped | its block is a removed block: air |

### Performance budget

| What | Budget |
|---|---|
| A chunk's biomes without mods' biomes | the same as before within what's measurable: one read of a table per world |
| With 20 biomes placed | under 60 µs more per overworld chunk (1,536 questions; a column's answer is kept) |
| `replaces` and `ground`, in a chunk that has it | under 100 µs |
| A dimension without players | under 20 µs a tick |

### Bugs we could cause, and the tests

| Bug | How it's prevented, and the test | Step |
|---|---|---|
| Vanilla's land changes | the chunk hash test with a biome of share 0; and with a share, chunks without our cells are identical, strongholds too | 1 |
| A biome differs between two threads or two asks | only seed, name and place count; test: the same chunk in another order and alone | 2 |
| Feature order changes with a mod | the sorter never sees ours; test compares the runner's vanilla part | 2 |
| Our biome has no features at all, being a stranger to the runner | marked in `source_biome_lookup`; test counts trees in it | 2 |
| `instead_of` reaches into a mod's dimension | another row; test | 4 |
| The start panics on a mod's generator | the hook on `fixed_generator_dimension_type`; test with a portal target naming it | 4 |
| A server that can't start after a mod is taken out | tests with each `worlds.toml`, the default world too | 5 |
| Features of our biome don't appear: the "biome" rule doesn't know them | the rule reads the biome's own list, which has them; test with a feature only ours has | 2 |
| No mineshafts under our biome | the base's structure tags; test | 2 |
| The client is thrown out by a biome's data | our entry is compared field by field with the game's own JSON for a plain copy of it | 1 |
| Biome numbers over 255 or a palette too small | settled by reading: the width comes from the number of registered biomes at run time (`paletted_container.rs:661`), and one that doesn't fit is refused, with a test of SteelMC's | 1 |
| Strongholds move | test: `find_biome_horizontal` doesn't see ours; `/weld locate biome` has a search of its own, a little per tick | 1 |
| Ours missing under mods' `.in_biomes("#…")` of 9h and 9i | tags are final before those are looked up; test | 1 |
| A cave under grass shows the wrong ground | `top_material` translated too; test | 3 |
| Ruby stone everywhere without ores | the warning; test | 3 |
| A world made twice, or in a domain that lists it itself | test with each `worlds.toml` | 4 |
| A mod's world has the overworld's hills | the seed is mixed; test compares heights | 4 |
| `dimension_type ==` comparisons with vanilla's (`fire.rs:45`, `weather.rs:297`, `spawn.rs:36`) | each of the 14 places read; a dimension like the End isn't the End: no dragon | 4 |
| Two portals side by side, both make a new one on the other side | the list is looked at again right before building; test | 5 |
| A player thrown back and forth | the wait starts only after leaving the portal, as in vanilla; test | 5 |
| A portal's other side in the void or inside rock | a floor and room are made; test in `Land::Empty` and in the Nether's | 5 |
| Removing a biome loses a chunk | the converter's test for an unknown biome, with blocks of the same mod in the chunk | 1 |

### Build order

Each part in both forms, woven and package, as in 9h and 9i.

1. 🧪 **9j-1 A biome in the world**: the description, file, tags, `instead_of` with its cells, to the client, renaming, the removal tool, `/weld locate
   biome`. Example Gems: `ruby_grove`.
2. 🧪 **9j-2 What grows and lives there**: `in_caves`, features, creatures, structures, caves. Example Gems: `ruby_caves`.
3. 🧪 **9j-3 The ground**: `surface_of`, `ground`, `sea_floor`, `replaces`.
4. 🧪 **9j-4 Dimensions**: type, world, generator, `send`, `/weld go`, `worlds.toml`.
5. 🧪 **9j-5 Dimensions taken out**: missing generators, renaming, `world delete` and `reset`.
6. 🧪 **9j-6 Portals**, and `on_dimension_changed`.

**As built, 9j-1 and 9j-2** (together, as they share the reader and the table):
- One `head` hook on `ChunkBiomeSampler::sample` for all three lands, in place of one on each. It asks Nether's and End's own samplers.
- `.cave_sound(..)` went out: a file says it. A steady sound (`.hum`) keeps the overworld's cave sounds.
- Animals of new land come from SteelMC's own table by vanilla biome, so only those SteelMC has; one it can't make is a warning. A mod's
  mob is refused in `.creature(..)`: its `Spawn::in_biomes(..)` says it.
- A biome that is nowhere is a warning, as a dimension may have it.
- A file without a call is an error, and so is one with a vanilla biome's name.
- The content list keeps each biome's vanilla one in `biomes`.

**As built, 9j-3**: a block of `top` and `deep` of `under` below it (up to 32). The borders are SteelMC's own, one block at a time, also into the
next chunk. What can't be stood on (air, water, plants) is refused, and bedrock stays. `surface_of` takes a biome of the same land only.


**Measured, 9j-1 to 9j-3** (one thread): asking for biomes costs 24 µs a chunk with one biome of a mod and 77 µs with 20, so 53 µs for 19 more
(budget 60). Laying ground takes 0.19 ms for a chunk that is all grove and 0.21 ms for one that is all ruby caves (0.88 and 0.77 before the
kind of every block was kept in a table), against a budget of 0.1: twice as much, but only where a mod's biome lies. Other chunks: 13 µs. SteelMC's
comparison of vanilla land still matches in all 100 chunks. Seen in the game: the grove with its pink sky and uneven borders, the caves with their purple fog.

**As built, 9j-4** *(Claude's, all of these)*:
- `entity.send(dimension, pos)` and `entity.send_to_ground(dimension, x, z)` in place of `w.send(entity, ..)`: every other thing done to an
  entity is a call on it.
- A dimension's own sky and fog win over its biomes': that's the game's order for a day that never ends, which carries them.
- `day()` and `night()` are refused on the Nether's land, which has a roof. On the End's, a sky colour or either of them gives an open sky in
  place of the End's picture.
- In commands, events and calls the world is named by its dimension, `example_gems:ruby_depths`. Its folder is `example_gems.ruby_depths`.
- `.if_there()` comes with 9j-5.

**As built, 9j-5** *(Claude's, all of these)*:
- The content list keeps every dimension with its land, height and worlds. That's how a start knows a generator that's gone from a typing mistake.
- A world whose dimension is gone is left out before SteelMC opens it. If it's a domain's default world, the start stops and says so. Players who
  were there start in the default world; a copy of their files goes to `backups/`.
- A dimension whose land has another height than its saved world stops the start; another land of the same height is only a warning.
- `delete` and `reset` move the land to `backups/`, they don't erase it.
- A rename moves the world's folder, and players, beds, pearls and lodestone compasses follow. So do its portals.

**Seen in the game, 9j-6**: a portal of ruby blocks on a real server carries a player there and back, and builds its other side. The first join
failed: Weld Client couldn't make a portal block. The sparks are still the Nether's purple, whatever the portal's colour.

**As built, 9j-6** *(Claude's, all of these)*:
- The journey is SteelMC's own to the Nether, with another end: waiting, cooling down, tickets, who may go, finding room. So a portal isn't in saved
  data of Weld's but where SteelMC keeps the Nether's (points of interest).
- A portal on the other side is looked for within 32 blocks, and within 128 only where one step is several (from a dimension with a larger
  `scale`): 128 means loading 441 chunks first.
- Where there's no ground, the new portal gets a floor of its frame's blocks. As with obsidian, a new portal is free blocks.
- Lighting comes after the block's own use and before the item's. An obsidian frame with flint and steel is refused: it's the Nether's.
- The event comes a tick after the change, and not for a respawn. It can't refuse; a mod can send the player back.
- Not there: the wobble of the screen and the hum of the Nether's portal, which the game ties to that very block.

### Open questions

1. **Should a biome be able to ask for a climate** ("only where it's hot and dry")? Recommended: not yet; `instead_of` a desert says nearly that.
2. **Should Weld send vanilla's own biomes right too** (sky, fog, music)? It's a mistake in SteelMC, seen by everyone. Recommended: yes, but
   as a fix offered to SteelMC, not hidden in Weld. Until then only mods' biomes are right.
3. **A dimension's world in every domain, or only the default one?** Built as: the default one.
4. **Terralith and Tectonic** (noise files through SteelMC's build): when? Recommended: after 9l, on its own.
5. **A setting for every biome's share**, made by Weld without the modder writing one? Recommended: yes, later; it fits 9e.
6. **Should the way back lead to the world one came from** rather than the default one? Recommended: no, as the Nether's.

### What the reviews changed

- **Round 1** (5 and 6 of 10; the main claims checked in the code, all held): five hook places couldn't work: the biome's place and depth are only together in a `head`
  on the samplers; a dimension's biomes couldn't be told apart from a one-biome world's, so there's now one table by land and seed; worlds are added at
  `validate_and_resolve`; a mod's generator would have panicked; our biomes would have had no features. Strongholds stay in place. Own ground layers;
  words as in the steps before; the file wins; names, not load order, decide between mods; a start never deletes a dimension, and one that lost its mod still
  starts; renames; delete and reset; the seed is the saved one; every step in both forms and seen in the game. Flat and empty worlds went out.
- **Round 2** (6 of 10, on the biome steps): the client's data comes from vanilla's file, not from what SteelMC kept of it; `ground` would have covered every
  cave floor; borders follow the surface's; the Nether and End get simpler hooks; a biome's own caves went out for their cost; `in_caves` before
  `instead_of`; all of the base's tags; a dimension's seed is always mixed. No third round: what's left is seen best by building.
