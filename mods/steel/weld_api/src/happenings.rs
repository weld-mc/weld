//! More events (step9l.md §6). Most are asked **before** a thing happens, and the first mod that answers `Verdict::Cancel` stops it; a few
//! tell of it after.
//!
//! ```ignore
//! reg.on_explosion(|ev| { ev.spare_all_blocks(); Verdict::Allow });
//! reg.on_block_place(|ev| if claimed(&ev.world(), ev.pos(), &ev.player()) { Verdict::Cancel } else { Verdict::Allow });
//! reg.on_crafted(|ev| ev.player().give_xp(1));
//! ```
//!
//! `ev.world()` can be asked anything. What a handler changes, there or on an entity, is done when the server's tick ends: never in the middle of
//! what is happening. What comes after (`on_crafted`, `on_item_dropped`, `on_woke`) is told then too, when no inventory is in use any more.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::Arc;

use glam::DVec3;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::item_stack::ItemStack;
use steel_registry::dimension_type::BedRule;
use steel_registry::stat::custom::CustomStatRef;
use steel_registry::vanilla_blocks;
use steel_utils::types::InteractionHand;
use steel_utils::{BlockPos, BlockStateId, ChunkPos, Direction, WorldAabb};
use uuid::Uuid;

use crate::behavior::{BlockPlaceContext, InteractionResult};
use crate::entity::entities::{ArrowEntity, ItemEntity, SpectralArrowEntity};
use crate::entity::projectile::{Projectile, ProjectileDeflection, ProjectileHit};
use crate::entity::{AddEntityError, Entity, LivingEntity as _, RemovalReason, SharedEntity};
use crate::fluid::FluidState;
use crate::player::Player;
use crate::player::sleep::BedSleepingProblem;
use crate::world::{ExplosionOutcome, World as SteelWorld};

use super::events::{Verdict, events};
use super::events_ii::EntityView;
use super::hooks::{Face, Held, Hook, Limits, ModRef, Pos, State, World};
use super::writes::Writes;

/// Which event it is; the order is the interface's `happens`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Place,
    Explosion,
    Spawn,
    Despawn,
    Pickup,
    Dropped,
    Crafted,
    Hit,
    Sleep,
    Woke,
    Piston,
    Flow,
    Eaten,
    /// Only for who threw it (`thrown`): not in the interface.
    Landed,
}

pub(crate) const KINDS: usize = 13;

impl Kind {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Place => "on_block_place",
            Self::Explosion => "on_explosion",
            Self::Spawn => "on_entity_spawn",
            Self::Despawn => "on_entity_despawn",
            Self::Pickup => "on_pickup",
            Self::Dropped => "on_item_dropped",
            Self::Crafted => "on_crafted",
            Self::Hit => "on_projectile_hit",
            Self::Sleep => "on_sleep",
            Self::Woke => "on_woke",
            Self::Piston => "on_piston",
            Self::Flow => "on_fluid_flow",
            Self::Eaten => "on_eaten",
            Self::Landed => "on_hit (thrown)",
        }
    }
}

pub(crate) type Handler = Arc<dyn Fn(&Happening) -> Verdict + Send + Sync>;

pub(crate) struct Def {
    pub owner: ModRef,
    pub hook: Hook<Handler>,
    /// Asked only when a chunk's border is crossed (pistons, fluids).
    pub across: bool,
}

/// Adds a handler.
pub(crate) fn add<'e>(events: &'e mut super::events::Events, owner: &'static str, kind: Kind, across: bool, hook: Hook<Handler>) -> &'e mut Def {
    let list = &mut events.happenings[kind as usize];
    list.push(Def { owner: ModRef::of(owner), hook, across });
    list.last_mut().expect("just added")
}

/// What happens, with all its events have between them.
pub struct Happening {
    pub(crate) kind: Kind,
    pub(crate) world: Arc<SteelWorld>,
    /// The mod asked now.
    pub(crate) owner: Cell<&'static str>,
    pub(crate) pos: BlockPos,
    pub(crate) from: BlockPos,
    /// The exact place, of an explosion.
    center: DVec3,
    /// Whose doing it is, or whom it's about.
    pub(crate) who: Option<SharedEntity>,
    pub(crate) other: Option<SharedEntity>,
    /// Who threw the thing, or set the explosion off.
    pub(crate) by: Option<SharedEntity>,
    pub(crate) item: ItemStack,
    pub(crate) state: BlockStateId,
    pub(crate) blocks: Vec<BlockPos>,
    pub(crate) face: Option<Direction>,
    pub(crate) number: f64,
    pub(crate) word: &'static str,
    pub(crate) on: bool,
    /// Whether a mod's change caused it.
    pub(crate) by_mod: bool,
    pub(crate) spared: RefCell<HashSet<BlockPos>>,
    pub(crate) spared_entities: RefCell<HashSet<Uuid>>,
}

