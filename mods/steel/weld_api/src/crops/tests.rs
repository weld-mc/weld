use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::blocks::properties::BlockStateProperties;
use steel_registry::{REGISTRY, RegistryExt as _, vanilla_blocks as v};
use steel_utils::Direction;

use super::*;
use crate::behavior::BLOCK_BEHAVIORS;
use crate::mods::weld_api::asking::tests::field;
use crate::mods::weld_api::worn_code::tests::in_hand;
use crate::player::game_mode::use_item_on;
use steel_registry::item_stack::ItemStack;
use steel_registry::items::item::BlockHitResult;
use steel_utils::types::InteractionHand;

/// Example Gems' ruby sprouts: planted by their seeds on farmland only, they grow in light, faster by bone meal, and stop when ripe.
#[test]
fn seeds_plant_a_crop_that_grows() {
    let (t, player) = field("weld_crops");
    let seeds = REGISTRY.items.by_key(&"example_gems:ruby_seeds".parse().unwrap()).unwrap();
    let sprout = REGISTRY.blocks.by_key(&"example_gems:ruby_sprout".parse().unwrap()).unwrap();
    assert!(std::ptr::eq(REGISTRY.items.by_block(sprout), seeds), "picking the block gives the seeds");
    let ground = BlockPos::new(8, 64, 4);
    let at = ground.above();
    let plant = || {
        in_hand(&player, ItemStack::with_count(seeds, 3));
        let hit = BlockHitResult { location: glam::DVec3::new(8.5, 65.0, 4.5), direction: Direction::Up, block_pos: ground, inside: false, miss: false, world_border_hit: false };
        use_item_on(&player, &t.world, InteractionHand::MainHand, &hit);
        t.world.get_block_state(at)
    };
    assert!(plant().is_air(), "not on grass");
    t.world.set_block(ground, v::FARMLAND.default_state().set_value(&BlockStateProperties::MOISTURE, 7), UpdateFlags::UPDATE_ALL);
    let young = plant();
    assert!(std::ptr::eq(young.get_block(), sprout));
    let age = || State { state: t.world.get_block_state(at) }.property("age").unwrap().parse::<u8>().unwrap();
    assert_eq!(age(), 0);
    let behavior = BLOCK_BEHAVIORS.get_behavior(sprout);
    let tick = |n: u32| {
        for _ in 0..n {
            behavior.random_tick(t.world.get_block_state(at), &t.world, at);
        }
    };
    if t.world.raw_brightness(at, 0) >= 9 {
        // Wet farmland alone: one in seven. A hundred and twenty ticks are enough all but once in a million.
        tick(120);
        assert_eq!(age(), 3);
        tick(20);
        assert_eq!(age(), 3, "ripe");
    } else {
        tick(60);
        assert_eq!(age(), 0, "it's dark");
    }
    t.world.set_block(at, young, UpdateFlags::UPDATE_ALL);
    let meal = behavior.as_bonemealable().expect("bone meal helps");
    let mut rng = rand::rng();
    let mut times = 0;
    while meal.is_valid_bonemeal_target(t.world.get_block_state(at), t.world.as_ref(), at) {
        meal.perform_bonemeal(t.world.get_block_state(at), &t.world, &mut rng, at);
        times += 1;
    }
    assert!((2..=3).contains(&times) && age() == 3, "{times}");
    // Without its farmland it goes.
    t.world.set_block(ground, v::DIRT.default_state(), UpdateFlags::UPDATE_ALL);
    assert!(t.world.get_block_state(at).is_air());
}
