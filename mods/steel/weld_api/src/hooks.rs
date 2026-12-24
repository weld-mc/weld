//! Block hooks (design, wasm.md §4 "Hooks" and §5): a mod's own code, run when something happens to one of
//! its blocks. Given as closures (or functions) on the block builder:
//!
//! ```ignore
//! reg.block("ruby_lamp").copy_of("minecraft:redstone_lamp").vanilla_behavior().drops(Loot::itself())
//!     .on_used(|ctx| {
//!         if ctx.held().is("minecraft:stick") {
//!             ctx.tell_player("The lamp hums.");
//!             return Used::Handled;   // done: vanilla's use doesn't run
//!         }
//!         Used::Pass                  // the base behaviour (and the held item's use) runs
//!     })
//!     .register();
//! ```
//!
//! Two deciding hooks (they replace the base, with a way back to it):
//! - `on_used`: a player right-clicks the block (SteelMC's `use_item_on`, once per hand);
//! - `on_drops`: what it drops, the rare escape hatch next to `.drops(Loot)`: `Drops::Default` is the declared
//!   loot.
//!
//! Four reacting hooks (step 7a): they run **after** the base behaviour, with the block's state as the base left
//! it (and not at all if the base removed the block):
//! - `on_placed`: the block's state changed (placed, or any later change that keeps it this block);
//! - `on_neighbor_changed`: a neighbouring block changed;
//! - `on_scheduled_tick`: a tick it asked for (`World::schedule_tick`) is due;
//! - `on_random_tick`: a random tick (giving a block this hook makes it randomly ticking).
//!
//! `on_used` and the reacting hooks get a `World` (`ctx.world()`): reads, and changes that are applied when the
//! hook returns (`writes.rs`).
//!
//! Every call into a mod goes through `ModRef::call`: one call into a mod at a time (the mod's lock, the same
//! rule as for WebAssembly mods, where an instance can't run twice at once), never a call into any mod from
//! inside one (the marker), and a mod that fails is switched off for the rest of the run (its blocks keep their
//! base behaviour and declared drops).

use std::cell::Cell;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use serde::{Deserialize, Serialize};

use steel_protocol::packets::game::CSystemChat;
use steel_registry::blocks::BlockRef;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::item_stack::ItemStack;
use steel_registry::{REGISTRY, RegistryExt, TaggedRegistryExt};
use steel_utils::locks::SyncMutex;
use steel_utils::{BlockPos, BlockStateId, Direction, Identifier};
use text_components::TextComponent;

use crate::player::Player;
use crate::server::Server;
use crate::world::{LevelReader as _, World as SteelWorld};

// ---- What a hook returns ----

/// What an `on_used` hook decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Used {
    /// Done: the base behaviour and the held item's use don't run.
    Handled,
    /// Not handled: the base behaviour runs (and, if it passes too, the held item's use).
    Pass,
}

/// What an `on_drops` hook decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Drops {
    /// The block's declared drops (`.drops(..)`).
    Default,
    /// These instead: item keys and counts.
    Items(Vec<(String, i32)>),
}

impl Drops {
    /// These items instead of the declared drops: `Drops::items([("minecraft:coal", 2)])`.
    pub fn items<'s>(list: impl IntoIterator<Item = (&'s str, i32)>) -> Self {
        Self::Items(list.into_iter().map(|(k, n)| (k.to_owned(), n)).collect())
    }
}

// ---- What a hook sees ----

/// A block position.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl From<BlockPos> for Pos {
    fn from(p: BlockPos) -> Self {
        Self { x: p.x(), y: p.y(), z: p.z() }
    }
}

impl From<Pos> for BlockPos {
    fn from(p: Pos) -> Self {
        Self::new(p.x, p.y, p.z)
    }
}

/// A side of a block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Face {
    Down,
    Up,
    North,
    South,
    West,
    East,
}

impl From<Direction> for Face {
    fn from(d: Direction) -> Self {
        match d {
            Direction::Down => Self::Down,
            Direction::Up => Self::Up,
            Direction::North => Self::North,
            Direction::South => Self::South,
            Direction::West => Self::West,
            Direction::East => Self::East,
        }
    }
}

/// Which hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hand {
    Main,
    Off,
}

/// An item stack a hook looks at: a copy, whose values (`Registrar::item_data`) can be changed when it's in a hand or worn.
#[derive(Debug, Clone)]
pub struct Held {
    pub(super) stack: ItemStack,
    /// Whose hand or extra slot it's in, where a hook may change it (`values`).
    pub(super) at: Option<super::values::At>,
}

impl Held {
    pub(super) const fn new(stack: ItemStack) -> Self {
        Self { stack, at: None }
    }
    /// What `entity` has in a hand.
    pub(super) fn in_hand(stack: ItemStack, entity: &dyn crate::entity::Entity, hand: steel_utils::types::InteractionHand) -> Self {
        Self { stack, at: super::values::At::new(entity, super::values::Place::Hand(hand)) }
    }
    /// What a player wears in an extra slot.
    pub(super) fn worn(stack: ItemStack, player: &Player, place: usize) -> Self {
        Self { stack, at: super::values::At::new(player, super::values::Place::Worn(place)) }
    }

    /// The item's key, as "minecraft:stick"; "minecraft:air" for an empty hand.
    #[must_use]
    pub fn item(&self) -> String {
        self.stack.item.key.to_string()
    }

    /// Whether it's this item.
    #[must_use]
    pub fn is(&self, item: &str) -> bool {
        item.parse::<Identifier>().is_ok_and(|id| self.stack.item.key == id)
    }

    /// Whether the hand is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    /// How many.
    #[must_use]
    pub fn count(&self) -> i32 {
        self.stack.count()
    }

    /// An enchantment's level (0 without it).
    #[must_use]
    pub fn enchantment(&self, id: &str) -> i32 {
        id.parse::<Identifier>().map_or(0, |id| self.stack.get_enchantment_level(&id))
    }

    /// Whether the item is in this item tag.
    #[must_use]
    pub fn in_tag(&self, tag: &str) -> bool {
        super::asking::tag(tag).is_some_and(|tag| REGISTRY.items.is_in_tag(self.stack.item, &tag))
    }

    /// What's in it, for a bag (`ItemBuilder::keeps`) or a filled crate (`keeps_items_when_broken`): each slot with something in it.
    #[must_use]
    pub fn kept(&self) -> Vec<(String, Self)> {
        super::kept::bag::inside(&self.stack).into_iter().map(|(slot, stack)| (slot, Self::new(stack))).collect()
    }
}

/// A block state a hook looks at.
#[derive(Debug, Clone, Copy)]
pub struct State {
    pub(super) state: BlockStateId,
}

impl State {
    /// Whether the block is in this tag, `"minecraft:logs"` (a `#` in front is fine).
    #[must_use]
    pub fn in_tag(&self, tag: &str) -> bool {
        use steel_registry::blocks::block_state_ext::BlockStateExt as _;
        super::asking::tag(tag).is_some_and(|tag| REGISTRY.blocks.is_in_tag(self.state.get_block(), &tag))
    }

    /// The block's key, as "example_gems:ruby_lamp".
    #[must_use]
    pub fn block(&self) -> String {
        self.state.get_block().key.to_string()
    }

    /// Whether it's this block.
    #[must_use]
    pub fn is(&self, block: &str) -> bool {
        block.parse::<Identifier>().is_ok_and(|id| self.state.get_block().key == id)
    }

    /// A property's value ("true", "north", ...), if the block has it.
    #[must_use]
    pub fn property(&self, name: &str) -> Option<String> {
        self.state.get_property_str(name).map(str::to_owned)
    }

    /// A block's default state: `State::of("minecraft:redstone_lamp")`. `None` if there's no such block.
    #[must_use]
    pub fn of(block: &str) -> Option<Self> {
        let block = REGISTRY.blocks.by_key(&block.parse::<Identifier>().ok()?)?;
        Some(Self { state: REGISTRY.blocks.get_default_state_id(block) })
    }

    /// This state with one property changed: `state.with("lit", "true")`. `None` if the block has no such
    /// property or value.
    #[must_use]
    pub fn with(&self, property: &str, value: &str) -> Option<Self> {
        let block = self.state.get_block();
        let mut props: Vec<(&str, &str)> = REGISTRY.blocks.properties(self.state).collect();
        let slot = props.iter_mut().find(|(name, _)| *name == property)?;
        slot.1 = value;
        Some(Self { state: REGISTRY.blocks.state_id_from_properties(&block.key, &props)? })
    }
}

impl State {
    /// Air (a stand-in when a context is missing; see `package::State::lent`).
    pub(super) fn air() -> Self {
        Self { state: steel_registry::vanilla_blocks::AIR.default_state() }
    }

    /// Its number while the server runs, for packages.
    pub(super) const fn number(self) -> u32 {
        self.state.0 as u32
    }

    /// The state with a number; air for one that isn't any's.
    pub(super) fn numbered(number: u32) -> Self {
        u16::try_from(number).ok().map(BlockStateId).filter(|&s| REGISTRY.blocks.by_state_id(s).is_some()).map_or_else(Self::air, |state| Self { state })
    }

