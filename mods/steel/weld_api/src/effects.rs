//! Effects and potions a mod adds (design, step9g.md): `reg.effect("ruby_sight").beneficial().every(20, |ctx| ..)`, and
//! `reg.potion("ruby_sight").effect(sight, 3600, 1)`.
//!
//! - **Start, every and end come from one place** (`effects_tick`, at the head of `LivingEntity::tick_mob_effects`): each
//!   entity keeps a list of the mods' effects they were told about (`Told`, a field on `LivingEntityBase`), compared with
//!   those it has when something changed. So an end comes once however the effect ended (time, milk, a command, a mod),
//!   and a beacon that renews one doesn't start it again. The dead have none.
//! - **Loading isn't a start**: the list is filled without calls (`effects_loaded`, `player_effects_restored`, and
//!   `respawning` for the End's portal). Leaving isn't an end.
//! - **Attribute changes** are vanilla's, saved with the entity as `weld:<mod>/effect/<name>`. A load takes them all off and
//!   gives those of the effects there are now, so an effect that's gone or renamed leaves nothing (bug G15).
//! - `.instant` runs at once, from SteelMC's behaviour of the effect.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use steel_registry::mob_effect::{MobEffect, MobEffectAttributeModifier, MobEffectCategory, MobEffectParticle, MobEffectRef};
use steel_registry::particle_type::{ParticleTypeRef, SimpleParticleOptions};
use steel_registry::potion::{Potion, PotionEffect};
use steel_registry::sound_event::SoundEventRef;
use steel_registry::weld_names::Of;
use steel_registry::{RegistryEntry as _, RegistryExt as _, vanilla_particle_types};
use steel_utils::locks::SyncMutex;
use steel_utils::{DowncastType as _, Identifier, RgbColor};

use crate::behavior::MobEffectBehaviorRegistry;
use crate::entity::mob_effect::{InstantaneousMobEffect, MobEffectBehavior};
use crate::entity::{LivingEntity, LivingEntityBase, SharedEntity};
use crate::player::Player;
use crate::world::World as SteelWorld;

use super::attributes::Change;
use super::entities::{Ask, ask};
use super::events_ii::EntityView;
use super::hooks::{Hook, Limits, ModRef, Pos, World};
use super::sounds::did_you_mean;
use super::{Registered, Registrar};

#[path = "effect.rs"]
mod words;
pub use words::{EffectKind, EffectSpec, ModEffect, ModPotion, PotionSpec};

/// An effect's hook.
pub type EffectHook = dyn Fn(&EffectContext<'_>) + Send + Sync;
type Stored = Hook<Arc<EffectHook>>;

/// The most ticks between two `.every` calls (an hour).
const MAX_EVERY: u32 = 72_000;
/// The colour of an effect without one.
const NO_COLOR: u32 = 0xFF_FF_FF;
/// Vanilla's effects that work at once.
const INSTANT: [&str; 3] = ["minecraft:instant_health", "minecraft:instant_damage", "minecraft:saturation"];

/// Whether a vanilla effect works at once instead of lasting.
pub(crate) fn works_at_once(key: &Identifier) -> bool {
    INSTANT.contains(&key.to_string().as_str())
}

/// A mod's effect.
pub struct EffectDef {
    pub id: Identifier,
    pub name: String,
    pub kind: EffectKind,
    pub color: u32,
    /// Attribute, the change's name, how, how much per level.
    pub changes: Vec<(Identifier, Identifier, Change, f64)>,
    owner: ModRef,
    every: Option<(u32, Stored)>,
    on_start: Option<Stored>,
    on_end: Option<Stored>,
    instant: Option<Stored>,
}

impl std::fmt::Debug for EffectDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "effect {}", self.id)
    }
}

impl EffectDef {
    /// Whether an entity that has it has to be watched.
    const fn watched(&self) -> bool {
        self.every.is_some() || self.on_start.is_some() || self.on_end.is_some()
    }
    pub(crate) const fn is_instant(&self) -> bool {
        self.instant.is_some()
    }
}

