//! Blocks that keep items and numbers (step9f.md, bugs F1 to F5, F8).

use std::sync::{Arc, mpsc};
use std::time::Duration;

use glam::DVec3;
use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_registry::blocks::BlockRef;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::item_stack::ItemStack;
use steel_registry::{REGISTRY, Registry, RegistryExt as _, init_vanilla_registry, vanilla_blocks, vanilla_damage_types, vanilla_items};
use steel_utils::types::{InteractionHand, UpdateFlags};
use steel_utils::{BlockPos, ChunkPos, Direction, Downcast as _, Identifier};

use super::{Kept, KeptStore, WeldBlockEntity};
use crate::behavior::{BLOCK_BEHAVIORS, BlockHitResult, InventoryAccess, init_behaviors};
use crate::block_entity::{BlockEntity as _, SharedBlockEntity, init_block_entities};
use crate::entity::Entity as _;
use crate::entity::damage::DamageSource;
use crate::entity::entities::ItemEntity;
use crate::inventory::container::Container as _;
use crate::inventory::menu::Menu;
use crate::mods::weld_api::Registrar;
use crate::mods::weld_api::hooks::{Hand, Hook, ModRef, Pos, State, Used};
use crate::mods::weld_api::loot::Loot;
use crate::mods::weld_api::menus::{Fill, build, mark_with_client};
use crate::player::Player;
use crate::test_support::{TestPlayerBuilder, TestWorld, dropped_items, fresh_test_world, insert_ready_full_chunk};
use crate::world::World;

/// `weld_test_kept:box`: a screen with two slots and a bar, and a slot and a number only the block has.
/// `weld_test_kept:other` keeps the same screen.
pub(crate) fn register_test_blocks(reg: &mut Registrar<'_>) {
    reg.owner = "weld_test_kept";
    let screen = reg
        .menu("box")
        .slot("input", 20, 20)
        .slot("output", 50, 20)
        .take_only()
        .player_inventory(8, 84)
        .shift_click("input", "player", Fill::Forward)
        .shift_click("player", "input", Fill::Forward)
        .progress("bar", 80, 20, 24, 17, "minecraft:container/furnace/burn_progress")
        .max(100)
        .button("work", 20, 50, 20, 20)
        .button("look", 50, 50, 20, 20)
        .button("vanish", 80, 50, 20, 20)
        .on_button(|ctx, button| match button {
            "work" => {
                ctx.move_items("input", "output", 1);
                ctx.set_data("bar", ctx.data("bar") + 10);
            }
            "look" => {
                let _ = (ctx.item("input"), ctx.count("output"), ctx.data("bar"));
                ctx.remove("output", 0);
                ctx.set_data("bar", ctx.data("bar"));
            }
            _ => {
                ctx.insert("output", "minecraft:diamond", 1);
                ctx.world().set_block(ctx.pos().expect("a kept screen has a block"), State::of("minecraft:air").expect("air"));
            }
        })
        .register();
    let kept = reg
        .block("box")
        .copy_of("minecraft:stone")
        .drops(Loot::itself())
        .keeps(screen)
        .slot("buffer")
        .accepts("minecraft:coal")
        .number("uses", 1000)
        .on_used(|ctx| {
            let kept = ctx.kept().expect("it keeps something");
            kept.set_data("uses", kept.data("uses") + 1);
            if ctx.held().is("minecraft:stick") { Used::Handled } else { Used::Pass }
        })
        .on_neighbor_changed(|ctx| {
            ctx.kept().expect("it keeps something").insert("buffer", "minecraft:coal", 1);
        })
        .on_scheduled_tick(|ctx| {
            ctx.kept().expect("it keeps something").move_items("buffer", "output", 1);
        })
        .register();
    reg.block_item(kept);
    // Works: two items in, a diamond out, one a tick; asleep when it can't.
    let _ = reg
        .block("mill")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .slot("in")
        .slot("out")
        .take_only()
        .number("ticks", 1_000_000)
        .number("seen", 100)
        .on_block_tick(|ctx| {
            ctx.set_data("ticks", ctx.data("ticks") + 1);
            ctx.set_data("seen", ctx.viewers());
            if !ctx.convert("in", 2, "out", "minecraft:diamond", 1) {
                ctx.sleep();
            }
        })
        .register();
    // Keeps nothing, so it has a block entity only to work: every third tick it adds to the block above.
    let _ = reg
        .block("clock")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .on_block_tick(|ctx| {
            let mut above = ctx.pos();
            above.y += 1;
            let next = if ctx.block_at(above).is("minecraft:gold_block") { "minecraft:iron_block" } else { "minecraft:gold_block" };
            ctx.world().set_block(above, State::of(next).expect("vanilla"));
            ctx.sleep_for(3);
        })
        .register();
    // Works every tick, with a screen that changes the same number: neither may lose a step.
    let counter = reg
        .menu("counter")
        .slot("item", 20, 20)
        .progress("count", 80, 20, 24, 17, "minecraft:container/furnace/burn_progress")
        .max(30_000)
        .button("add", 20, 50, 20, 20)
        .on_button(|ctx, _| ctx.set_data("count", ctx.data("count") + 1))
        .register();
    let _ = reg
        .block("counter")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .keeps(counter)
        .on_block_tick(|ctx| {
            ctx.set_data("count", ctx.data("count") + 1);
            ctx.set_signal(Some(ctx.data("count") % 16));
        })
        .register();
    // Works, and changes nothing a neighbour sees.
    let _ = reg
        .block("silent_counter")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .keeps(counter)
        .on_block_tick(|ctx| ctx.set_data("count", ctx.data("count") + 1))
        .register();
    let _ = reg.block("other").copy_of("minecraft:stone").drops(Loot::nothing()).keeps(screen).register();
    // A chest whose item keeps what's in it.
    let grid = reg
        .menu("crate")
        .slots("items", 8, 18, 9, 3)
        .player_inventory(8, 84)
        .shift_click("items", "player", Fill::Backward)
        .shift_click("player", "items", Fill::Forward)
        .button("stash", 60, 2, 40, 14)
        .on_button(|ctx, _| {
            ctx.put_held("items", 64);
        })
        .register();
    let crate_block =
        reg.block("crate").copy_of("minecraft:stone").drops(Loot::itself()).keeps(grid).number("charge", 100).keeps_items_when_broken().register();
    reg.block_item(crate_block);
    reg.keep_in("minecraft:fletching_table", grid);
    // Gives and takes, and pulls from one above it. `hello_wasm` has the same.
    let charge = reg.item_data::<i32>("charge");
    let _ = reg
        .block("depot")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .slots("items", 4)
        .slot("out")
        .take_only()
        .slot("coal")
        .accepts("minecraft:coal")
        .number("heat", 10_000)
        .number("power", 100)
        .on_used(move |ctx| {
            let kept = ctx.kept().expect("it keeps something");
            // Values on items (step 9k-1): a slot's at once, the hand's after the hook.
            if ctx.held().is("minecraft:feather") {
                let had = charge.get(&kept.item("coal"));
                match had {
                    None => {
                        kept.insert_item("coal", crate::mods::weld_api::values::Item::new("minecraft:coal").count(2).with(&charge, 1));
                    }
                    Some(3) => kept.remove_value("coal", &charge),
                    Some(n) => kept.set_value("coal", &charge, n + 1),
                }
                charge.set(&ctx.held(), had.unwrap_or(0) * 10);
                return Used::Handled;
            }
            let moved = if ctx.held().is("minecraft:stick") { ctx.give("items", 10) } else { ctx.put_held("items", 5) };
            let cooked = kept.cooked("smelting", "items").map_or(0, |c| c.ticks + c.count + c.item.len() as i32);
            kept.set_data("heat", 1000 * moved + cooked + kept.fuel_ticks("items") + kept.slots("items").len() as i32);
            kept.send_to_viewers("used", b"x");
            ctx.play_sound("minecraft:ui.button.click");
            Used::Handled
        })
        .on_block_tick(|ctx| {
            let (world, at) = (ctx.world(), ctx.pos());
            let above = Pos { y: at.y + 1, ..at };
            if world.number(above, "power").is_some() {
                world.move_items(above, at, None, 3);
                world.move_number(above, at, "power", 5);
            }
            ctx.sleep_for(4);
        })
        .register();
    // Shows two of its four slots.
    let _ = reg.block("pedestal").copy_of("minecraft:stone").drops(Loot::nothing()).slot("item").slot("secret").slots("more", 2)
        .shows("item", 0.5, 1.0, 0.5).size(0.75).spins().shows("more.1", 0.25, 1.0, 0.5).flat().register();
}

