use std::sync::Mutex;

use steel_registry::{vanilla_blocks as v, vanilla_entities, vanilla_items};
use steel_utils::types::{InteractionHand, UpdateFlags};

use super::*;
use crate::behavior::{BLOCK_BEHAVIORS, FLUID_BEHAVIORS};
use crate::entity::entities::{PigEntity, SnowballEntity};
use crate::entity::projectile::EntityHitResult;
use crate::mods::weld_api::Registrar;
use crate::mods::weld_api::asking::tests::{Field, field, pig};
use crate::mods::weld_api::events::{Events, TestEvents, set_test_events};
use crate::player::player_inventory::Prediction;
use crate::world::explosion::{ExplosionInteraction, ExplosionOptions};
use steel_registry::Registry;

const OWNER: &str = "weld_test_happenings";

fn on(kinds: &[(Kind, bool)], f: impl Fn(&Happening) -> Verdict + Clone + Send + Sync + 'static) -> TestEvents {
    let mut events = Events::default();
    for (kind, across) in kinds {
        add(&mut events, OWNER, *kind, *across, Hook::Native(Arc::new(f.clone())));
    }
    set_test_events(events)
}

/// Heard by a handler.
#[derive(Clone, Default)]
struct Heard(Arc<Mutex<Vec<String>>>);

impl Heard {
    fn note(&self, what: String) {
        self.0.lock().unwrap().push(what);
    }
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}

fn put(t: &Field, x: i32, y: i32, z: i32, block: steel_registry::blocks::BlockRef) -> BlockPos {
    let pos = BlockPos::new(x, y, z);
    t.world.set_block(pos, block.default_state(), UpdateFlags::UPDATE_ALL);
    pos
}

fn boom(t: &Field) {
    t.world.explode(ExplosionOptions::new(DVec3::new(8.5, 65.5, 8.5), 4.0, ExplosionInteraction::Block));
}

#[test]
fn an_explosion_spares_what_mods_say_or_doesnt_happen() {
    let (t, _player) = field("weld_happen_explosion");
    let (kept, hurt) = (pig(&t, 8.5, 10.5), pig(&t, 8.5, 6.5));
    let (wool, other) = (put(&t, 9, 65, 8, &v::WHITE_WOOL), put(&t, 7, 65, 8, &v::WHITE_WOOL));
    let cancelled = on(&[(Kind::Explosion, false)], |_| Verdict::Cancel);
    boom(&t);
    drop(cancelled);
    assert!(!t.world.get_block_state(other).is_air() && !hurt.is_removed() && hurt.get_health() == hurt.get_max_health());

    let id = kept.uuid();
    let _on = on(&[(Kind::Explosion, false)], move |h| {
        let ev = ExplosionEvent(h);
        assert!(ev.power() == 4.0 && ev.source().is_none() && ev.by().is_none() && !ev.by_mod());
        assert!(ev.blocks().contains(&wool.into()) && ev.blocks().contains(&other.into()));
        ev.spare([wool.into()]);
        let near = ev.entities();
        assert_eq!(near.iter().filter(|e| e.kind() == "minecraft:pig").count(), 2);
        ev.spare_entity(near.iter().find(|e| e.entity().uuid() == id).unwrap());
        Verdict::Allow
    });
    boom(&t);
    assert!(!t.world.get_block_state(wool).is_air() && t.world.get_block_state(other).is_air());
    assert_eq!(kept.get_health(), kept.get_max_health());
    assert!(hurt.get_health() < hurt.get_max_health());
}

#[test]
fn an_explosion_that_asks_for_more_ends() {
    let (t, _player) = field("weld_happen_chain");
    let heard = Heard::default();
    let h2 = heard.clone();
    let _on = on(&[(Kind::Explosion, false)], move |h| {
        let ev = ExplosionEvent(h);
        h2.note(ev.by_mod().to_string());
        for _ in 0..3 {
            ev.world().explosion(ev.pos(), 1.0).spares_blocks().explode();
        }
        Verdict::Allow
    });
    boom(&t);
    assert_eq!(heard.take(), ["false"], "what it asked for waits for the tick's end");
    settle();
    assert_eq!(heard.take(), ["true"; 3]);
    settle();
    assert_eq!(heard.take().len(), 9);
    settle();
    assert_eq!(heard.take().len(), 16, "not 27");
}

