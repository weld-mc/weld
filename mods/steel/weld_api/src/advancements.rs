//! Advancements players earn by playing, and in code (step9h.md): SteelMC shows, saves and gives them, but meets no condition.
//! The files are read by `data::advancements`; here their conditions are watched.
//!
//! ```ignore
//! reg.on_player_joined(|ev| ev.player().award("my_mod:welcome"));
//! reg.on_advancement(|ev| ev.tell_player(&format!("You did {}!", ev.name())));
//! ```
//!
//! **Everything waits for the player's next tick**, in a queue of their own (`Job`). SteelMC gives an advancement's rewards
//! with the player's advancements locked, and those rewards call mods (`on_loot`): a look at the advancements from there would
//! wait forever. So nothing here locks them inside a hook, and `has_advancement` answers from a copy, `State::done`.

use std::collections::{HashMap, HashSet};
use std::ops::Deref;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use steel_registry::item_stack::ItemStack;
use steel_registry::{REGISTRY, RegistryExt as _};
use steel_utils::random::RandomSource;
use steel_utils::random::legacy_random::LegacyRandom;
use steel_utils::{BlockPos, BlockStateId, Identifier};
use uuid::Uuid;

use crate::entity::damage::DamageSource;
use crate::entity::{Entity, LivingEntity, SharedEntity, entity_loot_ref, get_kill_credit, loot_equipment};
use crate::block_entity::entities::FurnaceContainer;
use crate::inventory::container::{Container as _, CraftingContainer};
use crate::inventory::lock::ContainerLockGuard;
use crate::inventory::recipe_manager::find_recipe;
use crate::inventory::slots::{CraftingHandler, FurnaceResultSlot, Slot as _};
use crate::loot::{DamageSourceInfo, LootContext};
use crate::player::Player;
use crate::player::advancement::progress::AdvancementProgress;
use crate::player::advancement::{PersistedAdvancements, PlayerAdvancement};
use crate::world::World as SteelWorld;

use super::data::advancements::{Listener, On};
use super::data::loot::{Check, ItemCheck};
use super::entities::{Ask, ask};
use super::events::{Asked, after, events};
use super::events_ii::{EntityView, PlayerEvent};
use super::lock;
use super::sounds::did_you_mean;

/// What `on_advancement` handlers get: a player has just completed an advancement, any mod's or vanilla's. Everything of
/// `PlayerEvent` works too (`ev.player()`, `ev.tell_player(..)`, `ev.give(..)`).
pub struct AdvancementEvent<'a> {
    pub(super) on: PlayerEvent<'a>,
    pub(super) name: String,
}

impl AdvancementEvent<'_> {
    /// The advancement, `"example_gems:first_ruby"`.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl<'a> Deref for AdvancementEvent<'a> {
    type Target = PlayerEvent<'a>;
    fn deref(&self) -> &PlayerEvent<'a> {
        &self.on
    }
}

pub(crate) type AdvancementHandler = Arc<dyn Fn(&AdvancementEvent<'_>) + Send + Sync>;

impl EntityView<'_> {
    /// Gives a player an advancement, all of it, at their next tick: `award("example_gems:first_ruby")`. Nothing for anyone
    /// else, or when they have it.
    pub fn award(&self, advancement: &str) {
        ask(self.entity(), Ask::Advancement { name: advancement.to_owned(), part: None, give: true });
    }
    /// Meets one condition of an advancement, by its name in the file.
    pub fn award_part(&self, advancement: &str, condition: &str) {
        ask(self.entity(), Ask::Advancement { name: advancement.to_owned(), part: Some(condition.to_owned()), give: true });
    }
    /// Takes an advancement away again, at their next tick. They can earn it once more.
    pub fn revoke(&self, advancement: &str) {
        ask(self.entity(), Ask::Advancement { name: advancement.to_owned(), part: None, give: false });
    }
    /// Whether a player has completed an advancement, as of their last tick.
    #[must_use]
    pub fn has_advancement(&self, advancement: &str) -> bool {
        self.entity().as_player().is_some_and(|p| has(p, advancement))
    }
}

