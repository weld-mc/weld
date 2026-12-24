//! What others see of a player beyond vanilla (step9m.md §2): what they wear in extra slots and is drawn (`.drawn_on(..)`, `.drawn_as_wings(..)`),
//! and what they carry (`Registrar::carried`). `weld:worn_by` tells it to everyone who sees them and to themself: when it changes, and when
//! someone starts to see them. Only the item, whether it glints and its place: nobody can read what's in a backpack.
//!
//! The payload: the player's entity number, how many things, each (place, item number, glint), then what's carried: 0 nothing, 1 and a block
//! state's number, or 2 and a kind of entity's.

use std::collections::HashMap;
use std::sync::Mutex;

use steel_registry::data_components::vanilla_components::ENCHANTMENT_GLINT_OVERRIDE;
use steel_registry::RegistryEntry as _;
use steel_utils::codec::VarInt;
use steel_utils::serial::WriteTo as _;
use uuid::Uuid;

use crate::entity::{Entity as _, EntityTracker, SharedEntity};
use crate::player::Player;

use super::{carried, hud, lock, menus, registered, worn, worn_code};

/// What was last told about a player.
struct Told {
    /// The one they were in: a domain has its own extra slots and carried things.
    domain: String,
    entity: i32,
    /// After the player's number.
    what: Vec<u8>,
}

static TOLD: Mutex<Option<HashMap<Uuid, Told>>> = Mutex::new(None);

/// Nothing worn or carried.
const NOTHING: [u8; 2] = [0, 0];

/// Whether any mod has something to show.
fn any() -> bool {
    registered().is_some_and(|r| r.slots.drawn || !r.carried.is_empty())
}

fn number(out: &mut Vec<u8>, n: usize) {
    let _ = VarInt(i32::try_from(n).unwrap_or(0)).write(out);
}

/// What others see of a player now.
fn look(player: &Player) -> Vec<u8> {
    let mut out = Vec::new();
    let worn = worn::store(player).worn();
    let drawn: Vec<_> = worn.iter().enumerate().filter(|(place, s)| !s.is_empty() && worn_code::is_drawn(*place, s)).collect();
    number(&mut out, drawn.len());
    for (place, stack) in drawn {
        number(&mut out, place);
        number(&mut out, stack.item.id());
        out.push(u8::from(stack.get(ENCHANTMENT_GLINT_OVERRIDE).copied().unwrap_or_else(|| stack.is_enchanted())));
    }
    match registered().into_iter().flat_map(|r| &r.carried).find_map(|key| carried::looks(player, key)) {
        Some(carried::Looks::Block(state)) => {
            out.push(1);
            number(&mut out, usize::from(state.0));
        }
        Some(carried::Looks::Entity(kind)) => {
            out.push(2);
            number(&mut out, kind);
        }
        None => out.push(0),
    }
    out
}

fn send(to: &Player, entity: i32, what: &[u8]) {
    let mut payload = Vec::with_capacity(what.len() + 5);
    let _ = VarInt(entity).write(&mut payload);
    payload.extend(what);
    #[cfg(test)]
    tests::SENT.with_borrow_mut(|sent| sent.push((to.gameprofile.id(), payload.clone())));
    if menus::has_client(to) {
        hud::send_weld(to, "worn_by", &payload);
    }
}

/// Looks at a player again: what they wear or carry may have changed.
pub(crate) fn refresh(player: &Player) {
    if !any() {
        return;
    }
    let what = look(player);
    let world = player.get_world();
    let told = Told { domain: world.domain().to_owned(), entity: player.id(), what: what.clone() };
    let before = lock(&TOLD).get_or_insert_default().insert(player.gameprofile.id(), told);
    // Their own game made a new player of them for another entity number; others were told as they came to see it.
    let same = before.as_ref().is_some_and(|b| b.what == what && b.entity == player.id());
    if same || before.is_none() && what == NOTHING {
        return;
    }
    send(player, player.id(), &what);
    for id in world.entity_tracker().tracking_player_ids(player.id()) {
        if let Some(other) = world.players.get_by_entity_id(id).filter(|p| p.id() != player.id()) {
            send(&other, player.id(), &what);
        }
    }
}

/// The player's tick: the first one, and one in another domain or after a respawn.
pub(crate) fn tick(player: &Player) {
    if !any() {
        return;
    }
    let world = player.get_world();
    let known = lock(&TOLD).as_ref().and_then(|t| t.get(&player.gameprofile.id())).is_some_and(|t| t.entity == player.id() && t.domain == world.domain());
    if !known {
        refresh(player);
    }
}

pub(crate) fn forget_player(player: Uuid) {
    if let Some(told) = lock(&TOLD).as_mut() {
        told.remove(&player);
    }
}

/// Hook (`after` the packets of an entity someone starts to see): for a player, what they wear and carry.
pub fn seen_first(_tracker: &EntityTracker, entity: &&SharedEntity, by: &&Player, _sent: &mut ()) {
    let Some(player) = entity.as_player() else { return };
    // Also of one who has nothing on: this game may remember them as they were before they went out of sight.
    let what = lock(&TOLD).as_ref().and_then(|t| t.get(&player.gameprofile.id())).map(|t| t.what.clone());
    if let Some(what) = what {
        send(by, player.id(), &what);
    }
}

#[cfg(test)]
mod tests;