#[test]
fn creatures_that_come_are_asked_about() {
    let (t, player) = field("weld_happen_spawn");
    let heard = Heard::default();
    let h2 = heard.clone();
    let _on = on(&[(Kind::Spawn, false)], move |h| {
        let ev = SpawnEvent(h);
        h2.note(format!("{} {}", ev.entity().kind(), ev.reason()));
        if ev.reason() == "command" { Verdict::Cancel } else { Verdict::Allow }
    });
    let new = || Arc::new(PigEntity::new(&vanilla_entities::PIG, crate::entity::next_entity_id(), DVec3::new(4.5, 65.0, 4.5), Arc::downgrade(&t.world)));
    assert!(from_command(|| t.world.try_add_entity(new())).is_err());
    assert!(from_egg(|| t.world.try_add_fresh_entity_with_passengers(new())).is_ok());
    assert!(not_new(|| t.world.try_add_entity(new())).is_ok());
    let _ = player.drop_item(ItemStack::new(&vanilla_items::STICK), true, Prediction::ServerOnly);
    crate::mods::weld_api::asking::tests::hook(&t, |w| w.spawn("minecraft:pig", Pos { x: 3, y: 65, z: 3 }));
    assert_eq!(heard.take(), ["minecraft:pig command", "minecraft:pig spawn_egg", "minecraft:pig mod"], "an item is no creature");
    assert_eq!(REASON.get(), "");
}

#[test]
fn what_is_picked_up_can_be_refused_and_what_is_dropped_is_told() {
    let (t, player) = field("weld_happen_pickup");
    let heard = Heard::default();
    let h2 = heard.clone();
    let on = on(&[(Kind::Pickup, false), (Kind::Dropped, false)], move |h| {
        if h.kind == Kind::Dropped {
            let ev = DroppedEvent(h);
            h2.note(format!("{} dropped {} {}", ev.player().kind(), ev.item().item(), ev.thing().is_some()));
            return Verdict::Cancel;
        }
        let ev = PickupEvent(h);
        h2.note(format!("{} {} {}", ev.entity().kind(), ev.item().item(), ev.xp()));
        Verdict::Cancel
    });
    let thrown = player.drop_item(ItemStack::new(&vanilla_items::STICK), true, Prediction::ServerOnly).expect("it's thrown");
    assert_eq!(heard.take(), Vec::<String>::new());
    settle();
    assert_eq!(heard.take(), ["minecraft:player dropped minecraft:stick true"]);
    thrown.set_pickup_delay(0);
    assert!(!thrown.try_pickup(&player) && thrown.has_pickup_delay() && thrown.is_alive());
    assert_eq!(heard.take(), ["minecraft:player minecraft:stick 0"]);
    drop(on);
    thrown.set_pickup_delay(0);
    assert!(thrown.try_pickup(&player));
    let _ = t;
}

#[test]
fn a_projectile_flies_on_or_is_gone() {
    let (t, player) = field("weld_happen_hit");
    let target = pig(&t, 8.5, 8.5);
    let ball = || {
        let ball = Arc::new(SnowballEntity::new(&vanilla_entities::SNOWBALL, crate::entity::next_entity_id(), DVec3::new(8.5, 65.5, 8.2), Arc::downgrade(&t.world)));
        t.world.try_add_entity(Arc::<SnowballEntity>::clone(&ball)).unwrap();
        ball.set_velocity(DVec3::new(0.0, 0.0, 1.5));
        ball.set_owner_entity(Some(&(Arc::clone(&player) as SharedEntity)));
        ball
    };
    let heard = Heard::default();
    let h2 = heard.clone();
    let _on = on(&[(Kind::Hit, false)], move |h| {
        let ev = ProjectileHitEvent(h);
        h2.note(format!("{} by {:?} at {:?} {:?}", ev.projectile().kind(), ev.by().map(|e| e.kind()), ev.entity().map(|e| e.kind()), ev.block().map(|(p, f)| (p.y, f))));
        Verdict::Cancel
    });
    let first = ball();
    Arc::clone(&first).hit_target_or_deflect_self(&ProjectileHit::Entity(EntityHitResult { entity: target, location: first.position() }));
    assert!(!first.is_removed() && first.position().z > 9.1);
    assert_eq!(heard.take(), ["minecraft:snowball by Some(\"minecraft:player\") at Some(\"minecraft:pig\") None"]);
}

