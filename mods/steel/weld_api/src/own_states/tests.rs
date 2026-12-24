use std::sync::Arc;

use glam::DVec3;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::blocks::shapes::VoxelShape;
use steel_registry::item_stack::ItemStack;
use steel_registry::items::item::BlockHitResult;
use steel_registry::{REGISTRY, Registry, RegistryExt as _, TaggedRegistryExt as _, vanilla_blocks as v, vanilla_items};
use steel_utils::types::{GameType, InteractionHand, UpdateFlags};
use steel_utils::{BlockPos, BlockStateId, ChunkPos, Direction, Identifier};

use crate::behavior::{ItemBehavior as _, UseOnContext};
use crate::bootstrap::init_globals;
use steel_utils::Downcast as _;
use crate::entity::Entity as _;
use crate::entity::entities::ItemEntity;
use crate::mods::weld_api::Registrar;
use crate::mods::weld_api::hooks::State;
use crate::player::Player;
use crate::player::game_mode::use_item_on;
use crate::test_support::{TestPlayerBuilder, dropped_items, fresh_test_world, insert_ready_full_chunk};
use crate::world::World;

fn block(name: &str) -> steel_registry::blocks::BlockRef {
    REGISTRY.blocks.by_key(&Identifier::new("weld_test", name.to_owned())).unwrap()
}

fn state(name: &str, with: &[(&str, &str)]) -> BlockStateId {
    with.iter().fold(State { state: block(name).default_state() }, |s, (p, v)| s.with(p, v).unwrap_or_else(|| panic!("{name} has no {p}={v}"))).state
}

fn sixteenths(shape: VoxelShape) -> Vec<[f64; 6]> {
    shape.iter().map(|b| [b.min_x(), b.min_y(), b.min_z(), b.max_x(), b.max_y(), b.max_z()].map(|v| v * 16.0)).collect()
}

fn says(state: BlockStateId) -> String {
    REGISTRY.blocks.properties(state).map(|(p, v)| format!("{p}={v}")).collect::<Vec<_>>().join(" ")
}

fn hit(on: BlockPos, side: Direction, at: DVec3) -> BlockHitResult {
    BlockHitResult { location: at, direction: side, block_pos: on, miss: false, inside: false, world_border_hit: false }
}

/// Puts a block on that side of `on`; whether it went.
fn put(player: &Arc<Player>, world: &Arc<World>, name: &str, on: BlockPos, side: Direction, at: DVec3) -> bool {
    let target = side.relative(on);
    let before = world.get_block_state(target);
    let block = block(name);
    // The test blocks have no items: placed as the item would.
    let item = &vanilla_items::STICK;
    player.inventory.lock().set_selected_item(ItemStack::with_count(item, 9));
    let _ = crate::behavior::items::BlockItem::new(block).use_on(&mut UseOnContext::new(player, InteractionHand::MainHand, hit(on, side, at), world, Arc::clone(&player.inventory)));
    world.get_block_state(target) != before
}