    /// Its block, and each property with its value.
    pub(super) fn about(self) -> (String, Vec<(String, String)>) {
        (self.block(), REGISTRY.blocks.properties(self.state).map(|(name, value)| (name.to_owned(), value.to_owned())).collect())
    }

    /// The block at `pos` in `world`.
    pub(super) fn at(world: &Arc<SteelWorld>, pos: Pos) -> Self {
        Self { state: world.get_block_state(pos.into()) }
    }

    /// Its id within this run.
    pub(super) const fn id(self) -> BlockStateId {
        self.state
    }
}

// ---- The world, for hooks that may change it ----

/// The world as a hook that may change it sees it (`ctx.world()`). Reads are immediate; changes are queued and
/// applied once the hook returns, in order, through SteelMC's own calls (so reads in the same call don't see
/// them). Changes to an unloaded chunk are dropped.
pub struct World<'a> {
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    /// The hook's own block: what `schedule_tick` schedules (`None` in events: the block at the position).
    pub(super) block: Option<BlockRef>,
}

impl World<'_> {
    /// The block at a position.
    #[must_use]
    pub fn block_at(&self, pos: Pos) -> State {
        State::at(self.world, pos)
    }

    /// Sets the block at `pos` (with block updates, as vanilla's `setBlock` with all flags).
    pub fn set_block(&self, pos: Pos, state: State) {
        super::writes::queue(self.world, super::writes::Change::Block { pos: pos.into(), state: state.state });
    }

    /// An entity of this world (a player too), by its id (`EntityView::uuid`), to read or change; `None` when it's gone.
    #[must_use]
    pub fn entity(&self, id: &str) -> Option<super::events_ii::EntityView<'static>> {
        super::entities::find_in(self.world, &id.parse().ok()?).map(super::events_ii::EntityView::shared)
    }

    /// Puts a new mob at a block, when the hook returns: `world.spawn(golem, pos)`, `world.spawn("minecraft:pig", pos)`. Any that
    /// `/summon` can make; a monster not in Peaceful.
    pub fn spawn(&self, kind: impl AsRef<str>, pos: Pos) {
        match super::entities::summonable(kind.as_ref()) {
            Ok(kind) => super::writes::queue(self.world, super::writes::Change::Spawn { pos: pos.into(), kind }),
            Err(e) => log::error!("[Weld API] mod `{}`: spawn: {e}", self.owner),
        }
    }

    /// Asks for a scheduled tick of this hook's block at `pos` in `delay_ticks` ticks: its `on_scheduled_tick`
    /// (and its base's tick) runs then, if the block is still there. In an event: of the block at `pos` now.
    pub fn schedule_tick(&self, pos: Pos, delay_ticks: i32) {
        let block = self.block.unwrap_or_else(|| self.world.get_block_state(pos.into()).get_block());
        let change = super::writes::Change::Tick { pos: pos.into(), block, delay: delay_ticks.max(1) };
        super::writes::queue(self.world, change);
    }

    /// Drops items at `pos`, as a broken block does: `world.drop_items(pos, [("minecraft:coal", 2)])`. Unknown
    /// items are skipped with an error in the log.
    pub fn drop_items<'s>(&self, pos: Pos, items: impl IntoIterator<Item = (&'s str, i32)>) {
        let list = items.into_iter().map(|(k, n)| (k.to_owned(), n)).collect();
        let stacks = stacks(self.owner, list);
        if !stacks.is_empty() {
            super::writes::queue(self.world, super::writes::Change::Drop { pos: pos.into(), stacks });
        }
    }

    /// Drops an item with its values, as `drop_items`: `world.drop_item(pos, Item::new("gems:wand").with(&charge, 100))`.
    pub fn drop_item(&self, pos: Pos, item: super::values::Item) {
        match item.stack() {
            Ok(stack) if stack.is_empty() => {}
            Ok(stack) => super::writes::queue(self.world, super::writes::Change::Drop { pos: pos.into(), stacks: vec![stack] }),
            Err(why) => log::error!("[Weld API] mod `{}`: nothing is dropped: {why}", self.owner),
        }
    }

    /// Rolls a loot table and drops what it gives at `pos`: `world.drop_loot(pos, "ruby:chests/shrine")`. Any table that
    /// isn't a block's, vanilla's or a mod's; an unknown one is skipped with an error in the log.
    pub fn drop_loot(&self, pos: Pos, table: &str) {
        match table.parse() {
            Ok(table) => super::writes::queue(self.world, super::writes::Change::Loot { pos: pos.into(), table }),
            Err(e) => log::error!("[Weld API] mod `{}`: drop_loot: \"{table}\": {e}", self.owner),
        }
    }

    /// Moves up to `n` items from the block at `from` to the one at `to`, as a hopper would: vanilla's containers and
    /// mods', each by its own rules for what goes in and out. Only `item`, or anything for `None`:
    /// `world.move_items(chest, ctx.pos(), "minecraft:coal", 1)`. Nothing moves where there's no container.
    pub fn move_items<'s>(&self, from: Pos, to: Pos, item: impl Into<Option<&'s str>>, n: i32) {
        let item = match item.into() {
            None => None,
            Some(key) => match key.parse::<Identifier>().ok().and_then(|id| REGISTRY.items.by_key(&id)) {
                Some(item) => Some(item),
                None => return log::error!("[Weld API] mod `{}`: \"{key}\" is not an item, so none is moved", self.owner),
            },
        };
        super::writes::queue(self.world, super::writes::Change::Items { from: from.into(), to: to.into(), item, n });
    }

    /// A sound at a block, for everyone near: `ctx.world().sound(ctx.pos(), hum).volume(0.5).play()`. The mod's own
    /// (`Registrar::sound`) or a name, "minecraft:block.anvil.land".
    pub fn sound(&self, pos: Pos, sound: impl AsRef<str>) -> super::sounds::WorldSound<'_> {
        super::sounds::WorldSound {
            world: self.world,
            owner: self.owner,
            sound: sound.as_ref().to_owned(),
            pos,
            kind: super::sounds::SoundKind::default(),
            volume: 1.0,
            pitch: 1.0,
        }
    }

    /// Particles at a block, for everyone near: `ctx.world().particles(ctx.pos(), sparkle).count(5).spread(0.5).send()`. The
    /// mod's own (`Registrar::particle`), a name such as "minecraft:heart", or a `Particle::dust(0xE0115F, 1.0)`.
    pub fn particles(&self, pos: Pos, particle: impl Into<super::particles::Particle>) -> super::particles::WorldParticles<'_> {
        super::particles::WorldParticles {
            world: self.world,
            owner: self.owner,
            particle: particle.into(),
            pos,
            at: [0.5; 3],
            count: 1,
            spread: 0.0,
            speed: 0.0,
        }
    }

    /// The number `name` of the block at `pos` (its own `.number` or progress bar), any mod's; `None` when it keeps none
    /// of that name.
    #[must_use]
    pub fn number(&self, pos: Pos, name: &str) -> Option<i32> {
        super::kept::moving::number(self.world, pos.into(), name)
    }

    /// Moves up to `n` of the number `name` (energy, a fluid) from one block to another, both keeping a number of that name:
    /// as much as the first has and the other's max allows.
    pub fn move_number(&self, from: Pos, to: Pos, name: &str, n: i32) {
        super::writes::queue(self.world, super::writes::Change::Number { from: from.into(), to: to.into(), name: name.to_owned(), n });
    }
}

/// What an `on_used` hook gets.
pub struct UseContext<'a> {
    pub(super) player: &'a Player,
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    pub(super) hand: Hand,
    pub(super) held: Held,
    pub(super) pos: Pos,
    pub(super) state: State,
    pub(super) face: Face,
    pub(super) upper: bool,
    pub(super) kept: Option<super::kept::Kept>,
    /// The screen `open_menu` asked for: opening one locks containers, so it waits until the hook is done.
    pub(super) open: std::cell::RefCell<Option<(super::menus::ModMenu, String)>>,
}

