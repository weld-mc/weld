use std::sync::Arc;

use glam::DVec3;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::item_stack::ItemStack;
use steel_registry::{Registry, vanilla_blocks as v, vanilla_entities, vanilla_items, vanilla_world_clocks};
use steel_utils::types::{InteractionHand, UpdateFlags};
use steel_utils::{BlockPos, Direction};

use super::*;
use crate::bootstrap::init_globals;
use crate::entity::entities::PigEntity;
use crate::entity::{LivingEntity as _, next_entity_id};
use crate::mods::weld_api::Registrar;
use crate::mods::weld_api::hooks::{ModRef, State};

/// A world with a server and one player, who stands at its north side.
pub(in crate::mods::weld_api) struct Field {
    pub world: Arc<crate::world::World>,
    _server: crate::mods::weld_api::commands::tests::Test,
}

const AT: Pos = Pos { x: 8, y: 65, z: 8 };

/// A floor of grass blocks, and a player on it.
pub(in crate::mods::weld_api) fn field(name: &'static str) -> (Field, Arc<Player>) {
    let (server, player) = crate::mods::weld_api::worn_code::tests::server(name);
    let t = Field { world: Arc::clone(&server.fixture.world), _server: server };
    for (x, z) in (0..16).flat_map(|x| (0..16).map(move |z| (x, z))) {
        t.world.set_block(BlockPos::new(x, 64, z), v::GRASS_BLOCK.default_state(), UpdateFlags::UPDATE_ALL);
    }
    player.try_set_position(DVec3::new(8.5, 65.0, 2.5)).unwrap();
    (t, player)
}

pub(in crate::mods::weld_api) fn pig(t: &Field, x: f64, z: f64) -> Arc<PigEntity> {
    let pig = Arc::new(PigEntity::new(&vanilla_entities::PIG, next_entity_id(), DVec3::new(x, 65.0, z), Arc::downgrade(&t.world)));
    t.world.try_add_entity(Arc::<PigEntity>::clone(&pig)).expect("the pig joins the loaded chunk");
    pig
}