/// Something to do at a player's next tick.
pub(crate) enum Job {
    /// In code; in the worlds they were in then, as each group of worlds has advancements of its own.
    Award { key: Identifier, part: Option<String>, give: bool, domain: String },
    Completed(Identifier),
    Placed { pos: BlockPos, state: BlockStateId, tool: ItemStack },
    Killed { who: SharedEntity, source: DamageSource },
    KilledBy { who: SharedEntity, source: DamageSource },
    Consumed(ItemStack),
    Crafted { recipe: Identifier, items: Vec<ItemStack> },
}

/// The listeners by what they wait for, by number.
const KINDS: usize = 10;

impl On {
    const fn kind(&self) -> usize {
        match self {
            Self::Tick => 0,
            Self::Location => 1,
            Self::Inventory { .. } => 2,
            Self::Placed(_) => 3,
            Self::Killed { .. } => 4,
            Self::KilledBy { .. } => 5,
            Self::Consumed(_) => 6,
            Self::Crafted { .. } => 7,
            Self::Went { .. } => 8,
            Self::Slept => 9,
        }
    }
}

/// What Weld knows of a player online.
#[derive(Default)]
struct State {
    /// Copied once: without it, nothing is known yet.
    ready: bool,
    done: HashSet<Identifier>,
    /// The conditions still to meet.
    open: Arc<[Vec<usize>; KINDS]>,
    jobs: Vec<Job>,
    /// The inventory when last looked at.
    items: Vec<ItemStack>,
    ticks: u32,
    /// The dimension they were in alive at the last tick, and its group of worlds.
    was_in: Option<(Identifier, String)>,
}

static STATES: Mutex<Option<HashMap<Uuid, State>>> = Mutex::new(None);

fn with_state<R>(id: Uuid, f: impl FnOnce(&mut State) -> R) -> R {
    f(lock(&STATES).get_or_insert_default().entry(id).or_default())
}

/// Has a player known, as joining does.
#[cfg(test)]
pub(crate) fn known(player: &Player) {
    with_state(player.gameprofile.id(), |_| ());
}

fn push(id: Uuid, job: Job) {
    with_state(id, |s| s.jobs.push(job));
}

/// The conditions of the run's files.
fn watched() -> &'static [Listener] {
    #[cfg(test)]
    if let Some(test) = tests::LISTENERS.get() {
        return test;
    }
    super::registered().map_or(&[], |r| &r.advancements.listeners)
}

/// Whether a player still waits for one of these.
fn waits(id: Uuid, kind: usize) -> bool {
    lock(&STATES).as_ref().and_then(|s| s.get(&id)).is_some_and(|s| !s.open[kind].is_empty())
}

/// Looks an advancement up by name, and the condition in it.
pub(crate) fn look_up(name: &str, part: Option<&str>) -> Result<Identifier, String> {
    let tree = REGISTRY.advancements.snapshot();
    let key = name.parse::<Identifier>().ok().filter(|k| tree.get_idx_by_key(k).is_some());
    let key = key.ok_or_else(|| format!("there's no advancement \"{name}\"{}", did_you_mean(name, tree.advancements().map(|a| a.key()))))?;
    if let Some(part) = part
        && let Some(idx) = tree.get_idx_by_key(&key)
        && !tree.value_by_idx(idx).has_criterion(part)
    {
        let all: Vec<&str> = tree.value_by_idx(idx).criteria_ids().into_iter().collect();
        return Err(format!("the advancement \"{key}\" has no condition \"{part}\" (it has {})", all.join(", ")));
    }
    Ok(key)
}

/// `award` and `revoke`, once the hook is done.
pub(crate) fn ask_award(entity: &dyn Entity, key: Identifier, part: Option<String>, give: bool) {
    if let Some(player) = entity.as_player() {
        push(player.gameprofile.id(), Job::Award { key, part, give, domain: player.get_world().domain().to_owned() });
    }
}

fn is_done(advancements: &PlayerAdvancement, key: &Identifier) -> bool {
    let idx = advancements.registry().get_idx_by_key(key);
    idx.and_then(|i| advancements.progress.get_progress(i)).is_some_and(AdvancementProgress::is_done)
}

