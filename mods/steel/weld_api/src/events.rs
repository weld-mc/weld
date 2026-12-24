//! Game events (events.md part C): a player breaking and placing blocks, joining and leaving.
//!
//! ```ignore
//! reg.on_block_break(|ev| if ev.state().is("minecraft:glowstone") { Verdict::Cancel } else { Verdict::Allow });
//! reg.on_block_broken(|ev| ev.tell_player("broken"));
//! reg.on_block_placed(|ev| ev.world().drop_items(ev.pos(), [("minecraft:stick", 1)]));
//! reg.on_player_joined(|ev| ev.give("minecraft:bread", 1));
//! reg.on_player_left(|ev| log::info!("{} left", ev.player_name()));
//! ```
//!
//! - **Break** runs before the block is removed, right after SteelMC's own refusals (creative with a sword, a
//!   protected spot): the first mod to answer `Cancel` stops it (later mods aren't asked), and the player's client
//!   is told the block is still there. Nothing is damaged or dropped. It can't change the world.
//! - **Broken** runs after the block is removed, before its loot drops. **Placed** runs after a player placed a block
//!   (torches, signs and scaffolding too; not pistons, buckets or bone meal). **Joined** runs once the player is
//!   fully in the world (their inventory sent, so items given stay). **Left** runs as they leave: their data is
//!   already saved, so only world changes count.
//! - Handlers run in mod load order, each as its own call into its mod; the after events' world changes apply
//!   after each handler, so the next one sees them. A handler that fails counts as `Allow`; `on_mod_failure`
//!   applies.
//! - The lists are fixed when registration ends: an event no mod listens to costs one length check.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use steel_protocol::packets::game::{CBlockUpdate, CSystemChat};
use steel_utils::{BlockPos, BlockStateId};
use text_components::TextComponent;

use crate::entity::Entity as _;
use crate::player::Player;
use crate::world::{LevelReader as _, World as SteelWorld};
use crate::world::game_event::GameEventContext;

use super::hooks::{Held, Hook, Limits, ModRef, Pos, State, World};

/// A before event's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Let it happen (and ask the next mod).
    Allow,
    /// Stop it; later mods aren't asked.
    Cancel,
}

/// The player an event is about.
#[derive(Clone, Copy)]
pub(crate) struct Who<'a>(pub(crate) &'a Player);

impl Who<'_> {
    pub(crate) fn name(self) -> String {
        self.0.gameprofile.name().to_owned()
    }
    pub(crate) fn id(self) -> String {
        self.0.gameprofile.id().to_string()
    }
    pub(crate) fn tell(self, message: &str) {
        #[cfg(test)]
        super::entities::note(self.0, message);
        self.0.send_packet(CSystemChat { content: TextComponent::plain(message.to_owned()), overlay: false });
    }
}

/// What a hook asked for its player that locks their inventory: items, and blocks to break as them (which looks
/// at the tool). Done once the mod has returned: **nothing locks a container or an inventory inside a mod**
/// (step9f.md, "Locks"), or two players acting at once could each wait for what the other holds.
#[derive(Default)]
pub(crate) struct Asked {
    gifts: RefCell<Vec<(String, i32)>>,
    breaks: RefCell<Vec<(BlockPos, BlockStateId)>>,
    menu: RefCell<Option<(super::menus::ModMenu, String)>>,
}

impl Asked {
    /// A screen, not from a block; whether it can open.
    pub(crate) fn open_menu(&self, player: &Player, menu: super::menus::ModMenu, title: &str) -> bool {
        let can = super::menus::can_open(menu, player, None);
        if can {
            *self.menu.borrow_mut() = Some((menu, title.to_owned()));
        }
        can
    }
    pub(crate) fn give(&self, item: &str, count: i32) {
        self.gifts.borrow_mut().push((item.to_owned(), count));
    }
    /// The block there now is the one to break.
    pub(crate) fn break_block(&self, player: &Player, pos: BlockPos) {
        let mut breaks = self.breaks.borrow_mut();
        if breaks.len() < super::player_breaks::MAX_QUEUED {
            breaks.push((pos, player.get_world().get_block_state(pos)));
        }
    }
    /// Does it (outside any mod, with no container locked).
    pub(crate) fn deliver(&self, player: &Player, owner: &str) {
        for stack in super::hooks::stacks(owner, self.gifts.take()) {
            player.add_item_or_drop(stack, crate::player::player_inventory::Prediction::ServerOnly);
        }
        for (pos, state) in self.breaks.take() {
            super::player_breaks::queue(player, pos, state);
        }
        if let Some((menu, title)) = self.menu.take() {
            super::menus::open(menu, title.into(), player, None);
        }
    }
}

