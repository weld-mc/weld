//! What things worn in extra slots do (step9k.md §3 to §5): attribute changes, effects, the mods' hooks, and putting them on and taking
//! them off outside the screen.
//!
//! - **Everything happens at the player's tick** ([`tick`]): when someone may have changed an item (`WornStore::touched`), what's worn is compared
//!   with what the entity has been given ([`Applied`], a field on `LivingEntityBase`), and the difference is made. So whoever put a thing
//!   on or took it off, the same follows, once; and a change a hook makes is seen at the next tick (bug K13).
//! - **A join, a respawn and the return from the End aren't putting on** ([`put_on_quietly`]): the attributes are there before the health is set
//!   (bug K4), and no hook runs.
//! - **Attribute changes** aren't saved: they're named `weld:<mod>/worn/<item>/<slot>/<which>.<n>`, and are those of what's worn now (bug K3).
//! - **Effects** last 15 seconds and are renewed (bug K5), so nothing endless is ever saved.
//! - **Locks**: the player's items and what they wear are always locked together, in the game's order; no hook runs under either, nor under
//!   the lock of `Applied`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use steel_registry::attribute::AttributeRef;
use steel_registry::enchantment_effect::EnchantmentEffectComponent;
use steel_registry::item_stack::ItemStack;
use steel_registry::items::ItemRef;
use steel_registry::mob_effect::MobEffectRef;
use steel_registry::stat::vanilla_stat_types;
use steel_registry::{RegistryExt as _, sound_events, vanilla_mob_effects};
use steel_utils::locks::SyncMutex;
use steel_utils::types::{GameType, InteractionHand};
use steel_utils::Identifier;

use crate::behavior::InteractionResult;
use crate::entity::attribute::{AttributeModifier, AttributeModifierOperation};
use crate::entity::{Entity as _, LivingEntity as _, MobEffectInstance};
use crate::inventory::container::Container as _;
use crate::inventory::equipment::EquipmentSlot;
use crate::inventory::lock::{ContainerLockGuard, ContainerRef};
use crate::player::Player;
use crate::player::player_inventory::{PlayerInventory, Prediction};
use crate::world::World as SteelWorld;

use super::Registrar;
use super::attributes::Change;
use super::events_ii::EntityView;
use super::hooks::{Held, Hook, Limits, ModRef, Pos, World};
use super::sounds::did_you_mean;
use super::values::same;
use super::worn::{Slots, WornContainer, WornStore, slots, store};

#[path = "worn_model.rs"]
mod words;
pub use words::{BodyPart, WornSpec};
pub(crate) use words::Drawn;

