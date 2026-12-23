use std::borrow::Cow;
use std::cell::Cell;

use glam::DVec3;
use serde_json::{Value, json};
use steel_registry::Registry;
use steel_registry::{vanilla_blocks, vanilla_damage_types, vanilla_entities, vanilla_items};
use steel_utils::ChunkPos;

use super::super::Registrar;
use super::super::commands::tests::Test;
use super::super::data::DataFile;
use super::super::data::advancements::apply;
use super::super::events::{Events, set_test_events, set_test_loot};
use super::super::hooks::{Hook, ModRef};
use super::*;
use crate::entity::entities::PigEntity;
use crate::entity::next_entity_id;
use crate::player::player_data_storage::PlayerDataStorage;
use crate::test_support::insert_ready_full_chunk;

thread_local! {
    /// A test's own conditions, on its thread.
    pub(super) static LISTENERS: Cell<Option<&'static [Listener]>> = const { Cell::new(None) };
}

fn id(name: &str) -> Identifier {
    name.parse().unwrap()
}

fn read(files: &[(&str, Value)]) -> (Vec<String>, Advancements) {
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.out.mods = vec!["gems"];
    reg.loot_names.1.insert(id("gems:gift"));
    let files: Vec<DataFile> =
        files.iter().map(|(path, json)| DataFile { owner: "gems", path: format!("data/{path}.json"), bytes: Cow::Owned(json.to_string().into_bytes()), lenient: false }).collect();
    apply(&mut reg, &files);
    (std::mem::take(&mut reg.errors), std::mem::take(&mut reg.out.advancements))
}

use super::super::data::advancements::Advancements;

/// Watches these conditions, each for the one of a vanilla advancement (which are there to give).
fn watch(conditions: &[(&str, &str, Value)]) {
    let files: Vec<(String, Value)> = conditions.iter().enumerate().map(|(n, (_, _, c))| (format!("gems/advancement/a{n}"), json!({"criteria": {"it": c}}))).collect();
    let (errors, mut read) = read(&files.iter().map(|(p, v)| (p.as_str(), v.clone())).collect::<Vec<_>>());
    assert!(errors.is_empty(), "{errors:?}");
    for l in &mut read.listeners {
        let n: usize = l.advancement.path.trim_start_matches('a').parse().unwrap();
        (l.advancement, l.criterion) = (id(conditions[n].0), conditions[n].1.to_owned());
        look_up(conditions[n].0, Some(conditions[n].1)).unwrap();
    }
    LISTENERS.set(Some(Vec::leak(read.listeners)));
}

/// A player on a server, which hears of what they complete.
fn player(name: &'static str, n: u128) -> (Test, Arc<Player>) {
    crate::bootstrap::init_globals();
    LISTENERS.set(None);
    let on = Test::new(name, Vec::new(), &[]).unwrap();
    insert_ready_full_chunk(&on.fixture.world, ChunkPos::new(0, 0));
    let player = on.join(n, "Advancer");
    player.try_set_position(DVec3::new(8.5, 65.0, 8.5)).unwrap();
    (on, player)
}

/// A tick, as SteelMC runs it: the jobs, then what changed is sent.
pub(crate) fn ticks(player: &Player, n: usize) {
    for _ in 0..n {
        tick(player);
        player.advancements.lock().flush_dirty(player, true);
    }
}

pub(crate) fn done(player: &Player, name: &str) -> bool {
    is_done(&player.advancements.lock(), &id(name))
}

const ROOT: &str = "minecraft:story/root";
const STONE: &str = "minecraft:story/mine_stone";

