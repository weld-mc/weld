//! Step 9b's events (design api.md 9b): damage and death of any living entity, the server's tick, start and
//! stop (9b-1); using items, blocks and entities, the player's tick, respawn and chat (9b-2).
//!
//! ```ignore
//! reg.on_entity_damage(|ev| {
//!     if ev.damage_type() == "minecraft:fall" { ev.set_amount(ev.amount() / 2.0) }
//!     Verdict::Allow
//! });
//! reg.on_entity_death(|ev| if let Some(killer) = ev.attacker() { ev.tell(&killer.uuid(), "well fought") });
//! reg.on_server_tick(|ev| if ev.tick() % 1200 == 0 { log::info!("{} online", ev.players().len()) });
//! ```
//!
//! - **Damage** runs for every living entity, players included, after SteelMC's cheap refusals (invulnerable,
//!   already dying, fire resistance) and before anything happens: the first `Cancel` stops the hit (no damage,
//!   knockback or sound), and `set_amount` changes it. The damage cooldown can still swallow the hit after it
//!   (lava and fire try every tick): a mod counting real hits uses **damaged**. `/kill` and the void aren't asked.
//!   For players the amount is after difficulty scaling; for mobs it's what the source dealt.
//! - **Damaged** runs after the hit landed (health already taken), **death** after the entity died (not for a
//!   totem save, nor for mobs that fall out of the world, which SteelMC removes without a death). Both can change
//!   the world.
//! - **Server tick** runs at the end of every tick (also while `/tick freeze` is on), **started** once at the end
//!   of the first tick, before any player has joined, and **stopping** once at shutdown, after players were
//!   disconnected and before their data and the worlds are saved. All three run on the main loop with every world
//!   idle, so their world changes apply at once, to loaded chunks only.

#![allow(clippy::too_many_arguments, reason = "the function's and the call's arguments, as woven")]

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use steel_registry::item_stack::ItemStack;
use steel_registry::items::item::BlockHitResult;
use steel_utils::types::InteractionHand;
use steel_utils::{BlockPos, BlockStateId, Direction};

use crate::behavior::InteractionResult;
use crate::command::CommandQueueFull;
use crate::entity::damage::DamageSource;
use crate::entity::{Entity, LivingEntity};
use crate::player::Player;
use crate::player::chat::OutgoingChatMessage;
use crate::server::Server;
use crate::world::World as SteelWorld;

use super::events::{Asked, Verdict, Who, after, events};
use super::hooks::{Face, Hand, Held, Hook, Limits, ModRef, Pos, State, World};

/// An entity, read when asked (a view for the handler's call, not a handle to keep: keep its `uuid()`, and find it again
/// with `ctx.world().entity(id)`; what a creature holds is read when it's first asked for). What a mod does to one is in `entities`.
#[derive(Clone)]
pub struct EntityView<'a> {
    pub(crate) seen: Seen<'a>,
    /// What it holds (main hand, off hand): a player's read when the view was made, others' when first asked for.
    pub(crate) hands: std::sync::OnceLock<Hands>,
}

/// The main hand's item and the off hand's; `None` when it can't be known.
pub(crate) type Hands = [Option<Held>; 2];

const HANDS: [InteractionHand; 2] = [InteractionHand::MainHand, InteractionHand::OffHand];

/// The entity itself, lent by an event or found by id.
#[derive(Clone)]
pub(crate) enum Seen<'a> {
    Lent(&'a dyn Entity),
    Found(crate::entity::SharedEntity),
}

impl EntityView<'static> {
    /// One found by its id, from inside a hook.
    pub(crate) fn shared(entity: crate::entity::SharedEntity) -> Self {
        let hands = hands_inside(entity.as_ref());
        Self { seen: Seen::Found(entity), hands }
    }
}

/// A lock taken while a mod runs: another thread may hold it while it waits for that mod, so this gives up after 20 ms.
pub(crate) fn patiently<T>(mut take: impl FnMut() -> Option<T>) -> Option<T> {
    (0..20).find_map(|n| {
        if n > 0 {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        take()
    })
}

/// What an entity holds, for a view made while a mod runs: a player's is read at once, anything else's when it's first asked for (most
/// who look for creatures never ask).
fn hands_inside(entity: &dyn Entity) -> std::sync::OnceLock<Hands> {
    let Some(player) = entity.as_player() else { return std::sync::OnceLock::new() };
    // Copied first: who it is in is asked for without the lock.
    let stacks = patiently(|| player.inventory.try_lock()).map(|inv| HANDS.map(|hand| inv.get_item_in_hand(hand).clone()));
    stacks.map_or([None, None], |stacks| held(entity, stacks)).into()
}

/// What a creature holds, now. Inside a mod it's unknown when somebody keeps the lock.
fn creatures_hands(entity: &dyn Entity) -> Hands {
    use steel_registry::equipment::EquipmentSlot;
    let Some(living) = entity.as_living_entity() else { return held(entity, [ItemStack::empty(), ItemStack::empty()]) };
    let equipment = living.living_base().equipment();
    let equipment = if super::hooks::inside_mod() { patiently(|| equipment.try_lock()) } else { Some(equipment.lock()) };
    let stacks = equipment.map(|e| [EquipmentSlot::MainHand, EquipmentSlot::OffHand].map(|slot| e.get_ref(slot).clone()));
    stacks.map_or([None, None], |stacks| held(entity, stacks))
}

fn held(entity: &dyn Entity, stacks: [ItemStack; 2]) -> Hands {
    let [main, off] = stacks;
    [(main, HANDS[0]), (off, HANDS[1])].map(|(stack, hand)| Some(Held::in_hand(stack, entity, hand)))
}

impl<'a> EntityView<'a> {
    /// The player a hook is about (`ctx.player()`).
    pub(crate) fn player(player: &'a Player) -> Self {
        Self::inside(player)
    }
    /// Any entity, from inside a hook.
    pub(crate) fn inside(entity: &'a dyn Entity) -> Self {
        Self { seen: Seen::Lent(entity), hands: hands_inside(entity) }
    }
    pub(crate) fn entity(&self) -> &dyn Entity {
        match &self.seen {
            Seen::Lent(e) => *e,
            Seen::Found(e) => e.as_ref(),
        }
    }
    /// Reads its hands, which locks a player's inventory: made before a mod is entered (`events::Asked`).
    pub(crate) fn of(entity: &'a dyn Entity) -> Self {
        let hands = entity.as_player().map_or_else(
            || creatures_hands(entity),
            |player| {
                let stacks = {
                    let inventory = player.inventory.lock();
                    HANDS.map(|hand| inventory.get_item_in_hand(hand).clone())
                };
                held(entity, stacks)
            },
        );
        Self { seen: Seen::Lent(entity), hands: hands.into() }
    }
    /// The main hand's item and the off hand's.
    pub(crate) fn hands(&self) -> &Hands {
        self.hands.get_or_init(|| creatures_hands(self.entity()))
    }
}

impl EntityView<'_> {
    /// Its type, `"minecraft:zombie"`; `"minecraft:player"` for players.
    #[must_use]
    pub fn kind(&self) -> String {
        self.entity().entity_type().key.to_string()
    }
    /// Its id (a UUID); a player's is their profile id.
    #[must_use]
    pub fn uuid(&self) -> String {
        self.entity().uuid().to_string()
    }
    /// Where it stands (the block its feet are in).
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.entity().block_position().into()
    }
    /// Its health, for a living entity.
    #[must_use]
    pub fn health(&self) -> Option<f32> {
        self.entity().as_living_entity().map(LivingEntity::get_health)
    }
    /// What it holds in its main hand, `"minecraft:diamond_sword"`; `"minecraft:air"` for nothing (or an entity
    /// without hands).
    #[must_use]
    pub fn main_hand(&self) -> String {
        self.hands()[0].as_ref().map_or_else(|| "minecraft:air".to_owned(), Held::item)
    }
    /// What it holds in its off hand.
    #[must_use]
    pub fn off_hand(&self) -> String {
        self.hands()[1].as_ref().map_or_else(|| "minecraft:air".to_owned(), Held::item)
    }
    /// The item in a hand, to read or change its values (`Registrar::item_data`) or look at its enchantments. `None` when it can't be
    /// known: a player found by id whose inventory is in use just then.
    #[must_use]
    pub fn held(&self, hand: Hand) -> Option<Held> {
        self.hands()[usize::from(hand == Hand::Off)].clone()
    }
    /// Whether it's a player.
    #[must_use]
    pub fn is_player(&self) -> bool {
        self.entity().as_player().is_some()
    }
    /// The player's name, for a player.
    #[must_use]
    pub fn player_name(&self) -> Option<String> {
        self.entity().as_player().map(|p| Who(p).name())
    }
}