/// A mod's potion.
#[derive(Debug, PartialEq)]
pub struct PotionDef {
    pub id: Identifier,
    /// The end of its text keys, `<mod>.<name>`: the game's have no room for a mod.
    pub called: &'static str,
    pub name: String,
    /// Effect, ticks, level from 1.
    pub effects: Vec<(Identifier, i32, u32)>,
}

// ---- Registering ----

/// An effect being added (`Registrar::effect`).
#[must_use = "finish the effect with .register()"]
pub struct EffectBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    id: String,
    spec: EffectSpec,
    every: Option<(u32, Stored)>,
    on_start: Option<Stored>,
    on_end: Option<Stored>,
    instant: Option<Stored>,
}

/// A package's hooks of an effect, by number.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WasmHooks {
    pub every: Option<(u32, u32)>,
    pub on_start: Option<u32>,
    pub on_end: Option<u32>,
    pub instant: Option<u32>,
}

impl<'r, 'a> EffectBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, id: name.to_owned(), spec: EffectSpec::default(), every: None, on_start: None, on_end: None, instant: None }
    }

    words::effect_words!();

    /// Runs every `ticks` ticks while someone has it (20 are a second), the first time that long after it started or was
    /// loaded.
    pub fn every(mut self, ticks: u32, hook: impl Fn(&EffectContext<'_>) + Send + Sync + 'static) -> Self {
        self.every = Some((ticks, Hook::Native(Arc::new(hook))));
        self
    }
    /// Runs when someone gets it, not when it's given again while they have it.
    pub fn on_start(mut self, hook: impl Fn(&EffectContext<'_>) + Send + Sync + 'static) -> Self {
        self.on_start = Some(Hook::Native(Arc::new(hook)));
        self
    }
    /// Runs once when it's over, however it ended: its time, milk, a command, a mod, or their death. Not when they leave.
    pub fn on_end(mut self, hook: impl Fn(&EffectContext<'_>) + Send + Sync + 'static) -> Self {
        self.on_end = Some(Hook::Native(Arc::new(hook)));
        self
    }
    /// Makes it one that works at once, as instant health: this runs when it's given, and it doesn't last.
    pub fn instant(mut self, hook: impl Fn(&EffectContext<'_>) + Send + Sync + 'static) -> Self {
        self.instant = Some(Hook::Native(Arc::new(hook)));
        self
    }

    /// All of it at once (packages send it so).
    pub(crate) fn package(mut self, spec: EffectSpec, hooks: WasmHooks) -> Self {
        self.spec = spec;
        self.every = hooks.every.map(|(ticks, n)| (ticks, Hook::Wasm(n)));
        self.on_start = hooks.on_start.map(Hook::Wasm);
        self.on_end = hooks.on_end.map(Hook::Wasm);
        self.instant = hooks.instant.map(Hook::Wasm);
        self
    }

    /// Adds the effect, `<mod id>:<name>`. Its picture is `textures/mob_effect/<name>.png` in the mod's assets.
    pub fn register(self) -> ModEffect {
        let Self { reg, id: name, spec, every, on_start, on_end, instant } = self;
        let Some(id) = reg.own_key(&name) else { return ModEffect("") };
        let handle = ModEffect(Box::leak(id.to_string().into_boxed_str()));
        if reg.registry.mob_effects.by_key(&id).is_some() {
            reg.error(format_args!("effect \"{id}\" is registered twice"));
            return handle;
        }
        let mut errors = Vec::new();
        if every.as_ref().is_some_and(|(ticks, _)| !(1..=MAX_EVERY).contains(ticks)) {
            errors.push(format!("every: its ticks must be 1 to {MAX_EVERY}"));
        }
        if instant.is_some() && (every.is_some() || on_start.is_some() || on_end.is_some() || !spec.changes.is_empty()) {
            errors.push("one that is `.instant` doesn't last, so it has no other hooks and no `.changes`".to_owned());
        }
        let look_up = |r: Result<_, String>, errors: &mut Vec<String>| r.map_err(|e| errors.push(e)).ok();
        let particle = spec.particle.as_deref().and_then(|p| look_up(particle(reg, p), &mut errors));
        let sound = spec.sound.as_deref().and_then(|s| sound(reg, s).map_err(|e| errors.push(e)).ok());
        let mut changes = Vec::new();
        let mut modifiers = Vec::new();
        for (n, (attribute, how, amount)) in spec.changes.iter().enumerate() {
            let known = &reg.registry.attributes;
            let Some(found) = attribute.parse::<Identifier>().ok().and_then(|k| known.by_key(&k)) else {
                errors.push(missing("changes", attribute, "an attribute", known.iter().map(|(_, a)| &a.key)));
                continue;
            };
            if !amount.is_finite() {
                errors.push(format!("changes: the amount for \"{attribute}\" isn't a number"));
                continue;
            }
            let own = super::attributes::effect_change_id(&id, n);
            changes.push((found.key.clone(), own.clone(), *how, *amount));
            modifiers.push(MobEffectAttributeModifier { attribute: found, id: own, amount: *amount, operation: how.operation() });
        }
        if !errors.is_empty() {
            for e in errors {
                reg.error(format_args!("effect \"{id}\": {e}"));
            }
            return handle;
        }
        // It's sent to everyone near: a modded one would disconnect a player without Weld Client.
        let everyone_knows = super::companion::settings().require_companion;
        let particle = particle.filter(|p| everyone_knows || p.key.namespace == Identifier::VANILLA_NAMESPACE);
        let color = spec.color.unwrap_or(NO_COLOR) & 0xFF_FF_FF;
        reg.registry.mob_effects.register(Box::leak(Box::new(MobEffect {
            key: id.clone(),
            category: match spec.kind {
                EffectKind::Beneficial => MobEffectCategory::Beneficial,
                EffectKind::Harmful => MobEffectCategory::Harmful,
                EffectKind::Neutral => MobEffectCategory::Neutral,
            },
            color: rgb(color),
            particle: particle.map_or(
                MobEffectParticle::EffectColor { particle_type: &vanilla_particle_types::ENTITY_EFFECT, regular_alpha: 255, ambient_alpha: 38 },
                MobEffectParticle::Simple,
            ),
            attribute_modifiers: Box::leak(modifiers.into_boxed_slice()),
            sound_on_added: sound,
        })));
        reg.out.entries.push((Of::Effect, id.clone()));
        let name = spec.name.unwrap_or_else(|| super::title_case(&name));
        let owner = ModRef::of(reg.owner);
        reg.out.effects.push(Arc::new(EffectDef { id, name, kind: spec.kind, color, changes, owner, every, on_start, on_end, instant }));
        handle
    }
}

#[expect(clippy::cast_possible_wrap, reason = "a colour of 24 bits")]
const fn rgb(color: u32) -> RgbColor {
    RgbColor::new(color as i32)
}

/// What to say about a name that isn't registered yet.
fn missing<'k>(word: &str, name: &str, what: &str, known: impl Iterator<Item = &'k Identifier>) -> String {
    format!("{word}: \"{name}\" is not {what} yet{} (another mod's is there when that mod loads first: `after` in mod.toml)", did_you_mean(name, known))
}

fn particle(reg: &Registrar<'_>, name: &str) -> Result<ParticleTypeRef, String> {
    let known = &reg.registry.particle_types;
    let found = name.parse::<Identifier>().ok().and_then(|k| known.by_key(&k));
    let found = found.ok_or_else(|| missing("particle", name, "a particle", known.iter().map(|(_, p)| &p.key)))?;
    if found.expected_type_key != SimpleParticleOptions::TYPE_KEY {
        return Err(format!("particle: \"{name}\" takes something with it, which an effect can't give"));
    }
    Ok(found)
}

fn sound(reg: &Registrar<'_>, name: &str) -> Result<SoundEventRef, String> {
    let known = &reg.registry.sound_events;
    let found = name.parse::<Identifier>().ok().and_then(|k| known.by_key(&k));
    found.ok_or_else(|| missing("sound", name, "a sound", known.iter().map(|(_, s)| &s.key)))
}

/// A potion being added (`Registrar::potion`).
#[must_use = "finish the potion with .register()"]
pub struct PotionBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    id: String,
    spec: PotionSpec,
}

impl<'r, 'a> PotionBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, id: name.to_owned(), spec: PotionSpec::default() }
    }

    words::potion_words!();

    /// All of it at once (packages send it so).
    pub(crate) fn spec(mut self, spec: PotionSpec) -> Self {
        self.spec = spec;
        self
    }

    /// Adds the potion, `<mod id>:<name>`: a bottle, a splash and a lingering one, and an arrow, each with its text.
    pub fn register(self) -> ModPotion {
        let Self { reg, id: name, spec } = self;
        let Some(id) = reg.own_key(&name) else { return ModPotion("") };
        let handle = ModPotion(Box::leak(id.to_string().into_boxed_str()));
        if reg.registry.potions.by_key(&id).is_some() {
            reg.error(format_args!("potion \"{id}\" is registered twice"));
            return handle;
        }
        let mut errors = Vec::new();
        if spec.effects.is_empty() {
            errors.push("it does nothing; say what it gives with .effect(effect, ticks, level)".to_owned());
        }
        let mut effects = Vec::new();
        let mut gives = Vec::new();
        for (effect, ticks, level) in &spec.effects {
            let known = &reg.registry.mob_effects;
            let Some(found) = effect.parse::<Identifier>().ok().and_then(|k| known.by_key(&k)) else {
                errors.push(missing("effect", effect, "an effect", known.iter().map(|(_, e)| &e.key)));
                continue;
            };
            let at_once = works_at_once(&found.key) || reg.out.effects.iter().any(|e| e.id == found.key && e.is_instant());
            let ticks = if at_once { 1 } else { *ticks };
            if !(1..=256).contains(level) || !(ticks == -1 || ticks > 0) {
                errors.push(format!("effect: \"{effect}\" needs ticks above 0 (or -1 for good) and a level of 1 to 256"));
                continue;
            }
            let amplifier = i32::try_from(level - 1).unwrap_or(0);
            effects.push((found.key.clone(), ticks, *level));
            gives.push(PotionEffect { effect: found, duration: ticks, amplifier });
        }
        if !errors.is_empty() {
            for e in errors {
                reg.error(format_args!("potion \"{id}\": {e}"));
            }
            return handle;
        }
        let called: &'static str = Box::leak(format!("{}.{}", id.namespace, id.path.replace('/', ".")).into_boxed_str());
        reg.registry.potions.register(Box::leak(Box::new(Potion::new(id.clone(), called, Box::leak(gives.into_boxed_slice())))));
        reg.out.entries.push((Of::Potion, id.clone()));
        let name = spec.name.unwrap_or_else(|| super::title_case(&name));
        reg.out.potions.push(PotionDef { id, called, name, effects });
        handle
    }
}

