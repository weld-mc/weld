//! World writes from hooks (design, events.md part A; wasm.md §5).
//!
//! A hook doesn't change the world while it runs: what it asks for (`World::set_block`, `schedule_tick`,
//! `drop_items`) is queued, and applied once the call has returned, its mod's lock is released and the "inside
//! a mod" marker is cleared. So a write can reach the same mod's hooks again (a lamp chain), each as a fresh
//! call, and a hook that fails leaves nothing half-done: its queue is dropped.
//!
//! The queue is per thread, open only during a call that may write. A WebAssembly mod's calls into the server
//! run on the thread that called it, so both forms queue the same way.
//!
//! **Nesting.** SteelMC calls `on_place` inside `set_block`, so applying a write can run a `placed` hook whose
//! writes apply inside it, on the same stack. SteelMC bounds its own nested updates with an update limit (512);
//! Weld's writes carry the remaining limit on (`set_block_started`/`set_block_ended` track it), so nesting through
//! mods counts against the same limit, and Weld also stops at `MAX_NESTING` levels of its own. Past either, the
//! rest of that chain's writes are dropped with one warning naming the mods in it: a mod whose `placed` hook keeps
//! changing its own block stops there, as vanilla's runaway updates do. Nothing fails.

use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use steel_registry::blocks::BlockRef;
use steel_registry::item_stack::ItemStack;
use steel_registry::items::ItemRef;
use steel_registry::sound_event::SoundEventRef;
use steel_protocol::packets::game::SoundSource;
use steel_utils::types::UpdateFlags;
use steel_utils::{BlockPos, BlockStateId};

use crate::world::World;

use super::values::Place;

/// The most changes one call may queue; more is a failure (a hook queueing endlessly).
pub const MAX_WRITES: usize = 4096;
/// The most levels of writes applying inside writes (through `placed` hooks) on one thread.
pub const MAX_NESTING: usize = 64;

