use steel_registry::{REGISTRY, vanilla_items};
use steel_utils::types::GameType;

use super::*;
use crate::inventory::click::{Click, MouseButton, SwapTarget};
use crate::inventory::menu::{FillDirection, Menu};
use crate::mods::weld_api::asking::tests::{Field, field};
use crate::mods::weld_api::entities;
use crate::mods::weld_api::hooks::Held;
use crate::mods::weld_api::menus::{Fill, build_over, mark_with_client};

/// An owner of its own: other tests switch mods off.
pub(crate) fn register_test_items(reg: &mut Registrar<'_>) {
    reg.owner = "weld_test_bag";
    let grid = reg
        .menu("pouch")
        .slots("items", 8, 18, 9, 1)
        .slot("gem", 8, 40)
        .accepts("minecraft:emerald")
        .player_inventory(8, 60)
        .shift_click("items", "player", Fill::Forward)
        .shift_click("player", "items", Fill::Forward)
        .progress("count", 80, 40, 24, 17, "minecraft:container/furnace/burn_progress")
        .max(1000)
        .button("take", 20, 50, 20, 20)
        .button("put", 50, 50, 20, 20)
        .button("more", 80, 50, 20, 20)
        .on_button(|ctx, button| match button {
            "take" => _ = ctx.give("items", 5),
            "put" => _ = ctx.put_held("items", 64),
            _ => ctx.set_data("count", ctx.data("count") + 1),
        })
        .register();
    // No inventory below it: a number key still swaps with the hotbar.
    let small = reg.menu("small").slot("one", 8, 18).register();
    reg.item("pouch").copy_of("minecraft:leather").keeps(grid).extra_slot("back", |w| w).register();
    reg.item("purse").copy_of("minecraft:leather").keeps(small).register();
    let chest = reg.block("chest").copy_of("minecraft:stone").drops(crate::mods::weld_api::loot::Loot::nothing()).keeps(small).keeps_items_when_broken().opens_in_hand().register();
    reg.block_item(chest);
}

fn item(name: &str) -> ItemRef {
    REGISTRY.items.by_key(&format!("weld_test_bag:{name}").parse().unwrap()).unwrap()
}

pub(crate) fn new(name: &str) -> ItemStack {
    ItemStack::with_count(item(name), 1)
}

fn diamonds(n: i32) -> ItemStack {
    ItemStack::with_count(&vanilla_items::DIAMOND, n)
}

fn survivor(name: &'static str) -> (Field, Arc<Player>) {
    let (t, player) = field(name);
    player.set_game_mode(GameType::Survival);
    mark_with_client(player.gameprofile.id());
    player.inventory.lock().items_mut().fill(ItemStack::empty());
    (t, player)
}

fn set(player: &Player, slot: usize, stack: ItemStack) {
    player.inventory.lock().items_mut()[slot] = stack;
}

fn at(player: &Player, slot: usize) -> ItemStack {
    player.inventory.lock().items()[slot].clone()
}

/// The screen of the bag there, as `open` builds it.
fn screen(player: &Player, place: Place) -> Menu {
    let stack = place.stack(player);
    let def = of(stack.item).expect("a bag");
    let menu = ModMenu(Some(def.menu));
    let bag = Bag::new(def, stack.item, player, place);
    build_over(menu.def().unwrap().clone(), &player.inventory, 1, None, None, None, Some(bag), player.gameprofile.id())
}

/// A click as SteelMC takes it: refused on a screen that isn't valid. Whether it was taken.
fn click(menu: &mut Menu, player: &Player, click: Click) -> bool {
    let valid = menu.still_valid(player);
    if valid {
        menu.clicked(click, player);
    }
    valid
}

fn press(menu: &mut Menu, player: &Player, button: i32) {
    if menu.still_valid(player) && menu.click_menu_button(button, player) {
        menu.on_tick(player);
    }
}

pub(crate) fn held_by(stack: &ItemStack) -> i32 {
    inside(stack).iter().filter(|(_, s)| s.item.key == vanilla_items::DIAMOND.key).map(|(_, s)| s.count()).sum()
}

