//! Values on items and creatures (step9k.md, bugs K9 to K11).

use std::sync::Mutex;

use steel_registry::vanilla_items;
use steel_utils::ChunkPos;
use steel_utils::types::GameType;

use super::*;
use crate::mods::weld_api::commands::tests::{PLAIN, Test};
use crate::mods::weld_api::events::Events;
use crate::mods::weld_api::events_ii::{EntityView, UseEvent, UseVerdict};
use crate::mods::weld_api::hooks::{Hand, Hook, ModRef};
use crate::player::Player;
use crate::test_support::{TestPlayerBuilder, TestWorld, fresh_test_world, insert_ready_full_chunk};

const MINED: ItemData<u32> = ItemData::new("example_gems:mined");
const NAME: ItemData<String> = ItemData::new("example_gems:name");

fn player(name: &'static str, id: i32) -> (TestWorld, Arc<Player>) {
    crate::bootstrap::init_globals();
    let fixture = fresh_test_world(name);
    insert_ready_full_chunk(&fixture.world, ChunkPos::new(0, 0));
    let player = TestPlayerBuilder::new(Arc::clone(&fixture.world), "Holder", id).build();
    player.set_game_mode(GameType::Survival);
    fixture.world.players.insert(Arc::clone(&player));
    (fixture, player)
}

fn hold(player: &Player, stack: ItemStack) {
    player.inventory.lock().set_selected_item(stack);
}

fn holds(player: &Player) -> ItemStack {
    player.inventory.lock().get_selected_item().clone()
}