/// One change a hook asked for.
pub(crate) enum Change {
    Block { pos: BlockPos, state: BlockStateId },
    Tick { pos: BlockPos, block: BlockRef, delay: i32 },
    Drop { pos: BlockPos, stacks: Vec<ItemStack> },
    /// What a loot table gives, rolled then (`data::loot`).
    Loot { pos: BlockPos, table: steel_utils::Identifier },
    /// Items, or part of a number, from one block to another (`kept::moving`).
    Items { from: BlockPos, to: BlockPos, item: Option<ItemRef>, n: i32 },
    Number { from: BlockPos, to: BlockPos, name: String, n: i32 },
    /// A sound everyone near hears (`sounds`).
    Sound { pos: BlockPos, sound: SoundEventRef, source: SoundSource, volume: f32, pitch: f32 },
    /// Particles everyone near sees (`particles`).
    Particles(Box<super::particles::Burst>),
    /// A new entity on the ground of a block (`entities::spawn`).
    Spawn { pos: BlockPos, kind: steel_registry::entity_type::EntityTypeRef },
    /// An explosion, the time, the weather, a plant grown (`asking`).
    World(Box<super::asking::Change>),
    /// Something done to an entity (`entities`), by its id.
    Entity { id: uuid::Uuid, what: Box<super::entities::Do> },
    /// A saved data change (api.md 9c): `Some` sets, `None` removes.
    Data { slot: super::saved::Slot, key: &'static str, value: Option<Vec<u8>> },
}

/// A change, and the world it's for.
pub(crate) struct Write {
    world: Arc<World>,
    change: Change,
    /// The block whose `on_block_tick` asked for it.
    by: Option<BlockPos>,
}

/// The changes one call queued, in order.
#[derive(Default)]
pub(crate) struct Writes(Vec<Write>);

thread_local! {
    /// The open queue (`Some` only during a call that may write), and whether it overflowed.
    static QUEUE: RefCell<Option<Vec<Write>>> = const { RefCell::new(None) };
    static OVERFLOW: Cell<bool> = const { Cell::new(false) };
    /// The open call's cap: `MAX_WRITES`, or that per entry for a batch of random ticks.
    static CAP: Cell<usize> = const { Cell::new(MAX_WRITES) };
    /// SteelMC's remaining update limit for each `set_block` running on this thread, innermost last. Empty
    /// outside any: a tick, a join, an event after the action.
    static LIMITS: RefCell<Vec<i32>> = const { RefCell::new(Vec::new()) };
    /// The block whose `on_block_tick` is queueing now (a package's ticks run many in one call), and the one whose
    /// change is being applied.
    static QUEUEING_FOR: Cell<Option<BlockPos>> = const { Cell::new(None) };
    static APPLYING_FOR: Cell<Option<BlockPos>> = const { Cell::new(None) };
    /// The mods whose writes are being applied on this thread, outermost first.
    static APPLYING: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
}

/// Queues a change for the call that is running. Outside a call that may write it does nothing (the API only
/// hands out a `World` to those).
pub(crate) fn queue(world: &Arc<World>, change: Change) {
    QUEUE.with_borrow_mut(|q| {
        if let Some(q) = q {
            if q.len() >= CAP.with(Cell::get) {
                OVERFLOW.with(|o| o.set(true));
            } else {
                q.push(Write { world: Arc::clone(world), change, by: QUEUEING_FOR.get() });
            }
        }
    });
}

/// Whether a mod's changes are being done on this thread.
pub(crate) fn is_applying() -> bool {
    APPLYING.with_borrow(|a| !a.is_empty())
}

/// Whether a call that may write is running on this thread.
pub(crate) fn is_open() -> bool {
    QUEUE.with_borrow(Option::is_some)
}

/// The open call's latest pending change to a saved data key: `Some(value)` if it has one (`value` `None` for a
/// removal), so a `get` sees the call's own `set`.
pub(crate) fn pending_data(slot: &super::saved::Slot, key: &str) -> Option<Option<Vec<u8>>> {
    QUEUE.with_borrow(|q| {
        q.as_ref()?.iter().rev().find_map(|w| match &w.change {
            Change::Data { slot: s, key: k, value } if s == slot && *k == key => Some(value.clone()),
            _ => None,
        })
    })
}

/// The open call's latest change to a value of the item in a hand or an extra slot (`values`), as `pending_data`.
pub(crate) fn pending_value(id: &uuid::Uuid, place: Place, key: &str) -> Option<Option<Vec<u8>>> {
    QUEUE.with_borrow(|q| q.as_ref()?.iter().rev().find_map(|w| w.value(id, place).filter(|(k, _)| *k == key).map(|(_, v)| v.clone())))
}

impl Write {
    /// A change to a value of the item in this place.
    fn value(&self, whose: &uuid::Uuid, which: Place) -> Option<(&'static str, &Option<Vec<u8>>)> {
        match &self.change {
            Change::Entity { id, what } if id == whose => match what.as_ref() {
                super::entities::Do::Value { place, key, value, .. } if *place == which => Some((key, value)),
                _ => None,
            },
            _ => None,
        }
    }
}

/// From here on, changes the running call queues are from the tick of the block at `pos`.
pub(crate) fn queueing_for(pos: BlockPos) {
    QUEUEING_FOR.set(Some(pos));
}

/// The block whose tick asked for the change being applied on this thread. That change doesn't wake it, or a block that
/// changes the one beside it could never sleep.
pub(crate) fn applying_for() -> Option<BlockPos> {
    APPLYING_FOR.get()
}

/// Opens the queue for a call (`hooks::ModRef::enter_writing`) that may queue up to `cap` changes.
pub(crate) fn open(cap: usize) {
    QUEUE.with_borrow_mut(|q| *q = Some(Vec::new()));
    OVERFLOW.with(|o| o.set(false));
    CAP.with(|c| c.set(cap));
}

/// Closes the queue after a call: its changes, or why the call failed.
pub(crate) fn close() -> Result<Writes, String> {
    QUEUEING_FOR.set(None);
    let list = QUEUE.with_borrow_mut(Option::take).unwrap_or_default();
    if OVERFLOW.with(|o| o.replace(false)) {
        return Err(format!("it queued more than {} world changes in one call", CAP.with(Cell::get)));
    }
    Ok(Writes(list))
}

/// SteelMC's update limit where a write would apply now: the innermost `set_block`'s, or the full limit outside
/// any.
pub(crate) fn remaining_limit() -> i32 {
    LIMITS.with_borrow(|l| l.last().copied().unwrap_or(World::UPDATE_LIMIT))
}

impl Writes {
    /// Makes a copy of the item in a hand look as these changes will make it.
    pub(crate) fn show(&self, held: &mut super::hooks::Held) {
        let Some((id, place)) = held.at.as_ref().map(super::values::At::whose) else { return };
        for (key, value) in self.0.iter().filter_map(|w| w.value(&id, place)) {
            // Too big for the item: `values::apply` says so.
            let _ = super::values::put(&mut held.stack, key, value.as_deref());
        }
    }