#[test]
fn code_gives_takes_and_asks() {
    let (_world, player) = player("advancement_code", 9401);
    let me = || EntityView::player(&player);
    assert!(!me().has_advancement(ROOT));
    me().award(ROOT);
    assert!(!done(&player, ROOT), "at the next tick");
    ticks(&player, 1);
    // The first tick makes the copy and may already do the jobs asked before it.
    ticks(&player, 1);
    assert!(done(&player, ROOT) && me().has_advancement(ROOT));
    me().revoke(ROOT);
    ticks(&player, 1);
    assert!(!done(&player, ROOT) && !me().has_advancement(ROOT));
    me().award_part("minecraft:husbandry/balanced_diet", "apple");
    ticks(&player, 1);
    assert!(!me().has_advancement("minecraft:husbandry/balanced_diet"), "one of many");
    let tree = REGISTRY.advancements.snapshot();
    let idx = tree.get_idx_by_key(&id("minecraft:husbandry/balanced_diet")).unwrap();
    assert!(player.advancements.lock().progress.get_progress(idx).unwrap().criteria()["apple"].is_done());
    // Names that aren't there do nothing, and the log says so.
    assert!(look_up("minecraft:story/rot", None).unwrap_err().contains("minecraft:story/root"));
    assert!(look_up(ROOT, Some("nope")).unwrap_err().contains("crafting_table"));
    assert!(!me().has_advancement("gems:nope"));
    // Asked for in the last tick before leaving: still given.
    me().award(STONE);
    leave(&player);
    assert!(done(&player, STONE));
    assert!(lock(&STATES).as_ref().unwrap().get(&player.gameprofile.id()).is_none());
}

/// Bug: `award` holds the player's advancements while it gives the rewards, which call mods.
#[test]
fn a_mod_may_ask_and_give_while_the_rewards_are_given() {
    let (_world, player) = player("advancement_locked", 9402);
    ticks(&player, 1);
    let (seen, told) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(Vec::new())));
    let mut events = Events::default();
    let (who, s) = (Arc::downgrade(&player), Arc::clone(&seen));
    let handler: super::super::loot_event::LootHandler = Arc::new(move |ev| {
        let Some(player) = who.upgrade().filter(|_| ev.table() == "example_gems:gifts/shrine_finder") else { return };
        assert!(player.advancements.try_lock().is_none(), "this is the moment the test is about");
        let me = EntityView::player(&player);
        s.lock().unwrap().push(me.has_advancement("example_gems:shrine_finder"));
        me.award(ROOT);
    });
    let loot = vec![(ModRef::of("gems"), Hook::Native(handler))];
    let t = Arc::clone(&told);
    events.advancement.push((ModRef::of("gems"), Hook::Native(Arc::new(move |ev| {
        t.lock().unwrap().push((ev.name().to_owned(), ev.player().has_advancement(ev.name())));
        if ev.name() == ROOT {
            ev.player().award(STONE);
        }
        ev.give("minecraft:cookie", 1);
    }))));
    let _events = set_test_events(events);
    let _loot = set_test_loot(loot);
    EntityView::player(&player).award("example_gems:shrine_finder");
    ticks(&player, 6);
    assert_eq!(*seen.lock().unwrap(), [false], "the copy is of the tick before");
    let names: Vec<(String, bool)> = ["example_gems:shrine_finder", ROOT, STONE].into_iter().map(|n| (n.to_owned(), true)).collect();
    assert_eq!(*told.lock().unwrap(), names);
    let count = |name: &str| -> i32 { player.inventory.lock().items().iter().filter(|s| s.item().key.to_string() == name).map(|s| s.count).sum() };
    assert_eq!((count("minecraft:cookie"), count("example_gems:ruby_candy")), (3, 3), "the handler's gifts, and the reward");
    leave(&player);
}