#[test]
fn the_states_are_vanillas_order_and_each_has_its_shape_light_and_water() {
    init_globals();
    assert_eq!(says(block("chair").default_state()), "cushion=none facing=north lit=false waterlogged=false");
    let names: Vec<_> = block("chair").properties.iter().map(|p| (p.get_name(), p.get_possible_value_names().join(" "))).collect();
    assert_eq!(names, [("cushion", "none red blue".to_owned()), ("facing", "north south west east".to_owned()), ("lit", "true false".to_owned()), ("waterlogged", "true false".to_owned())]);

    let outline = |s: BlockStateId| sixteenths(s.get_static_outline_shape());
    assert_eq!(outline(state("chair", &[])), [[2.0, 0.0, 2.0, 14.0, 8.0, 14.0], [2.0, 8.0, 12.0, 14.0, 16.0, 14.0]]);
    assert_eq!(outline(state("chair", &[("facing", "east")]))[1], [2.0, 8.0, 2.0, 4.0, 16.0, 14.0], "its back to the west");
    assert_eq!(outline(state("chair", &[("facing", "south"), ("cushion", "red")])).len(), 3);
    assert_eq!(outline(state("chair", &[("lit", "true")])).len(), 1);
    // Laid down with its front to the ceiling, and along x.
    assert_eq!(outline(state("nozzle", &[("facing", "up")])), [[4.0, 8.0, 4.0, 12.0, 16.0, 10.0]]);
    assert_eq!(outline(state("nozzle", &[("facing", "down")])), [[4.0, 0.0, 6.0, 12.0, 8.0, 12.0]]);
    assert_eq!(outline(state("beam", &[("axis", "x")])), [[0.0, 4.0, 4.0, 16.0, 12.0, 12.0]]);
    assert_eq!(outline(state("bars", &[("east", "true")])), [[6.0, 0.0, 6.0, 10.0, 24.0, 10.0], [10.0, 6.0, 7.0, 16.0, 15.0, 9.0]]);

    let light = |s: BlockStateId| REGISTRY.blocks.get_light_properties(s);
    let (plain, lit, wet) = (state("chair", &[]), state("chair", &[("lit", "true")]), state("chair", &[("waterlogged", "true")]));
    assert_eq!((light(plain).light_emission, light(plain).light_dampening), (0, 0));
    assert_eq!((light(lit).light_emission, light(lit).light_dampening), (9, 15), "a whole block stops light");
    assert_eq!(light(wet).light_dampening, 1);
    assert!(wet.get_fluid_state().is_source() && plain.get_fluid_state().is_empty());
    assert_eq!((REGISTRY.blocks.is_suffocating(plain), REGISTRY.blocks.is_suffocating(lit)), (false, true));
    assert!(state("post", &[]).get_static_collision_shape().is_empty() && !state("post", &[]).get_static_outline_shape().is_empty());

    let solid = |name: &str| REGISTRY.blocks.is_in_tag(block(name), &Identifier::new("minecraft", "blocks_motion_no_leaves"));
    assert_eq!((solid("bars"), solid("post"), solid("sofa")), (true, false, true));
}

