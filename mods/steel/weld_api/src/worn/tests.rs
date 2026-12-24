//! Extra slots that keep what's worn (step9k.md, bugs K1, K6, K7, K12, K14).

use std::path::PathBuf;

use steel_registry::{Registry, RegistryExt as _};
use steel_utils::{ChunkPos, Downcast as _};

use super::*;
use crate::mods::weld_api::saved::{decode_file, encode_file, forget_player, load_player, save_player_with};
use crate::entity::entities::ItemEntity;
use crate::entity::Entity as _;
use crate::mods::weld_api::commands::tests::{PLAIN, Test};
use crate::test_support::{TestPlayerBuilder, TestWorld, dropped_items, enchanted_item, fresh_test_world, insert_ready_full_chunk};

/// Two rings and a slot of its own; `band` goes in both, `loyal` stays on, and `belted` goes in the belt.
pub(crate) fn register_test_slots(reg: &mut Registrar<'_>) {
    reg.owner = "weld_test_worn";
    reg.extra_slot("ring").count(2).register();
    reg.extra_slot("socket").icon("weld_test_worn:gui/socket").register();
    reg.item("band").copy_of("minecraft:gold_nugget").stack_size(1).extra_slot("ring", |w| w).extra_slot("socket", |w| w).register();
    reg.item("loyal").copy_of("minecraft:gold_nugget").extra_slot("ring", WornBuilder::keeps_on_death).register();
    reg.item("belted").copy_of("minecraft:leather").extra_slot("belt", |w| w).register();
}

fn item(name: &str) -> ItemStack {
    let name = if name.contains(':') { name.to_owned() } else { format!("weld_test_worn:{name}") };
    ItemStack::new(REGISTRY.items.by_key(&name.parse().unwrap()).unwrap_or_else(|| panic!("{name}")))
}

fn names(stacks: &[ItemStack]) -> Vec<String> {
    stacks.iter().filter(|s| !s.is_empty()).map(|s| s.item.key.path.to_string()).collect()
}

fn player(name: &'static str, id: i32) -> (TestWorld, Arc<Player>) {
    crate::bootstrap::init_globals();
    let fixture = fresh_test_world(name);
    insert_ready_full_chunk(&fixture.world, ChunkPos::new(0, 0));
    let player = TestPlayerBuilder::new(Arc::clone(&fixture.world), "Wearer", id).build();
    player.set_game_mode(GameType::Survival);
    fixture.world.players.insert(Arc::clone(&player));
    (fixture, player)
}

fn wear(player: &Player, slot: &str, n: u32, stack: ItemStack) {
    let place = slots().place(slot, n).expect("there's such a slot");
    store(player).items.lock().items_mut()[place] = stack;
}

fn wears(player: &Player) -> Vec<String> {
    names(&store(player).worn())
}

fn block_on<F: Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
}

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("weld-worn-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    dir
}

#[test]
fn the_slots_are_what_the_mods_asked_for() {
    crate::bootstrap::init_globals();
    let made = slots();
    let ring = made.defs.iter().position(|d| d.name == "ring").unwrap();
    let socket = made.defs.iter().find(|d| d.name == "weld_test_worn:socket").unwrap();
    assert!(made.defs[ring].count >= 2);
    assert_eq!((socket.display.as_str(), socket.tag.to_string()), ("Socket", "weld_test_worn:worn/socket".to_owned()));
    assert!(made.defs.iter().position(|d| d.name == "belt") < Some(ring), "the agreed order");
    let place = |name: &str| made.place(name, 0).unwrap();
    assert!(made.accepts(place("ring"), &item("band")) && made.accepts(place("weld_test_worn:socket"), &item("band")));
    assert!(!made.accepts(place("belt"), &item("band")) && !made.accepts(place("ring"), &item("minecraft:stone")));
    assert!(!made.accepts(made.len(), &item("band")));
    assert_eq!(made.place("ring", 8), None);
}

