use steel_registry::data_components::vanilla_components::SeededContainerLoot;
use steel_registry::item_stack::ItemStack;
use steel_registry::{Registry, vanilla_blocks as v, vanilla_items};
use steel_utils::types::InteractionHand;

use super::*;
use crate::entity::LivingEntity as _;
use crate::inventory::container::Container as _;
use crate::inventory::lock::ContainerLockGuard;
use crate::mods::weld_api::Registrar;
use crate::mods::weld_api::asking::GameMode;
use crate::mods::weld_api::asking::tests::{Field, field, hook, pig};
use crate::mods::weld_api::entities::said_to;

/// Example Gems' own.
const HELD: ModCarried = ModCarried { key: "example_gems:carried/held" };
const AT: Pos = Pos { x: 8, y: 65, z: 5 };

fn chest(t: &Field, at: Pos, items: &[(usize, i32)]) {
    let facing = State { state: v::CHEST.default_state() }.with("facing", "east").unwrap();
    t.world.set_block(at.into(), facing.state, UpdateFlags::UPDATE_ALL);
    let entity = t.world.get_block_entity(at.into()).unwrap();
    let container = entity.container_ref().unwrap();
    let mut guard = ContainerLockGuard::lock_all(std::slice::from_ref(&container)).unwrap();
    let container = guard.get_mut(container.container_id()).unwrap();
    for (slot, n) in items {
        container.set_item(*slot, ItemStack::with_count(&vanilla_items::DIAMOND, *n));
    }
}

fn diamonds(t: &Field, at: Pos) -> Vec<i32> {
    let entity = t.world.get_block_entity(at.into()).expect("a chest");
    let container = entity.container_ref().unwrap();
    let guard = ContainerLockGuard::lock_all(std::slice::from_ref(&container)).unwrap();
    let container = guard.get(container.container_id()).unwrap();
    (0..27).map(|n| container.get_item(n).count()).filter(|n| *n > 0).collect()
}

/// How many slots of theirs have something.
fn things(player: &Player) -> usize {
    let inventory = player.inventory.lock();
    (0..36).filter(|n| !inventory.get_item(*n).is_empty()).count()
}

fn block(t: &Field, at: Pos) -> String {
    t.world.get_block_state(at.into()).get_block().key.to_string()
}

/// What lies on the ground.
fn dropped(t: &Field) -> usize {
    crate::test_support::dropped_items(&t.world, BlockPos::from(AT).get_center()).len()
}

#[test]
fn a_chest_goes_along_with_all_in_it() {
    let (t, player) = field("weld_carry_chest");
    let me = EntityView::of(player.as_ref());
    chest(&t, AT, &[(0, 3), (26, 64)]);
    assert_eq!(HELD.what(&me), None);
    saved::tests::started(&t.world);
    let slot = Slot::Block(t.world.key.to_string(), AT.x, AT.y, AT.z);
    saved::apply(Some(&t.world), slot, "gems:charge", Some(b"7".to_vec()));
    // Twice in one hook is once.
    hook(&t, |w| {
        w.pick_up_block(AT, &HELD, &me);
        w.pick_up_block(Pos { y: 64, ..AT }, &HELD, &me);
    });
    assert_eq!((HELD.what(&me).as_deref(), block(&t, AT).as_str(), dropped(&t)), (Some("minecraft:chest"), "minecraft:air", 0));
    assert_eq!(block(&t, Pos { y: 64, ..AT }), "minecraft:grass_block");
    // Not where something stands: a block, or its holder.
    let to = Pos { x: 10, ..AT };
    player.set_rotation((0.0, 0.0));
    hook(&t, |w| w.put_down(&HELD, &me, Pos { y: 64, ..to }));
    hook(&t, |w| w.put_down(&HELD, &me, me.pos()));
    assert_eq!(HELD.what(&me).as_deref(), Some("minecraft:chest"));
    hook(&t, |w| {
        w.put_down(&HELD, &me, to);
        w.put_down(&HELD, &me, AT);
    });
    assert_eq!((HELD.what(&me), block(&t, AT).as_str(), diamonds(&t, to)), (None, "minecraft:air", vec![3, 64]));
    assert_eq!(saved::of_block(&t.world, to.into()).get("gems:charge").map(Vec::as_slice), Some(b"7".as_slice()), "what a mod keeps for it too");
    assert_eq!(State::at(&t.world, to).property("facing").as_deref(), Some("north"), "it faces its holder, who looks south");
}