#[test]
fn its_placed_joined_held_up_and_taken_away_as_one() {
    init_globals();
    let t = fresh_test_world("weld_own_states");
    let world = &t.world;
    insert_ready_full_chunk(world, ChunkPos::new(0, 0));
    let player = TestPlayerBuilder::new(Arc::clone(world), "Builder", 9702).build();
    player.base().set_position_local(DVec3::new(4.5, 65.0, 12.5));
    player.set_client_loaded(true);
    let floor = |x: i32, z: i32| BlockPos::new(x, 64, z);
    let stone = |pos: BlockPos| assert!(world.set_block(pos, v::STONE.default_state(), UpdateFlags::UPDATE_ALL));
    let at = |pos: BlockPos| says(world.get_block_state(pos));
    let top = |name: &str, pos: BlockPos| put(&player, world, name, pos, Direction::Up, pos.above().get_center());
    let is = |name: &str, pos: BlockPos| std::ptr::eq(world.get_block_state(pos).get_block(), block(name));

    for x in 1..9 {
        stone(floor(x, 4));
    }
    // The player looks south (yaw 0), so its front is to the north.
    assert!(top("chair", floor(1, 4)));
    assert_eq!(at(floor(1, 4).above()), "cushion=none facing=north lit=false waterlogged=false");
    assert!(world.set_block(floor(1, 4).above(), v::WATER.default_state(), UpdateFlags::UPDATE_ALL));
    assert!(top("chair", floor(1, 4)));
    assert_eq!(at(floor(1, 4).above()), "cushion=none facing=north lit=false waterlogged=true");

    // A fence: with its own kind and wool, and not after that's gone.
    let bars = floor(4, 4).above();
    assert!(top("bars", floor(4, 4)) && top("bars", floor(5, 4)));
    assert_eq!((at(bars), at(bars.east())), ("east=true north=false south=false west=false".to_owned(), "east=false north=false south=false west=true".to_owned()));
    assert!(world.set_block(bars.north(), v::WHITE_WOOL.default_state(), UpdateFlags::UPDATE_ALL));
    assert!(world.set_block(bars.east(), v::AIR.default_state(), UpdateFlags::UPDATE_ALL));
    assert_eq!(at(bars), "east=false north=true south=false west=false");

    // A row of three facing north: seen from the front, the left one is to the east.
    let row = |x: i32| at(floor(x, 4).above());
    assert!([5, 6, 7].into_iter().all(|x| top("sofa", floor(x, 4))));
    assert_eq!([row(5), row(6), row(7)], ["facing=north row=right", "facing=north row=middle", "facing=north row=left"]);
    assert!(world.set_block(floor(6, 4).above(), v::AIR.default_state(), UpdateFlags::UPDATE_ALL));
    assert_eq!([row(5), row(7)], ["facing=north row=single"; 2]);

    // Its own rule: on top only, and which half was clicked.
    let dial = floor(8, 4);
    assert!(!put(&player, world, "dial", dial, Direction::North, dial.get_center()));
    assert!(put(&player, world, "dial", dial, Direction::Up, DVec3::new(8.75, 65.0, 4.5)));
    assert_eq!(at(dial.above()), "side=east");

    // On a wall, until that goes.
    let wall = BlockPos::new(2, 66, 6);
    stone(wall);
    assert!(put(&player, world, "sign", wall, Direction::South, wall.get_center()));
    assert_eq!(at(wall.south()), "facing=south");
    assert!(!put(&player, world, "sign", BlockPos::new(8, 70, 8), Direction::Up, wall.get_center()), "no wall there");
    assert!(world.set_block(wall, v::AIR.default_state(), UpdateFlags::UPDATE_ALL));
    assert!(world.get_block_state(wall.south()).is_air());

    // Two high: one block to its mod.
    let low = floor(3, 4).above();
    assert!(!put(&player, world, "post", floor(8, 8), Direction::Up, floor(8, 8).above().get_center()), "stands on something");
    stone(low.above());
    assert!(!top("post", floor(3, 4)), "no room");
    assert!(world.set_block(low.above(), v::AIR.default_state(), UpdateFlags::UPDATE_ALL));
    assert!(top("post", floor(3, 4)));
    assert!(is("post", low) && is("post", low.above()));
    assert!(world.get_block_entity(low).is_some() && world.get_block_entity(low.above()).is_none(), "what it keeps is in the lower half");
    let click = |pos: BlockPos| {
        player.inventory.lock().set_selected_item(ItemStack::empty());
        let _ = use_item_on(&player, world, InteractionHand::MainHand, &hit(pos, Direction::North, pos.get_center()));
    };
    click(low.above());
    assert_eq!((at(low), at(low.above())), ("clicks=2 half=lower lit=true waterlogged=false".to_owned(), "clicks=2 half=upper lit=true waterlogged=false".to_owned()));
    click(low);
    assert!(at(low.above()).contains("lit=false"));

    let dropped = || dropped_items(world, low.get_center()).iter().filter(|e| e.downcast_ref::<ItemEntity>().is_some()).count();
    player.set_game_mode(GameType::Survival);
    player.block_breaking.lock().destroy_block(&player, world, low.above());
    assert!(world.get_block_state(low).is_air() && world.get_block_state(low.above()).is_air());
    assert_eq!(dropped(), 1, "one for both halves");
    assert!(top("post", floor(3, 4)));
    assert!(world.set_block(floor(3, 4), v::AIR.default_state(), UpdateFlags::UPDATE_ALL));
    assert!(world.get_block_state(low).is_air() && world.get_block_state(low.above()).is_air(), "gone with what it stood on");
}