/// What `on_block_break` handlers get: the block a player is about to break.
pub struct BreakEvent<'a> {
    pub(super) player: &'a Player,
    pub(super) pos: BlockPos,
    pub(super) state: BlockStateId,
    pub(super) tool: Held,
    pub(super) asked: Asked,
}

impl BreakEvent<'_> {
    /// Whether this break was queued by a mod (`break_block_as_player`): a vein miner ignores its own.
    #[must_use]
    pub fn by_mod(&self) -> bool {
        super::player_breaks::by_mod()
    }
    /// Breaks another block as the player at their next tick: see `BrokenEvent::break_block_as_player`.
    pub fn break_block_as_player(&self, pos: Pos) {
        self.asked.break_block(self.player, pos.into());
    }
    /// The player's HUD: the mod's elements (`Registrar::hud`).
    #[must_use]
    pub fn hud(&self) -> super::hud::Hud<'_> {
        super::hud::Hud { player: self.player }
    }

    /// The player's name.
    #[must_use]
    pub fn player_name(&self) -> String {
        Who(self.player).name()
    }
    /// The player's id (a UUID).
    #[must_use]
    pub fn player_id(&self) -> String {
        Who(self.player).id()
    }
    /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows_player(self.player)
    }
    /// Where the block is.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.pos.into()
    }
    /// The block.
    #[must_use]
    pub const fn state(&self) -> State {
        State { state: self.state }
    }
    /// What's in the player's main hand.
    #[must_use]
    pub fn tool(&self) -> Held {
        self.tool.clone()
    }
    /// Sends the player a chat message.
    pub fn tell_player(&self, message: &str) {
        Who(self.player).tell(message);
    }
}

/// What `on_block_broken` handlers get: a block a player broke (removed; its loot comes right after).
pub struct BrokenEvent<'a> {
    pub(super) player: &'a Player,
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    pub(super) pos: BlockPos,
    pub(super) state: BlockStateId,
    pub(super) tool: Held,
    pub(super) asked: Asked,
}

impl BrokenEvent<'_> {
    /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
    #[must_use]
    pub fn player(&self) -> super::events_ii::EntityView<'_> {
        super::events_ii::EntityView::player(self.player)
    }
    /// Whether this break was queued by a mod (`break_block_as_player`): a vein miner ignores its own, so one
    /// break doesn't queue the whole world.
    #[must_use]
    pub fn by_mod(&self) -> bool {
        super::player_breaks::by_mod()
    }
    /// Breaks a block as the player, at their next tick: with their tool (it wears, and may break), their
    /// drops, the break events and protection, as if they broke it. Checked again then: the same block still
    /// there, the same item in hand, a place they may build. At most 64 wait per player; more are dropped.
    pub fn break_block_as_player(&self, pos: Pos) {
        self.asked.break_block(self.player, pos.into());
    }
    /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
    pub fn play_sound(&self, sound: impl AsRef<str>) {
        super::sounds::play_to(self.player, self.owner, sound.as_ref());
    }
    /// Sends `data` to the mod's client part in this player's game, on `channel` (client.md 8f); dropped
    /// for a player whose game doesn't run it (`has_client_code`).
    pub fn send_to_client(&self, channel: &str, data: &[u8]) {
        super::messages::send(self.player, self.owner, channel, data);
    }
    /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
    /// switched off. Without it the mod still works, without its client extras.
    #[must_use]
    pub fn has_client_code(&self) -> bool {
        super::messages::has_code(self.player, self.owner)
    }
    /// The player's HUD: the mod's elements (`Registrar::hud`).
    #[must_use]
    pub fn hud(&self) -> super::hud::Hud<'_> {
        super::hud::Hud { player: self.player }
    }

    /// The player's name.
    #[must_use]
    pub fn player_name(&self) -> String {
        Who(self.player).name()
    }
    /// The player's id (a UUID).
    #[must_use]
    pub fn player_id(&self) -> String {
        Who(self.player).id()
    }
    /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows_player(self.player)
    }
    /// Where the block was.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.pos.into()
    }
    /// The block that was broken.
    #[must_use]
    pub const fn state(&self) -> State {
        State { state: self.state }
    }
    /// What's in the player's main hand.
    #[must_use]
    pub fn tool(&self) -> Held {
        self.tool.clone()
    }
    /// Sends the player a chat message.
    pub fn tell_player(&self, message: &str) {
        Who(self.player).tell(message);
    }
    /// The world, to change it (applied when the handler returns; vanilla's own after-break changes, such as ice
    /// leaving water, come after and win at the same spot).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
}