// ---- What the hooks get ----

/// What an effect's hooks get.
pub struct EffectContext<'a> {
    view: EntityView<'a>,
    world: &'a Arc<SteelWorld>,
    owner: &'static str,
    effect: &'a Identifier,
    level: u32,
    ticks: i32,
}

impl EffectContext<'_> {
    /// Who has it, to read and change: `ctx.entity().hurt("minecraft:magic", 1.0)`.
    #[must_use]
    pub fn entity(&self) -> EntityView<'_> {
        self.view.clone()
    }
    /// Where they are (the block their feet are in).
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.view.pos()
    }
    /// Its level now, from 1; in `.on_end` the last one.
    #[must_use]
    pub const fn level(&self) -> u32 {
        self.level
    }
    /// The ticks it still lasts; below 0: for good. 0 in `.on_end` and `.instant`.
    #[must_use]
    pub const fn ticks_left(&self) -> i32 {
        self.ticks
    }
    /// Ends it, when the hook returns; `.on_end` comes with the entity's next tick.
    pub fn end(&self) {
        ask(self.view.entity(), Ask::EndEffect(self.effect.to_string()));
    }
    /// The world they're in, to change it (applied when the hook returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
    /// The world, the mod and the effect, for a package's copy of this.
    pub(crate) const fn parts(&self) -> (&Arc<SteelWorld>, &'static str, &Identifier) {
        (self.world, self.owner, self.effect)
    }
}

