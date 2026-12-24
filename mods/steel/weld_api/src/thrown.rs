//! Things thrown (step9l.md §9): `reg.item("ruby_dart").throws(|t| t.damage(4.0).on_hit(|ev| ..))`, `player.throw(dart)`.
//!
//! What flies is **vanilla's snowball with the mod's item in it**: every game draws a snowball as the item it carries, it's saved with it, and one of
//! a mod that's gone is a plain snowball. So there's no new kind of entity; the hooks here ask what's in the snowball.

use std::sync::Arc;

use glam::DVec3;
use steel_registry::item_stack::ItemStack;
use steel_registry::items::ItemRef;
use steel_registry::sound_event::SoundEventRef;
use steel_registry::stat::vanilla_stat_types;
use steel_registry::{RegistryExt as _, sound_events, vanilla_damage_types, vanilla_entities};
use steel_utils::Identifier;

use crate::behavior::{InteractionResult, ItemBehavior, UseItemContext};
use crate::entity::damage::DamageSource;
use crate::entity::entities::SnowballEntity;
use crate::entity::projectile::ProjectileHit;
use crate::entity::{Entity, Projectile as _, SharedEntity, ThrowableItemProjectile as _, next_entity_id};
use crate::world::World;

use super::Registrar;
use super::happenings::{self, ProjectileHitEvent};
use super::hooks::{Hook, ModRef};
use super::sounds::did_you_mean;

#[path = "throw_model.rs"]
mod words;
pub use words::ThrowSpec;

/// A snowball's gravity, which players' games reckon with by themselves.
const USUAL_GRAVITY: f64 = 0.03;
/// Faster than this, it would pass whole chunks in a few ticks.
const FASTEST: f32 = 10.0;

/// How an item is thrown: what `.throws(|t| t..)` gets.
#[derive(Default)]
#[must_use]
pub struct ThrowBuilder {
    spec: ThrowSpec,
    on_hit: Option<Hook<happenings::Handler>>,
}

impl ThrowBuilder {
    words::throw_words!();

    /// Runs after it hit something, when the tick ends: `ev.entity()` or `ev.block()`, `ev.by()`, who threw it, and
    /// `ev.projectile()`, which is gone by then, but knows where it was.
    pub fn on_hit(mut self, hook: impl Fn(&ProjectileHitEvent<'_>) + Send + Sync + 'static) -> Self {
        self.on_hit = Some(Hook::Native(Arc::new(move |h| {
            hook(&ProjectileHitEvent(h));
            super::events::Verdict::Allow
        })));
        self
    }

    /// All of it at once (packages send it so).
    pub(crate) fn package(spec: ThrowSpec, on_hit: Option<u32>) -> Self {
        Self { spec, on_hit: on_hit.map(Hook::Wasm) }
    }
}

/// A thing that's thrown.
pub(crate) struct ThrowDef {
    pub(crate) spec: ThrowSpec,
    sound: SoundEventRef,
    on_hit: Vec<happenings::Def>,
}

impl std::fmt::Debug for ThrowDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.spec)
    }
}

/// An item with `.throws(..)` is registered.
pub(crate) fn register(reg: &mut Registrar<'_>, item: ItemRef, throws: ThrowBuilder) {
    let ThrowBuilder { spec, on_hit } = throws;
    let mut wrong = Vec::new();
    if !(spec.speed > 0.0 && spec.speed <= FASTEST) {
        wrong.push(format!("speed: {} isn't one (more than 0, at most {FASTEST})", spec.speed));
    }
    if !(spec.spread.is_finite() && spec.spread >= 0.0) {
        wrong.push(format!("spread: {} isn't one (0 or more)", spec.spread));
    }
    if !(-1.0..=1.0).contains(&spec.gravity) {
        wrong.push(format!("gravity: {} isn't one (from -1 to 1)", spec.gravity));
    }
    if !(spec.damage.is_finite() && spec.damage >= 0.0) {
        wrong.push(format!("damage: {} isn't one (0 or more)", spec.damage));
    }
    let known = &reg.registry.sound_events;
    let sound = match &spec.sound {
        None => Some(&sound_events::ENTITY_SNOWBALL_THROW as SoundEventRef),
        Some(name) => name.parse::<Identifier>().ok().and_then(|id| known.by_key(&id)),
    };
    if sound.is_none() {
        let name = spec.sound.as_deref().unwrap_or_default();
        wrong.push(format!("sound: \"{name}\" is not a sound{}", did_you_mean(name, known.iter().map(|(_, e)| &e.key))));
    }
    for w in &wrong {
        reg.error(format_args!("item \"{}\": throws: {w}", item.key));
    }
    let Some(sound) = sound.filter(|_| wrong.is_empty()) else { return };
    let on_hit = on_hit.map(|hook| happenings::Def { owner: ModRef::of(reg.owner), hook, across: false }).into_iter().collect();
    reg.out.thrown.insert(item.key.clone(), ThrowDef { spec, sound, on_hit });
    reg.item_behaviors.push((reg.owner, item, Box::new(|_| Box::new(Throws))));
}

fn def(item: ItemRef) -> Option<&'static ThrowDef> {
    let all = &super::registered()?.thrown;
    if all.is_empty() { None } else { all.get(&item.key) }
}

