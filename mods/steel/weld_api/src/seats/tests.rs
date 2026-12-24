use std::sync::Arc;

use glam::DVec3;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::item_stack::ItemStack;
use steel_registry::{REGISTRY, Registry, RegistryExt as _, vanilla_blocks as v, vanilla_items, vanilla_world_clocks};
use steel_utils::types::{InteractionHand, UpdateFlags};
use steel_utils::{BlockPos, ChunkPos, Direction, Identifier};

use super::{seat_of, seat_tick, set_respawn, sit, sitting_on, sleep, stand_up};
use crate::bootstrap::init_globals;
use crate::entity::{Entity as _, LivingEntity as _, SharedEntity};
use crate::mods::weld_api::Registrar;
use crate::mods::weld_api::hooks::State;
use crate::player::{Player, ResetReason};
use crate::test_support::{TestPlayerBuilder, TestWorld, fresh_test_world, insert_ready_full_chunk};

const AT: BlockPos = BlockPos::new(8, 65, 8);

/// A stone floor with a chair of the test mod's on it, its front to the east, and a player beside it.
fn room(name: &'static str) -> (TestWorld, Arc<Player>) {
    init_globals();
    let t = fresh_test_world(name);
    insert_ready_full_chunk(&t.world, ChunkPos::new(0, 0));
    for (x, z) in (0..16).flat_map(|x| (0..16).map(move |z| (x, z))) {
        t.world.set_block(BlockPos::new(x, 64, z), v::STONE.default_state(), UpdateFlags::UPDATE_ALL);
    }
    let chair = REGISTRY.blocks.by_key(&Identifier::new_static("weld_test", "chair")).unwrap();
    let state = State { state: chair.default_state() }.with("facing", "east").unwrap().state;
    t.world.set_block(AT, state, UpdateFlags::UPDATE_ALL);
    let player = join(&t, "Sitter", 9001);
    (t, player)
}

fn join(t: &TestWorld, name: &str, id: i32) -> Arc<Player> {
    let player = TestPlayerBuilder::new(Arc::clone(&t.world), name, id).build();
    player.try_set_position(DVec3::new(5.5, 65.0, 5.5)).unwrap();
    assert!(t.world.add_player(Arc::clone(&player), ResetReason::InitialJoin));
    player
}

fn seats(t: &TestWorld) -> Vec<SharedEntity> {
    let all = steel_utils::WorldAabb::new(0.0, 60.0, 0.0, 16.0, 70.0, 16.0);
    t.world.get_entities_in_aabb_matching(&all, |e| seat_of(e).is_some() && !e.is_removed())
}

#[test]
fn one_sits_looks_out_of_its_front_and_gets_off_before_it() {
    let (t, player) = room("weld_sit");
    sit(&player, AT, 0.5);
    assert_eq!(sitting_on(player.as_ref()), Some(AT));
    assert_eq!((player.rotation().0, seats(&t).len(), seats(&t)[0].position()), (270.0, 1, DVec3::new(8.5, 65.5, 8.5)));

    let other = join(&t, "Other", 9002);
    sit(&other, AT, 0.5);
    assert!(sitting_on(other.as_ref()).is_none(), "one to a block");

    stand_up(&player);
    assert!(player.vehicle().is_none() && seats(&t).is_empty());
    assert_eq!(player.position(), DVec3::new(9.5, 65.0, 8.5));
    // With the front built up: beside it.
    t.world.set_block(BlockPos::new(9, 65, 8), v::STONE.default_state(), UpdateFlags::UPDATE_ALL);
    t.world.set_block(BlockPos::new(9, 66, 8), v::STONE.default_state(), UpdateFlags::UPDATE_ALL);
    sit(&other, AT, 0.5);
    assert_eq!(sitting_on(other.as_ref()), Some(AT), "free again");
    stand_up(&other);
    assert_eq!(other.position(), DVec3::new(8.5, 65.0, 9.5));
}