#[test]
fn what_cant_be_is_said() {
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "t";
    fn b<'r, 'a>(reg: &'r mut Registrar<'a>, name: &str) -> crate::mods::weld_api::BlockBuilder<'r, 'a> {
        reg.block(name).copy_of("minecraft:stone")
    }
    let _ = b(&mut reg, "a").state("shape", &["round", "square"]).register();
    let _ = b(&mut reg, "b").state("facing", &["left", "right"]).register();
    let _ = b(&mut reg, "c").state("Color", &["red", "blue"]).register();
    let _ = b(&mut reg, "d").state("color", &["red"]).register();
    let _ = b(&mut reg, "e").state_number("size", 0..=40).register();
    let _ = b(&mut reg, "f").state_number("m", 0..=25).state_number("n", 0..=25).state_bool("o").register();
    let _ = b(&mut reg, "g").shape_when("lit", "true", &[[0, 0, 0, 16, 8, 16]]).register();
    let _ = b(&mut reg, "h").shape(&[[0, 0, 0, 16, 32, 16]]).register();
    let _ = b(&mut reg, "i").in_a_row().register();
    let _ = b(&mut reg, "j").faces_player().vanilla_behavior().register();
    let _ = reg.block("k").copy_of("minecraft:oak_stairs").waterlogged().register();
    let _ = b(&mut reg, "l").light_when("lit", "true", 5).state_bool("dark").register();
    for (name, why) in [
        ("a", "another kind of thing in vanilla"),
        ("b", "`faces_player` and `faces_all` give it"),
        ("c", "lowercase letters"),
        ("d", "two or more different words"),
        ("e", "within 0 to 25"),
        ("f", "has 1352 states, more than 1024"),
        ("g", "\"lit\" being \"true\", which it can't be"),
        ("h", "the top up to 24"),
        ("i", "`in_a_row` needs `faces_player`"),
        ("j", "one or the other"),
        ("k", "copy a plain block"),
        ("l", "no property \"lit\""),
    ] {
        let said = format!("block \"t:{name}\"");
        assert!(reg.errors.iter().any(|e| e.contains(&said) && e.contains(why)), "{name}: {:?}", reg.errors.iter().filter(|e| e.contains(&said)).collect::<Vec<_>>());
    }
}

/// What Weld Client is sent for each of the test blocks, with the states in the server's order: its own test (`OwnBlockTest`) makes
/// blocks from the same file and must number them the same (step9l.md, bug L1). `WELD_WRITE_OWN=<file>` writes it anew.
#[test]
fn the_client_numbers_them_the_same() {
    init_globals();
    let registered = crate::mods::weld_api::registered().unwrap();
    let all: Vec<_> = registered
        .client
        .iter()
        .filter_map(|e| Some((&e.id, e.own.as_ref()?)))
        .filter(|(id, _)| id.namespace == "weld_test")
        .map(|(id, own)| {
            let block = REGISTRY.blocks.by_key(id).unwrap();
            let first = block.default_state().0 - block.default_state_offset;
            let order: Vec<_> = (0..block.state_count()).map(|i| says(BlockStateId(first + i)).replace(' ', ",")).collect();
            let light: Vec<_> = (0..block.state_count()).map(|i| REGISTRY.blocks.get_light_properties(BlockStateId(first + i)).light_dampening).collect();
            serde_json::json!({ "id": id.to_string(), "own": own, "order": order, "dampening": light })
        })
        .collect();
    let text = serde_json::to_string(&all).unwrap();
    if let Ok(file) = std::env::var("WELD_WRITE_OWN") {
        std::fs::write(file, &text).unwrap();
        return;
    }
    let known: serde_json::Value = serde_json::from_str(include_str!("client.json")).unwrap();
    assert_eq!(serde_json::to_value(&all).unwrap(), known, "written anew with WELD_WRITE_OWN, and copied to Weld Client's tests");
}

