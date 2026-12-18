# Phase 2 step 7: world writes, reacting hooks, events and loot

Status: **review rounds 1-4 and the injection spike folded in** (2026-12-12; round 3: 7/10, round 4 (narrow, on the changed parts): 7.5/10, nothing critical, ready to build 7a). Round 1 rated the draft 6/10
(two critical, ten important problems), round 2 also 6/10 (two of round 1's fixes didn't work: both were injection
spots, so per the method they were settled by a spike in real SteelMC instead of a third paper round); every point
was checked in the code. Fixes are marked "(review 1)", "(review 2)" or "(spike)". Builds on `wasm.md` §4 (hooks), §5
(threads, re-entry and world writes) and §6 (failures), which already decided the lock, the marker and the write
queue; this page adds what step 7 needs on top and the build order. Claims about SteelMC carry `file:line` in
`steel-upstream` at `b28464f2a`; Weld paths start with `weld_api/`.

## Goal

A mod can **change the world** from its hooks, **react** to what happens to its blocks (placed, neighbour changed,
ticks), **listen to the game** (a player breaks or places a block, joins, leaves), and **change loot** anywhere:
the drops of blocks it doesn't own, and every loot table's output. All of it the same in the woven and the
WebAssembly form, so one source still builds both (6e). The example: `ore_pieces` (Sjims's idea). Also fixed:
the known gap where wrong-tool mining of a block with declared loot still counts the mined stat and hunger.

## The parts

| Part | What it is | Where it runs | Built in |
|---|---|---|---|
| 0. Weld: arguments for `before`/`after` | `fn_args` and `call_args` give those hooks the function's and the call's arguments (built and spiked) | the weaver (build time) | 7a |
| A. World writes | `set_block`, `schedule_tick`, `drop_items` from a hook, queued and applied after it returns, within SteelMC's update limit | the hook's caller thread | 7a |
| B. Reacting block hooks | `placed`, `neighbor_changed`, `scheduled_tick`, `random_tick` | world tick workers, the neighbour updater | 7a |
| C. Game events | before/after a player breaks a block, after a player places one, after a player joins or leaves | packet handling and the player tick (break, place); the async main loop (join, leave) | 7b |
| D. Loot | a "loot generated" event over every table and every declared `Loot`; changing other blocks' drops; `blocks().with_tag(..).each` | wherever loot runs; registration | 7c, 7d |
| E. The wrong-tool gap | the mined stat and hunger only with the correct tool | `destroy_block` | 7d |
| F. `ore_pieces` | the example mod, `mode = "api"`, both forms | | 7e |

Everything enters a mod through the one door that exists (`ModRef::enter`, `weld_api/src/hooks.rs:575`): the
marker check, the mod's lock, "switched off" re-check, the epoch deadline, the per-tick budget, `on_mod_failure`.
Nothing in this step adds a second way in.

## Interaction map

| | World writes | Reacting hooks | Events | Loot |
|---|---|---|---|---|
| **World writes** | two mods' queues on one thread apply in call order | a write runs `on_place` **inside** `set_block` (nested, review 1): bounded by SteelMC's update limit, carried through (review 3) | before-event handlers can't write (they'd be undone by the action, review 1) | `on_loot` can't write |
| **Reacting hooks** | | a `placed` hook writing its own state recurses until the update limit runs out; then its writes stop, as vanilla's updates do (review 3) | a hook's write is a world change, not a player action: no player events | `random_tick` that breaks a block runs loot and its event |
| **Events** | | | a cancelled break must resync the client on both break paths (review 1), block-entity data included (review 2) | the after-break event fires when the block is removed, before its loot (review 2) |
| **Loot** | | | | each roll fires the event once: nested tables, `Loot::like` and `Loot::current()` don't fire it again (review 1); the event is frequent (a chicken laying an egg is a roll, spike) |

## Rules for mod code (new in this step)

1. **No API reaches a lock SteelMC holds around a hook or event.** Known ones (review 1): `player.block_breaking`
   is held around `destroy_block` (`player/game_mode/block_interaction.rs:99-129`); a loot roll holds the world's
   or the sequence's random stream (`loot/world_random.rs:20-32`). A later API that would reach one (teleport and
   respawn reset `block_breaking`, `player/lifecycle/spawn_sync.rs:82`; generating loot) must queue instead.
2. **Inside any mod call, no other mod code runs** (the marker, `wasm.md` §5); when it skips a hook or event,
   Weld logs it once per mod and hook (review 1: it was silent).
3. **Writes apply after the call** (A); reads in a call don't see that call's writes.

---

## 0. Weld: arguments for `before` and `after` (review 1, redone after review 2, spike)

Review 1 found the after events and the vanilla-drops wrapping inexpressible: `before` gets only `self`, `tail`
and `after` only the result (README "Injections"). Round 1's fix (`args = true` on `tail`: the enclosing
function's arguments at the end) failed review 2: arguments are often moved inside the body (`place_with_policy`
moves `context` and its `impl FnOnce` arguments, `behavior/items/block_item.rs:87,92,128`), so lending them at the
end doesn't compile, and what events need is often a local, not an argument.

**Built instead** (Weld `src/inject.rs`, unit-tested, `before_and_after_can_get_the_function_and_call_arguments`):

- `fn_args = true` on `before`/`after`: the hook also gets `&` to each of the function's arguments **at that
  call**. An argument moved earlier is rustc's own build error at that spot.
- `call_args = true` on `before`/`after` of a call: the call's arguments are evaluated once into locals
  (`let __weld_a0 = …;`), the hook gets `&` to each, and the call uses the locals. Refused when the call's receiver
  contains a call (the arguments would then run before it, changing the order). Hook order: `self`, function
  arguments, call arguments (and for `after`, `&mut` the result last).
- **Plain names and literals stay in place** (review 3, to build in 7a): an argument that is just a variable or a
  literal isn't moved into a local; the hook gets `&name`. That keeps all three of step 7's spots free of the
  limits below.
