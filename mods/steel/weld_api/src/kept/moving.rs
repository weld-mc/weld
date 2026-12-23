//! Items and numbers between blocks (`world.move_items`, `world.move_number`): what vanilla leaves to hoppers.
//!
//! A hook only asks (`writes::Change`); the move happens once its locks are let go, both blocks locked together in
//! SteelMC's order. Any container will do, vanilla's or a mod's: each block's own rules for automation decide what goes in
//! and out, through the sides that touch. For blocks further apart, in goes from above and out from below, as by hoppers.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use steel_registry::blocks::properties::Direction;
use steel_registry::item_stack::ItemStack;
use steel_registry::items::ItemRef;
use steel_utils::{BlockPos, ChunkPos, Downcast as _};

use super::{AWAKE, KeptStore, WeldBlockEntity, wake};
use crate::behavior::blocks::ChestBlock;
use crate::block_entity::SharedBlockEntity;
use crate::inventory::container::Container;
use crate::inventory::lock::{ContainerId, ContainerLockGuard, ContainerRef};
use crate::world::{LevelReader as _, World};

/// The containers of the block at `pos`, with their block entities: one, or a double chest's two.
fn containers(world: &Arc<World>, pos: BlockPos) -> Vec<(SharedBlockEntity, ContainerRef)> {
    let Some(entity) = world.get_block_entity(pos) else { return Vec::new() };
    if let Some(chest) = ChestBlock::get_container(world.get_block_state(pos), world.as_ref(), pos, true) {
        return chest.owners.into_iter().zip(chest.containers).collect();
    }
    ContainerRef::from_block_entity(Arc::clone(&entity)).map(|c| (entity, c)).into_iter().collect()
}

/// The sides a move goes through: out of the one block, into the other.
fn sides(from: BlockPos, to: BlockPos) -> (Direction, Direction) {
    let touching = [Direction::Down, Direction::Up, Direction::North, Direction::South, Direction::West, Direction::East].into_iter().find(|d| from.relative(*d) == to);
    touching.map_or((Direction::Down, Direction::Up), |d| (d, d.opposite()))
}

/// The slots automation reaches through a side.
fn reached(container: &dyn Container, side: Direction) -> Vec<usize> {
    container.slots_for_face(side).map_or_else(|| (0..container.get_container_size()).collect(), <[usize]>::to_vec)
}

/// Puts what fits of `stack` in the containers, on stacks of the same first; returns how many went in.
fn put(guard: &mut ContainerLockGuard, into: &[ContainerId], side: Direction, stack: &ItemStack) -> i32 {
    let mut left = stack.count();
    for empty in [false, true] {
        for &id in into {
            let Some(container) = guard.get_mut(id) else { continue };
            let max = container.get_max_stack_size_for_item(stack);
            for slot in reached(container, side) {
                let there = container.get_item(slot);
                let fits = there.is_empty() == empty && (empty || ItemStack::is_same_item_same_components(there, stack));
                let n = left.min(max - there.count());
                if !fits || n <= 0 || !container.can_place_item_through_face(slot, stack, side) {
                    continue;
                }
                let now = stack.copy_with_count(there.count() + n);
                container.set_item(slot, now);
                left -= n;
                if left == 0 {
                    return stack.count();
                }
            }
        }
    }
    stack.count() - left
}

/// Moves up to `n` items (only `item`, if given) from the block at `from` to the one at `to`. `by`: the block whose
/// `on_block_tick` asked; its own move doesn't wake it.
pub(crate) fn items(world: &Arc<World>, from: BlockPos, to: BlockPos, item: Option<ItemRef>, n: i32, by: Option<BlockPos>) {
    let (sources, targets) = (containers(world, from), containers(world, to));
    let ids = |list: &[(SharedBlockEntity, ContainerRef)]| list.iter().map(|(_, c)| c.container_id()).collect::<Vec<_>>();
    let (out, into) = (ids(&sources), ids(&targets));
    if out.is_empty() || into.is_empty() || out.iter().any(|id| into.contains(id)) {
        return;
    }
    let all: Vec<ContainerRef> = sources.iter().chain(&targets).map(|(_, c)| c.clone()).collect();
    // A chest whose loot can't be made right now stays as it is.
    let Ok(mut guard) = ContainerLockGuard::lock_all(&all) else { return };
    if sources.iter().chain(&targets).any(|(e, _)| e.base().is_removed()) {
        return;
    }
    let kept: Vec<(Arc<KeptStore>, bool)> = sources
        .iter()
        .chain(&targets)
        .filter_map(|(e, _)| e.downcast_ref::<WeldBlockEntity>())
        .map(|e| (Arc::clone(&e.store), e.store.touched.load(Ordering::Acquire)))
        .collect();
    let (out_side, in_side) = sides(from, to);
    let mut left = n;
    for &id in &out {
        let slots = guard.get(id).map(|c| reached(c, out_side)).unwrap_or_default();
        for slot in slots {
            if left <= 0 {
                break;
            }
            let (Some(source), Some(target)) = (guard.get(id), guard.get(into[0])) else { break };
            let stack = source.get_item(slot);
            let wanted = !stack.is_empty() && item.is_none_or(|i| stack.item.key == i.key);
            if !wanted || !source.can_take_item_through_face(slot, stack, out_side) || !source.can_take_item(target, slot, stack) {
                continue;
            }
            let offered = stack.copy_with_count(stack.count().min(left));
            let moved = put(&mut guard, &into, in_side, &offered);
            if moved > 0 && let Some(source) = guard.get_mut(id) {
                source.remove_item(slot, moved);
                left -= moved;
            }
        }
    }
    if left == n {
        return;
    }
    for (store, touched) in kept {
        if by == Some(store.pos) && !touched && store.sleep.load(Ordering::SeqCst) != AWAKE && let Some(container) = guard.get_mut(store.container.container_id()) {
            container.downcast_mut::<super::KeptContainer>().expect("a block's container").fall_asleep();
        }
    }
    for id in out.into_iter().chain(into) {
        guard.set_changed(id);
    }
}

/// The number `name` of the block at `pos`; none when it keeps no such number.
pub(crate) fn number(world: &Arc<World>, pos: BlockPos, name: &str) -> Option<i32> {
    let store = KeptStore::at(world, pos)?;
    let i = store.layout.find_number(name).ok()?;
    Some(store.numbers[i].load(Ordering::Relaxed))
}

/// Moves up to `n` of the number `name` (energy, a fluid) from one block to another that has it too, as far as the other's
/// max allows.
pub(crate) fn amount(world: &Arc<World>, from: BlockPos, to: BlockPos, name: &str, n: i32) {
    let (Some(source), Some(target)) = (KeptStore::at(world, from), KeptStore::at(world, to)) else { return };
    let (Ok(i), Ok(j)) = (source.layout.find_number(name), target.layout.find_number(name)) else { return };
    if from == to {
        return;
    }
    {
        let _locked = ContainerLockGuard::lock_storage(&[source.container.clone(), target.container.clone()]);
        if source.is_gone() || target.is_gone() {
            return;
        }
        let (has, holds) = (source.numbers[i].load(Ordering::Relaxed), target.numbers[j].load(Ordering::Relaxed));
        let moved = n.min(has).min(target.layout.numbers[j].max - holds);
        if moved <= 0 {
            return;
        }
        source.numbers[i].store(has - moved, Ordering::Relaxed);
        target.numbers[j].store(holds + moved, Ordering::Relaxed);
    }
    for pos in [from, to] {
        world.mark_chunk_dirty(ChunkPos::from_block_pos(pos));
        wake(world, pos);
    }
}
