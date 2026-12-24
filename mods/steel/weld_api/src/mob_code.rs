//! What a mod's code does with its mobs (step9i.md, "Orders" and "Hooks run outside the goals"): `.on_tick` and `.on_use`,
//! where to go and whom to fight.
//!
//! An order is only written down here, behind a small lock of the mob's own, and carried out by goals that look at it. So a
//! mod may give one at any time, also from an event that comes while the mob's (or its attacker's) goals are locked. That lock is
//! never held while SteelMC is called.

use std::cell::Cell;
use std::sync::Arc;

use glam::DVec3;
use steel_registry::vanilla_attributes;
use steel_utils::Downcast as _;
use steel_utils::types::InteractionHand;
use uuid::Uuid;

use crate::entity::ai::goal::Goal as SteelGoal;
use crate::entity::ai::goal::selector::GoalControls;
use crate::entity::{Entity as _, LivingEntity, PathfinderMob, SharedEntity};
use crate::player::Player;
use crate::world::World as SteelWorld;

use super::events_ii::EntityView;
use super::hooks::{Held, Hook, Limits, ModRef, Pos, World};
use super::mobs::{Goal, ModMobEntity, Order};

/// How long a walk may take, in ticks.
const LONGEST_WALK: i64 = 600;
/// How long it looks at what it was told to, in ticks.
const LOOKS: i64 = 40;
/// How much nearer the end of a path must have brought it for another try, in blocks.
const NEARER: f64 = 1.0;