fn block(name: &'static str) -> BlockRef {
    REGISTRY.blocks.by_key(&Identifier::new_static("weld_test_kept", name)).expect("registered by register_test_blocks")
}

struct Scene {
    world: TestWorld,
    player: Arc<Player>,
    pos: BlockPos,
}

/// A world with a box in it and a player next to it.
fn scene(name: &'static str) -> Scene {
    init_vanilla_registry();
    init_behaviors();
    init_block_entities();
    let world = fresh_test_world(name);
    let pos = BlockPos::new(4, 64, 4);
    insert_ready_full_chunk(&world.world, ChunkPos::from_block_pos(pos));
    place(&world.world, pos, block("box"));
    let player = player(&world.world, "Keeper", 1);
    Scene { world, player, pos }
}

fn player(world: &Arc<World>, name: &str, id: i32) -> Arc<Player> {
    let player = TestPlayerBuilder::new(Arc::clone(world), name, id).build();
    player.base().set_position_local(DVec3::new(4.5, 65.0, 5.5));
    player.set_client_loaded(true);
    player
}

fn place(world: &Arc<World>, pos: BlockPos, block: BlockRef) {
    assert!(world.set_block(pos, block.default_state(), UpdateFlags::UPDATE_ALL));
}

impl Scene {
    fn entity(&self) -> SharedBlockEntity {
        self.world.world.get_block_entity(self.pos).expect("a box has a block entity")
    }
    fn store(&self) -> Arc<KeptStore> {
        KeptStore::at(&self.world.world, self.pos).expect("a box keeps something")
    }
    /// The box's screen, as `open` builds it.
    fn menu(&self, player: &Player) -> Menu {
        let store = self.store();
        let menu = super::KeptBlock::of(block("box")).and_then(|b| b.menu).expect("a box keeps a screen");
        let def = Arc::clone(&crate::mods::weld_api::registered().expect("registered").menus[menu]);
        build(def, &player.inventory, 1, Some((self.pos, block("box"))), Some(store), None, player.gameprofile.id())
    }
    fn put(&self, slot: usize, stack: ItemStack) {
        self.store().items.lock().set_item(slot, stack);
    }
    /// The counts of input, output and buffer.
    fn counts(&self) -> [i32; 3] {
        counts(&self.store())
    }
    /// Forgets the unsaved mark; `dirty` tells whether something set it again.
    fn clean(&self) {
        self.world.world.chunk_map.with_full_chunk(ChunkPos::from_block_pos(self.pos), |c| c.common().clear_dirty()).expect("loaded");
    }
    fn dirty(&self) -> bool {
        self.world.world.chunk_map.with_full_chunk(ChunkPos::from_block_pos(self.pos), |c| c.common().is_dirty()).expect("loaded")
    }
    /// Right-clicks the box, as SteelMC does.
    fn use_it(&self, player: &Player) {
        use_at(&self.world.world, self.pos, player);
    }
    /// The items on the ground around the box, as "count item", sorted.
    fn dropped(&self) -> Vec<String> {
        let mut out: Vec<String> = dropped_items(&self.world.world, self.pos.get_center())
            .iter()
            .filter_map(|e| e.downcast_ref::<ItemEntity>().map(ItemEntity::get_item))
            .map(|s| format!("{} {}", s.count(), s.item.key.path))
            .collect();
        out.sort();
        out
    }
}

fn counts(store: &KeptStore) -> [i32; 3] {
    let items = store.items.lock();
    [0, 1, 2].map(|i| items.get_item(i).count())
}

fn use_at(world: &Arc<World>, pos: BlockPos, player: &Player) {
    let state = world.get_block_state(pos);
    let hit = BlockHitResult {
        location: pos.get_center(),
        direction: Direction::Up,
        block_pos: pos,
        miss: false,
        inside: false,
        world_border_hit: false,
    };
    let mut inv = InventoryAccess::new(Arc::clone(&player.inventory), InteractionHand::MainHand);
    let behavior = BLOCK_BEHAVIORS.get_behavior(state.get_block());
    let result = behavior.use_item_on(state, world, pos, player, InteractionHand::MainHand, &hit, &mut inv);
    if matches!(result, crate::behavior::InteractionResult::TryEmptyHandInteraction) {
        behavior.use_without_item(state, world, pos, player, &hit, &mut inv);
    }
}

fn hold(player: &Player, stack: ItemStack) {
    player.inventory.lock().set_selected_item(stack);
}

fn press(menu: &mut Menu, button: i32, player: &Player) {
    assert!(menu.click_menu_button(button, player));
    menu.on_tick(player);
}

#[test]
fn changes_mark_the_chunk_unsaved_and_reads_dont() {
    let s = scene("weld_kept_dirty");
    s.put(0, ItemStack::with_count(&vanilla_items::STONE, 5));
    let mut menu = s.menu(&s.player);

    s.clean();
    press(&mut menu, 1, &s.player);
    menu.on_tick(&s.player);
    assert!(!s.dirty(), "looking isn't a change");
    press(&mut menu, 0, &s.player);
    assert!(s.dirty(), "bug F1: a button's changes are saved");
    assert_eq!(s.counts(), [4, 1, 0]);
    assert_eq!(s.store().numbers(), [10, 0]);

    // A number alone.
    s.clean();
    hold(&s.player, ItemStack::new(&vanilla_items::STICK));
    s.use_it(&s.player);
    assert_eq!(s.store().numbers(), [10, 1]);
    assert!(s.dirty(), "bug F1: numbers too");

    // The other hooks reach it as well.
    s.clean();
    place(&s.world.world, s.pos.offset(1, 0, 0), &vanilla_blocks::STONE);
    s.clean();
    let state = s.world.world.get_block_state(s.pos);
    BLOCK_BEHAVIORS.get_behavior(state.get_block()).tick(state, &s.world.world, s.pos);
    assert_eq!(s.counts(), [4, 1, 1], "coal doesn't go on the output's stone: all or nothing");
    assert!(!s.dirty(), "nothing moved");
}

#[test]
fn a_kept_screen_leaves_its_items_in_the_block() {
    let s = scene("weld_kept_close");
    let mut menu = s.menu(&s.player);
    s.put(0, ItemStack::with_count(&vanilla_items::STONE, 5));
    menu.removed(&s.player);
    assert_eq!(s.counts(), [5, 0, 0], "bug F2: closing takes nothing out");
    let inventory = s.player.inventory.lock();
    assert!((0..36).all(|i| inventory.get_item(i).is_empty()), "and gives nothing");
    drop(inventory);

    // A press waiting when the screen closes still runs, on the block's own slots.
    let mut menu = s.menu(&s.player);
    assert!(menu.click_menu_button(0, &s.player));
    menu.removed(&s.player);
    assert_eq!(s.counts(), [4, 1, 0]);
}

#[test]
fn two_players_see_the_same_slots_and_bars() {
    let s = scene("weld_kept_two");
    let other = player(&s.world.world, "Friend", 2);
    let (mut mine, mut theirs) = (s.menu(&s.player), s.menu(&other));
    s.put(0, ItemStack::with_count(&vanilla_items::STONE, 5));
    press(&mut mine, 0, &s.player);
    theirs.on_tick(&other);
    let bar = |m: &Menu| m.kind().downcast_ref::<crate::mods::weld_api::menus::WeldMenuKind>().expect("a Weld menu").bars(m.behavior());
    assert_eq!((bar(&mine), bar(&theirs)), (vec![10], vec![10]));
    press(&mut theirs, 0, &other);
    assert_eq!((s.counts(), s.store().numbers()), ([3, 2, 0], vec![20, 0]));
}

#[test]
fn chunk_packets_dont_name_the_block_entity() {
    let s = scene("weld_kept_packet");
    let chest = s.pos.offset(2, 0, 0);
    place(&s.world.world, chest, &vanilla_blocks::CHEST);
    let sent = s.world.world.chunk_map.with_full_chunk(ChunkPos::from_block_pos(s.pos), |c| c.extract_chunk_data()).expect("loaded");
    assert_eq!(sent.block_entities.len(), 1, "bug F4: only the chest; clients don't know `weld:block`");
    assert!(s.entity().get_update_tag().is_none(), "and no update packet either");
}

