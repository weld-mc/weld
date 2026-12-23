# 9f. Block entities: blocks that hold items and work on their own

**Built** (2026-12-23, 9f-1 to 9f-6; "As built" below has what differs), waiting for Sjims's tests in the game. Draft 5, the self-review and three review rounds folded in; round 3 found
it ready with its three points added, which are in. A mod's block can keep items and numbers, work while nobody has
its screen open, and be seen by several players at once. Both forms, one source. Built after 9e. Its place in the
outline: `api.md` §6.

Facts about SteelMC are from `steel-work` (upstream `b28464f2a`, woven), `steel-core/src` unless said; Weld's own
files are in `mods/steel/weld_api/src`.

### What exists today

- **The type registry** (`steel-registry/src/block_entity_type.rs`): a `BlockEntityType` is a key and a `'static` list
  of the blocks it accepts, checked by address. Open until the registry freezes; the blocks must be registered first.
  A block "has a block entity" when some type accepts it.
- **Making one**: the block's behaviour (`BlockBehavior::new_block_entity`, `behavior/block/mod.rs:1196`) or, for a
  saved one, a factory per type (`BlockEntityRegistry::register`, `block_entity/registry.rs:57`), a plain `fn` that
  gets world, position and state. The registry is filled inside `init_block_entities`' closure from
  `BlockEntityRegistry::new()`.
- **The trait** (`BlockEntity`, `block_entity/mod.rs`): `load_additional` and `save_additional` (NBT), `tick`,
  `pre_remove_side_effects` (where containers drop their items), `container_ref`, item components in and out
  (`apply_implicit_components`, `collect_implicit_components`), `get_update_tag` (what clients see). It keeps no lock
  over the whole entity; each part has its own.
- **Ticking**: the behaviour picks a ticker by state (`get_block_entity_ticker`, `:1229`); the world runs them one
  after another in its own tick (`world/block_entity_ticker.rs:174`), only in ticking chunks.
- **Containers** (`inventory/container/mod.rs`, `inventory/lock.rs`): a `ContainerRef` with an owner tells the block
  entity about a change after all container locks are released, which marks the chunk unsaved and updates comparators.
  `get_mut` skips that telling. `lock_all` locks several in a fixed order. Slots per side (`slots_for_face`) exist,
  but **nothing uses them yet: there are no hoppers or droppers in SteelMC**.
- **Saving**: per block entity the type's key and NBT (`chunk_saver/format.rs:446`). A known type on a block it
  doesn't accept is **dropped with a warning** (`chunk_saver/storage/entities.rs:249`); an unknown type keeps the
  whole chunk on disk (Weld's `load.rs`).
- **A block without its entity** (placed before the mod had one): `World::get_block_entity` makes it when asked
  (`chunk/full_chunk/mod.rs:1097`); until then it doesn't tick.
- **Clients**: the chunk packet lists *every* block entity with its type's number (`full_chunk/mod.rs:1893`), one
  encoded packet shared by all players (`player/chunk_sender.rs`). Vanilla 26.3 reads that number through the registry
  (`ClientboundLevelChunkPacketData$BlockEntityInfo`, `ByteBufCodecs.registry`): **an unknown one is a decode error
  and a disconnect**.
- **Pistons** don't move blocks with a block entity (`piston/base.rs:219`). Clients work out piston moves themselves
  and Weld Client's blocks have no block entity.
- **Weld's side**: `vanilla_behavior()` of a block with a block entity is refused (`lib.rs:1049`). A screen's slots
  are a container of the menu's own and go back to the player on close (`menus.rs`, `b.drain`); its `on_tick` runs
  once per player looking. `reg.block_data` (9c) keeps values per block, in Weld's side files. Package random ticks
  are batched per world tick (`hooks.rs:929`). 9a's loot reader refuses `copy_components` beyond the name (36 vanilla
  tables), `copy_state` (8), `location_check` (2) and `dynamic` (1).