pub(crate) fn has(player: &Player, name: &str) -> bool {
    let key = match look_up(name, None) {
        Ok(key) => key,
        Err(why) => {
            super::saved::warn_once(name, || format!("[Weld API] has_advancement: {why}"));
            return false;
        }
    };
    let known = lock(&STATES).as_ref().and_then(|s| s.get(&player.gameprofile.id())).filter(|s| s.ready).map(|s| s.done.contains(&key));
    // Before their first tick there's no copy; if it's locked too, wait for that tick rather than here.
    known.unwrap_or_else(|| player.advancements.try_lock().is_some_and(|a| is_done(&a, &key)))
}

/// Copies what a player has done and has left.
fn copy(player: &Player, advancements: &PlayerAdvancement) {
    let tree = advancements.registry();
    let done = advancements.progress.iter().filter(|(_, p)| p.is_done()).map(|(idx, _)| tree.value_by_idx(*idx).key().clone()).collect();
    let mut open: [Vec<usize>; KINDS] = Default::default();
    for (n, l) in watched().iter().enumerate() {
        let Some(idx) = tree.get_idx_by_key(&l.advancement) else { continue };
        let met = advancements.progress.get_progress(idx).is_some_and(|p| p.is_done() || p.criteria().get(l.criterion.as_str()).is_some_and(|c| c.is_done()));
        if !met {
            open[l.on.kind()].push(n);
        }
    }
    with_state(player.gameprofile.id(), |s| {
        s.ready = true;
        s.done = done;
        s.open = Arc::new(open);
    });
}

// ---- The conditions ----

/// What a condition is asked about.
struct Scene<'a> {
    player: &'a Player,
    world: &'a Arc<SteelWorld>,
    placed: Option<(BlockPos, BlockStateId, &'a ItemStack)>,
    source: Option<&'a DamageSource>,
}

impl Scene<'_> {
    /// Asked of `who`; without a condition it's met.
    fn meets(&self, check: Option<&Check>, who: &dyn Entity) -> bool {
        static SEED: AtomicU64 = AtomicU64::new(0);
        let Some(check) = check else { return true };
        // Only `random_chance` looks at it.
        let seed = SEED.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed) ^ self.world.game_time().cast_unsigned();
        let mut rng = RandomSource::Legacy(LegacyRandom::from_seed(seed));
        let worn = loot_equipment(who);
        let mut ctx = LootContext::new(&mut rng).with_world(self.world).with_game_time(self.world.game_time()).with_this_entity(entity_loot_ref(who, worn.as_ref()));
        ctx = ctx.with_origin(self.placed.map_or_else(|| self.player.position(), |(pos, _, _)| pos.get_center()));
        if let Some((_, state, tool)) = self.placed {
            ctx = ctx.with_block_state(state).with_tool(tool);
        }
        let (by, direct) = self.source.map_or((None, None), |s| (s.causing_entity().map(AsRef::as_ref), s.direct_entity().map(AsRef::as_ref)));
        let (by_worn, direct_worn) = (by.and_then(loot_equipment), direct.and_then(loot_equipment));
        if let Some(s) = self.source {
            ctx = ctx.with_damage_source(DamageSourceInfo { damage_type: Some(&s.damage_type.key), tags: &[], is_direct: s.is_direct() });
        }
        if let Some(by) = by {
            ctx = ctx.with_killer_entity(entity_loot_ref(by, by_worn.as_ref()));
        }
        if let Some(direct) = direct {
            ctx = ctx.with_direct_killer_entity(entity_loot_ref(direct, direct_worn.as_ref()));
        }
        check.holds(&mut ctx)
    }
}

