//! Blocks a mod breaks as a player (`ev.break_block_as_player(pos)`, api.md 9b, V2): queued, then run at the
//! player's next tick spot through SteelMC's own `destroy_block`, so the tool, the drops, the break events and
//! protection all apply as if the player broke it. Vein mining and tree felling are built on this.
//!
//! Each break is checked again when it runs: the same world, the same block still there, the player may build
//! there (spawn protection), the same item in the same hotbar slot (a pickaxe that broke stops the rest), and
//! no unbreakable block (bedrock) outside Creative. A player has at most `MAX_QUEUED` waiting; more are dropped.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_utils::types::InteractionHand;
use steel_utils::{BlockPos, BlockStateId, Identifier};
use uuid::Uuid;

use crate::entity::{Entity as _, LivingEntity as _};
use crate::player::Player;
use crate::world::World as SteelWorld;

/// The most breaks a player may have waiting: all run in one tick, so this is also the per-tick cap.
pub const MAX_QUEUED: usize = 64;

struct Queued {
    world: Weak<SteelWorld>,
    pos: BlockPos,
    state: BlockStateId,
    item: Identifier,
    slot: u8,
}

static QUEUE: Mutex<Option<HashMap<Uuid, Vec<Queued>>>> = Mutex::new(None);
/// Whether `QUEUE` may have entries: every player's tick checks it, so the lock is taken only when needed.
static ANY: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Set while a queued break runs: the break events' `by_mod()`.
    static BY_MOD: Cell<bool> = const { Cell::new(false) };
}

/// Whether the break being handled was queued by a mod.
pub(crate) fn by_mod() -> bool {
    BY_MOD.with(Cell::get)
}

/// Queues a break of `pos` in the player's world, as the player, of the block that was there when the mod asked.
/// Looks at what they hold, so never from inside a mod (`events::Asked`).
pub(crate) fn queue(player: &Player, pos: BlockPos, state: BlockStateId) {
    let world = player.get_world();
    if state.is_air() {
        return;
    }
    let (item, slot) = held(player);
    let mut queue = super::lock(&QUEUE);
    let mine = queue.get_or_insert_with(HashMap::new).entry(player.gameprofile.id()).or_default();
    if mine.len() < MAX_QUEUED {
        mine.push(Queued { world: Arc::downgrade(&world), pos, state, item, slot });
        ANY.store(true, Ordering::Release);
    }
}

fn held(player: &Player) -> (Identifier, u8) {
    let inventory = player.inventory.lock();
    (inventory.get_item_in_hand(InteractionHand::MainHand).item.key.clone(), inventory.get_selected_slot())
}

/// The player's tick spot: runs their waiting breaks (the queue's lock isn't held meanwhile: a break's events
/// may queue more, for the next tick).
pub(crate) fn run(player: &Player) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let mine = {
        let mut queue = super::lock(&QUEUE);
        let Some(map) = queue.as_mut() else { return };
        let mine = map.remove(&player.gameprofile.id());
        ANY.store(!map.is_empty(), Ordering::Release);
        mine
    };
    let Some(mine) = mine else { return };
    if player.is_dead_or_dying() {
        return;
    }
    let world = player.get_world();
    for q in mine {
        if !q.world.upgrade().is_some_and(|w| Arc::ptr_eq(&w, &world)) || world.get_block_state(q.pos) != q.state {
            continue;
        }
        if held(player) != (q.item.clone(), q.slot) {
            // The tool broke or the player switched: the rest isn't theirs to break any more.
            break;
        }
        if !player.may_interact(&world, q.pos) {
            continue;
        }
        let unbreakable = q.state.get_block().config.destroy_time < 0.0;
        if unbreakable && !player.get_abilities().instabuild {
            continue;
        }
        let _by_mod = ByMod::set();
        player.block_breaking.lock().destroy_block(player, &world, q.pos);
    }
}

/// The player left: their waiting breaks are dropped.
pub(crate) fn forget(player: &Player) {
    if let Some(map) = super::lock(&QUEUE).as_mut() {
        map.remove(&player.gameprofile.id());
    }
}

/// Marks a queued break as running until dropped (also when a handler panics).
struct ByMod;

impl ByMod {
    fn set() -> Self {
        BY_MOD.with(|b| b.set(true));
        Self
    }
}

impl Drop for ByMod {
    fn drop(&mut self) {
        BY_MOD.with(|b| b.set(false));
    }
}

/// `arg` on `destroy_block_effect`'s viewer to skip, in `destroy_block`: a player's own break isn't sent to them
/// (their game plays it), but a queued one is, since their game never predicted it.
pub fn break_effect_viewer(skip: Option<i32>) -> Option<i32> {
    if by_mod() { None } else { skip }
}