    /// Applies the changes in order, through SteelMC's own calls, on this thread. Stops early if the mod is
    /// switched off meanwhile (a nested call failed), or at the update limit or `MAX_NESTING`.
    pub(crate) fn apply(self, owner: super::hooks::ModRef) {
        if self.0.is_empty() {
            return;
        }
        let depth = APPLYING.with_borrow(Vec::len);
        let limit = remaining_limit();
        if depth >= MAX_NESTING || limit <= 0 {
            stopped(owner.id());
            return;
        }
        APPLYING.with_borrow_mut(|a| a.push(owner.id()));
        let _done = Applying;
        for w in self.0 {
            if owner.is_off() {
                return;
            }
            // A nested change is another hook's, which may well concern the block.
            let outer = APPLYING_FOR.replace(w.by);
            match w.change {
                Change::Block { pos, state } => {
                    w.world.set_block_with_limit(pos, state, UpdateFlags::UPDATE_ALL, limit - 1);
                }
                Change::Tick { pos, block, delay } => w.world.schedule_block_tick_default(pos, block, delay),
                Change::Drop { pos, stacks } => {
                    for stack in stacks.into_iter().filter(|_| super::happenings::may_drop(1)) {
                        w.world.pop_resource(pos, stack);
                    }
                }
                Change::Loot { pos, table } if super::happenings::may_drop(1) => super::data::loot::drop_at(&w.world, owner.id(), pos, &table),
                Change::Items { from, to, item, n } => super::kept::moving::items(&w.world, from, to, item, n, w.by),
                Change::Number { from, to, name, n } => super::kept::moving::amount(&w.world, from, to, &name, n),
                Change::Sound { pos, sound, source, volume, pitch } => super::sounds::play(&w.world, pos, sound, source, volume, pitch),
                Change::Particles(burst) => super::particles::send(&w.world, *burst),
                Change::Spawn { pos, kind } if super::happenings::may_spawn() => super::entities::spawn(&w.world, owner.id(), pos, kind),
                Change::Loot { .. } | Change::Spawn { .. } => {}
                Change::World(what) => super::asking::apply(&w.world, *what),
                Change::Entity { id, what } => super::entities::apply(&w.world, owner.id(), &id, *what),
                Change::Data { slot, key, value } => super::saved::apply(Some(&w.world), slot, key, value),
            }
            APPLYING_FOR.set(outer);
        }
    }
}

/// Pops this thread's `APPLYING` entry when applying ends.
struct Applying;

impl Drop for Applying {
    fn drop(&mut self) {
        APPLYING.with_borrow_mut(Vec::pop);
    }
}

/// When the last "writes stopped" warning was logged (seconds since 1970), so a looping mod doesn't fill the log.
static LAST_STOP_WARNING: AtomicU64 = AtomicU64::new(0);

/// A chain of writes reached the limit: its remaining writes are dropped, with a warning at most once a minute.
fn stopped(innermost: &'static str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let last = LAST_STOP_WARNING.load(Ordering::Relaxed);
    if now < last + 60 || LAST_STOP_WARNING.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let mut chain = APPLYING.with_borrow(Clone::clone);
    chain.push(innermost);
    chain.dedup();
    log::warn!(
        "[Weld API] a chain of world changes from mod(s) {} went too deep (each change causing the next, through \
         `placed` or damage hooks), so its remaining changes were dropped, as vanilla stops runaway block updates. Often a \
         `placed` hook that keeps changing its own block, or a damage hook that hurts again. This warning repeats at most once a minute.",
        chain.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ")
    );
}

/// Hook (`head` on `World::set_block_with_limit`): a `set_block` starts with this update limit; writes applied
/// inside it (from a `placed` hook) carry it on. `set_block_ended` pops it.
pub fn set_block_started(
    world: &Arc<World>,
    pos: &mut BlockPos,
    state: &mut BlockStateId,
    _flags: &mut UpdateFlags,
    limit: &mut i32,
) -> Option<bool> {
    super::saved::block_changing(world, *pos, &block_of(*state));
    LIMITS.with_borrow_mut(|l| l.push(*limit));
    None
}

/// Hook (`head` on `World::set_block_if_unchanged_with_limit`), as `set_block_started`.
pub fn set_block_if_unchanged_started<R>(
    world: &Arc<World>,
    pos: &mut BlockPos,
    expected: &mut BlockStateId,
    state: &mut BlockStateId,
    _flags: &mut UpdateFlags,
    limit: &mut i32,
) -> Option<R> {
    use crate::world::LevelReader as _;
    if world.get_block_state(*pos) == *expected {
        super::saved::block_changing(world, *pos, &block_of(*state));
    }
    LIMITS.with_borrow_mut(|l| l.push(*limit));
    None
}

/// A state's block key (for saved block data, which goes with its block).
fn block_of(state: BlockStateId) -> String {
    use steel_registry::blocks::block_state_ext::BlockStateExt as _;
    state.get_block().key.to_string()
}

/// Hook (`tail` on both): the `set_block` ended.
pub fn set_block_ended<R>(_world: &Arc<World>, _result: &mut R) {
    LIMITS.with_borrow_mut(Vec::pop);
}

/// Blocks for the tests below, registered only in steel-core's test build (`register_all`), under their own mod
/// ids so a test that makes a mod fail doesn't switch off another test's blocks.
#[cfg(test)]
pub(crate) fn register_test_blocks(reg: &mut super::Registrar<'_>) {
    use super::hooks::{Pos, State};
    use super::loot::Loot;

    let up = |p: Pos| Pos { y: p.y + 1, ..p };
    reg.owner = "weld_test";
    // Changes its own state on every change: a chain that never ends on its own.
    let _ = reg
        .block("toggle")
        .copy_of("minecraft:redstone_lamp")
        .drops(Loot::nothing())
        .on_placed(|ctx| {
            let lit = ctx.state().property("lit").as_deref() == Some("true");
            let next = ctx.state().with("lit", if lit { "false" } else { "true" }).expect("lamps have `lit`");
            ctx.world().set_block(ctx.pos(), next);
        })
        .register();
    // As `toggle`, noting where the stack is at each level: how much stack one level of nesting costs.
    let _ = reg
        .block("deep")
        .copy_of("minecraft:redstone_lamp")
        .drops(Loot::nothing())
        .on_placed(|ctx| {
            let here = 0u8;
            tests::STACK.lock().expect("stack").push(std::ptr::from_ref(&here) as usize);
            let lit = ctx.state().property("lit").as_deref() == Some("true");
            ctx.world().set_block(ctx.pos(), ctx.state().with("lit", if lit { "false" } else { "true" }).expect("lamps have `lit`"));
        })
        .register();
    // Grows upwards to y = 100: a legitimate chain through `placed` hooks.
    let _ = reg
        .block("column")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .on_placed(move |ctx| {
            if ctx.pos().y < 100 && ctx.block_at(up(ctx.pos())).is("minecraft:air") {
                ctx.world().set_block(up(ctx.pos()), ctx.state());
            }
        })
        .register();
    // Lights from a lit neighbour of its own kind or a redstone block: a change reaching the same mod's hook.
    let _ = reg
        .block("chain")
        .copy_of("minecraft:redstone_lamp")
        .drops(Loot::nothing())
        .on_neighbor_changed(|ctx| {
            if ctx.state().property("lit").as_deref() == Some("true") {
                return;
            }
            let p = ctx.pos();
            let near = [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)].map(|(x, y, z)| Pos { x: p.x + x, y: p.y + y, z: p.z + z });
            let lit = |s: State| s.is("minecraft:redstone_block") || (s.is("weld_test:chain") && s.property("lit").as_deref() == Some("true"));
            if near.into_iter().any(|n| lit(ctx.block_at(n))) {
                ctx.world().set_block(p, ctx.state().with("lit", "true").expect("lamps have `lit`"));
            }
        })
        .register();
    // Asks for a tick when placed; the tick puts gold above it. Random ticks put a drop of coal there.
    let _ = reg
        .block("ticker")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .on_placed(|ctx| ctx.world().schedule_tick(ctx.pos(), 2))
        .on_scheduled_tick(move |ctx| ctx.world().set_block(up(ctx.pos()), State::of("minecraft:gold_block").expect("gold")))
        .on_random_tick(move |ctx| ctx.world().drop_items(up(ctx.pos()), [("minecraft:coal", 1)]))
        .register();
    // Notes the update limit its `placed` hook runs under, and places one more above itself.
    let _ = reg
        .block("probe")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .on_placed(move |ctx| {
            tests::PROBE.lock().expect("probe").push(remaining_limit());
            if ctx.block_at(Pos { y: ctx.pos().y - 1, ..ctx.pos() }).is("minecraft:bedrock") {
                ctx.world().set_block(up(ctx.pos()), ctx.state());
            }
        })
        .register();
    // Right-clicked: sets gold above and lets the base run.
    let _ = reg
        .block("user")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .on_used(move |ctx| {
            ctx.world().set_block(up(ctx.pos()), State::of("minecraft:gold_block").expect("gold"));
            super::hooks::Used::Pass
        })
        .register();
    reg.owner = "weld_test_flood";
    // Queues more changes than one call may.
    let _ = reg
        .block("flood")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .on_placed(move |ctx| {
            for _ in 0..=MAX_WRITES {
                ctx.world().set_block(up(ctx.pos()), State::of("minecraft:gold_block").expect("gold"));
            }
        })
        .register();
    reg.owner = "weld_test_trap";
    // Queues two changes, then fails.
    let _ = reg
        .block("trap")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .on_placed(move |ctx| {
            ctx.world().set_block(up(ctx.pos()), State::of("minecraft:gold_block").expect("gold"));
            ctx.world().set_block(up(up(ctx.pos())), State::of("minecraft:gold_block").expect("gold"));
            panic!("on purpose, after queueing two changes");
        })
        .register();
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::{Arc, Mutex};