/// Which of the inventory conditions a change meets. `changed`: the slots' new items, without the emptied ones.
fn inventory_meets(on: &On, changed: &[&ItemStack], all: &[ItemStack]) -> bool {
    let On::Inventory { items, slots } = on else { return false };
    let fits = match &items[..] {
        [] => true,
        // As in vanilla: one item is looked for in what changed, several anywhere.
        [one] => changed.iter().any(|s| one.fits(s)),
        several => several.iter().all(|i| all.iter().any(|s| !s.is_empty() && i.fits(s))),
    };
    if !fits || *slots == super::data::advancements::Slots::default() {
        return fits;
    }
    let occupied = all.iter().filter(|s| !s.is_empty()).count();
    let full = all.iter().filter(|s| !s.is_empty() && s.count() >= s.max_stack_size()).count();
    slots.occupied.holds(occupied) && slots.full.holds(full) && slots.empty.holds(all.len() - occupied)
}

/// Whether nothing changed: SteelMC's own comparison goes through every default component, 1.5 µs a stack.
fn same(a: &ItemStack, b: &ItemStack) -> bool {
    match (a.is_empty(), b.is_empty()) {
        (true, true) => true,
        (false, false) => std::ptr::eq(a.item, b.item) && a.count() == b.count() && a.components_patch() == b.components_patch(),
        _ => false,
    }
}

/// Whether each of `wanted` finds an item of its own among `items`.
fn all_there(wanted: &[ItemCheck], items: &[ItemStack]) -> bool {
    let mut left: Vec<&ItemStack> = items.iter().filter(|s| !s.is_empty()).collect();
    wanted.iter().all(|w| left.iter().position(|s| w.fits(s)).map(|n| left.swap_remove(n)).is_some())
}

/// Compares the inventory with `before`, which becomes it, and adds the conditions a change met. The slots are compared one
/// by one: SteelMC notes only what the player's game doesn't know yet, and it knows what they moved themselves.
fn look_in_inventory(listeners: &[Listener], open: &[usize], player: &Player, before: &mut Vec<ItemStack>, met: &mut Vec<usize>) {
    let mut changed = Vec::new();
    {
        let inventory = player.inventory.lock();
        before.resize_with(inventory.get_container_size(), ItemStack::empty);
        for (n, old) in before.iter_mut().enumerate() {
            let now = inventory.get_item(n);
            if !same(old, now) {
                *old = now.clone();
                changed.push(n);
            }
        }
    }
    if !changed.is_empty() {
        let changed: Vec<&ItemStack> = changed.iter().map(|&n| &before[n]).filter(|s| !s.is_empty()).collect();
        met.extend(open.iter().copied().filter(|&n| inventory_meets(&listeners[n].on, &changed, before)));
    }
}