/// A hook of something worn.
pub type WornHook = dyn Fn(&WornContext<'_>) + Send + Sync;
/// Whether someone may put it on.
pub type CanWearHook = dyn Fn(&WornContext<'_>) -> bool + Send + Sync;
type Stored = Hook<Arc<WornHook>>;

/// The most ticks between two `.on_tick` calls (an hour).
const MAX_EVERY: u32 = 72_000;
/// How long a worn thing's effect is given for, and with how much left it's given again.
const LASTS: i32 = 300;
const RENEW: i32 = 220;
/// How often the effects are looked at.
const LOOK: u32 = 20;

// ---- Registering ----

/// How an item is worn: what `.extra_slot("ring", |w| w..)` gets.
#[derive(Default)]
#[must_use]
pub struct WornBuilder {
    spec: WornSpec,
    hooks: Hooks,
}

#[derive(Default)]
struct Hooks {
    every: Option<(u32, Stored)>,
    put_on: Option<Stored>,
    taken_off: Option<Stored>,
    can_wear: Option<Hook<Arc<CanWearHook>>>,
}

/// A package's hooks of something worn, by number.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct WasmHooks {
    pub every: Option<(u32, u32)>,
    pub put_on: Option<u32>,
    pub taken_off: Option<u32>,
    pub can_wear: Option<u32>,
}

impl WornBuilder {
    words::worn_words!();

    /// Runs every `ticks` ticks while it's worn (20 are a second), the first time that long after it was put on, or its player joined.
    pub fn on_tick(mut self, ticks: u32, hook: impl Fn(&WornContext<'_>) + Send + Sync + 'static) -> Self {
        self.hooks.every = Some((ticks, Hook::Native(Arc::new(hook))));
        self
    }
    /// Runs when someone puts it on, at their next tick. Not when they join or respawn with it on.
    pub fn on_put_on(mut self, hook: impl Fn(&WornContext<'_>) + Send + Sync + 'static) -> Self {
        self.hooks.put_on = Some(Hook::Native(Arc::new(hook)));
        self
    }
    /// Runs when it comes off, at their next tick, or drops at their death. Not when they leave. The item is only to look at.
    pub fn on_taken_off(mut self, hook: impl Fn(&WornContext<'_>) + Send + Sync + 'static) -> Self {
        self.hooks.taken_off = Some(Hook::Native(Arc::new(hook)));
        self
    }
    /// Whether someone may put it on, asked each time, on the server. It changes nothing.
    pub fn can_wear(mut self, hook: impl Fn(&WornContext<'_>) -> bool + Send + Sync + 'static) -> Self {
        self.hooks.can_wear = Some(Hook::Native(Arc::new(hook)));
        self
    }

    /// All of it at once (packages send it so).
    pub(crate) fn package(spec: WornSpec, hooks: WasmHooks) -> Self {
        let hooks = Hooks {
            every: hooks.every.map(|(ticks, n)| (ticks, Hook::Wasm(n))),
            put_on: hooks.put_on.map(Hook::Wasm),
            taken_off: hooks.taken_off.map(Hook::Wasm),
            can_wear: hooks.can_wear.map(Hook::Wasm),
        };
        Self { spec, hooks }
    }
}

/// How an item is worn in a slot, its names looked up.
pub(crate) struct WornDef {
    pub(crate) item: Identifier,
    owner: ModRef,
    pub(crate) spec: WornSpec,
    hooks: Hooks,
    pub(crate) modifiers: Vec<(AttributeRef, AttributeModifierOperation, f64)>,
    /// With the game's level, from 0.
    pub(crate) effects: Vec<(MobEffectRef, i32)>,
    /// What it's drawn as, folded or spread as an elytra.
    pub(crate) wings: Option<Identifier>,
}

impl std::fmt::Debug for WornDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.spec)
    }
}

/// Every mod has registered: looks the names up. Mistakes are errors of the mod's (`reg.owner`).
pub(crate) fn resolve(reg: &mut Registrar<'_>, item: ItemRef, slot: &str, worn: WornBuilder) -> WornDef {
    let WornBuilder { spec, hooks } = worn;
    let mut errors = Vec::new();
    if hooks.every.as_ref().is_some_and(|(ticks, _)| !(1..=MAX_EVERY).contains(ticks)) {
        errors.push(format!("on_tick: its ticks must be 1 to {MAX_EVERY}"));
    }
    let mut modifiers = Vec::new();
    for (name, how, amount) in &spec.modifiers {
        let known = &reg.registry.attributes;
        match name.parse::<Identifier>().ok().and_then(|k| known.by_key(&k)) {
            Some(_) if !amount.is_finite() => errors.push(format!("modifier: its amount for \"{name}\" isn't a number")),
            Some(found) => modifiers.push((found, how.operation(), *amount)),
            None => errors.push(format!("modifier: \"{name}\" is not an attribute{}", did_you_mean(name, known.iter().map(|(_, a)| &a.key)))),
        }
    }
    let mut effects: Vec<(MobEffectRef, i32)> = Vec::new();
    for (name, level) in &spec.effects {
        let known = &reg.registry.mob_effects;
        let Some(found) = name.parse::<Identifier>().ok().and_then(|k| known.by_key(&k)) else {
            errors.push(format!("effect: \"{name}\" is not an effect{}", did_you_mean(name, known.iter().map(|(_, e)| &e.key))));
            continue;
        };
        if super::effects::works_at_once(&found.key) || reg.out.effects.iter().any(|e| e.id == found.key && e.is_instant()) {
            errors.push(format!("effect: \"{name}\" works at once, so it can't last while something is worn (`.on_tick` can give it)"));
        } else if !(1..=256).contains(level) {
            errors.push(format!("effect: \"{name}\" needs a level of 1 to 256"));
        } else {
            effects.push((found, i32::try_from(level - 1).unwrap_or(0)));
        }
    }
    if spec.drawn.iter().any(|d| !d.fits()) {
        errors.push("drawn_on: a place is at most 4 blocks from its joint, and a scale more than 0 and at most 4; `.drawn_scale` and `.drawn_turned` come after a `.drawn_on`".to_owned());
    }
    let wings = spec.wings.as_ref().and_then(|name| {
        let full = if name.contains(':') { name.clone() } else { format!("{}:{name}", reg.owner) };
        let id = full.parse().ok();
        if id.is_none() {
            errors.push(format!("drawn_as_wings: \"{name}\" isn't a picture's name, as \"ruby_wings\""));
        }
        id
    });
    for e in errors {
        reg.error(format_args!("item \"{}\": extra_slot(\"{slot}\"): {e}", item.key));
    }
    WornDef { item: item.key.clone(), owner: ModRef::of(reg.owner), spec, hooks, modifiers, effects, wings }
}

impl Registrar<'_> {
    /// Something was put on or taken off an extra slot, any mod's: `ctx.is_on()` says which. Not at a join or a respawn.
    pub fn on_worn_changed(&mut self, handler: impl Fn(&WornContext<'_>) + Send + Sync + 'static) {
        self.events.worn_changed.push((ModRef::of(self.owner), Hook::Native(Arc::new(handler))));
    }
}

// ---- What the hooks get ----

/// What the hooks of something worn get.
pub struct WornContext<'a> {
    player: &'a Player,
    view: EntityView<'a>,
    world: &'a Arc<SteelWorld>,
    owner: &'static str,
    place: usize,
    item: Held,
    on: bool,
}

impl WornContext<'_> {
    /// Who wears it, to read and change: `ctx.player().heal(1.0)`.
    #[must_use]
    pub fn player(&self) -> EntityView<'_> {
        self.view.clone()
    }
    /// The slot's name: `"ring"`, or `"example_gems:socket"` for a mod's own.
    #[must_use]
    pub fn slot(&self) -> &str {
        slot_at(self.place).0
    }
    /// Which of the slots of that name, from 0.
    #[must_use]
    pub fn number(&self) -> u32 {
        slot_at(self.place).1
    }
    /// The item, whose values (`Registrar::item_data`) can be changed while it's worn.
    #[must_use]
    pub const fn item(&self) -> &Held {
        &self.item
    }
    /// Whether it's worn now: false in `.on_taken_off`, and in `on_worn_changed` for what came off.
    #[must_use]
    pub const fn is_on(&self) -> bool {
        self.on
    }
    /// Wears the item by `n` uses, when the hook returns, as using it does: Unbreaking spares some, it breaks at the end, and not in Creative.
    pub fn wear_out(&self, n: i32) {
        if self.on {
            ask_wear_out(self.player, self.place, n);
        }
    }
    /// Where the player is (the block their feet are in).
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.view.pos()
    }
    /// The world they're in, to change it (applied when the hook returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
    /// For a package's copy of this.
    pub(crate) const fn parts(&self) -> (&Arc<SteelWorld>, &'static str, usize) {
        (self.world, self.owner, self.place)
    }
}