/// A hook that sees the player, and what it asked for, not applied yet.
fn hook(player: &Player, f: impl FnOnce(&EntityView<'_>, &Held)) -> writes::Writes {
    writes::open(100);
    let view = EntityView::of(player);
    f(&view, &view.held(Hand::Main).expect("a hand"));
    writes::close().expect("few changes")
}

fn mined(stack: &ItemStack) -> Option<u32> {
    MINED.get(&Held::new(stack.clone()))
}

#[test]
fn a_value_goes_on_the_item_and_leaves_nothing_behind() {
    crate::bootstrap::init_globals();
    let plain = ItemStack::new(&vanilla_items::DIAMOND_PICKAXE);
    let mut stack = plain.clone();
    assert_eq!(put(&mut stack, "a:x", Some(b"5")), Ok(true));
    assert_eq!(put(&mut stack, "a:x", Some(b"5")), Ok(false), "no change");
    assert_eq!(put(&mut stack, "b:x", Some(b"\"hi\"")), Ok(true));
    assert_eq!((of(&stack, "a:x"), of(&stack, "b:x"), of(&stack, "c:x")), (Some(b"5".to_vec()), Some(b"\"hi\"".to_vec()), None));
    assert!(!ItemStack::is_same_item_same_components(&plain, &stack));
    assert_eq!((put(&mut stack, "a:x", None), put(&mut stack, "b:x", None)), (Ok(true), Ok(true)));
    assert!(ItemStack::is_same_item_same_components(&plain, &stack), "it stacks with others again");

    // Others' custom data stays.
    let mut custom = NbtCompound::new();
    custom.insert("theirs", 1);
    let mut stack = plain.clone();
    stack.set(CUSTOM_DATA, CustomData::try_from_compound(custom).unwrap());
    let theirs = stack.clone();
    put(&mut stack, "a:x", Some(b"5")).unwrap();
    put(&mut stack, "a:x", None).unwrap();
    assert!(ItemStack::is_same_item_same_components(&theirs, &stack));

    // Bug K11: not without end.
    assert!(put(&mut stack, "a:x", Some(&[b'1'; 3000])).unwrap_err().contains("3000 bytes"));
    let full = (0..20).take_while(|n| put(&mut stack, &format!("a:{n}"), Some(&[b'1'; 2000])).is_ok()).count();
    assert_eq!(full, 4);
    assert_eq!(put(&mut ItemStack::empty(), "a:x", Some(b"5")), Ok(false));
}

#[test]
fn a_hands_value_is_set_after_the_hook_on_the_same_item_only() {
    let (_fixture, player) = player("values_hand", 5101);
    let owner = ModRef::of("values_a");
    hold(&player, ItemStack::new(&vanilla_items::DIAMOND_PICKAXE));
    hook(&player, |_, held| {
        MINED.set(held, 1);
        assert_eq!(MINED.update(held, |n| std::mem::replace(n, n.map(|n| n + 1))), Some(1), "the call sees its own");
        assert_eq!(MINED.get(held), Some(2));
        assert_eq!(mined(&holds(&player)), None, "the item has none yet");
    })
    .apply(owner);
    assert_eq!(mined(&holds(&player)), Some(2));

    // Worn, counted up or given another value meanwhile, it's still that item (bug K9).
    let writes = hook(&player, |_, held| MINED.set(held, 3));
    let mut now = holds(&player);
    now.set_damage_value(7);
    put(&mut now, "other:value", Some(b"1")).unwrap();
    hold(&player, now);
    writes.apply(owner);
    let now = holds(&player);
    assert_eq!((mined(&now), now.get_damage_value(), of(&now, "other:value")), (Some(3), 7, Some(b"1".to_vec())));

    // Another in its place isn't touched, nor one with another name.
    for other in [ItemStack::new(&vanilla_items::DIAMOND_AXE), {
        let mut named = ItemStack::new(&vanilla_items::DIAMOND_PICKAXE);
        named.set(steel_registry::data_components::vanilla_components::CUSTOM_NAME, text_components::TextComponent::plain("Mine"));
        named
    }] {
        hold(&player, ItemStack::new(&vanilla_items::DIAMOND_PICKAXE));
        let writes = hook(&player, |_, held| MINED.set(held, 3));
        hold(&player, other.clone());
        writes.apply(owner);
        assert!(ItemStack::is_same_item_same_components(&holds(&player), &other));
    }

    // One that a hook only gets to look at stays as it is; so does an empty hand.
    hold(&player, ItemStack::new(&vanilla_items::DIAMOND_PICKAXE));
    hook(&player, |_, held| MINED.set(&Held::new(held.stack.clone()), 3)).apply(owner);
    assert_eq!(mined(&holds(&player)), None);
    MINED.set(&EntityView::of(player.as_ref()).held(Hand::Main).unwrap(), 3);
    assert_eq!(mined(&holds(&player)), None, "outside a hook that may");
    hold(&player, ItemStack::empty());
    hook(&player, |_, held| MINED.set(held, 3)).apply(owner);
    assert!(holds(&player).is_empty());
}

#[test]
fn an_undecodable_value_is_kept_until_its_set() {
    let (_fixture, player) = player("values_undecodable", 5102);
    let mut stack = ItemStack::new(&vanilla_items::STICK);
    put(&mut stack, "example_gems:name", Some(b"12")).unwrap();
    hold(&player, stack);
    hook(&player, |_, held| {
        NAME.update(held, |n| assert_eq!(*n, None));
    })
    .apply(ModRef::of("values_a"));
    assert_eq!(of(&holds(&player), "example_gems:name"), Some(b"12".to_vec()));
}

#[test]
fn the_next_mod_sees_what_the_first_set() {
    let (fixture, player) = player("values_two_mods", 5103);
    hold(&player, ItemStack::new(&vanilla_items::STICK));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let use_with = |last: UseVerdict| {
        let mut events = Events::default();
        for name in ["values_a", "values_b"] {
            let seen = Arc::clone(&seen);
            let hook = move |ev: &UseEvent<'_>| {
                seen.lock().unwrap().push(MINED.get(&ev.held()));
                MINED.update(&ev.held(), |n| *n = Some(n.unwrap_or(0) + 1));
                if name == "values_b" { last } else { UseVerdict::Pass }
            };
            events.item_use.push((ModRef::of(name), Hook::Native(Arc::new(hook))));
        }
        events.use_event(&events.item_use, "on_item_use", &player, &fixture.world, InteractionHand::MainHand, None, None);
    };
    use_with(UseVerdict::Cancel);
    assert_eq!(mined(&holds(&player)), None, "a cancel drops both");
    use_with(UseVerdict::Pass);
    assert_eq!(mined(&holds(&player)), Some(2));
    assert_eq!(*seen.lock().unwrap(), [None, Some(1), None, Some(1)]);
}