#[test]
fn a_chest_of_loot_stays_unrolled_and_gives_each_player_theirs() {
    let (t, player) = field("weld_carry_loot");
    let me = EntityView::of(player.as_ref());
    chest(&t, AT, &[]);
    let table: Identifier = "minecraft:chests/simple_dungeon".parse().unwrap();
    t.world.get_block_entity(AT.into()).unwrap().as_randomizable_container().unwrap().set_loot_table(Some(SeededContainerLoot::new(table, 5)));
    let w = World { world: &t.world, owner: "weld_test", block: None };
    assert_eq!((w.loot_table(AT).as_deref(), w.loot_table(Pos { y: 64, ..AT })), (Some("minecraft:chests/simple_dungeon"), None));
    hook(&t, |w| w.pick_up_block(AT, &HELD, &me));
    hook(&t, |w| w.put_down(&HELD, &me, AT));
    assert_eq!(w.loot_table(AT).as_deref(), Some("minecraft:chests/simple_dungeon"));
    assert_eq!(things(&player), 0);
    hook(&t, |w| {
        w.give_loot("minecraft:chests/simple_dungeon", AT, &me);
        w.give_loot("minecraft:chests/simple_dungeno", AT, &me);
    });
    assert!(things(&player) > 0 && w.loot_table(AT).is_some());
}

#[test]
fn a_creature_goes_along_as_it_was() {
    let (t, player) = field("weld_carry_pig");
    let me = EntityView::of(player.as_ref());
    let first = pig(&t, 8.5, 10.5);
    let e = EntityView::of(first.as_ref());
    hook(&t, |_| e.set_custom_name("Tin"));
    first.set_health(4.0);
    // Not a player, and one of two.
    hook(&t, |_| {
        me.pick_up(&HELD, &me);
        e.pick_up(&HELD, &me);
        e.pick_up(&HELD, &me);
    });
    assert!(first.is_removed() && !player.is_removed());
    assert_eq!(HELD.what(&me).as_deref(), Some("minecraft:pig"));
    hook(&t, |w| w.put_down(&HELD, &me, AT));
    let near = World { world: &t.world, owner: "weld_test", block: None }.entities_near(AT, 1.0).of("minecraft:pig").list();
    let [again] = near.as_slice() else { panic!("one pig") };
    assert_eq!((again.uuid(), again.custom_name().as_deref(), again.health()), (first.uuid().to_string(), Some("Tin"), Some(4.0)));
    assert_eq!((again.pos(), HELD.what(&me)), (AT, None));
}

#[test]
fn some_blocks_stay() {
    let (t, player) = field("weld_carry_not");
    let me = EntityView::of(player.as_ref());
    let lower = State { state: v::OAK_DOOR.default_state() };
    for state in [v::BEDROCK.default_state(), v::WATER.default_state(), lower.state, v::RED_BED.default_state()] {
        t.world.set_block(AT.into(), state, UpdateFlags::UPDATE_NONE);
        hook(&t, |w| w.pick_up_block(AT, &HELD, &me));
        assert_eq!((HELD.what(&me), t.world.get_block_state(AT.into())), (None, state));
    }
    // One under water leaves the water, and is dry where there's none.
    let wet = State { state: v::CHEST.default_state() }.with("waterlogged", "true").unwrap();
    t.world.set_block(AT.into(), wet.state, UpdateFlags::UPDATE_ALL);
    hook(&t, |w| w.pick_up_block(AT, &HELD, &me));
    assert_eq!(block(&t, AT), "minecraft:water");
    t.world.set_block(AT.into(), v::STONE.default_state(), UpdateFlags::UPDATE_ALL);
    hook(&t, |w| w.put_down(&HELD, &me, Pos { x: 10, ..AT }));
    assert_eq!(State::at(&t.world, Pos { x: 10, ..AT }).property("waterlogged").as_deref(), Some("false"));
}

