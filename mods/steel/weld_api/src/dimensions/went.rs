//! `reg.on_dimension_changed(|ev| ..)` (step9j.md): a player is in another dimension than a tick ago.

use std::ops::Deref;

use super::super::events::{Asked, after};
use super::super::events_ii::PlayerEvent;
use super::*;
use crate::player::Player;

/// What `on_dimension_changed` handlers get: a player has come into another dimension, by a portal, a command or a mod. Everything of
/// `PlayerEvent` works too (`ev.player()`, `ev.pos()`, `ev.tell_player(..)`).
pub struct DimensionEvent<'a> {
    pub(in crate::mods::weld_api) on: PlayerEvent<'a>,
    from: String,
    to: String,
}

impl DimensionEvent<'_> {
    /// Where they were, `"minecraft:overworld"` or a mod's, `"example_gems:ruby_depths"`.
    #[must_use]
    pub fn from(&self) -> &str {
        &self.from
    }
    /// Where they are now.
    #[must_use]
    pub fn to(&self) -> &str {
        &self.to
    }
}

impl<'a> Deref for DimensionEvent<'a> {
    type Target = PlayerEvent<'a>;
    fn deref(&self) -> &PlayerEvent<'a> {
        &self.on
    }
}

pub(crate) type DimensionHandler = Arc<dyn Fn(&DimensionEvent<'_>) + Send + Sync>;

/// A player's tick has found them in `world`, alive, and `from` is where they were the tick before.
pub(crate) fn changed(player: &Player, world: &Arc<World>, from: &Identifier) {
    let Some(events) = super::super::events::events().filter(|e| !e.dimension_changed.is_empty()) else { return };
    for (owner, hook) in &events.dimension_changed {
        let on = PlayerEvent { player, world, owner: owner.id(), after_death: false, asked: Asked::default() };
        let ev = DimensionEvent { on, from: name_of_key(from), to: name_of(world) };
        if after(*owner, "on_dimension_changed", hook, &ev, super::super::package::call_dimension_changed) {
            ev.on.asked.deliver(player, owner.id());
        }
    }
}