/// Runs one of an effect's hooks. No lock is held here (bug G4).
fn run(def: &EffectDef, hook: &Stored, name: &str, entity: &dyn LivingEntity, level: u32, ticks: i32) {
    if def.owner.is_off() {
        return;
    }
    let Some(world) = entity.level() else { return };
    // A player's hands without waiting for their inventory: a drink may hold it.
    let view = entity.as_player().map_or_else(|| EntityView::of(entity), EntityView::player);
    let ctx = EffectContext { view, world: &world, owner: def.owner.id(), effect: &def.id, level, ticks };
    let done = def.owner.enter_writing(name, Limits::from_settings(), |live| match hook {
        Hook::Native(f) => {
            f(&ctx);
            Ok(())
        }
        Hook::Wasm(n) => super::package::call_effect(live, *n, &ctx),
    });
    if let Some(((), writes)) = done {
        writes.apply(def.owner);
    }
}

// ---- Following them ----

/// An effect an entity's mods were told about.
#[derive(Debug, Clone, Copy)]
struct Entry {
    /// The mods' effect, by its place in `Registered::effects`.
    at: usize,
    level: u32,
    /// Ticks since it started, or was loaded.
    ticks: u32,
}

/// What an entity's mods were told about its effects: a field on `LivingEntityBase`. An entity without modded effects
/// costs two reads of a flag a tick.
#[derive(Debug, Default)]
pub struct Told {
    /// An effect came, went or changed since the last look.
    changed: AtomicBool,
    /// The list isn't empty.
    some: AtomicBool,
    /// Filled by a load, and not looked at since.
    loaded: AtomicBool,
    list: SyncMutex<Vec<Entry>>,
}