impl UseContext<'_> {
    /// The player as an entity, to read and change: `ctx.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
    #[must_use]
    pub fn player(&self) -> super::events_ii::EntityView<'_> {
        super::events_ii::EntityView::player(self.player)
    }
    /// The items and numbers the block keeps (`.keeps`, `.slot`, `.number`); none for a block that keeps nothing.
    #[must_use]
    pub const fn kept(&self) -> Option<&super::kept::Kept> {
        self.kept.as_ref()
    }
    /// Moves up to `n` of the items in the hand used into a slot of the block, as they are (enchantments and all), as far
    /// as the slot accepts them; returns how many moved. In creative mode the hand keeps them.
    pub fn put_held(&self, slot: &str, n: i32) -> i32 {
        self.kept.as_ref().expect("put_held is for a block that keeps something").put_held(slot, n)
    }
    /// Moves up to `n` items from a slot of the block to the player, as they are, as far as they fit; returns how many
    /// moved.
    pub fn give(&self, slot: &str, n: i32) -> i32 {
        self.kept.as_ref().expect("give is for a block that keeps something").give(slot, n)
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
        self.player.gameprofile.name().to_owned()
    }
    /// The player's id (a UUID).
    #[must_use]
    pub fn player_id(&self) -> String {
        self.player.gameprofile.id().to_string()
    }
    /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows_player(self.player)
    }

    /// The hand used (the hook runs once per hand, main hand first).
    #[must_use]
    pub const fn hand(&self) -> Hand {
        self.hand
    }

    /// What's in that hand.
    #[must_use]
    pub const fn held(&self) -> &Held {
        &self.held
    }

    /// Where the block is.
    #[must_use]
    pub const fn pos(&self) -> Pos {
        self.pos
    }

    /// The block's state.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// The side clicked.
    #[must_use]
    pub const fn face(&self) -> Face {
        self.face
    }

    /// Whether the upper half of a two-high block was clicked; `pos` and `state` are the lower half's.
    #[must_use]
    pub const fn clicked_upper(&self) -> bool {
        self.upper
    }

    /// The block at another position.
    #[must_use]
    pub fn block_at(&self, pos: Pos) -> State {
        State { state: self.world.get_block_state(pos.into()) }
    }

    /// Sends the player a line in chat.
    pub fn tell_player(&self, message: &str) {
        self.player.send_packet(CSystemChat { content: TextComponent::plain(message.to_owned()), overlay: false });
    }

    /// The world, to change it (applied when the hook returns; after the base if it answers `Pass`).
    #[must_use]
    pub fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: Some(self.state.state.get_block()) }
    }

    /// Opens one of the mod's screens for the player when the hook returns, from this block (a
    /// `reach_from_block` screen closes when the block goes or the player walks away). `false` when it can't
    /// open: the player has no Weld Client, the screen didn't register, or another block keeps it. Answer
    /// `Used::Handled` after it. A screen this block keeps needs no call: it opens by itself.
    pub fn open_menu(&self, menu: super::menus::ModMenu, title: &str) -> bool {
        let can = super::menus::can_open(menu, self.player, Some(self.state.state.get_block()));
        if can {
            *self.open.borrow_mut() = Some((menu, title.to_owned()));
        }
        can
    }
}

/// What a `placed_as` hook gets: a block of the mod's about to be placed.
pub struct PlacingContext {
    pub(super) world: Arc<SteelWorld>,
    pub(super) pos: Pos,
    pub(super) state: State,
    pub(super) face: Face,
    pub(super) spot: [f64; 3],
    pub(super) sneaking: bool,
    pub(super) player: Option<String>,
}

impl PlacingContext {
    /// Where it goes.
    #[must_use]
    pub const fn pos(&self) -> Pos {
        self.pos
    }
    /// The state it would be placed in.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }
    /// The side of the other block that was clicked: `Up` when it goes on top of one.
    #[must_use]
    pub const fn face(&self) -> Face {
        self.face
    }
    /// The spot clicked, from the corner of where the block goes: 0 to 1 to the east, up and to the south.
    #[must_use]
    pub const fn spot(&self) -> [f64; 3] {
        self.spot
    }
    /// Whether the player sneaks.
    #[must_use]
    pub const fn sneaking(&self) -> bool {
        self.sneaking
    }
    /// The player's id, or none when a machine places it.
    #[must_use]
    pub fn player_id(&self) -> Option<String> {
        self.player.clone()
    }
    /// The block at a position.
    #[must_use]
    pub fn block_at(&self, pos: Pos) -> State {
        State::at(&self.world, pos)
    }
}

/// What an `on_drops` hook gets.
pub struct DropsContext<'a> {
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) tool: Held,
    pub(super) explosion: Option<f32>,
    pub(super) pos: Pos,
    pub(super) state: State,
}

impl DropsContext<'_> {
    /// The tool (an empty hand when the block wasn't broken by a player).
    #[must_use]
    pub const fn tool(&self) -> &Held {
        &self.tool
    }

    /// The explosion's radius, when an explosion broke it.
    #[must_use]
    pub const fn explosion(&self) -> Option<f32> {
        self.explosion
    }

    /// Where the block is.
    #[must_use]
    pub const fn pos(&self) -> Pos {
        self.pos
    }

    /// The state being broken.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// The block at another position.
    #[must_use]
    pub fn block_at(&self, pos: Pos) -> State {
        State { state: self.world.get_block_state(pos.into()) }
    }
}

/// What an `on_placed` hook gets: the block's state changed (placed, or changed while staying this block).
pub struct PlacedContext<'a> {
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    pub(super) pos: Pos,
    pub(super) state: State,
    pub(super) old_state: State,
    pub(super) moved_by_piston: bool,
}

impl PlacedContext<'_> {
    /// Where the block is.
    #[must_use]
    pub const fn pos(&self) -> Pos {
        self.pos
    }

    /// Its state now.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// The state before: another block when it was just placed, this one when only its state changed.
    #[must_use]
    pub const fn old_state(&self) -> State {
        self.old_state
    }

    /// Whether a piston moved it here.
    #[must_use]
    pub const fn moved_by_piston(&self) -> bool {
        self.moved_by_piston
    }

    /// The block at another position.
    #[must_use]
    pub fn block_at(&self, pos: Pos) -> State {
        State::at(self.world, pos)
    }

    /// The world, to change it (applied when the hook returns).
    #[must_use]
    pub fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: Some(self.state.state.get_block()) }
    }
}

/// What an `on_neighbor_changed` hook gets: a neighbouring block changed.
pub struct NeighborContext<'a> {
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    pub(super) pos: Pos,
    pub(super) state: State,
    pub(super) from_block: BlockRef,
    pub(super) kept: Option<super::kept::Kept>,
}

impl NeighborContext<'_> {
    /// The items and numbers the block keeps; none for a block that keeps nothing.
    #[must_use]
    pub const fn kept(&self) -> Option<&super::kept::Kept> {
        self.kept.as_ref()
    }

    /// Where the block is.
    #[must_use]
    pub const fn pos(&self) -> Pos {
        self.pos
    }

    /// Its state.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// The block that caused the update, as "minecraft:redstone_wire".
    #[must_use]
    pub fn from_block(&self) -> String {
        self.from_block.key.to_string()
    }

    /// The block at another position.
    #[must_use]
    pub fn block_at(&self, pos: Pos) -> State {
        State::at(self.world, pos)
    }

    /// The world, to change it (applied when the hook returns).
    #[must_use]
    pub fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: Some(self.state.state.get_block()) }
    }
}

/// What `on_scheduled_tick` and `on_random_tick` hooks get.
pub struct TickContext<'a> {
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    pub(super) pos: Pos,
    pub(super) state: State,
    pub(super) kept: Option<super::kept::Kept>,
}

impl TickContext<'_> {
    /// The items and numbers the block keeps; none for a block that keeps nothing.
    #[must_use]
    pub const fn kept(&self) -> Option<&super::kept::Kept> {
        self.kept.as_ref()
    }

    /// Where the block is.
    #[must_use]
    pub const fn pos(&self) -> Pos {
        self.pos
    }

    /// Its state.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// The block at another position.
    #[must_use]
    pub fn block_at(&self, pos: Pos) -> State {
        State::at(self.world, pos)
    }

    /// The world, to change it (applied when the hook returns).
    #[must_use]
    pub fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: Some(self.state.state.get_block()) }
    }
}

