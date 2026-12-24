use std::collections::BTreeMap;
use std::sync::Arc;

use glam::DVec3;
use steel_registry::blocks::BlockRef;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::item_stack::ItemStack;
use steel_registry::items::item::BlockHitResult;
use steel_registry::{REGISTRY, Registry, TaggedRegistryExt as _, vanilla_blocks as v, vanilla_items};
use steel_utils::types::{GameType, InteractionHand, UpdateFlags};
use steel_utils::{BlockPos, BlockStateId, ChunkPos, Direction, Downcast as _, Identifier};

use super::*;
use crate::behavior::{BLOCK_BEHAVIORS, ITEM_BEHAVIORS, InteractionResult, UseOnContext};
use crate::bootstrap::init_globals;
use crate::entity::Entity as _;
use crate::entity::entities::ItemEntity;
use crate::mods::weld_api::loot::{Tier, Tool};
use crate::mods::weld_api::{package, woodwork};
use crate::test_support::{TestPlayerBuilder, dropped_items, fresh_test_world, insert_ready_full_chunk};

fn gems(name: &str) -> BlockRef {
    REGISTRY.blocks.by_key(&Identifier::new("example_gems", name.to_owned())).unwrap_or_else(|| panic!("no {name}"))
}

#[test]
fn pieces_are_called_as_vanillas() {
    let name = |set: &str, piece| SetSpec::blocks(set).name_of(set, piece);
    assert_eq!(name("ruby_bricks", Piece::Stairs), "ruby_brick_stairs");
    assert_eq!(name("ruby_tiles", Piece::Wall), "ruby_tile_wall");
    assert_eq!((name("ruby_block", Piece::Block), name("ruby_block", Piece::Slab)), ("ruby_block".into(), "ruby_slab".into()));
    assert_eq!(name("ruby_planks", Piece::Door), "ruby_door");
    assert_eq!(name("slate", Piece::Button), "slate_button");
    let wood = SetSpec::wood("gemwood");
    let all: Vec<String> = wood.pieces.iter().map(|p| wood.name_of("gemwood", *p)).collect();
    assert_eq!(all.join(" "), "gemwood_log gemwood_wood stripped_gemwood_log stripped_gemwood_wood gemwood_planks gemwood_stairs gemwood_slab gemwood_fence gemwood_fence_gate gemwood_door gemwood_trapdoor gemwood_pressure_plate gemwood_button gemwood_leaves gemwood_sapling gemwood_sign gemwood_wall_sign gemwood_hanging_sign gemwood_wall_hanging_sign");
    // The two that share an item come and go together.
    let mut set = SetSpec::blocks("ruby_block");
    set.with(Piece::HangingSign);
    set.with(Piece::WallHangingSign);
    assert_eq!(set.pieces, [Piece::Block, Piece::HangingSign, Piece::WallHangingSign]);
    set.without(Piece::WallHangingSign);
    assert_eq!(set.pieces, [Piece::Block]);
}