impl Told {
    fn put(&self, list: Vec<Entry>, loaded: bool) {
        self.some.store(!list.is_empty(), Ordering::Relaxed);
        self.loaded.store(loaded, Ordering::Relaxed);
        *self.list.lock() = list;
    }
}

/// The mods' effects, and the number of the first.
fn defs() -> Option<(&'static [Arc<EffectDef>], usize)> {
    super::registered().filter(|r| !r.effects.is_empty()).map(|r| (r.effects.as_slice(), r.vanilla_effects))
}

/// The mods' effects with hooks an entity has now, by place, with their level.
fn watched(base: &LivingEntityBase) -> Vec<(usize, u32)> {
    let Some((defs, first)) = defs() else { return Vec::new() };
    let mut has: Vec<(usize, u32)> = base
        .active_mob_effects()
        .iter()
        .filter_map(|e| {
            let at = e.effect().id().checked_sub(first)?;
            defs.get(at)?.watched().then(|| (at, level(e.amplifier())))
        })
        .collect();
    has.sort_unstable();
    has
}

fn level(amplifier: i32) -> u32 {
    amplifier.max(0).cast_unsigned() + 1
}

/// Which hook a look at an entity's effects calls.
enum Call {
    End,
    Start,
    Every,
}

/// Compares what the mods were told with what the entity has: the calls to make, in order.
fn look(told: &Told, defs: &[Arc<EffectDef>], now: Option<&[(usize, u32)]>, dead: bool) -> Vec<(usize, u32, Call)> {
    let mut calls = Vec::new();
    let mut list = told.list.lock();
    let loaded = told.loaded.swap(false, Ordering::Relaxed);
    if dead {
        // Someone who comes back dead was told before they left.
        if loaded {
            list.clear();
        }
        calls.extend(list.drain(..).map(|t| (t.at, t.level, Call::End)));
    }
    if let Some(now) = now.filter(|_| !dead) {
        list.retain_mut(|t| match now.iter().find(|(at, _)| *at == t.at) {
            Some((_, level)) => {
                t.level = *level;
                true
            }
            None => {
                calls.push((t.at, t.level, Call::End));
                false
            }
        });
    }
    for t in list.iter_mut() {
        t.ticks = t.ticks.wrapping_add(1);
        if defs[t.at].every.as_ref().is_some_and(|(every, _)| t.ticks.is_multiple_of(*every)) {
            calls.push((t.at, t.level, Call::Every));
        }
    }
    if let Some(now) = now.filter(|_| !dead) {
        for &(at, level) in now {
            if !list.iter().any(|t| t.at == at) {
                list.push(Entry { at, level, ticks: 0 });
                calls.push((at, level, Call::Start));
            }
        }
    }
    told.some.store(!list.is_empty(), Ordering::Relaxed);
    calls
}

