//! What worn things do (step9k.md, bugs K1, K3, K4, K5, K9, K13).

use std::sync::Mutex;

use steel_registry::vanilla_game_rules::KEEP_INVENTORY;
use steel_registry::{REGISTRY, Registry, vanilla_damage_types, vanilla_mob_effects};
use steel_utils::ChunkPos;

use super::super::{lock, writes};
use super::*;
use crate::entity::damage::DamageSource;
use crate::mods::weld_api::commands::tests::{PLAIN, Test};
use crate::mods::weld_api::events::{Events, set_test_events};
use crate::mods::weld_api::values::Item;
use crate::test_support::{enchanted_item, insert_ready_full_chunk};

/// What the hooks of this file's items were called with. Each test looks for its own player's lines.
static HEARD: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

fn hear(ctx: &WornContext<'_>, what: &str) {
    lock(&HEARD).push((ctx.player().uuid(), format!("{what} {} {} {}", ctx.item().item().rsplit(':').next().unwrap_or_default(), ctx.slot(), ctx.number())));
}

/// What this player's items have said since the last time.
pub(crate) fn heard(player: &Player) -> Vec<String> {
    let id = player.uuid().to_string();
    let mut all = lock(&HEARD);
    let (mine, others) = std::mem::take(&mut *all).into_iter().partition(|(who, _)| *who == id);
    *all = others;
    let mine: Vec<(String, String)> = mine;
    mine.into_iter().map(|(_, what)| what).collect()
}

/// Rings and what they do. An owner of its own: other tests switch mods off.
pub(crate) fn register_test_items(reg: &mut Registrar<'_>) {
    reg.owner = "weld_test_wear";
    let uses = reg.item_data::<u32>("uses");
    reg.item("heart_ring").copy_of("minecraft:gold_nugget").extra_slot("ring", |w| {
        w.modifier("minecraft:max_health", Change::Add, 4.0).on_put_on(|ctx| hear(ctx, "on")).on_taken_off(|ctx| hear(ctx, "off"))
    }).register();
    reg.item("sight_ring").copy_of("minecraft:gold_nugget").extra_slot("ring", |w| w.effect("minecraft:speed", 2).keeps_on_death()).register();
    reg.item("slow_ring").copy_of("minecraft:gold_nugget").extra_slot("ring", |w| w.effect("minecraft:speed", 1)).register();
    reg.item("wings").copy_of("minecraft:gold_nugget").durability(4).extra_slot("charm", WornBuilder::glides).register();
    reg.item("only_ring").copy_of("minecraft:gold_nugget").extra_slot("ring", WornBuilder::only_one).register();
    reg.item("proud_ring").copy_of("minecraft:gold_nugget").extra_slot("ring", |w| w.can_wear(|ctx| ctx.player().health() == Some(20.0))).register();
    reg.item("shown_charm").copy_of("minecraft:gold_nugget").extra_slot("charm", |w| w.drawn_on(BodyPart::Torso, 0.0, -0.3, 0.2)).register();
    reg.item("clock").copy_of("minecraft:gold_nugget").durability(3).extra_slot("charm", move |w| {
        w.on_tick(2, move |ctx| {
            uses.update(ctx.item(), |n| *n = Some(n.unwrap_or(0) + 1));
            hear(ctx, &format!("tick{}", uses.get(ctx.item()).unwrap_or(0)));
            ctx.wear_out(1);
        })
    }).register();
}

pub(crate) fn item(name: &str) -> ItemStack {
    ItemStack::new(REGISTRY.items.by_key(&format!("weld_test_wear:{name}").parse().unwrap()).unwrap_or_else(|| panic!("{name}")))
}

pub(crate) fn server(name: &'static str) -> (Test, Arc<Player>) {
    let t = Test::new(name, Vec::new(), &[]).unwrap();
    insert_ready_full_chunk(&t.fixture.world, ChunkPos::new(0, 0));
    // Not the same one as another test's, who may be doing something at this moment.
    let id = PLAIN + 1000 + name.bytes().fold(0u128, |h, b| h * 31 + u128::from(b));
    let player = t.join(id, "Wearer");
    player.set_game_mode(GameType::Survival);
    (t, player)
}