#[test]
fn a_piece_copies_its_family_or_the_kind_with_the_sets_hardness() {
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "t";
    let copies = |reg: &Registrar<'_>, name: &str| reg.out.client.iter().find(|e| e.id.path == name).map(|e| e.copy_of.path.to_string()).unwrap();
    let _ = reg.block_set("ruby_bricks").copy_of("minecraft:deepslate_bricks").stairs().slab().wall().fence().register();
    let _ = reg.block_set("obsidian_tiles").copy_of("minecraft:obsidian").stairs().button().strength(9.0).register();
    let _ = reg.block_set("cut_tin").copy_of("minecraft:cut_copper").stairs().register();
    let _ = reg.block_set("tin").copy_of("minecraft:obsidian").slab().register();
    let _ = reg.wood("fungus").planks_like("minecraft:crimson_planks").without(Piece::Sapling).register();
    assert_eq!(reg.errors, Vec::<String>::new());
    assert_eq!(["ruby_bricks", "ruby_brick_stairs", "ruby_brick_wall", "ruby_brick_fence"].map(|n| copies(&reg, n)), ["deepslate_bricks", "deepslate_brick_stairs", "deepslate_brick_wall", "nether_brick_fence"]);
    assert_eq!(["obsidian_tile_stairs", "cut_tin_stairs"].map(|n| copies(&reg, n)), ["stone_stairs", "stone_stairs"], "not copper's, which rust into vanilla's");
    assert_eq!(["fungus_log", "stripped_fungus_wood", "fungus_leaves"].map(|n| copies(&reg, n)), ["crimson_stem", "stripped_crimson_hyphae", "oak_leaves"]);
    let hard = |name: &str| reg.out.blocks.iter().find(|b| b.key.path == name).unwrap().config.destroy_time;
    assert_eq!((hard("tin_slab"), hard("obsidian_tile_stairs"), hard("obsidian_tile_button")), (v::OBSIDIAN.config.destroy_time, 9.0, v::STONE_BUTTON.config.destroy_time));

    let _ = reg.block_set("a").register();
    let _ = reg.block_set("b").copy_of("t:ruby_bricks").stairs().register();
    let _ = reg.wood("c").planks_like("minecraft:cherry_log").register();
    assert_eq!(reg.errors.len(), 3, "{:?}", reg.errors);
    assert!(reg.errors[0].contains("block set \"a\"") && reg.errors[2].contains("isn't planks"), "{:?}", reg.errors);
}

/// The files of a stone set and a wood of vanilla's own names, for comparing with the game's (`WELD_SET_FILES`: where to).
#[test]
#[ignore = "writes files to look at"]
fn files_as_vanillas() {
    let dir = std::env::var("WELD_SET_FILES").expect("where to");
    let mut registered = Registered::default();
    let mut stone = SetSpec::blocks("stone_bricks");
    stone.mined = Some((Tool::Pickaxe, Tier::Wood));
    for p in [Piece::Stairs, Piece::Slab, Piece::Wall] {
        stone.with(p);
    }
    registered.sets = [stone, SetSpec::wood("cherry"), SetSpec::wood("oak")].map(|spec| Made { owner: "minecraft", spec }).to_vec();
    let mut files = BTreeMap::new();
    add_files(&registered, &mut files);
    let mut data = Vec::new();
    recipes(&registered, &mut data);
    files.extend(data.into_iter().map(|f| (f.path, f.bytes.into_owned())));
    for (path, bytes) in files {
        let to = std::path::Path::new(&dir).join(path);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, bytes).unwrap();
    }
}

#[test]
fn a_mods_own_file_wins_and_a_missing_picture_is_told() {
    let mut registered = Registered::default();
    registered.sets = vec![Made { owner: "t", spec: SetSpec { side_texture: Some("minecraft:block/stone".into()), ..SetSpec::blocks("slate") } }, Made { owner: "t", spec: SetSpec::wood("elm") }];
    let mine = "assets/t/models/block/slate.json".to_owned();
    let mut files = BTreeMap::from([(mine.clone(), b"mine".to_vec())]);
    add_files(&registered, &mut files);
    assert_eq!(files[&mine], b"mine");
    assert!(files.contains_key("assets/t/blockstates/slate.json") && files.contains_key("assets/t/items/elm_door.json"));
    let ships: Vec<(&str, &[u8])> = vec![("assets/t/textures/block/slate.png", b""), ("assets/t/blockstates/elm_leaves.json", b"")];
    let told = warnings(&registered, &ships).join("\n");
    assert!(!told.contains("slate") && !told.contains("elm_leaves"), "{told}");
    assert!(told.contains("assets/t/textures/item/elm_door.png") && told.contains("assets/t/textures/block/elm_log_top.png"), "{told}");
    let mut data = vec![DataFile { owner: "t", path: "data/t/recipe/elm_stairs.json".into(), bytes: Cow::Borrowed(b"{}"), lenient: false }];
    recipes(&registered, &mut data);
    assert_eq!(data.iter().filter(|f| f.path.ends_with("/elm_stairs.json")).count(), 1);
    assert!(data.iter().any(|f| f.path.ends_with("/elm_planks.json")));
}