/// Makes the calls. An earlier one may have ended a later one's effect, or its entity.
fn call(entity: &dyn LivingEntity, defs: &[Arc<EffectDef>], first: usize, calls: Vec<(usize, u32, Call)>) {
    for (at, level, what) in calls {
        let def = &defs[at];
        let left = || {
            let effect = steel_registry::REGISTRY.mob_effects.by_id(first + at)?;
            entity.mob_effect(effect).map(|e| e.duration())
        };
        match what {
            Call::End => {
                if let Some(hook) = &def.on_end {
                    run(def, hook, "on_end", entity, level, 0);
                }
            }
            Call::Start => {
                if let Some(hook) = &def.on_start {
                    run(def, hook, "on_start", entity, level, left().unwrap_or(0));
                }
            }
            Call::Every => {
                if let Some((_, hook)) = &def.every
                    && !entity.is_dead_or_dying()
                    && let Some(left) = left()
                {
                    run(def, hook, "every", entity, level, left);
                }
            }
        }
    }
}

/// Hook (`head` on `LivingEntity::tick_mob_effects`, for players and mobs, with no lock held).
pub fn effects_tick<E: LivingEntity + ?Sized>(entity: &E) -> Option<()> {
    let base = entity.living_base();
    let told = &base.weld_told;
    let changed = told.changed.swap(false, Ordering::Relaxed);
    if !changed && !told.some.load(Ordering::Relaxed) {
        return None;
    }
    let (defs, first) = defs()?;
    let dead = entity.is_dead_or_dying();
    if dead {
        // If they're brought back, what they still have starts again.
        told.changed.store(true, Ordering::Relaxed);
    }
    let now = (changed && !dead).then(|| watched(base));
    let calls = look(told, defs, now.as_deref(), dead);
    if !calls.is_empty() {
        call(entity.as_living_entity()?, defs, first, calls);
    }
    None
}

/// Hook (`head` on `LivingEntityBase::mark_effects_dirty`): SteelMC clears its own flag when it sends them.
pub fn effects_changed(base: &LivingEntityBase) -> Option<()> {
    base.weld_told.changed.store(true, Ordering::Relaxed);
    None
}

/// Fills the list with what the entity has, without a call.
fn settle(base: &LivingEntityBase) {
    let list = watched(base).into_iter().map(|(at, level)| Entry { at, level, ticks: 0 }).collect();
    base.weld_told.put(list, true);
}