/// A player's tick, with nothing of theirs locked: does their jobs, and looks at the conditions that go by time.
pub(crate) fn tick(player: &Player) {
    let id = player.gameprofile.id();
    let alive = !player.is_dead_or_dying();
    let world = player.get_world();
    let mut went = None;
    let found = {
        let mut states = lock(&STATES);
        let Some(s) = states.as_mut().and_then(|s| s.get_mut(&id)) else { return };
        s.ticks = s.ticks.wrapping_add(1);
        // A respawn isn't a journey.
        let before = std::mem::take(&mut s.was_in);
        if alive {
            s.was_in = Some(match before.clone() {
                Some(same) if same.0 == world.key => same,
                _ => (world.key.clone(), world.domain().to_owned()),
            });
        }
        let came_from = before.filter(|(key, _)| alive && *key != world.key);
        if came_from.as_ref().is_some_and(|(_, domain)| domain != world.domain()) {
            // Another group of worlds has advancements of its own: what they have there is copied when it's sent.
            (s.ready, s.done, s.open, s.items) = (false, HashSet::new(), Arc::default(), Vec::new());
        }
        let came_from = came_from.map(|(key, _)| key);
        went.clone_from(&came_from);
        let came_from = came_from.filter(|_| !s.open[8].is_empty());
        let looks = alive && !s.open[2].is_empty();
        if s.jobs.is_empty() && s.open[0].is_empty() && s.open[1].is_empty() && s.open[9].is_empty() && came_from.is_none() && !looks {
            None
        } else {
            Some((std::mem::take(&mut s.jobs), Arc::clone(&s.open), looks.then(|| std::mem::take(&mut s.items)), s.ticks % 20 == 0, came_from))
        }
    };
    if let Some(from) = went {
        super::dimensions::went::changed(player, &world, &from);
    }
    let Some((jobs, open, items, second, came_from)) = found else { return };
    let listeners = watched();
    let mut met: Vec<usize> = Vec::new();
    if alive {
        met.extend(&open[0]);
        if second {
            met.extend(&open[1]);
        }
        if let Some(mut items) = items {
            look_in_inventory(listeners, &open[2], player, &mut items, &mut met);
            with_state(id, |s| s.items = items);
        }
        if let Some(came_from) = came_from {
            met.extend(open[8].iter().copied().filter(|&n| {
                matches!(&listeners[n].on, On::Went { from, to } if from.as_ref().is_none_or(|f| *f == came_from) && to.as_ref().is_none_or(|t| *t == world.key))
            }));
        }
        if !open[9].is_empty() && player.is_sleeping() {
            met.extend(&open[9]);
        }
        let scene = Scene { player, world: &world, placed: None, source: None };
        met.retain(|&n| scene.meets(listeners[n].player.as_ref(), player));
    }
    let mut asked = Vec::new();
    for job in jobs {
        let scene = Scene { player, world: &world, placed: None, source: None };
        match job {
            Job::Award { key, part, give, domain } if domain == world.domain() => asked.push((key, part, give)),
            Job::Award { .. } => {}
            Job::Completed(key) => {
                if let Some(events) = events() {
                    events.advancement(player, &world, &key);
                }
            }
            Job::Placed { pos, state, tool } => {
                let scene = Scene { placed: Some((pos, state, &tool)), ..scene };
                met.extend(open[3].iter().copied().filter(|&n| {
                    let l = &listeners[n];
                    matches!(&l.on, On::Placed(at) if scene.meets(at.as_ref(), player)) && scene.meets(l.player.as_ref(), player)
                }));
            }
            Job::Consumed(stack) => met.extend(open[6].iter().copied().filter(|&n| {
                let l = &listeners[n];
                matches!(&l.on, On::Consumed(item) if item.as_ref().is_none_or(|i| i.fits(&stack))) && scene.meets(l.player.as_ref(), player)
            })),
            Job::Crafted { recipe, items } => met.extend(open[7].iter().copied().filter(|&n| {
                let l = &listeners[n];
                matches!(&l.on, On::Crafted { recipes, ingredients } if recipes.contains(&recipe) && all_there(ingredients, &items)) && scene.meets(l.player.as_ref(), player)
            })),
            Job::Killed { ref who, ref source } | Job::KilledBy { ref who, ref source } => {
                let kind = if matches!(job, Job::Killed { .. }) { 4 } else { 5 };
                let scene = Scene { source: Some(source), ..scene };
                met.extend(open[kind].iter().copied().filter(|&n| {
                    let l = &listeners[n];
                    let (On::Killed { entity, blow } | On::KilledBy { entity, blow }) = &l.on else { return false };
                    scene.meets(entity.as_ref(), who.as_ref()) && scene.meets(blow.as_ref(), player) && scene.meets(l.player.as_ref(), player)
                }));
            }
        }
    }
    asked.extend(met.into_iter().map(|n| (listeners[n].advancement.clone(), Some(listeners[n].criterion.clone()), true)));
    award(player, asked);
}

/// Gives and takes, and copies the outcome.
fn award(player: &Player, asked: Vec<(Identifier, Option<String>, bool)>) {
    if asked.is_empty() {
        return;
    }
    let mut advancements = player.advancements.lock();
    for (key, part, give) in asked {
        let tree = Arc::clone(advancements.registry());
        let Some(idx) = tree.get_idx_by_key(&key) else { continue };
        for one in tree.value_by_idx(idx).criteria_ids() {
            if part.as_ref().is_some_and(|p| p != one) {
                continue;
            }
            if give {
                advancements.award(player, &key, one);
            } else {
                advancements.revoke(&key, one);
            }
        }
    }
    copy(player, &advancements);
}