- **Limits of `call_args`** (review 3, documented in the README with tests): a moved argument's temporaries now end
  at its `let` (a lock guard inside an argument is released earlier); with `before`, an argument's side effects run
  before a cancel; a `&mut` argument is moved, not reborrowed; a closure argument loses its expected type; with
  `after`, a non-`Copy` argument moved into the call can't be lent. And **another injection on the same call**
  (another mod's `call_args`, or any edit inside a moved argument) is refused by the weave with a clear message,
  so "several mods change one call" holds only without `call_args` on a moved argument.

**Spike** (2026-12-12, a throwaway woven mod, real SteelMC at `b28464f2a`, weld-dev build, Sjims played it): every
spot below wove (each with `count = 1`), compiled, and fired in game: placing stone and a torch (with the placed
state and the player), breaking stone by hand (no stat line, no loot) and with a pickaxe (both stat lines through
the wraps, then `blocks/stone` loot), pig loot, leaving. The registry hooks fired at startup, and `set_behavior`
saw Weld's modded blocks first (call 0) and vanilla's after (`minecraft:gold_ore`, call 25), as review 2 said.

---

## A. World writes (the write queue)

### What exists today

- Hooks get contexts with reads only. The queue was designed in `wasm.md` §5 and left for this step.
- SteelMC's behaviours write directly: `world.set_block(pos, state, UpdateFlags::UPDATE_ALL)` (e.g.
  `behavior/blocks/redstone/redstone_ore_block.rs:88`). Lock state at the reacting-hook sites: random ticks drop
  the section guard first (`chunk/full_chunk/mod.rs:230-243`); scheduled ticks hold only an `Arc` batch
  (`chunk/chunk_map/scheduled_ticks.rs:51-61`); neighbour updates come from the collecting updater's outer loop
  (`world/block_updates/mod.rs:665-667`).
- **`on_place` runs inside `set_block`** (review 1): `set_block` → `with_full_chunk` closure →
  `set_block_state` → `on_place` (`world/block_updates/mod.rs:202-207`, `chunk/full_chunk/mod.rs:1763-1766`).
  So applying a write can call a `placed` hook, whose writes apply inside that, on the same stack. Each applied
  write also starts SteelMC's `UPDATE_LIMIT` (512) afresh. Writing the same state is a no-op
  (`full_chunk/mod.rs:1633-1635`), so only state-changing loops recurse.
- Scheduling: `World::schedule_block_tick` (`world/tick_scheduler/world.rs:10`).

### Options

| | How | For | Against |
|---|---|---|---|
| A1 | Write directly inside the hook | simplest; reads see own writes | a write fires the same mod's hooks while its lock is held: the marker makes them silently not run (the lamp chain breaks) |
| A2 | **Queue during the call, apply after the lock is released and the marker cleared** (decided, `wasm.md` §5) | no re-entry; nested hooks run as fresh calls; a trap drops the half-finished queue | reads in a hook don't see its own writes; `placed` nests (below) |
| A3 | Apply at the end of the tick | no nesting | changes timing against vanilla; a per-world queue and its own thread story |

**Chosen: A2, within SteelMC's update limit** (review 1, redone after review 3; Sjims agreed 2026-12-12).
Writes apply in queued order through SteelMC's own calls on the calling thread. Nesting only grows through
`on_place` (shape and neighbour updates go through the collecting updater, `block_updates/neighbor_updater.rs:65-158`,
so their `update_limit - 1`, `world/block_updates/mod.rs:305-323`, is a count, not stack depth; review 4).
`UPDATE_LIMIT = 512` (`:12`). Round 2's depth limit of
32 neither bounded the stack (every Weld write started a fresh 512, so 32 × 512 frames) nor allowed legitimate
chains (a `placed` hook growing a 40-block column would have stopped the server, blaming a loop). Instead:

