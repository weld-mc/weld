# Pumpkin: the same mods on a second server

**Not built, but for step P-1** (design, 2026-12-22, with test code for the riskiest parts; the self-review and three
review rounds folded in, the last finding nothing critical). How `.weld` packages and `mode = "api"` mods can run on
[Pumpkin](https://github.com/Pumpkin-MC/Pumpkin) as they do on SteelMC, with nothing to change for the mod's maker.
P-0 comes right after 9g, the rest after 9h or later, when Weld's interface has settled; its place in the outline:
`cross-cutting.md` §11. **Brought up to date on 2026-12-24** with steps 9g to 10 ("What 9g to 10 added"); that part is read from
the code at `782b55bc5`, not tried, and hasn't had its review round.

Facts about Pumpkin are from its master of 22 December 2026, commit `f51a0c05e` (0.3.0, Minecraft 26.4.1, Bedrock
26.70), `crates/` unless said. Weld is pinned four commits later, `782b55bc5` (signs, spawners, digging), so a few line
numbers in those files have moved. Facts about Weld are from `mods/steel/weld_api` at 0.2.20. **Tested** marks what the
test code showed ("What the test code showed"); everything else is read from the code, or marked otherwise.

### What exists today

**Weld on Pumpkin**: the weaver patches it and that's all. There is no `weld_api`, so no packages, no blocks and no
Weld Client. `weld.toml` points at a checkout, not at a pinned commit.

**Pumpkin's blocks and items are fixed when it's compiled.**

- `pumpkin-data/src/generated/block.rs` (16 MB) holds `BLOCKS` (1,311), `BLOCK_STATES` (37,840) and a perfect-hash
  map by name; `item.rs` the same for 1,686 items. There is no registry to add to.
- Ids are `u16` newtypes with checked constructors (`BlockStateId`, `BlockId`). The lookups are `const fn`s
  (`BlockState::from_id`, `block.rs:12821`; `Block::from_id` and its siblings, `:472753-472775`;
  `BlockId::from_state_id`, `:477282`), and vanilla constants use them while compiling.
- So 27,695 state ids are free for mods. The network's block palette sends ids as they are and needs no change.
- Names are stored **without** `minecraft:`, which about 440 places add or strip by hand. Properties are closed enums
  (`Property`, `PropertyKey`); `Block::properties` and `from_properties` are matches over every vanilla block.
- **Behaviour is a trait** (`BlockBehaviour`, `pumpkin-core/src/block/mod.rs:48`: used, placed, neighbour update,
  scheduled and random tick, broken, and more), found through one function (`BlockRegistry::get_pumpkin_block`,
  `block/registry.rs:1157`) over an array with one place per vanilla block.
- **Tags** are constants: a list of names and a list of ids, nothing that says which tag it is. `has_tag` looks an id
  up in the list. 1,440 tags have only 1,065 different contents (`leaves`, `pathfinding_leaves` and
  `shears_extreme_breaking_speed` are the same list), so a tag can't be told from its contents. The packet that tells
  clients the tags reads the same constants, not datapacks (`update_tags.rs`).

**What Pumpkin has that helps**

- **Datapacks at runtime** (`data/datapack/`): recipes, loot tables, damage types, trades, advancements and synced
  registries such as enchantments. Loot tables are found by name (`World::get_loot_table`).
- **About 250 events** (`plugin/api/events/`), fired from the places Weld would hook: breaking, placing, using,
  chat, joining, leaving, respawning, damage, death, loot, the server's tick, a client's custom message. Code in the
  server itself can listen (`PluginManager::register_blocking`, `plugin/mod.rs:2358`); nothing is paid when nobody does.
- **Room for other people's data**, by namespace and key and already saved: entities and players (`entity/mod.rs:7495`),
  chunks (`ChunkData.custom_data`, `pumpkin-world/src/chunk/mod.rs:181`) and worlds (`pumpkin_custom_data.nbt`,
  `world/mod.rs:314`).
- Brewing, smithing and the loom, which SteelMC lacks.
- Players without a connection (`Server::spawn_simulated_player`), made for tests.

**What bites**

- **Threads.** Worlds, players, entities and block entities tick on a Rayon pool, several at once
  (`server/mod.rs:1990-2020`, `world/mod.rs:2715-3107`). Two worlds may call the same mod at the same moment.
- **Unknown content is dropped while loading.** An unknown block becomes air (`chunk/format/mod.rs:437` for Pumpkin's
  own format, `:213-226` for Anvil), an unknown item is no item (`item_stack/mod.rs:998`). A chunk that can't be read
  is **generated anew** (`chunk_system/worker_logic.rs:217`), except when its version is unsupported: then it's left
  alone (`:203`). A player file that can't be read gives the player default data (`data/player_server.rs:138-160`),
  and the next save overwrites the old.
- **Speed of change.** 154 commits in the 13 days before this one, one of them a new Minecraft version. SteelMC is on
  26.3.
- **Build time.** `pumpkin-core` is one crate that takes over five minutes in a debug build, for any change in it.

**Pumpkin's own plugins** are WebAssembly too, with their own interface: events, commands, GUIs from vanilla's
screens. They can't add a block or an item type. Weld doesn't compete with them: it brings new content, and mods that
run on both servers.

### Options

**What a mod is on Pumpkin**

| | How | For | Against |
|---|---|---|---|
| P1 | **The same `.weld` packages, on a `weld_api` for Pumpkin** | nothing to do for the mod's maker; one mod, two servers | a second `weld_api` to build and keep up |
| P2 | Turn a package into a Pumpkin plugin (an adapter component) | uses their host; survives their updates better | their interface has no new blocks or items, so the main thing is missing; two WebAssembly calls per hook |
| P3 | Get runtime registries into Pumpkin itself | least to patch in the end | not ours to decide; rewrites tables that `const` code all over the server relies on |
| P4 | Woven Pumpkin mods only (today) | nothing to build | every mod is written twice, by someone who knows Pumpkin's insides |

**Chosen: P1.** Sjims decided against asking Pumpkin's developers for
parts of P3 (question 5), so what Weld needs, it patches.

**How modded blocks get into fixed tables**

| | How | For | Against |
|---|---|---|---|
| R1 | **Tables beside theirs**: a check at the start of each lookup sends ids from vanilla's count up to Weld's own tables | works with packages dropped into a folder; vanilla ids don't change; constants keep working | about 20 small patches; one comparison per lookup |
| R2 | Write the mods' blocks into the generated tables before compiling | no check at run time | every mod added or updated is a rebuild of ten minutes or more, and packages exist to avoid that |
| R3 | Make the tables growable lists | the clean form | lookups stop being `const`, and vanilla's constants stop compiling |
| R4 | Store look-alikes, keep the truth in the chunk's extra data | no table changes | two truths to keep in step in every place that sets a block |

**Chosen: R1, tested.** Hooks in `const fn`s need `const = true` (built, P-1; not `tail` or `wrap`).

**What the two `weld_api`s share**

Counted in SteelMC's `weld_api` (21,600 lines without tests):

| Part | Lines | Shares |
|---|---|---|
| No mention of the server: the loot model, settings and their files, the content record's logic, the client-part checker | 2,800 | as it is (**tested**: four of the files build and pass their 11 tests with no server) |
| One to five mentions a file: questions to the admin, removal, saved data, the bundle, messages, permissions, tag and condition files | 4,600 | after small changes |
| The rest: running packages, hooks, events, screens, commands, recipes, loot | 14,200 | the logic partly, the code no |

| | How | For | Against |
|---|---|---|---|
| S1 | **An ordinary crate, `weld-api-core`, for what knows no server**; each `weld_api` is the layer between it and its server | tested without a server; compiled once, not inside a five-minute crate; a wrong dependency doesn't compile | files move, in a quiet moment for SteelMC's side |
| S2 | One `weld_api` with `cfg(steel)` / `cfg(pumpkin)` | one place | types, locks and call order differ nearly everywhere; every change risks the other server |
| S3 | A copy | quick start | every fix made twice, soon once |

**Chosen: S1**, beginning with the first two rows. The WIT file and the package reader belong there too. More moves
over as the second server shows what is really the same; not guessed at beforehand.

**Pumpkin's events or our own hooks**

| | How | For | Against |
|---|---|---|---|
| E1 | Our own injections, as on SteelMC | the same moments on both | each may break with an update, and this server updates daily |
| E2 | Pumpkin's events | no patch; keeps working when their code moves; plugins and mods see each other's changes | most fire *before* the thing, some lack a detail |
| E3 | **Theirs where the moment and the contents fit, ours where not** | fewest patches | two kinds of source to know |

**Chosen: E3.** "May this happen" events (`on_block_break`, `on_chat`, `on_entity_damage`) fit Pumpkin's. The "it
happened" ones (`on_block_broken`, `on_entity_damaged`) must not be told from a "before" event that a later plugin
may cancel: those get hooks.

### Chosen design

```
.weld package  ──►  package reader, WIT, settings, loot model ...   weld-api-core (one crate, no server)
                         │                          │
                 weld_api for SteelMC        weld_api for Pumpkin          (mods/steel, mods/pumpkin)
                         │                          │
                  its registries              side tables, tags, behaviour
```

**For the mod's maker** nothing changes: the same package file, the same source for `mode = "api"`. What a server
can't do is said when the mod loads, by name (below).

**1. Side tables** (`insert/pumpkin_data.rs`, in the lowest crate, as `insert/steel_registry.rs` is on SteelMC):

```rust
// at the start of BlockState::from_id, woven
if id < VANILLA_STATES { /* Pumpkin's own code */ } else { return &STATES[id - VANILLA_STATES] }
```

- `freeze(blocks, items)` runs once, **in the program's entry, after the log is set up and before the first
  conversion** (`run`, `pumpkin/src/dedicated_server.rs:33-36`; review 2: any earlier and the config, so the world's
  folder, isn't known), with packages loaded and the question about missing mods answered. It's inside Tokio there, so
  nothing in it may `block_on`. The question is asked from a blocking thread and also listens for Pumpkin's stop
  signal, or Ctrl-C would seem to do nothing (review 3). The game-test server is a second entry
  (`game_test_server::run`) and gets the same. The block registry is too late (review 1; the test code does it there):
  before it, `run` converts and upgrades worlds (`:57`, `:126`, `:149`), which reads and rewrites chunks. Entries are
  leaked, so they are `&'static` like vanilla's.
- An entry starts as a copy of the block it copies (`copy_of`), with new ids and its full name
  (`example_gems:ruby_ore`), then takes the mod's strength, light and so on. Shapes and solidity come with the copy.
- The hooks: eleven in `const fn`s (state, block and item by id; block by state and by item; the four checked
  constructors of state and block ids; the two Bedrock lookups) and five in ordinary functions (block by name, which
  is two functions, item by name, `properties`, `from_properties`). The last two are needed because vanilla's match
  has no answer for an unknown block.
- `has_random_ticks` reads a fixed bit list and needs one more. So do functions with their own per-id answer
  (`BlockState::visual_shapes`, `block.rs:7388` (review 1); `shape_offset`, `suffocation_predicate`,
  `spawn_floor_predicate`): a modded id gets the default today, and should
  get its copied block's. The light code builds its own table, sized to vanilla's states
  (`pumpkin-world/src/lighting/occlusion.rs:107`); past its end it answers "covers nothing", so light would pass
  through a modded slab or stairs. The loop's count gets a hook.
- Listing these by hand missed three, and **the main lookups don't check their bounds**, so a missed one reads memory
  that isn't theirs. So the build scans `pumpkin-data` for matches on ids and uncounted lookups, compares them with a
  list in Weld and stops at a new one; debug builds check the bounds.
- The number of vanilla items isn't a constant in Pumpkin. The build counts them and refuses if ids have gaps.
- Ids are given in the order things register, packages sorted by file name, and are never saved (both formats store
  names), **but for one place: block displays save the number** (`entity/decoration/display.rs:701`; review 2). Weld
  writes the name beside it and reads that first; the build's scan looks for numbers in saves too.

**2. Behaviour.** `get_pumpkin_block` returns Weld's behaviour for modded ids: one Rust struct implementing
`BlockBehaviour` that calls the mod for what it hooked, and otherwise the copied block's behaviour when the mod asked
for that (`vanilla_behavior`). Items work the same way through the item registry.

**3. Tags.** Each tag's id list becomes a `static` of its own, so its address says which tag it is. That is one
mechanical edit to the generated file; the weaver does it for Pumpkin (built, P-1). The 122 empty tags need a
one-element static and an empty slice of it: empty statics share an address (review 1, **tested** apart, both ways).
`has_tag` then answers for vanilla ids as before, and for modded ids from Weld's map. The tags packet gets modded
members in the same place. `BlockId::has_tag` (`pumpkin-data/src/blocks.rs:497`, used by world generation) is a second
function with the same job; it takes `self` by value, so it needs a `replace`. **Tags a mod makes** aren't in
Pumpkin's fixed maps: the shared code works out what is in what, the by-name functions (`get_tag_ids`,
`get_tag_values`, `is_tagged_with`) look in Weld's map too, and the tags packet gets a writer of ours (review 1). Code
that reads the lists directly (about 20 places, mostly "every axe" lists for behaviours) keeps vanilla's lists: some
of them index an array of vanilla's size.

**4. Names.** `from_name` and `from_registry_key` accept `minecraft:example_gems:ruby`, which is what comes back from
the places that add the prefix by hand. That keeps the 440 places alone. **What leaves the server or is saved must be
right**, so writers are fixed one by one, found by a test that saves and sends modded content and looks for
`minecraft:<mod>:` in the bytes. It happens today: the test's chest was saved with
`minecraft:hello_wasm:glow_chain`. First to fix: `item_stack/mod.rs:978` and `:1040`, `chunk/format/mod.rs:1020` and
`:1054`.

**5. Running mods**: the rules of `wasm.md` §5 as they are. One instance per mod behind a lock; the thread's "inside a
mod" mark is checked before the lock; what the mod changes is queued and done after the lock is let go. One rule is
new: **nothing that enters Rayon may be called while a mod runs** (**tested**: a thread that waits inside Rayon can
pick up another call into the same mod, which the mark then skips without a word: 2 of 1,000 calls lost). Queued
writes keep to it already; new read functions must. Since nobody can watch that rule in code that changes daily, there
is a net under it (review 1, rules from review 2; good for SteelMC too): a skipped hook that only *reacts* (placed,
neighbour, tick) is put on its world's list and run at the start of that world's next tick, in order, if the same
block is still there and the mod is on; at most 1,000 a tick, the rest wait. One about something that *has happened*
(`on_block_broken`) runs then too, with what it was told, whatever is there now. One that must *answer* gives the
default. Both are counted and logged. The list isn't saved: a stop runs it first.

**6. Saving.** Three layers, the first being the one that matters:

1. **The content record**, as on SteelMC (`removal.md`): Weld writes which mods' content a world has, and **asks
   before any world opens**, or is converted or upgraded, when something is missing. The record and the question are
   shared code. *Removing* content isn't: SteelMC's (`convert.rs`, `removal.rs`) works on its own chunk format, and
   Pumpkin has three, plus entity and player files (review 2). Until that's built the choices are "stop" and "keep".
   When Pumpkin's format gets a new version, its upgrade ends the start at the first chunk it can't read
   (`dedicated_server.rs:149`), so Weld hooks it to leave refused chunks as they are and count them, or "keep" would
   lock the admin out (review 3).
2. **A chunk that names an unknown block is refused** and stays on disk untouched (**tested**, Pumpkin's format and
   Anvil: with the mod back, everything was there). Pumpkin's format is checked where its table of names is read;
   Anvil and linear in `internal_from_bytes` (`chunk/format/mod.rs:587`), **after** old chunks are brought up to date,
   or an old name of vanilla's would count as unknown (review 2). It must be one of Pumpkin's two "unsupported
   version" errors: **any other makes the server generate the chunk anew** (`chunk_system/worker_logic.rs:217`; review
   2). Weld logs its own sentence beside theirs, which blames "a newer Pumpkin". Only names outside `minecraft:` count
   as unknown, since Pumpkin's own format isn't brought up to date before its names are looked up (review 3). While
   "keep" is chosen the chunk is a hole that reads as air, so mods' reads must ask whether a chunk is loaded.
