use std::sync::Mutex;

use steel_registry::{REGISTRY, Registry, vanilla_blocks as v};
use steel_utils::types::{GameType, InteractionHand, UpdateFlags};
use steel_utils::{BlockPos, Downcast as _, WorldAabb};

use super::super::{lock, happenings::settle};
use super::*;
use crate::entity::LivingEntity as _;
use crate::mods::weld_api::asking::tests::{Field, field, hook, pig};
use crate::mods::weld_api::events_ii::EntityView;
use crate::mods::weld_api::values::Item;
use crate::mods::weld_api::worn_code::tests::{hand, in_hand};
use crate::player::Player;

/// What the darts have hit, by who threw them.
static HEARD: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// An owner of its own: other tests switch mods off.
pub(crate) fn register_test_items(reg: &mut Registrar<'_>) {
    reg.owner = "weld_test_throw";
    let on_hit = |ev: &ProjectileHitEvent<'_>| {
        let by = ev.by().map(|e| e.uuid()).unwrap_or_default();
        let what = ev.entity().map(|e| e.kind());
        lock(&HEARD).push((by, format!("{what:?} {:?} {}", ev.block().map(|(p, side)| (p.z, side)), ev.projectile().kind())));
    };
    reg.item("dart").copy_of("minecraft:stick").throws(|t| t.speed(1.0).spread(0.0).gravity(0.05).damage(4.0).on_hit(on_hit)).register();
    reg.item("beam").copy_of("minecraft:stick").throws(|t| t.speed(1.0).spread(0.0).gravity(0.0)).register();
}

fn stack(name: &str) -> ItemStack {
    ItemStack::with_count(REGISTRY.items.by_key(&format!("weld_test_throw:{name}").parse().unwrap()).unwrap(), 2)
}

fn heard(by: &dyn Entity) -> Vec<String> {
    let id = by.uuid().to_string();
    let mut all = lock(&HEARD);
    let (mine, others): (Vec<_>, Vec<_>) = std::mem::take(&mut *all).into_iter().partition(|(who, _)| *who == id);
    *all = others;
    mine.into_iter().map(|(_, what)| what).collect()
}

fn balls(t: &Field) -> Vec<SharedEntity> {
    t.world.get_entities_in_aabb_matching(&WorldAabb::new(-16.0, 0.0, -16.0, 32.0, 200.0, 32.0), |e| e.downcast_ref::<SnowballEntity>().is_some() && !e.is_removed())
}

/// Until it hits, or `ticks` have passed.
fn flies(t: &Field, ticks: u32) {
    for _ in 0..ticks {
        for ball in balls(t) {
            ball.tick();
        }
    }
    settle();
}

fn clicks(t: &Field, player: &Arc<Player>) {
    crate::player::game_mode::use_item(player, &t.world, InteractionHand::MainHand);
}

#[test]
fn a_right_click_throws_one_that_hurts_and_tells() {
    let (t, player) = field("weld_throw_click");
    player.set_game_mode(GameType::Survival);
    in_hand(&player, stack("dart"));
    let target = pig(&t, 8.5, 6.5);
    // Down at the pig.
    player.set_rotation((0.0, 12.0));
    clicks(&t, &player);
    assert_eq!((hand(&player), balls(&t).len()), (("dart".to_owned(), 1), 1));
    let ball = balls(&t)[0].clone();
    assert_eq!(ball.downcast_ref::<SnowballEntity>().unwrap().get_item().item.key.to_string(), "weld_test_throw:dart", "players see the item");
    assert_eq!(ball.get_default_gravity(), 0.05);
    let full = target.get_health();
    flies(&t, 10);
    assert_eq!((full - target.get_health(), balls(&t).len()), (4.0, 0));
    assert_eq!(heard(player.as_ref()), ["Some(\"minecraft:pig\") None minecraft:snowball"]);

    // Not used up in Creative.
    player.set_game_mode(GameType::Creative);
    clicks(&t, &player);
    assert_eq!(hand(&player).1, 1);
}

