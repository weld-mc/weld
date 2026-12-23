//! Tests for effects and potions (step9g.md, 9g-4; bugs G4, G5, G15 and G16).

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::sync::{Arc, Mutex, PoisonError};

use glam::DVec3;
use simdnbt::owned::NbtCompound;
use steel_registry::data_components::vanilla_components::POTION_CONTENTS;
use steel_registry::mob_effect::MobEffectRef;
use steel_registry::{REGISTRY, Registry, RegistryExt as _, vanilla_entities};
use steel_utils::ChunkPos;

use super::Registrar;
use super::attributes::Change;
use super::bundle::{Patches, content_json};
use super::effects::{self, EffectContext};
use super::entities::EffectLeft;
use super::events_ii::EntityView;
use super::hooks::ModRef;
use super::writes;
use crate::entity::entities::PigEntity;
use crate::entity::{LivingEntity, LivingEntityRef, SharedEntity, MobEffectInstance, next_entity_id};
use crate::player::Player;
use crate::player::player_data::PersistentPlayerData;
use crate::test_support::{TestPlayerBuilder, TestWorld, fresh_test_world, insert_ready_full_chunk};

/// What the test effects' hooks were told, by entity.
static NOTES: Mutex<BTreeMap<String, Vec<String>>> = Mutex::new(BTreeMap::new());

fn note(what: &'static str) -> impl Fn(&EffectContext<'_>) + Send + Sync + 'static {
    move |ctx| {
        let line = format!("{what} {} {}", ctx.level(), ctx.ticks_left());
        NOTES.lock().unwrap_or_else(PoisonError::into_inner).entry(ctx.entity().uuid()).or_default().push(line);
    }
}

/// What was noted for an entity since the last time.
fn notes(entity: &dyn LivingEntity) -> Vec<String> {
    NOTES.lock().unwrap_or_else(PoisonError::into_inner).remove(&entity.uuid().to_string()).unwrap_or_default()
}

/// For the tests: `seen` tells of each call, `once` ends itself at its first, `zap` hurts at once, `looped` gives itself
/// again forever; and a potion of two.
pub(super) fn register_test_effects(reg: &mut Registrar<'_>) {
    reg.owner = "weld_test";
    let seen = reg
        .effect("seen")
        .harmful()
        .color(0x12_34_56)
        .changes("weld_test:weight", Change::Add, 2.0)
        .changes("minecraft:max_health", Change::Add, 4.0)
        .on_start(note("start"))
        .every(5, note("every"))
        .on_end(note("end"))
        .register();
    reg.migrate_rename("old_seen", seen);
    let ended = note("ended");
    let _ = reg.effect("once").every(1, |ctx| ctx.end()).on_end(ended).register();
    let zapped = note("zap");
    let zap = reg
        .effect("zap")
        .instant(move |ctx| {
            zapped(ctx);
            ctx.entity().hurt("minecraft:magic", ctx.level() as f32);
        })
        .register();
    let looped = note("looped");
    let _ = reg
        .effect("looped")
        .instant(move |ctx| {
            looped(ctx);
            ctx.entity().give_effect("weld_test:looped", 1, 1);
        })
        .register();
    let brew = reg.potion("brew").effect(seen, 200, 2).effect(zap, 600, 1).name("Old Socks").register();
    reg.migrate_rename("old_brew", brew);
}

fn effect(name: &str) -> MobEffectRef {
    REGISTRY.mob_effects.by_key(&name.parse().unwrap()).unwrap()
}

fn seen(ticks: i32, level: i32) -> MobEffectInstance {
    MobEffectInstance::with_duration(effect("weld_test:seen"), ticks, level - 1)
}

fn new_pig(fixture: &TestWorld) -> Arc<PigEntity> {
    Arc::new(PigEntity::new(&vanilla_entities::PIG, next_entity_id(), DVec3::new(0.5, 64.0, 0.5), Arc::downgrade(&fixture.world)))
}

pub(super) fn pig(name: &'static str) -> (TestWorld, Arc<PigEntity>) {
    crate::bootstrap::init_globals();
    let fixture = fresh_test_world(name);
    insert_ready_full_chunk(&fixture.world, ChunkPos::new(0, 0));
    let pig = new_pig(&fixture);
    fixture.world.try_add_entity(Arc::<PigEntity>::clone(&pig)).expect("the pig joins the loaded chunk");
    (fixture, pig)
}