3. **An unknown item is kept, not dropped** (review 1; **tested**, below): it loads as `weld:unknown_item`, with the
   saved id and components inside its custom data, and is written back as it was. **The count is always the live
   stack's**, or splitting a stack would double it (review 2). The hooks: `read_item_stack`, `to_nbt` and
   `write_item_stack_template` (`item_stack/mod.rs:998`, `:962`, `:1038`), and the text form in
   `read_item_stack_template` (`:1066`). An item with a component that can't be read is kept the same way (tested for
   unknown names, not for values). Two kept stacks never merge past the count one was saved with, as the real item may
   not stack (review 3). It can't be used or placed, is in no tag and no recipe, and is always in Weld Client's bundle
   ("An item whose mod is missing").

**Not covered**: blocks inside entities, when their mod is out: a falling block turns to sand, an enderman's or a
minecart's block is lost (`entity/falling.rs:51`, `mob/enderman.rs:453`, `minecart.rs:546`; review 2). Few and seldom:
the question at the start names it.

Mods' own data (9c) goes in Pumpkin's `custom_data`, under Weld's namespace: no format of ours.

**7. Data files.** Recipes, loot tables and damage types of a mod are given to Pumpkin's own datapack loader as one
more pack, in memory. It's added again at every `/reload`, which loads everything anew (`server/mod.rs:1007`), and
isn't written to the world's list of packs. Weld's readers are then only needed for checks and for what the loader
doesn't do (loot kinds of our own). Tags go through 3.

