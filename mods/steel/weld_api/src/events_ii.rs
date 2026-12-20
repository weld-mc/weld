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

use steel_utils::Identifier;

use crate::entity::damage::DamageSource;
use crate::entity::{Entity, LivingEntity};
use crate::server::Server;
use crate::world::World as SteelWorld;

use super::events::{Verdict, Who, after, events};
use super::hooks::{Hook, Limits, ModRef, Pos, World};

/// An entity an event is about, read when asked (a view for the handler's call, not a handle to keep).
#[derive(Clone, Copy)]
pub struct EntityView<'a> {
    pub(crate) entity: &'a dyn Entity,
}

impl EntityView<'_> {
    /// Its type, `"minecraft:zombie"`; `"minecraft:player"` for players.
    #[must_use]
    pub fn kind(&self) -> String {
        self.entity.entity_type().key.to_string()
    }
    /// Its id (a UUID); a player's is their profile id.
    #[must_use]
    pub fn uuid(&self) -> String {
        self.entity.uuid().to_string()
    }
    /// Where it stands (the block its feet are in).
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.entity.block_position().into()
    }
    /// Its health, for a living entity.
    #[must_use]
    pub fn health(&self) -> Option<f32> {
        self.entity.as_living_entity().map(LivingEntity::get_health)
    }
    /// What it holds in its main hand, `"minecraft:diamond_sword"`; `"minecraft:air"` for nothing (or an entity
    /// without hands).
    #[must_use]
    pub fn main_hand(&self) -> String {
        self.held(steel_registry::equipment::EquipmentSlot::MainHand)
    }
    /// What it holds in its off hand.
    #[must_use]
    pub fn off_hand(&self) -> String {
        self.held(steel_registry::equipment::EquipmentSlot::OffHand)
    }
    fn held(&self, slot: steel_registry::equipment::EquipmentSlot) -> String {
        let mut item = String::from("minecraft:air");
        if let Some(living) = self.entity.as_living_entity() {
            living.with_equipment_slot(slot, &mut |stack| {
                if !stack.is_empty() {
                    item = stack.item.key.to_string();
                }
            });
        }
        item
    }
    /// Whether it's a player.
    #[must_use]
    pub fn is_player(&self) -> bool {
        self.entity.as_player().is_some()
    }
    /// The player's name, for a player.
    #[must_use]
    pub fn player_name(&self) -> Option<String> {
        self.entity.as_player().map(|p| Who(p).name())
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

/// The damage's type, its causing entity and its direct one, shared by the three entity events.
fn damage_type(source: &DamageSource) -> String {
    source.damage_type.key.to_string()
}

/// What `on_entity_damage` handlers get: a living entity is about to be hurt.
pub struct DamageEvent<'a> {
    pub(crate) entity: &'a dyn Entity,
    pub(crate) source: &'a DamageSource,
    pub(crate) amount: std::cell::Cell<f32>,
}

impl DamageEvent<'_> {
    /// The entity being hurt.
    #[must_use]
    pub const fn entity(&self) -> EntityView<'_> {
        EntityView { entity: self.entity }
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
        self.source.causing_entity().map(|e| EntityView { entity: e.as_ref() })
    }
    /// The entity that hit (the arrow), if any; the attacker for a melee hit.
    #[must_use]
    pub fn direct(&self) -> Option<EntityView<'_>> {
        self.source.direct_entity().map(|e| EntityView { entity: e.as_ref() })
    }
    /// Sends a player in the entity's world (by id: the entity's or the attacker's `uuid()`) a chat message.
    pub fn tell(&self, player_id: &str, message: &str) {
        tell_in(self.entity.level().as_deref(), player_id, message);
    }
}