/// A place's slot, and which of it.
pub(crate) fn slot_at(place: usize) -> (&'static str, u32) {
    slots().at(place).map_or(("", 0), |(def, n)| (slots().defs[def].name.as_str(), n))
}

/// Queues wear for what's in a place.
pub(crate) fn ask_wear_out(player: &Player, place: usize, n: i32) {
    let Some(world) = player.level().filter(|_| super::writes::is_open()) else { return };
    let what = super::entities::Do::WearOut { place: super::values::Place::Worn(place), n };
    super::writes::queue(&world, super::writes::Change::Entity { id: player.uuid(), what: Box::new(what) });
}

// ---- What an entity has been given ----

/// What a player was given for what they wear: a field on `LivingEntityBase` (nothing for mobs).
#[derive(Debug, Default)]
pub struct Applied(SyncMutex<Option<Box<State>>>);

#[derive(Debug, Default)]
struct State {
    /// Where the items are, as long as they're in this domain and no store was made or forgotten (the number).
    store: Option<(String, u64, Arc<WornStore>)>,
    /// They were given what they came with.
    settled: bool,
    things: Vec<Thing>,
    modifiers: Vec<(AttributeRef, Identifier)>,
    effects: Vec<(MobEffectRef, i32)>,
    until_look: u32,
    /// Whether their game was told they can glide.
    told: Option<bool>,
    /// What they died in, for `on_entity_death`, which comes after it has dropped.
    died_in: Option<Vec<ItemStack>>,
}

/// Something worn, as the hooks were told.
#[derive(Debug)]
struct Thing {
    place: usize,
    stack: ItemStack,
    def: Option<Arc<WornDef>>,
    ticks: u32,
}

/// A hook to call.
struct Call {
    what: What,
    place: usize,
    stack: ItemStack,
    def: Option<Arc<WornDef>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum What {
    PutOn,
    TakenOff,
    Tick,
}

/// Effects that aren't given any more.
type Ended = Vec<(MobEffectRef, i32)>;

fn def_of(slots: &Slots, place: usize, stack: &ItemStack) -> Option<Arc<WornDef>> {
    slots.at(place).and_then(|(def, _)| slots.parts(def, stack.item)).cloned()
}

impl WornSpec {
    /// Whether others see it on who wears it.
    pub(crate) fn is_drawn(&self) -> bool {
        !self.drawn.is_empty() || self.wings.is_some()
    }
}

impl Drawn {
    fn fits(&self) -> bool {
        self.at.iter().all(|n| n.abs() <= 4.0) && self.scale > 0.0 && self.scale <= 4.0 && self.turned.iter().all(|n| n.is_finite())
    }
}

impl BodyPart {
    /// As Weld Client reads it.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Head => "head",
            Self::Torso => "torso",
            Self::RightArm => "right_arm",
            Self::LeftArm => "left_arm",
            Self::RightLeg => "right_leg",
            Self::LeftLeg => "left_leg",
        }
    }
}