**8. What a server can't do.** Each `weld_api` has a list of the calls it supports. A package that makes another call
is refused at start with a sentence for the admin: *"example_gems uses block entities, which Weld doesn't have on
Pumpkin yet"*. The same list makes the table on the website and the mod page ("SteelMC ✓, Pumpkin ✓").

**Which parts of the interface work**

| Part of the interface | On Pumpkin | How |
|---|---|---|
| Blocks, items, block items | yes, **tested** | side tables |
| Strength, tools, light, looks | yes | fields of the side tables; looks go to Weld Client |
| `on_used`, `on_placed`, `on_neighbor_changed`, scheduled ticks | yes, **tested** | behaviour |
| Random ticks, light by state, drops | yes | one hook each; drops through `collect_loot` (`block/mod.rs:535-597`) |
| `world`: read, set, tick (**tested**), drop | yes | a tick's delay is `u8` there (`schedule_block_tick`), the interface's is 32 bits: longer ones are kept by Weld |
| Tags | yes, **tested** for blocks in code; the packet isn't | a static per tag |
| Events: break | yes, **tested** | Pumpkin's event, **filtered**: it also fires without a player (cactus, rails, pistons) and again for the other half of a door or bed |
| Events: place, use, chat, join, leave, respawn, damage, death, loot, tick, start, stop | yes | Pumpkin's events, own hooks for "it happened". Theirs are often wider (damage fires for dropped items too), so P-5 starts with a table: which paths fire each, what Weld filters, what's missing (review 2) |
| Settings and their file | yes, unchanged | shared |
| Commands, permissions | yes, own work | their dispatcher (`pumpkin-command/src/node/dispatcher.rs:256`) takes nodes at start; arguments map one to one |
| Saved data (9c) | yes, less work than on SteelMC | `custom_data` |
| Recipes, loot files (9a) | yes | their datapack loader |
| Custom screens (8c) | **needs a patch** | the kind of window is a closed list of 26 (`WindowType`) sent as a number at `entity/player.rs:8306` and `:8482` |
| Block entities (9f) | **needs a patch** | a fixed table of types (`block_entity_from_nbt`, `block/entities/mod.rs:713`); one type `weld:block`, as in 9f |
| HUD, keys, client messages, client parts | yes | the custom message event (`net/java/mod.rs:1531`) |
| Sounds, particles | sounds yes, particles **no** new ones for now | a sound can be sent by name; both are closed enums |
| Mobs, ores, structures, biomes, dimensions, extra slots, shapes, the newer events (9h to 9l) | see "What 9g to 10 added" | |
| Effects, attributes, potions (9g) | **needs patches** | tables like items, but ids are `u8`: 256 in all; vanilla uses 41 for effects, 48 for potions |
| Enchantments, damage types (9g) | yes, largely by datapack | also `u8` ids for enchantments |
| Woven mods (not `mode = "api"`) | **never** | they use the server's insides; that stays per server |

