//! The screen of the extra slots (step9k.md §4, bug K8).

use steel_utils::types::InteractionHand;

use super::super::worn_code::tests::{hand, heard, in_hand, in_slot, item, put, server};
use super::*;
use crate::inventory::container::Container as _;
use crate::inventory::click::{Click, MouseButton};
use crate::inventory::menu::Menu;
use crate::test_support::enchanted_item;

fn menu(player: &Player) -> Menu {
    let r = super::super::registered().unwrap();
    let def = Arc::clone(ModMenu(r.worn_menu).def().expect("Weld's own screen"));
    menus::build(def, &player.inventory, 1, None, None, Some(Shown::new(player)), player.gameprofile.id())
}

fn ring(n: u32) -> usize {
    slots().place("ring", n).unwrap()
}

/// The first hotbar slot, which is the hand, in the screen.
fn hotbar() -> usize {
    slots().len() + 27
}

fn click(menu: &mut Menu, player: &Player, slot: usize) {
    menu.clicked(Click::Pickup { slot, button: MouseButton::Left }, player);
}

#[test]
fn its_layout_fits_the_slots_and_the_client() {
    crate::bootstrap::init_globals();
    let r = super::super::registered().unwrap();
    let def = ModMenu(r.worn_menu).def().unwrap();
    let l = &def.layout;
    assert_eq!((l.slots.len(), def.menu_type.slot_count), (slots().len(), slots().len() + 36));
    assert!(l.slots.iter().all(|s| s.x >= 8 && s.x + 16 <= l.width - 7 && s.y + 16 < l.player_inventory.unwrap().1 - 12));
    assert_eq!(def.menu_type.id(), r.vanilla_menu_types + r.menus.len() - 1, "after every mod's");
    assert!(r.bundle_format() >= 18);
}

#[test]
fn clicks_put_one_on_and_take_it_off() {
    let (_t, player) = server("screen_clicks");
    worn_code::tick(&player);
    let mut m = menu(&player);
    // A stack in the hand: one goes on, the rest stays on the cursor.
    in_hand(&player, item("heart_ring").copy_with_count(3));
    click(&mut m, &player, hotbar());
    click(&mut m, &player, ring(0));
    assert_eq!((in_slot(&player, "ring", 0), m.behavior().carried().count()), ("heart_ring".into(), 2));
    // Not where it doesn't go.
    click(&mut m, &player, slots().place("charm", 0).unwrap());
    assert_eq!((in_slot(&player, "charm", 0), m.behavior().carried().count()), ("air".into(), 2));
    click(&mut m, &player, hotbar());
    worn_code::tick(&player);
    assert_eq!((player.get_max_health(), heard(&player)), (24.0, vec!["on heart_ring ring 0".to_owned()]));
    // Shift-clicks: into the free ring slot, and back.
    m.clicked(Click::QuickMove { slot: hotbar() }, &player);
    assert_eq!(in_slot(&player, "ring", 1), "heart_ring");
    m.clicked(Click::QuickMove { slot: ring(0) }, &player);
    worn_code::tick(&player);
    assert_eq!((in_slot(&player, "ring", 0), player.get_max_health()), ("air".into(), 24.0));
    // Closing gives nothing back.
    m.removed(&player);
    assert_eq!(in_slot(&player, "ring", 1), "heart_ring");
}

#[test]
fn bound_and_only_one_are_as_on_the_client() {
    let (_t, player) = server("screen_rules");
    worn_code::tick(&player);
    put(&player, "ring", 0, enchanted_item(item("heart_ring").item, Identifier::vanilla_static("binding_curse"), 1));
    let mut m = menu(&player);
    click(&mut m, &player, ring(0));
    m.clicked(Click::QuickMove { slot: ring(0) }, &player);
    assert!(m.behavior().carried().is_empty());
    assert_eq!(in_slot(&player, "ring", 0), "heart_ring", "it's bound");
    put(&player, "ring", 0, ItemStack::empty());
    in_hand(&player, item("only_ring").copy_with_count(2));
    click(&mut m, &player, hotbar());
    click(&mut m, &player, ring(1));
    click(&mut m, &player, ring(0));
    assert_eq!((in_slot(&player, "ring", 1), in_slot(&player, "ring", 0)), ("only_ring".into(), "air".into()));
    // Moved: taken up, it goes in the other.
    click(&mut m, &player, hotbar());
    click(&mut m, &player, ring(1));
    click(&mut m, &player, ring(0));
    assert_eq!((in_slot(&player, "ring", 1), in_slot(&player, "ring", 0)), ("air".into(), "only_ring".into()));
}

/// `can_wear` can't be asked under the lock: it's asked at the tick, before the item is worn.
#[test]
fn a_mod_that_says_no_gets_it_back_at_the_tick() {
    let (_t, player) = server("screen_asks");
    worn_code::tick(&player);
    let mut m = menu(&player);
    player.set_health(10.0);
    in_hand(&player, item("proud_ring"));
    m.clicked(Click::QuickMove { slot: hotbar() }, &player);
    assert_eq!(in_slot(&player, "ring", 0), "proud_ring");
    worn_code::tick(&player);
    assert_eq!(in_slot(&player, "ring", 0), "air");
    let back = player.inventory.lock().items().iter().filter(|s| s.item.key.path == "proud_ring").map(ItemStack::count).sum::<i32>();
    assert_eq!(back, 1);
    // One put there by a mod, or before, isn't asked about.
    put(&player, "ring", 0, item("proud_ring"));
    worn_code::tick(&player);
    assert_eq!(in_slot(&player, "ring", 0), "proud_ring");
}

#[test]
fn it_opens_when_asked_and_closes_for_a_spectator() {
    let (_t, player) = server("screen_opens");
    let id = player.gameprofile.id();
    asked(&player, &[1]);
    assert!(!lock(&ASKED).as_ref().is_some_and(|a| a.contains(&id)), "malformed");
    asked(&player, &[]);
    assert!(lock(&ASKED).as_ref().unwrap().contains(&id));
    tick(&player);
    assert!(!lock(&ASKED).as_ref().unwrap().contains(&id), "once");
    let mut m = menu(&player);
    assert!(m.still_valid(&player));
    player.set_game_mode(GameType::Spectator);
    assert!(!m.still_valid(&player));
    let _ = (&mut m, hand(&player), InteractionHand::MainHand);
}