/// What `on_block_placed` handlers get: a block a player placed.
pub struct PlacedEvent<'a> {
    pub(super) player: &'a Player,
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    pub(super) pos: BlockPos,
    pub(super) state: BlockStateId,
    pub(super) asked: Asked,
}

impl PlacedEvent<'_> {
    /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
    #[must_use]
    pub fn player(&self) -> super::events_ii::EntityView<'_> {
        super::events_ii::EntityView::player(self.player)
    }
    /// Breaks a block as the player at their next tick: see `BrokenEvent::break_block_as_player`.
    pub fn break_block_as_player(&self, pos: Pos) {
        self.asked.break_block(self.player, pos.into());
    }
    /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
    pub fn play_sound(&self, sound: impl AsRef<str>) {
        super::sounds::play_to(self.player, self.owner, sound.as_ref());
    }
    /// Sends `data` to the mod's client part in this player's game, on `channel` (client.md 8f); dropped
    /// for a player whose game doesn't run it (`has_client_code`).
    pub fn send_to_client(&self, channel: &str, data: &[u8]) {
        super::messages::send(self.player, self.owner, channel, data);
    }
    /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
    /// switched off. Without it the mod still works, without its client extras.
    #[must_use]
    pub fn has_client_code(&self) -> bool {
        super::messages::has_code(self.player, self.owner)
    }
    /// The player's HUD: the mod's elements (`Registrar::hud`).
    #[must_use]
    pub fn hud(&self) -> super::hud::Hud<'_> {
        super::hud::Hud { player: self.player }
    }

    /// The player's name.
    #[must_use]
    pub fn player_name(&self) -> String {
        Who(self.player).name()
    }
    /// The player's id (a UUID).
    #[must_use]
    pub fn player_id(&self) -> String {
        Who(self.player).id()
    }
    /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows_player(self.player)
    }
    /// Where it was placed.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.pos.into()
    }
    /// The block as placed (which can differ from the item's: a torch on a wall is a wall torch).
    #[must_use]
    pub const fn state(&self) -> State {
        State { state: self.state }
    }
    /// Sends the player a chat message.
    pub fn tell_player(&self, message: &str) {
        Who(self.player).tell(message);
    }
    /// The world, to change it (applied when the handler returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
}

/// What `on_player_joined` handlers get: a player who is now fully in the world.
pub struct JoinedEvent<'a> {
    pub(super) player: &'a Player,
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    pub(super) asked: Asked,
}