/// What `on_entity_damaged` and `on_entity_death` handlers get: a hit landed, or an entity died of it.
pub struct HurtEvent<'a> {
    pub(crate) entity: &'a dyn Entity,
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
    pub const fn entity(&self) -> EntityView<'_> {
        EntityView { entity: self.entity }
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
        self.source.causing_entity().map(|e| EntityView { entity: e.as_ref() })
    }
    /// The entity that hit (the arrow), if any.
    #[must_use]
    pub fn direct(&self) -> Option<EntityView<'_>> {
        self.source.direct_entity().map(|e| EntityView { entity: e.as_ref() })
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
        let key: Identifier = dimension.parse().ok()?;
        self.server.worlds.get(&key).map(|world| World { world, owner: self.owner, block: None })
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
                dimension: p.get_world().key.to_string(),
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

impl super::events::Events {
    /// Whether the hit goes ahead (`false`: a mod cancelled it); `amount` is what mods set.
    pub(crate) fn entity_damage(&self, entity: &dyn Entity, source: &DamageSource, amount: &mut f32) -> bool {
        let ev = DamageEvent { entity, source, amount: std::cell::Cell::new(*amount) };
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
            let ev = HurtEvent { entity, source, amount, world: Arc::clone(&world), owner: owner.id() };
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
}

/// Server ticks so far (`on_server_tick`'s count).
static TICKS: AtomicU64 = AtomicU64::new(0);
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
    if events().is_some_and(|e| !e.entity_death.is_empty()) {
        let will = !entity.is_removed() && !entity.living_base().is_death_processed();
        DYING.with(|d| d.borrow_mut().push(will));
    }
    None
}

/// Death, after the `die` call: fires `on_entity_death` when the call before said it would process it.
pub fn entity_died<E: LivingEntity + ?Sized>(entity: &E, source: &&DamageSource, _result: &mut ()) {
    let Some(events) = events().filter(|e| !e.entity_death.is_empty()) else { return };
    let Some(true) = DYING.with(|d| d.borrow_mut().pop()) else { return };
    if let Some(living) = entity.as_living_entity() {
        // `die` runs right after `actually_hurt` in the same call, which noted the killing hit.
        events.hurt(&events.entity_death, "on_entity_death", living, source, LAST_HIT.with(std::cell::Cell::get), true);
    }
}

/// Server tick: `head` on `Server::tick_command_data_autosave`, the end of every tick (worlds idle, packets
/// closed).
pub fn server_tick<N, J>(server: &Arc<Server>, _next: &mut N, _saves: &mut J) -> Option<()> {
    TICKS.fetch_add(1, Ordering::Relaxed);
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


/// Item use: `head` on `use_item` (right-click air).
pub fn item_use<P, W, H, R>(_player: &mut P, _world: &mut W, _hand: &mut H) -> Option<R> {
    None
}

/// Block use: `head` on `use_item_on` (right-click a block, before its own use and placing).
pub fn block_use<P, W, H, B, R>(_player: &mut P, _world: &mut W, _hand: &mut H, _hit: &mut B) -> Option<R> {
    None
}

/// Entity use: `head` on `Player::interact_on`.
pub fn entity_use<S, E, H, L, R>(_player: &S, _entity: &mut E, _hand: &mut H, _location: &mut L) -> Option<R> {
    None
}

/// Respawn: `after` the `resend_player_context` call in `finish_respawn_replacement`.
pub fn player_respawned<S, W, T, D, P, K, X, R>(
    _player: &S,
    _source_world: &W,
    _target_world: &T,
    _spawn: &D,
    _token: &P,
    _kind: &K,
    _replacement: &X,
    _result: &mut R,
) {
}

/// Chat: `head` on `Server::queue_player_chat`.
pub fn chat<S, P, M, R>(_server: &S, _player: &mut P, _message: &mut M) -> Option<R> {
    None
}

/// A queued player break: the breaker sees the effect too (`arg` on `destroy_block_effect`'s viewer to skip).
pub fn break_effect_viewer<T>(skip: T) -> T {
    skip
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
        let view = super::EntityView { entity: pig.as_ref() };
        assert_eq!((view.main_hand().as_str(), view.off_hand().as_str()), ("minecraft:air", "minecraft:diamond"));
        assert!(!view.is_player() && view.player_name().is_none());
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