/// Every diamond there is: in the inventory, in bags, on the cursor.
fn total(player: &Player, menu: &Menu) -> i32 {
    let mut all = player.inventory.lock().items().to_vec();
    all.extend(worn::store(player).worn());
    all.push(menu.behavior().carried().clone());
    all.iter().map(|s| held_by(s) + if s.item.key == vanilla_items::DIAMOND.key { s.count() } else { 0 }).sum()
}

const LEFT: MouseButton = MouseButton::Left;
/// In the pouch's screen: 10 slots, then the inventory's 27, then the hotbar's 9.
const HOTBAR: usize = 37;

#[test]
fn what_is_put_in_stays_in_the_item() {
    let (_t, player) = survivor("weld_bag_plain");
    set(&player, 0, new("pouch"));
    set(&player, 1, diamonds(20));
    let mut menu = screen(&player, Place::Inventory(0));
    assert!(click(&mut menu, &player, Click::QuickMove { slot: HOTBAR + 1 }));
    assert_eq!((at(&player, 1).count(), held_by(&at(&player, 0))), (0, 20), "written with the click");
    press(&mut menu, &player, 2);
    press(&mut menu, &player, 0);
    assert_eq!((at(&player, 1).count(), held_by(&at(&player, 0))), (5, 15), "and with the button's hook");
    menu.removed(&player);
    // The same again, wherever it went meanwhile.
    let bag = at(&player, 0);
    set(&player, 0, ItemStack::empty());
    set(&player, 5, bag);
    let mut menu = screen(&player, Place::Inventory(5));
    press(&mut menu, &player, 2);
    let custom = at(&player, 5).get(CUSTOM_DATA).unwrap().copy_tag();
    assert_eq!(custom.compound(HELD_KEY).unwrap().compound("numbers").unwrap().int("count"), Some(2), "the bar too");
    let kept = Held::new(at(&player, 5)).kept();
    assert_eq!(kept.iter().map(|(slot, h)| (slot.as_str(), h.count())).collect::<Vec<_>>(), [("items.0", 15)]);
}

#[test]
fn an_emptied_crate_is_as_a_new_one() {
    let (_t, player) = survivor("weld_bag_empty");
    let mut named = new("chest");
    named.set(CUSTOM_NAME, TextComponent::plain("Mine"));
    set(&player, 0, named.clone());
    set(&player, 3, diamonds(7));
    let mut menu = screen(&player, Place::Inventory(0));
    // The hotbar isn't shown, but its keys work.
    assert!(click(&mut menu, &player, Click::Swap { slot: 0, with: SwapTarget::Hotbar(3) }));
    let filled = at(&player, 0);
    assert_eq!((held_by(&filled), at(&player, 3).count(), filled.max_stack_size()), (7, 0, 1));
    assert_eq!(filled.get(CUSTOM_NAME), named.get(CUSTOM_NAME), "its name stays");
    assert!(click(&mut menu, &player, Click::Swap { slot: 0, with: SwapTarget::Hotbar(4) }));
    assert_eq!(at(&player, 4).count(), 7);
    assert!(same_stack(&at(&player, 0), &named), "it stacks with others again");
}

#[test]
fn a_bag_that_left_its_place_closes() {
    let (_t, player) = survivor("weld_bag_gone");
    set(&player, 0, new("pouch"));
    set(&player, 1, diamonds(20));
    let mut menu = screen(&player, Place::Inventory(0));
    assert!(click(&mut menu, &player, Click::QuickMove { slot: HOTBAR + 1 }));
    let filled = at(&player, 0);
    // Its own click takes it onto the cursor.
    assert!(click(&mut menu, &player, Click::Pickup { slot: HOTBAR, button: LEFT }));
    assert_eq!(held_by(menu.behavior().carried()), 20);
    assert!(!click(&mut menu, &player, Click::QuickMove { slot: 0 }), "the next is refused");
    assert_eq!(total(&player, &menu), 20);
    // Back, it's as if nothing happened; another kind of bag there isn't it.
    set(&player, 0, filled);
    assert!(menu.still_valid(&player));
    set(&player, 0, new("purse"));
    assert!(!menu.still_valid(&player));
    // A command that empties it: the screen shows that.
    set(&player, 0, new("pouch"));
    assert!(menu.still_valid(&player));
    assert!(click(&mut menu, &player, Click::QuickMove { slot: 0 }));
    assert_eq!(held_by(&at(&player, 0)), 0);
}