/// A player leaves: what was asked for is still given, and saved with them.
pub(crate) fn leave(player: &Player) {
    let state = lock(&STATES).as_mut().and_then(|s| s.remove(&player.gameprofile.id()));
    let domain = player.get_world().domain().to_owned();
    let asked = state.into_iter().flat_map(|s| s.jobs).filter_map(|job| match job {
        Job::Award { key, part, give, domain: of } if of == domain => Some((key, part, give)),
        _ => None,
    });
    award(player, asked.collect());
    lock(&STATES).as_mut().and_then(|s| s.remove(&player.gameprofile.id()));
}

impl super::events::Events {
    fn advancement(&self, player: &Player, world: &Arc<SteelWorld>, key: &Identifier) {
        for (owner, hook) in &self.advancement {
            let on = PlayerEvent { player, world, owner: owner.id(), after_death: false, asked: Asked::default() };
            let ev = AdvancementEvent { on, name: key.to_string() };
            if after(*owner, "on_advancement", hook, &ev, super::package::call_advancement) {
                ev.on.asked.deliver(player, owner.id());
            }
        }
    }
}

// ---- What happens in the world ----

/// A player placed `block` (`events::block_placed`).
pub(crate) fn placed(player: &Player, block: &Identifier, pos: BlockPos, state: BlockStateId) {
    let id = player.gameprofile.id();
    if !waits(id, 3) {
        return;
    }
    // Their inventory may be locked while they place: then the plain item stands for it.
    let of = REGISTRY.items.by_key(block);
    let held = player.inventory.try_lock().and_then(|inv| {
        use steel_utils::types::InteractionHand::{MainHand, OffHand};
        [MainHand, OffHand].into_iter().map(|hand| inv.get_item_in_hand(hand)).find(|s| of.is_some_and(|i| s.is(i))).cloned()
    });
    let tool = held.or_else(|| of.map(ItemStack::new)).unwrap_or_else(ItemStack::empty);
    push(id, Job::Placed { pos, state, tool });
}

/// Whether deaths matter to any condition.
pub(crate) fn watches_deaths() -> bool {
    watched().iter().any(|l| matches!(l.on, On::Killed { .. } | On::KilledBy { .. }))
}

/// Somebody died (`events_ii::entity_died`).
pub(crate) fn died(victim: &dyn LivingEntity, source: &DamageSource) {
    let Some(world) = victim.level() else { return };
    let Some(killer) = get_kill_credit(victim, &world) else { return };
    if killer.id() == victim.id() {
        return;
    }
    if let Some(player) = killer.as_player()
        && waits(player.gameprofile.id(), 4)
        && let Some(who) = super::entities::find_in(&world, &victim.uuid())
    {
        push(player.gameprofile.id(), Job::Killed { who, source: source.clone() });
    }
    if let Some(player) = victim.as_player()
        && waits(player.gameprofile.id(), 5)
    {
        push(player.gameprofile.id(), Job::KilledBy { who: killer, source: source.clone() });
    }
}

// ---- Where SteelMC calls in (mod.toml) ----

/// `before` the `emit_consume_particles_and_sounds` call in `finish_consuming_stack`: eaten or drunk up.
pub(crate) fn item_consumed<R>(stack: &&ItemStack, _world: &&Arc<SteelWorld>, user: &&dyn LivingEntity) -> Option<R> {
    if let Some(player) = user.as_player() {
        super::happenings::eaten(stack, player);
    }
    if let Some(player) = user.as_player()
        && waits(player.gameprofile.id(), 6)
    {
        push(player.gameprofile.id(), Job::Consumed((*stack).clone()));
    }
    None
}

/// `head` on `CraftingHandler::on_result_taken`: a result is taken, once for each with shift, and the grid is still full.
pub(crate) fn result_taken<S>(handler: &CraftingHandler, guard: &mut &mut ContainerLockGuard, player: &mut &Player) -> Option<S> {
    let id = player.gameprofile.id();
    if waits(id, 7)
        && let Some(grid) = guard.get_typed::<CraftingContainer>(handler.crafting_id())
        && let Some(recipe) = find_recipe(grid)
    {
        push(id, Job::Crafted { recipe: recipe.key().clone(), items: grid.items().to_vec() });
    }
    None
}