#[test]
fn a_piston_a_fluid_and_a_placed_block_are_stopped() {
    let (t, player) = field("weld_happen_blocks");
    let heard = Heard::default();
    let h2 = heard.clone();
    let all = [(Kind::Piston, false), (Kind::Flow, false), (Kind::Place, false)];
    let events = on(&all, move |h| {
        h2.note(match h.kind {
            Kind::Piston => {
                let ev = PistonEvent(h);
                format!("piston {:?} {:?} {}", ev.direction(), ev.blocks().iter().map(|p| p.x).collect::<Vec<_>>(), ev.pushes())
            }
            Kind::Flow => {
                let ev = FlowEvent(h);
                format!("{} {} to {}", ev.state().block(), ev.from().x, ev.pos().x)
            }
            _ => {
                let ev = PlaceEvent(h);
                format!("{} {} {}", ev.state().block(), ev.held().item(), ev.positions().len())
            }
        });
        Verdict::Cancel
    });
    // A piston: refused, the stone stays.
    use steel_registry::blocks::properties::BlockStateProperties;
    let east = v::PISTON.default_state().set_value(&BlockStateProperties::FACING, Direction::East);
    let (piston, stone) = (BlockPos::new(3, 65, 8), put(&t, 4, 65, 8, &v::STONE));
    t.world.set_block(piston, east, UpdateFlags::UPDATE_NONE);
    let push = || BLOCK_BEHAVIORS.get_behavior(east.get_block()).trigger_event(east, &t.world, piston, 0, Direction::East as i32);
    put(&t, 3, 66, 8, &v::REDSTONE_BLOCK);
    heard.take();
    push();
    assert_eq!(heard.take(), ["piston East [4] true"]);
    assert!(t.world.get_block_state(stone).get_block() == &v::STONE);
    settle();
    // Water: stays where it is. Far from the edge of the land, or it would run only there.
    let water = put(&t, 9, 65, 9, &v::WATER);
    let source = t.world.get_block_state(water);
    let flow = || {
        let fluid = crate::fluid::get_fluid_state(&t.world, water);
        FLUID_BEHAVIORS.get_behavior(fluid.fluid_id).tick(&t.world, water, source, fluid);
    };
    flow();
    let told = heard.take();
    assert!(told.len() == 4 && told.contains(&"minecraft:water 9 to 10".to_owned()), "{told:?}");
    assert!(t.world.get_block_state(water.relative(Direction::East)).is_air());
    // A door: both halves are named, it stays in the hand.
    let place = |item| {
        player.inventory.lock().set_selected_item(ItemStack::new(item));
        let at = BlockPos::new(8, 64, 4);
        let hit = crate::behavior::BlockHitResult { location: DVec3::new(8.5, 65.0, 4.5), direction: Direction::Up, block_pos: at, inside: false, miss: false, world_border_hit: false };
        crate::player::game_mode::use_item_on(&player, &t.world, InteractionHand::MainHand, &hit);
        t.world.get_block_state(at.above()).get_block().key.path.to_string()
    };
    assert_eq!(place(&vanilla_items::OAK_DOOR), "air");
    assert_eq!(heard.take(), ["minecraft:oak_door minecraft:oak_door 2"]);
    drop(events);
    assert_eq!(place(&vanilla_items::OAK_DOOR), "oak_door");
    push();
    assert!(t.world.get_block_state(stone).get_block() != &v::STONE);
    // Only over a border: water in the middle of a chunk isn't.
    let border = on(&[(Kind::Flow, true)], |_| Verdict::Cancel);
    flow();
    assert!(!t.world.get_block_state(water.relative(Direction::East)).is_air());
    drop(border);
}

/// hello_wasm's handlers cancel all but what's told after, and say what they heard to the player it's about.
#[test]
fn a_package_hears_and_stops_the_same() {
    use crate::mods::weld_api::package::tests::{load_test_package, one_at_a_time};
    let _serial = one_at_a_time();
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    if !load_test_package(&mut reg) {
        return;
    }
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let (t, player) = field("weld_happen_package");
    crate::mods::weld_api::saved::test_world(&t.world);
    let (sponge, wool) = (put(&t, 9, 65, 8, &v::SPONGE), put(&t, 7, 65, 8, &v::WHITE_WOOL));
    let mut events = Events::default();
    events.happenings = std::mem::take(&mut reg.events.happenings);
    assert_eq!(events.happenings.iter().map(Vec::len).collect::<Vec<_>>(), [1; KINDS]);
    assert!(events.happenings[Kind::Flow as usize][0].across && !events.happenings[Kind::Piston as usize][0].across);
    let _on = set_test_events(events);
    let said = || {
        settle();
        crate::mods::weld_api::entities::said_to(&player)
    };
    let health = player.get_health();
    boom(&t);
    assert_eq!(said(), ["explosion 4 false false"]);
    assert!(!t.world.get_block_state(sponge).is_air() && t.world.get_block_state(wool).is_air() && player.get_health() == health);
    let star = || ItemStack::new(&vanilla_items::NETHER_STAR);
    let thrown = player.drop_item(star(), true, Prediction::ServerOnly).unwrap();
    assert_eq!(said(), ["dropped true"]);
    thrown.set_pickup_delay(0);
    assert!(!thrown.try_pickup(&player));
    assert_eq!(said(), ["pickup 0 true"]);
    crafted(&(), &&star(), &player.as_ref(), &(), &(), &3);
    assert_eq!(said(), ["crafted 3"]);
    let mite = crate::entity::create_entity_instance(&t.world, &vanilla_entities::ENDERMITE, DVec3::new(4.5, 65.0, 4.5)).unwrap();
    assert!(from_command(|| t.world.try_add_entity(mite)).is_err());
    assert_eq!(said(), ["no endermites"]);
    let egg = crate::entity::create_entity_instance(&t.world, &vanilla_entities::EGG, DVec3::new(8.5, 66.0, 8.5)).unwrap();
    t.world.try_add_entity(Arc::clone(&egg)).unwrap();
    // A bed.
    assert!(sleeps(&player, BlockPos::new(8, 65, 2)));
    assert_eq!(said(), ["sleep 65"]);
}