impl Happening {
    fn new(kind: Kind, world: &Arc<SteelWorld>, pos: BlockPos) -> Self {
        Self {
            kind,
            world: Arc::clone(world),
            owner: Cell::new(""),
            pos,
            from: pos,
            center: pos.get_center(),
            who: None,
            other: None,
            by: None,
            item: ItemStack::empty(),
            state: vanilla_blocks::AIR.default_state(),
            blocks: Vec::new(),
            face: None,
            number: 0.0,
            word: "",
            on: false,
            by_mod: super::writes::is_applying(),
            spared: RefCell::default(),
            spared_entities: RefCell::default(),
        }
    }
    pub(crate) fn world(&self) -> World<'_> {
        World { world: &self.world, owner: self.owner.get(), block: None }
    }
    fn who(&self) -> EntityView<'_> {
        EntityView::inside(self.who.as_deref().expect("this event has one"))
    }
    /// The entities an explosion reaches.
    pub(crate) fn entities(&self) -> Vec<SharedEntity> {
        let (center, reach) = (self.center, self.number * 2.0);
        let around = WorldAabb::from_min_max(center - DVec3::splat(reach + 1.0), center + DVec3::splat(reach + 1.0));
        let from = self.who.as_ref().map(|e| e.id());
        self.world.get_entities_in_aabb_matching(&around, |e| from != Some(e.id()) && !e.is_spectator() && e.position().distance(center) <= reach)
    }
    /// Whether it goes over a chunk's border.
    fn crosses(&self) -> bool {
        let here = ChunkPos::from_block_pos(self.pos);
        ChunkPos::from_block_pos(self.from) != here || self.blocks.iter().any(|b| ChunkPos::from_block_pos(*b) != here)
    }
}

/// The handlers of an event, if any.
fn asked(kind: Kind) -> Option<&'static [Def]> {
    events().map(|e| e.happenings[kind as usize].as_slice()).filter(|list| !list.is_empty())
}

/// What waits for the tick's end.
#[derive(Default)]
struct Later {
    /// What the handlers changed.
    writes: Vec<(ModRef, Writes)>,
    /// What is told then.
    told: Vec<Happening>,
    /// Blocks a client moved by itself, sent again.
    resent: Vec<(Arc<SteelWorld>, BlockPos)>,
}

#[cfg(not(test))]
fn later<R>(f: impl FnOnce(&mut Later) -> R) -> R {
    static LATER: std::sync::Mutex<Later> = std::sync::Mutex::new(Later { writes: Vec::new(), told: Vec::new(), resent: Vec::new() });
    f(&mut super::lock(&LATER))
}

/// Each test has its own.
#[cfg(test)]
fn later<R>(f: impl FnOnce(&mut Later) -> R) -> R {
    thread_local!(static LATER: RefCell<Later> = RefCell::default());
    LATER.with_borrow_mut(f)
}

/// Asks each mod until one cancels: whether it goes ahead. A handler that fails counts as `Allow`.
fn ask(defs: &[Def], happening: &Happening) -> bool {
    for def in defs {
        if def.across && !happening.crosses() {
            continue;
        }
        happening.owner.set(def.owner.id());
        let answer = def.owner.enter_writing(happening.kind.name(), Limits::from_settings(), |live| match &def.hook {
            Hook::Native(f) => Ok(f(happening)),
            Hook::Wasm(n) => super::package::call_happening(live, *n, happening),
        });
        let Some((verdict, writes)) = answer else { continue };
        later(|l| l.writes.push((def.owner, writes)));
        if verdict == Verdict::Cancel {
            return false;
        }
    }
    true
}

/// The most of these a tick does for the events' handlers. An explosion that asks for another would never end.
const MOST_EXPLOSIONS: u32 = 16;
const MOST_SPAWNS: u32 = 256;
const MOST_DROPS: u32 = 4096;

thread_local! {
    /// What this tick may still do of them, while it does what the handlers asked for.
    static LEFT: Cell<Option<[u32; 3]>> = const { Cell::new(None) };
}

/// Whether another of these may be done (`n` drops at once).
fn within(which: usize, n: u32) -> bool {
    let Some(mut left) = LEFT.get() else { return true };
    let Some(rest) = left[which].checked_sub(n) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            log::warn!(
                "[Weld API] mods' event handlers asked for more than {MOST_EXPLOSIONS} explosions, {MOST_SPAWNS} creatures or {MOST_DROPS} dropped stacks in one tick, \
                 so the rest was left out. Often a handler whose change causes the same event again: it can skip those with `ev.by_mod()`. This is said once."
            );
        });
        return false;
    };
    left[which] = rest;
    LEFT.set(Some(left));
    true
}