    use steel_registry::blocks::block_state_ext::BlockStateExt as _;
    use steel_registry::{REGISTRY, RegistryExt};
    use steel_utils::types::UpdateFlags;
    use steel_utils::{BlockPos, BlockStateId, ChunkPos, Identifier};

    use crate::behavior::BLOCK_BEHAVIORS;
    use crate::bootstrap::init_globals;
    use crate::test_support::{TestWorld, fresh_test_world, insert_ready_full_chunk};
    use crate::world::{LevelReader as _, World};

    pub(super) static PROBE: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    pub(super) static STACK: Mutex<Vec<usize>> = Mutex::new(Vec::new());

    fn world(name: &'static str) -> TestWorld {
        init_globals();
        let fixture = fresh_test_world(name);
        insert_ready_full_chunk(&fixture.world, ChunkPos::new(0, 0));
        fixture
    }

    fn state(name: &str) -> BlockStateId {
        let key: Identifier = name.parse().expect("a block key");
        REGISTRY.blocks.get_default_state_id(REGISTRY.blocks.by_key(&key).unwrap_or_else(|| panic!("no block {name}")))
    }

    fn at(world: &Arc<World>, x: i32, y: i32, z: i32) -> String {
        world.get_block_state(BlockPos::new(x, y, z)).get_block().key.to_string()
    }