#[test]
fn a_package_makes_the_same_sets() {
    let _one = package::tests::one_at_a_time();
    init_globals();
    let (mut a, mut b) = (Registry::new_vanilla(), Registry::new_vanilla());
    let mut theirs = Registrar::new(&mut a);
    if !package::tests::load_test_package(&mut theirs) {
        return;
    }
    let mut mine = Registrar::new(&mut b);
    mine.owner = "hello_wasm";
    let bricks = mine.block_set("tin_bricks").copy_of("minecraft:stone_bricks").mined_with(Tool::Pickaxe, Tier::Stone).stairs().wall().strength(2.5).register();
    let wood = mine.wood("tin").without(Piece::Button).tree("minecraft:birch").register();
    mine.block_tag("minecraft:enderman_holdable", bricks.block(Piece::Wall));
    mine.migrate_rename("old_tin", &wood);
    assert_eq!(theirs.errors, Vec::<String>::new());
    assert_eq!(theirs.out.sets.iter().map(|s| &s.spec).collect::<Vec<_>>(), mine.out.sets.iter().map(|s| &s.spec).collect::<Vec<_>>());
    // The package has more than its sets; these are theirs.
    let names: Vec<_> = mine.out.client.iter().map(|e| e.id.clone()).collect();
    let tin = |reg: &Registrar<'_>| reg.out.client.iter().filter(|e| names.contains(&e.id)).map(|e| (e.id.to_string(), e.copy_of.to_string(), e.block_item)).collect::<Vec<_>>();
    assert_eq!(tin(&theirs), tin(&mine));
    assert_eq!(tin(&mine).len(), 40);
}

#[test]
fn wood_is_crafted_burns_and_is_stripped() {
    init_globals();
    // From one log, by the wood's own tag.
    for of in ["gemwood_log", "stripped_gemwood_wood"] {
        let log = REGISTRY.items.by_block(gems(of));
        let input = steel_registry::recipe::CraftingInput::new(1, 1, vec![ItemStack::new(log)]);
        let recipe = REGISTRY.recipes.find_match(&steel_registry::recipe::vanilla_recipe_types::CRAFTING, &input).expect("a recipe");
        let made = recipe.data().assemble(&input);
        assert_eq!((made.item().key.to_string().as_str(), made.count()), ("example_gems:gemwood_planks", 4));
    }

    let t = fresh_test_world("weld_wood_strip");
    let world = &t.world;
    insert_ready_full_chunk(world, ChunkPos::new(0, 0));
    let player = TestPlayerBuilder::new(world.clone(), "Lumberjack", 7801).build();
    player.set_game_mode(GameType::Survival);
    let pos = BlockPos::new(5, 80, 5);
    let lying = REGISTRY.blocks.state_id_from_properties(&gems("gemwood_log").key, &[("axis", "x")]).unwrap();
    assert!(world.set_block(pos, lying, UpdateFlags::UPDATE_ALL));
    let chop = |with: ItemStack| {
        let item = with.item();
        player.inventory.lock().set_selected_item(with);
        let hit = BlockHitResult { location: pos.get_center(), direction: Direction::Up, block_pos: pos, miss: false, inside: false, world_border_hit: false };
        ITEM_BEHAVIORS.get_behavior(item).use_on(&mut UseOnContext::new(&player, InteractionHand::MainHand, hit, world, Arc::clone(&player.inventory)))
    };
    let _ = chop(ItemStack::new(&vanilla_items::IRON_PICKAXE));
    assert_eq!(world.get_block_state(pos), lying, "not with a pickaxe");
    assert!(matches!(chop(ItemStack::new(&vanilla_items::IRON_AXE)), InteractionResult::SuccessServer));
    let now = world.get_block_state(pos);
    assert_eq!((now.get_block().key.path.to_string().as_str(), now.get_property_str("axis")), ("stripped_gemwood_log", Some("x")));
    assert_eq!(player.inventory.lock().get_selected_item().get_damage_value(), 1);
    assert!(!matches!(chop(ItemStack::new(&vanilla_items::IRON_AXE)), InteractionResult::SuccessServer), "once");
}