pub(crate) type UsedHook = Arc<dyn Fn(&UseContext<'_>) -> Used + Send + Sync>;
pub(crate) type DropsHook = Arc<dyn Fn(&DropsContext<'_>) -> Drops + Send + Sync>;
pub(crate) type PlacedAsHook = Arc<dyn Fn(&PlacingContext) -> Option<State> + Send + Sync>;
pub(crate) type PlacedHook = Arc<dyn Fn(&PlacedContext<'_>) + Send + Sync>;
pub(crate) type NeighborHook = Arc<dyn Fn(&NeighborContext<'_>) + Send + Sync>;
pub(crate) type TickHook = Arc<dyn Fn(&TickContext<'_>) + Send + Sync>;
pub(crate) type BlockTickHook = Arc<dyn Fn(&super::kept::BlockContext<'_>) + Send + Sync>;

/// A hook: a woven mod's closure, or a WebAssembly mod's hook number (its `call-used`/`call-drops`).
#[derive(Clone)]
pub(crate) enum Hook<F> {
    Native(F),
    Wasm(u32),
}

impl<F> std::fmt::Debug for Hook<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Native(_) => f.write_str("Native"),
            Self::Wasm(n) => write!(f, "Wasm({n})"),
        }
    }
}

/// The hooks a block was given (on its builder).
#[derive(Clone, Default)]
pub(crate) struct HookSet {
    pub used: Option<Hook<UsedHook>>,
    pub drops: Option<Hook<DropsHook>>,
    pub placed: Option<Hook<PlacedHook>>,
    pub neighbor_changed: Option<Hook<NeighborHook>>,
    pub scheduled_tick: Option<Hook<TickHook>>,
    pub random_tick: Option<Hook<TickHook>>,
    pub block_tick: Option<Hook<BlockTickHook>>,
    pub placed_as: Option<Hook<PlacedAsHook>>,
    /// The trees it grows, as a sapling (`woodwork`).
    pub grows: Vec<String>,
}

/// A WebAssembly mod's hook numbers for one block (`package.rs` replays them).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WasmHooks {
    pub used: Option<u32>,
    pub drops: Option<u32>,
    pub placed: Option<u32>,
    pub neighbor_changed: Option<u32>,
    pub scheduled_tick: Option<u32>,
    pub random_tick: Option<u32>,
    pub block_tick: Option<u32>,
    pub placed_as: Option<u32>,
}

impl HookSet {
    /// Sets the hooks a WebAssembly mod gave by number.
    pub(crate) fn set_wasm(&mut self, w: WasmHooks) {
        fn set<F>(slot: &mut Option<Hook<F>>, n: Option<u32>) {
            if let Some(n) = n {
                *slot = Some(Hook::Wasm(n));
            }
        }
        set(&mut self.used, w.used);
        set(&mut self.drops, w.drops);
        set(&mut self.placed, w.placed);
        set(&mut self.neighbor_changed, w.neighbor_changed);
        set(&mut self.scheduled_tick, w.scheduled_tick);
        set(&mut self.random_tick, w.random_tick);
        set(&mut self.block_tick, w.block_tick);
        set(&mut self.placed_as, w.placed_as);
    }
}

/// A block's hooks, and the mod they belong to.
#[derive(Clone)]
pub(crate) struct BlockHooks {
    pub owner: ModRef,
    pub on: HookSet,
    /// Whether the block keeps items or numbers (`kept`): its hooks run with them locked.
    pub keeps: bool,
    /// Whether its item holds them (`keeps_items_when_broken`).
    pub holds: bool,
    /// Two blocks high: the hooks are about the lower half.
    pub two_high: bool,
}

/// What an `on_used` that ran leaves to do: its world changes, then the screen it asked for.
pub(crate) struct AfterUse {
    writes: super::writes::Writes,
    open: Option<(super::menus::ModMenu, String)>,
}

impl AfterUse {
    pub(crate) fn apply(self, owner: ModRef, player: &Player, pos: BlockPos, block: BlockRef) {
        self.writes.apply(owner);
        if let Some((menu, title)) = self.open {
            super::menus::open(menu, TextComponent::plain(title), player, Some((pos, block)));
        }
    }
}

impl BlockHooks {
    /// Lends what the block keeps to a hook. `Err`: it keeps something, but the block has gone meanwhile, so the hook
    /// doesn't run.
    fn lend(&self, world: &Arc<SteelWorld>, pos: BlockPos, player: Option<&Player>) -> Result<Option<super::kept::Kept>, ()> {
        if !self.keeps || self.owner.is_off() {
            return Ok(None);
        }
        super::kept::Kept::lend(world, pos, player).map(Some).ok_or(())
    }

    /// Something happened to the block: it works again if it sleeps (`kept`).
    pub(crate) fn wake(&self, world: &Arc<SteelWorld>, pos: BlockPos) {
        if self.on.block_tick.is_some() {
            super::kept::wake(world, pos);
        }
    }

    /// Runs `on_used`; `None` when there is none or it didn't run (the base runs then).
    pub(crate) fn used(
        &self,
        state: BlockStateId,
        world: &Arc<SteelWorld>,
        pos: BlockPos,
        player: &Player,
        hand: steel_utils::types::InteractionHand,
        face: Direction,
        held: ItemStack,
        upper: bool,
    ) -> Option<(Used, AfterUse)> {
        let hook = self.on.used.as_ref()?;
        let used = hand;
        let hand = match hand {
            steel_utils::types::InteractionHand::MainHand => Hand::Main,
            steel_utils::types::InteractionHand::OffHand => Hand::Off,
        };
        let ctx = UseContext {
            player,
            world,
            owner: self.owner.id(),
            hand,
            held: Held::in_hand(held, player, used),
            pos: pos.into(),
            state: State { state },
            face: face.into(),
            upper,
            kept: self.lend(world, pos, Some(player)).ok()?.map(|k| k.with_player(player, hand)),
            open: std::cell::RefCell::default(),
        };
        let limits = Limits::from_settings();
        let done = match hook {
            Hook::Native(hook) => self.owner.enter_writing("on_used", limits, |_| Ok(hook(&ctx))),
            Hook::Wasm(n) => self.owner.enter_writing("on_used", limits, |live| super::package::call_used(live, *n, &ctx)),
        };
        let UseContext { kept, open, .. } = ctx;
        kept.map(super::kept::Kept::finish);
        done.map(|(used, writes)| (used, AfterUse { writes, open: open.into_inner() }))
    }

    /// Runs `placed_as` on the state the block would have; `None` when there is none or it didn't run.
    pub(crate) fn placed_as(&self, state: BlockStateId, context: &crate::behavior::BlockPlaceContext<'_>) -> Option<Option<State>> {
        let hook = self.on.placed_as.as_ref()?;
        let (pos, spot) = (context.place_pos(), context.click_location());
        let ctx = PlacingContext {
            world: Arc::clone(context.world),
            pos: pos.into(),
            state: State { state },
            face: context.clicked_face().into(),
            spot: [spot.x - f64::from(pos.x()), spot.y - f64::from(pos.y()), spot.z - f64::from(pos.z())],
            sneaking: context.is_secondary_use_active(),
            player: context.player().map(|p| p.gameprofile.id().to_string()),
        };
        match hook {
            Hook::Native(hook) => self.owner.call("placed_as", || hook(&ctx)),
            Hook::Wasm(n) => self.owner.enter("placed_as", Limits::from_settings(), |live| super::package::call_placed_as(live, *n, ctx)),
        }
    }

    /// The half a hook is about: the lower one of a two-high block, where what it keeps is.
    pub(crate) fn main_half(&self, state: BlockStateId, pos: BlockPos) -> (BlockStateId, BlockPos) {
        if self.two_high && super::own_states::is_upper(state) { (super::own_states::lower(state), pos.below()) } else { (state, pos) }
    }

    /// Whether this is the half hooks aren't about.
    pub(crate) fn is_upper(&self, state: BlockStateId) -> bool {
        self.two_high && super::own_states::is_upper(state)
    }

    /// Runs `on_drops`; `None` when there is none or it didn't run (the declared drops are used then).
    pub(crate) fn drops(&self, state: BlockStateId, world: &Arc<SteelWorld>, pos: BlockPos, tool: ItemStack, explosion: Option<f32>) -> Option<Drops> {
        let hook = self.on.drops.as_ref()?;
        let ctx = DropsContext { world, tool: Held::new(tool), explosion, pos: pos.into(), state: State { state } };
        match hook {
            Hook::Native(hook) => self.owner.call("on_drops", || hook(&ctx)),
            Hook::Wasm(n) => self.owner.enter("on_drops", Limits::from_settings(), |live| super::package::call_drops(live, *n, &ctx)),
        }
    }

    /// The block's state at `pos` now, if it's still the block `state` is of: a reacting hook runs after the
    /// base, which may have changed or removed the block.
    fn still_there(state: BlockStateId, world: &Arc<SteelWorld>, pos: BlockPos) -> Option<State> {
        let now = world.get_block_state(pos);
        std::ptr::eq(now.get_block(), state.get_block()).then_some(State { state: now })
    }

    /// Runs a reacting hook, lets go of what it was lent, and applies its changes.
    fn react<C, F>(
        &self,
        name: &str,
        hook: &Hook<F>,
        ctx: C,
        native: impl FnOnce(&F, &C),
        wasm: impl FnOnce(Option<&mut super::package::Live>, u32, &C) -> Result<(), String>,
        kept: impl FnOnce(C) -> Option<super::kept::Kept>,
    ) {
        let limits = Limits::from_settings();
        let done = match hook {
            Hook::Native(f) => self.owner.enter_writing(name, limits, |_| {
                native(f, &ctx);
                Ok(())
            }),
            Hook::Wasm(n) => self.owner.enter_writing(name, limits, |live| wasm(live, *n, &ctx)),
        };
        kept(ctx).map(super::kept::Kept::finish);
        if let Some(((), writes)) = done {
            writes.apply(self.owner);
        }
    }

    /// `on_placed`, after the base's `on_place`.
    pub(crate) fn placed(&self, state: BlockStateId, world: &Arc<SteelWorld>, pos: BlockPos, old_state: BlockStateId, moved_by_piston: bool) {
        let Some(hook) = &self.on.placed else { return };
        let Some(now) = Self::still_there(state, world, pos) else { return };
        let ctx = PlacedContext { world, owner: self.owner.id(), pos: pos.into(), state: now, old_state: State { state: old_state }, moved_by_piston };
        self.react("on_placed", hook, ctx, |f, c| f(c), super::package::call_placed, |_| None);
    }

    /// `on_neighbor_changed`, after the base's `handle_neighbor_changed`.
    pub(crate) fn neighbor_changed(&self, state: BlockStateId, world: &Arc<SteelWorld>, pos: BlockPos, from_block: BlockRef) {
        let Some(hook) = &self.on.neighbor_changed else { return };
        let Some(now) = Self::still_there(state, world, pos) else { return };
        let Ok(kept) = self.lend(world, pos, None) else { return };
        let ctx = NeighborContext { world, owner: self.owner.id(), pos: pos.into(), state: now, from_block, kept };
        self.react("on_neighbor_changed", hook, ctx, |f, c| f(c), super::package::call_neighbor_changed, |c| c.kept);
    }

    /// `on_scheduled_tick` or `on_random_tick`, after the base's.
    pub(crate) fn tick(&self, random: bool, state: BlockStateId, world: &Arc<SteelWorld>, pos: BlockPos) {
        let (hook, name) = if random { (&self.on.random_tick, "on_random_tick") } else { (&self.on.scheduled_tick, "on_scheduled_tick") };
        let Some(hook) = hook else { return };
        // A package's random tick waits for the world tick's batch (`flush_random_ticks`): one call per mod.
        if let (true, Hook::Wasm(n)) = (random, hook) {
            RANDOM_TICKS.with_borrow_mut(|b| b.push(Picked { owner: self.owner, hook: *n, pos, state }));
            return;
        }
        let Some(now) = Self::still_there(state, world, pos) else { return };
        let Ok(kept) = self.lend(world, pos, None) else { return };
        let ctx = TickContext { world, owner: self.owner.id(), pos: pos.into(), state: now, kept };
        let wasm = move |live: Option<&mut super::package::Live>, n: u32, c: &TickContext<'_>| super::package::call_tick(live, random, n, c);
        self.react(name, hook, ctx, |f, c| f(c), wasm, |c| c.kept);
    }
}

/// An item as `/give` writes it: a name, or one with components, `minecraft:potion[potion_contents={potion:"minecraft:water"}]`.
pub(crate) fn item_from(text: &str) -> Result<ItemStack, String> {
    if !text.contains('[') {
        let item = text.parse::<Identifier>().ok().and_then(|id| REGISTRY.items.by_key(&id));
        return item.map(ItemStack::new).ok_or_else(|| "is not an item".to_owned());
    }
    let mut reader = crate::command::brigadier::reader::StringReader::new(text);
    match crate::command::execution::item::parse_item_stack(&mut reader) {
        Ok(_) if reader.can_read() => Err(format!("has \"{}\" after the item", reader.remaining())),
        Ok(stack) => Ok(stack),
        Err(why) => Err(format!("isn't an item as `/give` takes it: {why}")),
    }
}

/// The stacks for `Drops::Items` and `drop_items`; unknown items are skipped with an error in the log.
pub(crate) fn stacks(owner: &str, list: Vec<(String, i32)>) -> Vec<ItemStack> {
    let mut out = Vec::new();
    for (key, count) in list {
        match item_from(&key) {
            Ok(mut stack) if count > 0 => {
                stack.set_count(count);
                out.push(stack);
            }
            Ok(_) => {}
            Err(why) => log::error!("[Weld API] mod `{owner}`: \"{key}\" {why}, so there's none"),
        }
    }
    out
}

// ---- Entering a mod ----

/// One mod, as hooks call it: its lock, and whether it's switched off.
struct ModEntry {
    id: &'static str,
    /// The mod's lock; what it guards is the mod's own: its time spent in hooks this tick, and a
    /// WebAssembly mod's running instance.
    lock: SyncMutex<Guarded>,
    off: AtomicBool,
}

/// What a mod's lock guards.
#[derive(Default)]
struct Guarded {
    spent: Spent,
    /// A WebAssembly mod's instance (none for a woven mod).
    wasm: Option<super::package::Live>,
}

/// A mod's time in hooks during one tick, and how many ticks in a row it went over its budget (design §6).
#[derive(Default)]
struct Spent {
    tick: u64,
    time: Duration,
    /// The last tick that went over the budget, and how many in a row up to it.
    over_tick: u64,
    over_in_a_row: u32,
    last_warning: Option<Instant>,
    /// Suggestion hooks' time in `suggest_tick` (api.md 9d: a total of its own, checked before each call).
    suggest_tick: u64,
    suggest_time: Duration,
    /// The last per-call warning (commands, suggestions): at most once a minute.
    last_call_warning: Option<Instant>,
    last_wait_warning: Option<Instant>,
}

/// How a call's time counts (api.md 9d).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Timing {
    /// Toward the mod's per-tick total (every hook but these two).
    PerTick,
    /// On its own: over `tick_limit_ms` a failure, over `tick_budget_ms` a warning (a command's executor:
    /// `/execute as @e run` calls it once per entity in one tick).
    PerCall,
    /// A suggestion hook: skipped while the tick's suggestions are over the budget, its answer dropped when this
    /// call went over it; only `tick_limit_ms` (the package's deadline) is a failure.
    Suggest,
}

/// What a command's executor run came to (`ModRef::enter_command`).
pub(crate) enum CommandRun<R> {
    /// It ran: its value and its changes.
    Ran(R, super::writes::Writes),
    /// It queued more changes than one call may: none are applied, the mod stays on.
    TooManyChanges(usize),
    /// It didn't run: inside another hook, or the mod is switched off (`is_off` tells which).
    NotRun,
    /// It failed (a trap, a panic, over the limit): the failure is handled.
    Failed,
}

/// The time limits for a mod's hooks (design §6). The clock counts a busy machine's pauses too, so one slow
/// tick is only a warning; a failure is a mod that is stuck (one very long tick) or always slow.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    /// Over this in one tick: a warning in the log (at most once a minute per mod).
    pub(crate) budget: Duration,
    /// Over this in one tick: a failure.
    pub(crate) limit: Duration,
    /// Over the budget this many ticks in a row: a failure.
    pub(crate) ticks: u32,
}