    fn put(world: &Arc<World>, x: i32, y: i32, z: i32, name: &str) {
        assert!(world.set_block(BlockPos::new(x, y, z), state(name), UpdateFlags::UPDATE_ALL), "set {name}");
    }

    #[test]
    fn a_hooks_change_is_applied_after_it_returns() {
        let fixture = world("writes_tick");
        let w = &fixture.world;
        put(w, 1, 64, 1, "weld_test:ticker");
        let pos = BlockPos::new(1, 64, 1);
        let ticker = REGISTRY.blocks.by_key(&"weld_test:ticker".parse().unwrap()).unwrap();
        assert!(w.has_scheduled_block_tick(pos, ticker), "`on_placed` asked for a tick");
        // The tick, as SteelMC's tick scheduler calls it: the base's, then the hook's change.
        BLOCK_BEHAVIORS.get_behavior(ticker).tick(state("weld_test:ticker"), w, pos);
        assert_eq!(at(w, 1, 65, 1), "minecraft:gold_block");
    }

    #[test]
    fn a_random_tick_hook_makes_the_block_randomly_ticking() {
        init_globals();
        let ticker = REGISTRY.blocks.by_key(&"weld_test:ticker".parse().unwrap()).unwrap();
        let column = REGISTRY.blocks.by_key(&"weld_test:column".parse().unwrap()).unwrap();
        assert!(ticker.randomly_ticking.default, "ticker has on_random_tick");
        assert!(!column.randomly_ticking.default, "stone doesn't tick, and column has no on_random_tick");
    }