/// Whether others see this item in this place.
pub(crate) fn is_drawn(place: usize, stack: &ItemStack) -> bool {
    slots().at(place).and_then(|(def, _)| slots().parts(def, stack.item)).is_some_and(|how| how.spec.is_drawn())
}

impl State {
    fn store(&mut self, player: &Player) -> Arc<WornStore> {
        let (world, now) = (player.get_world(), super::worn::generation());
        if let Some((domain, made, store)) = &self.store
            && *made == now
            && domain == world.domain()
        {
            return Arc::clone(store);
        }
        let store = store(player);
        // Read again after it: making the store counts.
        self.store = Some((world.domain().to_owned(), super::worn::generation(), Arc::clone(&store)));
        store
    }

    /// The place of something they can glide with.
    fn glider(&self) -> Option<usize> {
        self.things.iter().find(|t| t.def.as_ref().is_some_and(|d| d.spec.glides) && !t.stack.next_damage_will_break()).map(|t| t.place)
    }

    /// Takes over what's worn now: what came and went.
    fn take_over(&mut self, now: &[ItemStack]) -> Vec<Call> {
        let mut calls = Vec::new();
        let mut before = std::mem::take(&mut self.things);
        for (place, stack) in now.iter().enumerate() {
            let old = before.iter().position(|t| t.place == place).map(|i| before.swap_remove(i));
            if let Some(mut old) = old {
                if same(&old.stack, stack) {
                    old.stack.clone_from(stack);
                    self.things.push(old);
                    continue;
                }
                calls.push(Call { what: What::TakenOff, place, stack: old.stack, def: old.def });
            }
            if !stack.is_empty() {
                let def = def_of(slots(), place, stack);
                calls.push(Call { what: What::PutOn, place, stack: stack.clone(), def: def.clone() });
                self.things.push(Thing { place, stack: stack.clone(), def, ticks: 0 });
            }
        }
        calls
    }

    /// Makes the entity's attribute changes those of what's worn, and lists the effects; those that ended.
    fn give(&mut self, player: &Player) -> Ended {
        let mut wanted = Vec::new();
        let mut effects: Vec<(MobEffectRef, i32)> = Vec::new();
        for t in &self.things {
            let Some(def) = &t.def else { continue };
            for (n, (attribute, operation, amount)) in def.modifiers.iter().enumerate() {
                let id = super::attributes::worn_change_id(def.owner.id(), &t.stack.item.key, slot_at(t.place), n);
                wanted.push((*attribute, AttributeModifier { id, amount: *amount, operation: *operation }));
            }
            for &(effect, level) in &def.effects {
                match effects.iter_mut().find(|(e, _)| std::ptr::eq(*e, effect)) {
                    Some((_, l)) => *l = level.max(*l),
                    None => effects.push((effect, level)),
                }
            }
        }
        {
            let mut map = player.attributes().lock();
            for (attribute, id) in &self.modifiers {
                if !wanted.iter().any(|(a, m)| std::ptr::eq(*a, *attribute) && m.id == *id) {
                    map.remove_modifier(attribute, id);
                }
            }
            self.modifiers.clear();
            for (attribute, modifier) in wanted {
                if map.has_attribute(attribute) {
                    self.modifiers.push((attribute, modifier.id.clone()));
                    map.set_modifier(attribute, modifier, false);
                }
            }
        }
        let ended = self.effects.iter().filter(|old| !effects.iter().any(|new| std::ptr::eq(new.0, old.0) && new.1 == old.1)).copied().collect();
        self.effects = effects;
        self.until_look = 0;
        ended
    }
}

/// As vanilla does when the maximum went down.
fn no_more_than_full(player: &Player) {
    if player.get_health() > player.get_max_health() {
        player.set_health(player.get_max_health());
    }
}

/// A join, a change of domain or a respawn: they have what they wear on, before their health is set. No hook runs.
pub(crate) fn put_on_quietly(player: &Player) {
    let applied = &player.living_base().weld_worn;
    if slots().defs.is_empty() {
        applied.0.lock().get_or_insert_default().settled = true;
        return;
    }
    let store = applied.0.lock().get_or_insert_default().store(player);
    let now = store.worn();
    let mut applied = applied.0.lock();
    let state = applied.get_or_insert_default();
    state.settled = true;
    state.died_in = None;
    // What was there is a former domain's, or was read over.
    state.things.clear();
    let _ = state.take_over(&now);
    let _ = state.give(player);
}