impl Limits {
    pub(crate) fn from_settings() -> Self {
        let (budget, limit, ticks) = super::companion::limits();
        Self { budget: Duration::from_millis(budget), limit: Duration::from_millis(limit), ticks }
    }
}

impl Spent {
    /// A per-call check (commands, suggestions): `Some(why)` over the limit; a warning over the budget.
    fn per_call(&mut self, id: &str, hook: &str, took: Duration, limits: Limits) -> Option<String> {
        if took > limits.limit {
            return Some(format!(
                "one call took {} ms, over the limit of {} ms (tick_limit_ms)",
                took.as_millis(),
                limits.limit.as_millis()
            ));
        }
        if took > limits.budget && self.last_call_warning.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            self.last_call_warning = Some(Instant::now());
            log::warn!(
                "[Weld API] mod `{id}`: one `{hook}` call took {} ms, over its budget of {} ms (tick_budget_ms). \
                 Not a failure; this warning repeats at most once a minute.",
                took.as_millis(),
                limits.budget.as_millis()
            );
        }
        None
    }

    /// A hook that had to wait until the mod was done elsewhere: not the mod's time, but the server's all the same.
    fn waited(&mut self, id: &str, hook: &str, waited: Duration, limits: Limits) {
        if waited > limits.budget && self.last_wait_warning.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            self.last_wait_warning = Some(Instant::now());
            log::warn!(
                "[Weld API] mod `{id}`: `{hook}` waited {} ms because the mod was busy elsewhere (another world, or a command), which held up the server. \
                 This warning repeats at most once a minute.",
                waited.as_millis()
            );
        }
    }

    /// Whether this tick's suggestion calls are over the budget already (the next one is skipped).
    fn suggestions_spent(&self, tick: u64, limits: Limits) -> bool {
        self.suggest_tick == tick && self.suggest_time > limits.budget
    }

    fn add_suggestion(&mut self, tick: u64, took: Duration) {
        if self.suggest_tick != tick {
            self.suggest_tick = tick;
            self.suggest_time = Duration::ZERO;
        }
        self.suggest_time += took;
    }

    /// What's left of the limit in this tick: a WebAssembly call's deadline, so a stuck mod is stopped where it
    /// is (a native one can only be judged after it returns).
    fn left(&self, tick: u64, limits: Limits) -> Duration {
        if self.tick == tick { limits.limit.saturating_sub(self.time) } else { limits.limit }
    }

    /// Adds a call's time; `Some(why)` when that makes it a failure.
    fn add(&mut self, id: &str, tick: u64, took: Duration, limits: Limits) -> Option<String> {
        if self.tick != tick {
            self.tick = tick;
            self.time = Duration::ZERO;
        }
        let before = self.time;
        self.time += took;
        if self.time > limits.limit {
            return Some(format!(
                "it spent {} ms in its hooks in one tick, over the limit of {} ms (tick_limit_ms)",
                self.time.as_millis(),
                limits.limit.as_millis()
            ));
        }
        if before > limits.budget || self.time <= limits.budget {
            return None; // under budget, or this tick was already counted
        }
        self.over_in_a_row = if self.over_tick + 1 == tick && self.over_in_a_row > 0 { self.over_in_a_row + 1 } else { 1 };
        self.over_tick = tick;
        if self.over_in_a_row >= limits.ticks {
            return Some(format!(
                "it went over its budget of {} ms per tick (tick_budget_ms) for {} ticks in a row (over_budget_ticks)",
                limits.budget.as_millis(),
                self.over_in_a_row
            ));
        }
        if self.last_warning.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
            self.last_warning = Some(Instant::now());
            log::warn!(
                "[Weld API] mod `{id}` spent {} ms in its hooks in one tick, over its budget of {} ms (tick_budget_ms). \
                 Not a failure yet; this warning repeats at most once a minute.",
                self.time.as_millis(),
                limits.budget.as_millis()
            );
        }
        None
    }
}

