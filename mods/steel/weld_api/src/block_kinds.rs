//! Blocks of vanilla's kinds: stairs, doors, flowers (design: docs/design/step9l.md §2).
//!
//! A mod's `copy_of("minecraft:stone_stairs").vanilla_behavior()` acts as those stairs do. What that needs beside SteelMC's behaviour
//! is here: the tags a kind goes by, the item that places two halves, and the kinds Weld Client can't make.

use steel_registry::blocks::BlockRef;
use steel_registry::{Registry, TaggedRegistryExt as _};
use steel_utils::{Direction, Identifier};

use crate::behavior::ItemBehavior;
use crate::behavior::items::{BlockItem, DoubleHighBlockItem, HangingSignItem, PlaceOnWaterBlockItem, StandingAndWallBlockItem};

/// Vanilla's class of a vanilla block, and of its item.
pub(crate) fn of(source: &Identifier) -> (&'static str, &'static str) {
    if &*source.namespace == "minecraft" { crate::behavior::block_behaviors::weld_kind(&source.path) } else { ("", "") }
}

/// Kinds Weld Client can't make another of: they are tied to one other block, or put themselves in a table of the game in place of
/// vanilla's own. `BlockCopiesTest` in Weld Client has the same list.
const ONE_OF_A_KIND: &[&str] = &["AmethystClusterBlock", "AttachedStemBlock", "CandleCakeBlock", "FlowerPotBlock", "InfestedBlock", "InfestedRotatedPillarBlock", "StemBlock"];

/// Whether it's one of vanilla's signs, which only a set or a wood copies: their names, items and wall halves go together.
pub(crate) fn is_sign(source: &Identifier) -> bool {
    ["StandingSignBlock", "WallSignBlock", "CeilingHangingSignBlock", "WallHangingSignBlock"].contains(&of(source).0)
}

/// Why `source` can't be copied, if it can't.
pub(crate) fn problem(registry: &Registry, source: BlockRef) -> Option<&'static str> {
    if is_sign(&source.key) {
        return Some("a sign is part of a set: `reg.block_set(..).sign()`, or a `reg.wood(..)`");
    }
    if registry.block_entity_types.has_block_entity(source) {
        return Some("it needs a block entity, which modded blocks can't have; `.keeps(..)` gives a block of your own something to hold");
    }
    ONE_OF_A_KIND.contains(&of(&source.key).0).then_some("it only goes with one other vanilla block")
}

/// Whether a Weld Client from before format 19 can make it.
pub(crate) fn plain(source: &Identifier) -> bool {
    ["", "Block", "DropExperienceBlock", "RedstoneLampBlock", "NetherPortalBlock"].contains(&of(source).0)
}

/// Whether it can show items (9f-6), which Weld Client has classes of its own for.
pub(crate) fn can_show(source: &Identifier) -> bool {
    ["", "Block", "DropExperienceBlock", "RedstoneLampBlock"].contains(&of(source).0)
}

/// The tags by which the game knows a kind: a fence joins what's in `fences`, mobs open what's in `mob_interactable_doors`, leaves stay by
/// what's in `logs`. None that say what it's made of (`oak_logs`, `diamond_ores`, `c:..`): those choose recipes and other mods'
/// rules. How it's mined is `mined_with`'s.
const KIND_TAGS: &[&str] = &[
    "all_hanging_signs", "all_signs", "bars", "beds", "buttons", "can_glide_through", "candles", "ceiling_hanging_signs", "chains", "climbable", "combination_step_sound_blocks", "crops", "doors",
    "fall_damage_resetting", "fence_gates", "fences", "flowers", "ice", "impermeable", "inside_step_sound_blocks", "lanterns", "leaves", "logs",
    "logs_that_burn", "maintains_farmland", "mob_interactable_doors", "overworld_natural_logs", "planks", "pressure_plates", "rails", "replaceable",
    "replaceable_by_trees", "saplings", "signs", "slabs", "small_flowers", "stairs", "standing_signs", "stone_buttons", "stone_pressure_plates", "sword_efficient",
    "sword_instantly_mines", "trapdoors", "wall_hanging_signs", "wall_post_override", "wall_signs", "walls", "washed_away_by_fluids", "wooden_buttons", "wooden_doors", "wooden_fences",
    "wooden_pressure_plates", "wooden_slabs", "wooden_stairs", "wooden_trapdoors", "wool_carpets",
];

fn vanilla(name: &str) -> Identifier {
    Identifier::new("minecraft", name.to_owned())
}