#[test]
fn a_gone_blocks_screen_and_hooks_do_nothing() {
    let s = scene("weld_kept_gone");
    s.put(0, ItemStack::with_count(&vanilla_items::STONE, 5));
    let old = s.store();
    let mut menu = s.menu(&s.player);
    assert!(menu.still_valid(&s.player));
    // Broken, and the same block put back (bug F5).
    place(&s.world.world, s.pos, &vanilla_blocks::AIR);
    place(&s.world.world, s.pos, block("box"));
    assert_eq!(s.dropped(), ["5 stone"], "what was in it dropped once");
    assert!(!menu.still_valid(&s.player), "another box isn't this one: SteelMC refuses its clicks and closes it");
    press(&mut menu, 0, &s.player);
    menu.removed(&s.player);
    assert_eq!(counts(&old), [0, 0, 0]);
    assert_eq!((s.counts(), s.store().numbers()), ([0, 0, 0], vec![0, 0]), "the new box is untouched");
    let storage = old.container.container_id();
    let guard = crate::inventory::lock::ContainerLockGuard::lock_storage(&[old.container.clone()]);
    assert!(Kept::new(Arc::clone(&old.layout), Some(Arc::clone(&old)), storage, guard, &[0, 0]).is_none(), "nor is it lent");
}

#[test]
fn a_button_may_remove_its_own_block() {
    let s = scene("weld_kept_vanish");
    // A comparator beside it is asked to read it again while it goes (bug F3).
    place(&s.world.world, s.pos.offset(1, -1, 0), &vanilla_blocks::STONE);
    place(&s.world.world, s.pos.offset(1, 0, 0), &vanilla_blocks::COMPARATOR);
    s.world.world.chunk_map.with_full_chunk(ChunkPos::from_block_pos(s.pos), |_| ()).expect("loaded");
    s.put(2, ItemStack::empty());
    let mut menu = s.menu(&s.player);
    assert!(menu.click_menu_button(2, &s.player));
    assert!(menu.click_menu_button(2, &s.player));
    menu.on_tick(&s.player);
    assert!(s.world.world.get_block_state(s.pos).is_air());
    assert_eq!(s.dropped(), ["1 diamond"], "the second press found no block");
}

#[test]
fn slots_and_numbers_are_saved_by_name_and_lost_ones_stay() {
    let s = scene("weld_kept_save");
    s.put(0, ItemStack::with_count(&vanilla_items::STONE, 5));
    hold(&s.player, ItemStack::new(&vanilla_items::STICK));
    s.use_it(&s.player);
    let entity = s.entity();
    let saved = entity.save_custom_only();
    entity.load_with_owned_components(&saved).expect("reads back");
    assert_eq!((s.counts(), s.store().numbers()), ([5, 0, 0], vec![0, 1]));

    // As an older version of the mod left it: a slot and a number it no longer has, one it has twice, a number past its max.
    let entry = |slot: &str, at: i32, item: &str, n: i32| {
        let mut stack = NbtCompound::new();
        stack.insert("id", item);
        stack.insert("count", n);
        let mut e = NbtCompound::new();
        e.insert("slot", slot);
        e.insert("at", at);
        e.insert("item", stack);
        e
    };
    let mut old = NbtCompound::new();
    let slots = vec![
        entry("output", 0, "minecraft:gold_ingot", 3),
        entry("fuel", 0, "minecraft:coal", 7),
        entry("output", 1, "minecraft:emerald", 2),
        entry("output", 0, "minecraft:apple", 1),
    ];
    old.insert("slots", NbtTag::List(NbtList::Compound(slots)));
    let mut numbers = NbtCompound::new();
    numbers.insert("bar", 4000);
    numbers.insert("heat", 9);
    old.insert("numbers", numbers);
    entity.load_with_owned_components(&old).expect("reads");
    assert_eq!((s.counts(), s.store().numbers()), ([0, 3, 0], vec![100, 0]));
    // Kept through another save, and dropped with the block (bug F8).
    let again = entity.save_custom_only();
    entity.load_with_owned_components(&again).expect("reads back");
    place(&s.world.world, s.pos, &vanilla_blocks::AIR);
    assert_eq!(s.dropped(), ["1 apple", "2 emerald", "3 gold_ingot", "7 coal"]);
}

#[test]
fn breaking_drops_the_block_and_what_it_keeps_once() {
    let s = scene("weld_kept_break");
    s.put(0, ItemStack::with_count(&vanilla_items::STONE, 5));
    s.put(2, ItemStack::with_count(&vanilla_items::COAL, 2));
    s.player.block_breaking.lock().destroy_block(&s.player, &s.world.world, s.pos);
    assert!(s.world.world.get_block_state(s.pos).is_air());
    assert_eq!(s.dropped(), ["1 box", "2 coal", "5 stone"]);
}

#[test]
fn using_it_opens_its_screen_unless_the_mod_took_the_click() {
    let s = scene("weld_kept_use");
    s.use_it(&s.player);
    assert!(!s.player.has_container_open(), "no Weld Client: a chat line instead");
    mark_with_client(s.player.gameprofile.id());
    hold(&s.player, ItemStack::new(&vanilla_items::STICK));
    s.use_it(&s.player);
    assert!(!s.player.has_container_open(), "`on_used` answered Handled");
    hold(&s.player, ItemStack::empty());
    s.use_it(&s.player);
    assert!(s.player.has_container_open());
    s.player.do_close_container();
    assert_eq!(s.store().numbers(), [0, 3], "each use counted once");
    let entity = s.entity();
    let entity = entity.downcast_ref::<WeldBlockEntity>().expect("a box");
    assert!(entity.as_nameable().is_some() && entity.container_ref().is_some());
}

#[test]
fn blocks_that_share_a_screen_keep_their_own_items() {
    let s = scene("weld_kept_share");
    let beside = s.pos.offset(0, 0, -1);
    place(&s.world.world, beside, block("other"));
    let other = KeptStore::at(&s.world.world, beside).expect("it keeps the screen too");
    s.put(0, ItemStack::with_count(&vanilla_items::STONE, 5));
    assert!(other.items.lock().items.iter().all(ItemStack::is_empty));
    assert_eq!((other.layout.slots.len(), s.store().layout.slots.len()), (2, 3));
    use crate::inventory::container::Container as _;
    let container = s.store();
    let container = container.items.lock();
    let takes = |slot, item| container.can_place_item(slot, &ItemStack::new(item));
    assert!(takes(0, &vanilla_items::STONE) && !takes(1, &vanilla_items::STONE), "the screen's rules");
    assert!(takes(2, &vanilla_items::COAL) && !takes(2, &vanilla_items::STONE), "the block's own");
}

/// Two threads, one using the box (its container, then the player's inventory) while the other hurts the player with a
/// handler that reads the held item (bug F3). They'd wait for each other forever if a handler locked an inventory.
#[test]
fn using_a_block_while_being_hurt_never_hangs() {
    use crate::mods::weld_api::events::{Events, Verdict, set_test_events};
    let s = scene("weld_kept_threads");
    hold(&s.player, ItemStack::new(&vanilla_items::STICK));
    let (done, finished) = mpsc::channel();
    let (world, pos) = (Arc::clone(&s.world.world), s.pos);
    let user = Arc::clone(&s.player);
    let sent = done.clone();
    std::thread::spawn(move || {
        for _ in 0..10_000 {
            use_at(&world, pos, &user);
        }
        let _ = sent.send(());
    });
    let hurt = Arc::clone(&s.player);
    std::thread::spawn(move || {
        let mut events = Events::default();
        events.entity_damage.push((
            ModRef::of("weld_test_kept"),
            Hook::Native(Arc::new(|ev: &crate::mods::weld_api::events_ii::DamageEvent<'_>| {
                assert!(ev.entity().main_hand() == "minecraft:stick");
                Verdict::Allow
            })),
        ));
        let _events = set_test_events(events);
        let source = DamageSource::environment(&vanilla_damage_types::GENERIC);
        let events = crate::mods::weld_api::events::events().expect("set above");
        for _ in 0..10_000 {
            assert!(events.entity_damage(&*hurt, &source, &mut 1.0));
        }
        let _ = done.send(());
    });
    for _ in 0..2 {
        finished.recv_timeout(Duration::from_secs(60)).expect("a thread failed, or the two wait for each other forever");
    }
    assert_eq!(s.store().numbers()[1], 1000, "10,000 uses, kept within its max");
}

