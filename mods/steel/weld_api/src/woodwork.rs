//! What wood does that SteelMC's blocks don't, or only vanilla's: a log an axe strips, a sapling that grows (step9l.md §2).

use std::sync::Arc;

use rand::{Rng, RngExt as _};
use steel_protocol::packets::game::SoundSource;
use steel_registry::blocks::BlockRef;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::blocks::properties::BlockStateProperties;
use steel_registry::feature::ConfiguredFeatureKind;
use steel_registry::vanilla_item_tags::ItemTag;
use steel_registry::{REGISTRY, RegistryEntry as _, RegistryExt as _, sound_events, vanilla_blocks, vanilla_game_events};
use steel_utils::random::worldgen_random::WorldgenRandom;
use steel_utils::types::{InteractionHand, UpdateFlags};
use steel_utils::{BlockPos, BlockStateId, Identifier};
use steel_worldgen::biomes::obfuscate_biome_seed;

use super::adapter::ModBlockBehavior;
use super::{Registrar, registered};
use crate::behavior::blocks::vegetation::bonemealable::Bonemealable;
use crate::behavior::{InteractionResult, UseOnContext};
use crate::entity::LivingEntity as _;
use crate::inventory::equipment::EquipmentSlot;
use crate::world::game_event::GameEventContext;
use crate::world::{LevelReader, World};
use crate::worldgen::feature::{FeatureDecorationRunner, no_nested_features};

// ---- Stripping ----

/// Looks the asked-for blocks up, once every mod's are there.
pub(crate) fn look_up(reg: &mut Registrar<'_>) {
    for (from, to) in std::mem::take(&mut reg.asked_strips) {
        let found = to.parse::<Identifier>().ok().and_then(|k| reg.registry.blocks.by_key(&k));
        let Some(to) = found else {
            reg.errors.push(format!("block \"{}\": `.strips_to(\"{to}\")`: there's no such block", from.key));
            continue;
        };
        reg.out.strips.insert(from.id(), to);
    }
    for (block, tree) in std::mem::take(&mut reg.asked_trees) {
        let found = tree.parse::<Identifier>().ok().and_then(|k| reg.registry.configured_features.by_key(&k));
        match found.map(|f| &f.kind) {
            Some(ConfiguredFeatureKind::Tree(_)) => {}
            Some(_) => reg.errors.push(format!("block \"{block}\": `.grows_tree(\"{tree}\")`: that feature isn't a `minecraft:tree`")),
            None => reg.errors.push(format!("block \"{block}\": `.grows_tree(\"{tree}\")`: there's no such feature (worldgen/feature)")),
        }
    }
}

/// The state of `to` with what it shares with `from`: a log keeps the way it lies.
fn like(from: BlockStateId, to: BlockRef) -> BlockStateId {
    let mut state = to.default_state();
    for (name, value) in from.get_block().properties.iter().map(|p| p.get_name()).filter_map(|n| Some((n, from.get_property_str(n)?))) {
        state = REGISTRY.blocks.try_set_property_by_name(state, name, value).unwrap_or(state);
    }
    state
}

/// Hook (`head` on `block_transformer::use_on`): an axe strips a mod's log, as it does vanilla's, whose list names blocks.
pub fn strip(context: &mut &mut UseOnContext<'_>) -> Option<InteractionResult> {
    let strips = &registered()?.strips;
    if strips.is_empty() {
        return None;
    }
    let (world, pos, player) = (context.world, context.hit_result.block_pos, context.player);
    let old = world.get_block_state(pos);
    let new = like(old, strips.get(&old.get_block().id())?);
    let main = context.hand == InteractionHand::MainHand;
    if !context.inv.with_item(|item| item.item().has_tag(ItemTag::AXES)) || (main && holds_shield(player)) {
        return None;
    }
    let creative = player.has_infinite_materials();
    let broken = context.inv.with_item(|item| {
        let axe = item.item();
        item.hurt_and_break(1, creative).then_some(axe)
    });
    if let Some(axe) = broken {
        player.on_equipped_item_broken(axe, if main { EquipmentSlot::MainHand } else { EquipmentSlot::OffHand });
    }
    world.set_block(pos, new, UpdateFlags::UPDATE_ALL_IMMEDIATE);
    world.play_sound_at(&sound_events::ITEM_AXE_STRIP, SoundSource::Blocks, pos.get_center(), 1.0, 1.0, None);
    world.game_event(&vanilla_game_events::BLOCK_CHANGE, pos, &GameEventContext::new(Some(&**player), Some(new)));
    // The game doesn't know that this block can be stripped, so the server swings the arm.
    Some(InteractionResult::SuccessServer)
}