/// Sends a player in `world` (by id) a chat message; nothing if they're not there.
fn tell_in(world: Option<&SteelWorld>, player_id: &str, message: &str) {
    if let Some(world) = world
        && let Ok(id) = player_id.parse()
        && let Some(p) = world.players.get_by_uuid(&id)
    {
        Who(&p).tell(message);
    }
}

/// The entities a hit is about: who caused it, and what hit.
fn hit_by(source: &DamageSource) -> (Option<EntityView<'_>>, Option<EntityView<'_>>) {
    (source.causing_entity().map(|e| EntityView::of(e.as_ref())), source.direct_entity().map(|e| EntityView::of(e.as_ref())))
}

/// The damage's type, shared by the three entity events.
fn damage_type(source: &DamageSource) -> String {
    source.damage_type.key.to_string()
}

/// What `on_entity_damage` handlers get: a living entity is about to be hurt.
pub struct DamageEvent<'a> {
    pub(crate) entity: EntityView<'a>,
    pub(crate) attacker: Option<EntityView<'a>>,
    pub(crate) direct: Option<EntityView<'a>>,
    pub(crate) source: &'a DamageSource,
    pub(crate) amount: std::cell::Cell<f32>,
}

impl DamageEvent<'_> {
    /// The entity being hurt.
    #[must_use]
    pub fn entity(&self) -> EntityView<'_> {
        self.entity.clone()
    }
    /// The damage type, `"minecraft:fall"`, `"minecraft:player_attack"`.
    #[must_use]
    pub fn damage_type(&self) -> String {
        damage_type(self.source)
    }
    /// The amount, as an earlier mod may have set it.
    #[must_use]
    pub fn amount(&self) -> f32 {
        self.amount.get()
    }
    /// Changes the amount; later mods see the new one. A negative or not-a-number amount becomes 0.
    pub fn set_amount(&self, amount: f32) {
        self.amount.set(if amount.is_nan() { 0.0 } else { amount.max(0.0) });
    }
    /// The entity that caused it (the shooter, the attacker), if any.
    #[must_use]
    pub fn attacker(&self) -> Option<EntityView<'_>> {
        self.attacker.clone()
    }
    /// The entity that hit (the arrow), if any; the attacker for a melee hit.
    #[must_use]
    pub fn direct(&self) -> Option<EntityView<'_>> {
        self.direct.clone()
    }
    /// Sends a player in the entity's world (by id: the entity's or the attacker's `uuid()`) a chat message.
    pub fn tell(&self, player_id: &str, message: &str) {
        tell_in(self.entity.entity().level().as_deref(), player_id, message);
    }
}

/// What `on_entity_damaged` and `on_entity_death` handlers get: a hit landed, or an entity died of it.
pub struct HurtEvent<'a> {
    pub(crate) entity: EntityView<'a>,
    pub(crate) attacker: Option<EntityView<'a>>,
    pub(crate) direct: Option<EntityView<'a>>,
    pub(crate) source: &'a DamageSource,
    pub(crate) amount: f32,
    pub(crate) world: Arc<SteelWorld>,
    pub(crate) owner: &'static str,
}

/// What `on_entity_damaged` handlers get.
pub type DamagedEvent<'a> = HurtEvent<'a>;
/// What `on_entity_death` handlers get.
pub type DeathEvent<'a> = HurtEvent<'a>;

impl HurtEvent<'_> {
    /// The entity hurt, or that died.
    #[must_use]
    pub fn entity(&self) -> EntityView<'_> {
        self.entity.clone()
    }
    /// The damage type.
    #[must_use]
    pub fn damage_type(&self) -> String {
        damage_type(self.source)
    }
    /// The amount taken (for a death, the killing hit's).
    #[must_use]
    pub const fn amount(&self) -> f32 {
        self.amount
    }
    /// The entity that caused it (for a death, the killer), if any.
    #[must_use]
    pub fn attacker(&self) -> Option<EntityView<'_>> {
        self.attacker.clone()
    }
    /// The entity that hit (the arrow), if any.
    #[must_use]
    pub fn direct(&self) -> Option<EntityView<'_>> {
        self.direct.clone()
    }
    /// The entity's world, to change it (applied when the handler returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: &self.world, owner: self.owner, block: None }
    }
    /// Sends a player in the entity's world (by id: the entity's or the attacker's `uuid()`) a chat message.
    pub fn tell(&self, player_id: &str, message: &str) {
        tell_in(Some(&self.world), player_id, message);
    }
}

/// A player online, as the server events see them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OnlinePlayer {
    pub name: String,
    /// A UUID.
    pub id: String,
    /// Their world, `"minecraft:overworld"`.
    pub dimension: String,
    pub pos: Pos,
}

/// What `on_server_tick`, `on_server_started` and `on_server_stopping` handlers get.
pub struct ServerEvent<'a> {
    pub(crate) server: &'a Arc<Server>,
    pub(crate) owner: &'static str,
    pub(crate) tick: u64,
}