/// `head` on `FurnaceResultSlot::on_take`: what the furnace made since somebody last took it.
pub(crate) fn furnace_taken<S>(slot: &FurnaceResultSlot, guard: &mut &mut ContainerLockGuard, _stack: &mut &ItemStack, player: &mut &Player) -> Option<S> {
    let id = player.gameprofile.id();
    if waits(id, 7)
        && let Some((container, _)) = slot.storage().physical_backing()
        && let Some(furnace) = guard.get_typed::<FurnaceContainer>(container.container_id())
    {
        for recipe in furnace.recipes_used.keys() {
            push(id, Job::Crafted { recipe: recipe.clone(), items: furnace.items().to_vec() });
        }
    }
    None
}

/// `head` on `PlayerAdvancement::flush_dirty`, which a living player's tick runs: copies what changed, by a command too.
pub(crate) fn advancements_flushed(advancements: &mut PlayerAdvancement, player: &mut &Player, _show: &mut bool) -> Option<()> {
    if advancements.is_first_packet || !advancements.progress_changed.is_empty() {
        copy(player, advancements);
    }
    None
}

/// `before` the `mark_for_visibility_update` call in `PlayerAdvancement::award`, which only a completed one gets to.
pub(crate) fn advancement_completed<R>(_advancements: &mut PlayerAdvancement, player: &&Player, key: &&Identifier, _criterion: &&str) -> Option<R> {
    if events().is_some_and(|e| !e.advancement.is_empty()) {
        push(player.gameprofile.id(), Job::Completed((*key).clone()));
    }
    None
}

type Kept = Vec<(Identifier, AdvancementProgress)>;

/// The progress of advancements that aren't there (a mod is gone, for now), by world group and player. SteelMC would drop it.
static ASIDE: Mutex<Option<HashMap<(String, Uuid), Kept>>> = Mutex::new(None);

/// `after` the `from_slice` call in `FilePlayerDataStorage::load_domain_player_advancements`: takes it out.
pub(crate) fn advancements_loaded<S, E>(_storage: &S, domain: &&str, uuid: &Uuid, read: &mut Result<PersistedAdvancements, E>) {
    let Ok(file) = read else { return };
    let tree = REGISTRY.advancements.snapshot();
    let (known, unknown): (Kept, Kept) = std::mem::take(&mut file.entries).into_iter().partition(|(key, _)| tree.get_idx_by_key(key).is_some());
    file.entries = known;
    let place = ((*domain).to_owned(), *uuid);
    let mut aside = lock(&ASIDE);
    let aside = aside.get_or_insert_default();
    if unknown.is_empty() {
        aside.remove(&place);
    } else {
        log::info!("Weld: {} advancements of a player's aren't there now (a mod is gone?); they're kept", unknown.len());
        aside.insert(place, unknown);
    }
}

/// `after` the `to_vec_pretty` call in `FilePlayerDataStorage::save_domain_player_advancements`: puts it back in the file.
pub(crate) fn advancements_saving<S, D>(_storage: &S, domain: &&str, uuid: &Uuid, _data: &D, json: &mut Result<Vec<u8>, serde_json::Error>) {
    let aside = lock(&ASIDE);
    let Some(kept) = aside.as_ref().and_then(|a| a.get(&((*domain).to_owned(), *uuid))) else { return };
    let Ok(bytes) = json else { return };
    *json = (|| {
        let mut all: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(bytes)?;
        let entries = all.entry("entries").or_insert_with(|| serde_json::json!({}));
        if let Some(entries) = entries.as_object_mut() {
            for (key, progress) in kept {
                if !entries.contains_key(&key.to_string()) {
                    entries.insert(key.to_string(), serde_json::to_value(progress)?);
                }
            }
        }
        serde_json::to_vec_pretty(&all)
    })();
}

#[cfg(test)]
#[path = "advancements/tests.rs"]
pub(crate) mod tests;