pub(crate) fn may_explode() -> bool {
    within(0, 1)
}
pub(crate) fn may_spawn() -> bool {
    within(1, 1)
}
pub(crate) fn may_drop(stacks: usize) -> bool {
    within(2, u32::try_from(stacks).unwrap_or(u32::MAX))
}

/// The tick ends (`Server::tick_command_data_autosave`): does what was asked for, and tells what happened.
pub(crate) fn settle() {
    for happening in later(|l| std::mem::take(&mut l.told)) {
        let defs = if happening.kind == Kind::Landed { super::thrown::hears(&happening.item) } else { asked(happening.kind) };
        if let Some(defs) = defs {
            ask(defs, &happening);
        }
    }
    LEFT.set(Some([MOST_EXPLOSIONS, MOST_SPAWNS, MOST_DROPS]));
    for (owner, writes) in later(|l| std::mem::take(&mut l.writes)) {
        writes.apply(owner);
    }
    LEFT.set(None);
    for (world, pos) in later(|l| std::mem::take(&mut l.resent)) {
        world.send_block_updated(pos);
    }
}

fn shared(player: &Player) -> Option<SharedEntity> {
    super::entities::find_in(&player.get_world(), &player.uuid())
}

// ---- Where they happen: the hooks of `mod.toml` ----

/// `before` the block is set in `BlockItem::place_with_policy`: all is checked, nothing has changed.
pub(crate) fn block_place<S>(_item: &S, context: &BlockPlaceContext<'_>, state: &BlockStateId) -> Option<InteractionResult> {
    let defs = asked(Kind::Place)?;
    let player = context.player()?;
    let pos = context.place_pos();
    let mut happening = Happening::new(Kind::Place, context.world, pos);
    happening.who = Some(shared(player)?);
    happening.state = *state;
    happening.blocks = both(*state, pos);
    context.source().with_item(|stack| happening.item = stack.clone());
    if ask(defs, &happening) {
        return None;
    }
    // The client has placed it, and taken it from the hand.
    for pos in &happening.blocks {
        let there = context.world.get_block_state(*pos);
        player.send_packet(steel_protocol::packets::game::CBlockUpdate { pos: *pos, block_state: there });
        super::events::keep_block_entity(player, context.world, *pos);
    }
    for hand in [InteractionHand::MainHand, InteractionHand::OffHand] {
        super::events_ii::resend_hand(player, hand);
    }
    Some(InteractionResult::Fail)
}

/// Where both halves of a block will stand.
fn both(state: BlockStateId, pos: BlockPos) -> Vec<BlockPos> {
    let view = State { state };
    let other = match (view.property("half").as_deref(), view.property("part").as_deref()) {
        (Some("lower"), _) => Some(pos.above()),
        (_, Some("foot")) => view.property("facing").and_then(|f| Direction::HORIZONTAL.into_iter().find(|d| d.as_str() == f)).map(|d| pos.relative(d)),
        _ => None,
    };
    std::iter::once(pos).chain(other).collect()
}

thread_local! {
    /// An explosion that was cancelled, until its end; and whom this one spares.
    static CALLED_OFF: Cell<bool> = const { Cell::new(false) };
    static SPARED: RefCell<HashSet<Uuid>> = RefCell::default();
    /// How the creature that's being added comes.
    static REASON: Cell<&'static str> = const { Cell::new("") };
}

/// `after` `calculate_exploded_positions` in `ServerExplosion::explode`: the blocks are chosen.
pub(crate) fn explosion(blast: &mut dyn crate::world::explosion::Explosion, affected: &mut Vec<BlockPos>) {
    CALLED_OFF.set(false);
    SPARED.take();
    let Some(defs) = asked(Kind::Explosion) else { return };
    let mut happening = Happening::new(Kind::Explosion, blast.world(), BlockPos::from(blast.center()));
    let find = |e: &dyn Entity| super::entities::find_in(blast.world(), &e.uuid());
    happening.by = blast.indirect_source_entity().and_then(find);
    happening.who = blast.direct_source_entity().and_then(find);
    happening.center = blast.center();
    happening.number = f64::from(blast.radius());
    // One that spares blocks has none.
    if blast.block_interaction() != crate::world::explosion::BlockInteraction::Keep {
        happening.blocks = affected.iter().copied().filter(|p| !blast.world().get_block_state(*p).is_air()).collect();
    }
    if !ask(defs, &happening) {
        CALLED_OFF.set(true);
        affected.clear();
        return;
    }
    let spared = happening.spared.take();
    affected.retain(|p| !spared.contains(p));
    SPARED.set(happening.spared_entities.take());
}

/// `before` `hurt_entities` there: a cancelled one ends here.
pub(crate) fn explosion_goes_on<S>(_blast: &mut S) -> Option<usize> {
    CALLED_OFF.get().then_some(0)
}