#[test]
fn what_is_eaten_is_told() {
    let (_t, player) = field("weld_happens_eaten");
    let heard = Heard::default();
    let note = heard.clone();
    let _events = on(&[(Kind::Eaten, false)], move |h| {
        let ev = EatenEvent(h);
        note.note(format!("{} {} {}", ev.player().is_player(), ev.item().is("minecraft:bread"), ev.item().count()));
        Verdict::Allow
    });
    eaten(&ItemStack::with_count(&vanilla_items::BREAD, 7), &player);
    assert!(heard.take().is_empty(), "when the tick ends");
    settle();
    assert_eq!(heard.take(), ["true true 1"]);
}

/// As if something thrown had hit somebody: told to these handlers now.
pub(in crate::mods::weld_api) fn landed_on(ball: &SharedEntity, by: &SharedEntity, target: &SharedEntity, defs: &[Def]) {
    let mut happening = Happening::new(Kind::Landed, &ball.level().unwrap(), target.block_position());
    happening.who = Some(Arc::clone(ball));
    happening.by = Some(Arc::clone(by));
    happening.other = Some(Arc::clone(target));
    ask(defs, &happening);
}

/// The budgets of step9l.md §12, in the optimised build: `--include-ignored happening_timing --nocapture --test-threads=1`.
#[test]
#[ignore = "a measurement"]
fn happening_timing() {
    use crate::mods::weld_api::hooks::World;
    use crate::mods::weld_api::package::tests::{load_test_package, one_at_a_time};
    let _serial = one_at_a_time();
    let (t, player) = field("weld_happen_timing");
    let time = |what: &str, n: u32, f: &dyn Fn()| {
        let start = std::time::Instant::now();
        (0..n).for_each(|_| f());
        println!("{what}: {:.1} ns", start.elapsed().as_nanos() as f64 / f64::from(n));
    };
    let water = crate::fluid::get_fluid_state_from_block(v::WATER.default_state());
    // Over a chunk's border: the package asks for those alone.
    let flow = || {
        let (mut world, mut pos, mut fluid, mut to) = (&t.world, BlockPos::new(16, 65, 8), water, Direction::East);
        std::hint::black_box(flows(&(), &mut world, &mut pos, &mut fluid, &mut to));
    };
    let none = set_test_events(Events::default());
    time("a fluid nobody listens to", 10_000_000, &flow);
    drop(none);
    let woven = on(&[(Kind::Flow, false)], |h| if h.pos.y() == 3 { Verdict::Cancel } else { Verdict::Allow });
    time("a fluid, one woven listener", 200_000, &flow);
    settle();
    drop(woven);
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    if load_test_package(&mut reg) {
        let mut events = Events::default();
        events.happenings = std::mem::take(&mut reg.events.happenings);
        let _on = set_test_events(events);
        time("a fluid, one package", 20_000, &flow);
        settle();
        crate::mods::weld_api::entities::said_to(&player);
    }
    for n in 0..100 {
        pig(&t, 1.5 + f64::from(n % 13), 1.5 + f64::from(n / 13));
    }
    let world = World { world: &t.world, owner: OWNER, block: None };
    let at = crate::mods::weld_api::hooks::Pos { x: 8, y: 65, z: 8 };
    time("a hundred creatures near", 5_000, &|| assert!(std::hint::black_box(world.entities_near(at, 16.0).list()).len() >= 100));
}