/// Whether they have what they came with on.
pub(crate) fn is_settled(player: &Player) -> bool {
    player.living_base().weld_worn.0.lock().as_ref().is_some_and(|s| s.settled)
}

/// The player's tick. Someone who wears nothing costs two locks nobody else wants.
pub(crate) fn tick(player: &Player) {
    if slots().defs.is_empty() || player.is_dead_or_dying() || player.game_mode() == GameType::Spectator {
        return;
    }
    let applied = &player.living_base().weld_worn;
    let (store, settled) = {
        let mut applied = applied.0.lock();
        let state = applied.get_or_insert_default();
        (state.store(player), state.settled)
    };
    if !settled {
        put_on_quietly(player);
    }
    for place in store.take_by_hand() {
        let worn = store.worn();
        let stack = &worn[place];
        // On the screen their mod wasn't asked (it's not under a lock, here).
        if !stack.is_empty() && !fits(player, place, stack, &worn) {
            let back = store.change(place, |s| if same(s, stack) { std::mem::take(s) } else { ItemStack::empty() });
            if !back.is_empty() {
                player.add_item_or_drop(back, Prediction::ServerOnly);
            }
        }
    }
    let changed = store.touched.swap(false, Ordering::AcqRel).then(|| store.worn());
    let (mut calls, mut ended, mut due) = (Vec::new(), Vec::new(), Vec::new());
    {
        let mut applied = applied.0.lock();
        let state = applied.get_or_insert_default();
        let gave = changed.is_some();
        if let Some(now) = changed {
            calls = state.take_over(&now);
            if !calls.is_empty() {
                ended = state.give(player);
            }
        }
        for t in &mut state.things {
            t.ticks = t.ticks.wrapping_add(1);
            if let Some(def) = &t.def
                && def.hooks.every.as_ref().is_some_and(|(every, _)| t.ticks.is_multiple_of(*every))
            {
                calls.push(Call { what: What::Tick, place: t.place, stack: t.stack.clone(), def: Some(Arc::clone(def)) });
            }
        }
        if !state.effects.is_empty() {
            if state.until_look == 0 {
                state.until_look = LOOK;
                due.clone_from(&state.effects);
            }
            state.until_look -= 1;
        }
        // Their game starts the glide, and doesn't know what they wear.
        let told = (gave || state.told.is_none()) && super::menus::has_client(player);
        let glides = told.then(|| state.glider().is_some()).filter(|now| state.told != Some(*now));
        if glides.is_some() {
            state.told = glides;
        }
        drop(applied);
        if let Some(glides) = glides {
            super::hud::send_weld(player, "worn", &[u8::from(glides)]);
        }
        if gave {
            super::seen::refresh(player);
            no_more_than_full(player);
        }
    }
    for (effect, level) in ended {
        end(player, effect, level);
    }
    for (effect, level) in due {
        renew(player, effect, level);
    }
    if !calls.is_empty() {
        run(player, &store, calls);
    }
}

/// They died, and these dropped: their hooks run with the player still there, and what they gave goes.
pub(crate) fn dropped(player: &Player, before: Vec<ItemStack>, store: &WornStore) {
    let now = store.worn();
    let (calls, ended) = {
        let mut applied = player.living_base().weld_worn.0.lock();
        let state = applied.get_or_insert_default();
        state.died_in = Some(before);
        // One put on at this very tick wasn't told of, and isn't now.
        let calls: Vec<Call> = state.take_over(&now).into_iter().filter(|c| c.what == What::TakenOff).collect();
        (calls, state.give(player))
    };
    for (effect, level) in ended {
        end(player, effect, level);
    }
    super::seen::refresh(player);
    run(player, store, calls);
}

// ---- Effects ----

/// Gives an effect again, if it's gone or nearly. A stronger one, or one as strong that lasts longer, stays as it is.
fn renew(player: &Player, effect: MobEffectRef, level: i32) {
    let ours = MobEffectInstance::with_duration(effect, LASTS, level);
    match player.living_base().mob_effect(effect) {
        None => {
            player.add_mob_effect(ours.with_ambient(true).with_visible(false));
        }
        // The game keeps the weaker one below, if it lasts longer. Its sparks and picture stay.
        Some(has) if has.amplifier() < level => {
            player.add_mob_effect(ours.with_ambient(has.is_ambient()).with_visible(has.is_visible()).with_show_icon(has.show_icon()));
        }
        // Only longer: it doesn't start again (absorption would fill its hearts).
        Some(has) if has.amplifier() == level && (0..=RENEW).contains(&has.duration()) => {
            let ours = ours.with_ambient(has.is_ambient()).with_visible(has.is_visible()).with_show_icon(has.show_icon());
            player.living_base().add_mob_effect(ours);
        }
        Some(_) => {}
    }
}