/// Hook (`tail` on `LivingEntityBase::load_mob_effects`): not a start; and the effects' attribute changes are those of
/// the effects there are now (bug G15).
pub fn effects_loaded(base: &LivingEntityBase, _result: &mut ()) {
    super::attributes::take_off_effects(&mut base.attributes().lock());
    if let Some((_, first)) = defs() {
        for effect in base.active_mob_effects().iter().filter(|e| e.effect().id() >= first) {
            base.add_effect_attribute_modifiers(effect);
        }
    }
    settle(base);
}

/// Hook (`tail` on `LivingEntityBase::restore_player_mob_effects`): the same for a player, whose attribute changes
/// SteelMC gives back itself.
pub fn player_effects_restored(base: &LivingEntityBase, _result: &mut ()) {
    settle(base);
}

/// Hook (`head` on `Player::restore_respawn_state_from`): through the End's portal the effects go on; after a death that
/// no tick has seen yet, they end first.
pub fn respawning(new: &Player, old: &mut &Player, restore_all: &mut bool, _inventory: &mut bool, _spawn: &mut bool) -> Option<()> {
    let (old_told, new_told) = (&old.living_base().weld_told, &new.living_base().weld_told);
    let list = std::mem::take(&mut *old_told.list.lock());
    if *restore_all {
        new_told.put(list, false);
        return None;
    }
    if !old_told.loaded.load(Ordering::Relaxed)
        && let Some((defs, first)) = defs()
    {
        call(*old, defs, first, list.into_iter().map(|t| (t.at, t.level, Call::End)).collect());
    }
    None
}

// ---- At once ----

/// An `.instant` effect's behaviour.
struct Instant(Arc<EffectDef>);

impl MobEffectBehavior for Instant {
    fn as_instantaneous(&self) -> Option<&dyn InstantaneousMobEffect> {
        Some(self)
    }
    fn apply_effect_tick(&self, _world: &SteelWorld, user: &dyn LivingEntity, amplifier: i32) -> bool {
        if let Some(hook) = &self.0.instant {
            run(&self.0, hook, "instant", user, level(amplifier), 0);
        }
        true
    }
}

impl InstantaneousMobEffect for Instant {
    fn apply_instantaneous(
        &self,
        world: &SteelWorld,
        user: &dyn LivingEntity,
        amplifier: i32,
        _direct: Option<&SharedEntity>,
        _causing: Option<&SharedEntity>,
        _scale: f64,
    ) {
        // Its sound: SteelMC plays it only for one that was added to the entity.
        if let Some(effect) = steel_registry::REGISTRY.mob_effects.by_key(&self.0.id) {
            self.on_effect_added(user, effect, amplifier);
        }
        self.apply_effect_tick(world, user, amplifier);
    }
}

/// Hook (`tail` on `MobEffectBehaviorRegistry::new`): the mods' effects that work at once.
pub fn effect_behaviors(behaviors: &mut MobEffectBehaviorRegistry) {
    let Some(registered) = super::registered() else { return };
    for def in registered.effects.iter().filter(|e| e.is_instant()) {
        if let Some(effect) = steel_registry::REGISTRY.mob_effects.by_key(&def.id) {
            behaviors.set_behavior(effect, Box::new(Instant(Arc::clone(def))));
        }
    }
}

/// Gives an entity an effect as a mod asked (`entities::apply`): one that works at once does, once.
pub(crate) fn give(world: &SteelWorld, living: &dyn LivingEntity, effect: MobEffectRef, ticks: i32, amplifier: i32) {
    match crate::behavior::MOB_EFFECT_BEHAVIORS.get_behavior(effect).as_instantaneous() {
        Some(at_once) => at_once.apply_instantaneous(world, living, amplifier, None, None, 1.0),
        None => {
            living.add_mob_effect(crate::entity::MobEffectInstance::with_duration(effect, ticks.max(-1), amplifier));
        }
    }
}