/// As vanilla: with a shield in the other hand the axe waits, unless the player sneaks.
fn holds_shield(player: &crate::player::Player) -> bool {
    use steel_registry::data_components::vanilla_components::BLOCKS_ATTACKS;
    !player.is_secondary_use_active() && player.inventory.lock().get_item_in_hand(InteractionHand::OffHand).has(BLOCKS_ATTACKS)
}

// ---- Growing ----

/// A random tick of a block that `grows_tree`: in light, about one in seven, as vanilla's saplings.
pub(crate) fn random_tick(trees: &[String], state: BlockStateId, world: &Arc<World>, pos: BlockPos) {
    let mut rng = rand::rng();
    if world.raw_brightness(pos.above(), world.sky_darkening()) >= 9 && rng.random_range(0..7) == 0 {
        advance(trees, state, world, pos, &mut rng);
    }
}

/// A sapling's second stage first, then the tree.
pub(crate) fn advance(trees: &[String], state: BlockStateId, world: &Arc<World>, pos: BlockPos, rng: &mut dyn Rng) {
    if state.try_get_value(&BlockStateProperties::STAGE) == Some(0) {
        world.set_block(pos, state.set_value(&BlockStateProperties::STAGE, 1), UpdateFlags::UPDATE_NONE);
    } else {
        grow(trees, state, world, pos, rng);
    }
}

/// Puts a tree in the block's place. Where there's no room the block stays, and nothing else changes.
fn grow(trees: &[String], state: BlockStateId, world: &Arc<World>, pos: BlockPos, rng: &mut dyn Rng) -> bool {
    let Some(tree) = trees.get(rng.random_range(0..trees.len().max(1))) else { return false };
    let Some(ConfiguredFeatureKind::Tree(config)) = tree.parse::<Identifier>().ok().and_then(|k| REGISTRY.configured_features.by_key(&k)).map(|f| &f.kind) else {
        return false;
    };
    let air = vanilla_blocks::AIR.default_state();
    world.set_block(pos, air, UpdateFlags::UPDATE_NONE);
    let mut random = WorldgenRandom::from_seed(rng.random());
    let mut level = Arc::clone(world);
    let placed = FeatureDecorationRunner::place_tree_feature(&mut level, &REGISTRY, &mut random, config, pos, obfuscate_biome_seed(world.seed()), no_nested_features);
    if !placed {
        world.set_block(pos, state, UpdateFlags::UPDATE_NONE);
    } else if world.get_block_state(pos) == air {
        world.send_block_updated(pos);
    }
    placed
}

/// Bone meal, on a block that `grows_tree`: works at 45 in 100, as on vanilla's saplings.
impl Bonemealable for ModBlockBehavior {
    fn is_valid_bonemeal_target(&self, _state: BlockStateId, _world: &dyn LevelReader, _pos: BlockPos) -> bool {
        true
    }

    fn is_bonemeal_success(&self, _state: BlockStateId, _world: &Arc<World>, rng: &mut dyn Rng, _pos: BlockPos) -> bool {
        rng.random::<f32>() < 0.45
    }

    fn perform_bonemeal(&self, state: BlockStateId, world: &Arc<World>, rng: &mut dyn Rng, pos: BlockPos) {
        advance(self.trees(), state, world, pos, rng);
    }
}