/// `before` the first look at a run explosion in `World::explode`: a cancelled one makes no sound either.
pub(crate) fn explosion_is_told<S>(_world: &S) -> Option<ExplosionOutcome> {
    CALLED_OFF.take().then_some(ExplosionOutcome { affected_block_count: 0 })
}

/// `after` the entities near are found in `ServerExplosion::hurt_entities`.
pub(crate) fn explosion_spares<S>(_blast: &mut S, entities: &mut Vec<SharedEntity>) {
    SPARED.with_borrow(|spared| {
        if !spared.is_empty() {
            entities.retain(|e| !spared.contains(&e.uuid()));
        }
    });
}

/// Runs `f`, in which a creature comes this way (`wrap` around where it's added). The outer word stays.
fn coming<R>(how: &'static str, f: impl FnOnce() -> R) -> R {
    let before = REASON.get();
    if before.is_empty() {
        REASON.set(how);
    }
    let done = f();
    REASON.set(before);
    done
}

pub(crate) fn from_egg<R>(f: impl FnOnce() -> R) -> R {
    coming("spawn_egg", f)
}
pub(crate) fn from_command<R>(f: impl FnOnce() -> R) -> R {
    coming("command", f)
}
pub(crate) fn from_spawner<R>(f: impl FnOnce() -> R) -> R {
    coming("spawner", f)
}
pub(crate) fn from_breeding<R>(f: impl FnOnce() -> R) -> R {
    coming("breeding", f)
}
pub(crate) fn from_conversion<R>(f: impl FnOnce() -> R) -> R {
    coming("conversion", f)
}
pub(crate) fn from_mod<R>(f: impl FnOnce() -> R) -> R {
    coming("mod", f)
}
pub(crate) fn by_nature<R>(f: impl FnOnce() -> R) -> R {
    coming("natural", f)
}
/// One that isn't new, like a creature put down again: nobody is asked.
pub(crate) fn not_new<R>(f: impl FnOnce() -> R) -> R {
    coming("-", f)
}

/// `head` on `World::try_add_entity` and `try_add_fresh_entity_with_passengers`: a mob is about to be in the world.
pub(crate) fn entity_spawn(world: &Arc<SteelWorld>, entity: &mut SharedEntity) -> Option<Result<(), AddEntityError>> {
    let how = REASON.get();
    let defs = asked(Kind::Spawn).filter(|_| how != "-" && entity.as_mob().is_some())?;
    let mut happening = Happening::new(Kind::Spawn, world, entity.block_position());
    happening.who = Some(Arc::clone(entity));
    happening.word = if how.is_empty() { "other" } else { how };
    let chunk = ChunkPos::from_entity_pos(entity.position());
    (!ask(defs, &happening)).then(|| Err(AddEntityError::ChunkNotLoaded { entity_id: entity.id(), chunk }))
}

/// `after` `remove_when_far_away` in `Mob::check_mob_despawn`: it's about to go.
pub(crate) fn entity_despawn<S: Entity + ?Sized>(mob: &S, goes: &mut bool) {
    let Some(defs) = asked(Kind::Despawn).filter(|_| *goes) else { return };
    let Some(world) = mob.level() else { return };
    let Some(entity) = super::entities::find_in(&world, &mob.uuid()) else { return };
    let mut happening = Happening::new(Kind::Despawn, &world, entity.block_position());
    happening.who = Some(entity);
    *goes = ask(defs, &happening);
}

/// Whether someone may pick a thing up.
fn pickup(who: SharedEntity, thing: &dyn Entity, item: ItemStack, xp: i32) -> bool {
    let Some(defs) = asked(Kind::Pickup) else { return true };
    let Some(world) = thing.level() else { return true };
    let mut happening = Happening::new(Kind::Pickup, &world, thing.block_position());
    happening.who = Some(who);
    happening.other = super::entities::find_in(&world, &thing.uuid());
    happening.item = item;
    happening.number = f64::from(xp);
    ask(defs, &happening)
}

/// `before` the item is read in `ItemEntity::try_pickup`: it could be taken. A refused one isn't asked about again for half a second.
pub(crate) fn item_pickup(entity: &ItemEntity, player: &&Arc<Player>) -> Option<bool> {
    asked(Kind::Pickup)?;
    if pickup(Arc::clone(player) as SharedEntity, entity, entity.get_item(), 0) {
        return None;
    }
    entity.set_pickup_delay(10);
    Some(false)
}

/// `before` `set_take_xp_delay` in `ExperienceOrbEntity::try_pickup`.
pub(crate) fn xp_pickup(orb: &crate::entity::entities::ExperienceOrbEntity, player: &&Arc<Player>) -> Option<bool> {
    asked(Kind::Pickup)?;
    (!pickup(Arc::clone(player) as SharedEntity, orb, ItemStack::empty(), orb.value())).then_some(false)
}