#[test]
fn a_sapling_grows_a_tree_of_its_wood_where_there_is_room() {
    init_globals();
    let t = fresh_test_world("weld_wood_grow");
    let world = &t.world;
    for x in -1..=1 {
        for z in -1..=1 {
            insert_ready_full_chunk(world, ChunkPos::new(x, z));
        }
    }
    let ground = BlockPos::new(8, 80, 8);
    assert!(world.set_block(ground, v::GRASS_BLOCK.default_state(), UpdateFlags::UPDATE_ALL));
    let (pos, sapling) = (ground.above(), gems("gemwood_sapling"));
    let is = |pos: BlockPos, name: &str| std::ptr::eq(world.get_block_state(pos).get_block(), gems(name));
    let plant = || {
        world.set_block(pos, v::AIR.default_state(), UpdateFlags::UPDATE_ALL);
        assert!(world.set_block(pos, sapling.default_state(), UpdateFlags::UPDATE_ALL));
    };
    let trees = ["example_gems:gemwood_tree".to_owned()];
    let step = || woodwork::advance(&trees, world.get_block_state(pos), world, pos, &mut rand::rng());

    // Under a roof nothing changes.
    plant();
    let roof: Vec<BlockPos> = (-3..=3).flat_map(|x| (-3..=3).map(move |z| pos.offset(x, 2, z))).collect();
    for p in &roof {
        world.set_block(*p, v::STONE.default_state(), UpdateFlags::UPDATE_ALL);
    }
    step();
    assert_eq!(world.get_block_state(pos).get_property_str("stage"), Some("1"));
    step();
    assert!(is(pos, "gemwood_sapling"));
    for p in &roof {
        world.set_block(*p, v::AIR.default_state(), UpdateFlags::UPDATE_ALL);
    }
    step();
    assert!(is(pos, "gemwood_log") && is(pos.above_n(3), "gemwood_log"));
    let around: Vec<BlockStateId> = (0..8).flat_map(|y| (-2..=2).flat_map(move |x| (-2..=2).map(move |z| (x, y, z)))).map(|(x, y, z)| world.get_block_state(pos.offset(x, y, z))).collect();
    assert!(around.iter().filter(|s| std::ptr::eq(s.get_block(), gems("gemwood_leaves"))).count() > 20);
    assert!(std::ptr::eq(world.get_block_state(ground).get_block(), &v::DIRT), "earth under it, as under an oak");

    // Bone meal goes by Weld, and what the leaves drop.
    let behavior = BLOCK_BEHAVIORS.get_behavior(sapling);
    let meal = behavior.as_bonemealable().expect("takes bone meal");
    assert!(meal.is_valid_bonemeal_target(sapling.default_state(), world.as_ref(), pos));
    assert!(sapling.randomly_ticking.value(0));
    let leaf = BlockPos::new(8, 100, 8);
    let player = TestPlayerBuilder::new(world.clone(), "Gardener", 7802).build();
    player.set_game_mode(GameType::Survival);
    player.try_set_position(DVec3::new(8.5, 101.0, 8.5)).unwrap();
    player.inventory.lock().set_selected_item(ItemStack::new(&vanilla_items::SHEARS));
    assert!(world.set_block(leaf, gems("gemwood_leaves").default_state(), UpdateFlags::UPDATE_ALL));
    player.block_breaking.lock().destroy_block(&player, world, leaf);
    let dropped: Vec<String> = dropped_items(world, leaf.get_center()).iter().filter_map(|e| e.downcast_ref::<ItemEntity>().map(|i| i.get_item().item().key.to_string())).collect();
    assert_eq!(dropped, ["example_gems:gemwood_leaves"]);
}