/// Whether it's a thing that's thrown.
pub(crate) fn check(stack: &ItemStack) -> Result<&'static ThrowDef, String> {
    def(stack.item).ok_or_else(|| format!("\"{}\" isn't thrown: its mod says so with `.throws(..)`", stack.item.key))
}

/// Who hears that this has hit.
pub(crate) fn hears(item: &ItemStack) -> Option<&'static [happenings::Def]> {
    def(item.item).map(|d| d.on_hit.as_slice()).filter(|d| !d.is_empty())
}

/// What a right-click with one does.
struct Throws;

impl ItemBehavior for Throws {
    fn use_item(&self, context: &mut UseItemContext) -> InteractionResult {
        let player = context.player;
        let stack = context.inv.with_item(|item| item.clone());
        let from: SharedEntity = Arc::clone(player) as SharedEntity;
        if fly(context.world, &from, &stack, None).is_err() {
            return InteractionResult::Pass;
        }
        player.award_stat(&vanilla_stat_types::ITEM_USED, stack.item);
        let free = player.has_infinite_materials();
        context.inv.with_item(|item| item.consume_one(free));
        // The player's game doesn't know it's thrown: the server sends the arm's swing.
        InteractionResult::SuccessServer
    }
}

/// How much of its speed a snowball keeps each tick, and the longest a throw is reckoned for.
const KEEPS: f64 = 0.99;
const LONGEST: u32 = 200;

/// Which way to throw for it to come down at `to`, counted as the game moves it: gravity, then drag, then the step. What's out of reach is aimed at with
/// the throw that comes nearest.
fn aim(to: DVec3, speed: f64, gravity: f64) -> DVec3 {
    let (mut keeps, mut carried, mut falls, mut fallen) = (1.0, 0.0, 0.0, 0.0);
    let mut best = (f64::MAX, to);
    for _ in 0..LONGEST {
        keeps *= KEEPS;
        carried += keeps;
        falls = (falls + gravity) * KEEPS;
        fallen += falls;
        // The speed it takes to be there after this many ticks.
        let start = (to + DVec3::Y * fallen) / carried;
        let takes = start.length();
        if takes < best.0 {
            best = (takes, start);
        }
        if takes <= speed {
            break;
        }
    }
    best.1
}

/// Throws one of `stack` from somebody's eyes: where they look, or at another, a little higher the farther they are.
pub(crate) fn fly(world: &Arc<World>, from: &SharedEntity, stack: &ItemStack, at: Option<&SharedEntity>) -> Result<(), String> {
    let def = check(stack)?;
    let (feet, spec) = (from.position(), &def.spec);
    let start = DVec3::new(feet.x, from.get_eye_y() - 0.1, feet.z);
    let ball = SnowballEntity::new(&vanilla_entities::SNOWBALL, next_entity_id(), start, Arc::downgrade(world));
    ball.set_owner_entity(Some(from));
    ball.set_item_clamped(stack.copy_with_count(1));
    if let Some(at) = at {
        let to = DVec3::new(at.position().x, at.get_eye_y(), at.position().z) - start;
        ball.shoot(aim(to, f64::from(spec.speed), spec.gravity), spec.speed, spec.spread);
    } else {
        let (yaw, pitch) = from.rotation();
        ball.shoot_from_rotation(from.as_ref(), pitch, yaw, 0.0, spec.speed, spec.spread);
    }
    let pitch = 0.4 / rand::random_range(0.8..1.2);
    world.play_sound_at(def.sound, from.sound_source(), feet, 0.5, pitch, None);
    let ball: SharedEntity = Arc::new(ball);
    if world.try_add_entity(Arc::clone(&ball)).is_ok()
        && let Some(ball) = ball.as_projectile()
    {
        ball.apply_on_projectile_spawned(world, &mut stack.clone());
    }
    Ok(())
}

// ---- The snowball's hooks (`mod.toml`) ----

/// `head` on its `get_default_gravity`.
pub(crate) fn gravity(ball: &SnowballEntity) -> Option<f64> {
    let gravity = def(ball.get_item().item)?.spec.gravity;
    #[expect(clippy::float_cmp, reason = "the same number, or another")]
    if gravity == USUAL_GRAVITY {
        return None;
    }
    // Players' games let it fall as a snowball: they're told of its speed each tick.
    ball.mark_velocity_sync();
    Some(gravity)
}

/// `head` on its `on_hit_entity`: hurts as much as its mod says.
pub(crate) fn hits_entity(ball: &Arc<SnowballEntity>, entity: &mut &SharedEntity, _at: &mut DVec3) -> Option<()> {
    let damage = def(ball.get_item().item)?.spec.damage;
    let mut source = DamageSource::environment(&vanilla_damage_types::THROWN).with_direct_entity(Arc::<SnowballEntity>::clone(ball));
    if let Some(owner) = ball.get_owner() {
        source = source.with_causing_entity(owner);
    }
    if let Some(world) = entity.level() {
        entity.hurt(&world, &source, damage);
    }
    Some(())
}

/// `head` on its `on_hit`.
pub(crate) fn hits(ball: &Arc<SnowballEntity>, hit: &mut &ProjectileHit) -> Option<()> {
    let item = ball.get_item();
    hears(&item)?;
    happenings::landed(&(Arc::clone(ball) as SharedEntity), ball.get_owner(), item, hit);
    None
}

#[cfg(test)]
pub(crate) mod tests;