#[test]
fn mistakes_in_what_a_block_keeps_are_reported() {
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "t";
    let a = reg.menu("a").slot("in", 10, 10).register();
    let ticking = reg.menu("ticking").slot("in", 10, 10).on_tick(|_| {}).register();
    let _ = reg.block("two").copy_of("minecraft:stone").drops(Loot::nothing()).keeps(a).keeps(ticking).register();
    let _ = reg.block("ticks").copy_of("minecraft:stone").drops(Loot::nothing()).keeps(ticking).register();
    let _ = reg
        .block("names")
        .copy_of("minecraft:stone")
        .drops(Loot::nothing())
        .keeps(a)
        .slot("in")
        .slot("Bad")
        .slot("x")
        .accepts("minecraft:no_such_item")
        .number("n", 0)
        .take_only()
        .register();
    let errors = reg.errors.join("\n");
    for expected in [
        "block \"t:two\": keeps more than one screen",
        "block \"t:ticks\": keeps the screen t:ticking, which has an on_tick",
        "two of its slots and numbers are named \"in\"",
        "\"Bad\" is not a valid name",
        "slot \"x\": \"minecraft:no_such_item\" is not an item",
        "number \"n\": its max 0 is not 1 or more",
        "take_only goes right after a slot",
    ] {
        assert!(errors.contains(expected), "missing {expected:?} in:\n{errors}");
    }
}

// ---- Working (bugs F3, F6, F7, F20) ----

/// A block of the test mod beside the scene's box.
fn put_block(s: &Scene, name: &'static str) -> (BlockPos, Arc<KeptStore>) {
    let pos = s.pos.offset(0, 0, 2);
    place(&s.world.world, pos, block(name));
    (pos, KeptStore::at(&s.world.world, pos).expect("it has a block entity"))
}

fn run_ticks(world: &Arc<World>, ticks: usize) {
    for _ in 0..ticks {
        world.block_entity_tickers().tick(world, true);
    }
}

fn mill_counts(store: &KeptStore) -> [i32; 2] {
    let items = store.items.lock();
    [0, 1].map(|i| items.get_item(i).count())
}

#[test]
fn a_block_works_while_it_has_something_to_do_and_sleeps_after() {
    let s = scene("weld_kept_work");
    let world = &s.world.world;
    let (pos, store) = put_block(&s, "mill");
    run_ticks(world, 5);
    assert_eq!(store.numbers(), [1, 0], "nothing to do: asleep after its first tick");

    // Any change to its items by SteelMC (a hopper, a screen) wakes it (bug F6).
    store.items.lock().set_item(0, ItemStack::with_count(&vanilla_items::STONE, 5));
    run_ticks(world, 10);
    assert_eq!((mill_counts(&store), store.numbers()), ([1, 2], vec![4, 0]), "two diamonds, then it slept");

    // Looking isn't a change, not even through `items_mut`.
    let _ = store.items.lock().items_mut();
    run_ticks(world, 5);
    assert_eq!(store.numbers(), [4, 0]);

    // A neighbour's change, a use and a loaded chunk wake it, once each.
    place(world, pos.offset(1, 0, 0), &vanilla_blocks::STONE);
    run_ticks(world, 3);
    assert_eq!(store.numbers(), [5, 0]);
    use_at(world, pos, &s.player);
    run_ticks(world, 3);
    assert_eq!(store.numbers(), [6, 0]);
    let entity = world.get_block_entity(pos).expect("there");
    entity.load_with_owned_components(&entity.save_custom_only()).expect("reads back");
    run_ticks(world, 3);
    assert_eq!(store.numbers(), [7, 0]);

    // Another hook's change to a number does too; its own, just before sleeping, don't.
    let kept = Kept::lend(world, pos, None).expect("a mill");
    kept.set_data("ticks", 100);
    kept.finish();
    run_ticks(world, 3);
    assert_eq!(store.numbers(), [101, 0]);
}

/// Bug F7: a change between the hook's `sleep()` and the block falling asleep is seen.
#[test]
fn a_change_while_falling_asleep_isnt_missed() {
    let s = scene("weld_kept_wake");
    let (_, store) = put_block(&s, "mill");
    let mut kept = Kept::lend_store(Arc::clone(&store), None).expect("a mill");
    kept.working = true;
    kept.sleep();
    store.wake(); // a neighbour changed, on another thread
    kept.finish();
    assert!(store.due(), "woken while it ran");
    let mut kept = Kept::lend_store(Arc::clone(&store), None).expect("a mill");
    kept.working = true;
    kept.sleep();
    kept.finish();
    assert!(!store.due());
}

#[test]
fn a_block_that_keeps_nothing_can_work_and_wake_by_itself() {
    let s = scene("weld_kept_clock");
    let world = &s.world.world;
    let (pos, _) = put_block(&s, "clock");
    let above = pos.offset(0, 1, 0);
    let mut seen = Vec::new();
    for _ in 0..7 {
        run_ticks(world, 1);
        seen.push(world.get_block_state(above).get_block().key.path.to_string());
    }
    let (gold, iron) = ("gold_block", "iron_block");
    assert_eq!(seen, [gold, gold, gold, iron, iron, iron, gold], "every third tick: its own change beside it doesn't wake it");
}

#[test]
fn sleeping_for_some_ticks_ends_by_itself() {
    let s = scene("weld_kept_nap");
    let (_, store) = put_block(&s, "mill");
    let mut kept = Kept::lend_store(Arc::clone(&store), None).expect("a mill");
    kept.working = true;
    kept.sleep_for(3);
    kept.finish();
    assert_eq!([(); 5].map(|()| store.due()), [false, false, true, true, true], "due on the third tick from then");
}

#[test]
fn an_open_screen_counts_as_a_viewer_until_it_closes() {
    let s = scene("weld_kept_viewers");
    let (mine, theirs) = (s.menu(&s.player), s.menu(&s.player));
    let viewers = || Kept::lend(&s.world.world, s.pos, None).expect("a box").viewers();
    assert_eq!(viewers(), 2);
    drop(mine);
    assert_eq!(viewers(), 1);
    drop(theirs);
    assert_eq!(viewers(), 0);
}

#[test]
fn comparators_read_the_signal_or_how_full_it_is() {
    let s = scene("weld_kept_signal");
    let world = &s.world.world;
    let read = || {
        let state = world.get_block_state(s.pos);
        let behavior = BLOCK_BEHAVIORS.get_behavior(state.get_block());
        assert!(behavior.has_analog_output_signal(state));
        behavior.get_analog_output_signal(state, world, s.pos, Direction::North)
    };
    assert_eq!(read(), 0);
    s.put(0, ItemStack::with_count(&vanilla_items::STONE, 64));
    assert_eq!(read(), 5, "one full slot of three: 1 + 14/3, as a chest");
    let set = |signal| {
        let kept = Kept::lend(world, s.pos, None).expect("a box");
        kept.set_signal(signal);
        kept.finish();
    };
    s.clean();
    set(Some(40));
    assert!(s.dirty(), "saved");
    assert_eq!(read(), 15);
    let entity = s.entity();
    entity.load_with_owned_components(&entity.save_custom_only()).expect("reads back");
    assert_eq!(read(), 15, "after a restart too");
    set(None);
    assert_eq!(read(), 5);
}

#[test]
fn converting_happens_whole_or_not_at_all() {
    let s = scene("weld_kept_convert");
    s.put(0, ItemStack::with_count(&vanilla_items::STONE, 5));
    let convert = |from: &str, n, to: &str, item: &str, m| {
        let kept = Kept::lend(&s.world.world, s.pos, None).expect("a box");
        let done = kept.convert(from, n, to, item, m);
        kept.finish();
        done
    };
    assert!(convert("input", 2, "output", "minecraft:diamond", 60));
    assert_eq!(s.counts(), [3, 60, 0]);
    assert!(!convert("input", 2, "output", "minecraft:diamond", 5), "no room for all five");
    assert!(!convert("input", 4, "buffer", "minecraft:diamond", 1), "too few");
    assert!(!convert("input", 1, "output", "minecraft:emerald", 1), "another item is in the way");
    assert!(!convert("input", -1, "output", "minecraft:diamond", 1));
    assert_eq!(s.counts(), [3, 60, 0], "nothing changed");
    assert!(!convert("input", 1, "input", "minecraft:diamond", 1), "stone is still in the slot");
    assert!(convert("input", 3, "input", "minecraft:diamond", 2), "the same slot, emptied first");
    assert_eq!(s.counts(), [2, 60, 0]);
}