#[test]
fn the_inventory_is_watched() {
    let (_world, player) = player("advancement_inventory", 9403);
    let items = |items: Value| json!({"trigger": "minecraft:inventory_changed", "conditions": {"items": items}});
    watch(&[
        (ROOT, "crafting_table", items(json!([{"items": "minecraft:stick"}]))),
        (STONE, "get_stone", items(json!([{"items": "minecraft:stick"}, {"items": "#minecraft:planks", "count": {"min": 2}}]))),
        ("minecraft:story/smelt_iron", "iron", json!({"trigger": "minecraft:inventory_changed", "conditions": {"slots": {"occupied": {"min": 3}, "full": 1}}})),
        ("minecraft:story/mine_diamond", "diamond", json!({"trigger": "minecraft:inventory_changed", "conditions": {"items": [{"items": "minecraft:stick"}], "player": {"type": "minecraft:entity_properties", "entity": "this", "predicate": {"minecraft:flags": {"is_sneaking": true}}}}})),
    ]);
    ticks(&player, 2);
    let put = |slot: usize, item, count| player.inventory.lock().set_item(slot, ItemStack::with_count(item, count));
    put(10, &vanilla_items::DIRT, 1);
    ticks(&player, 1);
    assert!(!done(&player, ROOT));
    put(11, &vanilla_items::STICK, 1);
    ticks(&player, 1);
    assert!(done(&player, ROOT) && !done(&player, STONE) && !done(&player, "minecraft:story/smelt_iron"));
    put(12, &vanilla_items::OAK_PLANKS, 1);
    ticks(&player, 1);
    assert!(!done(&player, STONE), "one is too few");
    put(12, &vanilla_items::OAK_PLANKS, 64);
    ticks(&player, 1);
    assert!(done(&player, STONE) && done(&player, "minecraft:story/smelt_iron"), "three slots, one of them full");
    assert!(!done(&player, "minecraft:story/mine_diamond"), "not sneaking");
    leave(&player);
}

#[test]
fn places_ticks_blocks_and_deaths_are_watched() {
    let (on, player) = player("advancement_world", 9404);
    let world = &on.fixture.world;
    let at = |place: Value| json!({"type": "minecraft:entity_properties", "entity": "this", "predicate": {"minecraft:location": place}});
    let of = |kind: &str| json!({"type": "minecraft:entity_properties", "entity": "this", "predicate": {"minecraft:entity_type": kind}});
    let biome = world.biome_at(BlockPos::new(8, 65, 8)).unwrap().key.to_string();
    let here = world.key.to_string();
    let names = ["minecraft:story/root", "minecraft:story/mine_stone", "minecraft:story/smelt_iron", "minecraft:story/mine_diamond", "minecraft:nether/root", "minecraft:adventure/root", "minecraft:end/root", "minecraft:husbandry/root"];
    let first = |name: &str| {
        let tree = REGISTRY.advancements.snapshot();
        tree.value_by_idx(tree.get_idx_by_key(&id(name)).unwrap()).criteria_ids().into_iter().next().unwrap().to_owned()
    };
    let parts: Vec<String> = names.iter().map(|n| first(n)).collect();
    let conditions = [
        json!({"trigger": "minecraft:tick"}),
        json!({"trigger": "minecraft:location", "conditions": {"player": at(json!({"biomes": biome, "dimension": here}))}}),
        json!({"trigger": "minecraft:location", "conditions": {"player": at(json!({"dimension": "minecraft:the_moon"}))}}),
        json!({"trigger": "minecraft:placed_block", "conditions": {"location": {"type": "minecraft:all_of", "terms": [
            {"type": "minecraft:match_block", "blocks": "minecraft:oak_log", "state": {"axis": "x"}},
            {"type": "minecraft:match_tool", "predicate": {"items": "minecraft:oak_log"}},
            {"type": "minecraft:location_check", "offsetY": -1, "predicate": {"block": {"blocks": "minecraft:stone"}}}]}}}),
        json!({"trigger": "minecraft:player_killed_entity", "conditions": {"entity": of("minecraft:pig"), "killing_blow": {"tags": [{"id": "minecraft:is_fire", "expected": false}]}}}),
        json!({"trigger": "minecraft:player_killed_entity", "conditions": {"entity": of("minecraft:cow")}}),
        json!({"trigger": "minecraft:entity_killed_player", "conditions": {"entity": of("minecraft:pig")}}),
        json!({"trigger": "minecraft:entity_killed_player", "conditions": {"entity": of("minecraft:cow")}}),
    ];
    watch(&names.iter().zip(&parts).zip(&conditions).map(|((n, p), c)| (*n, p.as_str(), c.clone())).collect::<Vec<_>>());
    ticks(&player, 3);
    assert!(done(&player, names[0]) && !done(&player, names[1]), "the place is looked at once a second");
    ticks(&player, 20);
    assert!(done(&player, names[1]) && !done(&player, names[2]));

    let flags = steel_utils::types::UpdateFlags::UPDATE_ALL;
    let pos = BlockPos::new(4, 66, 4);
    let log = |axis: &str| REGISTRY.blocks.state_id_from_properties(&vanilla_blocks::OAK_LOG.key, &[("axis", axis)]).unwrap();
    world.set_block(pos.offset(0, -1, 0), vanilla_blocks::STONE.default_state(), flags);
    let place = |state| {
        placed(&player, &vanilla_blocks::OAK_LOG.key, pos, state);
        ticks(&player, 1);
    };
    place(log("y"));
    assert!(!done(&player, names[3]));
    {
        // Their inventory is locked while they place.
        let _locked = player.inventory.lock();
        placed(&player, &vanilla_blocks::OAK_LOG.key, pos, log("x"));
    }
    ticks(&player, 1);
    assert!(done(&player, names[3]));

    let pig = Arc::new(PigEntity::new(&vanilla_entities::PIG, next_entity_id(), DVec3::new(6.5, 65.0, 6.5), Arc::downgrade(world)));
    world.try_add_entity(Arc::<PigEntity>::clone(&pig)).unwrap();
    let hit = |by: SharedEntity| DamageSource::direct(&vanilla_damage_types::PLAYER_ATTACK, by);
    assert!(pig.hurt_server(world, &hit(Arc::clone(&player) as SharedEntity), 100.0));
    ticks(&player, 1);
    assert!(done(&player, names[4]) && !done(&player, names[5]));

    let other = Arc::new(PigEntity::new(&vanilla_entities::PIG, next_entity_id(), DVec3::new(7.5, 65.0, 6.5), Arc::downgrade(world)));
    world.try_add_entity(Arc::<PigEntity>::clone(&other)).unwrap();
    player.set_game_mode(steel_utils::types::GameType::Survival);
    player.set_client_loaded(true);
    player.set_health(1.0);
    assert!(player.hurt_server(world, &DamageSource::direct(&vanilla_damage_types::MOB_ATTACK, other as SharedEntity), 100.0));
    assert!(player.is_dead_or_dying());
    tick(&player);
    assert!(done(&player, names[6]) && !done(&player, names[7]), "also while they lie there");
    leave(&player);
}