- Weld **carries SteelMC's remaining limit**: a `head` on `set_block_with_limit` (`:191`) and on
  `set_block_if_unchanged_with_limit` (`:236`, the other path, review 4) pushes the limit onto a thread-local, and a
  `tail` on each pops it (a `head` alone can't restore on return, review 4). Weld applies writes with
  `set_block_with_limit(pos, state, flags, remaining - 1)`, so nesting through mods counts against the same 512.
  **Outside any set** (ticks, join, leave, after events) the value is 512 (review 4: a 0 default would drop all
  their writes).
- Near the limit, documented (review 4): a vanilla `set_block` inside the chain (sponge's `on_place`) starts a
  fresh 512; and the collecting loop runs in whichever frame started it, so neighbour reactions after a deep
  `on_place` chain see a nearly spent limit.
- **At 0, the writes stop**: Weld drops the rest of that chain's writes and logs one warning naming the mods in it
  (a thread-local list of who is applying; review 2). No mod fails. This follows vanilla's rule for runaway updates
  loosely (at 0 vanilla still sets the block but stops the updates; Weld drops the write, review 4); `on_place`
  itself isn't bounded by SteelMC's limit, so this is what bounds a toggling `placed` hook.
- Nothing is held during the nested `on_place` that a nested write could deadlock on (review 2, verified:
  `with_full_chunk` only clones the holder `Arc`, `chunk/chunk_map/mod.rs:484-488,528-529`; the section write guard
  is dropped first, `full_chunk/mod.rs:1630-1695`).
- **Stack** (review 4): a level costs only SteelMC and Weld frames (a hook returns and its lock is released before
  its writes apply), plus one WASM call at the deepest level. Measured in 7a on a weld-dev build on a 1 MiB thread
  (the Windows release main thread, `steel/src/main.rs:119-136`; debug builds are unrepresentative, SteelMC itself
  moves them off it). Decided now, so 7a doesn't stall: **at most 64 levels of nesting through mods**, past it the
  writes stop with the same warning, unless the measurement shows 512 fits with room. Wasmtime's `max_wasm_stack`
  is set explicitly and counted in that budget (an overrun of the native stack crashes, it doesn't trap).

### Design

```rust
// weld_api/src/hooks.rs
enum Write { Block { pos, state }, Tick { pos, block, delay }, Drop { pos, stacks } }
struct Writes(Vec<Write>);           // one per ModRef::enter call; at most 4,096 entries (more is a failure)
thread_local! { static REMAINING: RefCell<Vec<i32>> /* empty = 512 */; static APPLYING: RefCell<Vec<&'static str>> }

// ModRef::enter_writing (built, 7a): opens a per-thread queue, calls enter, closes it. A WebAssembly mod's calls
//   into the server run on the calling thread, so both forms queue into the same place; nothing is lent.
//   Err            -> drop the writes, fail()                      (nothing half-applied)
//   Ok, deciding   -> return them to the adapter, which runs the base first, then applies them (wasm.md §5)
//   Ok, reacting   -> the base already ran: apply now
// apply(): if REMAINING <= 0 -> drop the rest, warn once (naming APPLYING); else each write through
//          world.set_block_with_limit(.., UPDATE_ALL, REMAINING - 1) / schedule_block_tick / drop_items
```

- As built (7a): `ctx.world()` gives the `World`; the hooks are `on_placed`, `on_neighbor_changed`,
  `on_scheduled_tick`, `on_random_tick`; WIT 0.1.2 exports `call-placed`, `call-neighbor-changed` and one `call-tick`
  for both ticks. `schedule_tick` schedules the hook's own block.
- Mod-facing (both forms, a `World` on every context that may write): `set_block(pos, state)`,
  `schedule_tick(pos, delay_ticks)` (the mod's own block at `pos`), `drop_items(pos, Drops)`. States come from
  `State::of(block)` and `.with(property, value)`; within a run a state is a number, so hot hooks pass numbers, not
  strings (`wasm.md` "Measured").
- Who may write: `used`, the four reacting hooks, the after events. Not `drops` (it runs inside a loot roll),
  not before events (the action would undo them, review 1), not `on_loot` (it holds the random stream, review 1).
- Writes into an unloaded chunk are dropped (SteelMC's `with_full_chunk` returns `None`): documented (review 1).

### Performance budget

A hook without writes: one empty `Vec` (no allocation). A write: a push, then SteelMC's own `set_block`.

### Bugs we could cause

| Bug | Consequence | Test | Step |
|---|---|---|---|
| Queued writes applied after a trap | half-applied changes | unit: a hook queues two writes, then traps: none applied | 7a |
| Marker still set while writes apply | a mod's own chain silently stops | unit + Flint: a lamp chain, a write reaches the same mod's `neighbor_changed` | 7a |
| A `placed` hook toggling its block recurses (review 1) | stack overflow, the server aborts without saving | unit: a toggling `placed` hook stops at the limit with one warning, the server keeps running; a write made deep inside a shape cascade gets the cascade's remaining limit (review 3); the deepest case runs in a debug build on a 1 MiB stack (review 2) | 7a |
| A legitimate chain stopped (review 3) | a mod's column or pipe fails | unit: a `placed` hook growing a 40-block column finishes | 7a |
| A hook queues endlessly | memory, a long tick | unit: more than 4,096 writes fails the mod | 7a |
| Deciding hook's writes before the base (review 1) | the base overwrites them | unit: `used` sets a neighbour; base and write both visible after | 7a |
| Woven and WASM apply differently | parity break | the 6e parity run, with the test mods' write blocks | 7a |

---

## B. Reacting block hooks

### What exists today

`wasm.md` §4 decided the four and their rules: run **after** the base; re-read the state after the base and skip
if the block is gone; `placed` runs on every state change (`full_chunk/mod.rs:1755-1766`); a `random_tick` hook
makes every state of the block randomly ticking (`copy_block`, `weld_api/src/lib.rs:807`, the flag at `:781`).

| Hook | SteelMC method | Called from | How often |
|---|---|---|---|
| `placed` | `on_place` (`behavior/block/mod.rs:295`) | inside `set_block` (`full_chunk/mod.rs:1765`) | every state change of the block |
| `neighbor_changed` | `handle_neighbor_changed` (`:577`) | the collecting updater (`block_updates/mod.rs:667`) | per neighbour update |
| `scheduled_tick` | `tick` (`:985`) | `scheduled_ticks.rs:61`, after checking the block is still there | per scheduled tick |
| `random_tick` | `random_tick` (`:967`) | `full_chunk/mod.rs:243` | 3 picks per section per tick by default |

**Threads** (review 1): each world ticks on its own worker, and packets are handled between ticks, not during them
(`server/packet_processor.rs` header; `server/run_loop.rs:251,314`). So a mod's lock is contended by at most the
number of worlds (3 in vanilla), not by packet workers.

### Design

- Contexts: `PlacedContext { pos, state, old_state, moved_by_piston }`, `NeighborContext { pos, state, from_block }`,
  `TickContext { pos, state }` (both ticks). Each has the reads and `World` writes. No player.
- Native and WASM through `Hook<F> { Native(F), Wasm(u32) }`; new exports `call-placed`, `call-neighbor-changed`,
  `call-tick`, `call-random-tick` in WIT `weld:api@0.1.2` (additive: 0.1.0 and 0.1.1 packages still load).

### Performance budget (rewritten, review 1)

Round 1's bench (a modded block filling a 16×16-chunk area) was ~18,000 calls a tick, failing any budget by
arithmetic; that isn't a realistic build. 7a measures instead:
1. **Per-call overhead** of an empty `random_tick` hook, native and WASM, with 3 worlds calling one mod at once.
   Pass: WASM under 2 µs per call when contended.
2. **A realistic build**: 5,000 modded blocks spread over 20 chunks, mspt plain vs woven. Pass: under 1 ms extra.
3. **The worst case** (a whole loaded area of the block) is reported, not passed or failed, with its number in the
   docs so mod authors know. If 1 or 2 fail: batch random ticks per world tick (one WASM call with a list of
   positions), before `wasm.md` §5's option B (an instance per world).

**Measured (7a)**, at `opt-level = 3` as the server ships (`measure_a_random_tick_hook_call`; Ryzen desktop,
Windows). The package's hook reads the state and one property; the native one is empty:

| | 1 world | 3 worlds at once |
|---|---|---|
| WebAssembly | 2.2 µs | 12.9 µs |
| native | 0.17 µs | 0.9 µs |

- 1.8 µs of the WebAssembly call is wasmtime's call itself (the call in and the two calls back out), not Weld's
  bookkeeping. The 3-world figure is three threads calling one block of one mod in a tight loop: the mod's lock
  passes the instance between cores on every call. Measurement 1 **fails** as written.
- Measurement 2 passes by arithmetic: 5,000 blocks over 20 chunks get about 4 random-tick calls a tick (3 picks per
  section, 1 in 400 blocks modded), about 10 µs. The worst case (3): a block filling the whole loaded area of one
  player (441 chunks) gets about 32,000 calls a tick, about 70 ms: 2.2 µs each.
- In a weld-dev build (`opt-level = 1`) the same call is 3.0 µs: measure optimised.
- Stack: 1.9 KB a level of nesting, 122 KiB at `MAX_NESTING` 64, which stays.
- **Decision** (Sjims, 2026-12-12): accepted for 7a; random ticks are batched first thing in 7b.

**Batched random ticks (7b, as built).** SteelMC ticks a world's chunks on that world's own thread, one chunk
after another (`ChunkMap::tick_game`), so a per-thread list is the world's:
- A random tick on a block whose `on_random_tick` is a WebAssembly hook runs the base's random tick at once, as
  before, and only adds (mod, hook number, position, block) to the list. Native hooks still run at once (0.17 µs).
- The list is emptied once a world tick, just before SteelMC sends the tick's block changes to players
  (`before` its `broadcast_changed_chunks` call in `ChunkMap::tick_game`, with `fn_args` for the world): so
  the changes reach players in the same tick, as they did unbatched.
- One call per mod (`call-random-ticks`, a list of (hook number, context)), mods in the order their first pick
  came. Each entry is re-read first: a position whose block changed since the pick is skipped, and the hook
  sees the state as it is now (as the other reacting hooks do).
- The call's changes queue as one call's, applied after it, in order. Its cap is `MAX_WRITES` per entry, so a
  batch isn't failed for being a batch. The call has the mod's usual time limit for the tick.
- A package without `call-random-ticks` (built for 0.1.2) is called once per entry, as before.
- Measured (opt-level 3, the same hook as 7a's measurement), µs per random tick:

  | picks per world tick | 1 | 10 | 100 |
  |---|---|---|---|
  | 1 world | 2.44 | 1.42 | 1.24 |
  | 3 worlds at once | 13.1 | 4.86 | 3.68 |

  Batching takes the call's fixed cost off each tick; what's left, about 1.2 µs, is the hook's own calls back
  into the server (its state, a property, the context handed over and back). Three worlds are now about three
  times one, so they just take turns at the mod's lock: in a server each world flushes once a tick, so they
  rarely meet. The worst case of 7a (a randomly ticking package block filling one player's area) goes from
  about 70 ms a tick to about 40. Cutting the per-entry calls is in step 10's backlog (phase2.md).
- Differences from vanilla: a mod's random tick hook runs at the end of the chunk ticks instead of in between,
  so it can't see another block's random tick of the same tick undone in between. No vanilla behaviour depends
  on a mod's hook, so nothing vanilla changes.

### Bugs we could cause

| Bug | Consequence | Test | Step |
|---|---|---|---|
| `random_tick` hook never runs | silent dead feature | unit: a block with the hook has every state randomly ticking | 7a |
| A reacting hook replaces the base | ruby lamp stops reacting to redstone | Flint: a lamp with `neighbor_changed` still lights | 7a |
| Hook sees a stale state | wrong decisions | unit: the lamp's `tick` hook sees the state after the base turned it off | 7a |
| Random ticks too slow | lag | the measurements above | 7a |

---

## C. Game events

### What exists today (corrected, review 1)

- **Break:** `BlockBreakingManager::destroy_block` (`player/game_mode/block_breaking.rs:392-534`). Two callers: the
  packet path through `destroy_and_ack` (`:375-383`), which resends the block when it returns false; and the
  delayed destroy in the player tick (`:175`, from `player/mod.rs:1902`, on the world tick thread), which ignores
  the result. Both run with `player.block_breaking` locked (`block_interaction.rs:99-129`).
- **Place:** the body is `BlockItem::place_with_policy` (`behavior/items/block_item.rs:77-160`); `place_with`
  (`:42`) and `place_with_sound_and_block` (`:57`) wrap it. Also called directly by hanging signs
  (`hanging_sign_item.rs:112`), scaffolding (`scaffolding_block_item.rs:30`), standing and wall blocks (torches,
  signs, heads; `standing_and_wall_block_item.rs:152`) and solid buckets (`solid_bucket_item.rs:35`). Fluid buckets,
  flint and steel and bone meal call `set_block` directly: not a "player places a block" (documented).
- **Join:** Weld already hooks `Server::broadcast_player_join_message` (head, `weld_api/mod.toml`), on the async
  main loop (`run_loop.rs:276`).
- **Leave:** `Server::broadcast_player_leave_message` (`server/broadcasting.rs:145`), the mirror of join.
  (`PlayerMap::remove_player` has no production callers, and `remove_player_sync` also runs on world changes,
  `world/world_entities.rs:76,178,284`, so neither fits.)

### Options

| | How | For | Against |
|---|---|---|---|
| C1 | **Inline at the injection point** (before events decide, after events react), writes queued as in A | vanilla timing; one mechanism | an after handler adds its time to the player's action |
| C2 | After events queued to the end of the tick (phase2.md §5's first idea) | the action finishes first | a second queue and thread story; handlers see a later world |

**Chosen: C1** (Sjims agreed, 2026-12-12). phase2.md §5 queued after events in case a site held a lock that mod
code could reach. The break sites do hold `block_breaking`, but no API reaches it (rule 1); the others hold
nothing a mod can reach. A site where that changes gets the queue then.

### Design

```rust
reg.on_block_break(|ev: &BreakEvent| -> Allow | Cancel)   // before; first Cancel wins, later mods aren't asked
reg.on_block_broken(|ev: &BrokenEvent| ...)               // after (block removed; its loot comes right after)
reg.on_block_placed(|ev: &PlacedEvent| ...)               // after a player placed one
reg.on_player_joined(|ev| ...)   reg.on_player_left(|ev| ...)
```

- **Before break** (review 2, spike): a `before` on the `player_will_destroy` call in `destroy_block`
  (`block_breaking.rs:410`), with `fn_args` and `call_args`: it sits right after every SteelMC refusal (creative,
  `block_action_restricted`, and the GameMasterBlock check its TODO at `:404` will add), so nothing is copied that
  could drift. On `Cancel` it returns `Some(false)` and resyncs the client itself: the block, and its block-entity
  data when it has one (signs, banners), and the crack overlay for others (review 1, 2: the delayed path at `:175`
  ignores the result).
- **After break** (review 2, spike): a `before` on the `behavior.destroy` call (`:441`), inside
  `if removed_by_player_break`, with `fn_args` and `call_args`: the block is removed, the broken state is known,
  and the loot comes right after (`BrokenEvent` says so; in creative there is none). A change made only by
  `player_will_destroy` (no removal) isn't a break and fires nothing.
- **After-break writes** land before `player_destroy`, which can overwrite them at the same position (ice sets
  water): documented (review 3).
- **After place** (review 2, spike): a `before` on the `BLOCK_PLACE` `game_event` call in `place_with_policy`
  (`block_item.rs:144-151`), with `call_args`: it gets the position and the `GameEventContext` with the placed
  state (`placed_state`, which can differ from the state asked for) and the source. It fires only when the source
  is a player and the placed state is still the placed block (review 3; `block_item.rs:133-151`), and not for
  non-player placements ( `PlacementSource::direct`, `behavior/context.rs:174`,
  `piston/base.rs:702`).
- **Join** (review 2): the join message fires before the player is fully joined (before `mark_joined_world`, the
  inventory send and the domain restores, `server/player_admission.rs:307-311`), so items a handler gives could be
  overwritten. The join event goes after those; its spot is spiked at the start of 7b.
- **Leave:** a `head` on `broadcast_player_leave_message` (spike). The player's data is already captured by then
  (`detach_player_for_disconnect`, `player_admission.rs:587-591`), so the event carries the player's name and id
  but changes to the player are lost and `tell_player` does nothing; only world writes (review 3). It also fires for
  a failed domain-switch relocation (`player_admission.rs:543`, a real disconnect) and for everyone at shutdown; 7b
  checks that shutdown writes land before the final save (review 3).
- **After-event writes** apply after each handler (each handler is its own call into its mod), so later handlers
  see earlier ones' writes, in load order, the same in both forms (review 2).
- Lists are filled during registration and frozen (`OnceLock<Box<[Handler]>>`): an event nobody listens to costs
  one length check. Order: mod load order (dependencies first, then id).
- Contexts carry values (player name and id, pos, state, held item), `tell_player`, and in after events `World`
  writes.
- A failing before handler (trap, panic, time limit) counts as `Allow`; `on_mod_failure` applies.
- WASM: **one registration function per event** (`on-block-break(hook)`, `on-player-joined(hook)`), and one export
  each (`call-block-break` returns a verdict): adding an event later is additive (review 1: an `enum` kind would
  change its type with each new event).
- First set only (Sjims agreed): the rest comes in step 9 (the roadmap's "make all kinds of mods possible" step).
- **As built (7b)**, `weld_api/src/events.rs`: the spike's five spots, each `count = 1`. Join is a `before` on
  `schedule_domain_restores` (after `mark_joined_world` and the inventory send; the restores are only vehicles and
  ender pearls). Contexts: player name and id, position, state (break, broken, placed), tool (break, broken),
  `tell_player` (not leave), `world()` in the after events (its `schedule_tick` schedules the block at the
  position), and `give(item, count)` on join, for the "items stay" check. WASM handlers get copies; their chat
  lines and items are delivered after the call. `tell_player` on leave is left out: the player is gone.
  A cancelled break resends the block and its block entity at once and again right after the player's next
  block-change acknowledgement (`resend_kept_block_entities`, woven after `tick_ack_block_changes`): the client
  keeps its predicted break until then and rebuilds the block with an empty block entity, so a sign lost its text.

### Bugs we could cause

| Bug | Consequence | Test | Step |
|---|---|---|---|
| Cancelled break leaves a ghost hole (review 1: delayed path) | client shows air, or a blank sign | unit: cancel on the delayed path sends the block and its block-entity data; in game: a cancelled sign break keeps its text | 7b |
| A cancel still damages the tool or drops loot | lost items | unit: cancel returns before `player_will_destroy` | 7b |
| Event fires for non-player changes | mods double-count | unit: a hook's `set_block` fires no player event | 7b |
| Torches, signs, scaffolding not seen as placed (review 1) | a mod misses placements | unit: each placing path fires `on_block_placed` (torch seen in the spike); a piston placement doesn't | 7b |
| Join handler's items overwritten (review 2) | lost items | in game: a join handler's item is still there | 7b |
| Leave fires on a dimension change (review 1) | false "left" | unit: changing worlds fires no leave | 7b |
| Handler order differs per run | flaky mods | unit: two mods, order is load order | 7b |

---

## D. Loot

### What exists today (corrected, review 1)

- Every vanilla table runs through `LootTable::get_random_items` (`loot/table.rs:56`); containers through
  `generate_for_container` (`:77`), which calls it. Nested tables go through `emit_raw` (`:40-52`), so an injection
  on `get_random_items` sees each top-level roll once. Callers include block drops (`world/level_effects.rs:452`),
  block-interaction loot (`behavior/block/mod.rs:100`), containers (`randomizable_container/storage.rs:231`), mobs
  (`entity/living_entity.rs:3652,3696`) and fishing (`fishing_hook.rs:554`).
- **Every caller holds a random stream** (review 1): they run inside `with_loot_random`, which takes the world's
  stream with `try_lock` or a sequence's (`loot/world_random.rs:20-32`, `loot/random_sequences.rs:131`). It can't
  deadlock (`try_lock`), but while a handler runs, another world needing the same stream gets `RandomUnavailable`
  and its roll is lost (SteelMC already has a TODO about it).
- **Declared `Loot` isn't a table** (review 1): Weld evaluates it directly (`weld_api/src/loot.rs:413+`); only
  `Rule::Like` calls `get_random_items`, under the source table's id (`:256-267`).
- **Rolls are frequent** (spike): a chicken laying an egg is a roll (`gameplay/chicken_lay`), so `on_loot`
  handlers must be cheap, and the event costs one length check when nobody listens.
- **Vanilla blocks never get Weld's adapter** (review 1, critical): Weld's `arg` hook adds mod behaviours before
  `register_block_behaviors` runs (`behavior/mod.rs:219`, `weld_api/src/lib.rs:941-946`), then vanilla's generated
  `set_behavior` calls (`build/blocks.rs:52`) assign every vanilla block (`behavior/block/registry.rs:71-74`).
  And declared drops are indexed only for modded blocks (`weld_api/src/loot.rs:362-365`).
- `c:ores` is already in SteelMC's tag data (`steel-registry/build_assets/tags.json`, 19 vanilla ores).

### Design

1. **"Loot generated" event** (7c): `reg.on_loot(|ev: &mut LootEvent| ...)` with the table's id and the items, which
   the handler may change. What a table is for comes from the id's folder (`blocks/`, `entities/`, `chests/`,
   `gameplay/fishing/`…), as vanilla names them.
   - Vanilla tables: a `tail` on `get_random_items` (it gets the table as `self` and `&mut` the result).
   - **Declared `Loot`** (review 1): Weld fires the event itself at the end of the evaluation, under the block's own
     id (`<mod>:blocks/<name>`, or `minecraft:blocks/gold_ore` for a changed vanilla ore). Inside it, `Rule::Like`
     and `Loot::current()` rolls don't fire it (a thread-local "inside a declared roll" flag), so a handler for
     `minecraft:blocks/oak_door` doesn't also change a modded door that copies it.
   - **Rules** (review 1): `on_loot` can't write and can't generate loot; handlers should be short (they hold the
     random stream, and named sequences are shared by a domain's worlds, `random_sequences.rs:127-131`, so a slow
     handler can lose another world's roll of the same table). Every caller keeps the event.
   - **Chance in a handler** uses the roll's own random source (review 2: WASI's random would break seeded
     loot). Round 2's spot (an `after` on `emit_raw`) can't see the items, which are a local (review 3). The spot:
     a `before` on the `Ok(items)` call at the end of `get_random_items` (`loot/table.rs:73`; `count = 2,
     ordinal = 1`, since the finder also counts the `Ok(())` in the `emit_raw` closure at `:70`, review 4) with
     `fn_args` and `call_args`: it gets the table, the context and the items, and returning `Some(Ok(new))`
     replaces the output. The random source needs `&mut` to the context: 7c gives `fn_args` an `&mut` form (as
     `head` has) or hands the handler a seed. Drawing extra numbers after the roll shifts a container's slot
     shuffle against vanilla for the same seed: documented. Spiked at the start of 7c.
   - **Items keep everything in both forms** (review 3): a WASM handler sees stacks with their components
     (enchantments, potions, maps), and an untouched stack comes back unchanged; today's WIT drops
     (`list<tuple<string, s32>>`) would strip them. 7c adds an item-stack resource for this.
   - Blocks with an `on_drops` hook fire `on_loot` with what the hook returned (today they return early,
     `adapter.rs:41-44`; review 3). The "inside a declared roll" flag is reset by a guard, also on the error path.
   - A later mod replacing drops without `Loot::current()` after an earlier mod's change: allowed (load order),
     with a warning naming both (review 3); only both without it is an error.
   - Fabric's `LootTableEvents.MODIFY` changes tables at load time; SteelMC compiles them into Rust, so changing the
     output is the equivalent. A nested table's part can't be targeted by its own id (documented).
   - **As built (7c)**, `weld_api/src/loot_event.rs`: the spike confirmed every caller goes through
     `get_random_items` and nested tables don't (once per roll). Woven handlers draw from the roll's own
     `RandomSource` through `fn_args_mut`; a package's handler gets a `RandomSource` seeded by one number drawn
     from the roll's (a resource can't hold a borrow). Packages edit the stacks by item name through the
     `loot-event` resource, which keeps them on the host, so no item-stack resource was needed: an untouched
     stack is never copied out. Both forms offer the same methods (`table`, `kind`, `items`, `has`, `add`,
     `remove`, `set_count`, `clear`, `chance`, `between`, `fortune`), so `mode = "api"` mods build both ways.
2. **Changing other blocks' drops** (7d), as designed in `wasm.md` §4a: `reg.blocks().with_tag("c:ores").each(..)`
   runs at the end of registration over every block; `reg.block(ore).drops(Loot ...)` on a block the mod doesn't own
   wraps its drops, `Loot::current()` being the drops as they stand.
   - **Vanilla blocks get the adapter** (review 2, spike: the generated `register_block_behaviors` doesn't exist when
     Weld weaves, `build/blocks.rs:86`, `build/build.rs:39`, gitignored): a `head` on
     `BlockBehaviorRegistry::set_behavior` (`behavior/block/registry.rs:71`) wraps the incoming behaviour of a
     changed vanilla block (Weld's own modded entries, which come first, are skipped), and a `tail` on
     `BlockBehaviorRegistry::new` (`:58`) wraps every changed block first; `set_behavior` then replaces the wrapper
     for the ones it touches and the head wraps the incoming behaviour, so the first wrapper is thrown away (review 3,
     verified: no other callers, nothing downcasts behaviours, and the changes are known in time, since `register`
     runs inside registry construction, before `init_behaviors`). The wrapper passes `type_name` on, so Flint still
     counts the block as vanilla's (review 3). A vanilla behaviour that calls its own `spawn_after_break` or
     `get_drops` internally (`default_on_explosion_hit`, `behavior/block/mod.rs:466`) bypasses the wrapper:
     documented, harmless today. The wrapper is
     Weld's own `ModBlockBehavior` with no hooks around the vanilla behaviour, so `get_drops` **and**
     `spawn_after_break` (experience, `weld_api/src/adapter.rs:75-77`) follow the declared loot's rules (review 2),
     and every other method passes through.
   - **Declared drops for vanilla ids, only where changed** (review 2): the storage behind `declared()` covers
     every block id, but stays empty for unchanged vanilla blocks; otherwise `requires_correct_tool` would answer
     false for all of them and `check_declared` would warn about ~1,000 blocks.
   - **`Loot::current()` on a vanilla block** (review 2, two traps):
     - it runs the vanilla table on the roll's own random source (`ctx.rng`), as `Rule::Like` does
       (`weld_api/src/loot.rs:256-267`), never through `with_loot_random` again (the block's sequence is already
       held by the outer roll, `loot.rs:422`; a second `try_lock` fails and the drops are lost);
     - for a block that needs the right tool, it carries vanilla's tool rule itself (`correct_tool()`), since
       vanilla's tables don't check the tool (the check is only the outer gate, `block_breaking.rs:457-460,501`).
       Otherwise `Loot::current().and(bonus)` on diamond ore drops diamonds when mined by hand.
     - Blocks whose drops vanilla decides in code (not a table) get `current()` from their own `get_drops`: listed at
       7d, each checked.
   - WASM: `each` stores the closure like a hook (`u32`); the host calls `call-each(hook, block)` in a late pass
     after every mod's `register`, with the registrar open (its resource outlives `register` until the late pass
     ends, review 2). Content order stays deterministic: late items after all mods' own content, woven mods then
     packages, each in load order, then by block id. `each` may register items, not blocks (review 2).
   - **Generated content records its source** (Sjims, 2026-12-12): an item made in `each` from another mod's block
     is listed in the content list as made from it, and removed with that mod (the startup prompt, 7f,
     cross-cutting §3).
   - Two mods that both replace a block's drops without `Loot::current()`: registration fails, naming both.
   - **As built (7d)**, `weld_api/src/changes.rs`: the API is `reg.change_drops(block, loot)` (a block id or
     the `OtherBlock` from `each`), not `reg.block(ore).drops(..)`, since `reg.block(name)` starts a new block.
     `Loot::current()` is replaced by the drops so far when the change applies (in load order); on an unchanged
     vanilla block it is `Loot::like(itself)`, which carries vanilla's tool rule and rolls on the roll's own random
     source. Packages: `current` can't be a new `loot-node` case (a new case changes the variant's type, so every
     older package would fail to link), so `change-drops` takes the positions of empty `pick` nodes standing for
     it. A package's block and item handles are kept from `register` to the late pass. Not done yet: the adapter
     doesn't pass `type_name` on (only Flint's behaviour counts need it; 7e, the first mod changing vanilla
     blocks in Flint), "generated content records its source" (7f), and the list of vanilla blocks whose drops
     are code, not a table (7e: `ore_pieces` touches only ores, which are tables).
3. **The correct-tool rule for changed blocks**: a changed vanilla ore is a declared-loot block, so
   `requires_correct_tool` answers false and the loot always runs (the 6c rule); the `Loot`'s `correct_tool()`
   condition decides. That is what `ore_pieces` needs.

### Bugs we could cause

| Bug | Consequence | Test | Step |
|---|---|---|---|
| Event runs twice for one roll | doubled items | unit: one call per roll, including `Like` and `Loot::current()` | 7c |
| Modded blocks' drops never reach `on_loot` (review 1) | mods can't change them | unit: a declared `Loot` fires the event under the block's id | 7c |
| A slow handler loses another world's roll (review 1) | missing loot | docs + a warning when a handler holds the stream over 1 ms | 7c |
| Changing a vanilla block does nothing (review 1) | `ore_pieces` silently broken | unit: a changed vanilla ore's `get_drops` goes through the adapter | 7d |
| `Loot::current()` loses the roll (review 2) | no drops | unit: a changed vanilla ore with `current()` drops vanilla's items | 7d |
| A changed ore drops by hand (review 2) | diamonds without a pickaxe | unit: `current().and(bonus)` on diamond ore by hand drops nothing; wrong-tool gives no experience | 7d |
| Unchanged vanilla blocks lose their tool rule (review 2) | everything drops with any tool | unit: stone by hand drops nothing (seen in the spike, kept as a test) | 7d |
| A changed vanilla block loses its behaviour | redstone ore stops glowing | Flint: changed redstone ore still lights when touched | 7d |
| A later mod's ore misses the rule | no piece | unit: a mod after `ore_pieces` with a `c:ores` block gets it | 7d |
| Late items shift content order | start check fails, bundle changes | unit: two runs give the same content list | 7d |

---

## E. The wrong-tool gap

`destroy_block` awards the mined stat and food exhaustion only `if … && has_correct_tool`
(`block_breaking.rs:498-504`). For declared-loot blocks `requires_correct_tool` answers false, so `has_correct_tool`
is true for any tool, and the stat and hunger count too.

**Fix** (redone after review 3): an `after` on the `is_correct_tool_for_drops` call in `destroy_block`
(`block_breaking.rs:458`, the only one, `count = 1`) with `call_args` gets the broken state (`adjusted_state`) and
`&mut` the answer, right after the block is removed and just before the stat. It works out whether the tool is
really correct (`is_correct_tool_for_drops || !requires_correct_tool_for_drops`, vanilla's rule) and sets the
`WRONG_TOOL` thread-local, which moves there from the `drop_block_loot` head (`weld_api/src/loot.rs:383-398`), so
one place decides (review 1). Setting it there, not before `player_will_destroy`, keeps the removal's own shape
updates (a dependent block popping off) out of it (review 3).

- `wrap` hooks on `award_stat`, `cause_food_exhaustion` and `player_destroy` in `destroy_block` (`count = 1` each)
  skip the call when it's set (review 2: a wrong-tool break of a declared ice or turtle egg would still turn it to
  water, which vanilla skips).
- The adapter's `spawn_after_break` **reads** the flag instead of taking it (review 3: it runs before
  `player_destroy`, `block_breaking.rs:506,514`, `:641`, and taking it cleared the flag too early).
- The hook **always writes** the flag (true or false), and a `tail` on `destroy_block` clears it on every return
  (review 2, 4: release and weld-dev abort on panic, but `dev`, `flint`, `cicd` and tests unwind, so a stale flag
  could survive on a worker).
- The hook uses the block's own tool rule (its config), not Weld's wrapped `requires_correct_tool`; the `&mut`
  answer can't change the outcome (`block_breaking.rs:459` ors it with `!requires_correct_tool`), so the flag decides.
  It runs with `player.inventory` locked (`:456`): it must not touch the inventory (review 4).

| Bug | Consequence | Test | Step |
|---|---|---|---|
| Stat or hunger still counted | the gap stays | unit: wrong-tool break of a declared-loot block awards no stat, no exhaustion | 7d |
| Experience given with the wrong tool | vanilla difference | the existing 6c test, now fed from the new place | 7d |
| Stale flag after a cancel or creative break (review 2) | the next break judged wrongly | unit: cancel, then a correct-tool break counts the stat | 7d |
| `player_destroy` runs anyway (review 3: the flag was taken first) | ice turns to water | unit: wrong-tool break of a declared ice runs no `player_destroy` | 7d |
| A dependent block popping off during the break sees the flag (review 3) | lost or wrong experience | unit: a declared block on top of a wrong-tool-broken one keeps its own experience rule | 7d |
| `player_destroy` runs on a wrong-tool break (review 2) | ice turns to water when it shouldn't | unit: a declared block's `player_destroy` doesn't run with the wrong tool | 7d |

---

## F. `ore_pieces`

The mod is in `wasm.md` §4a: for each `c:ores` block with a tier, a piece item and a `drops` change: correct tool →
`Loot::current()`, a pickaxe one tier too low → the piece. **Pieces are per metal, not per ore** (review 1):
`deepslate_gold_ore`, `nether_gold_ore` and `gold_ore` share `gold_piece` (the name drops `deepslate_`, `nether_`
and `_ore`, review 2), so one texture per metal; two mods' tin ores share `tin_piece`. Each piece records the ores
it was made from (D2), so removing a tin mod removes `tin_piece` with it (7f). `mode = "api"`, both forms, the 6e parity checks. Flint: gold ore with a stone pickaxe drops a gold piece;
with an iron pickaxe, raw gold; with a wooden one, nothing. Coal gets no piece (nothing below wood); ancient
debris gets one (iron is one below diamond).

**As built (7e)**, `mods/steel/ore_pieces`: as above, with these differences.
- **No Flint test:** Flint (v1.2.2) has no action that breaks a block (place, fill, remove, summon, assert,
  tp, interact, set_slot, select_hotbar), so the drops are unit tests in the woven form, plus a test that the
  package form registers the same pieces, models and changed ores. Revisit when Flint can break blocks.
- **Pieces need a look without a file each**, so items got `model(key)` (WIT 0.1.6): the bundle writes the item
  definition. The eight vanilla metals have their own placeholder texture; another mod's metal (Example Gems'
  ruby) gets a plain grey piece.
- **Load order of changes:** a late `each`'s changes were applied after every change made straight in
  `register`, whatever the mods' order. They are now sorted by the mods' load order (the order they first change
  drops or call `each`, which is `register` order).
- **`type_name`**: a changed vanilla block reports its base's name (Weld's adapter for a mod's own block).
- **The ores' drops:** every vanilla ore with a tier below its own is a loot table, so `current()` works for
  each (tested: every changed ore still drops with a diamond pickaxe).

---

## Build order

| Step | What | Done when |
|---|---|---|
| **7a** | `fn_args`/`call_args` (0, built; plain names kept in place; limits documented); world writes within the update limit (A); the four reacting hooks (B), both forms; WIT 0.1.2; `failing_wasm` gets a toggling `placed` block; `hello_wasm` a lamp chain; the measurements | all 0/A/B tests; measurements pass; in game: the chain lights, the toggling block stops with a warning and no crash |
| **7b** | First, batched random ticks (one WebAssembly call per mod per world tick with the list of picks; measured against 7a's 2.2 µs a call, Sjims 2026-12-12). Then game events (C), both forms; spike the join spot first | C tests; in game: a test mod cancels breaking glowstone and says so; join and leave messages |
| **7c** | Loot generated event (D1), declared loot included; spike the roll's random source first | D1 tests; in game: rubies in dungeon chests (a test mod) |
| **7d** | Changing other blocks' drops: the vanilla adapter, `each`, the late pass (D2, D3); the wrong-tool gap (E) | D2/E tests |
| **7e** | `ore_pieces` (F), both forms, Flint, in game | pieces drop in game with Weld Client |
| **7f** | Removing mods (cross-cutting §3; one more design pass and review before it's built, review 4): the startup question through SteelMC's console, `missing_mods`, an automatic backup, converting every region and player file once, generated content recorded with its sources | its tests in cross-cutting §3; in game: remove a mod, answer yes, re-add it: nothing comes back |

Each sub-step: build, check, Sjims tests, commit, a patch version (v0.2.5 onwards).

## Open questions

All five of round 1's questions are answered (Sjims, 2026-12-12): after events inline (C1); the first event set
only, the rest in step 9; before-break handlers see only breaks that would happen; `drops` can't write; every loot
caller keeps the event (review 1 turned the lock check into rules). Generated content goes with its source, and
removing a mod is a startup prompt (Sjims; 7f). Still open:

1. ~~Removed blocks: air or look-alike?~~ Air (Sjims, 2026-12-12; cross-cutting §3).
2. The roll's random source in `on_loot`: `&mut` through `fn_args`, or a seed (D1)? Settled by the 7c spike.

## Decision log

| Date | Decision | Why |
|---|---|---|
| 2026-12-11 | Writes, the queue and reacting hooks moved to step 7 (Sjims) | events need the same queue |
| 2026-12-12 | Writes queued and applied after the lock and marker (A2, from `wasm.md` §5) | no re-entry |
| 2026-12-12 | After events inline (C1) (Sjims) | no mod-reachable lock at the sites; vanilla timing |
| 2026-12-12 | First event set: break, place, join, leave; the rest in step 9 (Sjims) | added as mods need them |
| 2026-12-12 | Before-break sees only breaks that would happen (Sjims) | handlers don't act on refused breaks |
| 2026-12-12 | Loot changed at output, not table load | SteelMC compiles tables into Rust |
| ~~2026-12-12 (review 1)~~ | ~~A depth limit of 32; past it the mod fails~~ | replaced (review 3): didn't bound the stack, failed real chains |
| 2026-12-12 (review 3, Sjims) | Writes carry SteelMC's remaining update limit; at 0 they stop with a warning | vanilla's rule; one bound for vanilla and mod nesting |
| 2026-12-12 (review 3) | Wrong-tool flag set after the removal, read (not taken) by the experience code | `player_destroy` and dependent blocks saw it wrongly |
| ~~2026-12-12 (review 1)~~ | ~~`args = true` for `tail`/`after`~~ | replaced (review 2): moved arguments don't compile |
| 2026-12-12 (review 2, spike) | `fn_args` and `call_args` on `before`/`after` | live at the call; built, unit-tested and spiked in SteelMC |
| 2026-12-12 (review 2, spike) | Vanilla blocks wrapped in `set_behavior` and `new` | the generated registration doesn't exist at weave time |
| 2026-12-12 (review 2) | `Loot::current()` rolls on the outer roll's random source, with vanilla's tool rule | a second lock fails; tables don't check tools |
| 2026-12-12 (Sjims) | Removing a mod is a startup prompt; generated content goes with its source | admins remove mods from the folder; tin pieces leave with tin |
| 2026-12-12 (review 1) | Declared drops for every block id (only where changed, review 2) | changed vanilla drops never ran |
| 2026-12-12 (review 1) | Before events and `on_loot` can't write | the action undoes them / the random stream is held |
| 2026-12-12 (review 1) | One WIT registration function per event | an enum kind would break older packages when events are added |
| 2026-12-12 (review 1) | Pieces per metal, not per ore | half the textures |

## Glossary

- **Base**: the block's own behaviour (none, or the copied vanilla block's).
- **Deciding / reacting hook**: replaces the base with a way back / runs after the base.
- **Write queue**: a hook's world changes, applied when it returns.
- **Update limit**: SteelMC's 512-deep bound on nested block updates, which Weld's writes share.
- **Before / after event**: can cancel / can only react.
- **Late pass**: the registration step after every mod's `register`, for `each`.
- **Random stream**: the per-world or per-sequence random source a loot roll locks.