fn ticks(entity: &dyn LivingEntity, n: u32) {
    for _ in 0..n {
        entity.tick_mob_effects();
    }
}

/// A living entity's own data, saved and read by another.
fn save(entity: &dyn LivingEntity) -> NbtCompound {
    let mut nbt = NbtCompound::new();
    entity.save_persistent_living_data(&mut nbt);
    nbt
}

fn load(entity: &dyn LivingEntity, nbt: &NbtCompound) {
    let mut bytes = Vec::new();
    nbt.write(&mut bytes);
    let borrowed = simdnbt::borrow::read_compound(&mut Cursor::new(bytes.as_slice())).unwrap();
    entity.load_persistent_living_data((&borrowed).into());
}

fn weight(entity: &dyn LivingEntity) -> f64 {
    let weight = REGISTRY.attributes.by_key(&"weld_test:weight".parse().unwrap()).unwrap();
    entity.attributes().lock().required_value(weight)
}

/// Bug G5, by time; and its attribute changes, per level.
#[test]
fn an_effect_starts_runs_and_ends() {
    let (_fixture, pig) = pig("effects_time");
    let pig = pig.as_ref();
    ticks(pig, 3);
    pig.add_mob_effect(seen(12, 2));
    assert_eq!((weight(pig), pig.get_max_health()), (11.0, 18.0), "7 and 2 a level; 10 and 4");
    ticks(pig, 1);
    assert_eq!(notes(pig), ["start 2 12"]);
    ticks(pig, 5);
    assert_eq!(notes(pig), ["every 2 7"], "five ticks after its start");
    ticks(pig, 6);
    assert_eq!(notes(pig), ["every 2 2"]);
    assert!(!pig.has_mob_effect(effect("weld_test:seen")));
    ticks(pig, 10);
    assert_eq!(notes(pig), ["end 2 0"]);
    assert_eq!((weight(pig), pig.get_max_health()), (7.0, 10.0));
}

/// Bug G5, the other ways: given again, stronger and weaker, cleared, cleared and given again, death.
#[test]
fn an_effect_ends_once_however_it_ends() {
    let (_fixture, pig) = pig("effects_ends");
    let pig = pig.as_ref();
    pig.add_mob_effect(seen(-1, 1));
    ticks(pig, 1);
    pig.add_mob_effect(seen(400, 1)); // a weaker offer changes nothing
    pig.remove_mob_effect(effect("weld_test:seen"));
    pig.add_mob_effect(seen(100, 1));
    ticks(pig, 1);
    assert_eq!(notes(pig), ["start 1 -1"], "cleared and given again in one tick is neither an end nor a start");
    pig.add_mob_effect(seen(3, 3)); // a stronger one over it, which comes back after
    assert_eq!(weight(pig), 13.0);
    ticks(pig, 5);
    assert_eq!(notes(pig).len(), 1, "one `every`, no start or end");
    assert_eq!((weight(pig), pig.mob_effect(effect("weld_test:seen")).unwrap().amplifier()), (9.0, 0));
    pig.remove_all_mob_effect(); // milk
    ticks(pig, 2);
    assert_eq!(notes(pig), ["end 1 0"]);
    // Dead: it ends, and nothing more while they lie there.
    pig.add_mob_effect(seen(100, 2));
    ticks(pig, 1);
    assert_eq!(notes(pig), ["start 2 100"]);
    pig.set_health(0.0);
    ticks(pig, 12);
    assert_eq!(notes(pig), ["end 2 0"]);
}