**`mode = "api"` mods, woven in**, work on both once `weld_mod`'s woven form (`src/generate.rs:361`) exists for
Pumpkin. It is made from the same description as today's. Built last: packages reach everyone, weaving a mod in only
saves the cost of the WebAssembly call.

### What Weld Client needs

- **A build for Pumpkin's Minecraft version.** Pumpkin speaks 26.4.1 only, Weld Client 26.3 only, and SteelMC is
  still at 26.3. Fabric and Fabric API are out for 26.4.1. So Weld Client has to be built per Minecraft version, one
  jar each from one source, which it needs anyway the day SteelMC moves (`later.md`, "Minecraft versions").
- **The bundle says which Minecraft version it's for.** Today the join refuses another version; that stays, with a
  message that names the right jar.
- **The same bundle otherwise**: names, ids in order, looks, screens, client parts. Weld Client must not learn which
  server it's talking to.
- **The join** (reviews 2 and 3). `handle_known_packs` (`net/java/login/known_packs.rs`) sends registries, tags and
  "finished" in one go, so it's held back. Weld sends its question and a ping in `start_known_packs`
  (`login_acknowledged.rs:111`), after the check that lets it run only once. The join goes on when **both** the
  client's own reply about packs and Weld Client's "ready" are in, and only once: either may come first. "Ready" only,
  not "need the bundle" or "wrong version". Answers and the ping's reply are taken in `handle_config_packet`
  (`net/java/pending.rs:628`), as `handle_plugin_message` doesn't have the server at hand. A ping's reply without an
  answer means "no Weld Client", as on SteelMC. The time limit is 30 seconds without any packet, so a long download is
  fine while it moves.
- **Players without it**: refused. Showing them look-alikes means changing ids in each
  packet that carries one; it was optional on SteelMC and isn't built here (question 4).
- **Bedrock players** are something SteelMC doesn't have. Pumpkin turns Java ids into Bedrock's in two functions, and
  Weld's hook there gives the copied block's id, so they should see look-alikes for free. Not tried with a client.