/// `head` on `AbstractArrow::arrow_try_pickup`.
pub(crate) fn arrow_pickup<A: crate::entity::projectile::AbstractArrow + ?Sized>(arrow: &A, player: &mut &Arc<Player>) -> Option<bool> {
    asked(Kind::Pickup)?;
    let taken = match arrow.arrow_base().pickup() {
        crate::entity::projectile::ArrowPickup::Disallowed => false,
        crate::entity::projectile::ArrowPickup::Allowed => true,
        crate::entity::projectile::ArrowPickup::CreativeOnly => player.has_infinite_materials(),
    };
    (taken && !pickup(Arc::clone(player) as SharedEntity, arrow, arrow.arrow_pickup_item(), 0)).then_some(false)
}

/// `head` on `Mob::pick_up_item`.
pub(crate) fn mob_pickup<M: Entity + ?Sized>(mob: &M, world: &mut &Arc<SteelWorld>, item: &mut &ItemEntity) -> Option<()> {
    asked(Kind::Pickup)?;
    let who = super::entities::find_in(world, &mob.uuid())?;
    (!pickup(who, *item, item.get_item(), 0)).then_some(())
}

/// Tells of it when the tick ends.
fn tell(kind: Kind, happening: impl FnOnce() -> Option<Happening>) {
    if asked(kind).is_some()
        && let Some(happening) = happening()
    {
        later(|l| l.told.push(happening));
    }
}

/// `tail` on `Player::drop_item`: they threw something.
pub(crate) fn item_dropped(player: &Player, dropped: &Option<Arc<ItemEntity>>) {
    let Some(thing) = dropped else { return };
    tell(Kind::Dropped, || {
        let mut happening = Happening::new(Kind::Dropped, &player.get_world(), thing.block_position());
        happening.who = Some(shared(player)?);
        happening.other = Some(Arc::clone(thing) as SharedEntity);
        happening.item = thing.get_item();
        Some(happening)
    });
}

/// `before` SteelMC does what eating or drinking up does; called where the advancements are.
pub(crate) fn eaten(stack: &ItemStack, player: &Player) {
    tell(Kind::Eaten, || {
        let mut happening = Happening::new(Kind::Eaten, &player.get_world(), player.block_position());
        happening.who = Some(shared(player)?);
        happening.item = stack.copy_with_count(1);
        Some(happening)
    });
}

/// `before` a result slot counts what was made (a grid's, a furnace's): `n` of it were taken.
pub(crate) fn crafted<S, T, I>(_slot: &S, stack: &&ItemStack, player: &&Player, _stat: &T, _item: &I, n: &i32) -> Option<()> {
    tell(Kind::Crafted, || {
        let mut happening = Happening::new(Kind::Crafted, &player.get_world(), player.block_position());
        happening.who = Some(shared(player)?);
        happening.item = stack.copy_with_count(*n);
        Some(happening)
    });
    None
}

/// `head` on `Projectile::hit_target_or_deflect_self`. Refused by an entity it's put behind it; by a block it's gone, but an arrow sticks there and
/// the block doesn't notice.
pub(crate) fn projectile_hit<P: Projectile + ?Sized>(projectile: &Arc<P>, hit: &mut &ProjectileHit) -> Option<ProjectileDeflection> {
    UNNOTICED.set(false);
    let defs = asked(Kind::Hit)?;
    let world = projectile.level()?;
    let mut happening = Happening::new(Kind::Hit, &world, projectile.block_position());
    let id = projectile.uuid();
    happening.who = Some(super::entities::find_in(&world, &id)?);
    happening.by = projectile.get_owner();
    match *hit {
        ProjectileHit::Entity(hit) => {
            happening.pos = hit.entity.block_position();
            happening.other = Some(Arc::clone(&hit.entity));
        }
        ProjectileHit::Block { hit, .. } => {
            happening.pos = hit.block_pos;
            happening.state = world.get_block_state(hit.block_pos);
            happening.face = Some(hit.direction);
        }
    }
    if ask(defs, &happening) {
        return None;
    }
    if happening.other.is_some() {
        let on = projectile.velocity().clamp_length_max(1.0);
        if projectile.try_set_position(projectile.position() + on).is_err() {
            projectile.set_removed(RemovalReason::Discarded);
        }
    } else if happening.who.as_deref().is_some_and(is_arrow) {
        UNNOTICED.set(true);
        return None;
    } else {
        projectile.set_removed(RemovalReason::Discarded);
    }
    Some(ProjectileDeflection::None)
}