impl ServerEvent<'_> {
    /// Ticks since the server started (the first is 1).
    #[must_use]
    pub const fn tick(&self) -> u64 {
        self.tick
    }
    /// A world by its dimension, `"minecraft:overworld"`, to read and change it (applied when the handler
    /// returns, at once: every world is idle).
    #[must_use]
    pub fn world(&self, dimension: &str) -> Option<World<'_>> {
        let world = super::dimensions::find(self.server, dimension, None)?;
        self.server.worlds.get(&world.key).map(|world| World { world, owner: self.owner, block: None })
    }
    /// The players online.
    #[must_use]
    pub fn players(&self) -> Vec<OnlinePlayer> {
        self.server
            .get_players()
            .iter()
            .map(|p| OnlinePlayer {
                name: Who(p).name(),
                id: Who(p).id(),
                dimension: super::dimensions::name_of(&p.get_world()),
                pos: p.block_position().into(),
            })
            .collect()
    }
    /// Sends a player (by id) a chat message; nothing if they're not online.
    pub fn tell(&self, player_id: &str, message: &str) {
        if let Some(p) = self.server.get_players().iter().find(|p| Who(p).id() == player_id) {
            Who(p).tell(message);
        }
    }
}

pub(crate) type DamageHandler = Arc<dyn Fn(&DamageEvent<'_>) -> Verdict + Send + Sync>;
pub(crate) type HurtHandler = Arc<dyn Fn(&HurtEvent<'_>) + Send + Sync>;
pub(crate) type ServerHandler = Arc<dyn Fn(&ServerEvent<'_>) + Send + Sync>;
pub(crate) type UseHandler = Arc<dyn Fn(&UseEvent<'_>) -> UseVerdict + Send + Sync>;
pub(crate) type ChatHandler = Arc<dyn Fn(&ChatEvent<'_>) -> Verdict + Send + Sync>;
pub(crate) type PlayerHandler = Arc<dyn Fn(&PlayerEvent<'_>) + Send + Sync>;

/// A use handler's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UseVerdict {
    /// Not this mod's business: later mods are asked, then SteelMC's own use runs.
    Pass,
    /// Stop the use (no placing, opening or eating); later mods aren't asked, and every mod's world changes,
    /// gifts and breaks from this use are dropped.
    Cancel,
    /// The mod did the use itself: later mods aren't asked and SteelMC's own use doesn't run.
    Handled,
}

/// What `on_item_use`, `on_block_use` and `on_entity_use` handlers get: a player right-clicks with a hand (for
/// each hand, as the game asks: the main hand first). World changes, gifts and breaks wait until every mod has
/// answered and are dropped if one cancels; messages and HUD changes are sent at once (to say why).
pub struct UseEvent<'a> {
    pub(super) player: &'a Player,
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    pub(super) hand: InteractionHand,
    pub(super) held: Held,
    pub(super) block: Option<(BlockPos, Direction, BlockStateId)>,
    pub(super) entity: Option<EntityView<'a>>,
    pub(super) asked: Asked,
}

/// What `on_item_use` handlers get (right-click with an item, not at a block).
pub type ItemUseEvent<'a> = UseEvent<'a>;
/// What `on_block_use` handlers get (right-click a block).
pub type BlockUseEvent<'a> = UseEvent<'a>;
/// What `on_entity_use` handlers get (right-click an entity).
pub type EntityUseEvent<'a> = UseEvent<'a>;

impl UseEvent<'_> {
    /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
    #[must_use]
    pub fn player(&self) -> super::events_ii::EntityView<'_> {
        super::events_ii::EntityView::player(self.player)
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
    /// The hand used.
    #[must_use]
    pub const fn hand(&self) -> Hand {
        match self.hand {
            InteractionHand::MainHand => Hand::Main,
            InteractionHand::OffHand => Hand::Off,
        }
    }
    /// What that hand holds.
    #[must_use]
    pub const fn held(&self) -> &Held {
        &self.held
    }
    /// The block clicked, for a block use.
    #[must_use]
    pub fn block(&self) -> Option<Pos> {
        self.block.map(|(pos, _, _)| pos.into())
    }
    /// The side of it clicked, for a block use.
    #[must_use]
    pub fn face(&self) -> Option<Face> {
        self.block.map(|(_, face, _)| face.into())
    }
    /// The block's state, for a block use.
    #[must_use]
    pub fn state(&self) -> Option<State> {
        self.block.map(|(_, _, state)| State { state })
    }
    /// The entity clicked, for an entity use.
    #[must_use]
    pub fn entity(&self) -> Option<EntityView<'_>> {
        self.entity.clone()
    }
    /// Sends the player a chat message (at once, also when the use is cancelled).
    pub fn tell_player(&self, message: &str) {
        Who(self.player).tell(message);
    }
    /// The player's HUD: the mod's elements (`Registrar::hud`).
    #[must_use]
    pub fn hud(&self) -> super::hud::Hud<'_> {
        super::hud::Hud { player: self.player }
    }
    /// Gives the player `count` of an item, unless a mod cancels the use.
    pub fn give(&self, item: &str, count: i32) {
        self.asked.give(item, count);
    }
    /// Opens one of the mod's screens for the player, in place of a block's own: answer `UseVerdict::Handled` after it. `false` when it can't:
    /// the player has no Weld Client, the screen didn't register, or a block keeps it.
    pub fn open_menu(&self, menu: super::menus::ModMenu, title: &str) -> bool {
        self.asked.open_menu(self.player, menu, title)
    }
    /// The player's world, to change it (applied unless a mod cancels the use).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
    /// Breaks a block as the player at their next tick (unless a mod cancels the use): see
    /// `BrokenEvent::break_block_as_player`.
    pub fn break_block_as_player(&self, pos: Pos) {
        self.asked.break_block(self.player, pos.into());
    }
}

/// What `on_chat` handlers get: a chat line a player sent (it is signed, so it can't be changed: a mod that
/// rewrites chat cancels it and sends its own message).
pub struct ChatEvent<'a> {
    pub(super) player: &'a Player,
    pub(super) message: &'a str,
}

impl ChatEvent<'_> {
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
    /// The line, as typed.
    #[must_use]
    pub fn message(&self) -> &str {
        self.message
    }
    /// Sends the player a chat message.
    pub fn tell_player(&self, message: &str) {
        Who(self.player).tell(message);
    }
}

/// What `on_player_tick` (every player, every tick) and `on_player_respawned` handlers get.
pub struct PlayerEvent<'a> {
    pub(super) player: &'a Player,
    pub(super) world: &'a Arc<SteelWorld>,
    pub(super) owner: &'static str,
    pub(super) after_death: bool,
    pub(super) asked: Asked,
}

/// What `on_player_tick` handlers get.
pub type PlayerTickEvent<'a> = PlayerEvent<'a>;
/// What `on_player_respawned` handlers get.
pub type RespawnEvent<'a> = PlayerEvent<'a>;