pub type MobTick = dyn Fn(&MobContext<'_>) + Send + Sync;
pub type MobUse = dyn Fn(&MobUseContext<'_>) -> bool + Send + Sync;

/// A mob's hooks. Its `on_hurt` and `on_death` are the events', filtered.
#[derive(Debug, Clone, Default)]
pub(crate) struct Code {
    pub(crate) tick: Option<(u32, Hook<Arc<MobTick>>)>,
    pub(crate) used: Option<Hook<Arc<MobUse>>>,
}

// ---- Orders ----

/// What a mod asked of a mob, not saved.
#[derive(Debug, Default)]
pub(crate) struct Orders {
    walk: Option<Walk>,
    look: Option<(LookAt, i64)>,
    fight: Option<Uuid>,
}

#[derive(Debug, Clone, Copy)]
struct Walk {
    to: DVec3,
    speed: f64,
    /// Each order has its own, by which the running goal notices a new one.
    number: u32,
    state: Order,
    /// The world's time when it's over, from its first step.
    until: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum LookAt {
    Entity(Uuid),
    Point(DVec3),
}

/// One order, names and numbers checked.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Tell {
    WalkTo(DVec3, f64),
    Look(LookAt),
    Attack(Uuid),
    Stop,
}

fn middle(pos: Pos, up: f64) -> DVec3 {
    DVec3::new(f64::from(pos.x) + 0.5, f64::from(pos.y) + up, f64::from(pos.z) + 0.5)
}

impl Tell {
    pub(crate) fn walk_to(pos: Pos, speed: f64) -> Result<Self, String> {
        if !(speed.is_finite() && speed > 0.0) {
            return Err(format!("walk_to: the speed {speed} isn't more than 0"));
        }
        Ok(Self::WalkTo(middle(pos, 0.0), speed))
    }
    pub(crate) fn look_at_pos(pos: Pos) -> Self {
        Self::Look(LookAt::Point(middle(pos, 0.5)))
    }
}

/// Writes an order down, for a mod's mob.
pub(crate) fn tell(world: &SteelWorld, entity: &dyn crate::entity::Entity, what: Tell) -> Result<(), String> {
    let Some(mob) = entity.downcast_ref::<ModMobEntity>() else {
        return Err(format!("{} isn't a mod's mob, and only those take orders", entity.entity_type().key));
    };
    let goals = &mob.def().goals;
    match what {
        Tell::WalkTo(to, speed) => {
            if !goals.contains(&Goal::Orders) {
                return Err(format!("`walk_to`: {} needs `.orders()` in its goals", mob.def().id));
            }
            let mut orders = mob.orders().lock();
            let number = orders.walk.map_or(0, |w| w.number.wrapping_add(1));
            orders.walk = Some(Walk { to, speed, number, state: Order::Waiting, until: None });
        }
        Tell::Look(_) if !goals.contains(&Goal::Orders) => {
            return Err(format!("`look_at`: {} needs `.orders()` in its goals", mob.def().id));
        }
        Tell::Look(at) => mob.orders().lock().look = Some((at, world.game_time() + LOOKS)),
        Tell::Attack(whom) => {
            if !goals.iter().any(|g| matches!(g, Goal::Melee(_))) {
                return Err(format!("`attack`: {} needs `.melee(..)` in its goals", mob.def().id));
            }
            if whom == mob.uuid() {
                return Err("`attack`: a mob can't be sent against itself".to_owned());
            }
            mob.orders().lock().fight = Some(whom);
        }
        Tell::Stop => {
            let mut orders = mob.orders().lock();
            *orders = Orders::default();
        }
    }
    Ok(())
}

/// How a mob's last `walk_to` goes.
pub(crate) fn order(entity: &dyn crate::entity::Entity) -> Option<Order> {
    entity.downcast_ref::<ModMobEntity>()?.orders().lock().walk.map(|w| w.state)
}

/// Whom a mob fights now, by an order or by itself.
pub(crate) fn target(entity: &dyn crate::entity::Entity) -> Option<SharedEntity> {
    entity.as_mob()?.target()
}

fn walk_of(mob: &dyn PathfinderMob) -> Option<Walk> {
    mob.downcast_ref::<ModMobEntity>()?.orders().lock().walk
}

/// Changes the walk with this number, if it's still the one.
fn change_walk(mob: &dyn PathfinderMob, number: u32, f: impl FnOnce(&mut Walk)) {
    if let Some(mob) = mob.downcast_ref::<ModMobEntity>()
        && let Some(walk) = mob.orders().lock().walk.as_mut().filter(|w| w.number == number)
    {
        f(walk);
    }
}

/// `.orders()` in the goals: goes where `walk_to` said.
#[derive(Default)]
pub(crate) struct WalkGoal {
    number: u32,
    /// How far it was when the path it's on was made; none before the first.
    planned: Option<f64>,
}

impl WalkGoal {
    fn plan(&mut self, mob: &dyn PathfinderMob, walk: &Walk) {
        // SteelMC makes no path in the air: it waits to land.
        if !mob.on_ground() && !mob.is_in_water() {
            return;
        }
        self.planned = Some(far(mob, walk.to));
        if !mob.move_to_pos(walk.to, walk.speed) {
            Self::end(mob, walk, Order::NoWay);
        }
    }
    fn begin(&mut self, mob: &dyn PathfinderMob) {
        let Some(walk) = walk_of(mob).filter(|w| w.state == Order::Waiting) else { return };
        let Some(now) = mob.level().map(|w| w.game_time()) else { return };
        self.number = walk.number;
        self.planned = None;
        change_walk(mob, walk.number, |w| {
            w.state = Order::Walking;
            w.until.get_or_insert(now + LONGEST_WALK);
        });
        if arrived(mob, walk.to) {
            Self::end(mob, &walk, Order::Arrived);
        } else {
            self.plan(mob, &walk);
        }
    }
    fn end(mob: &dyn PathfinderMob, walk: &Walk, how: Order) {
        change_walk(mob, walk.number, |w| w.state = how);
    }
}

fn far(mob: &dyn PathfinderMob, to: DVec3) -> f64 {
    mob.position().distance(to)
}

/// Near enough: beside the place for a wide one.
fn arrived(mob: &dyn PathfinderMob, to: DVec3) -> bool {
    let away = mob.position() - to;
    let near = 1.0 + f64::from(mob.entity_type().dimensions.width) / 2.0;
    away.x.hypot(away.z) <= near && away.y.abs() <= 1.5
}

impl SteelGoal for WalkGoal {
    fn controls(&self) -> GoalControls {
        GoalControls::MOVE
    }
    fn can_use(&mut self, mob: &dyn PathfinderMob) -> bool {
        walk_of(mob).is_some_and(|w| w.state == Order::Waiting) && !mob.has_controlling_passenger()
    }
    fn can_continue_to_use(&mut self, mob: &dyn PathfinderMob) -> bool {
        walk_of(mob).is_some_and(|w| matches!(w.state, Order::Waiting | Order::Walking)) && !mob.has_controlling_passenger()
    }
    fn start(&mut self, mob: &dyn PathfinderMob) {
        self.begin(mob);
    }
    fn tick(&mut self, mob: &dyn PathfinderMob, _entity: &SharedEntity) {
        let Some(walk) = walk_of(mob) else { return };
        if walk.state == Order::Waiting {
            self.begin(mob);
            return;
        }
        if walk.state != Order::Walking {
            return;
        }
        if arrived(mob, walk.to) {
            return Self::end(mob, &walk, Order::Arrived);
        }
        if mob.level().is_some_and(|w| walk.until.is_some_and(|until| w.game_time() > until)) {
            return Self::end(mob, &walk, Order::TookTooLong);
        }
        match self.planned {
            None => self.plan(mob, &walk),
            Some(before) => {
                let done = mob.mob_base().navigation().lock().is_done();
                if done && (mob.on_ground() || mob.is_in_water()) {
                    // A far place is reached in several paths, as long as each brings it nearer.
                    if far(mob, walk.to) < before - NEARER { self.plan(mob, &walk) } else { Self::end(mob, &walk, Order::NoWay) }
                }
            }
        }
    }
    fn stop(&mut self, mob: &dyn PathfinderMob) {
        mob.mob_base().navigation().lock().stop();
        // Something more important came between: it goes on afterwards.
        change_walk(mob, self.number, |w| {
            if w.state == Order::Walking {
                w.state = Order::Waiting;
            }
        });
    }
}

/// Beside `WalkGoal`: looks where `look_at` said.
pub(crate) struct LookGoal;

impl LookGoal {
    fn at(mob: &dyn PathfinderMob) -> Option<DVec3> {
        let world = mob.level()?;
        let (at, until) = mob.downcast_ref::<ModMobEntity>()?.orders().lock().look?;
        if world.game_time() > until {
            return None;
        }
        match at {
            LookAt::Point(at) => Some(at),
            LookAt::Entity(id) => {
                let entity = super::entities::find_in(&world, &id)?;
                let at = entity.position();
                Some(DVec3::new(at.x, entity.get_eye_y(), at.z))
            }
        }
    }
}

impl SteelGoal for LookGoal {
    fn controls(&self) -> GoalControls {
        GoalControls::LOOK
    }
    fn can_use(&mut self, mob: &dyn PathfinderMob) -> bool {
        Self::at(mob).is_some()
    }
    fn requires_update_every_tick(&self) -> bool {
        true
    }
    fn tick(&mut self, mob: &dyn PathfinderMob, _entity: &SharedEntity) {
        if let Some(at) = Self::at(mob) {
            mob.mob_base().controls().lock().look_control.set_look_at(at, 10.0, 40.0);
        }
    }
}

/// Before a mob's own targets: whom `attack` said.
#[derive(Default)]
pub(crate) struct FightGoal(Option<Uuid>);

impl FightGoal {
    /// The ordered one, if it can be fought now.
    fn whom(mob: &dyn PathfinderMob) -> Option<SharedEntity> {
        let id = mob.downcast_ref::<ModMobEntity>()?.orders().lock().fight?;
        let entity = super::entities::find_in(mob.level()?.as_ref(), &id)?;
        let reach = mob.attributes().lock().get_value(vanilla_attributes::FOLLOW_RANGE).unwrap_or(16.0);
        let can = entity.as_living_entity().is_some_and(|e| LivingEntity::is_alive(e) && mob.is_valid_target(e)) && mob.position().distance(entity.position()) <= reach;
        can.then_some(entity)
    }
    fn forget(mob: &dyn PathfinderMob, id: Uuid) {
        if let Some(mob) = mob.downcast_ref::<ModMobEntity>() {
            let mut orders = mob.orders().lock();
            if orders.fight == Some(id) {
                orders.fight = None;
            }
        }
    }
}

impl SteelGoal for FightGoal {
    fn controls(&self) -> GoalControls {
        GoalControls::TARGET
    }
    fn can_use(&mut self, mob: &dyn PathfinderMob) -> bool {
        let Some(id) = mob.downcast_ref::<ModMobEntity>().and_then(|m| m.orders().lock().fight) else { return false };
        if Self::whom(mob).is_some() {
            return true;
        }
        Self::forget(mob, id);
        false
    }
    fn can_continue_to_use(&mut self, mob: &dyn PathfinderMob) -> bool {
        Self::whom(mob).is_some_and(|e| Some(e.uuid()) == self.0)
    }
    fn start(&mut self, mob: &dyn PathfinderMob) {
        let whom = Self::whom(mob);
        self.0 = whom.as_ref().map(|e| e.uuid());
        let _ = mob.set_target(whom.as_ref());
    }
    fn stop(&mut self, mob: &dyn PathfinderMob) {
        // A newer order has taken its place already.
        if let Some(id) = self.0.take() {
            Self::forget(mob, id);
        }
        let _ = mob.set_target(None);
    }
}

// ---- What the hooks get ----

/// What a mob's `.on_tick` gets.
pub struct MobContext<'a> {
    view: EntityView<'a>,
    world: &'a Arc<SteelWorld>,
    owner: &'static str,
}

impl MobContext<'_> {
    /// The mob, to read, change and send about: `ctx.me().heal(1.0)`, `ctx.me().walk_to(home, 1.0)`.
    #[must_use]
    pub fn me(&self) -> EntityView<'_> {
        self.view.clone()
    }
    /// Where it is (the block its feet are in).
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.view.pos()
    }
    /// The world it's in, to change it (applied when the hook returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
    /// The world and the mod, for a package's copy of this.
    pub(crate) const fn parts(&self) -> (&Arc<SteelWorld>, &'static str) {
        (self.world, self.owner)
    }
}