/// Something a mod has thrown hit: told to that mod when the tick ends.
pub(crate) fn landed(ball: &SharedEntity, by: Option<SharedEntity>, item: ItemStack, hit: &ProjectileHit) {
    let Some(world) = ball.level() else { return };
    let mut happening = Happening::new(Kind::Landed, &world, ball.block_position());
    happening.who = Some(Arc::clone(ball));
    happening.by = by;
    happening.item = item;
    match hit {
        ProjectileHit::Entity(hit) => {
            happening.pos = hit.entity.block_position();
            happening.other = Some(Arc::clone(&hit.entity));
        }
        ProjectileHit::Block { hit, .. } => {
            happening.pos = hit.block_pos;
            happening.state = world.get_block_state(hit.block_pos);
            happening.face = Some(hit.direction);
        }
    }
    later(|l| l.told.push(happening));
}

thread_local! {
    /// The block an arrow hits now doesn't notice it.
    static UNNOTICED: Cell<bool> = const { Cell::new(false) };
}

fn is_arrow(entity: &dyn Entity) -> bool {
    use steel_utils::Downcast as _;
    entity.downcast_ref::<ArrowEntity>().is_some() || entity.downcast_ref::<SpectralArrowEntity>().is_some()
}

/// `wrap` around the block's `on_projectile_hit`.
pub(crate) fn block_notices(notice: impl FnOnce()) {
    if !UNNOTICED.take() {
        notice();
    }
}

/// `before` `set_sleep_counter` in `Player::start_sleep_in_bed`.
pub(crate) fn bed_sleep(player: &Player, pos: &BlockPos, _rule: &&BedRule, _stat: &CustomStatRef) -> Option<Result<(), BedSleepingProblem>> {
    (!sleeps(player, *pos)).then_some(Err(BedSleepingProblem::OtherProblem))
}

/// Whether a player may lie down there; a mod's own block asks this itself (`seats`).
pub(crate) fn sleeps(player: &Player, pos: BlockPos) -> bool {
    let Some(defs) = asked(Kind::Sleep) else { return true };
    let world = player.get_world();
    let mut happening = Happening::new(Kind::Sleep, &world, pos);
    happening.who = shared(player);
    happening.state = world.get_block_state(pos);
    happening.who.is_none() || ask(defs, &happening)
}

/// `head` on `Player::stop_sleep_in_bed`.
pub(crate) fn woke(player: &Player, _forced: &mut bool, _list: &mut bool) -> Option<()> {
    if player.is_sleeping() {
        tell(Kind::Woke, || {
            let pos = player.sleeping_pos().unwrap_or_else(|| player.block_position());
            let mut happening = Happening::new(Kind::Woke, &player.get_world(), pos);
            happening.who = Some(shared(player)?);
            // Long enough for the night to pass.
            happening.on = player.is_sleeping_long_enough();
            Some(happening)
        });
    }
    None
}

thread_local! {
    /// What the piston now looked at moves and breaks.
    static MOVED: RefCell<Vec<BlockPos>> = const { RefCell::new(Vec::new()) };
}

/// `after` both `to_vec` in `PistonBaseBlock::move_blocks`: what it moves, then what it breaks.
pub(crate) fn piston_moves<S>(_piston: &S, blocks: &mut Vec<BlockPos>) {
    if asked(Kind::Piston).is_some() {
        MOVED.with_borrow_mut(|m| m.extend_from_slice(blocks));
    }
}

/// `before` `push_direction` there, right after.
pub(crate) fn piston<S>(_piston: &S, world: &&Arc<SteelWorld>, pos: &BlockPos, direction: &Direction, extending: &bool) -> Option<bool> {
    let defs = asked(Kind::Piston)?;
    let mut happening = Happening::new(Kind::Piston, world, *pos);
    happening.blocks = MOVED.take();
    let push = if *extending { *direction } else { direction.opposite() };
    // Where they go counts for a border too.
    let to: Vec<BlockPos> = happening.blocks.iter().map(|b| b.relative(push)).chain([pos.relative(*direction)]).collect();
    happening.from = to.iter().copied().find(|b| ChunkPos::from_block_pos(*b) != ChunkPos::from_block_pos(*pos)).unwrap_or(*pos);
    happening.face = Some(push);
    happening.on = *extending;
    if ask(defs, &happening) {
        return None;
    }
    // Clients move it all by themselves once they hear of the piston.
    later(|l| l.resent.extend(happening.blocks.iter().copied().chain(to).map(|b| (Arc::clone(world), b))));
    Some(false)
}

/// `head` on `FlowingFluid::spread_to`, lava's own too.
pub(crate) fn flows<S: ?Sized>(_fluid: &S, world: &mut &Arc<SteelWorld>, pos: &mut BlockPos, fluid: &mut FluidState, direction: &mut Direction) -> Option<()> {
    let defs = asked(Kind::Flow)?;
    let mut happening = Happening::new(Kind::Flow, world, *pos);
    happening.from = pos.relative(direction.opposite());
    happening.state = crate::fluid::fluid_state_to_block(*fluid);
    (!ask(defs, &happening)).then_some(())
}

// ---- What mods use ----