/// Example Gems' own, and that a building counts only inside one of its pieces.
#[test]
fn the_shrine_is_found_inside_it() {
    use steel_utils::BoundingBox;
    use steel_worldgen::structure::{StructurePiece, StructureStart};
    use steel_registry::structure::TerrainAdjustment;
    let (on, player) = player("advancement_shrine", 9405);
    let shrine = id("example_gems:ruby_shrine");
    let world = &on.fixture.world;
    let inside = BoundingBox::new(glam::IVec3::new(10, 60, 10), glam::IVec3::new(14, 70, 14));
    let piece = StructurePiece::non_jigsaw(id("minecraft:jigsaw"), inside, 0, None);
    let start = StructureStart::new(shrine.clone(), ChunkPos::new(0, 0), vec![piece], TerrainAdjustment::None);
    world
        .chunk_map
        .with_chunk_at_status(ChunkPos::new(0, 0), crate::chunk::status::ChunkStatus::Full, |chunk| {
            chunk.structure_starts_mut().insert(shrine.clone(), start);
            chunk.structure_references_mut().entry(shrine.clone()).or_default().insert(ChunkPos::new(0, 0));
        })
        .unwrap();
    ticks(&player, 25);
    assert!(!done(&player, "example_gems:shrine_finder"), "beside it");
    player.try_set_position(DVec3::new(12.5, 65.0, 12.5)).unwrap();
    ticks(&player, 25);
    assert!(done(&player, "example_gems:shrine_finder"));
    let ruby = REGISTRY.items.by_key(&id("example_gems:ruby")).unwrap();
    player.inventory.lock().set_item(9, ItemStack::new(ruby));
    ticks(&player, 1);
    assert!(done(&player, "example_gems:first_ruby"));
    leave(&player);
}