/// Bug F20: blocks placed before their mod gave them something to keep.
#[test]
fn blocks_from_before_get_their_block_entity_when_the_chunk_loads() {
    let s = scene("weld_kept_before");
    let world = &s.world.world;
    let (pos, _) = put_block(&s, "mill");
    let chunk = ChunkPos::from_block_pos(pos);
    let has = |pos| world.chunk_map.with_full_chunk(chunk, |c| c.get_block_entity(pos).is_some()).expect("loaded");
    for p in [pos, s.pos] {
        assert!(world.chunk_map.with_full_chunk(chunk, |c| c.remove_block_entity(p)).expect("loaded"));
        assert!(!has(p));
    }
    world.chunk_map.with_full_chunk(chunk, |c| c.promote_pending_block_entities()).expect("loaded");
    assert!(has(pos) && has(s.pos));
    run_ticks(world, 1);
    assert_eq!(KeptStore::at(world, pos).expect("there").numbers(), [1, 0], "and the mill works");
}

/// Bug F3: the block's tick and a player's screen, on two threads, each adding to the same number.
#[test]
fn a_tick_and_a_screen_dont_lose_each_others_changes() {
    const TIMES: usize = 10_000;
    let s = scene("weld_kept_race");
    let (pos, store) = put_block(&s, "counter");
    let menu = super::KeptBlock::of(block("counter")).and_then(|b| b.menu).expect("it keeps a screen");
    let def = Arc::clone(&crate::mods::weld_api::registered().expect("registered").menus[menu]);
    let mut menu = build(def, &s.player.inventory, 1, Some((pos, block("counter"))), Some(Arc::clone(&store)), None, s.player.gameprofile.id());
    let (world, player) = (Arc::clone(&s.world.world), Arc::clone(&s.player));
    let (done, finished) = mpsc::channel();
    let ticking = std::thread::spawn({
        let done = done.clone();
        move || {
            run_ticks(&world, TIMES);
            let _ = done.send(());
        }
    });
    let pressing = std::thread::spawn(move || {
        for _ in 0..TIMES {
            press(&mut menu, 0, &player);
        }
        let _ = done.send(());
    });
    for _ in 0..2 {
        finished.recv_timeout(Duration::from_secs(60)).expect("bug F3: the tick and the screen wait for each other");
    }
    ticking.join().expect("the ticks ran");
    pressing.join().expect("the presses ran");
    assert_eq!(store.numbers(), [i32::try_from(TIMES * 2).expect("fits")]);
}

/// What 1,000 of them cost a tick. Run with `--ignored --nocapture` on an idle computer.
#[test]
#[ignore = "a measurement"]
fn block_tick_timing() {
    let s = scene("weld_kept_timing");
    let world = &s.world.world;
    let time = |name: &'static str| {
        for i in 0..1000 {
            place(world, BlockPos::new(i % 16, 70 + i / 256, (i / 16) % 16), block(name));
        }
        run_ticks(world, 20);
        let start = std::time::Instant::now();
        run_ticks(world, 1000);
        start.elapsed().as_nanos() / 1_000_000
    };
    let (asleep, silent, signals) = (time("mill"), time("silent_counter"), time("counter"));
    println!("a tick of one block: asleep {asleep} ns, awake {silent} ns, awake and with another comparator signal each time {signals} ns");
}

// ---- Grids, items that stay in, and moving things (9f-4; bugs F8, F12 to F14, F18, F19) ----

fn item_of(block: BlockRef) -> steel_registry::items::ItemRef {
    REGISTRY.items.by_block(block)
}

fn sword() -> ItemStack {
    let mut sword = ItemStack::new(&vanilla_items::DIAMOND_SWORD);
    sword.set_enchantments(&[(Identifier::vanilla_static("sharpness"), 3)], false);
    sword
}

fn all_items(store: &KeptStore) -> Vec<(usize, i32, String)> {
    let items = store.items.lock();
    (0..items.get_container_size()).filter(|&i| !items.get_item(i).is_empty()).map(|i| (i, items.get_item(i).count(), items.get_item(i).item.key.path.to_string())).collect()
}

fn set(store: &KeptStore, slot: usize, stack: ItemStack) {
    store.items.lock().set_item(slot, stack);
}

/// The stacks on the ground around `pos`, taken away.
fn pick_up(world: &Arc<World>, pos: BlockPos) -> Vec<ItemStack> {
    let mut out = Vec::new();
    for e in dropped_items(world, pos.get_center()) {
        if let Some(item) = e.downcast_ref::<ItemEntity>() {
            out.push(item.get_item());
        }
        e.set_removed(crate::entity::RemovalReason::Discarded);
    }
    out
}

/// A filled crate: a named sword in the first slot, 40 coal in the last, 7 on its number, a signal of 9.
fn filled_crate(s: &Scene) -> (BlockPos, Arc<KeptStore>) {
    let (pos, store) = put_block(s, "crate");
    set(&store, 0, sword());
    set(&store, 26, ItemStack::with_count(&vanilla_items::COAL, 40));
    let kept = Kept::lend(&s.world.world, pos, None).expect("a crate");
    kept.set_data("charge", 7);
    kept.set_signal(Some(9));
    kept.finish();
    (pos, store)
}

#[test]
fn a_crates_item_holds_what_was_in_it_however_it_goes() {
    let s = scene("weld_crate_breaks");
    let world = &s.world.world;
    let creative = player(world, "Maker", 9);
    creative.restore_game_modes(steel_utils::types::GameType::Creative, None);
    let ways: [(&str, &dyn Fn(BlockPos)); 5] = [
        ("mined", &|pos| {
            s.player.block_breaking.lock().destroy_block(&s.player, world, pos);
        }),
        ("mined in creative", &|pos| {
            creative.block_breaking.lock().destroy_block(&creative, world, pos);
        }),
        ("destroyed", &|pos| {
            world.destroy_block(pos, true);
        }),
        ("destroyed without drops", &|pos| {
            world.destroy_block(pos, false);
        }),
        ("replaced", &|pos| place(world, pos, &vanilla_blocks::STONE)),
    ];
    for (way, go) in ways {
        let (pos, _) = filled_crate(&s);
        go(pos);
        let drops = pick_up(world, pos);
        assert_eq!(drops.len(), 1, "bug F18, {way}: one item, with everything in it: {drops:?}");
        let crate_item = &drops[0];
        assert_eq!((crate_item.item.key.path.as_ref(), crate_item.count(), crate_item.max_stack_size()), ("crate", 1, 1), "{way}");
        // Placed again, as `BlockItem` does.
        place(world, pos, block("crate"));
        let entity = world.get_block_entity(pos).expect("a crate");
        entity.apply_components_from_item_stack(crate_item);
        let store = KeptStore::at(world, pos).expect("a crate");
        assert_eq!(all_items(&store), [(0, 1, "diamond_sword".to_owned()), (26, 40, "coal".to_owned())], "{way}");
        assert!(super::same_stack(store.items.lock().get_item(0), &sword()), "its enchantment too");
        assert_eq!((store.numbers(), analog(world, pos)), (vec![7], 9), "{way}");
        // Picked in creative with Ctrl: the same item.
        let components = entity.collect_components();
        assert!(components.has(super::CONTAINER) && components.has(super::CUSTOM_DATA));
        place(world, pos, &vanilla_blocks::AIR);
        pick_up(world, pos);
    }
}

fn analog(world: &Arc<World>, pos: BlockPos) -> i32 {
    super::analog_signal(world, pos)
}

#[test]
fn an_empty_crate_is_a_plain_item() {
    let s = scene("weld_crate_empty");
    let world = &s.world.world;
    let (pos, _) = put_block(&s, "crate");
    s.player.block_breaking.lock().destroy_block(&s.player, world, pos);
    let drops = pick_up(world, pos);
    assert_eq!(drops.len(), 1);
    assert!(super::same_stack(&drops[0], &ItemStack::new(item_of(block("crate")))), "it stacks with new ones");
}