fn mistakes(register: impl FnOnce(&mut Registrar<'_>)) -> (Vec<String>, Vec<(String, usize)>) {
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "gems";
    register(&mut reg);
    apply(&mut reg);
    (std::mem::take(&mut reg.errors), reg.out.slots.defs.iter().map(|d| (d.name.clone(), d.count)).collect())
}

#[test]
fn mistakes_name_the_slot() {
    crate::bootstrap::init_globals();
    let worn = |slot: &'static str| move |reg: &mut Registrar<'_>| {
        reg.item("x").copy_of("minecraft:stick").extra_slot(slot, |w| w).register();
    };
    assert!(mistakes(worn("rings")).0[0].contains("did you mean \"ring\"?"), "{:?}", mistakes(worn("rings")).0);
    assert!(mistakes(worn("other:socket")).0[0].contains("there's no extra slot \"other:socket\""));
    assert_eq!(mistakes(worn("charm")), (vec![], vec![("charm".to_owned(), 1)]));
    assert!(mistakes(|reg| reg.extra_slot("ring").count(9).register()).0[0].contains("count(9) must be 1 to 8"));
    assert!(mistakes(|reg| reg.extra_slot("ring").name("Mine").register()).0[0].contains("every mod's"));
    let twice = mistakes(|reg| {
        reg.extra_slot("a").register();
        reg.extra_slot("a").register();
    });
    assert!(twice.0[0].contains("registered twice"));
    let largest = mistakes(|reg| {
        reg.extra_slot("ring").count(3).register();
        reg.extra_slot("ring").count(2).register();
    });
    assert_eq!(largest, (vec![], vec![("ring".to_owned(), 3)]));
    let many = mistakes(|reg| {
        for name in ["a", "b", "c", "d"] {
            reg.extra_slot(name).count(7).register();
        }
    });
    assert!(many.0[0].contains("28 extra slots"), "{:?}", many.0);
}

#[test]
fn whats_worn_is_read_as_it_was_written() {
    let (fixture, player) = player("worn_file", 5201);
    let (id, domain, dir) = (player.gameprofile.id(), fixture.world.domain().to_owned(), folder("file"));
    block_on(load_player(&dir, &domain, id)).unwrap();
    let weld = dir.join(format!("data/{id}.weld"));
    let save = |next: &[u8]| {
        block_on(save_player_with(&dir, &domain, id, next)).unwrap();
        std::fs::write(dir.join("data").join(id.to_string()), next).unwrap();
    };
    save(b"nothing");
    assert!(!weld.exists(), "nothing worn, no file");
    wear(&player, "ring", 1, item("band"));
    save(b"one");
    forget_player(id);
    assert_eq!(wears(&player), [""; 0]);
    block_on(load_player(&dir, &domain, id)).unwrap();
    assert_eq!(store(&player).worn()[slots().place("ring", 1).unwrap()].item.key.path, "band");
    clear(&player, None).unwrap();
    save(b"two");
    save(b"three");
    assert!(!weld.exists(), "both versions are empty");
    forget_player(id);
}

/// Bug K14: Weld's file is written and SteelMC's isn't, or both are; what's worn is always SteelMC's version of it.
#[test]
fn a_crash_between_the_files_neither_doubles_nor_loses() {
    let (fixture, player) = player("worn_crash", 5202);
    let (id, domain, dir) = (player.gameprofile.id(), fixture.world.domain().to_owned(), folder("crash"));
    let steel = dir.join("data").join(id.to_string());
    let weld_only = |next: &[u8]| block_on(save_player_with(&dir, &domain, id, next)).unwrap();
    let load = || {
        forget_player(id);
        block_on(load_player(&dir, &domain, id)).unwrap();
        wears(&player)
    };
    std::fs::write(&steel, b"with it in the inventory").unwrap();
    load();
    // Put on: it left the inventory.
    wear(&player, "ring", 0, item("band"));
    weld_only(b"worn");
    assert_eq!(load(), [""; 0], "the inventory still has it");
    wear(&player, "ring", 0, item("band"));
    weld_only(b"worn");
    std::fs::write(&steel, b"worn").unwrap();
    assert_eq!(load(), ["band"]);
    // Taken off.
    clear(&player, None).unwrap();
    weld_only(b"off");
    assert_eq!(load(), ["band"], "the inventory doesn't have it yet");
    clear(&player, None).unwrap();
    weld_only(b"off");
    // SteelMC falls back to its previous file.
    std::fs::write(steel.with_extension("old"), b"worn").unwrap();
    std::fs::remove_file(&steel).unwrap();
    assert_eq!(load(), ["band"]);
    std::fs::write(&steel, b"off").unwrap();
    clear(&player, None).unwrap();
    weld_only(b"off");
    assert_eq!(load(), [""; 0]);
    // A file someone changed: the newest.
    wear(&player, "ring", 0, item("band"));
    weld_only(b"more");
    std::fs::write(&steel, b"changed by hand").unwrap();
    assert_eq!(load(), ["band"]);
    forget_player(id);
}

/// Bug K12.
#[test]
fn an_unreadable_file_refuses_the_join_and_stays() {
    let (fixture, player) = player("worn_unreadable", 5203);
    let (id, domain, dir) = (player.gameprofile.id(), fixture.world.domain().to_owned(), folder("unreadable"));
    let weld = dir.join(format!("data/{id}.weld"));
    std::fs::write(&weld, b"garbage").unwrap();
    for _ in 0..2 {
        assert!(block_on(load_player(&dir, &domain, id)).is_err());
        block_on(save_player_with(&dir, &domain, id, b"x")).unwrap();
        assert_eq!(std::fs::read(&weld).unwrap(), b"garbage");
    }
    let worn = [(KEY.to_owned(), b"garbage".to_vec())].into();
    std::fs::write(&weld, encode_file(&worn).unwrap()).unwrap();
    assert!(block_on(load_player(&dir, &domain, id)).is_err());
    std::fs::remove_file(&weld).unwrap();
    block_on(load_player(&dir, &domain, id)).unwrap();

    // The same through SteelMC's own storage.
    let root = folder("storage");
    let storage = block_on(crate::player::player_data_storage::PlayerDataStorage::on_disk(root.clone())).unwrap();
    block_on(storage.save_domain(&domain, &player)).unwrap();
    assert!(block_on(storage.load_domain(&domain, id)).unwrap().is_some());
    let file = std::fs::read_dir(&root).unwrap().filter_map(Result::ok).map(|e| e.path().join("players/data").join(format!("{id}.weld")));
    let file = file.chain([root.join(&domain).join("players/data").join(format!("{id}.weld"))]).find(|f| f.with_extension("").exists()).expect("where SteelMC has it");
    std::fs::write(&file, b"garbage").unwrap();
    assert!(block_on(storage.load_domain(&domain, id)).is_err());
    forget_player(id);
}

/// Bugs K6 and K7: a slot that's gone, one of fewer, and an item this server doesn't know.
#[test]
fn what_has_no_place_comes_back_and_the_unknown_waits() {
    let (fixture, player) = player("worn_leftovers", 5204);
    let (id, domain, dir) = (player.gameprofile.id(), fixture.world.domain().to_owned(), folder("leftovers"));
    let mut unknown = simdnbt::owned::NbtCompound::new();
    unknown.insert("id", "gone_mod:ring");
    unknown.insert("count", 1);
    let mut bytes = Vec::new();
    unknown.write(&mut bytes);
    let of = |name: &str| item_to_nbt_bytes(&item(name)).unwrap();
    let worn: Vec<Placed> = vec![
        ("ring".into(), 0, of("band")),
        ("ring".into(), 7, of("loyal")),
        ("gone_mod:tail".into(), 0, of("minecraft:stick")),
        ("ring".into(), 1, bytes.clone()),
    ];
    let entries = [(KEY.to_owned(), encode(&[(1, worn)]).unwrap())].into();
    let weld = dir.join(format!("data/{id}.weld"));
    std::fs::write(&weld, encode_file(&entries).unwrap()).unwrap();
    block_on(load_player(&dir, &domain, id)).unwrap();
    assert_eq!(wears(&player), ["band"]);
    // Not lost by a save before the first tick.
    block_on(save_player_with(&dir, &domain, id, b"x")).unwrap();
    let saved = || decode(&decode_file(&std::fs::read(&weld).unwrap()).unwrap()[KEY]).unwrap().pop().unwrap().1;
    assert_eq!(saved().len(), 4);

    tick(&player);
    tick(&player);
    let has = names(player.inventory.lock().items());
    assert_eq!(has, ["loyal", "stick"], "once");
    assert_eq!(wears(&player), ["band"]);
    block_on(save_player_with(&dir, &domain, id, b"y")).unwrap();
    assert_eq!(saved().iter().map(|(s, n, b)| (s.as_str(), *n, b == &bytes)).collect::<Vec<_>>(), [("ring", 0, false), ("ring", 1, true)]);
    assert_eq!(lines(&player).len(), slots().len() + 1);
    forget_player(id);
}

#[test]
fn players_kept_in_memory_keep_what_they_wear() {
    let (_fixture, player) = player("worn_memory", 5205);
    wear(&player, "ring", 0, item("band"));
    forget_player(player.gameprofile.id());
    assert_eq!(wears(&player), ["band"]);
}

/// Bug K1.
#[test]
fn death_drops_what_doesnt_stay_and_a_respawn_keeps_the_rest() {
    let t = Test::new("worn_death", Vec::new(), &[]).unwrap();
    let (player, world) = (t.join(PLAIN, "Wearer"), &t.fixture.world);
    insert_ready_full_chunk(world, ChunkPos::new(0, 0));
    player.set_game_mode(GameType::Survival);
    let cursed = enchanted_item(item("band").item, Identifier::vanilla_static("vanishing_curse"), 1);
    let dress = || {
        wear(&player, "ring", 0, item("band"));
        wear(&player, "ring", 1, item("loyal"));
        wear(&player, "belt", 0, item("belted"));
        wear(&player, "weld_test_worn:socket", 0, cursed.clone());
    };
    dress();
    player.set_health(0.0);
    player.die(&crate::entity::damage::DamageSource::environment(&steel_registry::vanilla_damage_types::GENERIC));
    let mut dropped = dropped_items(world, player.position()).iter().filter_map(|e| Some(e.downcast_ref::<ItemEntity>()?.get_item().item.key.path.to_string())).collect::<Vec<_>>();
    dropped.sort();
    assert_eq!(dropped, ["band", "belted"], "the cursed one is gone");
    assert_eq!(wears(&player), ["loyal"]);
    let again = player.new_respawn_replacement(Arc::clone(world), false, false, true);
    assert_eq!(wears(&again), ["loyal"]);

    world.set_game_rule(&KEEP_INVENTORY, true);
    dress();
    let _ = died::<_, ()>(&player, &&());
    assert_eq!(wears(&player).len(), 4);
}

#[test]
fn a_removed_mods_items_come_off() {
    crate::bootstrap::init_globals();
    let mut names = crate::mods::weld_api::removal::Names::default();
    names.items.insert("gone_mod:ring".to_owned());
    let mut gone = simdnbt::owned::NbtCompound::new();
    gone.insert("id", "gone_mod:ring");
    gone.insert("count", 1);
    let mut bytes = Vec::new();
    gone.write(&mut bytes);
    let stays = item_to_nbt_bytes(&item("band")).unwrap();
    let ring = |n: u32, b: &Vec<u8>| ("ring".to_owned(), n, b.clone());
    let versions = vec![(1, vec![ring(0, &bytes)]), (2, vec![ring(0, &bytes), ring(1, &stays)])];
    let entries: crate::mods::weld_api::saved::Entries =
        [(KEY.to_owned(), encode(&versions).unwrap()), ("gone_mod:score".to_owned(), b"5".to_vec())].into();
    let dir = folder("removed").join("data");
    let file = dir.join(format!("{}.weld", Uuid::new_v4()));
    std::fs::write(&file, encode_file(&entries).unwrap()).unwrap();
    let done = crate::mods::weld_api::convert::convert_file(&file, crate::mods::weld_api::removal::FileKind::WeldPlayer, &[], &names).unwrap();
    assert_eq!(done.removed, [("gone_mod:ring".to_owned(), 2)].into());
    let after = decode_file(&std::fs::read(&done.new).unwrap()).unwrap();
    assert_eq!(decode(&after[KEY]).unwrap(), [(1, vec![]), (2, vec![ring(1, &stays)])]);
    assert_eq!(after["gone_mod:score"], b"5", "values go another way");
}