/// What a mob's `.on_use` gets: a player's right-click on it.
pub struct MobUseContext<'a> {
    mob: MobContext<'a>,
    player: &'a Player,
    held: Held,
    taken: Cell<i32>,
}

impl MobUseContext<'_> {
    /// The mob, to read, change and send about: `ctx.me().heal(1.0)`.
    #[must_use]
    pub fn me(&self) -> EntityView<'_> {
        self.mob.me()
    }
    /// Where it is (the block its feet are in).
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.mob.pos()
    }
    /// The world they're in, to change it (applied when the hook returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        self.mob.world()
    }
    /// Who clicked: `ctx.player().tell("It likes that")`.
    #[must_use]
    pub fn player(&self) -> EntityView<'_> {
        EntityView::player(self.player)
    }
    /// What they hold in their main hand, as it was at the click.
    #[must_use]
    pub const fn held(&self) -> &Held {
        &self.held
    }
    /// Takes up to `n` of what they hold, when the hook returns; how many that is. In creative mode their hand keeps them.
    pub fn take_held(&self, n: i32) -> i32 {
        let n = n.clamp(0, self.held.count() - self.taken.get());
        self.taken.set(self.taken.get() + n);
        n
    }
    pub(crate) const fn parts(&self) -> (&Arc<SteelWorld>, &'static str) {
        self.mob.parts()
    }
}