#[test]
fn items_are_made_with_values_and_worn_out() {
    let t = Test::new("values_made", Vec::new(), &[]).unwrap();
    let player = t.join(PLAIN, "Holder");
    player.set_game_mode(GameType::Survival);
    let owner = ModRef::of("values_a");
    let made = Item::new("minecraft:stone").count(3).with(&MINED, 9).stack().unwrap();
    assert_eq!((made.count(), mined(&made)), (3, Some(9)));
    assert!(Item::new("minecraft:ston").stack().unwrap_err().contains("is not an item"));
    assert!(Item::new("minecraft:stone").count(0).stack().unwrap().is_empty());

    hook(&player, |me, _| {
        me.give(Item::new("minecraft:stone").count(3).with(&MINED, 9));
        me.give(Item::new("minecraft:ston"));
    })
    .apply(owner);
    assert_eq!((holds(&player).count(), mined(&holds(&player))), (3, Some(9)));

    hold(&player, ItemStack::new(&vanilla_items::GOLDEN_PICKAXE));
    hook(&player, |me, held| {
        MINED.set(held, 1);
        me.wear_out(Hand::Main, 31);
        me.wear_out(Hand::Main, -5);
    })
    .apply(owner);
    assert_eq!((holds(&player).get_damage_value(), mined(&holds(&player))), (31, Some(1)));
    player.set_game_mode(GameType::Creative);
    hook(&player, |me, _| me.wear_out(Hand::Main, 5)).apply(owner);
    assert_eq!(holds(&player).get_damage_value(), 31, "not in Creative");
    player.set_game_mode(GameType::Survival);
    hook(&player, |me, _| me.wear_out(Hand::Main, 1)).apply(owner);
    assert!(holds(&player).is_empty(), "a golden pickaxe has 32 uses");
}

#[test]
fn any_creature_keeps_values_and_a_players_are_their_own() {
    use crate::chunk_saver::ChunkStorage;
    use crate::entity::entities::PigEntity;
    use crate::entity::{SharedEntity, next_entity_id};
    use crate::mods::weld_api::saved::EntityData;

    const MOOD: EntityData<String> = EntityData::new("example_gems:mood");
    let (fixture, player) = player("values_creature", 5105);
    crate::mods::weld_api::saved::test_world(&fixture.world);
    let at = glam::DVec3::new(0.5, 64.0, 0.5);
    let pig: SharedEntity = Arc::new(PigEntity::new(&steel_registry::vanilla_entities::PIG, next_entity_id(), at, Arc::downgrade(&fixture.world)));
    fixture.world.try_add_entity(Arc::clone(&pig)).expect("it joins the loaded chunk");
    let owner = ModRef::of("values_a");
    let mut theirs = NbtCompound::new();
    theirs.insert("theirs", 1);
    pig.set_custom_data(theirs.clone());

    writes::open(100);
    let view = EntityView::of(pig.as_ref());
    MOOD.set(&view, "happy".to_owned());
    assert_eq!(MOOD.update(&view, |m| m.replace("sad".to_owned())), Some("happy".to_owned()), "the call sees its own");
    assert_eq!(of_entity(pig.as_ref(), "example_gems:mood"), None, "the pig has none yet");
    writes::close().unwrap().apply(owner);
    assert_eq!(MOOD.get(&view).as_deref(), Some("sad"));

    // Saved and loaded as chunks do it, and there when it has just died.
    let saved = ChunkStorage::entity_tree_to_persistent(&pig).expect("it's saved");
    let again = ChunkStorage::persistent_to_entity_at_level(&saved, ChunkPos::new(0, 0), &Arc::downgrade(&fixture.world)).expect("it's loaded");
    assert_eq!(MOOD.get(&EntityView::of(again.as_ref())).as_deref(), Some("sad"));
    pig.set_removed(crate::entity::RemovalReason::Killed);
    assert_eq!(MOOD.get(&view).as_deref(), Some("sad"));

    // Taken away it leaves nothing, and others' data stays.
    put_entity(again.as_ref(), "example_gems:mood", None);
    assert_eq!(again.custom_data(), theirs);

    // A player's isn't in what SteelMC keeps with them.
    hook(&player, |me, _| MOOD.set(me, "glad".to_owned())).apply(owner);
    assert_eq!(MOOD.get(&EntityView::of(player.as_ref())).as_deref(), Some("glad"));
    assert!(player.custom_data().is_empty());
}

#[test]
fn a_key_is_a_players_or_an_entitys_not_both() {
    crate::bootstrap::init_globals();
    let mut registry = steel_registry::Registry::new_vanilla();
    let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
    reg.owner = "values_both";
    let _ = reg.player_data::<i32>("a");
    let _ = reg.entity_data::<i32>("b");
    let _ = reg.item_data::<i32>("a");
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let _ = reg.entity_data::<i32>("a");
    let _ = reg.player_data::<i32>("b");
    assert_eq!(reg.errors.len(), 2, "{:?}", reg.errors);
    assert!(reg.errors[0].contains("a player would have both"));
}