/// Ends one that was given, and brings back the weaker one below it.
fn end(player: &Player, effect: MobEffectRef, level: i32) {
    let base = player.living_base();
    let Some(mut has) = base.mob_effect(effect) else { return };
    if has.amplifier() != level || !(0..=LASTS).contains(&has.duration()) {
        return;
    }
    let below = has.hidden_effect.take();
    base.remove_mob_effect(effect);
    if let Some(below) = below {
        base.add_mob_effect(*below);
    }
}

// ---- Calling ----

/// Makes the calls. No lock is held here.
fn run(player: &Player, store: &WornStore, calls: Vec<Call>) {
    let world = player.get_world();
    let everyones = super::events::events().map_or(&[][..], |e| e.worn_changed.as_slice());
    for Call { what, place, stack, def } in calls {
        let context = |owner: &'static str| {
            // As it is now: an earlier hook may have changed it, or taken it off.
            let now = (what != What::TakenOff).then(|| store.at(place)).filter(|now| same(now, &stack));
            let item = now.map_or_else(|| Held::new(stack.clone()), |now| Held::worn(now, player, place));
            WornContext { player, view: EntityView::player(player), world: &world, owner, place, item, on: what != What::TakenOff }
        };
        if let Some(def) = &def {
            let (hook, name) = match what {
                What::PutOn => (def.hooks.put_on.as_ref(), "on_put_on"),
                What::TakenOff => (def.hooks.taken_off.as_ref(), "on_taken_off"),
                What::Tick => (def.hooks.every.as_ref().map(|(_, h)| h), "on_tick (worn)"),
            };
            if let Some(hook) = hook.filter(|_| what != What::Tick || same(&store.at(place), &stack)) {
                super::events::after(def.owner, name, hook, &context(def.owner.id()), super::package::call_worn);
            }
        }
        if what != What::Tick {
            for (owner, hook) in everyones {
                super::events::after(*owner, "on_worn_changed", hook, &context(owner.id()), super::package::call_worn);
            }
        }
    }
}

/// Whether a player may put this in a place: it goes there, isn't a second of its kind, and its mod says yes. `worn` is what's in the places.
/// Not under a lock another thread's mod may wait for.
pub(crate) fn fits(player: &Player, place: usize, stack: &ItemStack, worn: &[ItemStack]) -> bool {
    if !slots().accepts(place, stack) {
        return false;
    }
    let Some(def) = def_of(slots(), place, stack) else { return true };
    if def.spec.only_one && worn.iter().enumerate().any(|(p, s)| p != place && !s.is_empty() && std::ptr::eq(s.item, stack.item)) {
        return false;
    }
    let Some(hook) = &def.hooks.can_wear else { return true };
    let world = player.get_world();
    let ctx = WornContext { player, view: EntityView::player(player), world: &world, owner: def.owner.id(), place, item: Held::new(stack.copy_with_count(1)), on: false };
    // A mod that's off, or failed: no.
    def.owner
        .enter("can_wear", Limits::from_settings(), |live| match hook {
            Hook::Native(f) => Ok(f(&ctx)),
            Hook::Wasm(n) => super::package::call_can_wear(live, *n, &ctx),
        })
        .unwrap_or(false)
}

/// Whether a player wears at most one of this item, in this place.
pub(crate) fn only_one(place: usize, stack: &ItemStack) -> bool {
    def_of(slots(), place, stack).is_some_and(|d| d.spec.only_one)
}

/// Whether it can't be taken off by hand (Curse of Binding).
pub(crate) fn bound(player: &Player, stack: &ItemStack) -> bool {
    !player.has_infinite_materials() && stack.has_enchantment_effect(EnchantmentEffectComponent::PreventArmorChange)
}

// ---- Putting on and taking off ----