    #[test]
    fn a_change_reaches_the_same_mods_hook_along_a_chain() {
        let fixture = world("writes_chain");
        let w = &fixture.world;
        // All in chunk 0, 0 (the one ready chunk).
        for x in 1..11 {
            put(w, x, 64, 3, "weld_test:chain");
        }
        put(w, 0, 64, 3, "minecraft:redstone_block");
        for x in 1..11 {
            let lit = w.get_block_state(BlockPos::new(x, 64, 3)).get_property_str("lit");
            assert_eq!(lit, Some("true"), "lamp {x} of the chain is lit");
        }
    }

    #[test]
    fn a_toggling_placed_hook_stops_at_the_limit_without_failing() {
        let fixture = world("writes_toggle");
        let w = &fixture.world;
        put(w, 2, 64, 2, "weld_test:toggle");
        assert!(!super::super::hooks::ModRef::of("weld_test").is_off(), "a chain that goes too deep isn't a failure");
        assert_eq!(super::APPLYING.with_borrow(Vec::len), 0, "applying ended");
        assert!(super::LIMITS.with_borrow(Vec::is_empty), "every set_block's limit was popped");
    }

    /// The deepest chain Weld allows, on a 1 MiB thread (the Windows release main thread, where join and leave
    /// changes apply): it must finish. Prints the stack one level costs (`--nocapture`), which decides
    /// `MAX_NESTING`; measure it optimised (`--profile weld-dev` or the weld-bench one in `package.rs`), not in a debug build.
    #[test]
    fn the_deepest_chain_fits_a_one_mib_stack() {
        init_globals();
        let run = std::thread::Builder::new().stack_size(1 << 20).spawn(|| {
            let fixture = world("writes_deep");
            STACK.lock().unwrap().clear();
            put(&fixture.world, 14, 64, 14, "weld_test:deep");
            let marks = STACK.lock().unwrap().clone();
            let per_level = (marks[0] - marks[marks.len() - 1]) / (marks.len() - 1);
            (marks.len(), per_level)
        });
        let (levels, per_level) = run.expect("a thread").join().expect("the chain fit in 1 MiB");
        println!("weld: {levels} levels of nesting, {per_level} bytes of stack each ({} KiB in all)", levels * per_level / 1024);
        assert!(levels >= super::MAX_NESTING, "it went as deep as allowed");
    }