### What the test code showed

In `weld-spike-pumpkin/` beside this repository: `spike_api`, a throwaway mod for Pumpkin, woven by a private copy
of the weaver with the `const fn` flag. It isn't a start of the real thing. It ran a debug build with real console
commands and a simulated player. **No Minecraft client, Java or Bedrock, has joined it.**

| Tried | Result |
|---|---|
| Weaving with hooks in `const fn`s, compiling | 15 files patched in 5 to 10 s; Pumpkin compiles, vanilla's compile-time lookups too. Without Weld the same commands answer `Unknown block type` |
| Three packages as they were built for SteelMC (`example_gems`, `hello_wasm`, `ore_pieces`; interface 0.1.17) | load, and `register` runs: 6 blocks, 11 items, 9 settings. What the test doesn't do (screens, drops, commands, looks) got a counted stand-in, so **registered isn't the same as working** |
| `/setblock`, `/execute if block ..[lit=true]`, an item in a chest | work by full name, with properties |
| `on_placed`, `on_neighbor_changed`, a scheduled tick | the glow chain lights when redstone comes next to it: neighbour, tick two later, `set_block` |
| `on_used`, by a simulated player | empty hand: `pass`; a stick: `handled`, and the mod's chat line came |
| Placing the modded item | the block is there, one item fewer in the hand |
| `on_block_break`, through Pumpkin's own event | the mod kept its glowstone (`cancel`), stone broke (`allow`). It works with Pumpkin's plugin system switched off |
| A tag | `glow_block` is in `mineable/pickaxe`, not in `mineable/axe`; two vanilla answers checked are right |
| Save, stop, start with the same mods | blocks, states and the chest's items are back, in both formats |
| Start without the mods, no check | air and an empty chest, **for good**: the mods back in didn't bring them back. Both formats |
| The same, with the check | the chunk is refused and the server runs on; with the mods back, blocks, states and the chest's items are all there. Both formats. **In a debug build Pumpkin then stops itself** when something force-loads such a chunk: a debug check of its own (`chunk_system/schedule.rs:2064`) forgets that chunks can be refused. This run had debug checks off for `pumpkin-world` |
| Items of a mod that's out, in a chunk of vanilla blocks | a stack of 7 with a custom name in a chest, one item on the ground, one in a frame: all kept. A hopper split the stack meanwhile; with the mod back it was 3 + 1 + 3, names and all. Both formats |

Two other small tests: the Rayon one (part 5) and the lookups' cost (below). Pumpkin's own plugin host was left out of
this build to save minutes of compiling, so Weld and Pumpkin's plugins side by side is **not** shown; both use
wasmtime 51.

**Not tried**: anything a client sees (ids on the wire, the tags packet, the join, screens, Bedrock); an item with an
unreadable component value; a player holding or using an unknown item, and the text form of a saved stack; converting
and upgrading worlds; random ticks, light, drops; terrain made with modded blocks; tags made by mods; a release build;
two worlds with players in one mod at once; the shared crate beyond the four files.

### What 9g to 10 added

Weld on SteelMC has grown since this was written. For each part: what Pumpkin has, and how Weld gets in. The pattern is the same as for
blocks: a fixed table, a lookup by id and one by name, and Weld's own table beside it.

| Part | What Pumpkin has | How | Harder or easier than on SteelMC |
|---|---|---|---|
| **Ores and features** (9h) | `PLACED_FEATURES` and `CONFIGURED_FEATURES` are maps **keyed by a closed enum** (`generation/feature/placed_features.rs:21`); each step runs those its biomes name (`proto_chunk.rs:1904-1950`) | a hook after that loop runs Weld's list for the step, with seeds of its own, so vanilla's land stays the same | about the same |
| **Structures** (9h) | a closed enum of kinds (`StructureKeys`); pieces are found by name in a cache that takes new ones while running (`structure/template/cache.rs:54`) | pieces go into the cache; the structure itself, its pools and its spacing are Weld's list beside the enum | about the same |
| **Chest loot** (9h) | tables by name, from data packs; `LootGenerateEvent` | their loader and our reader's checks | easier |
| **Advancements** (9h) | loaded from data packs (`advancement_loader.rs`) | our pack in memory; a mod's own trigger needs a hook | easier |
| **Mobs** (9i) | 163 kinds in fixed matches (`EntityType::from_raw`, `from_name`), ids are `u16`; `from_type` makes each kind's own struct; a trait (`Mob`) and about 60 goals | hooks in the two lookups and at the start of `from_type`: one Rust struct of ours, `WeldMob`, whose goals come from the mod's list | **easier**: nearly all of vanilla's mobs and goals exist, where SteelMC has few. A copy of a vanilla mob can be more than its looks |
| **Spawning** (9i) | from the biome's list by name (`natural_spawner.rs:666`) | extra entries through the biome lookup | same |
| **Biomes** (9j) | `u8` ids, 68 used; biomes from data packs are saved by name already (`biome/custom.rs`), **but `Biome::from_id` doesn't know them**, so they have no features and no spawns, and `World::get_biome` calls them plains | the lookups get Weld's table; the registry entry goes in through their own list of data pack biomes. At most 188 of a mod's | ids and saving are easier, the rest the same |
| **Which biome stands where** (9j) | a tree over fixed parameters (`biome/mod.rs:61`) | as on SteelMC: Weld asks after vanilla's answer | same |
| **Dimensions** (9j) | `Server::create_world_with_generator` (`server/mod.rs:723`) and a trait with a function per stage of a chunk (`CustomChunkGenerator`, `generator/mod.rs:45`), made for plugins | call them; no patch expected | **easier** |
| **Extra slots, values on creatures** (9k) | `custom_data` on players and creatures, saved | Weld's own code with that as its store | easier |
| **Values on items** (9k) | components as a closed set, custom data among them | in the custom data, as today | same |
| **Kinds of blocks** (9l) | `vanilla_behavior` gives the copied block's | side tables and one behaviour, as planned | same |
| **Shapes of a mod's own** (9l) | a state names its shapes by number in one long list (`block_state.rs:25`, `COLLISION_SHAPES`) | the numbers past vanilla's go to Weld's list: one more lookup for the scan (K2) | a patch more |
| **Seats, riding** (9l) | passengers, `can_add_passenger`, `max_passengers` in the entity trait | our mob answers them; a seat is an entity of ours | easier |
| **Gliding from a slot** (9l) | `glider_slots`, `can_glide` (`entity/player.rs:4259`) | one hook each | same |
| **Recipe kinds** (9l) | the loader returns nothing for a kind it doesn't know (`recipe_loader.rs:48`) | Weld takes its own kinds out first; matching is Weld's code already | same |
| **Newer events** (9l) | place, piston, fluid, bed, projectile hit, explosion, spawn, mount: each exists and is fired | theirs where moment and contents fit. The explosion one lists the blocks | fewer patches |
| **Packages start from a cache, costs per call** (10) | wasmtime 51, as in our test code | shared code | none |