pub(crate) fn put(player: &Player, slot: &str, n: u32, stack: ItemStack) {
    store(player).change(slots().place(slot, n).unwrap(), |s| *s = stack);
}

pub(crate) fn in_slot(player: &Player, slot: &str, n: u32) -> String {
    store(player).at(slots().place(slot, n).unwrap()).item.key.path.to_string()
}

pub(crate) fn in_hand(player: &Player, stack: ItemStack) {
    *player.inventory.lock().get_item_in_hand_mut(InteractionHand::MainHand) = stack;
}

pub(crate) fn hand(player: &Player) -> (String, i32) {
    let inventory = player.inventory.lock();
    let stack = inventory.get_item_in_hand(InteractionHand::MainHand);
    (stack.item.key.path.to_string(), stack.count())
}

struct RightHand;
impl UsedHand for RightHand {
    fn hand(&self) -> InteractionHand {
        InteractionHand::MainHand
    }
}

fn right_click(player: &Arc<Player>) -> bool {
    let mut result = InteractionResult::Pass;
    worn_by_use(player, &RightHand, &mut result);
    matches!(result, InteractionResult::Success)
}

fn hook(player: &Player, f: impl FnOnce(&EntityView<'_>)) {
    writes::open(100);
    f(&EntityView::player(player));
    writes::close().expect("few changes").apply(ModRef::of("weld_test_wear"));
}

/// Two hearts for each ring, for as long as it's on (bug K3); the hooks once each.
#[test]
fn attributes_and_hooks_follow_what_is_worn() {
    let (_t, player) = server("wear_follow");
    tick(&player);
    put(&player, "ring", 0, item("heart_ring"));
    put(&player, "ring", 1, item("heart_ring"));
    assert_eq!(player.get_max_health(), 20.0, "at the tick");
    tick(&player);
    tick(&player);
    assert_eq!(player.get_max_health(), 28.0, "two count twice");
    assert_eq!(heard(&player), ["on heart_ring ring 0", "on heart_ring ring 1"]);
    player.set_health(28.0);
    // Another of the same item in its place, and a value, are nothing new.
    store(&player).change(slots().place("ring", 0).unwrap(), |s| super::super::values::put(s, "weld_test_wear:x", Some(b"1")).unwrap());
    tick(&player);
    assert_eq!(heard(&player), [""; 0]);
    put(&player, "ring", 0, item("only_ring"));
    tick(&player);
    assert_eq!((player.get_max_health(), player.get_health()), (24.0, 24.0), "no more than full");
    assert_eq!(heard(&player), ["off heart_ring ring 0"]);
    // Nothing of it is saved.
    let saved = |m: &AttributeModifier| m.id.path.contains("/worn/");
    assert!(!player.attributes().lock().instances.iter().flatten().any(|i| i.permanent_modifiers().any(saved)));
    // A spectator's stay as they are.
    player.set_game_mode(GameType::Spectator);
    put(&player, "ring", 1, ItemStack::empty());
    tick(&player);
    assert_eq!((player.get_max_health(), heard(&player).len()), (24.0, 0));
}

/// Worn, wings glide as an elytra does, and stop before they break.
#[test]
fn what_glides_lets_its_player_glide() {
    let (_t, player) = server("wear_glide");
    player.set_on_ground(false);
    tick(&player);
    assert!(!player.can_glide());
    put(&player, "charm", 0, item("wings"));
    tick(&player);
    assert!(player.can_glide() && player.try_to_start_fall_flying());
    player.set_on_ground(true);
    assert!(!player.can_glide(), "not from the ground");
    player.set_on_ground(false);
    for left in [2, 1, 0] {
        player.damage_random_glider();
        tick(&player);
        assert_eq!(player.can_glide(), left > 0, "{left}");
    }
    player.damage_random_glider();
    assert_eq!(in_slot(&player, "charm", 0), "wings", "they don't break");
}

/// Bug K4: no hearts lost, and none won, at a join, a respawn and the way back from the End.
#[test]
fn health_stays_what_it_was() {
    let (t, player) = server("wear_health");
    let world = &t.fixture.world;
    put(&player, "ring", 0, item("heart_ring"));
    tick(&player);
    player.set_health(21.0);
    heard(&player);
    // Joining: SteelMC gives effects, then the health.
    let again = t.join(PLAIN + 7001, "Joining");
    put(&again, "ring", 0, item("heart_ring"));
    super::super::attributes::effects_restored(&again, &mut ());
    again.set_health(21.0);
    tick(&again);
    assert_eq!((again.get_max_health(), again.get_health()), (24.0, 21.0));
    assert_eq!(heard(&again), [""; 0], "a join isn't putting it on");
    // From the End, then after a death.
    let back = player.new_respawn_replacement(Arc::clone(world), true, false, true);
    assert_eq!((back.get_max_health(), back.get_health()), (24.0, 21.0));
    world.set_game_rule(&KEEP_INVENTORY, true);
    player.set_health(0.0);
    player.die(&DamageSource::environment(&vanilla_damage_types::GENERIC));
    let back = player.new_respawn_replacement(Arc::clone(world), false, false, true);
    assert_eq!((back.get_max_health(), back.get_health()), (24.0, 24.0));
    tick(&back);
    assert_eq!(heard(&back), [""; 0]);
}

/// Bug K1's other half: at death the hooks run once, and what stays works for who respawns.
#[test]
fn death_takes_off_what_drops() {
    let (t, player) = server("wear_death");
    put(&player, "ring", 0, item("heart_ring"));
    put(&player, "ring", 1, item("sight_ring"));
    tick(&player);
    assert!(player.has_mob_effect(vanilla_mob_effects::SPEED));
    heard(&player);
    player.set_health(0.0);
    player.die(&DamageSource::environment(&vanilla_damage_types::GENERIC));
    assert_eq!(heard(&player), ["off heart_ring ring 0"]);
    assert_eq!(player.get_max_health(), 20.0);
    let died = EntityView::player(&player);
    assert!(died.wears("weld_test_wear:heart_ring") && died.worn_all().len() == 2, "on_entity_death still sees it");
    let back = player.new_respawn_replacement(Arc::clone(&t.fixture.world), false, false, true);
    tick(&back);
    assert_eq!((in_slot(&back, "ring", 0), back.has_mob_effect(vanilla_mob_effects::SPEED)), ("air".to_owned(), true));
    assert!(!EntityView::player(&back).wears("weld_test_wear:heart_ring"));
}

/// Bug K5: a worn thing's effect beside a potion's, milk, and an end.
#[test]
fn effects_leave_potions_alone() {
    let (_t, player) = server("wear_effects");
    let speed = vanilla_mob_effects::SPEED;
    let has = || player.mob_effect(speed).map(|e| (e.amplifier(), e.duration()));
    let potion = |ticks, level| player.add_mob_effect(MobEffectInstance::with_duration(speed, ticks, level));
    let ticks = |n: u32| (0..n).for_each(|_| tick(&player));
    put(&player, "ring", 0, item("sight_ring"));
    ticks(1);
    assert_eq!(has(), Some((1, LASTS)));
    assert!(player.mob_effect(speed).is_some_and(|e| !e.is_visible()), "no sparks");
    // Milk, and it's back within a second.
    player.remove_mob_effect(speed);
    ticks(LOOK);
    assert_eq!(has(), Some((1, LASTS)));
    // A weaker, longer potion below it is back when the ring is off.
    potion(6000, 0);
    ticks(LOOK);
    assert_eq!(has(), Some((1, LASTS)));
    put(&player, "ring", 0, ItemStack::empty());
    ticks(1);
    assert_eq!(has(), Some((0, 6000)));
    // The same the other way round: the potion first.
    put(&player, "ring", 0, item("sight_ring"));
    ticks(1);
    assert_eq!(has(), Some((1, LASTS)));
    put(&player, "ring", 0, ItemStack::empty());
    ticks(1);
    assert_eq!(has(), Some((0, 6000)));
    player.remove_mob_effect(speed);
    // A stronger one, an endless one, and a longer one of the same level stay as they are.
    for (left, level) in [(100, 4), (-1, 1), (5000, 1)] {
        potion(left, level);
        put(&player, "ring", 0, item("sight_ring"));
        ticks(LOOK + 1);
        assert_eq!(has(), Some((level, left)));
        put(&player, "ring", 0, ItemStack::empty());
        ticks(1);
        assert_eq!(has(), Some((level, left)), "taken off");
        player.remove_mob_effect(speed);
    }
    // Two of them: the higher level, once; without it, the lower one.
    put(&player, "ring", 0, item("slow_ring"));
    put(&player, "ring", 1, item("sight_ring"));
    ticks(1);
    assert_eq!(has(), Some((1, LASTS)));
    put(&player, "ring", 1, ItemStack::empty());
    ticks(1);
    assert_eq!(has(), Some((0, LASTS)));
}

/// Values and wear of what's worn (bug K9), and `on_tick` until it breaks.
#[test]
fn a_worn_item_counts_and_wears_out() {
    let (_t, player) = server("wear_clock");
    put(&player, "charm", 0, item("clock"));
    for _ in 0..12 {
        tick(&player);
    }
    assert_eq!(heard(&player), ["tick1 clock charm 0", "tick2 clock charm 0", "tick3 clock charm 0"]);
    assert_eq!(in_slot(&player, "charm", 0), "air", "it broke");
}

#[test]
fn a_right_click_puts_it_on_and_swaps_when_full() {
    let (_t, player) = server("wear_click");
    in_hand(&player, item("heart_ring").copy_with_count(2));
    assert!(right_click(&player) && right_click(&player));
    assert_eq!((in_slot(&player, "ring", 0), in_slot(&player, "ring", 1), hand(&player).0), ("heart_ring".into(), "heart_ring".into(), "air".into()));
    // Every other ring slot full too, whatever the tests' mods asked for.
    for n in 2..u32::try_from(slots().defs.iter().find(|d| d.name == "ring").unwrap().count).unwrap() {
        put(&player, "ring", n, item("slow_ring"));
    }
    in_hand(&player, item("slow_ring"));
    assert!(right_click(&player));
    assert_eq!((in_slot(&player, "ring", 0), hand(&player)), ("slow_ring".into(), ("heart_ring".into(), 1)));
    // A bound one stays; the next goes instead. With more in the hand, the old one goes to the inventory.
    put(&player, "ring", 0, enchanted_item(item("heart_ring").item, Identifier::vanilla_static("binding_curse"), 1));
    in_hand(&player, item("sight_ring").copy_with_count(3));
    assert!(right_click(&player));
    assert_eq!((in_slot(&player, "ring", 0), in_slot(&player, "ring", 1), hand(&player)), ("heart_ring".into(), "sight_ring".into(), ("sight_ring".into(), 2)));
    assert!(player.inventory.lock().items().iter().any(|s| s.item.key.path == "heart_ring"));
    // Not what other mods' things do, nor for a spectator.
    in_hand(&player, ItemStack::new(&steel_registry::vanilla_items::STICK));
    assert!(!right_click(&player));
    player.set_game_mode(GameType::Spectator);
    in_hand(&player, item("slow_ring"));
    assert!(!right_click(&player));
}

#[test]
fn only_one_and_can_wear_are_asked() {
    let (_t, player) = server("wear_rules");
    in_hand(&player, item("only_ring").copy_with_count(2));
    assert!(right_click(&player));
    hook(&player, |p| p.wear_held(super::super::hooks::Hand::Main, "ring"));
    assert_eq!((in_slot(&player, "ring", 0), in_slot(&player, "ring", 1), hand(&player).1), ("only_ring".into(), "air".into(), 1));
    in_hand(&player, item("proud_ring"));
    player.set_health(10.0);
    assert!(!right_click(&player));
    player.set_health(20.0);
    assert!(right_click(&player));
}

/// What mods ask and do, from a hook.
#[test]
fn mods_see_and_move_what_is_worn() {
    let (_t, player) = server("wear_mods");
    let changed = Arc::new(Mutex::new(Vec::new()));
    let events = {
        let changed = Arc::clone(&changed);
        let mut events = Events::default();
        events.worn_changed.push((ModRef::of("weld_test_wear"), Hook::Native(Arc::new(move |ctx: &WornContext<'_>| {
            lock(&changed).push((ctx.is_on(), ctx.item().item()));
            // Bug K13: seen at the next tick, not now.
            if ctx.is_on() {
                ctx.player().take_off("ring", ctx.number());
            }
        }))));
        set_test_events(events)
    };
    tick(&player);
    hook(&player, |p| p.wear_new("ring", Item::new("weld_test_wear:heart_ring")));
    assert_eq!(EntityView::player(&player).worn("ring").iter().map(|w| (w.slot.clone(), w.number, w.item.item())).collect::<Vec<_>>(), [(
        "ring".to_owned(),
        0,
        "weld_test_wear:heart_ring".to_owned()
    )]);
    tick(&player);
    assert_eq!(lock(&changed).len(), 1);
    assert_eq!(in_slot(&player, "ring", 0), "air");
    tick(&player);
    tick(&player);
    assert_eq!(*lock(&changed), [(true, "weld_test_wear:heart_ring".to_owned()), (false, "weld_test_wear:heart_ring".to_owned())]);
    assert!(player.inventory.lock().items().iter().any(|s| s.item.key.path == "heart_ring"), "back in the inventory");
    drop(events);

    // A slot that isn't there, one that's full, one of the wrong kind: into the inventory; gone when destroyed.
    let count = |name: &str| player.inventory.lock().items().iter().filter(|s| s.item.key.path == name).map(ItemStack::count).sum::<i32>();
    hook(&player, |p| {
        p.wear_new("charm", Item::new("weld_test_wear:slow_ring"));
        p.wear_new("ring", Item::new("weld_test_wear:sight_ring").count(3));
        p.take_off("ring", 99);
        p.take_off("nothing", 0);
    });
    assert_eq!((count("slow_ring"), count("sight_ring"), in_slot(&player, "ring", 0)), (1, 2, "sight_ring".to_owned()));
    hook(&player, |p| p.remove_worn("ring", 0));
    assert_eq!((count("sight_ring"), in_slot(&player, "ring", 0)), (2, "air".to_owned()));
}