#[test]
fn bags_do_not_go_into_bags() {
    let (_t, player) = survivor("weld_bag_nested");
    set(&player, 0, new("pouch"));
    set(&player, 1, new("purse"));
    set(&player, 2, new("chest"));
    set(&player, 3, ItemStack::with_count(&vanilla_items::SHULKER_BOX, 1));
    let mut menu = screen(&player, Place::Inventory(0));
    for i in 0..4_u8 {
        assert!(click(&mut menu, &player, Click::QuickMove { slot: HOTBAR + usize::from(i) }));
        assert!(click(&mut menu, &player, Click::Swap { slot: 0, with: SwapTarget::Hotbar(i) }));
        player.inventory.lock().set_selected_slot(i);
        press(&mut menu, &player, 1);
        assert_eq!(at(&player, 0).get(CONTAINER).map_or(0, |c| c.items().iter().flatten().count()), 0, "number {i}");
    }
}

#[test]
fn an_item_is_stowed_in_the_first_bag_with_room() {
    let (_t, player) = survivor("weld_bag_stow");
    set(&player, 4, new("purse"));
    set(&player, 6, new("pouch"));
    let mut menu = screen(&player, Place::Inventory(6));
    assert!(stow(&player, diamonds(64)).is_empty() && stow(&player, diamonds(10)).is_empty());
    assert_eq!((held_by(&at(&player, 4)), held_by(&at(&player, 6))), (64, 10));
    // The open screen goes on with it.
    assert!(click(&mut menu, &player, Click::QuickMove { slot: 0 }));
    assert_eq!((held_by(&at(&player, 6)), total(&player, &menu)), (0, 74));
    // Not in the slot for emeralds.
    assert_eq!(stow(&player, diamonds(64)).count() + stow(&player, new("pouch")).count(), 1);
    let full: i32 = (0..20).map(|_| 64 - stow(&player, diamonds(64)).count()).sum();
    assert_eq!((full, held_by(&at(&player, 6))), (8 * 64, 9 * 64));
}

#[test]
fn a_worn_bag_opens_and_stays_on() {
    let (_t, player) = survivor("weld_bag_worn");
    let back = worn_code::places("back").next().expect("a slot for the back");
    let store = worn::store(&player);
    store.change(back, |s| *s = new("pouch"));
    set(&player, 0, diamonds(9));
    let mut menu = screen(&player, Place::Worn(back));
    assert!(click(&mut menu, &player, Click::QuickMove { slot: HOTBAR }));
    assert_eq!((held_by(&store.at(back)), total(&player, &menu)), (9, 9));
    assert!(values::same(&store.at(back), &new("pouch")), "worn code sees the same bag");
    open_worn(&player, "back");
    assert!(player.has_container_open());
    store.change(back, |s| *s = ItemStack::empty());
    player.tick_open_menu();
    assert!(!player.has_container_open(), "taken off: closed");
}

#[test]
fn a_right_click_opens_one() {
    let (_t, player) = survivor("weld_bag_click");
    set(&player, 0, new("pouch"));
    player.inventory.lock().set_selected_slot(0);
    assert!(used(&player, InteractionHand::MainHand) && player.has_container_open());
    set(&player, 0, ItemStack::with_count(item("chest"), 3));
    assert!(used(&player, InteractionHand::MainHand), "it says to take one");
    set(&player, 0, diamonds(1));
    assert!(!used(&player, InteractionHand::MainHand));
    // From code, with the hook's other changes.
    set(&player, 0, new("chest"));
    player.close_container();
    let entity = Arc::clone(&player) as crate::entity::SharedEntity;
    crate::mods::weld_api::asking::change("weld_test_bag", &entity, crate::mods::weld_api::asking::More::OpenHeld(crate::mods::weld_api::hooks::Hand::Main));
    assert!(player.has_container_open());
    let _ = entities::said_to(&player);
}