### Options

**How a mod describes it**

| | How | For | Against |
|---|---|---|---|
| D1 | A block entity type of its own (`reg.block_entity(..)`) with slots, tied to a block and to a screen | Minecraft's own three parts | the slots are written twice (screen and entity), and three things must be tied together |
| D2 | **The block keeps what its screen shows: `.keeps(polisher)`**; slots without a screen are named on the block | one new word turns 8c's polisher into a machine; a slot is described once | a slot has two possible places: on the screen if drawn, on the block if not |
| D3 | Woven mods implement SteelMC's `BlockEntity` trait | everything SteelMC has | not for packages; a page of code. Stays possible for woven mods, as today |

**Chosen: D2.** The rule for the two places: *what a player sees is on the screen, what they don't see is on the
block*; a name can't be in both.

**Types**

| | How | For | Against |
|---|---|---|---|
| T1 | A type per block (`example_gems:ruby_polisher`) | as vanilla | a second name for the save: a renamed block needs a renamed type, the content list and the removal must learn types |
| T2 | **One type, `weld:block`, that accepts every such block** | a rename, a removal and the client's registry have one thing less; the block's own name says what it is | `/data` shows `weld:block` as the id |

**Chosen: T2.**

**When packages tick**: a call per block (1 to 2 µs each, 7a), or **one call per mod with the list, at the end of the
world's block entity ticks** (as random ticks). **Chosen: the list.**

### Chosen design

```rust
let polisher = reg.menu("polisher")
    .slot("input", 56, 35).accepts("example_gems:ruby")
    .slot("output", 116, 35).take_only()
    // ... as before: inventory, shift-clicks, the progress bar, the button
    .on_button(|ctx, _| if ctx.data("progress") == 0 && ctx.count("input") > 0 { ctx.set_data("progress", 1) })
    .register();

reg.block("ruby_polisher")
    // ... looks, strength, drops, as before
    .keeps(polisher)                       // the items and the bar belong to the block: they stay, everyone sees the same
    .on_block_tick(|ctx| {                 // runs with or without anyone looking
        match ctx.data("progress") {
            0 => ctx.sleep(),                                                   // nothing to do until something changes
            _ if ctx.count("input") == 0 => ctx.set_data("progress", 0),        // the ruby was taken out
            n if n < POLISH_TICKS => ctx.set_data("progress", n + 1),
            _ => if ctx.convert("input", 1, "output", "example_gems:polished_ruby", 1) { ctx.set_data("progress", 0) }
        }
    })
    .register();
```

`on_used` is gone from the polisher: a block that keeps a screen **opens it by itself** when used (after `on_used`, if
the mod has one and it passes), titled with the block's name, or the name it got in an anvil. A player without Weld
Client gets a chat line instead.

**New on the block builder** (both forms):