/// Weld's tick count (`next_tick`): the budget is per tick. Packets are handled between ticks, so a click's
/// hook counts toward the tick that follows it.
static TICK: AtomicU64 = AtomicU64::new(0);

/// Hook (`head` on `Server::advance_server_tick`): a new tick starts, and with it every mod's budget.
pub fn next_tick(_server: &Server) -> Option<(u64, bool)> {
    TICK.fetch_add(1, Ordering::Relaxed);
    None
}

/// A handle to a mod, for calling its hooks (`call`).
#[derive(Clone, Copy)]
pub struct ModRef(&'static ModEntry);

impl std::fmt::Debug for ModRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

static MODS: OnceLock<Mutex<HashMap<&'static str, &'static ModEntry>>> = OnceLock::new();

thread_local! {
    /// Set while this thread is inside a mod's hook (§5): no mod is called from there.
    static INSIDE_MOD: Cell<bool> = const { Cell::new(false) };
    /// The packages' random ticks picked in this world tick, in order (a world ticks on its own thread).
    static RANDOM_TICKS: std::cell::RefCell<Vec<Picked>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// A random tick on a package's block, waiting for `flush_random_ticks`.
struct Picked {
    owner: ModRef,
    hook: u32,
    pos: BlockPos,
    state: BlockStateId,
}

/// Runs the random ticks picked in this world tick on packages' blocks: one call per mod with its list, mods in
/// the order of their first pick (events.md, "Batched random ticks"). A block changed since its pick is
/// skipped; the rest see their state as it is now. Woven in before `ChunkMap::tick_game` sends the tick's
/// changes to players, so the hooks' changes go out in the same tick.
pub fn flush_random_ticks<S, R>(_map: S, world: &&Arc<SteelWorld>, _tick_count: &u64, _speed: &u32, _runs_normally: &bool) -> Option<R> {
    run_random_ticks(world);
    None
}

/// `flush_random_ticks`' work (also for tests, which tick no chunk map).
pub(crate) fn run_random_ticks(world: &Arc<SteelWorld>) {
    let mut picked = RANDOM_TICKS.with_borrow_mut(std::mem::take);
    while let Some(first) = picked.first() {
        let owner = first.owner;
        let (mine, rest): (Vec<_>, Vec<_>) = picked.into_iter().partition(|p| std::ptr::eq(p.owner.0, owner.0));
        picked = rest;
        let there: Vec<_> = mine.iter().filter_map(|p| Some((p, BlockHooks::still_there(p.state, world, p.pos)?))).collect();
        if there.is_empty() {
            continue;
        }
        let stores = there.iter().filter_map(|(p, _)| super::kept::KeptStore::at(world, p.pos)).collect();
        let batch = super::kept::Batch::lend(stores, false);
        let ticks: Vec<_> = there
            .into_iter()
            .map(|(p, state)| (p.hook, TickContext { world, owner: owner.id(), pos: p.pos.into(), state, kept: None }, batch.copy(p.pos)))
            .collect();
        let cap = super::writes::MAX_WRITES.saturating_mul(ticks.len());
        let done = owner.enter_writing_up_to("on_random_tick", Limits::from_settings(), cap, |live| super::package::call_random_ticks(live, &ticks));
        batch.finish(done.is_some());
        if let Some(((), writes)) = done {
            writes.apply(owner);
        }
    }
}

/// Whether this thread is inside a mod's hook.
pub(crate) fn inside_mod() -> bool {
    INSIDE_MOD.with(Cell::get)
}

/// Hook (`head` on `ContainerLockGuard::lock_storage`): **nothing locks a container inside a mod** (step9f.md,
/// "Locks"). Checked where debug assertions are on, so in the tests.
pub fn no_container_inside_a_mod<C>(_containers: &mut &[C]) -> Option<crate::inventory::lock::ContainerLockGuard> {
    debug_assert!(!inside_mod(), "a container is locked from inside a mod's hook: two of them could wait for each other forever");
    None
}

/// Hook (`head` on `Player::with_equipment_slot`): the same for a player's inventory.
pub fn no_inventory_inside_a_mod<S, V>(_player: &Player, _slot: S, _visitor: V) -> Option<()> {
    debug_assert!(!inside_mod(), "a player's inventory is locked from inside a mod's hook");
    None
}

/// Clears the marker when a call ends, even by a panic.
struct Inside;

impl Inside {
    fn enter() -> Self {
        INSIDE_MOD.with(|m| m.set(true));
        Self
    }
}

impl Drop for Inside {
    fn drop(&mut self) {
        INSIDE_MOD.with(|m| m.set(false));
    }
}

impl ModRef {
    /// Whether both are the same mod.
    pub(crate) fn is(self, other: Self) -> bool {
        std::ptr::eq(self.0, other.0)
    }

    /// The handle for mod `id` (one per mod for the run).
    pub(crate) fn of(id: &'static str) -> Self {
        let mut mods = super::lock(MODS.get_or_init(Mutex::default));
        Self(mods.entry(id).or_insert_with(|| Box::leak(Box::new(ModEntry { id, lock: SyncMutex::new(Guarded::default()), off: AtomicBool::new(false) }))))
    }

    /// The mod's id.
    #[must_use]
    pub fn id(&self) -> &'static str {
        self.0.id
    }

    /// Keeps a WebAssembly mod's instance for its hooks (after its `register`).
    pub(crate) fn keep_instance(&self, live: super::package::Live) {
        self.0.lock.lock().wasm = Some(live);
    }

    /// Undoes a failure a test caused on purpose: the mod is shared by every test in the run.
    #[cfg(test)]
    pub(crate) fn switch_on_again(&self) {
        self.0.off.store(false, Ordering::Release);
    }

    /// Whether the mod has a running WebAssembly instance.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn has_instance(&self) -> bool {
        self.0.lock.lock().wasm.is_some()
    }

    /// Whether the mod has been switched off after a failure.
    #[must_use]
    pub fn is_off(&self) -> bool {
        self.0.off.load(Ordering::Acquire)
    }

    /// The one way into a mod (§5). In order: inside another hook, don't call (the caller uses the base or
    /// the declared value); take the mod's lock; skip if the mod was switched off meanwhile; call with the
    /// marker set. A panic, or going over the per-tick budget, is a failure (`fail`). `None` means the hook
    /// didn't run, or failed.
    pub(crate) fn call<R>(&self, hook: &str, f: impl FnOnce() -> R) -> Option<R> {
        self.call_within(hook, Limits::from_settings(), f)
    }

    fn call_within<R>(&self, hook: &str, limits: Limits, f: impl FnOnce() -> R) -> Option<R> {
        self.enter(hook, limits, |_| Ok(f()))
    }

    /// `enter` for a hook that may change the world: its changes are queued during the call (`writes.rs`) and
    /// returned for the caller to apply. A failure drops them all; queueing too many is a failure.
    pub(crate) fn enter_writing<R>(
        &self,
        hook: &str,
        limits: Limits,
        f: impl FnOnce(Option<&mut super::package::Live>) -> Result<R, String>,
    ) -> Option<(R, super::writes::Writes)> {
        self.enter_writing_up_to(hook, limits, super::writes::MAX_WRITES, f)
    }

    /// `enter_writing` for a call that may queue up to `cap` changes (a batch of random ticks).
    pub(crate) fn enter_writing_up_to<R>(
        &self,
        hook: &str,
        limits: Limits,
        cap: usize,
        f: impl FnOnce(Option<&mut super::package::Live>) -> Result<R, String>,
    ) -> Option<(R, super::writes::Writes)> {
        // Inside another hook `enter` refuses before anything runs; opening the queue then would drop the outer
        // call's changes.
        if INSIDE_MOD.with(Cell::get) {
            return self.enter(hook, limits, f).map(|r| (r, super::writes::Writes::default()));
        }
        super::writes::open(cap);
        let result = self.enter(hook, limits, f);
        let writes = super::writes::close();
        match (result, writes) {
            (Some(value), Ok(writes)) => Some((value, writes)),
            (Some(_), Err(why)) => {
                self.fail(hook, &why);
                None
            }
            (None, _) => None,
        }
    }

    /// The one way into a mod, as `call`, with the mod's WebAssembly instance (if any) for the call. An
    /// `Err` is a failure, as a panic is (a trap, a hook the package doesn't export).
    pub(crate) fn enter<R>(
        &self,
        hook: &str,
        limits: Limits,
        f: impl FnOnce(Option<&mut super::package::Live>) -> Result<R, String>,
    ) -> Option<R> {
        self.enter_timed(hook, limits, Timing::PerTick, f)
    }

    /// A command's executor (api.md 9d): timed on its own, and too many changes are its answer rather than a
    /// failure. The value is the hook's own (`Ok(Err)` is the command's red reply, not a failure).
    pub(crate) fn enter_command<R>(
        &self,
        hook: &str,
        limits: Limits,
        f: impl FnOnce(Option<&mut super::package::Live>) -> Result<R, String>,
    ) -> CommandRun<R> {
        if INSIDE_MOD.with(Cell::get) || self.is_off() {
            return CommandRun::NotRun;
        }
        super::writes::open(super::writes::MAX_WRITES);
        let result = self.enter_timed(hook, limits, Timing::PerCall, f);
        let writes = super::writes::close();
        match (result, writes) {
            (Some(value), Ok(writes)) => CommandRun::Ran(value, writes),
            (Some(_), Err(_)) => CommandRun::TooManyChanges(super::writes::MAX_WRITES),
            (None, _) if self.is_off() => CommandRun::Failed,
            (None, _) => CommandRun::NotRun,
        }
    }

    /// A suggestion hook (api.md 9d): `None` when it didn't run (inside a hook, switched off, this tick's
    /// suggestions over the budget), failed, or took too long for its answer to count. It changes nothing.
    pub(crate) fn enter_suggest<R>(
        &self,
        hook: &str,
        limits: Limits,
        f: impl FnOnce(Option<&mut super::package::Live>) -> Result<R, String>,
    ) -> Option<R> {
        {
            let start = Instant::now();
            let mut guarded = self.0.lock.lock();
            guarded.spent.waited(self.id(), hook, start.elapsed(), limits);
            if guarded.spent.suggestions_spent(TICK.load(Ordering::Relaxed), limits) {
                return None;
            }
        }
        let start = Instant::now();
        let value = self.enter_timed(hook, limits, Timing::Suggest, f)?;
        (start.elapsed() <= limits.budget).then_some(value)
    }

    fn enter_timed<R>(
        &self,
        hook: &str,
        limits: Limits,
        timing: Timing,
        f: impl FnOnce(Option<&mut super::package::Live>) -> Result<R, String>,
    ) -> Option<R> {
        if INSIDE_MOD.with(Cell::get) {
            log::warn!(
                "[Weld API] mod `{}`: `{hook}` was reached from inside another hook, so it didn't run (the block's base behaviour did)",
                self.id()
            );
            return None;
        }
        if self.is_off() {
            return None;
        }
        let mut waited = Duration::ZERO;
        let mut guarded = self.0.lock.try_lock().unwrap_or_else(|| {
            let start = Instant::now();
            let guarded = self.0.lock.lock();
            waited = start.elapsed();
            guarded
        });
        if self.is_off() {
            return None;
        }
        guarded.spent.waited(self.id(), hook, waited, limits);
        // Timed after the lock: waiting for another call into the mod isn't the mod's time.
        let tick = TICK.load(Ordering::Relaxed);
        let left = if timing == Timing::PerTick { guarded.spent.left(tick, limits) } else { limits.limit };
        if let Some(live) = guarded.wasm.as_mut() {
            live.set_deadline(left);
        }
        let start = Instant::now();
        let result = {
            let _inside = Inside::enter();
            let wasm = guarded.wasm.as_mut();
            catch_unwind(AssertUnwindSafe(|| f(wasm)))
        };
        let took = start.elapsed();
        let over = match timing {
            Timing::PerTick => guarded.spent.add(self.id(), tick, took, limits),
            Timing::PerCall => guarded.spent.per_call(self.id(), hook, took, limits),
            Timing::Suggest => {
                guarded.spent.add_suggestion(tick, took);
                guarded.spent.per_call(self.id(), hook, took, limits)
            }
        };
        if over.is_some() || !matches!(result, Ok(Ok(_))) {
            // It failed and is switched off: its instance (if any) goes, with its memory. A trapped instance can't
            // be called again anyway.
            guarded.wasm = None;
        }
        drop(guarded);
        match (result, over) {
            // A native hook can't be stopped midway: it finishes, and then the mod has failed. A WebAssembly one
            // is stopped at the limit (its trap); the limit's message says why.
            (Ok(_), Some(why)) => {
                self.fail(hook, &why);
                None
            }
            (Ok(Ok(value)), None) => Some(value),
            (Ok(Err(why)), _) => {
                self.fail(hook, &why);
                None
            }
            (Err(payload), _) => {
                self.fail(hook, &super::panic_message(&*payload));
                None
            }
        }
    }

    /// A failure: the mod is switched off at once (ticks go on until a stop is done), then `on_mod_failure`
    /// applies: stop the server cleanly, telling everyone (the default), or keep it running, telling ops.
    pub(crate) fn fail(&self, hook: &str, message: &str) {
        if self.0.off.swap(true, Ordering::AcqRel) {
            return;
        }
        let id = self.id();
        match super::companion::settings().on_mod_failure {
            OnFailure::Stop => {
                log::error!("[Weld API] mod `{id}` failed in `{hook}`: {message}. Saving and stopping the server (on_mod_failure = \"stop\").");
                // The reason goes in the disconnect screen: a chat line just before it is gone too fast to read.
                let line = format!("Server stopped: mod `{id}` failed ({hook}). The world is saved.");
                for_each_player(|p| p.disconnect(TextComponent::plain(line.clone())));
                match server() {
                    Some(server) => server.cancel_token.cancel(),
                    None => log::error!("[Weld API] no running server to stop (a test?): mod `{id}` stays switched off"),
                }
            }
            OnFailure::Disable => {
                log::error!(
                    "[Weld API] mod `{id}` failed in `{hook}`: {message}. It is switched off until the server restarts: \
                     its blocks keep their base behaviour and declared drops (on_mod_failure = \"disable\")."
                );
                super::lock(FAILED.get_or_init(Mutex::default)).push(id);
                let line = switched_off_line(id);
                for_each_player(|p| {
                    if p.is_operator() {
                        p.send_packet(chat(&line));
                    }
                });
            }
        }
    }
}