impl PlayerEvent<'_> {
    /// The player as an entity, to read and change: `ev.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
    #[must_use]
    pub fn player(&self) -> super::events_ii::EntityView<'_> {
        super::events_ii::EntityView::player(self.player)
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
    /// For a respawn: after dying (`false` when leaving the End, and on a tick).
    #[must_use]
    pub const fn after_death(&self) -> bool {
        self.after_death
    }
    /// Sends the player a chat message.
    pub fn tell_player(&self, message: &str) {
        Who(self.player).tell(message);
    }
    /// The player's HUD: the mod's elements (`Registrar::hud`).
    #[must_use]
    pub fn hud(&self) -> super::hud::Hud<'_> {
        super::hud::Hud { player: self.player }
    }
    /// Gives the player `count` of an item when the handler returns; what doesn't fit drops at their feet.
    pub fn give(&self, item: &str, count: i32) {
        self.asked.give(item, count);
    }
    /// The player's world, to change it (applied when the handler returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
    /// Breaks a block as the player at their next tick: see `BrokenEvent::break_block_as_player`.
    pub fn break_block_as_player(&self, pos: Pos) {
        self.asked.break_block(self.player, pos.into());
    }
    /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
    pub fn play_sound(&self, sound: impl AsRef<str>) {
        super::sounds::play_to(self.player, self.owner, sound.as_ref());
    }
    /// Sends `data` to the mod's client part in this player's game, on `channel`; dropped for a player whose
    /// game doesn't run it (`has_client_code`).
    pub fn send_to_client(&self, channel: &str, data: &[u8]) {
        super::messages::send(self.player, self.owner, channel, data);
    }
    /// Whether the mod's client code runs in this player's game.
    #[must_use]
    pub fn has_client_code(&self) -> bool {
        super::messages::has_code(self.player, self.owner)
    }
}

impl super::events::Events {
    /// Whether the hit goes ahead (`false`: a mod cancelled it); `amount` is what mods set.
    pub(crate) fn entity_damage(&self, entity: &dyn Entity, source: &DamageSource, amount: &mut f32) -> bool {
        let (attacker, direct) = hit_by(source);
        let ev = DamageEvent { entity: EntityView::of(entity), attacker, direct, source, amount: std::cell::Cell::new(*amount) };
        for (owner, hook) in &self.entity_damage {
            let verdict = match hook {
                Hook::Native(f) => owner.call("on_entity_damage", || f(&ev)),
                Hook::Wasm(n) => owner.enter("on_entity_damage", Limits::from_settings(), |live| super::package::call_entity_damage(live, *n, &ev)),
            };
            if verdict == Some(Verdict::Cancel) {
                return false;
            }
        }
        *amount = ev.amount.get();
        true
    }

    fn hurt(&self, list: &[(ModRef, Hook<HurtHandler>)], name: &str, entity: &dyn Entity, source: &DamageSource, amount: f32, death: bool) {
        let Some(world) = entity.level() else { return };
        for (owner, hook) in list {
            let (attacker, direct) = hit_by(source);
            let ev = HurtEvent { entity: EntityView::of(entity), attacker, direct, source, amount, world: Arc::clone(&world), owner: owner.id() };
            after(*owner, name, hook, &ev, |live, n, ev| super::package::call_entity_hurt(live, n, ev, death));
        }
    }

    pub(crate) fn server_event(&self, list: &[(ModRef, Hook<ServerHandler>)], name: &str, server: &Arc<Server>, which: u8) {
        // Started runs during the first tick, before its end counts it.
        let tick = TICKS.load(Ordering::Relaxed) + u64::from(which == 1);
        for (owner, hook) in list {
            let ev = ServerEvent { server, owner: owner.id(), tick };
            after(*owner, name, hook, &ev, |live, n, ev| super::package::call_server_event(live, n, ev, which));
        }
    }

    /// A chat line: `false` when a mod cancelled it.
    pub(crate) fn chat_event(&self, player: &Player, message: &str) -> bool {
        let ev = ChatEvent { player, message };
        for (owner, hook) in &self.chat {
            let verdict = match hook {
                Hook::Native(f) => owner.call("on_chat", || f(&ev)),
                Hook::Wasm(n) => owner.enter("on_chat", Limits::from_settings(), |live| super::package::call_chat(live, *n, &ev)),
            };
            if verdict == Some(Verdict::Cancel) {
                return false;
            }
        }
        true
    }

    /// A use: asks each mod until one cancels or handles it; the answer, with the changes applied unless
    /// cancelled. A failing handler counts as `Pass`.
    pub(crate) fn use_event(
        &self,
        list: &[(ModRef, Hook<UseHandler>)],
        name: &str,
        player: &Player,
        world: &Arc<SteelWorld>,
        hand: InteractionHand,
        block: Option<(BlockPos, Direction, BlockStateId)>,
        entity: Option<&dyn Entity>,
    ) -> UseVerdict {
        let stack = player.inventory.lock().get_item_in_hand(hand).clone();
        let mut held = Held::in_hand(stack, player, hand);
        let entity = entity.map(EntityView::of);
        let mut held_back = Vec::new();
        let mut verdict = UseVerdict::Pass;
        for (owner, hook) in list {
            let ev = UseEvent {
                player,
                world,
                owner: owner.id(),
                hand,
                held: held.clone(),
                block,
                entity: entity.clone(),
                asked: Asked::default(),
            };
            let done = match hook {
                Hook::Native(f) => owner.enter_writing(name, Limits::from_settings(), |_| Ok(f(&ev))),
                Hook::Wasm(n) => owner.enter_writing(name, Limits::from_settings(), |live| super::package::call_use(live, *n, &ev)),
            };
            let Some((answer, writes)) = done else { continue };
            // The next mod sees the values this one set.
            writes.show(&mut held);
            held_back.push((*owner, writes, ev.asked));
            if answer != UseVerdict::Pass {
                verdict = answer;
                break;
            }
        }
        if verdict != UseVerdict::Cancel {
            for (owner, writes, asked) in held_back {
                writes.apply(owner);
                asked.deliver(player, owner.id());
            }
        }
        verdict
    }

    pub(crate) fn player_event(&self, list: &[(ModRef, Hook<PlayerHandler>)], name: &str, player: &Player, world: &Arc<SteelWorld>, after_death: bool) {
        let respawn = name == "on_player_respawned";
        for (owner, hook) in list {
            let ev = PlayerEvent { player, world, owner: owner.id(), after_death, asked: Asked::default() };
            if after(*owner, name, hook, &ev, |live, n, ev| super::package::call_player_event(live, n, ev, respawn)) {
                ev.asked.deliver(player, owner.id());
            }
        }
    }
}

/// Server ticks so far (`on_server_tick`'s count).
static TICKS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}
/// Whether `on_server_started` has fired.
static STARTED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// For each `die` call on this thread, innermost last: whether it will process the death (`entity_dies`).
    static DYING: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
    /// The last hit's amount on this thread (`entity_damaged`), for the death it may cause.
    static LAST_HIT: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) };
}

// ---- Where SteelMC calls in (mod.toml) ----