/// Bug G4: hooks change effects and hurt, also from inside other mods' queued changes.
#[test]
fn hooks_end_effects_and_work_at_once() {
    let (_fixture, pig) = pig("effects_hooks");
    let pig = pig.as_ref();
    let hook = |f: &dyn Fn(&EntityView<'_>)| {
        writes::open(100);
        f(&EntityView::of(pig));
        writes::close().expect("few changes").apply(ModRef::of("example_gems"));
    };
    hook(&|e| e.give_effect("weld_test:once", -1, 1));
    ticks(pig, 4);
    assert_eq!(notes(pig), ["ended 1 0"], "it ended itself");
    // At once, with the mod's `give_effect` and a potion; the hook's damage lands.
    hook(&|e| e.give_effect("weld_test:zap", 100, 3));
    assert_eq!((notes(pig).as_slice(), pig.get_health()), (["zap 3 0".to_owned()].as_slice(), 7.0));
    assert!(!pig.has_mob_effect(effect("weld_test:zap")), "it doesn't last");
    hook(&|e| e.give_effect("minecraft:instant_health", 100, 1));
    assert_eq!(pig.get_health(), 10.0, "vanilla's too, once");
    // Forever: stopped by the limit on hooks that call each other.
    hook(&|e| e.give_effect("weld_test:looped", 1, 1));
    let times = notes(pig).len();
    assert!((2..=writes::MAX_NESTING + 2).contains(&times), "{times} times");
}

/// Bug G15: loading isn't a start; its changes are given again, and those of one that's gone go. A renamed one goes on
/// (bug G16).
#[test]
fn a_loaded_effect_goes_on() {
    let (fixture, pig) = pig("effects_load");
    pig.add_mob_effect(seen(100, 2));
    ticks(pig.as_ref(), 1);
    notes(pig.as_ref());
    let saved = save(pig.as_ref());
    let text = format!("{saved:?}");
    assert!(text.contains("weld:weld_test/effect/seen"), "{text}");

    let loaded = |change: &dyn Fn(&mut Vec<u8>)| {
        let mut bytes = Vec::new();
        saved.write(&mut bytes);
        change(&mut bytes);
        let nbt = simdnbt::owned::read_compound(&mut Cursor::new(bytes.as_slice())).unwrap();
        let pig = new_pig(&fixture);
        load(pig.as_ref(), &nbt);
        pig
    };
    let same = loaded(&|_| {});
    assert_eq!((weight(same.as_ref()), same.get_max_health()), (11.0, 18.0));
    ticks(same.as_ref(), 5);
    assert_eq!(notes(same.as_ref()), ["every 2 95"], "no start");
    same.remove_mob_effect(effect("weld_test:seen"));
    ticks(same.as_ref(), 1);
    assert_eq!(notes(same.as_ref()), ["end 2 0"]);
    assert_eq!((weight(same.as_ref()), same.get_max_health()), (7.0, 10.0), "nothing is left");

    // The same length, so the bytes stay right: an effect no mod has now.
    let replace = |from: &'static str, to: &'static str| {
        assert_eq!(from.len(), to.len());
        move |bytes: &mut Vec<u8>| {
            while let Some(at) = bytes.windows(from.len()).position(|w| w == from.as_bytes()) {
                bytes[at..at + to.len()].copy_from_slice(to.as_bytes());
            }
        }
    };
    let gone = loaded(&replace("weld_test:seen", "weld_test:gone"));
    assert_eq!((gone.active_mob_effects().len(), weight(gone.as_ref()), gone.get_max_health()), (0, 7.0, 10.0));
    ticks(gone.as_ref(), 3);
    assert_eq!(notes(gone.as_ref()), [""; 0]);

    // Under its old name.
    let old = new_pig(&fixture);
    let renamed: MobEffectInstance = {
        let mut nbt = NbtCompound::new();
        let mut one = NbtCompound::new();
        one.insert("id", "weld_test:old_seen");
        one.insert("duration", 50);
        nbt.insert("active_effects", simdnbt::owned::NbtList::Compound(vec![one]));
        load(old.as_ref(), &nbt);
        old.mob_effect(effect("weld_test:seen")).expect("found by its old name")
    };
    assert_eq!((renamed.duration(), weight(old.as_ref())), (50, 9.0));

    // Dead when it was saved: it ended then, so nothing now.
    pig.set_health(0.0);
    ticks(pig.as_ref(), 1);
    assert_eq!(notes(pig.as_ref()), ["end 2 0"]);
    let dead = new_pig(&fixture);
    load(dead.as_ref(), &save(pig.as_ref()));
    ticks(dead.as_ref(), 3);
    assert_eq!(notes(dead.as_ref()), [""; 0]);
}