/// Step9k.md §9: a mod that's gone takes its values along, wherever the items and creatures are.
#[test]
fn a_removed_mods_values_go() {
    use std::collections::BTreeMap;

    use crate::mods::weld_api::content::{ContentList, ModContent};
    use crate::mods::weld_api::convert::convert_chunk;
    use crate::mods::weld_api::removal::{Names, scan_chunk, tests::entity};

    crate::bootstrap::init_globals();
    // Only what the content list says: a mod with values, and nothing else of its own.
    let current = ContentList::current(crate::mods::weld_api::registered().unwrap(), &[]);
    assert!(current.mods["example_gems"].values);
    let list = ContentList { mods: [("gone".to_owned(), ModContent { values: true, ..ModContent::default() })].into(), ..ContentList::default() };
    let text = toml::to_string(&list).unwrap();
    assert_eq!(toml::from_str::<ContentList>(&text).unwrap(), list, "through the file");
    let (removed, _) = list.split(&current, &Default::default());
    assert!(removed.messages()[0].contains("values on items and creatures"), "{:?}", removed.messages());
    let names = Names::of(&removed);

    let saved = |stack: &ItemStack| {
        let NbtTag::Compound(c) = simdnbt::ToNbtTag::to_nbt_tag(stack.clone()) else { panic!("a compound") };
        c
    };
    let plain = ItemStack::new(&vanilla_items::STICK);
    let mut only_gone = plain.clone();
    put(&mut only_gone, "gone:a", Some(b"1")).unwrap();
    put(&mut only_gone, "gone:b", Some(b"2")).unwrap();
    let mut both = only_gone.clone();
    put(&mut both, "stays:a", Some(b"3")).unwrap();
    let mut left = plain.clone();
    put(&mut left, "stays:a", Some(b"3")).unwrap();

    // Two on the ground, one of them with values of its own; a pig with some, and one that has only others'.
    let on_ground = |stack: &ItemStack| {
        let mut nbt = NbtCompound::new();
        nbt.insert("Item", NbtTag::Compound(saved(stack)));
        nbt
    };
    let keeps = |values: &[&str]| {
        let mut custom = NbtCompound::new();
        for key in values {
            put_in(&mut custom, ENTITY, key, Some(b"5")).unwrap();
        }
        let mut bytes = Vec::new();
        custom.write(&mut bytes);
        bytes
    };
    let mut chunk = crate::mods::weld_api::removal::tests::gems_chunk();
    chunk.block_ticks.clear();
    chunk.block_states.retain(|s| s.name.namespace == "minecraft");
    chunk.block_entities.clear();
    let mut ground = entity("minecraft:item", &on_ground(&only_gone));
    ground.custom_data_nbt = keeps(&["gone:x"]);
    let (mut pig, mut other) = (entity("minecraft:pig", &NbtCompound::new()), entity("minecraft:pig", &NbtCompound::new()));
    pig.custom_data_nbt = keeps(&["gone:x", "stays:x"]);
    other.custom_data_nbt = keeps(&["stays:x"]);
    chunk.entities = vec![ground, entity("minecraft:item", &on_ground(&both)), pig, other];

    let mut found = BTreeMap::new();
    scan_chunk(&chunk, &names, &mut found);
    assert_eq!(found, [("gone's values".to_owned(), 6)].into());
    let (plan, counts) = convert_chunk(&mut chunk, &names, -64).expect("it's in there");
    assert_eq!(counts, found);
    assert_eq!(plan.kept_entities, [(0, true), (1, true), (2, true), (3, false)]);
    let mut found = BTreeMap::new();
    scan_chunk(&chunk, &names, &mut found);
    assert!(found.is_empty(), "{found:?}");
    let nbt = |n: usize| simdnbt::owned::read_compound(&mut std::io::Cursor::new(chunk.entities[n].nbt_data.as_slice())).unwrap();
    assert_eq!(nbt(0).compound("Item"), Some(&saved(&plain)), "as if it never had any");
    assert_eq!(nbt(1).compound("Item"), Some(&saved(&left)));
    assert!(chunk.entities[0].custom_data_nbt.is_empty());
    assert_eq!((&chunk.entities[2].custom_data_nbt, &chunk.entities[3].custom_data_nbt), (&keeps(&["stays:x"]), &keeps(&["stays:x"])));
}