#[test]
fn a_blockstate_file_is_made_from_the_models() {
    let id: Identifier = "gems:post".parse().unwrap();
    let made = |own: serde_json::Value, models: &[&str]| super::blockstate(&id, &own, |m| models.contains(&m)).map(|j| j.to_string());
    assert_eq!(made(serde_json::json!({ "faces": "", "connects": [] }), &[]), None, "no model: the look-alike's");
    let two = made(serde_json::json!({ "faces": "player", "two_high": true, "connects": [] }), &["post_lower", "post_upper"]).unwrap();
    assert!(two.contains(r#""facing=east,half=upper":{"model":"gems:block/post_upper","y":90}"#), "{two}");
    let joined = made(serde_json::json!({ "faces": "", "connects": [""] }), &["post", "post_side"]).unwrap();
    assert!(joined.starts_with(r#"{"multipart":[{"apply":{"model":"gems:block/post"}}"#) && joined.contains(r#""when":{"west":"true"}"#), "{joined}");
}

#[test]
fn a_package_says_the_same_and_is_asked_how_its_placed() {
    use crate::mods::weld_api::hooks::{Face, Hook, Limits, PlacingContext, Pos};
    use crate::mods::weld_api::package;
    let _serial = package::tests::one_at_a_time();
    init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    if !package::tests::load_test_package(&mut reg) {
        return;
    }
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let dial = reg.infos.iter().find(|i| i.block.key.path == "dial").unwrap();
    let hooks = dial.hooks.clone();
    let reg_infos: Vec<_> = reg.infos.iter().filter_map(|i| Some((i.block.key.path.to_string(), i.own.as_ref()?.spec.clone()))).collect();
    assert_eq!(reg.out.migrations.states.len(), 1);
    reg.owner = "t";
    let said = |name: &str| reg_infos.iter().find(|(n, _)| n == name).unwrap().1.clone();
    let woven = reg
        .block("dial")
        .copy_of("minecraft:oak_planks")
        .faces_player()
        .state("side", &["west", "east"])
        .state_number("wear", 0..=2)
        .state_bool("folded")
        .waterlogged()
        .two_high()
        .stands_on_any()
        .shape(&[[2, 0, 2, 14, 8, 14]])
        .shape_when("folded", "true", &[[0.0, 0.0, 0.0, 16.0, 1.5, 16.0]])
        .shape_also_when("side", "east", &[[2, 8, 2, 4, 10, 4]]);
    assert_eq!(said("dial"), woven.own);
    let woven = reg
        .block("wire")
        .copy_of("minecraft:oak_planks")
        .no_collision()
        .see_through()
        .connects_to_itself()
        .connects_to("#minecraft:wool")
        .stands_on("minecraft:dirt")
        .shape(&[[7, 6, 7, 9, 8, 9]])
        .shape_per_connection(&[[7, 6, 0, 9, 8, 7]]);
    assert_eq!(said("wire"), woven.own);
    let woven = reg
        .block("bench")
        .copy_of("minecraft:oak_planks")
        .faces_player()
        .in_a_row()
        .hangs_on_walls();
    assert_eq!(said("bench"), woven.own);

    let t = fresh_test_world("weld_own_package");
    insert_ready_full_chunk(&t.world, ChunkPos::new(0, 0));
    let Some(Hook::Wasm(n)) = &hooks.on.placed_as else { panic!("a package's") };
    // The world's registry doesn't know the package's block: a woven one with the same state stands in.
    let ask = |face: Face, x: f64| {
        let ctx = PlacingContext {
            world: Arc::clone(&t.world),
            pos: Pos { x: 1, y: 70, z: 1 },
            state: State { state: state("dial", &[]) },
            face,
            spot: [x, 0.0, 0.5],
            sneaking: false,
            player: Some("somebody".into()),
        };
        hooks.owner.enter("placed_as", Limits::from_settings(), |live| package::call_placed_as(live, *n, ctx)).expect("it answered").map(|s| says(s.state))
    };
    assert_eq!((ask(Face::Up, 0.2).as_deref(), ask(Face::Up, 0.7).as_deref()), (Some("side=west"), Some("side=east")));
    assert_eq!(ask(Face::North, 0.2), None);
}