#[test]
fn its_put_down_where_they_die() {
    let (t, player) = field("weld_carry_death");
    let me = EntityView::of(player.as_ref());
    chest(&t, AT, &[(4, 7)]);
    hook(&t, |w| w.pick_up_block(AT, &HELD, &me));
    died(&player);
    assert_eq!(HELD.what(&me), None);
    let at = player.block_position();
    let near = (-2..=2).flat_map(|x| (-2..=2).map(move |z| Pos { x: at.x() + x, y: at.y(), z: at.z() + z }));
    let chests: Vec<Pos> = near.filter(|p| block(&t, *p) == "minecraft:chest").collect();
    assert_eq!(chests.len(), 1);
    assert_eq!(diamonds(&t, chests[0]), [7]);
}

/// The dial of hello_wasm does it all, by what's in hand.
#[test]
fn a_package_carries_and_searches_the_same() {
    use crate::mods::weld_api::package::tests::{load_test_package, one_at_a_time};
    let _serial = one_at_a_time();
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    if !load_test_package(&mut reg) {
        return;
    }
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let hooks = reg.infos.iter().find(|i| i.block.key.path == "dial").unwrap().hooks.clone();
    let (t, player) = field("weld_carry_package");
    saved::test_world(&t.world);
    let dial = Pos { x: 8, y: 65, z: 8 };
    let beside = Pos { x: 9, ..dial };
    let first = pig(&t, 8.5, 12.5);
    chest(&t, beside, &[(1, 9)]);
    let state = t.world.get_block_state(dial.into());
    let with = |item| {
        let (_, after) = hooks.used(state, &t.world, dial.into(), &player, InteractionHand::MainHand, steel_utils::Direction::Up, ItemStack::new(item), false).expect("it ran");
        after.apply(hooks.owner, &player, dial.into(), state.get_block());
    };
    let said = || {
        with(&vanilla_items::COMPASS);
        said_to(&player)
    };
    with(&vanilla_items::CHEST);
    // The server's own list of handlers isn't this registry's, so nothing is started here.
    assert_eq!((said(), block(&t, beside).as_str()), (vec!["Some(\"minecraft:chest\") (false, false)".to_owned()], "minecraft:air"));
    with(&vanilla_items::SHEARS);
    assert_eq!((said(), diamonds(&t, beside)), (vec!["None (false, false)".to_owned()], vec![9]));
    with(&vanilla_items::CARROT);
    assert!(first.is_removed());
    assert_eq!(said(), ["Some(\"minecraft:pig\") (false, false)"]);
    let table: Identifier = "minecraft:chests/simple_dungeon".parse().unwrap();
    t.world.get_block_entity(beside.into()).unwrap().as_randomizable_container().unwrap().set_loot_table(Some(SeededContainerLoot::new(table, 5)));
    with(&vanilla_items::DIAMOND);
    assert!(things(&player) > 0);
    assert_eq!(EntityView::of(player.as_ref()).game_mode(), Some(GameMode::Survival));

    let answer = (Pos { x: 1, y: 2, z: 3 }, "minecraft:river".to_owned());
    crate::mods::weld_api::searches::tests::tell(reg.out.found.last().unwrap(), &player, "#minecraft:is_river", Some(&answer));
    assert_eq!(said_to(&player), [r#"#minecraft:is_river Some(Pos { x: 1, y: 2, z: 3 }) Some("minecraft:river")"#]);
}
