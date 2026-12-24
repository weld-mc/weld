//! Mod screens' server side (client.md 8c, bugs M2, M3, M5, M7, M8, P1, F1).

use std::sync::{Arc, Mutex};

use glam::DVec3;
use steel_registry::item_stack::ItemStack;
use steel_registry::{Registry, init_vanilla_registry, vanilla_blocks, vanilla_items};
use steel_utils::types::UpdateFlags;
use steel_utils::{BlockPos, ChunkPos, Downcast as _};

use super::{Fill, MAX_PENDING, MenuDef, WeldMenuKind, build};
use crate::behavior::init_behaviors;
use crate::entity::Entity as _;
use crate::inventory::container::Container as _;
use crate::inventory::menu::Menu;
use crate::player::Player;
use crate::test_support::{TestPlayerBuilder, TestWorld, fresh_test_world, insert_ready_full_chunk};

/// What the hooks did, in order.
type Log = Arc<Mutex<Vec<String>>>;

/// The polisher of the design, registered by mod `owner`: a press of "polish" turns the input's rubies (any
/// item, here) into emeralds in the output.
fn polisher(owner: &'static str, log: &Log) -> Arc<MenuDef> {
    let mut registry = Registry::new_vanilla();
    let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
    reg.owner = owner;
    let (on_button, on_tick) = (Arc::clone(log), Arc::clone(log));
    let menu = reg
        .menu("polisher")
        .slot("input", 56, 35)
        .slot("output", 116, 35)
        .take_only()
        .player_inventory(8, 84)
        .shift_click("input", "player", Fill::Forward)
        .shift_click("output", "player", Fill::Backward)
        .shift_click("player", "input", Fill::Forward)
        .inventory_hotbar_fallback()
        .progress("progress", 79, 34, 24, 17, "minecraft:container/furnace/burn_progress")
        .max(60)
        .button("polish", 52, 60, 72, 20)
        .label("Polish")
        .button("other", 130, 60, 30, 20)
        .reach_from_block()
        .on_button(move |ctx, button| {
            on_button.lock().unwrap().push(format!("button {button}"));
            if button == "polish" {
                let n = ctx.remove("input", 64);
                ctx.insert("output", "minecraft:emerald", n);
                ctx.set_data("progress", 1000);
            }
        })
        .on_tick(move |_| on_tick.lock().unwrap().push("tick".into()))
        .register();
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    assert!(menu.0.is_some());
    Arc::clone(&reg.out.menus[0])
}

struct Scene {
    _world: TestWorld,
    player: Arc<Player>,
    pos: BlockPos,
}

/// A world with a crafting table at the origin and a player next to it.
fn scene(name: &'static str) -> Scene {
    init_vanilla_registry();
    init_behaviors();
    let world = fresh_test_world(name);
    let pos = BlockPos::new(0, 64, 0);
    insert_ready_full_chunk(&world.world, ChunkPos::from_block_pos(pos));
    assert!(world.world.set_block(pos, vanilla_blocks::CRAFTING_TABLE.default_state(), UpdateFlags::UPDATE_ALL));
    let player = TestPlayerBuilder::new(Arc::clone(&world.world), "Polisher", 1).build();
    player.base().set_position_local(DVec3::new(0.5, 65.0, 1.5));
    Scene { _world: world, player, pos }
}

fn open(def: &Arc<MenuDef>, s: &Scene) -> Menu {
    build(Arc::clone(def), &s.player.inventory, 1, Some((s.pos, &vanilla_blocks::CRAFTING_TABLE)), None, None, s.player.gameprofile.id())
}

fn kind(menu: &Menu) -> &WeldMenuKind {
    menu.kind().downcast_ref::<WeldMenuKind>().expect("a Weld menu")
}

/// Sets a screen slot directly (as if the player had put it there).
fn put(menu: &Menu, slot: usize, stack: ItemStack) {
    let storage = kind(menu).storage;
    let mut guard = menu.behavior().lock_all_containers().unwrap();
    guard.get_mut(storage).unwrap().set_item(slot, stack);
}

fn slot(menu: &Menu, slot: usize) -> ItemStack {
    let storage = kind(menu).storage;
    menu.behavior().lock_all_containers().unwrap().get(storage).unwrap().get_item(slot).clone()
}