/// Puts one of what's in a hand into the first free of `places`. All full, and `swap`: into the first whose item may come off, which goes to
/// the hand if that's empty, else into the inventory, else to the ground. Whether it did.
fn from_hand(player: &Player, hand: InteractionHand, places: impl Iterator<Item = usize>, swap: bool) -> bool {
    let seen = player.inventory.lock().get_item_in_hand(hand).clone();
    let store = store(player);
    let worn = store.worn();
    let places: Vec<usize> = places.filter(|p| fits(player, *p, &seen, &worn)).collect();
    if places.is_empty() {
        return false;
    }
    let inventory = ContainerRef::from(Arc::clone(&player.inventory));
    let mut guard = ContainerLockGuard::lock_storage(&[&inventory, &store.container]);
    let Some((items, worn)) = guard.get_two_typed_mut::<PlayerInventory, WornContainer>(inventory.container_id(), store.container.container_id()) else {
        return false;
    };
    // The mods were asked without the lock.
    if !same(items.get_item_in_hand(hand), &seen) {
        return false;
    }
    let free = places.iter().find(|p| worn.items()[**p].is_empty());
    let Some(&place) = free.or_else(|| places.iter().find(|p| swap && !bound(player, &worn.items()[**p]))) else { return false };
    let one = items.get_item_in_hand_mut(hand).split(1);
    if one.is_empty() {
        return false;
    }
    let mut old = std::mem::replace(&mut worn.items_mut()[place], one);
    if items.get_item_in_hand(hand).is_empty() {
        *items.get_item_in_hand_mut(hand) = std::mem::take(&mut old);
    }
    items.set_changed();
    drop(guard);
    if !old.is_empty() {
        player.add_item_or_drop(old, Prediction::ServerOnly);
    }
    true
}

/// Hook (`after` the `use_item` call in `Player::handle_use_item`): when nothing else came of the right-click, an item a mod made to be worn
/// is put on, and a bag is opened.
pub fn worn_by_use<P>(player: &Arc<Player>, packet: &P, result: &mut InteractionResult)
where
    P: UsedHand,
{
    if !matches!(result, InteractionResult::Pass) || player.game_mode() == GameType::Spectator {
        return;
    }
    let hand = packet.hand();
    if super::kept::bag::used(player, hand) {
        *result = InteractionResult::Success;
        return;
    }
    if slots().defs.is_empty() {
        return;
    }
    let stack = player.inventory.lock().get_item_in_hand(hand).clone();
    let places = slots().made_for(stack.item);
    if stack.is_empty() || places.is_empty() || player.is_item_on_cooldown(&stack) {
        return;
    }
    if from_hand(player, hand, places.into_iter(), true) {
        if let Some(world) = player.level() {
            world.play_sound_at(&sound_events::ITEM_ARMOR_EQUIP_GENERIC, player.sound_source(), player.position(), 1.0, 1.0, None);
        }
        *result = InteractionResult::Success;
    }
}

/// The packet's hand.
pub trait UsedHand {
    fn hand(&self) -> InteractionHand;
}
impl UsedHand for steel_protocol::packets::game::SUseItem {
    fn hand(&self) -> InteractionHand {
        self.hand
    }
}

/// What a mod does to what a player wears (`entities::Do::Worn`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Move {
    /// One from their hand.
    FromHand(InteractionHand),
    New(ItemStack),
    TakeOff(u32),
    Remove(u32),
}

/// The places of the slots of this name.
pub(crate) fn places(slot: &str) -> std::ops::Range<usize> {
    named(slot).map_or(0..0, |def| slots().defs[def].first..slots().defs[def].first + slots().defs[def].count)
}

/// Does it, in the slots of this name.
pub(crate) fn apply(player: &Player, slot: &str, what: Move) {
    let Some(def) = named(slot) else { return };
    let def = &slots().defs[def];
    let all = def.first..def.first + def.count;
    let store = store(player);
    match what {
        Move::FromHand(hand) => {
            from_hand(player, hand, all, false);
        }
        Move::New(stack) => {
            let worn = store.worn();
            let places: Vec<usize> = all.filter(|p| fits(player, *p, &stack, &worn)).collect();
            if let Some(rest) = store.put(&places, stack) {
                player.add_item_or_drop(rest, Prediction::ServerOnly);
            }
        }
        Move::TakeOff(n) | Move::Remove(n) => {
            let Some(place) = slots().place(&def.name, n) else { return };
            let stack = store.change(place, std::mem::take);
            if matches!(what, Move::TakeOff(_)) && !stack.is_empty() {
                player.add_item_or_drop(stack, Prediction::ServerOnly);
            }
        }
    }
}

/// Where a player wears something to glide with.
fn glider(player: &Player) -> Option<usize> {
    if slots().defs.is_empty() {
        return None;
    }
    player.living_base().weld_worn.0.lock().as_ref().and_then(|state| state.glider())
}

/// Hook (`head` on `Player::can_glide`): as with an elytra, by what's worn in an extra slot.
pub(crate) fn can_glide(player: &Player) -> Option<bool> {
    let may = !player.is_flying() && !player.on_ground() && !player.is_passenger() && !player.has_mob_effect(vanilla_mob_effects::LEVITATION);
    (may && glider(player).is_some()).then_some(true)
}