#[test]
fn mistakes_name_the_item_and_slot() {
    crate::bootstrap::init_globals();
    let wrong = |how: fn(WornBuilder) -> WornBuilder| {
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.owner = "gems";
        reg.item("x").copy_of("minecraft:stick").extra_slot("ring", how).register();
        super::super::worn::apply(&mut reg);
        reg.errors.join("\n")
    };
    assert!(wrong(|w| w.modifier("minecraft:max_helth", Change::Add, 1.0)).contains("item \"gems:x\": extra_slot(\"ring\"): modifier: \"minecraft:max_helth\" is not an attribute; did you mean"));
    assert!(wrong(|w| w.modifier("minecraft:luck", Change::Add, f64::NAN)).contains("isn't a number"));
    assert!(wrong(|w| w.effect("minecraft:sped", 1)).contains("did you mean \"minecraft:speed\"?"));
    assert!(wrong(|w| w.effect("minecraft:instant_health", 1)).contains("works at once"));
    assert!(wrong(|w| w.effect("minecraft:speed", 0)).contains("a level of 1 to 256"));
    assert!(wrong(|w| w.on_tick(0, |_| {})).contains("1 to 72000"));
}

/// hello_wasm's band, whose hooks and rules say the same as a woven mod's.
#[test]
fn a_package_hears_the_same() {
    use crate::mods::weld_api::package::tests::{load_test_package, one_at_a_time};

    let _serial = one_at_a_time();
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    if !load_test_package(&mut reg) {
        return;
    }
    super::super::worn::apply(&mut reg);
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let made = &reg.out.slots;
    assert_eq!((made.defs[0].name.as_str(), made.defs[0].display.as_str(), made.defs[0].count), ("hello_wasm:pouch", "Pouch", 2));
    assert_eq!(made.defs[0].icon.as_ref().unwrap().to_string(), "hello_wasm:gui/pouch");
    let (_, def) = made.wearable().next().expect("the band");
    assert!(def.spec.only_one && def.spec.keeps && def.modifiers.len() == 1 && def.effects[0].1 == 1);
    assert_eq!(def.hooks.every.as_ref().unwrap().0, 5);

    let (_t, player) = server("wear_package");
    let world = player.get_world();
    crate::mods::weld_api::saved::test_world(&world);
    let place = slots().place("ring", 1).unwrap();
    let context = |stack: ItemStack, on| {
        let view = EntityView::player(&player);
        let item = Held::worn(stack, &player, place);
        WornContext { player: &player, view, world: &world, owner: "hello_wasm", place, item, on }
    };
    let call = |hook: &Hook<Arc<WornHook>>, stack, on| crate::mods::weld_api::events::after(def.owner, "test", hook, &context(stack, on), super::super::package::call_worn);
    let count = |name: &str| player.inventory.lock().items().iter().filter(|s| s.item.key.path == name).map(ItemStack::count).sum::<i32>();
    // The world's registry doesn't know the package's items: a woven one stands in where they're looked at.
    let clock = item("clock");
    call(def.hooks.put_on.as_ref().unwrap(), clock.clone(), true);
    call(def.hooks.taken_off.as_ref().unwrap(), clock.clone(), false);
    assert_eq!((count("apple"), count("bread"), count("dirt")), (0, 1, 0), "a clock is no band");
    put(&player, "ring", 1, clock.clone());
    call(&def.hooks.every.as_ref().unwrap().1, clock.clone(), true);
    let now = store(&player).at(place);
    assert_eq!(now.get_damage_value(), 2);
    assert!(super::super::values::of(&now, "hello_wasm:charge").is_some());
    let Some(Hook::Wasm(n)) = &def.hooks.can_wear else { panic!("a package's") };
    let may = || def.owner.enter("can_wear", Limits::from_settings(), |live| crate::mods::weld_api::package::call_can_wear(live, *n, &context(clock.clone(), false)));
    assert_eq!(may(), Some(true));
    player.set_health(5.0);
    assert_eq!(may(), Some(false));
    let (owner, hook) = reg.events.worn_changed.last().expect("its on_worn_changed");
    assert_eq!(owner.id(), "hello_wasm");
    call(hook, now, true);
    assert_eq!((count("cookie"), in_slot(&player, "ring", 1)), (2, "air".to_owned()));
    assert!(!def.owner.is_off());
}

/// The budgets of step9k.md §8, in the optimised build: `--include-ignored worn_timing --nocapture --test-threads=1`.
#[test]
#[ignore = "a measurement"]
fn worn_timing() {
    let (_t, player) = server("wear_timing");
    let time = |what: &str, n: u32, f: &dyn Fn()| {
        let start = std::time::Instant::now();
        (0..n).for_each(|_| f());
        println!("{what}: {:.0} ns", start.elapsed().as_nanos() as f64 / f64::from(n));
    };
    tick(&player);
    time("nothing worn, a tick", 1_000_000, &|| tick(&player));
    let rings = u32::try_from(slots().defs.iter().find(|d| d.name == "ring").unwrap().count).unwrap();
    (0..rings).for_each(|n| put(&player, "ring", n, item("heart_ring")));
    tick(&player);
    time(&format!("{rings} rings, a tick"), 1_000_000, &|| tick(&player));
    time(&format!("{rings} rings, worked out anew"), 10_000, &|| {
        store(&player).touched.store(true, Ordering::Release);
        tick(&player);
    });
}