#[test]
fn a_sign_stands_hangs_and_goes_on_a_wall_with_its_text() {
    use steel_registry::vanilla_block_entity_types::{HANGING_SIGN, SIGN};

    init_globals();
    let t = fresh_test_world("weld_wood_sign");
    let world = &t.world;
    insert_ready_full_chunk(world, ChunkPos::new(0, 0));
    let player = TestPlayerBuilder::new(world.clone(), "Painter", 7803).build();
    player.set_game_mode(GameType::Survival);
    player.base().set_position_local(DVec3::new(5.5, 80.0, 9.5));
    player.set_rotation((180.0, 0.0));
    let stone = BlockPos::new(5, 81, 5);
    assert!(world.set_block(stone, v::STONE.default_state(), UpdateFlags::UPDATE_ALL));
    let item = |name: &str| ItemStack::new(REGISTRY.items.by_key(&Identifier::new("example_gems", name.to_owned())).unwrap());
    let place = |name: &str, on: Direction| {
        player.inventory.lock().set_selected_item(item(name));
        let hit = BlockHitResult { location: stone.get_center(), direction: on, block_pos: stone, miss: false, inside: false, world_border_hit: false };
        let _ = ITEM_BEHAVIORS.get_behavior(item(name).item()).use_on(&mut UseOnContext::new(&player, InteractionHand::MainHand, hit, world, Arc::clone(&player.inventory)));
        world.get_block_state(on.relative(stone)).get_block().key.path.to_string()
    };
    for (name, on, becomes, kind) in [
        ("gemwood_sign", Direction::Up, "gemwood_sign", &SIGN),
        ("gemwood_sign", Direction::South, "gemwood_wall_sign", &SIGN),
        ("gemwood_hanging_sign", Direction::Down, "gemwood_hanging_sign", &HANGING_SIGN),
        ("gemwood_hanging_sign", Direction::East, "gemwood_wall_hanging_sign", &HANGING_SIGN),
    ] {
        assert_eq!(place(name, on), becomes);
        let pos = on.relative(stone);
        let state = world.get_block_state(pos);
        let entity = world.get_block_entity(pos).unwrap_or_else(|| panic!("{becomes} holds no text"));
        assert!(state.has_block_entity() && entity.get_type().key == kind.key && entity.is_valid_block_state(state), "{becomes}");
        // By hand, it drops the one item both have.
        player.block_breaking.lock().destroy_block(&player, world, pos);
        let dropped: Vec<String> = dropped_items(world, pos.get_center())
            .iter()
            .filter_map(|e| e.downcast_ref::<ItemEntity>().map(|i| i.get_item().item().key.path.to_string()))
            .collect();
        assert!(dropped.contains(&name.to_owned()), "{becomes} drops {dropped:?}");
        assert!(world.get_block_entity(pos).is_none());
    }
    // Vanilla's lists stay as they are, and nothing else of the mod's holds text.
    assert!(!SIGN.is_valid(gems("gemwood_hanging_sign")) && !HANGING_SIGN.is_valid(gems("gemwood_sign")) && !SIGN.is_valid(gems("gemwood_planks")) && !SIGN.is_valid(&v::STONE));
    assert!(!gems("gemwood_planks").default_state().has_block_entity());
    for (tag, name) in [("signs", "gemwood_sign"), ("all_signs", "gemwood_wall_hanging_sign"), ("wall_hanging_signs", "gemwood_wall_hanging_sign"), ("standing_signs", "gemwood_sign")] {
        assert!(REGISTRY.blocks.is_in_tag(gems(name), &Identifier::new("minecraft", tag.to_owned())), "{name} is in {tag}");
    }
    // By which they burn in a furnace.
    for (tag, name) in [("signs", "gemwood_sign"), ("hanging_signs", "gemwood_hanging_sign")] {
        assert!(REGISTRY.items.is_in_tag(item(name).item(), &Identifier::new("minecraft", tag.to_owned())), "{name} is in {tag}");
    }
}

#[test]
fn a_sign_alone_isnt_copied() {
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "t";
    let _ = reg.block("notice").copy_of("minecraft:oak_sign").drops(Loot::nothing()).register();
    assert!(reg.errors[0].contains("reg.block_set(..).sign()"), "{:?}", reg.errors);
}