#[test]
fn what_an_older_version_held_comes_back() {
    let (_t, player) = survivor("weld_bag_leftover");
    let mut old = new("purse");
    // As the mod's last version had it: two slots.
    let layout = of(item("pouch")).unwrap().layout.clone();
    let mut items = vec![ItemStack::empty(); layout.slots.len()];
    items[3] = diamonds(12);
    put(&layout, &items, &[0], -1, &mut old);
    set(&player, 0, old);
    assert_eq!(held_by(&at(&player, 0)), 12, "still told to who asks");
    assert_eq!(stow(&player, diamonds(3)).count(), 3, "nothing is written over it");
    let menu = screen(&player, Place::Inventory(0));
    assert_eq!((held_by(&at(&player, 0)), total(&player, &menu)), (0, 12), "in the player's inventory");
}

/// Bug N1: whatever is done, in whatever order, no diamond comes or goes.
#[test]
fn nothing_is_doubled_or_lost() {
    let (_t, player) = survivor("weld_bag_fuzz");
    let back = worn_code::places("back").next().unwrap();
    for seed in 1..=12_u64 {
        let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut next = |n: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % n as u64).unwrap()
        };
        player.inventory.lock().items_mut().fill(ItemStack::empty());
        worn::store(&player).change(back, |s| *s = ItemStack::empty());
        set(&player, 0, new("pouch"));
        set(&player, 1, new("pouch"));
        set(&player, 40, new("purse"));
        set(&player, 2, diamonds(64));
        set(&player, 12, diamonds(37));
        let mut there = 101;
        let mut menu = screen(&player, Place::Inventory(0));
        let (mut taken, mut refused) = (0, 0);
        for step in 0..1500 {
            let slots = menu.behavior().slot_count();
            let slot = if next(2) == 0 { next(slots.min(10)) } else { next(slots) };
            let button = if next(2) == 0 { LEFT } else { MouseButton::Right };
            let with = if next(6) == 0 { SwapTarget::Offhand } else { SwapTarget::Hotbar(u8::try_from(next(9)).unwrap()) };
            let what = next(20);
            let ok = match what {
                0..=5 => click(&mut menu, &player, Click::Pickup { slot, button }),
                6..=8 => click(&mut menu, &player, Click::QuickMove { slot }),
                9..=11 => click(&mut menu, &player, Click::Swap { slot, with }),
                12 => click(&mut menu, &player, Click::PickupAll { slot, direction: FillDirection::Forward }),
                13..=15 => {
                    press(&mut menu, &player, i32::try_from(next(3)).unwrap());
                    true
                }
                // A magnet.
                16 if there < 400 => {
                    there += 5 - stow(&player, diamonds(5)).count();
                    true
                }
                // A command, another mod: two places change with each other.
                17 => {
                    let (a, b) = (next(9), next(41));
                    player.inventory.lock().items_mut().swap(a, b);
                    true
                }
                18 => {
                    let mut hand = at(&player, 0);
                    if of(hand.item).is_some_and(|d| d.layout.slots.len() > 1) || hand.is_empty() {
                        worn::store(&player).change(back, |s| std::mem::swap(s, &mut hand));
                        set(&player, 0, hand);
                    }
                    true
                }
                _ => {
                    player.inventory.lock().set_selected_slot(u8::try_from(next(9)).unwrap());
                    true
                }
            };
            if ok { taken += 1 } else { refused += 1 }
            assert_eq!(total(&player, &menu), there, "seed {seed}, step {step}: {what} on {slot} with {with:?}");
            if !menu.still_valid(&player) || next(40) == 0 {
                menu.removed(&player);
                let all: Vec<Place> = (0..41)
                    .map(Place::Inventory)
                    .chain([Place::Worn(back)])
                    .filter(|p| of(p.stack(&player).item).is_some())
                    .collect();
                menu = screen(&player, all[next(all.len())]);
                assert_eq!(total(&player, &menu), there, "seed {seed}, step {step}: opened again");
            }
        }
        assert!(taken > 1000, "{taken} taken, {refused} refused");
    }
}