#[test]
fn a_seat_goes_with_its_block_and_without_a_rider() {
    let (t, player) = room("weld_sit_goes");
    let tick = |t: &TestWorld| {
        for seat in seats(t) {
            seat_tick(&*seat);
        }
    };
    sit(&player, AT, 0.5);
    let State { state } = State { state: t.world.get_block_state(AT) }.with("cushion", "red").unwrap();
    t.world.set_block(AT, state, UpdateFlags::UPDATE_ALL);
    tick(&t);
    assert_eq!(sitting_on(player.as_ref()), Some(AT), "another state is the same chair");
    t.world.set_block(AT, v::AIR.default_state(), UpdateFlags::UPDATE_ALL);
    tick(&t);
    assert!(player.vehicle().is_none() && seats(&t).is_empty());

    t.world.set_block(AT, state, UpdateFlags::UPDATE_ALL);
    sit(&player, AT, 0.5);
    // Moved elsewhere by something else: Weld doesn't put them beside it.
    let before = player.position();
    player.stop_riding();
    assert!(seats(&t).is_empty() && player.position() == before);

    // A seat in a save whose rider never came back.
    sit(&player, AT, 0.5);
    let seat = seats(&t).remove(0);
    player.base().stop_riding();
    seat_tick(&*seat);
    assert!(seat.is_removed());
    // Nothing for air, or for one far away.
    sit(&player, BlockPos::new(8, 70, 8), 0.5);
    player.try_set_position(DVec3::new(8.5, 95.0, 8.5)).unwrap();
    sit(&player, AT, 0.5);
    assert!(player.vehicle().is_none());
}

#[test]
fn one_sleeps_on_a_mods_block_at_night_until_its_gone() {
    let (t, player) = room("weld_sleep");
    assert!(sleep(&player, BlockPos::new(8, 64, 8)).unwrap_err().contains("minecraft:stone"));
    let clock = |ticks| t.world.set_clock_total_ticks(&vanilla_world_clocks::OVERWORLD, ticks);
    clock(6_000);
    sleep(&player, AT).unwrap();
    assert!(!player.is_sleeping(), "not by day");
    clock(18_000);
    sleep(&player, AT).unwrap();
    assert!(player.is_sleeping());
    assert!(player.respawn_config().is_none(), "it's no home");
    let entity: SharedEntity = player.clone();
    for _ in 0..3 {
        player.tick_living_entity(&entity);
    }
    assert!(player.is_sleeping(), "SteelMC's tick takes it for a bed");
    let other = join(&t, "Other", 9002);
    sleep(&other, AT).unwrap();
    assert!(!other.is_sleeping(), "one to a block");

    t.world.set_block(AT, v::AIR.default_state(), UpdateFlags::UPDATE_ALL);
    player.tick_living_entity(&entity);
    assert!(!player.is_sleeping());
    set_respawn(&player, AT);
    assert!(player.respawn_config().is_some());
}

#[test]
fn a_package_sits_a_player_down_too() {
    use crate::mods::weld_api::package::tests::{load_test_package, one_at_a_time};
    let _serial = one_at_a_time();
    init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    if !load_test_package(&mut reg) {
        return;
    }
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let hooks = reg.infos.iter().find(|i| i.block.key.path == "dial").unwrap().hooks.clone();
    let (t, player) = room("weld_sit_package");
    crate::mods::weld_api::saved::test_world(&t.world);
    let state = t.world.get_block_state(AT);
    let click = |item| {
        let (_, after) = hooks.used(state, &t.world, AT, &player, InteractionHand::MainHand, Direction::Up, ItemStack::new(item), false).expect("it ran");
        after.apply(hooks.owner, &player, AT, state.get_block());
    };
    click(&vanilla_items::APPLE);
    assert_eq!(sitting_on(player.as_ref()), Some(AT));
    click(&vanilla_items::BREAD);
    assert!(sitting_on(player.as_ref()).is_none() && player.respawn_config().is_some());
    t.world.set_clock_total_ticks(&vanilla_world_clocks::OVERWORLD, 18_000);
    click(&vanilla_items::DIRT);
    assert!(player.is_sleeping());
    click(&vanilla_items::DIRT);
    assert!(!player.is_sleeping(), "it saw them sleep, and got them up");
}