/// Damage: `before` the `is_sleeping` call in `LivingEntity::default_hurt_server`, after SteelMC's cheap refusals
/// and before any side effect. A cancel returns `false`, what SteelMC returns for an invulnerable entity.
pub fn entity_damage<E: LivingEntity + ?Sized>(entity: &E, _world: &mut &crate::world::World, source: &mut &DamageSource, amount: &mut f32) -> Option<bool> {
    let events = events().filter(|e| !e.entity_damage.is_empty())?;
    // `/kill` and the void: nothing may cancel those.
    if source.bypasses_invulnerability() {
        return None;
    }
    let living = entity.as_living_entity()?;
    (!events.entity_damage(living, source, amount)).then_some(false)
}

/// After damage: `after` the `actually_hurt` call in `default_hurt_server` (the health is taken).
pub fn entity_damaged<E: LivingEntity + ?Sized>(entity: &E, _world: &&crate::world::World, source: &&DamageSource, amount: &f32, _result: &mut ()) {
    let Some(events) = events() else { return };
    // The death event, which may follow this hit, reports its amount.
    if !events.entity_death.is_empty() {
        LAST_HIT.with(|h| h.set(*amount));
    }
    if !events.entity_damaged.is_empty()
        && let Some(living) = entity.as_living_entity()
    {
        events.hurt(&events.entity_damaged, "on_entity_damaged", living, source, *amount, false);
    }
}

/// Death, before the `die` call: notes whether this call will process the death (both `die`s return early for
/// an entity already removed or already processed; after the call the two cases look the same).
pub fn entity_dies<E: LivingEntity + ?Sized>(entity: &E, _source: &&DamageSource) -> Option<bool> {
    if super::advancements::watches_deaths() || events().is_some_and(|e| !e.entity_death.is_empty()) {
        let will = !entity.is_removed() && !entity.living_base().is_death_processed();
        DYING.with(|d| d.borrow_mut().push(will));
    }
    None
}

/// Death, after the `die` call: fires `on_entity_death` when the call before said it would process it.
pub fn entity_died<E: LivingEntity + ?Sized>(entity: &E, source: &&DamageSource, _result: &mut ()) {
    let events = events().filter(|e| !e.entity_death.is_empty());
    if events.is_none() && !super::advancements::watches_deaths() {
        return;
    }
    let Some(true) = DYING.with(|d| d.borrow_mut().pop()) else { return };
    let Some(living) = entity.as_living_entity() else { return };
    super::advancements::died(living, source);
    if let Some(events) = events {
        // `die` runs right after `actually_hurt` in the same call, which noted the killing hit.
        events.hurt(&events.entity_death, "on_entity_death", living, source, LAST_HIT.with(std::cell::Cell::get), true);
    }
}

/// Server tick: `head` on `Server::tick_command_data_autosave`, the end of every tick (worlds idle, packets
/// closed).
pub fn server_tick<N, J>(server: &Arc<Server>, _next: &mut N, _saves: &mut J) -> Option<()> {
    TICKS.fetch_add(1, Ordering::Relaxed);
    super::settings_live::tick(server);
    super::searches::tick();
    super::happenings::settle();
    let events = events()?;
    if !events.server_tick.is_empty() {
        events.server_event(&events.server_tick, "on_server_tick", server, 0);
    }
    None
}

/// Started: `head` on `Server::process_player_joins`, the first time: after the first world tick (chunks
/// around spawn are loaded) and before any join completes.
pub fn server_started(server: &Arc<Server>) -> Option<()> {
    if STARTED.swap(true, Ordering::Relaxed) {
        return None;
    }
    let events = events()?;
    if !events.server_started.is_empty() {
        events.server_event(&events.server_started, "on_server_started", server, 1);
    }
    None
}

/// Stopping: `before` the one `Vec::new` call in `Server::save_and_shutdown`: players disconnected, their data
/// and the worlds not saved yet.
pub fn server_stopping(server: &Arc<Server>) -> Option<()> {
    let events = events()?;
    if !events.server_stopping.is_empty() {
        events.server_event(&events.server_stopping, "on_server_stopping", server, 2);
    }
    None
}

// 9b-2's sites, woven by the 9b-1 spike, empty until 9b-2.


/// Item use: `head` on `use_item` (right-click with an item, not at a block), before SteelMC's own checks.
pub fn item_use(player: &mut &Arc<Player>, world: &mut &Arc<SteelWorld>, hand: &mut InteractionHand) -> Option<InteractionResult> {
    let events = events().filter(|e| !e.item_use.is_empty())?;
    let verdict = events.use_event(&events.item_use, "on_item_use", player, world, *hand, None, None);
    use_result(player, *hand, verdict)
}

/// Block use: `head` on `use_item_on` (right-click a block), before the block's own use and placing: a cancel
/// stops both. SteelMC sends the block and its neighbour on the face back to the player either way.
pub fn block_use(player: &mut &Arc<Player>, world: &mut &Arc<SteelWorld>, hand: &mut InteractionHand, hit: &mut &BlockHitResult) -> Option<InteractionResult> {
    let events = events().filter(|e| !e.block_use.is_empty())?;
    let block = (hit.block_pos, hit.direction, world.get_block_state(hit.block_pos));
    let verdict = events.use_event(&events.block_use, "on_block_use", player, world, *hand, Some(block), None);
    if verdict == UseVerdict::Cancel {
        // A sign or a chest the client rebuilt keeps its data (7b's resend after the acknowledgement).
        super::events::keep_block_entity(player, world, hit.block_pos);
    }
    use_result(player, *hand, verdict)
}

/// Entity use: `head` on `Player::interact_on` (right-click an entity).
pub fn entity_use(player: &Player, entity: &mut &dyn Entity, hand: &mut InteractionHand, _location: &mut glam::DVec3) -> Option<InteractionResult> {
    let events = events().filter(|e| !e.entity_use.is_empty())?;
    let world = player.get_world();
    let verdict = events.use_event(&events.entity_use, "on_entity_use", player, &world, *hand, None, Some(*entity));
    use_result(player, *hand, verdict)
}

/// Sends the item in a hand again: the client has used it already.
pub(crate) fn resend_hand(player: &Player, hand: InteractionHand) {
    use crate::inventory::container::Container as _;
    let (slot, stack) = {
        let inventory = player.inventory.lock();
        let slot = match hand {
            InteractionHand::MainHand => usize::from(inventory.get_selected_slot()),
            InteractionHand::OffHand => crate::player::player_inventory::PlayerInventory::SLOT_OFFHAND,
        };
        (slot, inventory.get_item(slot).clone())
    };
    player.send_packet(steel_protocol::packets::game::CSetPlayerInventory { slot: slot as i32, item_stack: stack });
}

/// What a use hook returns: SteelMC goes on for `Pass`; a cancel fails and resends the held slot (the client
/// predicted a use: an item count, a bucket), `Handled` succeeds without SteelMC's own use.
fn use_result(player: &Player, hand: InteractionHand, verdict: UseVerdict) -> Option<InteractionResult> {
    match verdict {
        UseVerdict::Pass => None,
        UseVerdict::Handled => Some(InteractionResult::SuccessServer),
        UseVerdict::Cancel => {
            resend_hand(player, hand);
            Some(InteractionResult::Fail)
        }
    }
}