| Call | What it does |
|---|---|
| `.keeps(menu)` | the screen's slots and bars are the block's. One screen per block; several blocks may use the same screen |
| `.slot(name)`, `.slots(name, count)` | slots without a screen (a pedestal, a buffer), then `.accepts`, `.accepts_tag`, `.take_only` as on screens |
| `.number(name, max)` | a number without a bar, 0 to `max` (32 bits; a bar's max stays 32,767) |
| `.on_block_tick(\|ctx\| ..)` | every tick while awake |
| `.keeps_items_when_broken()` | a shulker box: the drop holds the items; it can't go inside another such block |

**New on the screen builder**: `.slots("items", 8, 18, 9, 3)`, a grid of 9 by 3 in one call; `accepts` and routes work
on the group as a whole, and its slots are `items.0` to `items.26`.

**`BlockContext`** (what `on_block_tick` gets; the same slot calls as `MenuContext`): `item`, `count`, `remove`,
`insert`, `move_items`, `data`, `set_data`; `slots("items")` (the names in a group); `pos`, `state`, `world`,
`block_at`; and

- `convert(from, n, to, item, m)`: takes `n` from one slot and makes `m` of `item` in another, both or neither (review
  1: every machine needs it, and by hand it's easy to make free items). `MenuContext` gets it too.
- `cooked("smelting", slot)`: what the item in a slot becomes, in how many ticks (also `blasting`, `smoking`,
  `campfire_cooking`), and `fuel_ticks(slot)`: a furnace in ten lines, with mods' recipes and fuels counted.
- `sleep()`: no more ticks until something else changes a slot or number, the block is used, a neighbour changes, or
  the chunk loads again; `sleep_for(n)`: the same, but at most `n` ticks. Whoever forgets it only pays for the ticks.
  Reading a slot isn't a change, nor is what the tick itself does (review 1).
- `viewers()`: how many players have its screen open (a lid, a sound).
- `set_signal(Some(0..15))`: what comparators read from now on; without it, how full it is, as a chest.

`UseContext`, `NeighborContext` and the scheduled and random `TickContext` get `ctx.kept()`: the same calls for the
block itself, or none for a block that keeps nothing. Not `on_placed`: it runs on *every* change of the block's state,
and before a crate's items are back in it (review 1).

**Between a player and the block**, on use and in screens (`UseContext` and `MenuContext`): `put_held(slot, n)` moves
items from the hand into a slot, `give(slot, n)` from a slot to the player. They move the real stack, enchantments and
all, at once, and answer how many moved: as many as fit (review 1: `insert` makes new items from a name, so a pedestal
built with it would strip a sword's enchantments; review 2: at once, so the answer is true and a swap is possible:
look at `held()` first, as given items may land in the empty hand). In creative the hand keeps its items, as
everywhere. A pedestal:

```rust
.slot("shown").on_used(|ctx| {
    let kept = ctx.kept().unwrap();
    if kept.count("shown") > 0 { ctx.give("shown", 1); } else { ctx.put_held("shown", 1); }
    Used::Handled
})
```

**Screens of a block**: `on_button` acts on the block's slots. A screen that a block keeps can't have an `on_tick` (it
would run once per player looking, so two players would double the speed): a registration error that names
`on_block_tick`. `reach_from_block` is implied, and it's valid only for that very block entity, not for a new block of
the same kind in its place (`ContainerRef::still_valid`, `lock.rs:190`; review 1). Opening it from any other block
with `open_menu` is refused. A screen no block keeps works as in 8c.

**Between blocks**: `world.move_items(from, to, item, n)` moves up to `n` items from the container at one position to
the one at another, chests and other mods' blocks too, after the hook returns (`item` may be left out). It follows the
rules for automation: into slots whose `accepts` allows the item, out of `take_only` slots if there are any, else out
of all. The same rules answer SteelMC's `can_place_item_through_face` and `can_take_item_through_face`, so hoppers get
them when they come. The side is the one where the two touch; for two that don't, in from above and out from below, as
a hopper (a furnace's slots depend on it; review 2). It can't say how many moved, since it happens later. Energy and
fluids are numbers (review 1): `world.number(pos, name)` reads one anywhere, and `world.move_number(from, to, name,
n)` moves up to `n`, as far as the other's max. Reading another container's *items* inside a hook isn't offered: it
could wait forever (bug F3).

**Values of any other type** stay with `reg.block_data::<T>()` (9c), the one place for them, also at these blocks.

**How it's stored.** One Rust type, `WeldBlockEntity`: SteelMC's base, its `ContainerProperties` (name and lock), and
one container behind a `ContainerRef` owned by the base. The numbers lie beside it, readable without its lock, but
written only under it, so a save never has the one without the other. NBT, by name so that a mod can reorder its
slots:

```text
{ slots: [{slot: "input", at: 0, item: {id, count, components}}, ..], numbers: {progress: 12}, signal: 7, CustomName, lock }
```

An entry for a slot this version of the mod doesn't have is **kept in the NBT** and dropped as items when the block is
broken, with everything else.

**Registering**: after all blocks (in the late pass) Weld registers `weld:block` with the blocks that keep something,
also when there are none: an unknown type would keep old chunks on disk (review 2). A `tail` hook on
`BlockEntityRegistry::new` adds its factory, which finds the block's layout from the state. `ModBlockBehavior`
(`adapter.rs`) answers `new_block_entity`, `get_block_entity_ticker`, `use_without_item`, `has_analog_output_signal`,
`get_analog_output_signal`, `fits_inside_container_items` and, for the comparator update when it goes,
`affect_neighbors_after_removal`. The block's push reaction becomes "blocked", on the server and in the bundle, so
clients agree with pistons.

**Locks: containers first, then the mod, and everything else after both are let go.** Every hook with a container goes
through one function (review 1; a hang here is F3):

1. lock the block's container (with a player: their inventory too, as `lock_all_containers_with` does,
   `menu/behavior.rs`; a package's list of ticks: all of theirs, in SteelMC's order, `lock_storage`), then **check
   that the block entity is still there**, else stop (review 2),
2. enter the mod, the guard lent to the context. **Nothing in any context, events' too, locks a container or a
   player's inventory while inside a mod**: packets of several players are handled at once (`server/run_loop.rs`), so
   one player using a pedestal while another hits them could wait for each other forever (review 3). To change for it:
   held items are read before entering (`events.rs:113, 188`, both hands for `EntityView::held`,
   `player_breaks.rs:65`), and `give` is delivered after leaving (`events.rs:326`, `keys.rs:239`, `messages.rs:275`,
   the packages' `deliver`),
3. leave the mod and let go of the containers,
4. tell the owners what changed, then do what the hook asked for: `move_items`, `move_number`, the world's changes,
   `open_menu`.

A screen's hooks arrive with its containers already locked, and without the player's inventory if the screen doesn't
show it. So `run` first lets go of them (`guard.run_unlocked`), and in there each press, and `on_tick`, takes its own
locks (`lock_all_containers_with`) and goes through all four (review 3). A press after one that removed the block does
nothing. `menu_removed` does the same, with no lock around it.

So a screen hook's world changes, which 8c applies while the containers are still locked, now come after; that was
safe only while a container was the menu's own. A button that removes its own block would otherwise wait for itself.
`open_menu` answers at once whether it can open, and opens in step 4, since opening locks the containers. "What
changed" is found by comparing, not from `with_slot`, which says "changed" on a read too. A changed slot or signal
tells the owner (`set_changed`: unsaved, comparators); a changed number only marks the chunk unsaved, or a working
machine would make its chunk's packet anew and search for comparators every tick.

**Package ticks**: `on_block_tick`s of packages are collected during the world's block entity ticks and run at their
end (an `after` hook on its call in `world/mod.rs:613`, where the world is at hand), one call per mod. A block that
was removed meanwhile is skipped, checked again once its container is locked.

**Breaking.** Normally the items spill, as a chest's. For `keeps_items_when_broken` there is **one place where the
items leave** (review 1): when the entity goes (`pre_remove_side_effects`: a player, creative, an explosion, a mod's
`set_block`), a block with an item or a number above 0 in it drops one block item with everything inside, and marks
itself as having done so. The block's drops then leave out the block's own item, after `on_drops` and the loot events:
before that moment (an explosion) because it's filled, after it (a player) because of the mark, read from the entity
SteelMC hands on (review 2). Other drops stay. An empty one drops what it's declared to.

- `World::destroy_block` (`/fill .. destroy`, a mod) empties any container itself before removing the block
  (`level_effects.rs:348`); a hook makes it pass over such a block (review 2).
- Plain `/setblock` and `/fill` skip all of this for every container (`UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`): the
  items are gone, as a vanilla chest's. Not changed.

The item holds them as `minecraft:container`, which shows them in the tooltip and which the removal reads; its name;
and in `minecraft:custom_data` the slot of each by name, the numbers, the signal, the lock and the entries of dropped
slots, so a crate in a chest survives a mod's update too.

**Several players**: each has a menu over the same container; bars are copied from the block to each menu's data slots
every tick.

**Loot** (9a's refused pieces). Weld's own reader first learns to use the entity SteelMC hands it
(`BlockLootContext::block_entity()`): `loot.rs:510` asks the world, where a block a player broke is already gone
(review 1, in 9f-1). Not everyone hands it over (`World::destroy_block` doesn't), so: the one handed over, else the
world's at that position; the same for "filled or marked" above (review 3). Then: `copy_components` from a block
entity with any list, through `collect_components()`; `copy_state`; `location_check` for blocks. `dynamic` (a
decorated pot's sherds) stays refused: SteelMC has no decorated pot entity. Each vanilla table that becomes readable
is compared with SteelMC's own result in 9a's test.

**Items shown on the block** (a pedestal, a cutting board, the polisher's ruby): `.shows("input", 0.5, 1.0, 0.5)` then
`.size(0.5)`, `.flat()` or `.spins()`. Weld Client draws it. The server sends only the shown stacks, in the block
entity's update tag, when they change.

**What Weld Client needs**

| Part | Weld Client | Bundle format |
|---|---|---|
| keeping, ticking, screens | the block's push reaction, for pistons (review 2: the bundle has none today); a block that opens a screen counts as "used", so the click isn't also predicted as placing a block (format 8's flag). `weld:block` is **left out of chunk packets** (an `after` hook on `get_all` in `extract_chunk_data`) | 9 |
| `.slots(..)` grids | the group in a screen's slots and routes, one range as the server's | 10 |
| `.shows(..)` | the type `weld:block` in its registry (its number checked, as for menus), a variant of each block class that has a block entity (vanilla only makes one for an `EntityBlock`; review 2), chosen by a flag per block, and one renderer | 11 |

`weld:block` is in chunk packets only when some block shows items. With `require_companion = false` it never is, nor
in update packets (`get_update_tag` is none), so players without Weld Client aren't disconnected; items then aren't
shown to anyone, with a line in the log.

**WIT** (`weld:api@0.1.18`): on `block-builder`: `keeps`, `slot`, `slots`, `accepts`, `accepts-tag`, `take-only`,
`number`, `on-block-tick`, `keeps-items-when-broken`, `shows`; on `menu-builder`: `slots`; a resource `kept` with the
slot calls, `convert`, `cooked`, `fuel-ticks`, `sleep`, `sleep-for`, `viewers`, `set-signal`; `kept: func() ->
option<kept>` on the block contexts; `convert`, `cooked`, `fuel-ticks`, `give` and `put-held` on `menu-context`, the
last two on `use-context`; a resource `block-context` (`kept`, `pos`, `state`, `world`, `block-at`); `move-items`,
`number`, `move-number` on `%world`; the export `call-block-ticks: func(ticks: list<tuple<u32,
borrow<block-context>>>)`.

### Execution context, failures

| Where | Thread, locks | A failure |
|---|---|---|
| Registering | main, before the freeze | a registration error with the others |
| `on_block_tick` | the world's tick thread; the block's container, then the mod | the mod's failure rule; slot changes already done stay (each is whole), queued world changes are dropped. Ticks count toward the mod's per-tick budget |
| A mod that is off | | no ticks, screens close; the items stay in the block, and breaking it drops them (Weld's code, not the mod's) |
| Loading | chunk loading threads; no mod code | an unknown item keeps the chunk on disk (`load.rs`); a damaged entry: a warning, the rest loads |
| Saving | the chunk saver; the container's lock, briefly | none |
| Breaking | wherever the block is broken, also inside applied world changes; no mod code | none; a screen still open is no longer valid and closes |
| `give`, `put_held` | in the hook, both inventories already locked | each happens whole, also when the hook fails after it; in a package none of a failed hook's slot changes happen, as today. Only changed slots are written back, through `set_item` |
| `move_items`, `move_number` | after the hook, no mod lock; both containers locked in order | a full or missing one: nothing moves. A failed hook: neither happens |

### Data lifecycle

| Change | What happens |
|---|---|
| A block starts keeping things (the polisher, in old worlds) | when a chunk is loaded (`post_process_generation`, `chunk_holder.rs`, before the pending entities) Weld looks for such blocks in its palette and makes the missing entities, so they tick. To check when building: that saved chunks pass there too |
| A slot is added, moved or given other rules | saved items stay; one that no longer fits `accepts` can be taken out |
| A slot is renamed, dropped, or a group shrinks | its items stay in the NBT and drop when the block is broken |
| A number's max shrinks | cut to it |
| The block is renamed (`migrate_rename`) | nothing else to do (T2) |
| The block stops keeping things | SteelMC would drop the items with a warning. The content list notes `keeps = true` per block; the start asks as for removed content, and says how many items |
| The mod is removed | its blocks go with their entities (`convert.rs` already does this); its items inside chests and other mods' blocks go by the stack rule: `slots` entries are holders of `item` |
| A crate as an item, in a chest | its slots are matched by name when it's placed; items of a slot that's gone spill there. The removal already reads `minecraft:container`, and the names go by position with it |

### Performance budget

- A block without `on_block_tick` has no ticker: nothing.
- A sleeping block still passes SteelMC's own checks per ticker (the chunk's state, a block lookup): aim under 100 ns,
  so 10,000 sleeping under 1 ms. Measured in 9f-2; if it's more, a sleeping block's ticker is taken off the list
  (review 1).
- An awake one: under 0.5 µs woven, under 2 µs in a package, plus the mod's own work: 1,000 working polishers about 2
  ms a tick. A bench with 1,000, both forms.
- A chunk without such blocks: one palette check at load.

### Bugs we could cause, and the tests

| # | Bug | Consequence | Test | Step |
|---|---|---|---|---|
| F1 | A change through `get_mut` doesn't mark the chunk unsaved | items lost or doubled after a restart | unit: button, tick and `kept()` changes each mark it, numbers too; in game: polish, restart | 9f-1 |
| F2 | A kept screen still returns its items on close | doubled items | unit: open, close: the slots keep them, the player gets none | 9f-1 |
| F3 | A container and the mod, or the same container twice, are locked in the wrong order | the server hangs | unit: a button that removes its own block with a comparator beside it, pressed twice; two players on two threads, one using a pedestal while the other hits them, with a damage handler that reads the held item; a screen's tick against a block's tick on two threads, 10,000 times; a debug check that no container or inventory is locked inside a mod | 9f-1, 9f-2 |
| F4 | An unknown type number reaches a client | disconnected near a polisher | unit: the chunk packet has no `weld:block`, and a block without `.shows` has no update tag; in game: join next to one | 9f-1 |
| F5 | The screen of a broken block still works, also when the same block is put back | items put into nothing, or doubled | unit: break it (and place a new one) with the screen open, then click, shift-click and press | 9f-1 |
| F6 | Two players: the machine runs twice as fast, or their bars differ | unfair, confusing | unit: two menus, one speed; in game with a friend | 9f-2 |
| F7 | A block sleeps through a change, or a read keeps it awake | a machine that stands still, or costs | unit: each thing that wakes it, each that doesn't | 9f-2 |
| F8 | Renamed or removed slots lose items | items gone after a mod update | unit: load an old layout's NBT, save, break: all items there; the same with a crate item | 9f-1, 9f-4 |
| F9 | The forms differ in when a tick's changes are seen | a package machine behaves differently | unit: the polisher in both forms, tick for tick, 200 ticks | 9f-3 |
| F10 | A removed mod's items stay in another mod's block, or a cleaned entry has no item | a chunk that won't load | unit: `convert.rs` on `slots`; verification as 7f | 9f-2 |
| F11 | Clients think a piston can push it, or predict placing the held block when it's used | a ghost block | in game: a piston against a polisher; use it with a block in hand | 9f-1 |
| F12 | `move_items` or `move_number` breaks `accepts`, or loses some when one side is full | wrong or lost items | unit: against a chest, a furnace, a full block, itself; the sum stays the same | 9f-4 |
| F13 | A shulker-like block goes in itself | endless nesting, huge saves | unit: refused by slots, `insert`, `put_held` and `move_items` | 9f-4 |
| F14 | Client and server fill a grid differently on shift-click | flicker | JUnit and unit: the same cases, a group as one range | 9f-4 |
| F15 | A loot piece gives other drops than SteelMC | wrong drops | 9a's comparison for the tables that open up | 9f-5 |
| F16 | Shown items lag, stay after breaking, or tell players what's in other slots | wrong picture, a leak | unit: only shown slots in the update tag; in game | 9f-6 |
| F17 | The type's number differs on the client | disconnect | the number check at the bundle, as M1 | 9f-6 |
| F18 | A filled crate's items are lost or doubled when it's broken | lost items, a way to copy them | unit, one per way: right tool, wrong tool, creative, an explosion, `set_block`, `destroy_block`, `/fill .. destroy`, `on_drops`, `Loot::nothing()`, only a number inside: each item exists exactly once; plain `/setblock` drops nothing | 9f-4 |
| F19 | `give` or `put_held` loses components, or half of it happens | a stripped sword, a copied item | unit: an enchanted sword there and back; a full inventory; a swap; creative; a hook that fails after it | 9f-4 |
| F20 | A machine makes items from nothing | free items | unit: Example Gems' polisher: press with an empty slot, take the ruby out halfway, a full output | 9f-2 |

### Build order

1. **9f-1: keeping**: slots, numbers, `keeps`, `kept()`, the screen, the lock rule, saving, breaking (bundle 9). The
   package form gets a real `keeps` already (built: Example Gems is compared in both forms); the rest of 0.1.18 comes
   with 9f-3. *In game*: put
   rubies in the polisher, close, walk away, come back; restart; break it. (Polishing itself stops for this step.)
2. **9f-2: working**: `on_block_tick`, sleep, comparators, `convert`, polishers from old worlds, removal. *In game*:
   it keeps polishing while closed; a friend looks too; a comparator beside it.
3. **9f-3: the package form** (WIT 0.1.18, batched ticks). *In game*: the same with Example Gems as a package.
4. **9f-4: storage and moving**: `.slots` grids (bundle 10), `keeps_items_when_broken`, `put_held`, `give`,
   `move_items`, numbers between blocks, `cooked` and `fuel_ticks`. *In game*: a Ruby Crate with 27 slots that keeps
   its items when broken; a polisher that takes rubies from the crate beside it.
5. **9f-5: loot**: the refused pieces. *In game*: a named chest-like block from a data file; tall grass from a file.
6. **9f-6: shown items** (bundle 11). *In game*: the ruby lies on the polisher. Then the release.

### As built: 9f-1 to 9f-3, keeping and working

- As designed. The package form got a real `keeps` in 9f-1 already, so both forms were compared from the start; the rest
  of WIT 0.1.18 came with 9f-3.
- A press on a button waits for the menu's own turn, as before, and then takes its own locks; one still waiting when the
  screen closes runs then.
- A sleeping block notices a changed item by comparing with what it fell asleep with: SteelMC asks for the items "to
  change" also to look.

- **Measured** at full optimisation (2026-12-23, `block_tick_timing`, one run with other builds going): asleep 171 ns,
  awake 2.1 µs per block. **Both miss the budget** (100 ns, 0.5 µs): 10,000 sleeping blocks are 1.7 ms a tick, 1,000
  working ones 2.1 ms. The awake one changes its comparator signal every tick, which few machines do. Not split up yet
  into SteelMC's part and Weld's. Left for later: measure on an idle computer first, then take sleeping blocks off
  the ticker list if it's still needed (review 1's way out).

### As built: 9f-4, grids, crates and moving

- **Every slot call takes a grid's name as well as a slot's**: `count("items")` is the whole grid's, `insert("items", ..)`
  fills started stacks first, then empty slots, as a shift-click does.
- **`send_to_viewers(channel, body)`** (new, on the slot calls): a message to the client parts of the players who have the
  block's screen open; Example Gems' sparkle uses it.
- **The items a crate loses its slots for** (a mod update) drop loose when it's broken, beside the filled crate.
- **A hook's own `move_items` doesn't wake its block**, so `sleep_for(20)` in a machine that pulls is once a second. A
  number that changed does.
- **A screen kept by one block that holds its items and one that doesn't** refuses shulker boxes on the client for both.
- An item copied with Ctrl and the middle button has the items only for a block whose item holds them; any other has its
  name and lock (vanilla copies a chest's items too). A loot file could otherwise double them.

### As built: 9f-5, loot files

- **`copy_components`** with any list, without one, and with `exclude`, from the block entity only. SteelMC lists an empty
  container's empty slots; those are left out, or an empty box wouldn't stack with a new one. The name alone still runs
  exactly what SteelMC runs.
- **`copy_state`** checks at the start that the block has the properties.
- **`location_check`** reads `block` (one, a list or a tag, and `state`) with an offset. Any other key of a location is
  refused by name.
- **Tall plants** (found when building): SteelMC asks for a block's drops after it's gone, and the other half of a tall plant
  goes with it, so vanilla's table would always find it missing. Just before a player breaks a block, Weld notes what
  stands at the offsets the read tables look at; only that block's own drops see it. So a plant drops once, whichever
  half is broken.
- **The test**: 1,200 of vanilla's 1,201 block tables read now (all but the decorated pot). Where SteelMC's own can't run,
  only that Weld's does is compared; what they give is checked by tests of their own.

### As built: 9f-6, shown items

- `.shows(slot, x, y, z)`, then `.size`, `.flat`, `.spins`: the point is where the item **rests**, whatever its shape, so
  `y = 1.0` is always "on top". 32 per block at most, within -1 to 2 blocks.
- The light is that of the block the point is in, as a solid block is dark inside.
- Told at the end of a tick in which someone had the items in hand, if a shown stack differs from what was told last.
  Such a block has a ticker, also without an `on_block_tick`.
- **`require_companion = false`**: nothing is shown, with one warning. Once it was off, it stays so until a restart, as a
  player without Weld Client may still be there.
- The bundle has the number of `weld:block` (`vanilla_block_entity_types`); Weld Client refuses to start a server's
  content when its own count differs (bug F17).

### Changes to other documents when built

`api.md` §6's 9f row links here, its loot table's "for 9f" notes are updated, its decision log gets D2, T2 and the
lock order; `client.md` gets formats 9 to 11; `removal.md` the `keeps` flag.

### Open questions

1. **Does a kept screen open by itself when the block is used?** Recommended: **yes**; a mod that wants something else
   answers in `on_used`.
2. **Show items on blocks in 9f, or later?** It's the only part that needs a drawing in Weld Client, and pedestals,
   cutting boards and display cases need it. Recommended: **in 9f, as the last step**.
3. **When a mod update drops a slot that still has items: keep them hidden until the block is broken, or drop them on
   the ground when the chunk loads?** Dropped items vanish after five minutes if nobody is there. Recommended: **keep
   them**.
4. **Copying a vanilla chest or furnace whole** (`vanilla_behavior()` of a block with a block entity): stays refused;
   `.keeps` and `.slots` cover it in a few lines, and SteelMC's own types accept only their own blocks. Recommended:
   **yes, stay refused**.