impl JoinedEvent<'_> {
    /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
    #[must_use]
    pub fn player(&self) -> super::events_ii::EntityView<'_> {
        super::events_ii::EntityView::player(self.player)
    }
    /// Breaks a block as the player at their next tick: see `BrokenEvent::break_block_as_player`.
    pub fn break_block_as_player(&self, pos: Pos) {
        self.asked.break_block(self.player, pos.into());
    }
    /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
    pub fn play_sound(&self, sound: impl AsRef<str>) {
        super::sounds::play_to(self.player, self.owner, sound.as_ref());
    }
    /// Sends `data` to the mod's client part in this player's game, on `channel` (client.md 8f); dropped
    /// for a player whose game doesn't run it (`has_client_code`).
    pub fn send_to_client(&self, channel: &str, data: &[u8]) {
        super::messages::send(self.player, self.owner, channel, data);
    }
    /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
    /// switched off. Without it the mod still works, without its client extras.
    #[must_use]
    pub fn has_client_code(&self) -> bool {
        super::messages::has_code(self.player, self.owner)
    }
    /// The player's HUD: the mod's elements (`Registrar::hud`).
    #[must_use]
    pub fn hud(&self) -> super::hud::Hud<'_> {
        super::hud::Hud { player: self.player }
    }

    /// The player's name.
    #[must_use]
    pub fn player_name(&self) -> String {
        Who(self.player).name()
    }
    /// The player's id (a UUID).
    #[must_use]
    pub fn player_id(&self) -> String {
        Who(self.player).id()
    }
    /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows_player(self.player)
    }
    /// Where the player is.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.player.block_position().into()
    }
    /// Sends the player a chat message.
    pub fn tell_player(&self, message: &str) {
        Who(self.player).tell(message);
    }
    /// Gives the player `count` of an item (`"minecraft:bread"`) when the handler returns; what doesn't fit drops
    /// at their feet. An unknown item is skipped with an error in the log.
    pub fn give(&self, item: &str, count: i32) {
        self.asked.give(item, count);
    }
    /// The player's world, to change it (applied when the handler returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
}

/// What `on_player_left` handlers get: a player leaving (their data is already saved: changes to them are lost,
/// and messages to them aren't seen; world changes count).
pub struct LeftEvent<'a> {
    pub(super) player: &'a Player,
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
}

impl LeftEvent<'_> {
    /// The player's name.
    #[must_use]
    pub fn player_name(&self) -> String {
        Who(self.player).name()
    }
    /// The player's id (a UUID).
    #[must_use]
    pub fn player_id(&self) -> String {
        Who(self.player).id()
    }
    /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows_player(self.player)
    }
    /// Where the player was.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.player.block_position().into()
    }
    /// The player's world, to change it (applied when the handler returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
}

/// Read before a mod is entered (see `Asked`).
fn main_hand(player: &Player) -> Held {
    let inv = player.inventory.lock();
    let stack = inv.get_item_in_hand(steel_utils::types::InteractionHand::MainHand);
    Held::in_hand(stack.clone(), player, steel_utils::types::InteractionHand::MainHand)
}