/// Respawn: `after` the `resend_player_context` call in `finish_respawn_replacement`: the new player is in the
/// world, with their inventory, HUD and keys. `kind` is SteelMC's private `RespawnRequestKind` (read by its
/// `Debug` name: `Death` or `EndCredits`).
pub fn player_respawned<S, W, T, D, P, K: std::fmt::Debug, R>(
    _player: &S,
    _source_world: &W,
    _target_world: &T,
    _spawn: &D,
    _token: &P,
    kind: &K,
    replacement: &&Arc<Player>,
    _result: &mut R,
) {
    let Some(events) = events().filter(|e| !e.player_respawned.is_empty()) else { return };
    let after_death = format!("{kind:?}") == "Death";
    let world = replacement.get_world();
    events.player_event(&events.player_respawned, "on_player_respawned", replacement, &world, after_death);
}

/// The player's tick spot (Weld's `tick_keys`, after `tick_ack_block_changes`): queued breaks first, then
/// `on_player_tick`. A dead player isn't ticked by mods.
pub(crate) fn player_tick(player: &Player) {
    super::player_breaks::run(player);
    super::worn::tick(player);
    super::worn_code::tick(player);
    super::seen::tick(player);
    super::advancements::tick(player);
    let Some(events) = events().filter(|e| !e.player_tick.is_empty()) else { return };
    if player.is_dead_or_dying() {
        return;
    }
    let world = player.get_world();
    events.player_event(&events.player_tick, "on_player_tick", player, &world, false);
}