/// An event's type over [`Happening`], with the calls all have.
macro_rules! event {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        pub struct $name<'a>(pub(crate) &'a Happening);

        impl $name<'_> {
            /// The world, to ask anything; what's changed there is done when the server's tick ends.
            #[must_use]
            pub fn world(&self) -> World<'_> {
                self.0.world()
            }
            /// Whether a mod's change caused it: one that adds more of the same skips its own.
            #[must_use]
            pub const fn by_mod(&self) -> bool {
                self.0.by_mod
            }
        }
    };
}

fn view(entity: &Option<SharedEntity>) -> Option<EntityView<'_>> {
    entity.as_deref().map(EntityView::inside)
}

event!(
    /// What `on_block_place` handlers get: a player is about to place a block.
    PlaceEvent
);
impl PlaceEvent<'_> {
    #[must_use]
    pub fn player(&self) -> EntityView<'_> {
        self.0.who()
    }
    /// Where; the lower half of two.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.0.pos.into()
    }
    /// All it will take up: both halves of a door or a bed.
    #[must_use]
    pub fn positions(&self) -> Vec<Pos> {
        self.0.blocks.iter().map(|p| (*p).into()).collect()
    }
    /// The block that will stand there.
    #[must_use]
    pub fn state(&self) -> State {
        State { state: self.0.state }
    }
    /// The item it's placed from.
    #[must_use]
    pub fn held(&self) -> Held {
        Held::new(self.0.item.clone())
    }
}

event!(
    /// What `on_explosion` handlers get: its blocks are chosen, and nothing has happened yet. What mods spare adds up.
    ExplosionEvent
);
impl ExplosionEvent<'_> {
    /// Its middle.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.0.pos.into()
    }
    /// 4 for TNT, 3 for a creeper.
    #[must_use]
    pub fn power(&self) -> f32 {
        self.0.number as f32
    }
    /// What went off: a creeper, a lit TNT; `None` for a bed or a mod's.
    #[must_use]
    pub fn source(&self) -> Option<EntityView<'_>> {
        view(&self.0.who)
    }
    /// Whose doing it is: the creeper, or who lit the TNT.
    #[must_use]
    pub fn by(&self) -> Option<EntityView<'_>> {
        view(&self.0.by)
    }
    /// The blocks it will break; none for one that breaks nothing.
    #[must_use]
    pub fn blocks(&self) -> Vec<Pos> {
        self.0.blocks.iter().map(|p| (*p).into()).collect()
    }
    /// The entities it reaches.
    #[must_use]
    pub fn entities(&self) -> Vec<EntityView<'static>> {
        self.0.entities().into_iter().map(EntityView::shared).collect()
    }
    /// These blocks stay.
    pub fn spare(&self, blocks: impl IntoIterator<Item = Pos>) {
        self.0.spared.borrow_mut().extend(blocks.into_iter().map(BlockPos::from));
    }
    /// All blocks stay; it still hurts.
    pub fn spare_all_blocks(&self) {
        self.0.spared.borrow_mut().extend(&self.0.blocks);
    }
    /// It neither hurts nor pushes this one.
    pub fn spare_entity(&self, entity: &EntityView<'_>) {
        self.0.spared_entities.borrow_mut().insert(entity.entity().uuid());
    }
}

event!(
    /// What `on_entity_spawn` handlers get: a creature is about to be in the world.
    SpawnEvent
);
impl SpawnEvent<'_> {
    /// The creature. It isn't in the world yet, so it can be asked but not changed.
    #[must_use]
    pub fn entity(&self) -> EntityView<'_> {
        self.0.who()
    }
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.0.pos.into()
    }
    /// How it comes: `"natural"`, `"spawn_egg"`, `"spawner"`, `"command"`, `"breeding"`, `"conversion"` (a pig struck by lightning), `"mod"`
    /// (`world.spawn(..)`), or `"other"`.
    #[must_use]
    pub fn reason(&self) -> &str {
        self.0.word
    }
}

event!(
    /// What `on_entity_despawn` handlers get: a mob is about to go because nobody is near.
    DespawnEvent
);
impl DespawnEvent<'_> {
    #[must_use]
    pub fn entity(&self) -> EntityView<'_> {
        self.0.who()
    }
}

event!(
    /// What `on_pickup` handlers get: a player, or a mob, is about to pick something up.
    PickupEvent
);
impl PickupEvent<'_> {
    /// Who.
    #[must_use]
    pub fn entity(&self) -> EntityView<'_> {
        self.0.who()
    }
    /// The item; air for experience.
    #[must_use]
    pub fn item(&self) -> Held {
        Held::new(self.0.item.clone())
    }
    /// The experience in an orb; 0 for an item.
    #[must_use]
    pub fn xp(&self) -> i32 {
        self.0.number as i32
    }
    /// What lies there: a dropped item, an arrow or an orb.
    #[must_use]
    pub fn thing(&self) -> Option<EntityView<'_>> {
        view(&self.0.other)
    }
}