fn count_in_inventory(player: &Player, item: &str) -> i32 {
    let inv = player.inventory.lock();
    (0..36).map(|i| inv.get_item(i)).filter(|s| s.item.key.to_string() == item).map(ItemStack::count).sum()
}

#[test]
fn the_menu_type_and_the_menu_have_the_layouts_counts() {
    let log = Log::default();
    let def = polisher("menu_counts", &log);
    assert_eq!(def.menu_type.slot_count, 2 + 36, "bug M2: the client builds as many slots as the server");
    assert_eq!(def.menu_type.key.to_string(), "menu_counts:polisher");
    let s = scene("weld_menu_counts");
    let menu = open(&def, &s);
    assert_eq!(menu.behavior().slot_count(), 2 + 36);
    assert_eq!(kind(&menu).data.len(), 1, "one data slot per progress bar");
}

#[test]
fn layouts_the_client_couldnt_draw_or_steel_would_refuse_are_refused() {
    let mut registry = Registry::new_vanilla();
    let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
    reg.owner = "t";
    let bad = reg
        .menu("bad")
        .size(100, 100)
        .slot("a", 0, 0)
        .slot("b", 10, 10)
        .slot("a", 90, 0)
        .accepts_tag("minecraft:no_such_tag")
        .player_inventory(0, 50)
        .shift_click("a", "a", Fill::Forward)
        .shift_click("c", "player", Fill::Forward)
        .progress("p", 0, 90, 10, 20, "minecraft:x")
        .max(40_000)
        .register();
    assert!(bad.0.is_none());
    let _ = reg.menu("lonely").slot("a", 0, 0).inventory_hotbar_fallback().label("x").register();
    let _ = reg.menu("Polisher").register();
    reg.resolve_tags(true);
    let errors = reg.errors.join("\n");
    for expected in [
        "slot \"a\" and slot \"b\" overlap",
        "two parts are named \"a\"",
        "slot \"a\" is outside the screen",
        "item tag \"minecraft:no_such_tag\" doesn't exist",
        "the player's inventory is outside the screen",
        "shift_click: \"a\" goes to itself",
        "shift_click: \"c\" is not a slot",
        "progress \"p\" is outside the screen",
        "its max 40000 is not 1 to 32767",
        "inventory_hotbar_fallback needs a player_inventory",
        "label goes right after a button",
        "menu \"Polisher\": is not a valid name",
    ] {
        assert!(errors.contains(expected), "missing \"{expected}\" in:\n{errors}");
    }
    assert!(reg.out.menus.is_empty(), "nothing half-registered");
}

/// Bug M3: a press waits in its own menu and runs at that menu's next tick, before `on_tick`; ids not in the
/// layout are refused.
#[test]
fn a_press_runs_at_its_menus_next_tick_before_on_tick() {
    let log = Log::default();
    let def = polisher("menu_press", &log);
    let s = scene("weld_menu_press");
    let mut menu = open(&def, &s);
    let mut other = open(&def, &s);
    put(&menu, 0, ItemStack::with_count(&vanilla_items::DIAMOND, 3));
    assert!(!menu.click_menu_button(2, &s.player), "only the layout's buttons");
    assert!(!menu.click_menu_button(-1, &s.player));
    assert!(menu.click_menu_button(0, &s.player));
    assert!(log.lock().unwrap().is_empty(), "not at once");
    other.on_tick(&s.player);
    assert_eq!(*log.lock().unwrap(), ["tick"], "the other menu has no press");
    menu.on_tick(&s.player);
    assert_eq!(*log.lock().unwrap(), ["tick", "button polish", "tick"]);
    assert_eq!(slot(&menu, 0).count(), 0);
    assert_eq!((slot(&menu, 1).count(), slot(&menu, 1).item.key.to_string() == "minecraft:emerald"), (3, true));
    assert_eq!(kind(&menu).data[0].get(menu.behavior()), 60, "set_data keeps within the max");
}

/// Bug P1: at most `MAX_PENDING` presses wait.
#[test]
fn presses_beyond_the_cap_are_dropped() {
    let log = Log::default();
    let def = polisher("menu_cap", &log);
    let s = scene("weld_menu_cap");
    let mut menu = open(&def, &s);
    for _ in 0..MAX_PENDING {
        assert!(menu.click_menu_button(1, &s.player));
    }
    assert!(!menu.click_menu_button(1, &s.player));
    menu.on_tick(&s.player);
    assert_eq!(log.lock().unwrap().iter().filter(|l| *l == "button other").count(), MAX_PENDING);
}

