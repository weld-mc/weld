//! Blocks that grow by a number of theirs (`.crop(3)`, `.grows("age")`, step9l.md §7), at the pace of vanilla's crops: farmland below and
//! around, wet or dry, and their own kind beside them count as for wheat. Vanilla's own crops keep to their own `age` and seeds, so a
//! mod's can't be copies of them.

use std::sync::Arc;

use rand::{Rng, RngExt as _};
use steel_utils::types::UpdateFlags;
use steel_utils::{BlockPos, BlockStateId};

use super::block_states::Values;
use super::hooks::State;
use super::own_states::{OwnBlock, is_upper, lower};
use crate::behavior::blocks::vegetation::bonemealable::Bonemealable;
use crate::behavior::blocks::vegetation::crop_block::crop_growth_speed;
use crate::world::{LevelReader, World};

impl OwnBlock {
    /// What grows, and how far it is and can be. Of a block two high, its lower half.
    fn age(&self, state: BlockStateId) -> Option<(&str, u8, u8)> {
        let spec = &self.placing.spec;
        let name = spec.grows.as_deref()?;
        let Values::Number(_, last) = &spec.states.iter().find(|(n, _)| n == name)?.1 else { return None };
        Some((name, State { state }.property(name)?.parse().ok()?, *last))
    }

    fn set_age(&self, state: BlockStateId, world: &Arc<World>, pos: BlockPos, age: u8) {
        if let Some((name, _, last)) = self.age(state)
            && let Some(older) = (State { state }).with(name, &age.min(last).to_string())
        {
            world.set_block(pos, older.state, UpdateFlags::UPDATE_CLIENTS);
        }
    }

    fn is_top(&self, state: BlockStateId) -> bool {
        self.placing.spec.two_high && is_upper(state)
    }

    /// A random tick: once in 25 divided by the speed, and one.
    pub(super) fn grow_now_and_then(&self, state: BlockStateId, world: &Arc<World>, pos: BlockPos) {
        let Some((_, age, _)) = self.age(state).filter(|(_, age, last)| age < last && !self.is_top(state)) else { return };
        if world.raw_brightness(pos, 0) < 9 {
            return;
        }
        let chance = (25.0 / crop_growth_speed(self.block, world.as_ref(), pos)) as u32 + 1;
        if rand::rng().random_range(0..chance) == 0 {
            self.set_age(state, world, pos, age + 1);
        }
    }
}

impl Bonemealable for OwnBlock {
    fn is_valid_bonemeal_target(&self, state: BlockStateId, _world: &dyn LevelReader, _pos: BlockPos) -> bool {
        self.age(state).is_some_and(|(_, age, last)| age < last)
    }

    /// Vanilla's 2 to 5 of wheat's 7, as much of its own.
    fn perform_bonemeal(&self, state: BlockStateId, world: &Arc<World>, rng: &mut dyn Rng, pos: BlockPos) {
        let Some((_, age, last)) = self.age(state) else { return };
        let more = (rng.random_range(2..=5) * u32::from(last) + 3) / 7;
        // Both halves of a block two high say the same; the lower one tells the upper.
        let (state, pos) = if self.is_top(state) { (lower(state), pos.below()) } else { (state, pos) };
        self.set_age(state, world, pos, age.saturating_add(more.max(1) as u8));
    }
}

#[cfg(test)]
mod tests;