/// What happens when a mod fails while the server runs (`on_mod_failure` in `config/weld/weld_api.toml`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnFailure {
    /// Tell everyone, save and stop the server cleanly.
    #[default]
    Stop,
    /// Switch only that mod off until restart, and tell the ops.
    Disable,
}

static SERVER: OnceLock<Weak<Server>> = OnceLock::new();
/// Mods switched off this run (`disable`), for ops who join later.
static FAILED: OnceLock<Mutex<Vec<&'static str>>> = OnceLock::new();

/// Called once the server runs (`insert/steel.rs`).
pub fn set_server(server: &Arc<Server>) {
    let _ = SERVER.set(Arc::downgrade(server));
}

pub(crate) fn server() -> Option<Arc<Server>> {
    SERVER.get().and_then(Weak::upgrade)
}

fn for_each_player(mut f: impl FnMut(&Player)) {
    let Some(server) = server() else { return };
    for world in server.worlds.values() {
        world.players.iter_players(|_, p| {
            f(p);
            true
        });
    }
}

fn chat(line: &str) -> CSystemChat {
    CSystemChat { content: TextComponent::plain(line.to_owned()), overlay: false }
}

fn switched_off_line(id: &str) -> String {
    format!("Mod `{id}` failed and is switched off until the server restarts (see the server log).")
}