#[test]
fn code_throws_at_somebody_or_ahead() {
    let (t, player) = field("weld_throw_code");
    crate::mods::weld_api::saved::test_world(&t.world);
    t.world.set_block(BlockPos::new(8, 66, 14), v::STONE.default_state(), UpdateFlags::UPDATE_ALL);
    let (thrower, target) = (pig(&t, 2.5, 2.5), pig(&t, 12.5, 12.5));
    hook(&t, |_| EntityView::of(thrower.as_ref()).throw_at(Item::new("weld_test_throw:dart"), &EntityView::of(target.as_ref())));
    flies(&t, 30);
    assert_eq!(heard(thrower.as_ref()).len(), 1, "aimed over the distance it falls on");
    assert!(target.get_health() < target.get_max_health());

    // Straight on, without gravity and without anything to tell.
    player.set_rotation((0.0, 0.0));
    hook(&t, |_| EntityView::of(player.as_ref()).throw(Item::new("weld_test_throw:beam")));
    let ball = balls(&t)[0].clone();
    let y = ball.position().y;
    for _ in 0..5 {
        Arc::clone(&ball).tick();
    }
    assert!((ball.position().y - y).abs() < 1e-6 && ball.position().z > 6.0);
    flies(&t, 20);
    assert!(balls(&t).is_empty(), "the stone stopped it");

    // A snowball stays one.
    in_hand(&player, ItemStack::new(&steel_registry::vanilla_items::SNOWBALL));
    clicks(&t, &player);
    assert_eq!(balls(&t)[0].get_default_gravity(), 0.03);
    // What isn't thrown isn't.
    hook(&t, |_| EntityView::of(player.as_ref()).throw(Item::new("minecraft:stick")));
    assert_eq!(balls(&t).len(), 1);
}

/// As the game moves it, it comes by the target: near, far, up, down, and with gravity upwards.
#[test]
fn it_is_aimed_over_the_distance() {
    for (to, speed, gravity) in [((3.0, 0.0, 0.0), 1.0, 0.05), ((12.0, 0.0, 9.0), 1.0, 0.05), ((20.0, 8.0, 0.0), 1.6, 0.03), ((9.0, -30.0, 2.0), 0.7, 0.1), ((5.0, 5.0, 5.0), 1.0, -0.05), ((40.0, 0.0, 0.0), 3.0, 0.0)] {
        let to = DVec3::from(to);
        let (mut at, mut v) = (DVec3::ZERO, aim(to, speed, gravity).normalize() * speed);
        let mut nearest = f64::MAX;
        for _ in 0..200 {
            v = (v - DVec3::Y * gravity) * KEEPS;
            // Along the step, as a hit is looked for.
            let part = ((to - at).dot(v) / v.length_squared()).clamp(0.0, 1.0);
            nearest = nearest.min((at + v * part).distance(to));
            at += v;
        }
        assert!(nearest < 0.5, "{to} {speed} {gravity}: {nearest}");
    }
    // Out of reach: up at about half a right angle, not into the ground.
    let far = aim(DVec3::new(500.0, 0.0, 0.0), 1.0, 0.05).normalize();
    assert!(far.y > 0.3 && far.x > 0.3, "{far}");
}

#[test]
fn mistakes_name_the_word() {
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "weld_throw";
    reg.item("a").copy_of("minecraft:stick").throws(|t| t.speed(0.0).spread(-1.0).gravity(3.0).damage(f32::NAN).sound("minecraft:entity.arow.shoot")).register();
    let wrong = reg.errors.join("\n");
    for word in ["speed: 0", "spread: -1", "gravity: 3", "damage: NaN", "minecraft:entity.arrow.shoot"] {
        assert!(wrong.contains(word), "{word}: {wrong}");
    }
}

#[test]
fn a_package_throws_and_rides_the_same() {
    use crate::mods::weld_api::package::tests::{load_test_package, one_at_a_time};
    let _serial = one_at_a_time();
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    if !load_test_package(&mut reg) {
        return;
    }
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let dart = &reg.out.thrown[&"hello_wasm:tin_dart".parse::<Identifier>().unwrap()];
    assert_eq!(dart.spec, ThrowSpec { speed: 2.0, spread: 0.0, gravity: 0.0, damage: 3.0, sound: Some("minecraft:entity.arrow.shoot".to_owned()) });
    let steed = reg.out.mobs.iter().find(|m| m.id.path == "tin_steed").unwrap().ride.clone().unwrap();
    assert_eq!((steed.speed, steed.flies, steed.seats), (Some(1.5), true, vec![(1.2, 0.3), (1.2, -0.5)]));

    let (t, player) = field("weld_throw_package");
    crate::mods::weld_api::saved::test_world(&t.world);
    let target = pig(&t, 8.5, 6.5);
    // As if one had hit it: the package tells, gets the player on, and reads that the next time.
    let ball = Arc::new(SnowballEntity::new(&vanilla_entities::SNOWBALL, next_entity_id(), target.position(), Arc::downgrade(&t.world))) as SharedEntity;
    let hit = || happenings::tests::landed_on(&ball, &(Arc::clone(&player) as SharedEntity), &(Arc::clone(&target) as SharedEntity), &dart.on_hit);
    hit();
    settle();
    assert_eq!(crate::mods::weld_api::entities::said_to(&player), ["hit minecraft:pig false 0"]);
    assert_eq!(player.vehicle().map(|v| v.uuid()), Some(target.uuid()));
    hit();
    settle();
    assert_eq!(crate::mods::weld_api::entities::said_to(&player), ["hit minecraft:pig true 1"]);
    assert!(player.vehicle().is_none(), "it stood up");
}