/// Bug: `/reload` sends the tree and then goes back to vanilla's, so the second one lost the mods'.
#[test]
fn a_second_reload_keeps_the_mods_advancements() {
    crate::bootstrap::init_globals();
    for _ in 0..3 {
        let tree = REGISTRY.advancements.prepare_tree();
        assert!(tree.get_idx_by_key(&id("example_gems:shrine_finder")).is_some());
        REGISTRY.advancements.replace_tree(tree);
        REGISTRY.advancements.reset_to_vanilla();
    }
}

#[test]
fn a_removed_mods_progress_stays_in_the_file() {
    let root = std::env::temp_dir().join(format!("weld-advancements-{}", Uuid::new_v4()));
    let (_world, player) = player("advancement_aside", 9406);
    let who = player.gameprofile.id();
    let run = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    run.block_on(async {
        let storage = PlayerDataStorage::on_disk(root.clone()).await.unwrap();
        let file = root.join("minecraft").join("players").join("advancements").join(format!("{who}.json"));
        EntityView::player(&player).award(ROOT);
        tick(&player);
        ticks(&player, 1);
        storage.save_domain("minecraft", &player).await.unwrap();
        let json = || -> Value { serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap() };
        let mut saved = json();
        assert!(saved["entries"][ROOT].is_object(), "{saved}");
        let gone = saved["entries"][ROOT].clone();
        saved["entries"]["gone:prize"] = gone.clone();
        std::fs::write(&file, saved.to_string()).unwrap();
        let loaded = storage.load_domain("minecraft", who).await.unwrap().unwrap().advancements;
        assert_eq!(loaded.iter().map(|(k, _)| k.to_string()).collect::<Vec<_>>(), [ROOT], "SteelMC isn't told of it");
        storage.save_domain("minecraft", &player).await.unwrap();
        assert_eq!(json()["entries"]["gone:prize"], gone, "but it's still there");
        assert!(json()["entries"][ROOT].is_object());
        // Only `forget` takes it out, after a copy.
        let forgot = super::super::saved::forget(&root, &[], &["gone".to_owned()].into()).unwrap();
        assert_eq!((forgot.files, forgot.entries), (1, 1), "{forgot:?}");
        assert!(json()["entries"].get("gone:prize").is_none() && json()["entries"][ROOT].is_object() && forgot.backup.is_some());
        storage.load_domain("minecraft", who).await.unwrap();
        storage.save_domain("minecraft", &player).await.unwrap();
        assert!(json()["entries"].get("gone:prize").is_none());
    });
    std::fs::remove_dir_all(&root).unwrap();
    leave(&player);
}