**What this changes in the plan**

- **A creature of a missing mod is lost.** `activate_entity_chunk` takes the chunk's list, skips what it can't read and says so in the
  log (`world/mod.rs:6208`); the next save has no trace of it. The same for riders (`entity/type.rs:425`). So the rule for unknown items
  holds for creatures too: Weld keeps the saved data of each it can't read beside the chunk, whole with its riders, and writes it back at
  the save. This belongs to P-3a.
- **A biome of a missing mod** gets a number of its own and stays by name in the save (`chunk/format/mod.rs:468`); it acts as plains until
  the mod is back. To be shown by a test.
- **What a server can't do differs both ways.** Pumpkin has brewing, smithing, the loom, the stonecutter, villagers and most mobs; what
  Weld refuses on SteelMC for lack of them must come from that server's own list (part 8), not from shared code.
- **Three things stay out here too**, as on SteelMC: the shape of land from a mod, signs and boats, an item that holds an inventory.
- **More of the code turned out to be shared.** The review of 24 December names it file by file: the models (loot, recipes, gear, mobs, worn
  things, items' values), reading packages and data files' fields, settings, the handshake, the bundle, the way into a mod with its limits.
  P-0's numbers above (21,600 lines) are from 9f; it's 77,600 with tests now, so P-0 counts again, after the review's fixes and file splits.

### Execution context, failures

| Where | Thread, locks | When it fails |
|---|---|---|
| Loading packages, `register`, `freeze` | the main thread, before any world; no locks | a broken or unsupported package stops the start with the mod's name and the reason, as on SteelMC; nothing is saved yet |
| A lookup in the side tables | any thread, no locks, may be inside a chunk's lock | can't: an id is checked when it's made. A state id past the last one is air in the constructors that allow it |
| Block hooks | a Rayon worker or the ticker | as on SteelMC (`wasm.md` §6): a trap or time-out is logged, its queued writes are dropped, and the mod is off from then on |
| Pumpkin's events (listened to only when a loaded mod uses one, so the rest stay free) | the thread that does the thing; the handler runs inside Tokio's `block_on` (`plugin/mod.rs:2474`) | **a handler must not wait** for anything else: it's done when it returns. Not cancelled when it fails |
| Writes after a hook | the same thread, the mod's lock let go | Pumpkin's own rules; a write that starts another hook is an ordinary call |
| A refused chunk | the chunk reader's threads | logged with its place and the block's name (Weld's own sentence); not loaded, not generated, not saved. Debug builds of Pumpkin stop over it (K16) |
| The question about missing mods | the main thread, before any world | no answer (no console): the server doesn't start |

Hooks must be called where Pumpkin holds none of the block's or chunk's locks, or reading the world inside the mod
waits for itself. The four tried never hung, in one world; that isn't proof. Each hook point is checked for it.

### Data lifecycle

Each row is a test, for Pumpkin's format and for Anvil.

| What happens | What should be |
|---|---|
| Save and start again with the same mods | blocks, states, items and scheduled ticks as they were |
| Mods load in another order, or a new mod comes first | the same: names are saved, ids aren't |
| A mod is taken out | Weld asks before a world opens. "Stop", "keep" (refused chunks, unknown items), or, from P-3b, "remove", with a backup |
| The same, with the question switched off or the record lost | the chunk is refused and stays on disk; the mod back in: everything is there |
| A block's property is added, removed or renamed | as `migrate_property` on SteelMC; a missing one gets the default |
| A modded item in a chest, a shulker box in a chest, an item frame, on the ground, a player's inventory and ender chest | the same as the block rows; with the mod out it's an unknown item that can be moved, split and thrown |
| A modded block in a block display, a falling block, an enderman's hands | the same mods in another order: the same block. Mod out: lost, as said at the question |
| A vanilla world of an older version | opens as without Weld; nothing refused |
| "Keep" was chosen, or the record is lost, and Pumpkin upgrades the format | refused chunks stay as they are and are counted; the server starts; with the mod back they are upgraded |
| Ctrl-C at Weld's question | the server ends, nothing changed |
| A world with Weld's content opened by Pumpkin without Weld | **its blocks become air**: nothing of ours is running. Said in the documentation, as for SteelMC |
| Pumpkin's format gets a new version | it rewrites every chunk at the start (`dedicated_server.rs:149`): ours pass, as mods are loaded by then; one saved world per version is kept as a test |
| `/reload` | mods' recipes and loot stay; a skipped or broken pack of an admin's doesn't take ours with it |
| `--convert-world`, a forced upgrade | with mods: nothing lost. A mod missing: the question comes first |
| A world moved from SteelMC to Pumpkin | not a goal; both read Anvil, but Weld's record and mods' data are kept in different places |

### Performance budget

- **A lookup: at most 1 ns more**, on the hottest path of the server. Measured alone: 0.39 to 0.88 ns with 16 kinds of
  blocks, 0.46 to 0.99 ns with all of them. To be measured again as a whole tick, in a release build, with no mods:
  within 2% of Pumpkin without Weld, or the check moves out of the hottest callers.
- `has_tag`: the same check, then nothing for vanilla; a map lookup for modded ids (about 20 ns).
- Memory: as many bytes per modded state as Pumpkin's own; under 5 MB for 10,000 states.
- Loading: at most 1 s per package in a release build. Compiled packages aren't kept between starts on either server
  today; that would be shared code.
- **Weaving under 10 s**: 15 files in 5 to 10 s now, most of it the 16 MB file.
- Building after a change to `weld_api`: as long as `pumpkin-core` takes, over five minutes. This is what S1 helps
  with: code in its own crate has its tests in seconds.

### Bugs we could cause, and the tests

| | Bug | What the player sees | Test | Step |
|---|---|---|---|---|
| K1 | Pumpkin adds vanilla blocks or items and a count in Weld is old | wrong blocks everywhere | the build reads the counts and refuses a gap; unit: every vanilla id gives what it gave without Weld | P-2 |
| K2 | A lookup without a hook gets a modded id | a crash, or another block | a test that calls every public function of `pumpkin-data` that takes an id with a modded one; the list is compared at each update | P-2 |
| K3 | A lookup runs before `freeze` | a modded name isn't found, or a crash | the tables answer "none" until frozen; a debug check that no chunk was read before | P-2 |
| K4 | A chunk with a missing mod's blocks loads as air and is saved | a build is gone for good | the lifecycle rows, both formats; the file's bytes are the same after | P-3a |
| K5 | An unknown item is dropped, or doubled | gone at the next save, or free items | chest, frame, ground, player: mod out, split, moved by a hopper, mod back; the sum is the same | P-3a |
| K19 | A refusal uses another error, or comes before the update of an old chunk | the chunk is generated anew; an old vanilla world won't open | the error's kind in a unit test; worlds of an older version, Pumpkin's format too | P-3a |
| K21 | The join sends "finished" twice, or never | nobody can join | the two replies in both orders, with a resource pack, without Weld Client | P-6 |
| K20 | A number is saved instead of a name | another block after a new mod comes in | save with one order of mods, load with another; the scan | P-3a |
| K6 | `minecraft:mod:name` is written to a save or a packet | an item or block another program can't read | save and send everything, look for the pattern in the bytes | P-3a |
| K7 | Two tags with the same members mix | a mod's block in the wrong tag | unit: all 1,440 have an address of their own, the 122 empty ones too; a block added to `leaves` isn't in `pathfinding_leaves` | P-4 |
| K8 | A tag list read directly misses modded members | an axe that doesn't strip | the places are listed in a file; the build says when a new one appears | P-4 |
| K9 | A call into a mod is skipped by the "inside" mark | a machine stops now and then | the 1,000-call test with every function the interface has; skips are counted and logged | P-4 |
| K10 | A hook runs under a chunk's lock | the server hangs | each hook point reads and writes its own block in a test with a time limit | P-4 |
| K11 | "It happened" is told, then a plugin cancels | drops or points for nothing | a test plugin that cancels last; the mod must hear nothing | P-5 |
| K12 | An effect or attribute runs out of `u8` ids | wrong effect | counted at registration; refused by name | P-9 |
| K13 | The Pumpkin checked out isn't the one Weld was built for | a hook misses its place | the commit is pinned in `weld.toml` and the build warns about another; hooks and the tag step stop the build when the code isn't as expected | P-1 |
| K14 | A mod works on SteelMC and differs here | a maker gets odd reports | one set of test mods runs on both servers, and the logs are compared | P-4 on |
| K16 | A refused chunk stops the server | everyone is thrown out when somebody comes near | walk into one, force-load one, in debug and release | P-3a |
| K17 | A world is converted or upgraded before mods are loaded | their blocks are gone from the whole world | convert, force an upgrade, and open a world of an older format, with modded blocks | P-3a |
| K18 | `/reload` loses mods' data files | recipes gone until a restart | reload, craft | P-5 |
| K22 | A creature of a missing mod is skipped while loading | a tamed or named animal is gone for good | save one, one with a rider and one riding; mod out, chunk saved; mod back: all three as they were | P-3a |
| K23 | A biome lookup answers "plains" for a mod's biome | no ores, wrong mobs, wrong colours in some places only | every public function that takes a biome's id, with a modded one | P-10 |
| K24 | Weld's features change vanilla's land | a seed gives another world with Weld | the same seed with and without a mod that adds nothing: chunks the same, byte for byte | P-10 |
| K25 | Two generator threads use one of Weld's lists | a hang or a wrong ore | the lists are frozen before the first world and never written after | P-10 |
| K15 | A long `schedule_tick` is cut to 255 | a slow machine runs fast | delays of 255, 256 and 10,000 | P-4 |

### Build order

After 9g. Each step ends tested and usable. "Both" means the same test mod gives the same log on SteelMC.

| Step | What | Done when |
|---|---|---|
| P-0 | On SteelMC: `weld-api-core` with what knows no server, after the review's fixes and splits | SteelMC's tests pass unchanged |
| P-1 | The weaver: hooks in `const fn`s (one flag), statics for tags, a pinned commit for Pumpkin | Pumpkin's own tests pass, woven with no mods: **done**, see below |
| P-2 | The hook at the program's entry, side tables, items, names, the scan for id tables; a package loads and registers | `/setblock`, `/give`, `hello_wasm` on both; the whole-tick measurement |
| P-3a | Saving: the record, the question ("stop", "keep"), refused chunks (and Pumpkin's debug check), unknown items and creatures, every writer of names | the lifecycle table without "remove" |
| P-3b | "Remove": Pumpkin's own scan, change and check for its chunk formats, entities and players | the rest of it |
| P-4 | Block hooks, world functions, tags, drops, random ticks, kinds of blocks, shapes | `hello_wasm` and `ore_pieces` on both |
| P-5 | Events with 9l's, commands, permissions, saved data, settings, data files, recipe kinds, chest loot, advancements | `example_gems` without its screens on both |
| P-6 | Weld Client for 26.4.1 and the join | a real player sees and mines a modded block |
| P-7 | Screens, HUD, keys, client parts, extra slots | the polisher and the ring's slot work |
| P-8 | Block entities (9f) | the polisher keeps its items |
| P-9 | 9g's registries, as far as ids allow; armour, tools, food (9l) | a ruby set does what it does on SteelMC |
| P-10 | The world: ores, features, structures, biomes, dimensions | the gem caves and their dimension on both, vanilla's land unchanged |
| P-11 | Mobs, spawning, seats, riding | `example_gems` whole |
| P-12 | `mode = "api"` woven in; the documentation; the table of what works where; a review as SteelMC's | a release |

P-2 to P-5 need no client. P-6 is the first moment a player gets anything, and the one with the most unknowns, so **a
small trial of the join comes right after P-2**: one modded block, one real client. P-3b can wait until
after P-6 if players matter more than tidying up.

### What 9f and 9g can do now to make this easier

Nothing here stops either step; the first two are the ones that would be costly to change later.

1. **Say in the interface what a mod may rely on, not what SteelMC does.** For example 9f's "containers first, then
   the mod" and 9g's "a piece SteelMC doesn't do is refused": the rule belongs in the WIT file, the list of refused
   pieces in the server's part. Pumpkin has brewing, smithing and a loom, so its list is another one.
2. **Refuse by "this server can't", not "Weld can't".** Let `weld_api` answer from one table of supported calls, so
   that a package can also ask (`supports("block-entities")`) and do without.
3. **Give `schedule-tick`'s delay a stated range** and have Weld keep longer ones, here and on SteelMC.
4. **New files that need no server get none in their `use` lines**: 9g's enchantment reader and its tables of
   pieces, 9f's rules for slots and automation. That is most of what S1 would otherwise have to pull apart.
5. **The bundle names its Minecraft version** in the next format that changes anyway.
   And **9f's slots keep an item they don't know** as it was saved, instead of dropping it: the same rule as §6 here.
6. **Few ids**: 9g's effects and attributes should count on 8-bit ids on some servers: refuse by name when they run
   out, and never put a raw id in the interface or a save.

### P-1 as built (2026-12-23)

- **Hooks in `const fn`s**: `const = true` on an `[[inject]]`, for every kind but `tail` and `wrap` (they need closures).
- **Tags**: `[[servers.pumpkin.own_address]]` in `weld.toml` gives each of the 1,440 id lists a `static` of its own.
  Decided by Claude, not Sjims: it lives there and not in a mod, so it's applied and tested without mods too. It stops
  the build when the file's shape or the count isn't as expected.
- **SteelMC** is unchanged: its woven source is the same as with the weaver before, and it builds.

**What Pumpkin's tests showed.** `weld pumpkin check` said FAIL, and may again: some of Pumpkin's tests wait only a few
seconds of real time, so with all cores busy a few fail, others each time, in plain Pumpkin too. The full `pumpkin-core`
set (1,480 tests, 16 at once) on an otherwise quiet PC:

| | Passed | Failed |
|---|---|---|
| Plain Pumpkin | 1,472 | 8 |
| Woven, no mods | 1,473 | 7 |
| Woven, with `hunger_tweak` | 1,476 | 6 |

The 15 different tests among those failures passed 20 of 20 times in all three when run one at a time. So no failure
comes from the weaving, but no woven set of `pumpkin-core` came out without a failure either. The other crates' tests
gave the same results woven as plain.

**Not compared**, as they fail in plain Pumpkin on this PC: `pumpkin-world`'s
`saved_pump_chunk_waits_for_its_custom_biome`, and the three tests in `pumpkin-plugin-api/tests/component.rs`.

### Changes to other documents when built

`cross-cutting.md` §11 (points here), `later.md` ("Minecraft versions": one Weld Client per version), `client.md` (the
bundle's Minecraft version), `api.md` (which server has what), `README.md` here (the page table) and the repository's
(Pumpkin's state), `MODDING.md` ("Mods are per server" is then only true of woven ones).

### Questions, answered by Sjims (2026-12-23)

1. **When?** P-1 (the weaver) first, by itself. P-0 waits, since it changes the files 9f and 9g are changing; it comes
   right after 9g and the rest after 9h or later. Otherwise every later step is built twice.
2. **Which Pumpkin commit do we follow?** The newest on 2026-12-23, `782b55bc5`, and **we stay on it**: no monthly moves
   and no build against newer ones.
3. **Weld Client for two Minecraft versions at once?** Yes: one jar for each version a supported server uses, two at
   most.
4. **Players without Weld Client?** Not on Pumpkin.
5. **Ask Pumpkin's developers for changes?** No, now or later. So Weld itself patches what it needs: names for tags
   (P-1), the number of items (counted by the build), and the debug check that trips over a refused chunk (K16).
6. **A mod that uses something Pumpkin doesn't have?** Refused, saying what's missing, unless it can do without.