pub(crate) type BreakHandler = Arc<dyn Fn(&BreakEvent<'_>) -> Verdict + Send + Sync>;
pub(crate) type BrokenHandler = Arc<dyn Fn(&BrokenEvent<'_>) + Send + Sync>;
pub(crate) type PlacedHandler = Arc<dyn Fn(&PlacedEvent<'_>) + Send + Sync>;
pub(crate) type JoinedHandler = Arc<dyn Fn(&JoinedEvent<'_>) + Send + Sync>;
pub(crate) type LeftHandler = Arc<dyn Fn(&LeftEvent<'_>) + Send + Sync>;

/// Every mod's handlers, in load order.
#[derive(Default)]
pub(crate) struct Events {
    pub(crate) block_break: Vec<(ModRef, Hook<BreakHandler>)>,
    pub(crate) block_broken: Vec<(ModRef, Hook<BrokenHandler>)>,
    pub(crate) block_placed: Vec<(ModRef, Hook<PlacedHandler>)>,
    pub(crate) player_joined: Vec<(ModRef, Hook<JoinedHandler>)>,
    pub(crate) player_left: Vec<(ModRef, Hook<LeftHandler>)>,
    pub(crate) loot: Vec<(ModRef, Hook<super::loot_event::LootHandler>)>,
    // Step 9b (`events_ii`).
    pub(crate) entity_damage: Vec<(ModRef, Hook<super::events_ii::DamageHandler>)>,
    pub(crate) entity_damaged: Vec<(ModRef, Hook<super::events_ii::HurtHandler>)>,
    pub(crate) entity_death: Vec<(ModRef, Hook<super::events_ii::HurtHandler>)>,
    pub(crate) server_tick: Vec<(ModRef, Hook<super::events_ii::ServerHandler>)>,
    pub(crate) server_started: Vec<(ModRef, Hook<super::events_ii::ServerHandler>)>,
    pub(crate) server_stopping: Vec<(ModRef, Hook<super::events_ii::ServerHandler>)>,
    pub(crate) item_use: Vec<(ModRef, Hook<super::events_ii::UseHandler>)>,
    pub(crate) block_use: Vec<(ModRef, Hook<super::events_ii::UseHandler>)>,
    pub(crate) entity_use: Vec<(ModRef, Hook<super::events_ii::UseHandler>)>,
    pub(crate) chat: Vec<(ModRef, Hook<super::events_ii::ChatHandler>)>,
    pub(crate) player_tick: Vec<(ModRef, Hook<super::events_ii::PlayerHandler>)>,
    pub(crate) player_respawned: Vec<(ModRef, Hook<super::events_ii::PlayerHandler>)>,
    pub(crate) worn_changed: Vec<(ModRef, Hook<Arc<super::worn_code::WornHook>>)>,
    pub(crate) dimension_changed: Vec<(ModRef, Hook<super::dimensions::went::DimensionHandler>)>,
    pub(crate) advancement: Vec<(ModRef, Hook<super::advancements::AdvancementHandler>)>,
    /// By kind (`happenings`).
    pub(crate) happenings: [Vec<super::happenings::Def>; super::happenings::KINDS],
}

/// The run's handlers, fixed when registration ends (`freeze`).
static EVENTS: OnceLock<Events> = OnceLock::new();

/// Fixes the handlers when registration ends. A second registry build (tests) keeps the first list.
pub(crate) fn freeze(events: Events) {
    let _ = EVENTS.set(events);
}

pub(crate) fn events() -> Option<&'static Events> {
    #[cfg(test)]
    if let Some(test) = TEST_EVENTS.with(std::cell::Cell::get) {
        return Some(test);
    }
    EVENTS.get()
}

#[cfg(test)]
thread_local! {
    /// A test's own event handlers, on its thread (the run's list is fixed once).
    static TEST_EVENTS: std::cell::Cell<Option<&'static Events>> = const { std::cell::Cell::new(None) };
}

/// Sets this thread's event handlers for a test, until the guard is dropped (the test threads are reused).
/// Leaked: tests only.
#[cfg(test)]
#[must_use]
pub(crate) fn set_test_events(events: Events) -> TestEvents {
    TEST_EVENTS.with(|t| t.set(Some(Box::leak(Box::new(events)))));
    TestEvents
}

#[cfg(test)]
pub(crate) struct TestEvents;

#[cfg(test)]
impl Drop for TestEvents {
    fn drop(&mut self) {
        TEST_EVENTS.with(|t| t.set(None));
    }
}

/// The `on_loot` handlers (none before registration ends).
pub(crate) fn loot_handlers() -> Option<&'static [(ModRef, Hook<super::loot_event::LootHandler>)]> {
    #[cfg(test)]
    if let Some(test) = TEST_LOOT.with(std::cell::Cell::get) {
        return Some(test);
    }
    EVENTS.get().map(|e| e.loot.as_slice())
}

#[cfg(test)]
thread_local! {
    /// A test's own `on_loot` handlers, on its thread (the run's list is fixed once).
    static TEST_LOOT: std::cell::Cell<Option<&'static [(ModRef, Hook<super::loot_event::LootHandler>)]>> =
        const { std::cell::Cell::new(None) };
}

/// Sets this thread's `on_loot` handlers for a test, until the guard is dropped (the test threads are reused).
/// Leaked: tests only.
#[cfg(test)]
#[must_use]
pub(crate) fn set_test_loot(handlers: Vec<(ModRef, Hook<super::loot_event::LootHandler>)>) -> TestLoot {
    TEST_LOOT.with(|t| t.set(Some(Vec::leak(handlers))));
    TestLoot
}

#[cfg(test)]
pub(crate) struct TestLoot;

#[cfg(test)]
impl Drop for TestLoot {
    fn drop(&mut self) {
        TEST_LOOT.with(|t| t.set(None));
    }
}

impl Events {
    /// Whether a player may break the block: `false` when a mod cancelled it.
    pub(crate) fn block_break(&self, player: &Player, pos: BlockPos, state: BlockStateId) -> bool {
        let ev = BreakEvent { player, pos, state, tool: main_hand(player), asked: Asked::default() };
        for (owner, hook) in &self.block_break {
            let verdict = match hook {
                Hook::Native(f) => owner.call("on_block_break", || f(&ev)),
                Hook::Wasm(n) => owner.enter("on_block_break", Limits::from_settings(), |live| super::package::call_block_break(live, *n, &ev)),
            };
            if verdict.is_some() {
                ev.asked.deliver(player, owner.id());
            }
            if verdict == Some(Verdict::Cancel) {
                return false;
            }
        }
        true
    }

    pub(crate) fn block_broken(&self, player: &Player, world: &Arc<SteelWorld>, pos: BlockPos, state: BlockStateId) {
        for (owner, hook) in &self.block_broken {
            let ev = BrokenEvent { player, world, owner: owner.id(), pos, state, tool: main_hand(player), asked: Asked::default() };
            if after(*owner, "on_block_broken", hook, &ev, super::package::call_block_broken) {
                ev.asked.deliver(player, owner.id());
            }
        }
    }

    pub(crate) fn block_placed(&self, player: &Player, world: &Arc<SteelWorld>, pos: BlockPos, state: BlockStateId) {
        for (owner, hook) in &self.block_placed {
            let ev = PlacedEvent { player, world, owner: owner.id(), pos, state, asked: Asked::default() };
            if after(*owner, "on_block_placed", hook, &ev, super::package::call_block_placed) {
                ev.asked.deliver(player, owner.id());
            }
        }
    }

    pub(crate) fn player_joined(&self, player: &Player, world: &Arc<SteelWorld>) {
        for (owner, hook) in &self.player_joined {
            let ev = JoinedEvent { player, world, owner: owner.id(), asked: Asked::default() };
            if after(*owner, "on_player_joined", hook, &ev, super::package::call_player_joined) {
                ev.asked.deliver(player, owner.id());
            }
        }
    }

    pub(crate) fn player_left(&self, player: &Player, world: &Arc<SteelWorld>) {
        for (owner, hook) in &self.player_left {
            let ev = LeftEvent { player, world, owner: owner.id() };
            after(*owner, "on_player_left", hook, &ev, super::package::call_player_left);
        }
    }
}

/// Runs one after-event handler and applies its world changes; `false` when it didn't run or failed.
pub(crate) fn after<E, F: std::ops::Deref<Target = G>, G: Fn(&E) + ?Sized>(
    owner: ModRef,
    name: &str,
    hook: &Hook<F>,
    ev: &E,
    wasm: impl FnOnce(Option<&mut super::package::Live>, u32, &E) -> Result<(), String>,
) -> bool {
    let done = match hook {
        Hook::Native(f) => owner.enter_writing(name, Limits::from_settings(), |_| {
            f(ev);
            Ok(())
        }),
        Hook::Wasm(n) => owner.enter_writing(name, Limits::from_settings(), |live| wasm(live, *n, ev)),
    };
    let Some(((), writes)) = done else { return false };
    writes.apply(owner);
    true
}

// ---- Where SteelMC calls in (mod.toml) ----

/// Before break: woven `before` the `player_will_destroy` call in `BlockBreakingManager::destroy_block`, right
/// after SteelMC's own refusals. On a cancel it returns `Some(false)` (the break didn't happen) and tells the
/// player's client the block is still there: the block, its block-entity data (a sign's text) and no crack.
#[expect(clippy::too_many_arguments, reason = "the function's and the call's arguments, as woven")]
pub fn block_break<M>(
    _manager: &M,
    player: &&Player,
    world: &&Arc<SteelWorld>,
    pos: &BlockPos,
    state: &BlockStateId,
    _w: &&Arc<SteelWorld>,
    _p: &BlockPos,
    _pl: &&Player,
) -> Option<bool> {
    let allowed = events().is_none_or(|e| e.block_break.is_empty() || e.block_break(player, *pos, *state));
    if allowed {
        if let Some(r) = super::registered() {
            r.loot_files.before_break(world, *pos);
        }
        return None;
    }
    // The delayed break (player tick) ignores the result, so the resync is done here for both paths.
    player.send_packet(CBlockUpdate { pos: *pos, block_state: world.get_block_state(*pos) });
    world.broadcast_block_entity_if_needed(*pos);
    world.broadcast_block_destruction(player.id(), *pos, -1);
    // The client keeps its predicted break until the server acknowledges it, then rebuilds the block with an
    // empty block entity: a sign loses its text. So its data is sent again right after that acknowledgement.
    keep_block_entity(player, world, *pos);
    Some(false)
}

/// A cancelled use or break of a block with a block entity: its data is sent again after the player's next
/// acknowledgement (the client rebuilds a predicted block with an empty one).
pub(crate) fn keep_block_entity(player: &Player, world: &Arc<SteelWorld>, pos: BlockPos) {
    if world.get_block_entity(pos).is_some() {
        KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((player.id(), Arc::downgrade(world), pos));
        ANY_KEPT.store(true, Ordering::Release);
    }
}

/// Blocks with a block entity kept by a cancelled break, waiting for their player's next acknowledgement:
/// (player's entity id, world, position).
static KEPT: Mutex<Vec<(i32, Weak<SteelWorld>, BlockPos)>> = Mutex::new(Vec::new());
/// Whether `KEPT` may have entries: every player's tick checks it, so the lock is taken only when needed.
static ANY_KEPT: AtomicBool = AtomicBool::new(false);

/// Woven `after` the `tick_ack_block_changes` call in the player's tick: resends the block-entity data of
/// blocks a cancelled break kept (see `block_break`), now that the client has its acknowledgement.
pub fn resend_kept_block_entities(player: &Player, _: &mut ()) {
    if !ANY_KEPT.load(Ordering::Acquire) {
        return;
    }
    let mine: Vec<_> = {
        let mut kept = KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let id = player.id();
        let mine = kept.extract_if(.., |(p, _, _)| *p == id).collect();
        ANY_KEPT.store(!kept.is_empty(), Ordering::Release);
        mine
    };
    for (_, world, pos) in mine {
        if let Some(world) = world.upgrade() {
            world.broadcast_block_entity_if_needed(pos);
        }
    }
}

/// After break: woven `before` the `behavior.destroy` call in `destroy_block`, inside
/// `if removed_by_player_break`: the block is removed, its loot comes right after.
pub fn block_broken<M, R>(
    _manager: &M,
    player: &&Player,
    world: &&Arc<SteelWorld>,
    _pos: &BlockPos,
    state: &BlockStateId,
    _w: &&Arc<SteelWorld>,
    pos: &BlockPos,
) -> Option<R> {
    if let Some(events) = events().filter(|e| !e.block_broken.is_empty()) {
        events.block_broken(player, world, *pos, *state);
    }
    None
}

/// After place: woven `before` the `BLOCK_PLACE` game event in `BlockItem::place_with_policy`. Only a player's
/// placement, and only when the placed block is still there.
pub fn block_placed<E, R>(item: &crate::behavior::items::BlockItem, _event: &E, pos: &BlockPos, ctx: &&GameEventContext<'_>) -> Option<R> {
    let player = ctx.source_entity().and_then(crate::entity::Entity::as_player)?;
    let placed = ctx.affected_state()?;
    super::advancements::placed(player, &item.block.key, *pos, placed);
    let events = events().filter(|e| !e.block_placed.is_empty())?;
    let world = player.get_world();
    if world.get_block_state(*pos) == placed {
        events.block_placed(player, &world, *pos, placed);
    }
    None
}

/// Join: woven `before` the `schedule_domain_restores` call in `Server::finish_prepared_player_join`: the player is
/// in the world and their inventory sent (events.md: the join message comes too early).
pub fn player_joined_event<S, T, U, R>(_server: &S, player: &&Arc<Player>, _token: &T, _restores: &U) -> Option<R> {
    super::hud::resend(player);
    super::settings_live::joined(player);
    if let Some(events) = events().filter(|e| !e.player_joined.is_empty()) {
        events.player_joined(player, &player.get_world());
    }
    None
}

/// Leave: woven at the head of `Server::broadcast_player_leave_message`.
pub fn player_left_event<S>(_server: &S, player: &mut &Player) -> Option<()> {
    // Keys first: their `on_released` may hide HUD elements, which needs the player still marked as having
    // Weld Client (else the hide isn't recorded, and the element comes back at the next join).
    super::keys::forget_player(player);
    super::messages::forget_player(player);
    super::menus::forget_player(player.gameprofile.id());
    super::player_breaks::forget(player);
    super::advancements::leave(player);
    if let Some(events) = events().filter(|e| !e.player_left.is_empty()) {
        events.player_left(player, &player.get_world());
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use steel_registry::vanilla_blocks::{DIRT, STONE};
    use steel_utils::types::UpdateFlags;
    use steel_utils::{BlockPos, ChunkPos};

    use super::super::hooks::{Hook, ModRef, Pos};
    use super::{Events, Verdict};
    use crate::inventory::container::Container as _;
    use crate::test_support::{TestPlayerBuilder, fresh_test_world, insert_ready_full_chunk};

    #[test]
    fn a_cancel_stops_the_break_and_later_mods_are_not_asked() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("events_break");
        let player = TestPlayerBuilder::new(Arc::clone(&fixture.world), "EventTester", 4101).build();
        let asked = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&asked);
        let mut events = Events::default();
        events.block_break.push((
            ModRef::of("events_test_a"),
            Hook::Native(Arc::new(|ev| if ev.state().is("minecraft:stone") { Verdict::Cancel } else { Verdict::Allow })),
        ));
        events.block_break.push((
            ModRef::of("events_test_b"),
            Hook::Native(Arc::new(move |_| {
                counted.fetch_add(1, Ordering::Relaxed);
                Verdict::Allow
            })),
        ));
        let pos = BlockPos::new(1, 64, 1);
        assert!(!events.block_break(&player, pos, STONE.default_state()), "the first mod cancelled it");
        assert_eq!(asked.load(Ordering::Relaxed), 0, "the second mod wasn't asked");
        assert!(events.block_break(&player, pos, DIRT.default_state()));
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn after_handlers_run_in_load_order_and_see_earlier_changes() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("events_order");
        let world = &fixture.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let player = TestPlayerBuilder::new(Arc::clone(world), "EventTester", 4102).build();
        let marker = Pos { x: 3, y: 64, z: 3 };
        let saw = Arc::new(AtomicU32::new(0));
        let seen = Arc::clone(&saw);
        let mut events = Events::default();
        // The first mod's change is applied when its handler returns, so the second one sees it.
        events.block_placed.push((
            ModRef::of("events_test_c"),
            Hook::Native(Arc::new(move |ev| ev.world().set_block(marker, super::super::hooks::State::of("minecraft:stone").unwrap()))),
        ));
        events.block_placed.push((
            ModRef::of("events_test_d"),
            Hook::Native(Arc::new(move |ev| {
                if ev.world().block_at(marker).is("minecraft:stone") {
                    seen.fetch_add(1, Ordering::Relaxed);
                }
            })),
        ));
        assert!(world.set_block(BlockPos::new(1, 64, 1), DIRT.default_state(), UpdateFlags::UPDATE_NONE));
        events.block_placed(&player, world, BlockPos::new(1, 64, 1), DIRT.default_state());
        assert_eq!(saw.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_join_handler_gives_items() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("events_join");
        let world = &fixture.world;
        let player = TestPlayerBuilder::new(Arc::clone(world), "EventTester", 4103).build();
        let mut events = Events::default();
        events.player_joined.push((ModRef::of("events_test_e"), Hook::Native(Arc::new(|ev| ev.give("minecraft:bread", 2)))));
        events.player_joined(&player, world);
        let bread: i32 = player.inventory.lock().items().iter().filter(|s| s.item().key.path == "bread").map(|s| s.count).sum();
        assert_eq!(bread, 2);
    }
}