/// `.on_tick`, every so many ticks, spread by the mob's number so that a hundred don't all think at once. Called where a mob's own
/// thinking goes, after its goals: nothing of it is locked.
pub(crate) fn ticked(mob: &ModMobEntity, owner: ModRef, code: &Code) {
    let Some((every, hook)) = &code.tick else { return };
    let every = i32::try_from(*every).unwrap_or(i32::MAX).max(1);
    if mob.tick_count().wrapping_add(mob.id()).rem_euclid(every) != 0 || owner.is_off() {
        return;
    }
    let Some(world) = mob.level() else { return };
    let ctx = MobContext { view: EntityView::of(mob), world: &world, owner: owner.id() };
    let done = owner.enter_writing("on_tick (mob)", Limits::from_settings(), |live| match hook {
        Hook::Native(f) => {
            f(&ctx);
            Ok(())
        }
        Hook::Wasm(n) => super::package::call_mob_tick(live, *n, &ctx),
    });
    if let Some(((), writes)) = done {
        writes.apply(owner);
    }
}

/// `.on_use`: whether it did something with the click. The main hand's only: a player's game doesn't send the other one's for a mob
/// that's marked as used.
pub(crate) fn used(mob: &ModMobEntity, owner: ModRef, code: &Code, player: &Player, hand: InteractionHand) -> bool {
    let Some(hook) = code.used.as_ref().filter(|_| hand == InteractionHand::MainHand && !owner.is_off()) else { return false };
    let Some(world) = mob.level() else { return false };
    let stack = player.inventory.lock().get_item_in_hand(hand).clone();
    let ctx = MobUseContext {
        mob: MobContext { view: EntityView::of(mob), world: &world, owner: owner.id() },
        player,
        held: Held::in_hand(stack, player, hand),
        taken: Cell::new(0),
    };
    let done = owner.enter_writing("on_use (mob)", Limits::from_settings(), |live| match hook {
        Hook::Native(f) => Ok(f(&ctx)),
        Hook::Wasm(n) => super::package::call_mob_use(live, *n, &ctx),
    });
    let Some((did, writes)) = done else { return false };
    if ctx.taken.get() > 0 && !player.has_infinite_materials() {
        player.inventory.lock().shrink_item_in_hand(hand, ctx.taken.get());
    }
    writes.apply(owner);
    did
}