/// Bug G5 for players: joining again, the End's portal, and a respawn before the next tick.
#[test]
fn a_players_effects_go_on_or_end() {
    crate::bootstrap::init_globals();
    let fixture = fresh_test_world("effects_player");
    let player = |id| TestPlayerBuilder::new(Arc::clone(&fixture.world), "Dizzy", id).uuid(uuid::Uuid::from_u128(4401)).build();
    let before = player(4401);
    super::entities::ask_now(before.as_ref(), "minecraft:max_health", "hearts", 2.0);
    before.add_mob_effect(seen(100, 1));
    ticks(before.as_ref(), 1);
    assert_eq!((notes(before.as_ref()).as_slice(), before.get_max_health()), (["start 1 100".to_owned()].as_slice(), 26.0));
    let saved = PersistentPlayerData::from_player(&before);

    let after = player(4402);
    saved.apply_to_player_without_location(&after);
    saved.apply_to_player_without_location(&after); // admission does it twice
    assert_eq!((weight(after.as_ref()), after.get_max_health()), (4.0, 26.0), "the mod's own change beside the effect's");
    ticks(after.as_ref(), 5);
    assert_eq!(notes(after.as_ref()), ["every 1 95"], "joining isn't a start");

    let respawn = |old: &Arc<Player>, all| old.new_respawn_replacement(Arc::clone(&fixture.world), all, all, true);
    let back = respawn(&after, true);
    assert_eq!((weight(back.as_ref()), back.get_max_health()), (4.0, 26.0));
    ticks(back.as_ref(), 5);
    assert_eq!(notes(back.as_ref()), ["every 1 90"], "through the End's portal it goes on");

    back.set_health(0.0);
    let alive = respawn(&back, false);
    assert_eq!(notes(alive.as_ref()), ["end 1 0"], "at once, before a tick saw the death");
    ticks(alive.as_ref(), 5);
    assert_eq!((notes(alive.as_ref()).len(), weight(alive.as_ref()), alive.get_max_health()), (0, 2.0, 22.0));
}

#[test]
fn a_potion_gives_its_effects_and_items_name_it() {
    let (fixture, pig) = pig("effects_potion");
    let brew = effects::ModPotion("weld_test:brew");
    let stacks = super::hooks::stacks("weld_test", vec![(brew.bottle(), 3), (brew.arrow(), 1), ("minecraft:stone[nonsense".to_owned(), 1)]);
    assert_eq!(stacks.iter().map(|s| (s.item.key.path.to_string(), s.count())).collect::<Vec<_>>(), [("potion".to_owned(), 3), ("tipped_arrow".to_owned(), 1)]);
    let contents = stacks[0].get(POTION_CONTENTS).expect("it has a potion");
    assert_eq!(contents.potion().map(|p| p.value().key.to_string()).as_deref(), Some("weld_test:brew"));
    let shared: SharedEntity = Arc::<PigEntity>::clone(&pig);
    let user = LivingEntityRef::new(&shared).expect("a pig lives");
    crate::entity::potion_contents::apply_potion_contents(contents, &fixture.world, user, 1.0);
    let view = EntityView::of(pig.as_ref());
    assert_eq!(view.effect("weld_test:seen"), Some(EffectLeft { level: 2, ticks: 200 }));
    assert_eq!(notes(pig.as_ref()), ["zap 1 0"]);
    ticks(pig.as_ref(), 1);
    assert_eq!(notes(pig.as_ref()), ["start 2 200"]);
}