/// Every one of vanilla's, read by ours, is what SteelMC's build made of it; its conditions aside.
#[test]
fn vanillas_files_read_as_steelmc_reads_them() {
    crate::bootstrap::init_globals();
    let tree = REGISTRY.advancements.snapshot();
    let (mut read_all, mut watched, mut refused) = (0, 0, std::collections::BTreeMap::<String, usize>::new());
    let vanilla = super::super::data::loot::tests::vanilla("advancement");
    let mut files = Vec::new();
    for (key, json) in &vanilla {
        let mut plain = json.clone();
        for c in plain["criteria"].as_object_mut().unwrap().values_mut() {
            *c = json!({"trigger": "minecraft:impossible"});
        }
        if let Some(rewards) = plain.get_mut("rewards") {
            rewards.as_object_mut().unwrap().remove("recipes");
        }
        files.push((format!("minecraft/advancement/{}", key.path), plain));
    }
    let (errors, ours) = read(&files.iter().map(|(p, v)| (p.as_str(), v.clone())).collect::<Vec<_>>());
    assert!(errors.is_empty(), "{errors:?}");
    for a in &ours.all {
        let theirs = tree.value_by_idx(tree.get_idx_by_key(a.key()).unwrap());
        if theirs.key().namespace != "minecraft" {
            continue;
        }
        // SteelMC's build leaves an icon's components out (a pot's sherds).
        let shown = |a: steel_registry::advancement::registry::AdvancementRef<'_>| {
            a.display().map(|d| format!("{:?} {:?} {} {:?} {:?} {} {} {}", d.title, d.description, format!("{:?}", d.icon).split(", components:").next().unwrap(), d.background, d.frame_type, d.show_toast, d.announce_chat, d.hidden))
        };
        assert_eq!(shown(a), shown(theirs), "{}", a.key());
        assert_eq!((a.parent(), a.rewards().experience, a.send_telemetry_event()), (theirs.parent(), theirs.rewards().experience, theirs.send_telemetry_event()));
        assert_eq!(a.requirements().requirements, theirs.requirements().requirements, "{}", a.key());
        assert!(a.criteria_ids().into_iter().eq(theirs.criteria_ids()));
        read_all += 1;
    }
    assert_eq!(read_all, vanilla.len());
    // And the conditions Weld watches, by trigger.
    let ours = ["tick", "location", "inventory_changed", "placed_block", "player_killed_entity", "entity_killed_player"];
    let mut one_by_one = Vec::new();
    for (key, json) in &vanilla {
        for (name, c) in json["criteria"].as_object().unwrap() {
            if ours.iter().any(|t| c["trigger"] == format!("minecraft:{t}")) {
                one_by_one.push((format!("gems/advancement/{}/{}", key.path, name.replace([':', '#', ' '], "_").to_lowercase()), json!({"criteria": {"it": c}})));
            }
        }
    }
    let total = one_by_one.len();
    let (errors, read) = read(&one_by_one.iter().map(|(p, v)| (p.as_str(), v.clone())).collect::<Vec<_>>());
    watched += read.listeners.len();
    for e in &errors {
        *refused.entry(e.split_once(": ").unwrap().1.split_once(".json: ").map_or(e.clone(), |(_, why)| why.to_owned())).or_default() += 1;
    }
    println!("{watched} of {total} conditions read; refused: {refused:#?}");
    assert_eq!(watched + errors.len(), total);
    assert!(errors.len() < 10, "{errors:#?}");
}