/// Hook (`head` on `LivingEntity::damage_random_glider`): what's worn there wears out, if no elytra does.
pub(crate) fn glider_wears<E: crate::entity::LivingEntity + ?Sized>(entity: &E) -> Option<()> {
    let player = entity.as_player()?;
    let place = glider(player)?;
    if EquipmentSlot::ALL.iter().any(|slot| player.can_glide_using_equipment_slot(*slot)) {
        return None;
    }
    wear_out(player, place, 1);
    Some(())
}

/// Wear of what's in a place.
pub(crate) fn wear_out(player: &Player, place: usize, n: i32) {
    let free = player.has_infinite_materials();
    let broke = store(player).change(place, |stack| {
        let item = stack.item;
        let broke = n > 0 && stack.hurt_and_break(n, free);
        if stack.is_empty() {
            *stack = ItemStack::empty();
        }
        broke.then_some(item)
    });
    if let Some(item) = broke {
        player.award_stat(&vanilla_stat_types::ITEM_BROKEN, item);
        if let Some(world) = player.level() {
            world.play_sound_at(&sound_events::ENTITY_ITEM_BREAK, player.sound_source(), player.position(), 0.8, 1.0, None);
        }
    }
}

// ---- Asking ----

/// The slots of a name: an agreed one, or `<mod>:<name>`, which `<name>` alone finds when one mod has it.
fn named(slot: &str) -> Option<usize> {
    let defs = &slots().defs;
    defs.iter().position(|d| d.name == slot).or_else(|| defs.iter().position(|d| d.name.split_once(':').is_some_and(|(_, n)| n == slot)))
}

/// What's in the slots, from inside a hook: a thread that has them locked may wait for that mod, so this one doesn't wait long for it and
/// answers with what was worn at the last tick.
fn look(player: &Player) -> Vec<ItemStack> {
    let applied = &player.living_base().weld_worn;
    if player.is_dead_or_dying()
        && let Some(stacks) = applied.0.lock().as_ref().and_then(|s| s.died_in.clone())
    {
        return stacks;
    }
    let store = store(player);
    for n in 0..20 {
        if n > 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        if let Some(worn) = store.try_worn() {
            return worn;
        }
    }
    let mut last = vec![ItemStack::empty(); slots().len()];
    if let Some(state) = applied.0.lock().as_ref() {
        for t in &state.things {
            last[t.place].clone_from(&t.stack);
        }
    }
    last
}

/// Something a player wears (`EntityView::worn`).
#[derive(Debug, Clone)]
pub struct Worn {
    /// The slot's name: `"ring"`, or `"example_gems:socket"` for a mod's own.
    pub slot: String,
    /// Which of the slots of that name, from 0.
    pub number: u32,
    /// The item, whose values can be read, and changed when the hook may.
    pub item: Held,
}

/// What a player wears, by place.
pub(crate) fn worn_by(player: &Player, slot: Option<&str>) -> Vec<(usize, Held)> {
    if slots().defs.is_empty() {
        return Vec::new();
    }
    let which = match slot {
        None => 0..slots().len(),
        Some(name) => {
            let Some(def) = named(name) else { return Vec::new() };
            let def = &slots().defs[def];
            def.first..def.first + def.count
        }
    };
    let stacks = look(player);
    which.filter(|p| !stacks[*p].is_empty()).map(|p| (p, Held::worn(stacks[p].clone(), player, p))).collect()
}

impl EntityView<'_> {
    /// Whether a player wears this item in an extra slot; false for anyone else.
    #[must_use]
    pub fn wears(&self, item: impl AsRef<str>) -> bool {
        self.worn_all().iter().any(|w| w.item.is(item.as_ref()))
    }
    /// What a player wears in the slots of a name: `worn("ring")`, `worn("example_gems:socket")`. Empty ones are left out.
    #[must_use]
    pub fn worn(&self, slot: &str) -> Vec<Worn> {
        self.wearing(Some(slot))
    }
    /// All a player wears in extra slots.
    #[must_use]
    pub fn worn_all(&self) -> Vec<Worn> {
        self.wearing(None)
    }
    fn wearing(&self, slot: Option<&str>) -> Vec<Worn> {
        let Some(player) = self.entity().as_player() else { return Vec::new() };
        let worn = worn_by(player, slot).into_iter().map(|(place, item)| {
            let (slot, number) = slot_at(place);
            Worn { slot: slot.to_owned(), number, item }
        });
        worn.collect()
    }
}


#[cfg(test)]
pub(crate) mod tests;