/// Bug M8: a press just before closing runs before the items go back; the polished output comes back.
#[test]
fn a_press_just_before_closing_runs_before_the_items_go_back() {
    let log = Log::default();
    let def = polisher("menu_close", &log);
    let s = scene("weld_menu_close");
    let mut menu = open(&def, &s);
    put(&menu, 0, ItemStack::with_count(&vanilla_items::DIAMOND, 2));
    assert!(menu.click_menu_button(0, &s.player));
    menu.removed(&s.player);
    assert_eq!(*log.lock().unwrap(), ["button polish"], "no on_tick on close");
    assert_eq!(count_in_inventory(&s.player, "minecraft:emerald"), 2, "polished, then returned");
    assert_eq!(count_in_inventory(&s.player, "minecraft:diamond"), 0);
}

/// Bugs M7 and M8: out of reach, or with its block gone, the menu is invalid, and a press waiting when it
/// closes is dropped; the items still go back, unpolished.
#[test]
fn an_invalid_menu_drops_its_presses_and_returns_the_items() {
    let log = Log::default();
    let def = polisher("menu_reach", &log);
    let s = scene("weld_menu_reach");
    let mut menu = open(&def, &s);
    assert!(menu.still_valid(&s.player));
    s.player.base().set_position_local(DVec3::new(40.5, 65.0, 0.5));
    assert!(!menu.still_valid(&s.player), "out of reach");
    s.player.base().set_position_local(DVec3::new(0.5, 65.0, 1.5));
    assert!(menu.still_valid(&s.player));
    assert!(s._world.world.set_block(s.pos, vanilla_blocks::AIR.default_state(), UpdateFlags::UPDATE_ALL));
    assert!(!menu.still_valid(&s.player), "the block is gone");
    put(&menu, 0, ItemStack::with_count(&vanilla_items::DIAMOND, 2));
    assert!(menu.click_menu_button(0, &s.player));
    menu.removed(&s.player);
    assert!(log.lock().unwrap().is_empty());
    assert_eq!(count_in_inventory(&s.player, "minecraft:diamond"), 2);
}

/// Bug F1: a switched-off mod's menus are invalid (SteelMC closes them) and run nothing.
#[test]
fn a_switched_off_mods_menu_is_invalid_and_runs_nothing() {
    let log = Log::default();
    let def = polisher("menu_off", &log);
    let s = scene("weld_menu_off");
    let mut menu = open(&def, &s);
    assert!(menu.click_menu_button(0, &s.player));
    def.owner.fail("a test", "switched off on purpose");
    assert!(!menu.still_valid(&s.player));
    menu.removed(&s.player);
    assert!(log.lock().unwrap().is_empty());
}

/// Moves are atomic: `move_items` all or nothing, `insert` returns what didn't fit, `remove` how many went.
#[test]
fn slot_moves_are_each_all_or_nothing() {
    let mut registry = Registry::new_vanilla();
    let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
    reg.owner = "menu_moves";
    let results = Log::default();
    let r = Arc::clone(&results);
    let _ = reg
        .menu("moves")
        .slot("a", 10, 10)
        .slot("b", 30, 10)
        .button("go", 60, 10, 20, 20)
        .on_button(move |ctx, _| {
            let mut out = r.lock().unwrap();
            out.push(format!("insert {}", ctx.insert("a", "minecraft:diamond", 70)));
            out.push(format!("move {}", ctx.move_items("a", "b", 65)));
            out.push(format!("move {}", ctx.move_items("a", "b", 10)));
            out.push(format!("insert {}", ctx.insert("b", "minecraft:emerald", 1)));
            out.push(format!("remove {}", ctx.remove("a", 100)));
            out.push(format!("counts {} {}", ctx.count("a"), ctx.count("b")));
            out.push(format!("item {}", ctx.item("b").item()));
        })
        .register();
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let def = Arc::clone(&reg.out.menus[0]);
    let s = scene("weld_menu_moves");
    let mut menu = build(def, &s.player.inventory, 1, None, None, None, s.player.gameprofile.id());
    assert!(menu.click_menu_button(0, &s.player));
    menu.on_tick(&s.player);
    assert_eq!(
        *results.lock().unwrap(),
        ["insert 6", "move false", "move true", "insert 1", "remove 54", "counts 0 10", "item minecraft:diamond"]
    );
}