/// For a package's test: its instant hook, whose effect isn't in the server's registry.
#[cfg(test)]
pub(super) fn run_instant(def: &EffectDef, entity: &dyn LivingEntity, level: u32) {
    run(def, def.instant.as_ref().unwrap(), "instant", entity, level, 0);
}

// ---- For Weld Client ----

fn text_key(id: &Identifier) -> String {
    format!("effect.{}.{}", id.namespace, id.path.replace('/', "."))
}

/// A potion's four texts.
fn potion_texts(potion: &PotionDef) -> [(String, String); 4] {
    [("potion", "Potion"), ("splash_potion", "Splash Potion"), ("lingering_potion", "Lingering Potion"), ("tipped_arrow", "Arrow")]
        .map(|(item, what)| (format!("item.minecraft.{item}.effect.{}", potion.called), format!("{what} of {}", potion.name)))
}

/// The names of the mods' effects and potions, in the bundle's language files; a mod's own text wins.
pub(crate) fn add_files(registered: &Registered, files: &mut BTreeMap<String, Vec<u8>>) {
    let mut texts: BTreeMap<&str, Vec<(String, String)>> = BTreeMap::new();
    for e in &registered.effects {
        texts.entry(&e.id.namespace).or_default().push((text_key(&e.id), e.name.clone()));
    }
    for p in &registered.potions {
        texts.entry(&p.id.namespace).or_default().extend(potion_texts(p));
    }
    for (owner, list) in texts {
        super::sounds::add_texts(files, owner, list);
    }
}

fn icon(id: &Identifier) -> String {
    format!("assets/{}/textures/mob_effect/{}.png", id.namespace, id.path)
}

/// Effects without a picture: players see the missing-texture square.
pub fn warnings(registered: &Registered, assets: &[(&str, &[u8])]) -> Vec<String> {
    let without = registered.effects.iter().filter(|e| !e.is_instant()).map(|e| (&e.id, icon(&e.id))).filter(|(_, path)| !assets.iter().any(|(a, _)| a == path));
    without.map(|(id, path)| format!("effect \"{id}\" has no picture: put one (18 by 18) at {path}")).collect()
}

/// The bundle's part (format 15): the mods' effects and potions, by number after vanilla's.
pub(crate) fn json(registered: &Registered) -> String {
    use serde_json::json;
    let mut out = String::new();
    if !registered.effects.is_empty() {
        let effects: Vec<_> = registered
            .effects
            .iter()
            .map(|e| {
                let kind = match e.kind {
                    EffectKind::Beneficial => "beneficial",
                    EffectKind::Harmful => "harmful",
                    EffectKind::Neutral => "neutral",
                };
                let changes: Vec<_> = e
                    .changes
                    .iter()
                    .map(|(attribute, id, how, amount)| json!({ "attribute": attribute.to_string(), "id": id.to_string(), "how": how.operation().name(), "amount": amount }))
                    .collect();
                json!({ "id": e.id.to_string(), "kind": kind, "color": e.color, "instant": e.is_instant(), "changes": changes })
            })
            .collect();
        out += &format!("  \"vanilla_effects\": {},\n  \"effects\": {},\n", registered.vanilla_effects, json!(effects));
    }
    if !registered.potions.is_empty() {
        let potions: Vec<_> = registered
            .potions
            .iter()
            .map(|p| {
                let effects: Vec<_> = p.effects.iter().map(|(e, ticks, level)| json!({ "effect": e.to_string(), "ticks": ticks, "level": level })).collect();
                json!({ "id": p.id.to_string(), "name": p.called, "effects": effects })
            })
            .collect();
        out += &format!("  \"vanilla_potions\": {},\n  \"potions\": {},\n", registered.vanilla_potions, json!(potions));
    }
    out
}