/// Chat: `head` on `Server::queue_player_chat`, after SteelMC's checks (signature, rate, mute). A cancel drops
/// the line: nobody sees it, the sender included (a mod tells them why). Commands (`/me`, `/msg`) aren't chat.
pub fn chat(_server: &Server, player: &mut &Arc<Player>, message: &mut OutgoingChatMessage) -> Option<Result<(), CommandQueueFull>> {
    let events = events().filter(|e| !e.chat.is_empty())?;
    let OutgoingChatMessage::Player { packet, .. } = message else { return None };
    (!events.chat_event(player, &packet.message)).then_some(Ok(()))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    use glam::DVec3;
    use steel_registry::equipment::EquipmentSlot;
    use steel_registry::{vanilla_damage_types, vanilla_entities, vanilla_items};
    use steel_utils::ChunkPos;

    use super::super::events::{Events, Verdict, set_test_events};
    use super::super::hooks::{Hook, ModRef};
    use crate::entity::damage::DamageSource;
    use crate::entity::entities::PigEntity;
    use crate::entity::{Entity as _, LivingEntity, next_entity_id};
    use steel_registry::item_stack::ItemStack;
    use crate::test_support::{TestWorld, fresh_test_world, insert_ready_full_chunk};

    fn pig(name: &'static str) -> (TestWorld, Arc<PigEntity>) {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world(name);
        let pos = DVec3::new(0.5, 64.0, 0.5);
        insert_ready_full_chunk(&fixture.world, ChunkPos::from_entity_pos(pos));
        let pig = Arc::new(PigEntity::new(&vanilla_entities::PIG, next_entity_id(), pos, Arc::downgrade(&fixture.world)));
        fixture.world.try_add_entity(Arc::<PigEntity>::clone(&pig)).expect("the pig joins the loaded chunk");
        (fixture, pig)
    }

    fn generic() -> DamageSource {
        DamageSource::environment(&vanilla_damage_types::GENERIC)
    }

    fn on_damage(f: impl Fn(&super::DamageEvent<'_>) -> Verdict + Send + Sync + 'static) -> Events {
        let mut events = Events::default();
        events.entity_damage.push((ModRef::of("damage_test"), Hook::Native(Arc::new(f))));
        events
    }

    #[test]
    fn a_cancelled_hit_takes_no_health() {
        let (fixture, pig) = pig("events_ii_cancel");
        let before = pig.get_health();
        let _events = set_test_events(on_damage(|ev| {
            assert_eq!(ev.damage_type(), "minecraft:generic");
            assert_eq!(ev.entity().kind(), "minecraft:pig");
            Verdict::Cancel
        }));
        assert!(!pig.hurt_server(&fixture.world, &generic(), 4.0), "the hit didn't land");
        assert!((pig.get_health() - before).abs() < f32::EPSILON);
    }

    #[test]
    fn set_amount_changes_the_hit_and_bad_amounts_become_zero() {
        let (fixture, pig) = pig("events_ii_amount");
        let before = pig.get_health();
        let wanted = Arc::new(Mutex::new(1.0_f32));
        let w = Arc::clone(&wanted);
        let _events = set_test_events(on_damage(move |ev| {
            ev.set_amount(*w.lock().unwrap());
            Verdict::Allow
        }));
        assert!(pig.hurt_server(&fixture.world, &generic(), 4.0));
        assert!((pig.get_health() - (before - 1.0)).abs() < 1e-4, "took the 1 the mod set, not 4");
        for bad in [f32::NAN, -3.0] {
            for _ in 0..20 {
                pig.living_base().decrement_invulnerable_time();
            }
            *wanted.lock().unwrap() = bad;
            let health = pig.get_health();
            pig.hurt_server(&fixture.world, &generic(), 4.0);
            assert!((pig.get_health() - health).abs() < 1e-4, "{bad} became 0");
        }
    }

    #[test]
    fn kill_and_the_void_are_not_asked() {
        let (fixture, pig) = pig("events_ii_kill");
        let asked = Arc::new(AtomicU32::new(0));
        let a = Arc::clone(&asked);
        let _events = set_test_events(on_damage(move |_| {
            a.fetch_add(1, Ordering::Relaxed);
            Verdict::Cancel
        }));
        for kind in [&vanilla_damage_types::GENERIC_KILL, &vanilla_damage_types::OUT_OF_WORLD] {
            pig.hurt_server(&fixture.world, &DamageSource::environment(kind), 1.0);
        }
        assert_eq!(asked.load(Ordering::Relaxed), 0);
        assert!(pig.get_health() < pig.get_max_health(), "and they landed");
    }

    /// Counts after-damage and death events, and the amount each death reports.
    fn counting() -> (Events, Arc<AtomicU32>, Arc<AtomicU32>, Arc<Mutex<Vec<f32>>>) {
        let (damaged, deaths, amounts) = (Arc::new(AtomicU32::new(0)), Arc::new(AtomicU32::new(0)), Arc::new(Mutex::new(Vec::new())));
        let mut events = Events::default();
        let d = Arc::clone(&damaged);
        events.entity_damaged.push((ModRef::of("hurt_test"), Hook::Native(Arc::new(move |_| {
            d.fetch_add(1, Ordering::Relaxed);
        }))));
        let (n, a) = (Arc::clone(&deaths), Arc::clone(&amounts));
        events.entity_death.push((ModRef::of("hurt_test"), Hook::Native(Arc::new(move |ev| {
            n.fetch_add(1, Ordering::Relaxed);
            a.lock().unwrap().push(ev.amount());
        }))));
        (events, damaged, deaths, amounts)
    }

    #[test]
    fn a_death_is_reported_once_with_the_killing_hit() {
        let (fixture, pig) = pig("events_ii_death");
        let (events, damaged, deaths, amounts) = counting();
        let _events = set_test_events(events);
        assert!(pig.hurt_server(&fixture.world, &generic(), 2.0));
        assert_eq!((damaged.load(Ordering::Relaxed), deaths.load(Ordering::Relaxed)), (1, 0));
        for _ in 0..20 {
            pig.living_base().decrement_invulnerable_time();
        }
        assert!(pig.hurt_server(&fixture.world, &generic(), 100.0));
        assert_eq!(deaths.load(Ordering::Relaxed), 1);
        assert_eq!(*amounts.lock().unwrap(), vec![100.0]);
        pig.hurt_server(&fixture.world, &generic(), 100.0);
        LivingEntity::die(pig.as_ref(), &generic());
        assert_eq!(deaths.load(Ordering::Relaxed), 1, "dead once");
    }

    #[test]
    fn a_totem_save_is_no_death() {
        let (fixture, pig) = pig("events_ii_totem");
        pig.with_equipment_slot_mut(EquipmentSlot::MainHand, &mut |stack| *stack = ItemStack::new(&vanilla_items::TOTEM_OF_UNDYING));
        let (events, damaged, deaths, _) = counting();
        let _events = set_test_events(events);
        assert!(pig.hurt_server(&fixture.world, &generic(), 100.0));
        assert!(pig.get_health() > 0.0, "the totem saved it");
        assert_eq!((damaged.load(Ordering::Relaxed), deaths.load(Ordering::Relaxed)), (1, 0));
    }

    #[test]
    fn a_removed_entity_has_no_death() {
        let (fixture, pig) = pig("events_ii_removed");
        let (events, _, deaths, _) = counting();
        let _events = set_test_events(events);
        pig.set_removed(crate::entity::RemovalReason::Discarded);
        pig.hurt_server(&fixture.world, &generic(), 100.0);
        assert_eq!(deaths.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn the_entity_view_reads_held_items() {
        let (_fixture, pig) = pig("events_ii_view");
        pig.with_equipment_slot_mut(EquipmentSlot::OffHand, &mut |stack| *stack = ItemStack::new(&vanilla_items::DIAMOND));
        let view = super::EntityView::of(pig.as_ref());
        assert_eq!((view.main_hand().as_str(), view.off_hand().as_str()), ("minecraft:air", "minecraft:diamond"));
        assert!(!view.is_player() && view.player_name().is_none());
    }

    #[test]
    fn a_player_hitting_a_player_can_be_read() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("events_ii_pvp");
        let attacker = crate::test_support::TestPlayerBuilder::new(Arc::clone(&fixture.world), "Hitter", 4201).build();
        let victim = crate::test_support::TestPlayerBuilder::new(Arc::clone(&fixture.world), "Target", 4202).build();
        victim.set_game_mode(steel_utils::types::GameType::Survival);
        victim.set_client_loaded(true);
        let seen = Arc::new(Mutex::new(None));
        let s = Arc::clone(&seen);
        let _events = set_test_events(on_damage(move |ev| {
            *s.lock().unwrap() = Some((ev.attacker().and_then(|a| a.player_name()), ev.entity().player_name(), ev.entity().health()));
            Verdict::Cancel
        }));
        let source = DamageSource::direct(&vanilla_damage_types::PLAYER_ATTACK, Arc::clone(&attacker) as crate::entity::SharedEntity);
        victim.hurt_server(&fixture.world, &source, 2.0);
        let seen = seen.lock().unwrap().clone().expect("the handler ran");
        assert_eq!((seen.0.as_deref(), seen.1.as_deref()), (Some("Hitter"), Some("Target")));
        assert!(seen.2.is_some());
    }

    // ---- 9b-2 ----

    use steel_registry::blocks::block_state_ext::BlockStateExt as _;
    use steel_registry::vanilla_blocks::{BEDROCK, STONE};

    use crate::inventory::container::Container as _;
    use steel_utils::BlockPos;
    use steel_utils::types::{GameType, InteractionHand};

    use super::UseVerdict;
    use super::super::hooks::{Pos, State};
    use crate::player::Player;

    /// A survival player in a fresh world, with a loaded chunk and stone at `STONE_AT`.
    fn player(name: &'static str, id: i32) -> (TestWorld, Arc<Player>) {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world(name);
        insert_ready_full_chunk(&fixture.world, ChunkPos::new(0, 0));
        let player = crate::test_support::TestPlayerBuilder::new(Arc::clone(&fixture.world), "Breaker", id).build();
        player.set_game_mode(GameType::Survival);
        fixture.world.set_block(STONE_AT, STONE.default_state(), steel_utils::types::UpdateFlags::UPDATE_ALL);
        (fixture, player)
    }
    const STONE_AT: BlockPos = BlockPos::new(2, 64, 2);

    fn use_handler(events: &mut Events, owner: &'static str, f: impl Fn(&super::UseEvent<'_>) -> UseVerdict + Send + Sync + 'static) {
        events.block_use.push((ModRef::of(owner), Hook::Native(Arc::new(f))));
    }

    fn bread(player: &Player) -> i32 {
        player.inventory.lock().items().iter().filter(|s| s.item().key.path == "bread").map(|s| s.count).sum()
    }

    #[test]
    fn a_cancel_drops_every_mods_changes_from_the_use() {
        let (fixture, player) = player("events_ii_use_cancel", 4210);
        let target = Pos { x: 3, y: 64, z: 2 };
        let mut events = Events::default();
        use_handler(&mut events, "use_a", move |ev| {
            ev.world().set_block(target, State::of("minecraft:stone").unwrap());
            ev.give("minecraft:bread", 1);
            ev.break_block_as_player(STONE_AT.into());
            UseVerdict::Pass
        });
        let block = Some((STONE_AT, steel_utils::Direction::Up, STONE.default_state()));
        let use_it = |events: &Events| events.use_event(&events.block_use, "on_block_use", &player, &fixture.world, InteractionHand::MainHand, block, None);
        let mut cancelling = Events::default();
        use_handler(&mut cancelling, "use_a", move |ev| {
            ev.world().set_block(target, State::of("minecraft:stone").unwrap());
            ev.give("minecraft:bread", 1);
            ev.break_block_as_player(STONE_AT.into());
            UseVerdict::Pass
        });
        use_handler(&mut cancelling, "use_b", |_| UseVerdict::Cancel);
        assert_eq!(use_it(&cancelling), UseVerdict::Cancel);
        assert!(fixture.world.get_block_state(target.into()).is_air(), "the first mod's write was dropped");
        assert_eq!(bread(&player), 0, "and its gift");
        super::super::player_breaks::run(&player);
        assert!(!fixture.world.get_block_state(STONE_AT).is_air(), "and its break");

        assert_eq!(use_it(&events), UseVerdict::Pass);
        assert!(!fixture.world.get_block_state(target.into()).is_air(), "without a cancel the write lands");
        assert_eq!(bread(&player), 1);
    }

    #[test]
    fn use_verdicts_answer_steelmc() {
        let (_fixture, player) = player("events_ii_use_result", 4211);
        assert_eq!(super::use_result(&player, InteractionHand::MainHand, UseVerdict::Pass), None);
        assert_eq!(super::use_result(&player, InteractionHand::MainHand, UseVerdict::Handled), Some(crate::behavior::InteractionResult::SuccessServer));
        assert_eq!(super::use_result(&player, InteractionHand::OffHand, UseVerdict::Cancel), Some(crate::behavior::InteractionResult::Fail));
    }

    #[test]
    fn a_queued_break_runs_at_the_next_tick_as_the_player() {
        let (fixture, player) = player("events_ii_break", 4212);
        let by_mod = Arc::new(Mutex::new(Vec::new()));
        let b = Arc::clone(&by_mod);
        let mut events = Events::default();
        events.block_broken.push((ModRef::of("break_test"), Hook::Native(Arc::new(move |ev| b.lock().unwrap().push(ev.by_mod())))));
        let _events = set_test_events(events);
        super::super::player_breaks::queue(&player, STONE_AT, player.get_world().get_block_state(STONE_AT));
        assert!(!fixture.world.get_block_state(STONE_AT).is_air(), "not yet");
        super::player_tick(&player);
        assert!(fixture.world.get_block_state(STONE_AT).is_air(), "broken at the tick");
        assert_eq!(*by_mod.lock().unwrap(), vec![true]);
        assert!(!super::super::player_breaks::by_mod(), "only while it runs");
    }

    #[test]
    fn a_queued_break_is_checked_again_when_it_runs() {
        let (fixture, player) = player("events_ii_break_checks", 4213);
        let world = &fixture.world;
        let flags = steel_utils::types::UpdateFlags::UPDATE_ALL;
        // The block changed meanwhile: skipped.
        super::super::player_breaks::queue(&player, STONE_AT, player.get_world().get_block_state(STONE_AT));
        world.set_block(STONE_AT, steel_registry::vanilla_blocks::DIRT.default_state(), flags);
        super::super::player_breaks::run(&player);
        assert!(!world.get_block_state(STONE_AT).is_air());
        // Bedrock, outside Creative: skipped.
        world.set_block(STONE_AT, BEDROCK.default_state(), flags);
        super::super::player_breaks::queue(&player, STONE_AT, player.get_world().get_block_state(STONE_AT));
        super::super::player_breaks::run(&player);
        assert!(!world.get_block_state(STONE_AT).is_air());
        // Another item in hand: skipped (a pickaxe that broke).
        world.set_block(STONE_AT, STONE.default_state(), flags);
        super::super::player_breaks::queue(&player, STONE_AT, player.get_world().get_block_state(STONE_AT));
        player.inventory.lock().set_selected_slot(3);
        super::super::player_breaks::run(&player);
        assert!(!world.get_block_state(STONE_AT).is_air());
        // A protection mod's break cancel stops it.
        player.inventory.lock().set_selected_slot(0);
        let mut events = Events::default();
        events.block_break.push((ModRef::of("protect"), Hook::Native(Arc::new(|_| Verdict::Cancel))));
        let guard = set_test_events(events);
        super::super::player_breaks::queue(&player, STONE_AT, player.get_world().get_block_state(STONE_AT));
        super::super::player_breaks::run(&player);
        assert!(!world.get_block_state(STONE_AT).is_air());
        drop(guard);
        // At most 64 wait.
        for _ in 0..100 {
            super::super::player_breaks::queue(&player, STONE_AT, player.get_world().get_block_state(STONE_AT));
        }
        let mut broken = Events::default();
        let count = Arc::new(AtomicU32::new(0));
        let c = Arc::clone(&count);
        broken.block_break.push((ModRef::of("count"), Hook::Native(Arc::new(move |_| {
            c.fetch_add(1, Ordering::Relaxed);
            Verdict::Allow
        }))));
        let _events = set_test_events(broken);
        super::super::player_breaks::run(&player);
        assert_eq!(count.load(Ordering::Relaxed), 1, "the rest found air");
        assert!(world.get_block_state(STONE_AT).is_air());
    }

    #[test]
    fn a_respawn_kit_is_for_deaths_only_and_lands_in_the_new_player() {
        #[derive(Debug)]
        #[allow(dead_code, reason = "named as SteelMC's RespawnRequestKind is")]
        enum Kind {
            Death,
            EndCredits,
        }
        let (_fixture, player) = player("events_ii_respawn", 4214);
        let mut events = Events::default();
        events.player_respawned.push((ModRef::of("kit"), Hook::Native(Arc::new(|ev| {
            if ev.after_death() {
                ev.give("minecraft:bread", 3);
            }
        }))));
        let _events = set_test_events(events);
        super::player_respawned(&(), &(), &(), &(), &(), &Kind::EndCredits, &&player, &mut ());
        assert_eq!(bread(&player), 0, "leaving the End is no death");
        super::player_respawned(&(), &(), &(), &(), &(), &Kind::Death, &&player, &mut ());
        assert_eq!(bread(&player), 3);
    }

    #[test]
    fn a_cancelled_chat_line_is_not_sent() {
        let (_fixture, player) = player("events_ii_chat", 4215);
        let mut events = Events::default();
        events.chat.push((ModRef::of("filter"), Hook::Native(Arc::new(|ev| {
            if ev.message().contains("bad") { Verdict::Cancel } else { Verdict::Allow }
        }))));
        assert!(events.chat_event(&player, "hello"));
        assert!(!events.chat_event(&player, "a bad word"));
    }

    /// The hooks sit in `default_hurt_server`: a type with its own `hurt_server`, or a `die` called from
    /// elsewhere, would skip them. Fails when a SteelMC update adds one, to look at.
    #[test]
    fn every_hit_and_death_goes_through_the_hooks() {
        fn scan(dir: &std::path::Path, found: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let path = e.path();
                let name = path.file_name().unwrap().to_string_lossy().to_string();
                if path.is_dir() {
                    if name != "tests" && name != "mods" {
                        scan(&path, found);
                    }
                } else if name.ends_with(".rs") && name != "tests.rs" {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let code = text.split("#[cfg(test)]").next().unwrap_or("");
                    for line in code.lines() {
                        let t = line.trim_start();
                        if t.starts_with("//") {
                            continue;
                        }
                        if t.contains("fn hurt_server(") || (t.contains(".die(") && !t.contains("weld_api")) {
                            found.push(format!("{name}: {t}"));
                        }
                    }
                }
            }
        }
        let mut found = Vec::new();
        scan(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(found[0].starts_with("living_entity.rs: fn hurt_server("), "{found:#?}");
    }
}