/// The block tags of `source` that say its kind.
pub(crate) fn tags(registry: &Registry, source: BlockRef) -> Vec<&'static str> {
    let has = |name: &&str| registry.blocks.get_tag(&vanilla(name)).is_some_and(|all| all.iter().any(|b| b.key == source.key));
    KIND_TAGS.iter().copied().filter(has).collect()
}

/// The same tag for items, if there is one (`stairs`, but not `climbable`).
pub(crate) fn for_items(registry: &Registry, tag: &'static str) -> Option<&'static str> {
    // The one kind whose item tag, by which it burns, is called otherwise.
    let tag = if tag == "ceiling_hanging_signs" { "hanging_signs" } else { tag };
    registry.items.get_tag(&vanilla(tag)).map(|_| tag)
}

/// The item that places a block like `source`: a door's puts down both halves, a lily pad's goes on water, a sign's stands or goes on a wall.
pub(crate) fn item(source: BlockRef, block: BlockRef, wall: Option<BlockRef>) -> Box<dyn ItemBehavior> {
    match (of(&source.key).1, wall) {
        ("HangingSignItem", Some(wall)) => return Box::new(HangingSignItem::new(block, wall)),
        (_, Some(wall)) => return Box::new(StandingAndWallBlockItem::new(block, wall, Direction::Down)),
        _ => {}
    }
    match of(&source.key).1 {
        "DoubleHighBlockItem" => Box::new(DoubleHighBlockItem::new(block)),
        "PlaceOnWaterBlockItem" => Box::new(PlaceOnWaterBlockItem::new(block)),
        _ => Box::new(BlockItem::new(block)),
    }
}

/// Whether vanilla counts the block as solid: what rain, suffocating and a flow's direction go by.
pub(crate) fn solid(registry: &Registry, source: BlockRef) -> bool {
    registry.blocks.is_in_tag(source, &Identifier::new("minecraft", "blocks_motion_no_leaves"))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use glam::DVec3;
    use steel_registry::blocks::block_state_ext::BlockStateExt as _;
    use steel_registry::item_stack::ItemStack;
    use steel_registry::{REGISTRY, RegistryExt as _, vanilla_blocks as v, vanilla_items};
    use steel_utils::types::{GameType, InteractionHand, UpdateFlags};
    use steel_utils::{BlockPos, ChunkPos, Downcast as _};

    use super::*;
    use crate::behavior::{BlockHitResult, ITEM_BEHAVIORS, UseOnContext};
    use crate::bootstrap::init_globals;
    use crate::entity::Entity as _;
    use crate::entity::entities::ItemEntity;
    use crate::player::game_mode::use_item_on;
    use crate::test_support::{TestPlayerBuilder, dropped_items, fresh_test_world, insert_ready_full_chunk};

    #[test]
    fn a_kind_is_told_by_its_tags_not_by_what_its_made_of() {
        let r = Registry::new_vanilla();
        assert_eq!(tags(&r, &v::OAK_DOOR), ["doors", "mob_interactable_doors", "wooden_doors"]);
        assert_eq!(tags(&r, &v::OAK_LOG), ["logs", "logs_that_burn", "overworld_natural_logs"]);
        assert_eq!(tags(&r, &v::STONE_BRICK_STAIRS), ["stairs"]);
        assert!(tags(&r, &v::DIAMOND_ORE).is_empty());
        assert_eq!((for_items(&r, "stairs"), for_items(&r, "climbable"), for_items(&r, "ceiling_hanging_signs")), (Some("stairs"), None, Some("hanging_signs")));
        for name in KIND_TAGS {
            assert!(r.blocks.get_tag(&vanilla(name)).is_some(), "vanilla has no {name}");
        }
        assert_eq!(of(&v::OAK_DOOR.key), ("DoorBlock", "DoubleHighBlockItem"));
        assert_eq!((of(&v::PEONY.key).1, of(&v::LILY_PAD.key).1, of(&v::OAK_STAIRS.key).1), ("DoubleHighBlockItem", "PlaceOnWaterBlockItem", "BlockItem"));
        assert!(plain(&v::STONE.key) && plain(&v::DIAMOND_ORE.key) && !plain(&v::REDSTONE_ORE.key) && !plain(&v::OAK_STAIRS.key));
        // Every class of the list is one SteelMC has: a renamed one would be let through.
        for class in ONE_OF_A_KIND {
            assert!(r.blocks.iter().any(|(_, b)| of(&b.key).0 == *class), "no block is a {class}");
        }
        assert!(problem(&r, &v::POTTED_POPPY).is_some() && problem(&r, &v::CHEST).is_some() && problem(&r, &v::RED_CANDLE_CAKE).is_some() && problem(&r, &v::OAK_STAIRS).is_none());
    }

    fn gems(name: &'static str) -> BlockRef {
        REGISTRY.blocks.by_key(&Identifier::new_static("example_gems", name)).unwrap()
    }

    #[test]
    fn a_copy_is_in_its_kinds_tags_with_its_item() {
        init_globals();
        let block = |tag: &str, b: BlockRef| REGISTRY.blocks.get_tag(&vanilla(tag)).unwrap().iter().any(|x| std::ptr::eq(*x, b));
        let item = |tag: &str, b: BlockRef| REGISTRY.items.get_tag(&vanilla(tag)).unwrap().iter().any(|x| std::ptr::eq(*x, REGISTRY.items.by_block(b)));
        let (door, bloom) = (gems("ruby_door"), gems("ruby_bloom"));
        assert!(block("doors", door) && block("mob_interactable_doors", door) && item("doors", door) && item("wooden_doors", door));
        assert!(block("small_flowers", bloom) && block("flowers", bloom) && item("small_flowers", bloom));
        assert_eq!(crate::mods::weld_api::registered().unwrap().bundle_format(), 20);
    }

    #[test]
    fn a_door_is_placed_whole_opens_and_drops_once_and_a_flower_wants_earth() {
        init_globals();
        let t = fresh_test_world("weld_kinds");
        let world = &t.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let player = TestPlayerBuilder::new(Arc::clone(world), "Builder", 9701).build();
        player.base().set_position_local(DVec3::new(4.5, 65.0, 8.5));
        player.set_client_loaded(true);
        let floor = BlockPos::new(4, 64, 4);
        let put = |of: BlockRef| {
            let item = REGISTRY.items.by_block(of);
            player.inventory.lock().set_selected_item(ItemStack::with_count(item, 2));
            let hit = BlockHitResult { location: floor.get_center(), direction: Direction::Up, block_pos: floor, miss: false, inside: false, world_border_hit: false };
            let _ = ITEM_BEHAVIORS.get_behavior(item).use_on(&mut UseOnContext::new(&player, InteractionHand::MainHand, hit, world, Arc::clone(&player.inventory)));
            player.inventory.lock().get_selected_item().count()
        };
        let at = |up: i32| world.get_block_state(floor.above_n(up));
        let half = |up: i32| at(up).get_property_str("half");

        assert!(world.set_block(floor, v::STONE.default_state(), UpdateFlags::UPDATE_ALL));
        assert_eq!(put(gems("ruby_bloom")), 2, "no flower on stone");
        assert_eq!(put(gems("ruby_door")), 1);
        assert_eq!((half(1), half(2)), (Some("lower"), Some("upper")));

        // By hand, through Weld's adapter, both halves.
        let hit = BlockHitResult { location: floor.above().get_center(), direction: Direction::North, block_pos: floor.above(), miss: false, inside: false, world_border_hit: false };
        player.inventory.lock().set_selected_item(ItemStack::empty());
        let _ = use_item_on(&player, world, InteractionHand::MainHand, &hit);
        assert_eq!([at(1), at(2)].map(|s| s.get_property_str("open")), [Some("true"); 2]);

        // Breaking the upper half drops the one door.
        player.set_game_mode(GameType::Survival);
        player.inventory.lock().set_selected_item(ItemStack::new(&vanilla_items::IRON_PICKAXE));
        player.block_breaking.lock().destroy_block(&player, world, floor.above_n(2));
        let dropped = || {
            let of = |s: &ItemStack| format!("{} {}", s.count(), s.item().key);
            dropped_items(world, floor.get_center()).iter().filter_map(|e| e.downcast_ref::<ItemEntity>().map(|i| of(&i.get_item()))).collect::<Vec<_>>()
        };
        assert!(at(1).is_air() && at(2).is_air());
        assert_eq!(dropped(), ["1 example_gems:ruby_door"]);

        assert!(world.set_block(floor, v::GRASS_BLOCK.default_state(), UpdateFlags::UPDATE_ALL));
        assert_eq!(put(gems("ruby_bloom")), 1);
        assert!(std::ptr::eq(at(1).get_block(), gems("ruby_bloom")));
        assert!(world.set_block(floor, v::STONE.default_state(), UpdateFlags::UPDATE_ALL));
        assert!(at(1).is_air(), "gone with its earth");
    }
}
