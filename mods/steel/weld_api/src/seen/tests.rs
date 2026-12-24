use std::cell::RefCell;
use std::io::Cursor;

use steel_registry::item_stack::ItemStack;
use steel_registry::vanilla_blocks as v;
use steel_utils::BlockPos;
use steel_utils::serial::ReadFrom as _;
use steel_utils::types::UpdateFlags;

use super::*;
use crate::mods::weld_api::asking::tests::{field, hook};
use crate::mods::weld_api::carried::ModCarried;
use crate::mods::weld_api::events_ii::EntityView;
use crate::mods::weld_api::hooks::Pos;
use crate::mods::weld_api::worn::slots;
use crate::mods::weld_api::worn_code::tests::{item, put, server};

thread_local! {
    pub(super) static SENT: RefCell<Vec<(Uuid, Vec<u8>)>> = const { RefCell::new(Vec::new()) };
}

/// What was told since the last time: to whom, and the payload's numbers.
fn told() -> Vec<(Uuid, Vec<i32>)> {
    SENT.take()
        .into_iter()
        .map(|(to, bytes)| {
            let (len, mut at, mut out) = (bytes.len() as u64, Cursor::new(bytes.as_slice()), Vec::new());
            while at.position() < len {
                out.push(VarInt::read(&mut at).expect("a number").0);
            }
            (to, out)
        })
        .collect()
}

fn id(player: &Player) -> Uuid {
    player.gameprofile.id()
}

#[test]
fn what_is_drawn_is_told_and_nothing_else() {
    let (_t, player) = server("weld_seen_worn");
    worn_code::tick(&player);
    tick(&player);
    // Nothing on: nobody is told. A ring isn't drawn.
    put(&player, "ring", 0, item("heart_ring"));
    worn_code::tick(&player);
    assert_eq!(told(), []);

    let shown = item("shown_charm");
    let (place, number) = (slots().place("charm", 0).unwrap(), shown.item.id());
    put(&player, "charm", 0, shown.clone());
    worn_code::tick(&player);
    let (me, place, number) = (player.id(), i32::try_from(place).unwrap(), i32::try_from(number).unwrap());
    assert_eq!(told(), [(id(&player), vec![me, 1, place, number, 0, 0])]);
    // Told once, though another thing changes.
    put(&player, "ring", 0, ItemStack::empty());
    worn_code::tick(&player);
    tick(&player);
    assert_eq!(told(), []);

    let mut bright = shown;
    bright.set(ENCHANTMENT_GLINT_OVERRIDE, true);
    put(&player, "charm", 0, bright);
    worn_code::tick(&player);
    assert_eq!(told(), [(id(&player), vec![me, 1, place, number, 1, 0])]);
    put(&player, "charm", 0, ItemStack::empty());
    worn_code::tick(&player);
    assert_eq!(told(), [(id(&player), vec![me, 0, 0])]);
    forget_player(id(&player));
}

#[test]
fn who_comes_near_is_told() {
    let (t, player) = server("weld_seen_near");
    put(&player, "charm", 0, item("shown_charm"));
    worn_code::tick(&player);
    told();
    let other = t.join(0x5eef, "Looker");
    let seen: SharedEntity = player.clone();
    let world = player.get_world();
    seen_first(world.entity_tracker(), &&seen, &&*other, &mut ());
    let now = told();
    assert_eq!((now.len(), now[0].0, now[0].1[0], now[0].1[1]), (1, id(&other), player.id(), 1));
    // Someone nobody has looked at yet has nothing to tell.
    let seen: SharedEntity = other.clone();
    seen_first(world.entity_tracker(), &&seen, &&*player, &mut ());
    assert_eq!(told(), []);
    forget_player(id(&player));
}

#[test]
fn a_carried_block_is_seen_until_its_put_down() {
    let (t, player) = field("weld_seen_carried");
    let (me, held) = (EntityView::of(player.as_ref()), ModCarried { key: "example_gems:carried/held" });
    let at = Pos { x: 8, y: 65, z: 5 };
    t.world.set_block(BlockPos::from(at), v::GOLD_BLOCK.default_state(), UpdateFlags::UPDATE_ALL);
    told();
    hook(&t, |w| w.pick_up_block(at, &held, &me));
    let gold = i32::from(v::GOLD_BLOCK.default_state().0);
    assert_eq!(told(), [(id(&player), vec![player.id(), 0, 1, gold])]);
    hook(&t, |w| w.put_down(&held, &me, at));
    assert_eq!(told(), [(id(&player), vec![player.id(), 0, 0])]);
    forget_player(id(&player));
}