/// Hook (`head` on `Server::broadcast_player_join_message`, once per join): an op who joins hears about
/// mods switched off this run.
pub fn player_joined(_server: &Server, player: &mut &Player, _previous_name: &mut Option<&str>) -> Option<()> {
    let failed = FAILED.get()?;
    if player.is_operator() {
        for id in super::lock(failed).iter() {
            player.send_packet(chat(&switched_off_line(id)));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use steel_registry::item_stack::ItemStack;
    use steel_registry::{REGISTRY, RegistryExt, vanilla_items};
    use steel_utils::{BlockPos, Identifier};

    use super::*;
    use crate::behavior::{BlockLootContext, DefaultBlockBehavior};
    use crate::bootstrap::init_globals;
    use crate::test_support::fresh_test_world;

    /// What each part of a call costs (step10.md §2). Run at `opt-level = 3`, by name, with `--test-threads=1`.
    #[test]
    #[ignore = "a measurement"]
    fn call_parts_timing() {
        init_globals();
        let time = |what: &str, f: &mut dyn FnMut()| {
            const N: u32 = 1_000_000;
            let mut runs: Vec<f64> = (0..7)
                .map(|_| {
                    let start = Instant::now();
                    (0..N).for_each(|_| f());
                    start.elapsed().as_nanos() as f64 / f64::from(N)
                })
                .collect();
            runs.sort_by(f64::total_cmp);
            println!("part: {what}: {:.1} ns", runs[3]);
        };
        let mod_ref = ModRef::of("test_parts");
        let fixture = fresh_test_world("weld_call_parts");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, steel_utils::ChunkPos::new(0, 0));
        let pos = BlockPos::new(1, 64, 1);
        let held = ItemStack::new(&vanilla_items::DIAMOND_SWORD);
        time("the clock, once", &mut || _ = std::hint::black_box(Instant::now()));
        time("the settings", &mut || _ = std::hint::black_box(Limits::from_settings()));
        time("the lock", &mut || _ = std::hint::black_box(mod_ref.0.lock.lock()));
        time("catching a panic", &mut || _ = std::hint::black_box(catch_unwind(AssertUnwindSafe(|| std::hint::black_box(1)))));
        time("the change list", &mut || {
            super::super::writes::open(64);
            _ = std::hint::black_box(super::super::writes::close());
        });
        time("a block read in the world", &mut || _ = std::hint::black_box(world.get_block_state(pos)));
        time("a stack copied", &mut || _ = std::hint::black_box(held.clone()));
        time("a whole call", &mut || _ = std::hint::black_box(mod_ref.enter("test", Limits::from_settings(), |_| Ok(1))));
        time("a whole call that may change things", &mut || _ = std::hint::black_box(mod_ref.enter_writing("test", Limits::from_settings(), |_| Ok(1))));
        super::super::companion::tests::limits_timing();
    }

    #[test]
    fn a_hook_runs_and_no_mod_runs_inside_one() {
        let a = ModRef::of("test_inside_a");
        let b = ModRef::of("test_inside_b");
        assert_eq!(a.call("first", || 1), Some(1));
        // from inside a's hook, neither a (its lock isn't re-entrant) nor b is called
        let inner = a.call("outer", || (a.call("again", || 2), b.call("other", || 3)));
        assert_eq!(inner, Some((None, None)));
        assert_eq!(b.call("after", || 4), Some(4), "the marker is cleared afterwards");
        assert!(!a.is_off() && !b.is_off(), "not calling isn't a failure");
    }

    #[test]
    fn one_call_into_a_mod_at_a_time() {
        let m = ModRef::of("test_lock");
        let busy = Arc::new(AtomicUsize::new(0));
        let most = Arc::new(AtomicUsize::new(0));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let (busy, most) = (Arc::clone(&busy), Arc::clone(&most));
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        m.call("count", || {
                            let now = busy.fetch_add(1, Ordering::SeqCst) + 1;
                            most.fetch_max(now, Ordering::SeqCst);
                            std::thread::yield_now();
                            busy.fetch_sub(1, Ordering::SeqCst);
                        });
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(most.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_long_wait_for_a_mod_is_told() {
        let m = ModRef::of("test_long_wait");
        let (inside, is_inside) = std::sync::mpsc::channel();
        let warned = || m.0.lock.lock().spent.last_wait_warning.is_some();
        assert_eq!(m.call("quick", || 1), Some(1));
        assert!(!warned());
        std::thread::scope(|s| {
            s.spawn(|| {
                m.call("slow", || {
                    inside.send(()).unwrap();
                    std::thread::sleep(Duration::from_millis(200));
                })
            });
            is_inside.recv().unwrap();
            assert_eq!(m.call("other", || 2), Some(2), "it runs, only later");
        });
        assert!(warned());
    }

    #[test]
    fn on_mod_failure_reads_stop_by_default() {
        #[derive(serde::Deserialize)]
        struct S {
            #[serde(default)]
            on_mod_failure: OnFailure,
        }
        let read = |t: &str| toml::from_str::<S>(t).map(|s| s.on_mod_failure);
        assert_eq!(read("").unwrap(), OnFailure::Stop);
        assert_eq!(read("on_mod_failure = \"stop\"").unwrap(), OnFailure::Stop);
        assert_eq!(read("on_mod_failure = \"disable\"").unwrap(), OnFailure::Disable);
        assert!(read("on_mod_failure = \"ignore\"").is_err());
    }

    const LIMITS: Limits = Limits { budget: Duration::from_millis(10), limit: Duration::from_millis(100), ticks: 3 };
    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn over_budget_warns_and_only_a_streak_or_the_limit_fails() {
        // the time is given, not slept, so the test doesn't depend on the machine
        let mut s = Spent::default();
        assert_eq!(s.add("t", 1, 8 * MS, LIMITS), None);
        assert_eq!(s.add("t", 1, 8 * MS, LIMITS), None, "over budget: a warning, tick 1 of 3");
        assert_eq!(s.add("t", 1, 8 * MS, LIMITS), None, "the same tick counts once");
        assert_eq!(s.add("t", 2, 20 * MS, LIMITS), None, "tick 2 of 3");
        assert_eq!(s.add("t", 3, 5 * MS, LIMITS), None, "under budget");
        assert_eq!(s.add("t", 4, 20 * MS, LIMITS), None, "the streak started again: 1 of 3");
        assert_eq!(s.add("t", 5, 20 * MS, LIMITS), None);
        assert!(s.add("t", 6, 20 * MS, LIMITS).unwrap().contains("3 ticks in a row"));
        let mut s = Spent::default();
        assert_eq!(s.add("t", 1, 60 * MS, LIMITS), None);
        assert!(s.add("t", 1, 60 * MS, LIMITS).unwrap().contains("tick_limit_ms"), "stuck: one very long tick");
    }

    #[test]
    fn commands_are_timed_per_call_and_suggestions_per_tick() {
        // `/execute as @e run`: many calls in one tick, each under the limit, isn't a failure (api.md 9d)
        let mut s = Spent::default();
        for _ in 0..50 {
            assert_eq!(s.per_call("t", "gems", 8 * MS, LIMITS), None);
        }
        assert!(s.per_call("t", "gems", 150 * MS, LIMITS).unwrap().contains("one call took 150 ms"));
        // tab spam: once this tick's suggestion calls pass the budget, the next is skipped; a new tick starts over
        let mut s = Spent::default();
        s.add_suggestion(7, 6 * MS);
        assert!(!s.suggestions_spent(7, LIMITS));
        s.add_suggestion(7, 6 * MS);
        assert!(s.suggestions_spent(7, LIMITS), "12 ms of suggestions in tick 7, over the 10 ms budget");
        assert!(!s.suggestions_spent(8, LIMITS));
    }

    #[test]
    fn a_slow_command_call_switches_the_mod_off_and_a_fast_one_doesnt() {
        // Far apart: a busy computer sleeps longer than it's told.
        let limits = Limits { budget: Duration::from_millis(5), limit: Duration::from_millis(400), ticks: 1 };
        let m = ModRef::of("test_command_time");
        for _ in 0..5 {
            assert!(matches!(m.enter_command("quick", limits, |_| Ok(std::thread::sleep(Duration::from_millis(8)))), CommandRun::Ran(..)));
        }
        assert!(!m.is_off(), "40 ms in one tick, but each call under the limit");
        assert!(matches!(m.enter_command("slow", limits, |_| Ok(std::thread::sleep(Duration::from_millis(450)))), CommandRun::Failed));
        assert!(m.is_off());
        assert!(matches!(m.enter_command("later", limits, |_| Ok(())), CommandRun::NotRun));
    }

    #[test]
    fn going_over_the_limit_switches_the_mod_off() {
        let limits = Limits { budget: Duration::from_millis(5), limit: Duration::from_millis(20), ticks: 100 };
        let m = ModRef::of("test_limit");
        assert!(m.call_within("slow", limits, || std::thread::sleep(Duration::from_millis(25))).is_none());
        assert!(m.is_off());
    }

    #[test]
    fn a_panic_switches_the_mod_off() {
        let m = ModRef::of("test_panics");
        assert_eq!(m.call("bad", || -> i32 { panic!("on purpose") }), None);
        assert!(m.is_off());
        assert_eq!(m.call("later", || 1), None, "switched off for the rest of the run");
        assert_eq!(ModRef::of("test_panics").call("same mod", || 1), None, "one handle per mod");
    }

    #[test]
    fn on_drops_decides_and_default_or_failure_gives_the_declared_drops() {
        init_globals();
        let ore = REGISTRY.blocks.by_key(&Identifier::new("example_gems", "ruby_ore")).unwrap();
        let state = REGISTRY.blocks.get_default_state_id(ore);
        let fixture = fresh_test_world("on_drops_hook");
        let world = &fixture.world;
        let pos = BlockPos::new(0, 64, 0);
        let pickaxe = ItemStack::new(&vanilla_items::IRON_PICKAXE);
        let drops_with = |owner: &'static str, hook: DropsHook| {
            let hooks = BlockHooks { owner: ModRef::of(owner), on: HookSet { drops: Some(Hook::Native(hook)), ..HookSet::default() }, keeps: false, holds: false, two_high: false };
            let adapter = crate::mods::weld_api::adapter::ModBlockBehavior::new(Box::new(DefaultBlockBehavior::new(ore)), hooks);
            let context = BlockLootContext::new(world, pos).with_tool(&pickaxe);
            let items = adapter.get_drops(state, &context).unwrap();
            items.iter().map(|i| (i.item.key.to_string(), i.count())).collect::<Vec<_>>()
        };
        let declared = vec![("example_gems:ruby".to_owned(), 1)];
        let coal = drops_with("test_drops_items", Arc::new(|ctx: &DropsContext<'_>| {
            assert!(ctx.tool().is("minecraft:iron_pickaxe"));
            assert!(ctx.state().is("example_gems:ruby_ore"));
            Drops::items([("minecraft:coal", 2), ("minecraft:no_such_item", 1)])
        }));
        assert_eq!(coal, vec![("minecraft:coal".to_owned(), 2)], "unknown items are skipped");
        assert_eq!(drops_with("test_drops_default", Arc::new(|_| Drops::Default)), declared);
        assert_eq!(drops_with("test_drops_panic", Arc::new(|_| panic!("on purpose"))), declared, "a failed hook gives the declared drops");
    }
}