    #[test]
    fn a_legitimate_chain_of_forty_changes_finishes() {
        let fixture = world("writes_column");
        let w = &fixture.world;
        put(w, 4, 60, 4, "weld_test:column");
        for y in 60..=100 {
            assert_eq!(at(w, 4, y, 4), "weld_test:column", "column at y = {y}");
        }
        assert_eq!(at(w, 4, 101, 4), "minecraft:air");
    }

    #[test]
    fn a_change_inside_a_set_block_gets_its_remaining_limit() {
        let fixture = world("writes_probe");
        let w = &fixture.world;
        put(w, 6, 63, 6, "minecraft:bedrock");
        PROBE.lock().unwrap().clear();
        assert!(w.set_block_with_limit(BlockPos::new(6, 64, 6), state("weld_test:probe"), UpdateFlags::UPDATE_ALL, 7));
        assert_eq!(*PROBE.lock().unwrap(), [7, 6], "the hook ran under 7, its change applied with 6");
        assert_eq!(super::remaining_limit(), World::UPDATE_LIMIT, "outside any set_block: the full limit");
    }

    #[test]
    fn queueing_too_many_changes_fails_the_mod_and_applies_none() {
        let fixture = world("writes_flood");
        let w = &fixture.world;
        put(w, 8, 64, 8, "weld_test_flood:flood");
        assert_eq!(at(w, 8, 65, 8), "minecraft:air");
        assert!(super::super::hooks::ModRef::of("weld_test_flood").is_off());
    }

    #[test]
    fn a_hook_that_fails_after_queueing_applies_nothing() {
        let fixture = world("writes_trap");
        let w = &fixture.world;
        put(w, 10, 64, 10, "weld_test_trap:trap");
        assert_eq!(at(w, 10, 65, 10), "minecraft:air");
        assert_eq!(at(w, 10, 66, 10), "minecraft:air");
        assert!(super::super::hooks::ModRef::of("weld_test_trap").is_off());
    }

    #[test]
    fn a_used_hooks_change_applies_after_the_base() {
        use crate::test_support::TestPlayerBuilder;
        use crate::behavior::{BlockHitResult, InventoryAccess};
        use steel_utils::{Direction, types::InteractionHand};

        let fixture = world("writes_used");
        let w = &fixture.world;
        put(w, 12, 64, 12, "weld_test:user");
        let pos = BlockPos::new(12, 64, 12);
        let player = TestPlayerBuilder::new(Arc::clone(w), "Writer", 1).build();
        let hit = BlockHitResult { location: pos.get_center(), direction: Direction::Up, block_pos: pos, miss: false, inside: false, world_border_hit: false };
        let mut inv = InventoryAccess::new(Arc::clone(&player.inventory), InteractionHand::MainHand);
        let user = state("weld_test:user");
        let _ = BLOCK_BEHAVIORS.get_behavior(user.get_block()).use_item_on(user, w, pos, &player, InteractionHand::MainHand, &hit, &mut inv);
        assert_eq!(at(w, 12, 65, 12), "minecraft:gold_block");
    }
}