#[test]
fn effects_reach_the_bundle_and_mistakes_are_reported() {
    let mut registry = Registry::new_vanilla();
    let (vanilla_effects, vanilla_potions) = (registry.mob_effects.len(), registry.potions.len());
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "gems";
    let swirl = reg.particle("swirl").register();
    let sight = reg.effect("ruby_sight").beneficial().color(0xFF_E0_11_5F).particle(swirl).changes("minecraft:luck", Change::Add, 1.0).register();
    let _ = reg.effect("deep/zap").name("Zap").instant(|_| {}).register();
    let _ = reg.potion("long_sight").effect(sight, 3600, 2).effect("gems:deep/zap", 40, 1).effect("minecraft:speed", -1, 1).register();
    assert_eq!((sight.name(), reg.errors.as_slice()), ("gems:ruby_sight", [].as_slice() as &[String]));
    let c: serde_json::Value = serde_json::from_str(&content_json(&reg.out, &Patches::new())).unwrap();
    assert_eq!((c["bundle_format"].as_u64(), c["vanilla_effects"].as_u64(), c["vanilla_potions"].as_u64()), (Some(15), Some(vanilla_effects as u64), Some(vanilla_potions as u64)));
    let change = serde_json::json!({ "attribute": "minecraft:luck", "id": "weld:gems/effect/ruby_sight", "how": "add_value", "amount": 1.0 });
    assert_eq!(
        c["effects"],
        serde_json::json!([
            { "id": "gems:ruby_sight", "kind": "beneficial", "color": 0xE0_11_5F, "instant": false, "changes": [change] },
            { "id": "gems:deep/zap", "kind": "neutral", "color": 0xFF_FF_FF, "instant": true, "changes": [] },
        ])
    );
    let gives = serde_json::json!([
        { "effect": "gems:ruby_sight", "ticks": 3600, "level": 2 }, { "effect": "gems:deep/zap", "ticks": 1, "level": 1 }, { "effect": "minecraft:speed", "ticks": -1, "level": 1 },
    ]);
    assert_eq!(c["potions"], serde_json::json!([{ "id": "gems:long_sight", "name": "gems.long_sight", "effects": gives }]));
    let mut files = BTreeMap::new();
    effects::add_files(&reg.out, &mut files);
    let lang: HashMap<String, String> = serde_json::from_slice(&files["assets/gems/lang/en_us.json"]).unwrap();
    let text = |key: &str| lang.get(key).map(String::as_str);
    assert_eq!((text("effect.gems.ruby_sight"), text("effect.gems.deep.zap")), (Some("Ruby Sight"), Some("Zap")));
    assert_eq!(text("item.minecraft.potion.effect.gems.long_sight"), Some("Potion of Long Sight"));
    assert_eq!(text("item.minecraft.tipped_arrow.effect.gems.long_sight"), Some("Arrow of Long Sight"));
    assert_eq!((lang.len(), effects::warnings(&reg.out, &[]).len()), (6, 1), "the instant one needs no picture");
    assert!(effects::warnings(&reg.out, &[("assets/gems/textures/mob_effect/ruby_sight.png", &[])]).is_empty());

    let _ = reg.effect("ruby_sight").register();
    let _ = reg.effect("bad").particle("minecraft:dust").sound("minecraft:block.stone.brake").changes("minecraft:lukc", Change::Add, 1.0).every(0, |_| {}).register();
    let _ = reg.effect("both").instant(|_| {}).on_end(|_| {}).register();
    let _ = reg.potion("empty").register();
    let _ = reg.potion("wrong").effect("minecraft:sped", 1, 1).effect("minecraft:speed", 0, 1).effect("minecraft:speed", 10, 0).register();
    let errors = reg.errors.join("\n");
    for expected in [
        "\"gems:ruby_sight\" is registered twice",
        "\"minecraft:dust\" takes something with it",
        "did you mean \"minecraft:block.stone.break\"?",
        "did you mean \"minecraft:luck\"?",
        "its ticks must be 1 to 72000",
        "\"gems:both\": one that is `.instant` doesn't last",
        "\"gems:empty\": it does nothing",
        "did you mean \"minecraft:speed\"?",
        "needs ticks above 0",
    ] {
        assert!(errors.contains(expected), "missing {expected} in:\n{errors}");
    }
    assert_eq!(reg.errors.len(), 10, "{errors}");
}

/// Example Gems' Ruby Sight: registered, with its potion, in both forms' numbers after vanilla's.
#[test]
fn ruby_sight_is_there() {
    crate::bootstrap::init_globals();
    let sight = effect("example_gems:ruby_sight");
    assert_eq!(sight.attribute_modifiers.iter().map(|m| (&m.attribute.key, m.amount)).collect::<Vec<_>>(), [(&"example_gems:gem_luck".parse().unwrap(), 1.0)]);
    let potion = REGISTRY.potions.by_key(&"example_gems:ruby_sight".parse().unwrap()).unwrap();
    assert_eq!((potion.name, potion.effects.len()), ("example_gems.ruby_sight", 1));
    assert!(std::ptr::eq(potion.effects[0].effect, sight));
}