/// Bug F8 for a crate as an item: its mod dropped or reordered slots while it lay in a chest.
#[test]
fn a_crates_item_from_an_older_version_loses_nothing() {
    let s = scene("weld_crate_old");
    let world = &s.world.world;
    let (pos, _) = filled_crate(&s);
    place(world, pos, &vanilla_blocks::AIR);
    let mut old = pick_up(world, pos).remove(0);
    let mut custom = NbtCompound::new();
    let mut data = NbtCompound::new();
    let mut names = vec!["items.3".to_owned()];
    names.extend((1..27).map(|i| format!("gone.{i}")));
    data.insert("slots", NbtTag::List(NbtList::String(names.into_iter().map(Into::into).collect())));
    let mut numbers = NbtCompound::new();
    numbers.insert("charge", 5000);
    data.insert("numbers", numbers);
    custom.insert("weld:kept", data);
    old.set(super::CUSTOM_DATA, super::CustomData::try_from_compound(custom).expect("a compound"));
    place(world, pos, block("crate"));
    world.get_block_entity(pos).expect("a crate").apply_components_from_item_stack(&old);
    let store = KeptStore::at(world, pos).expect("a crate");
    assert_eq!(all_items(&store), [(3, 1, "diamond_sword".to_owned())], "by name, not by place");
    assert_eq!(store.numbers(), [100], "within its max");
    place(world, pos, &vanilla_blocks::AIR);
    let left = pick_up(world, pos);
    let count = |i| left.iter().filter(|s| s.is(i)).map(ItemStack::count).sum::<i32>();
    assert_eq!((count(item_of(block("crate"))), count(&vanilla_items::COAL)), (1, 40), "what has no slot any more falls out");
}

#[test]
fn a_crate_never_holds_a_crate() {
    let s = scene("weld_crate_nest");
    let world = &s.world.world;
    let (pos, store) = put_block(&s, "crate");
    let own = ItemStack::new(item_of(block("crate")));
    let shulker = ItemStack::new(&vanilla_items::SHULKER_BOX);
    assert!(!super::slots::may_nest(&own), "not in shulker boxes and bundles either");
    for stack in [&own, &shulker] {
        assert!(!store.items.lock().can_place_item(0, stack), "bug F13: by hoppers and the like");
        hold(&s.player, stack.clone());
        let mut menu = crate_menu(&s, pos, &store);
        menu.clicked(crate::inventory::click::Click::QuickMove { slot: 27 + 27 }, &s.player);
        assert_eq!(all_items(&store), [], "by shift-click");
        let kept = Kept::lend(world, pos, Some(&s.player)).expect("a crate").with_player(&s.player, Hand::Main);
        assert_eq!(kept.put_held("items", 1), 0, "from the hand");
        assert_eq!(kept.insert("items", &stack.item.key.to_string(), 2), 2, "by the mod");
        kept.finish();
    }
}

fn crate_menu(s: &Scene, pos: BlockPos, store: &Arc<KeptStore>) -> Menu {
    let menu = super::KeptBlock::of(block("crate")).and_then(|b| b.menu).expect("a crate keeps a screen");
    let def = Arc::clone(&crate::mods::weld_api::registered().expect("registered").menus[menu]);
    build(def, &s.player.inventory, 1, Some((pos, block("crate"))), Some(Arc::clone(store)), None, s.player.gameprofile.id())
}

#[test]
fn a_grid_fills_as_one() {
    let s = scene("weld_crate_grid");
    let (pos, store) = put_block(&s, "crate");
    set(&store, 5, ItemStack::with_count(&vanilla_items::COAL, 60));
    hold(&s.player, ItemStack::with_count(&vanilla_items::COAL, 10));
    let mut menu = crate_menu(&s, pos, &store);
    // The first hotbar slot, after the grid and the inventory's three rows.
    menu.clicked(crate::inventory::click::Click::QuickMove { slot: 27 + 27 }, &s.player);
    assert_eq!(all_items(&store), [(0, 6, "coal".to_owned()), (5, 64, "coal".to_owned())], "bug F14: the started stack first, as in a chest");
    // The hooks' calls take the grid by its name too.
    let kept = Kept::lend(&s.world.world, pos, None).expect("a crate");
    assert_eq!(kept.slots("items").len(), 27);
    assert_eq!((kept.count("items"), kept.count("items.5"), kept.item("items").count()), (70, 64, 6));
    assert_eq!(kept.insert("items", "minecraft:coal", 100), 0);
    assert_eq!(kept.remove("items", 90), 90);
    assert_eq!(kept.count("items"), 80);
    assert!(kept.convert("items", 80, "items", "minecraft:diamond", 200));
    assert_eq!((kept.count("items"), kept.item("items.3").count()), (200, 8));
    assert_eq!(kept.insert("items", "minecraft:diamond", 27 * 64), 200);
    kept.finish();
}

#[test]
fn items_go_between_the_hand_and_the_block_as_they_are() {
    let s = scene("weld_kept_hand");
    let world = &s.world.world;
    let (pos, store) = put_block(&s, "depot");
    let trade = |f: &dyn Fn(&Kept) -> i32| {
        let kept = Kept::lend(world, pos, Some(&s.player)).expect("a depot").with_player(&s.player, Hand::Main);
        let moved = f(&kept);
        kept.finish();
        moved
    };
    let held = || s.player.inventory.lock().get_selected_item().clone();
    hold(&s.player, sword());
    assert_eq!(trade(&|k| k.put_held("items", 5)), 1);
    assert!(held().is_empty());
    assert!(super::same_stack(store.items.lock().get_item(0), &sword()), "enchanted as it was");
    assert_eq!(trade(&|k| k.put_held("out", 1)), 0, "an empty hand");
    assert_eq!(trade(&|k| k.give("items", 1)), 1);
    assert!(super::same_stack(&held(), &sword()), "and back");
    assert_eq!(trade(&|k| k.put_held("out", 1)), 0, "an output takes nothing");
    assert_eq!(trade(&|k| k.put_held("coal", 1)), 0, "nor does a slot for coal");
    // As much as there's room for, on both sides.
    hold(&s.player, ItemStack::with_count(&vanilla_items::COAL, 50));
    set(&store, 5, ItemStack::with_count(&vanilla_items::COAL, 30));
    assert_eq!(trade(&|k| k.put_held("coal", 64)), 34);
    assert_eq!(held().count(), 16);
    {
        let mut inventory = s.player.inventory.lock();
        for i in 0..36 {
            if inventory.get_item(i).is_empty() {
                inventory.set_item(i, ItemStack::with_count(&vanilla_items::STONE, 64));
            }
        }
    }
    assert_eq!(trade(&|k| k.give("coal", 64)), 48, "the rest stays in the block");
    assert_eq!((held().count(), store.items.lock().get_item(5).count()), (64, 16));
    // In creative the hand keeps its items.
    s.player.restore_game_modes(steel_utils::types::GameType::Creative, None);
    assert_eq!(trade(&|k| k.put_held("items", 3)), 3);
    assert_eq!(held().count(), 64);
}