event!(
    /// What `on_item_dropped` handlers get: a player threw something.
    DroppedEvent
);
impl DroppedEvent<'_> {
    #[must_use]
    pub fn player(&self) -> EntityView<'_> {
        self.0.who()
    }
    #[must_use]
    pub fn item(&self) -> Held {
        Held::new(self.0.item.clone())
    }
    /// The item in the world.
    #[must_use]
    pub fn thing(&self) -> Option<EntityView<'_>> {
        view(&self.0.other)
    }
}

event!(
    /// What `on_eaten` handlers get: a player has eaten or drunk something up.
    EatenEvent
);
impl EatenEvent<'_> {
    #[must_use]
    pub fn player(&self) -> EntityView<'_> {
        self.0.who()
    }
    /// What it was, one of it.
    #[must_use]
    pub fn item(&self) -> Held {
        Held::new(self.0.item.clone())
    }
}

event!(
    /// What `on_crafted` handlers get: a player took what a crafting grid, a furnace, a stonecutter or the like made.
    CraftedEvent
);
impl CraftedEvent<'_> {
    #[must_use]
    pub fn player(&self) -> EntityView<'_> {
        self.0.who()
    }
    /// What was made, and how many; by shift-click, an event for each time.
    #[must_use]
    pub fn item(&self) -> Held {
        Held::new(self.0.item.clone())
    }
}

event!(
    /// What `on_projectile_hit` handlers get: something thrown or shot is about to hit. Cancelled, it flies on through an entity. At a block it is
    /// gone; an arrow sticks there, but the block doesn't notice.
    ProjectileHitEvent
);
impl ProjectileHitEvent<'_> {
    #[must_use]
    pub fn projectile(&self) -> EntityView<'_> {
        self.0.who()
    }
    /// Who threw or shot it.
    #[must_use]
    pub fn by(&self) -> Option<EntityView<'_>> {
        view(&self.0.by)
    }
    /// The entity it hits.
    #[must_use]
    pub fn entity(&self) -> Option<EntityView<'_>> {
        view(&self.0.other)
    }
    /// The block it hits, and which side of it.
    #[must_use]
    pub fn block(&self) -> Option<(Pos, Face)> {
        self.0.face.map(|face| (self.0.pos.into(), face.into()))
    }
}

event!(
    /// What `on_sleep` handlers get: a player is about to lie down.
    SleepEvent
);
impl SleepEvent<'_> {
    #[must_use]
    pub fn player(&self) -> EntityView<'_> {
        self.0.who()
    }
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.0.pos.into()
    }
}

event!(
    /// What `on_woke` handlers get: a player got up.
    WokeEvent
);
impl WokeEvent<'_> {
    #[must_use]
    pub fn player(&self) -> EntityView<'_> {
        self.0.who()
    }
    /// Where they slept.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.0.pos.into()
    }
    /// Whether they slept long enough for the night to pass.
    #[must_use]
    pub fn slept_well(&self) -> bool {
        self.0.on
    }
}

event!(
    /// What `on_piston` handlers get: a piston is about to push or pull. A refused pull leaves the block; the arm comes back.
    PistonEvent
);
impl PistonEvent<'_> {
    /// The piston.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.0.pos.into()
    }
    /// Which way the blocks go.
    #[must_use]
    pub fn direction(&self) -> Face {
        self.0.face.unwrap_or(Direction::Up).into()
    }
    /// The blocks it moves or breaks, where they are now.
    #[must_use]
    pub fn blocks(&self) -> Vec<Pos> {
        self.0.blocks.iter().map(|p| (*p).into()).collect()
    }
    /// Whether it pushes; otherwise a sticky one pulls.
    #[must_use]
    pub fn pushes(&self) -> bool {
        self.0.on
    }
}

event!(
    /// What `on_fluid_flow` handlers get: water or lava is about to flow into a block.
    FlowEvent
);
impl FlowEvent<'_> {
    /// Where it comes from.
    #[must_use]
    pub fn from(&self) -> Pos {
        self.0.from.into()
    }
    /// Where it goes.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.0.pos.into()
    }
    /// The fluid, as its block: `ev.state().is("minecraft:lava")`.
    #[must_use]
    pub fn state(&self) -> State {
        State { state: self.0.state }
    }
}

/// `on_piston` and `on_fluid_flow` can be about a chunk's border alone.
pub struct Across<'r> {
    pub(crate) def: &'r mut Def,
}

impl Across<'_> {
    /// Asked only when it goes over a chunk's border: for land that belongs to someone by the chunk. Much cheaper for fluids.
    pub fn across_chunks_only(self) {
        self.def.across = true;
    }
}

#[cfg(test)]
pub(super) mod tests;