#[test]
fn mistakes_in_files_are_told_together() {
    let ok = json!({"trigger": "minecraft:impossible"});
    let with = |c: Value| json!({"criteria": {"it": c}});
    let shown = json!({"title": "T", "description": {"translate": "d"}, "icon": {"id": "minecraft:stick"}, "background": "minecraft:gui/advancements/backgrounds/stone"});
    let (errors, read) = read(&[
        ("gems/advancement/fine", json!({"display": shown, "criteria": {"a": ok, "b": ok}, "requirements": [["a", "b"]], "rewards": {"experience": 5, "loot": ["gems:gift"]}})),
        ("gems/advancement/child", json!({"parent": "gems:fine", "criteria": {"a": {"trigger": "minecraft:tick"}}})),
        ("minecraft/advancement/story/root", json!({"display": shown, "criteria": {"a": {"trigger": "minecraft:tick"}}})),
        ("minecraft/advancement/story/rot", with(ok.clone())),
        ("gems/advancement/no_parent", json!({"parent": "gems:fin", "criteria": {"a": ok}})),
        ("gems/advancement/loop_a", json!({"parent": "gems:loop_b", "criteria": {"a": ok}})),
        ("gems/advancement/loop_b", json!({"parent": "gems:loop_a", "criteria": {"a": ok}})),
        ("gems/advancement/trigger", with(json!({"trigger": "minecraft:bred_animals"}))),
        ("gems/advancement/field", with(json!({"trigger": "minecraft:tick", "conditions": {"moon": 1}}))),
        ("gems/advancement/tool", with(json!({"trigger": "minecraft:location", "conditions": {"player": {"type": "minecraft:match_tool", "predicate": {}}}}))),
        ("gems/advancement/place", with(json!({"trigger": "minecraft:location", "conditions": {"player": {"type": "minecraft:entity_properties", "entity": "this", "predicate": {"minecraft:location": {"structures": "gems:nope"}}}}}))),
        ("gems/advancement/none", json!({"criteria": {}})),
        ("gems/advancement/wrong", json!({"criteria": {"a": ok}, "requirements": [["b"]]})),
        ("gems/advancement/left", json!({"criteria": {"a": ok, "b": ok}, "requirements": [["b"]]})),
        ("gems/advancement/recipes", json!({"criteria": {"a": ok}, "rewards": {"recipes": ["minecraft:stick"]}})),
        ("gems/advancement/loot", json!({"criteria": {"a": ok}, "rewards": {"loot": ["gems:gif"]}})),
        ("gems/advancement/tab", json!({"criteria": {"a": ok}, "display": {"title": "T", "description": "d", "icon": {"id": "minecraft:stick"}}})),
        ("gems/advancement/icon", json!({"parent": "gems:fine", "criteria": {"a": ok}, "display": {"title": "T", "description": "d", "icon": {"id": "minecraft:stik"}}})),
        ("gems/advancement/title", json!({"parent": "gems:fine", "criteria": {"a": ok}, "display": {"title": 5, "description": "d", "icon": {"id": "minecraft:stick"}}})),
    ]);
    let expected = [
        ("story/rot", "there's no advancement"),
        ("no_parent", "there's no advancement \"gems:fin\""),
        ("loop_a", "circle"),
        ("loop_b", "circle"),
        ("trigger", "criteria.it.trigger: SteelMC doesn't have \"minecraft:bred_animals\" yet"),
        ("field", "criteria.it.conditions.moon: Weld doesn't read"),
        ("tool", "there's no Tool to look at"),
        ("place", "structures: \"gems:nope\" is not a known structure"),
        ("none", "at least one condition"),
        ("wrong", "\"b\" isn't one of the conditions"),
        ("left", "the condition \"a\" isn't in it"),
        ("recipes", "no recipe book"),
        ("loot", "rewards.loot[0]: there's no loot table \"gems:gif\""),
        ("tab", "display.background: missing"),
        ("icon", "display.icon.id: \"minecraft:stik\" is not an item"),
        ("title", "display.title: isn't a text"),
    ];
    for (file, why) in expected {
        assert!(errors.iter().any(|e| e.contains(&format!("/{file}.json: ")) && e.contains(why)), "{file}: {why} not in {errors:#?}");
    }
    assert_eq!(errors.len(), expected.len(), "{errors:#?}");
    assert!(read.all.iter().any(|a| a.key().to_string() == "minecraft:story/root"), "vanilla's may be replaced");
}

/// The budget (step9h.md): 20 advancements under 2 µs per changed slot. Run by itself, on a quiet PC.
#[test]
#[ignore = "a measurement"]
fn inventory_timing() {
    let (_world, player) = player("advancement_timing", 9407);
    let one = json!({"trigger": "minecraft:inventory_changed", "conditions": {"items": [{"items": "minecraft:elytra"}]}});
    let tree = REGISTRY.advancements.snapshot();
    let names: Vec<(String, String)> = tree.advancements().take(20).map(|a| (a.key().to_string(), a.criteria_ids().into_iter().next().unwrap().to_owned())).collect();
    watch(&names.iter().map(|(n, c)| (n.as_str(), c.as_str(), one.clone())).collect::<Vec<_>>());
    ticks(&player, 1);
    for slot in 0..36 {
        player.inventory.lock().set_item(slot, ItemStack::with_count(&vanilla_items::DIRT, 5));
    }
    tick(&player);
    let time = |change: bool| {
        let start = std::time::Instant::now();
        for n in 0..100_000 {
            if change {
                player.inventory.lock().set_item(3, ItemStack::with_count(&vanilla_items::DIRT, 1 + n % 2));
            }
            tick(&player);
        }
        start.elapsed().as_nanos() / 100_000
    };
    println!("a tick with nothing changed: {} ns; with one slot changed: {} ns", time(false), time(true));
    leave(&player);
}