#[test]
fn items_move_between_blocks_by_each_ones_rules() {
    use super::moving::items;
    let s = scene("weld_kept_moving");
    let world = &s.world.world;
    let (pos, store) = put_block(&s, "depot");
    let chest = pos.above();
    place(world, chest, &vanilla_blocks::CHEST);
    let chest_items = || {
        let c = crate::inventory::lock::ContainerRef::from_block_entity(world.get_block_entity(chest).expect("a chest")).expect("a container");
        let guard = crate::inventory::lock::ContainerLockGuard::lock_storage(&[c.clone()]);
        let c = guard.get(c.container_id()).expect("locked");
        (0..27).map(|i| c.get_item(i)).filter(|i| !i.is_empty()).map(|i| (i.count(), i.item.key.path.to_string())).collect::<Vec<_>>()
    };
    set(&store, 0, ItemStack::with_count(&vanilla_items::STONE, 9));
    set(&store, 4, ItemStack::with_count(&vanilla_items::DIAMOND, 9));
    s.clean();
    items(world, pos, chest, None, 5, None);
    assert_eq!(chest_items(), [(5, "diamond".to_owned())], "only outputs come out, where a block has any");
    assert!(s.dirty(), "both blocks heard of it");
    items(world, chest, pos, Some(&vanilla_items::COAL), 5, None);
    assert_eq!(chest_items(), [(5, "diamond".to_owned())], "only the item asked for");
    items(world, chest, pos, None, 2, None);
    assert_eq!(all_items(&store), [(0, 9, "stone".to_owned()), (1, 2, "diamond".to_owned()), (4, 4, "diamond".to_owned())], "never into the output");
    items(world, pos, pos, None, 5, None);
    items(world, pos, pos.offset(5, 0, 0), None, 5, None);
    items(world, chest, pos, None, -3, None);
    assert_eq!(chest_items(), [(3, "diamond".to_owned())], "itself, air, and less than nothing: no move");

    // A furnace above gives its result through its bottom; from the side coal goes to its fuel.
    place(world, chest, &vanilla_blocks::AIR);
    pick_up(world, chest);
    let furnace = pos.offset(1, 0, 0);
    place(world, furnace, &vanilla_blocks::FURNACE);
    let (crate_pos, crate_store) = (pos.offset(2, 0, 0), {
        place(world, pos.offset(2, 0, 0), block("crate"));
        KeptStore::at(world, pos.offset(2, 0, 0)).expect("a crate")
    });
    set(&crate_store, 3, ItemStack::with_count(&vanilla_items::COAL, 4));
    items(world, crate_pos, furnace, None, 64, None);
    assert_eq!(all_items(&crate_store), [], "a crate has no output: everything may come out");
    let burning = crate::inventory::lock::ContainerRef::from_block_entity(world.get_block_entity(furnace).expect("a furnace")).expect("a container");
    let fuel = crate::inventory::lock::ContainerLockGuard::lock_storage(&[burning.clone()]).get(burning.container_id()).expect("locked").get_item(1).count();
    assert_eq!(fuel, 4, "the fuel slot, by the side");
}

/// Bug F12: a double chest is one container; a chest's halves are locked in SteelMC's order.
#[test]
fn a_double_chest_gives_and_takes_as_one() {
    let s = scene("weld_kept_double");
    let world = &s.world.world;
    let (left, right) = (s.pos.offset(-3, 0, 0), s.pos.offset(-2, 0, 0));
    let chest = |kind: &str| REGISTRY.blocks.state_id_from_properties(&vanilla_blocks::CHEST.key, &[("facing", "north"), ("type", kind), ("waterlogged", "false")]).expect("a chest state");
    // Facing north, the left half is to the east... whichever way round, they must point at each other.
    let toward = |kind: &str| crate::behavior::blocks::ChestBlock::connected_direction(chest(kind));
    let (a, b) = if left.relative(toward("left")) == right { ("left", "right") } else { ("right", "left") };
    assert!(world.set_block(left, chest(a), UpdateFlags::UPDATE_CLIENTS));
    assert!(world.set_block(right, chest(b), UpdateFlags::UPDATE_CLIENTS));
    let full = |pos: BlockPos| {
        let c = crate::inventory::lock::ContainerRef::from_block_entity(world.get_block_entity(pos).expect("a chest")).expect("a container");
        let mut guard = crate::inventory::lock::ContainerLockGuard::lock_storage(&[c.clone()]);
        let c = guard.get_mut(c.container_id()).expect("locked");
        (0..27).for_each(|i| c.set_item(i, ItemStack::with_count(&vanilla_items::STONE, 64)));
    };
    let count = |pos: BlockPos| {
        let c = crate::inventory::lock::ContainerRef::from_block_entity(world.get_block_entity(pos).expect("a chest")).expect("a container");
        let guard = crate::inventory::lock::ContainerLockGuard::lock_storage(&[c.clone()]);
        let c = guard.get(c.container_id()).expect("locked");
        (0..27).map(|i| c.get_item(i)).filter(|i| i.is(&vanilla_items::COAL)).map(ItemStack::count).sum::<i32>()
    };
    full(left);
    s.put(1, ItemStack::with_count(&vanilla_items::COAL, 10));
    super::moving::items(world, s.pos, left, None, 10, None);
    assert_eq!((count(left), count(right)), (0, 10), "the other half has room");
    super::moving::items(world, left, right, None, 10, None);
    assert_eq!(count(right), 10, "the same chest: nothing to move");
}

#[test]
fn a_blocks_own_move_doesnt_wake_it_but_wakes_the_other() {
    let s = scene("weld_kept_pull");
    let world = &s.world.world;
    let (pos, store) = put_block(&s, "depot");
    let above = pos.above();
    place(world, above, block("depot"));
    let source = KeptStore::at(world, above).expect("a depot");
    set(&source, 4, ItemStack::with_count(&vanilla_items::COAL, 64));
    source.numbers[1].store(50, super::Ordering::Relaxed);
    run_ticks(world, 1);
    let taken = |store: &KeptStore| (store.items.lock().items[0].count(), store.numbers()[1]);
    assert_eq!(taken(&store), (3, 5), "three items and five of the number");
    run_ticks(world, 1);
    assert_eq!(taken(&store), (3, 5), "bug F19: `sleep_for(4)` is the pace, its own pull doesn't wake it");
    run_ticks(world, 3);
    assert_eq!(taken(&store), (6, 10));
    // The number stops at the other's max, and nothing is lost.
    super::moving::amount(world, above, pos, "power", 1000);
    super::moving::amount(world, pos, above, "no_such", 5);
    assert_eq!((source.numbers()[1], store.numbers()[1]), (0, 50));
    store.numbers[1].store(98, super::Ordering::Relaxed);
    source.numbers[1].store(10, super::Ordering::Relaxed);
    super::moving::amount(world, above, pos, "power", 1000);
    assert_eq!((source.numbers()[1], store.numbers()[1]), (8, 100));
    assert_eq!(super::moving::number(world, above, "power"), Some(8));
    assert_eq!((super::moving::number(world, above, "x"), super::moving::number(world, above.above(), "power")), (None, None));
}

#[test]
fn cooking_and_fuel_follow_the_servers_recipes() {
    crate::bootstrap::init_globals();
    let stack = |i| ItemStack::with_count(i, 3);
    let cooked = |how: &str, i| super::slots::cooked(how, &stack(i)).expect("a kind of recipe").map(|c| (c.item, c.count, c.ticks));
    let iron = |ticks| Some(("minecraft:iron_ingot".to_owned(), 1, ticks));
    assert_eq!(cooked("smelting", &vanilla_items::IRON_ORE), iron(200));
    assert_eq!(cooked("minecraft:blasting", &vanilla_items::IRON_ORE), iron(100));
    assert_eq!(cooked("smoking", &vanilla_items::IRON_ORE), None);
    assert_eq!(cooked("smoking", &vanilla_items::POTATO).map(|c| c.2), Some(100));
    assert_eq!(cooked("campfire_cooking", &vanilla_items::POTATO).map(|c| c.2), Some(600));
    assert!(super::slots::cooked("melting", &stack(&vanilla_items::POTATO)).is_err());
    assert_eq!(super::slots::cooked("smelting", &ItemStack::empty()), Ok(None));
    assert_eq!([&vanilla_items::COAL, &vanilla_items::STICK, &vanilla_items::STONE].map(|i| super::slots::fuel_ticks(&stack(i))), [1600, 100, 0]);
}

#[test]
fn only_those_who_look_are_told() {
    use crate::mods::weld_api::messages::tests::{SENT, WITH_PART};
    let s = scene("weld_kept_tell");
    let world = &s.world.world;
    for player in [&s.player, &player(world, "Other", 5)] {
        mark_with_client(player.gameprofile.id());
        world.players.insert(Arc::clone(player));
    }
    WITH_PART.set(Some("weld_test_kept"));
    let tell = || {
        let kept = Kept::lend(world, s.pos, None).expect("a box");
        kept.send_to_viewers("done", b"x");
        assert!(SENT.with_borrow(Vec::is_empty), "not while anything is locked");
        kept.finish();
        SENT.take().into_iter().map(|(id, _)| id).collect::<Vec<_>>()
    };
    SENT.take();
    assert!(tell().is_empty());
    let menu = s.menu(&s.player);
    assert_eq!(tell(), [s.player.gameprofile.id()]);
    drop(menu);
    assert!(tell().is_empty());
    WITH_PART.set(None);
}