/// What a hook asks for, applied after it.
pub(in crate::mods::weld_api) fn hook(t: &Field, f: impl FnOnce(&World<'_>)) {
    writes::open(100);
    f(&World { world: &t.world, owner: "weld_test", block: None });
    writes::close().expect("few changes").apply(ModRef::of("weld_test"));
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1.0e-3
}

#[test]
fn time_goes_forward_and_the_place_is_told() {
    let (t, _player) = field("weld_ask_time");
    t.world.set_clock_total_ticks(&vanilla_world_clocks::OVERWORLD, 18_000);
    let w = World { world: &t.world, owner: "weld_test", block: None };
    assert_eq!((w.time(), w.day(), w.is_day()), (18_000, 0, false));
    hook(&t, |w| w.set_time(1000));
    assert_eq!((w.time(), w.day(), w.is_day()), (1000, 1, true));
    hook(&t, |w| w.set_time(1000));
    assert_eq!(w.day(), 1, "it is that time already");
    assert_eq!(w.age(), t.world.game_time());

    let far = Pos { x: 500, y: 65, z: 500 };
    assert!(w.is_loaded(AT) && !w.is_loaded(far));
    assert!(w.biome(AT).is_some_and(|b| b.contains(':')) && w.biome(far).is_none());
    assert_eq!((w.ground(8, 8), w.ground(500, 500)), (Some(65), None));
    assert_eq!(w.dimension(), super::super::dimensions::name_of(&t.world));
    assert!(w.light(AT) <= 15 && w.block_light(AT) <= w.light(AT));

    hook(&t, |w| w.set_thundering(true));
    assert!(t.world.level_data.read().is_raining() && t.world.level_data.read().is_thundering());
    hook(&t, |w| w.set_raining(false));
    assert!(!t.world.level_data.read().is_raining() && !t.world.level_data.read().is_thundering());
}

#[test]
fn the_nearest_come_first_and_only_the_kind_asked_for() {
    let (t, player) = field("weld_ask_near");
    let (far, near) = (pig(&t, 8.5, 14.5), pig(&t, 8.5, 10.5));
    let w = World { world: &t.world, owner: "weld_test", block: None };
    let ids = |near: Nearby<'_>| near.list().iter().map(EntityView::uuid).collect::<Vec<_>>();
    let (far, near, me) = (far.uuid().to_string(), near.uuid().to_string(), player.uuid().to_string());
    assert_eq!(ids(w.entities_near(AT, 20.0)), [near.clone(), me.clone(), far.clone()]);
    assert_eq!(ids(w.entities_near(AT, 4.0)), [near.clone()]);
    assert_eq!(ids(w.entities_near(AT, 20.0).of("minecraft:pig")), [near, far]);
    assert_eq!(ids(w.entities_near(AT, f64::INFINITY)), [""; 0]);
    assert_eq!(ids(w.entities_near(AT, 20.0).players()), [me]);
    assert!(ids(w.entities_near(AT, 20.0).of("minecraft:pgi")).is_empty() && ids(w.entities_near(AT, 20.0).of("#minecraft:no_such")).is_empty());
    assert!(ids(w.entities_near(AT, 20.0).of("#minecraft:undead")).is_empty());
    player.set_game_mode(steel_utils::types::GameType::Spectator);
    assert!(ids(w.entities_near(AT, 20.0).players()).is_empty());
}

#[test]
fn an_explosion_breaks_unless_told_not_to() {
    let (t, player) = field("weld_ask_boom");
    let pig = pig(&t, 10.5, 8.5);
    let before = pig.get_health();
    let grass = |x| t.world.get_block_state(BlockPos::new(x, 64, 8)).get_block() == &v::GRASS_BLOCK;
    hook(&t, |w| w.explosion(AT, 2.0).spares_blocks().by(&EntityView::of(player.as_ref())).explode());
    assert!(grass(8) && pig.get_health() < before);
    hook(&t, |w| w.explosion(AT, f32::NAN).explode());
    assert!(grass(8));
    hook(&t, |w| w.explosion(AT, 3.0).explode());
    assert!(!grass(8));
}

#[test]
fn bone_meal_grows_what_it_can() {
    let (t, _player) = field("weld_ask_grow");
    let at = BlockPos::new(8, 65, 8);
    t.world.set_block(BlockPos::new(8, 64, 8), v::FARMLAND.default_state(), UpdateFlags::UPDATE_ALL);
    t.world.set_block(at, v::WHEAT.default_state(), UpdateFlags::UPDATE_ALL);
    hook(&t, |w| w.grow(AT));
    assert!(t.world.get_block_state(at) != v::WHEAT.default_state());
    hook(&t, |w| w.grow(Pos { y: 90, ..AT }));
}

#[test]
fn an_entity_is_pushed_named_lit_and_taken_away() {
    let (t, player) = field("weld_ask_entity");
    let pig = pig(&t, 8.5, 8.5);
    let shared: SharedEntity = Arc::<PigEntity>::clone(&pig);
    let e = EntityView::shared(shared);
    assert_eq!(e.exact_pos(), Vec3::new(8.5, 65.0, 8.5));
    assert!(e.eye_pos().y > 65.0 && close(e.looking().length(), 1.0));
    assert!(e.custom_name().is_none() && !e.is_on_fire() && !e.stays());
    hook(&t, |_| {
        e.push(0.0, 0.5, 0.25);
        e.set_on_fire(100);
        e.set_custom_name("Ham");
        e.set_stays(true);
        e.set_game_mode(GameMode::Creative);
        e.feed(3, 1.0);
    });
    assert!(close(e.velocity().y, 0.5) && close(e.velocity().z, 0.25) && pig.needs_velocity_sync());
    assert_eq!((e.custom_name().as_deref(), e.is_on_fire(), e.stays()), (Some("Ham"), true, true));
    assert_eq!((e.game_mode(), e.food(), e.xp_level(), e.count_items("minecraft:dirt")), (None, None, None, 0));
    hook(&t, |_| {
        e.set_on_fire(0);
        e.set_custom_name(None);
        e.set_stays(false);
    });
    assert_eq!((e.custom_name(), e.is_on_fire(), e.stays()), (None, false, false));

    let me = EntityView::of(player.as_ref());
    hook(&t, |_| {
        me.set_custom_name("Nobody");
        me.remove();
        e.remove();
    });
    assert!(pig.is_removed() && !player.is_removed() && me.custom_name().is_none());
}

#[test]
fn who_looks_sees_the_nearest_block_or_entity() {
    let (t, player) = field("weld_ask_look");
    let me = EntityView::of(player.as_ref());
    player.set_rotation((0.0, 90.0));
    assert!(matches!(me.looks_at(4.5), Some(LookedAt::Block { pos: Pos { x: 8, y: 64, z: 2 }, face: Face::Up })));
    assert!(me.looks_at(1.0).is_none() && me.looks_at(f64::NAN).is_none());
    // South, over the grass: a pig, then a wall before it, which even a flower would be.
    player.set_rotation((0.0, 20.0));
    let pig = pig(&t, 8.5, 5.5);
    let Some(LookedAt::Entity(e)) = me.looks_at(8.0) else { panic!("it's the pig") };
    assert_eq!(e.uuid(), pig.uuid().to_string());
    t.world.set_block(BlockPos::new(8, 65, 4), v::STONE.default_state(), UpdateFlags::UPDATE_ALL);
    t.world.set_block(BlockPos::new(8, 66, 4), v::STONE.default_state(), UpdateFlags::UPDATE_ALL);
    assert!(matches!(me.looks_at(8.0), Some(LookedAt::Block { pos: Pos { x: 8, z: 4, .. }, face: Face::North })));
}

#[test]
fn a_player_is_fed_paid_and_charged() {
    let (t, player) = field("weld_ask_player");
    let me = EntityView::of(player.as_ref());
    player.food_data.lock().add(-10, -20.0);
    assert_eq!((me.food(), me.saturation(), me.xp_level(), me.game_mode()), (Some(10), Some(0.0), Some(0), Some(GameMode::Survival)));
    for item in [&vanilla_items::GOLD_INGOT, &vanilla_items::OAK_LOG, &vanilla_items::BIRCH_LOG] {
        player.add_item_or_drop(ItemStack::with_count(item, 10), crate::player::player_inventory::Prediction::ServerOnly);
    }
    assert_eq!((me.count_items("minecraft:gold_ingot"), me.count_items("#minecraft:logs"), me.count_items("minecraft:gold_ignot")), (10, 20, 0));
    hook(&t, |_| {
        me.feed(5, 6.0);
        me.give_xp(7);
        me.take_items("minecraft:gold_ingot", 4);
        me.take_items("#minecraft:logs", 15);
        me.take_items("minecraft:dirt", 0);
    });
    assert_eq!((me.food(), me.saturation(), me.xp_level()), (Some(15), Some(6.0), Some(1)));
    assert_eq!((me.count_items("minecraft:gold_ingot"), me.count_items("#minecraft:logs")), (6, 5));
    hook(&t, |_| me.set_game_mode(GameMode::Adventure));
    assert_eq!(me.game_mode(), Some(GameMode::Adventure));
    let logs = State { state: v::OAK_LOG.default_state() };
    assert!(logs.in_tag("minecraft:logs") && logs.in_tag("#minecraft:logs") && !logs.in_tag("minecraft:wool"));
}

/// The dial of hello_wasm asks and changes everything once, when used with a clock.
#[test]
fn a_package_asks_and_changes_the_same() {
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
    let (t, player) = field("weld_ask_package");
    crate::mods::weld_api::saved::test_world(&t.world);
    t.world.set_clock_total_ticks(&vanilla_world_clocks::OVERWORLD, 18_000);
    let (a, b) = (pig(&t, 8.5, 10.5), pig(&t, 8.5, 12.5));
    player.set_rotation((0.0, 90.0));
    player.food_data.lock().add(-10, -20.0);
    player.add_item_or_drop(ItemStack::with_count(&vanilla_items::GOLD_INGOT, 10), crate::player::player_inventory::Prediction::ServerOnly);
    let at: BlockPos = AT.into();
    let state = t.world.get_block_state(at);
    let (_, after) = hooks.used(state, &t.world, at, &player, InteractionHand::MainHand, Direction::Up, ItemStack::new(&vanilla_items::CLOCK), false).expect("it ran");
    after.apply(hooks.owner, &player, at, state.get_block());

    let me = EntityView::of(player.as_ref());
    let said = crate::mods::weld_api::entities::said_to(&player);
    assert_eq!((me.game_mode(), said), (Some(GameMode::Adventure), vec![]), "each question had the answer it should");
    assert_eq!((me.food(), me.saturation(), me.xp_level(), me.count_items("minecraft:gold_ingot")), (Some(15), Some(6.0), Some(1), 8));
    let first = EntityView::of(a.as_ref());
    assert_eq!((first.custom_name().as_deref(), first.is_on_fire(), first.stays()), (Some("Tin"), true, true));
    assert!(close(first.velocity().y, 0.5) && b.is_removed());
    let w = World { world: &t.world, owner: "weld_test", block: None };
    assert_eq!((w.time(), w.day()), (1000, 1));
    assert!(t.world.level_data.read().is_thundering());
    // It went off without breaking anything.
    assert!(t.world.get_block_state(BlockPos::new(1, 64, 1)).get_block() == &v::GRASS_BLOCK);
}

/// Against looking at every one of them (step10.md, bug P8).
#[test]
fn entities_near_finds_the_same_as_a_plain_search() {
    let (t, player) = field("weld_ask_near_many");
    let mut next = 12345u32;
    let mut random = |most: f64| {
        next = next.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(next >> 8) / f64::from(1 << 24) * most
    };
    let mut all: Vec<SharedEntity> = vec![player];
    for _ in 0..60 {
        all.push(pig(&t, 0.5 + random(15.0), 0.5 + random(15.0)));
    }
    let w = World { world: &t.world, owner: "weld_test", block: None };
    for _ in 0..1000 {
        let at = Pos { x: random(16.0) as i32, y: 63 + random(5.0) as i32, z: random(16.0) as i32 };
        let blocks = random(12.0);
        let mut plain: Vec<_> = all.iter().map(|e| (e.position().distance(middle(at)), e.uuid().to_string())).filter(|(d, _)| *d <= blocks).collect();
        plain.sort_by(|a, b| a.0.total_cmp(&b.0));
        let plain: Vec<_> = plain.into_iter().map(|(_, id)| id).collect();
        assert_eq!(w.entities_near(at, blocks).list().iter().map(EntityView::uuid).collect::<Vec<_>>(), plain, "{at:?}, {blocks}");
    }
}

/// A thread that holds a creature's equipment may be waiting for the mod that asks about it.
#[test]
fn a_creatures_locked_hands_are_unknown_inside_a_mod() {
    let (t, _player) = field("weld_ask_locked_hands");
    let pig = pig(&t, 8.5, 8.5);
    pig.with_equipment_slot_mut(steel_registry::equipment::EquipmentSlot::MainHand, &mut |s| *s = ItemStack::new(&vanilla_items::STICK));
    let look = || {
        ModRef::of("weld_test_hands").call("look", || {
            let w = World { world: &t.world, owner: "weld_test_hands", block: None };
            let near = w.entities_near(AT, 4.0).of("minecraft:pig").list();
            (near[0].held(crate::mods::weld_api::hooks::Hand::Main).map(|h| h.item()), near[0].enchantment("minecraft:looting"))
        })
    };
    let locked = pig.living_base().equipment().lock();
    assert_eq!(look(), Some((None, 0)));
    drop(locked);
    assert_eq!(look(), Some((Some("minecraft:stick".to_owned()), 0)));
}