#[test]
fn mistakes_in_grids_and_crates_are_reported() {
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "t";
    let _ = reg.menu("wide").slots("items", 8, 18, 99, 3).accepts("minecraft:coal").register();
    let _ = reg.menu("twice").slots("a", 8, 18, 2, 2).slot("a", 8, 100).shift_click("a.1", "player", Fill::Forward).register();
    let _ = reg.block("nothing").copy_of("minecraft:stone").drops(Loot::nothing()).keeps_items_when_broken().register();
    let _ = reg.block("many").copy_of("minecraft:stone").drops(Loot::nothing()).slots("a", 200).slots("b", 100).register();
    let _ = reg.block("none").copy_of("minecraft:stone").drops(Loot::nothing()).slots("a", 0).slots("Bad", 2).register();
    let _ = reg.block("wrong").copy_of("minecraft:stone").drops(Loot::nothing()).slots("a", 2).shows("b", 0.5, 1.0, 0.5).shows("a", 0.5, 1.0, 0.5).shows("a.0", 0.5, f32::NAN, 0.5).size(0.0).register();
    let _ = reg.block("early").copy_of("minecraft:stone").drops(Loot::nothing()).slot("a").flat().register();
    let errors = reg.errors.join("\n");
    for expected in [
        "slots \"items\": 99 by 3 is not a grid that fits a screen",
        "\"a.1\"",
        "keeps_items_when_broken needs something it keeps",
        "has more than 256 slots",
        "slots \"a\": a group has at least one slot",
        "\"Bad\" is not a valid name",
        "shows \"b\", which is not a slot of it",
        "shows \"a\": name one slot of the group (\"a.0\")",
        "shows \"a.0\": its place must be within -1 to 2 blocks",
        "shows \"a.0\": its size must be above 0, at most 4",
        "flat goes after a `shows`",
    ] {
        assert!(errors.contains(expected), "missing {expected:?} in:\n{errors}");
    }
}

/// Bugs F16 and F17: clients get the shown stacks only, when they change, under the type number Weld Client gives them.
#[test]
fn only_shown_items_are_sent_and_only_when_they_change() {
    let s = scene("weld_kept_shown");
    let world = &s.world.world;
    let (pos, store) = put_block(&s, "pedestal");
    let entity = world.get_block_entity(pos).expect("a pedestal");
    let entity = entity.downcast_ref::<super::WeldBlockEntity>().expect("ours");
    let shown = || {
        let tag = entity.get_update_tag().expect("it shows something");
        assert_eq!(tag.iter().count(), 1, "nothing else is told");
        let shown = tag.compound("shown").expect("always there").clone();
        shown.iter().map(|(n, item)| (n.to_string(), item.compound().and_then(|c| c.string("id")).map(ToString::to_string).unwrap_or_default())).collect::<Vec<_>>()
    };
    assert_eq!((shown(), entity.tell_shown(world)), (vec![], false));
    set(&store, 1, ItemStack::new(&vanilla_items::DIAMOND));
    set(&store, 2, ItemStack::new(&vanilla_items::DIAMOND));
    assert!(!entity.tell_shown(world), "the slots it doesn't show");
    assert_eq!(shown(), []);
    set(&store, 0, sword());
    set(&store, 3, ItemStack::with_count(&vanilla_items::COAL, 5));
    let expected = [("0".to_owned(), "minecraft:diamond_sword".to_owned()), ("1".to_owned(), "minecraft:coal".to_owned())];
    assert_eq!(shown(), expected);
    assert!(entity.tell_shown(world));
    assert!(!entity.tell_shown(world), "once");
    let _ = store.items.lock().items_mut();
    assert!(!entity.tell_shown(world), "looking isn't a change");
    set(&store, 0, ItemStack::new(&vanilla_items::STICK));
    run_ticks(world, 1);
    assert!(!entity.tell_shown(world), "its own tick told it, without an `on_block_tick`");

    // In the chunk packet, by the number after vanilla's.
    let sent = world.chunk_map.with_full_chunk(ChunkPos::from_block_pos(pos), |c| c.extract_chunk_data()).expect("loaded");
    let types: Vec<_> = sent.block_entities.iter().map(|b| b.type_id as usize).collect();
    let ours = crate::mods::weld_api::registered().expect("registered").vanilla_block_entity_types;
    assert_eq!(types, [ours], "bug F4: not the box beside it, which shows nothing");
    assert_eq!(steel_registry::RegistryEntry::id(super::entity_type()), ours);

    // Saved and loaded: the chunk's packet has it, so nothing more is sent.
    let nbt = entity.save_custom_only();
    entity.load_with_owned_components(&nbt).expect("it loads");
    assert!(!entity.tell_shown(world));
    assert_eq!(shown().len(), 2);
}

#[test]
fn without_weld_client_nothing_is_shown_until_a_restart() {
    let off = super::AtomicBool::new(false);
    assert!(super::still_on(true, &off));
    assert!(!super::still_on(false, &off));
    assert!(!super::still_on(true, &off), "a player without it may still be here");
}

/// step9m.md §4: a vanilla block with a mod's screen in it is still vanilla's in everything else.
#[test]
fn a_vanilla_block_keeps_a_screen() {
    use steel_registry::blocks::block_state_ext::BlockStateExt as _;
    use steel_registry::vanilla_blocks as v;

    let s = scene("weld_kept_vanilla");
    let world = &s.world.world;
    let pos = BlockPos::new(8, 64, 8);
    let table = v::FLETCHING_TABLE.default_state();
    place(world, pos, &v::FLETCHING_TABLE);
    assert!(table.has_block_entity() && !v::SMITHING_TABLE.default_state().has_block_entity());
    let kept = super::KeptBlock::of(&v::FLETCHING_TABLE).expect("keeps something");
    assert_eq!((kept.key().to_string().as_str(), kept.owner()), ("minecraft:fletching_table", "weld_test_kept"));
    let store = KeptStore::at(world, pos).expect("made with the block");
    store.items.lock().set_item(0, ItemStack::with_count(&vanilla_items::EMERALD, 5));

    // One that stood there before the mod came gets its own when it's first asked for.
    let full = |f: &dyn Fn(&crate::chunk::full_chunk::FullChunkRef<'_>) -> bool| world.chunk_map.with_full_chunk(ChunkPos::from_block_pos(pos), |c| f(&c)).expect("loaded");
    assert!(full(&|c| c.get_block_entity(pos).is_some()));
    assert!(super::open_screen(table, world, pos, &s.player).is_some(), "using it is the mod's");

    // Broken: the block as vanilla drops it, and what was in it.
    s.player.set_game_mode(steel_utils::types::GameType::Survival);
    s.player.block_breaking.lock().destroy_block(&s.player, world, pos);
    let mut dropped: Vec<String> = dropped_items(world, pos.get_center())
        .iter()
        .filter_map(|e| e.downcast_ref::<ItemEntity>().map(ItemEntity::get_item))
        .map(|s| format!("{} {}", s.count(), s.item.key.path))
        .collect();
    dropped.sort();
    assert_eq!(dropped, ["1 fletching_table", "5 emerald"]);
}

#[test]
fn what_cant_keep_a_screen_is_refused_with_the_reason() {
    let mut registry = steel_registry::Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "t";
    let shelf = reg.menu("shelf").slots("items", 8, 18, 9, 1).player_inventory(8, 50).register();
    for block in ["minecraft:chest", "minecraft:oak_door", "minecraft:water", "minecraft:nothing", "minecraft:bookshelf", "minecraft:bookshelf"] {
        reg.keep_in(block, shelf);
    }
    reg.owner = "other";
    reg.keep_in("minecraft:bookshelf", shelf);
    let whys = ["keeps something of its own", "takes up two blocks", "has no item", "is not a vanilla block", "asked for that twice", "mod `t` keeps something in it too"];
    assert_eq!(reg.errors.len(), whys.len(), "{:?}", reg.errors);
    for (error, why) in reg.errors.iter().zip(whys) {
        assert!(error.contains(why), "{error}");
    }
    assert_eq!(reg.out.kept.len(), 1);
    assert_eq!(reg.out.bundle_format(), 20);
    let content: serde_json::Value = serde_json::from_str(&crate::mods::weld_api::bundle::content_json(&reg.out, &Default::default())).unwrap();
    assert_eq!(content["vanilla_kept"], serde_json::json!(["minecraft:bookshelf"]));
}
