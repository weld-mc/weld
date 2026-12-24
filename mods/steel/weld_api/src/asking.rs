//! Asking the world and its entities, and changing more of them (step9l.md §5). Questions are answered at once, from inside a hook, so
//! nothing here waits long for a lock (a container or an inventory may be held by who waits for the mod). Changes are queued and done
//! after the hook, as all of them are (`writes`).

use std::sync::Arc;
use std::time::Duration;

use glam::DVec3;
use steel_registry::item_stack::ItemStack;
use steel_registry::{REGISTRY, RegistryExt as _, TaggedRegistryExt as _, level_events};
use steel_utils::types::GameType;
use steel_utils::{BlockPos, ChunkPos, Identifier, SectionPos, WorldAabb};
use text_components::TextComponent;
use uuid::Uuid;

use crate::behavior::{BLOCK_BEHAVIORS, BlockCollisionContext};
use crate::chunk::heightmap::HeightmapType;
use crate::entity::damage::DamageSource;
use crate::entity::projectile::{ViewVectorHitResult, get_hit_result_on_view_vector};
use crate::entity::{Entity, RemovalReason, SharedEntity};
use crate::player::Player;
use crate::world::explosion::{ExplosionInteraction, ExplosionOptions};
use crate::chunk::light::LightLayer;
use crate::world::{ClipBlockShape, ClipFluid, World as SteelWorld};

use super::entities::{self, Ask};
use super::events_ii::EntityView;
use super::hooks::{Face, Pos, World};
use super::sounds::did_you_mean;
use super::writes;

pub use super::asking_model::{GameMode, Vec3};

const DAY: i64 = 24_000;
/// The furthest `entities_near` and `looks_at` go, in blocks, and the most entities one answer has.
const FAR: f64 = 128.0;
const MOST: usize = 256;
/// The strongest explosion; TNT is 4, a charged creeper 6.
const STRONGEST: f32 = 32.0;

impl From<DVec3> for Vec3 {
    fn from(v: DVec3) -> Self {
        Self::new(v.x, v.y, v.z)
    }
}

impl From<Vec3> for DVec3 {
    fn from(v: Vec3) -> Self {
        Self::new(v.x, v.y, v.z)
    }
}

impl From<GameType> for GameMode {
    fn from(mode: GameType) -> Self {
        match mode {
            GameType::Survival => Self::Survival,
            GameType::Creative => Self::Creative,
            GameType::Adventure => Self::Adventure,
            GameType::Spectator => Self::Spectator,
        }
    }
}

const fn game_type(mode: GameMode) -> GameType {
    match mode {
        GameMode::Survival => GameType::Survival,
        GameMode::Creative => GameType::Creative,
        GameMode::Adventure => GameType::Adventure,
        GameMode::Spectator => GameType::Spectator,
    }
}

/// A name or a `#tag` of items or kinds of entity.
pub(crate) enum Which<T: 'static> {
    One(&'static T),
    Tag(Identifier),
}

/// A tag's name, with or without its `#`.
pub(crate) fn tag(name: &str) -> Option<Identifier> {
    name.strip_prefix('#').unwrap_or(name).parse().ok()
}

macro_rules! which {
    ($name:expr, $registry:ident, $what:literal) => {{
        let name: &str = $name;
        let all = &REGISTRY.$registry;
        if name.starts_with('#') {
            tag(name).filter(|t| all.get_tag(t).is_some()).map(Which::Tag).ok_or_else(|| format!("\"{name}\" is no tag of {}s", $what))
        } else {
            let found = name.parse::<Identifier>().ok().and_then(|id| all.by_key(&id));
            found.map(Which::One).ok_or_else(|| format!("\"{name}\" is no {}{}", $what, did_you_mean(name, all.iter().map(|(_, e)| &e.key))))
        }
    }};
}

type Items = Which<steel_registry::items::Item>;
type Kinds = Which<steel_registry::entity_type::EntityType>;

fn items(name: &str) -> Result<Items, String> {
    which!(name, items, "item")
}

fn is_one(which: &Items, stack: &ItemStack) -> bool {
    !stack.is_empty()
        && match which {
            Which::One(item) => std::ptr::eq(stack.item, *item),
            Which::Tag(tag) => REGISTRY.items.is_in_tag(stack.item, tag),
        }
}

/// Said once: a wrong name in a question asked every tick doesn't fill the log.
fn wrong(owner: &str, why: &str) {
    super::saved::warn_once(&format!("{owner}: {why}"), || format!("[Weld API] `{owner}`: {why}"));
}

/// Tries for up to 20 ms.
fn patient<T>(mut get: impl FnMut() -> Option<T>) -> Option<T> {
    (0..20).find_map(|n| {
        if n > 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
        get()
    })
}

fn middle(pos: Pos) -> DVec3 {
    DVec3::new(f64::from(pos.x) + 0.5, f64::from(pos.y) + 0.5, f64::from(pos.z) + 0.5)
}

impl World<'_> {
    /// The time of day, 0 to 23999: 0 is sunrise, 6000 noon, 13000 nightfall, 18000 midnight. Where time stands still, as in the
    /// Nether and the End, always the same.
    #[must_use]
    pub fn time(&self) -> i32 {
        i32::try_from(clock(self.world).rem_euclid(DAY)).unwrap_or(0)
    }
    /// How many days have gone by.
    #[must_use]
    pub fn day(&self) -> i64 {
        clock(self.world).div_euclid(DAY)
    }
    /// How many ticks this world has run: it only grows, also when someone sets the time. For "again in a minute", keep
    /// `age() + 1200`.
    #[must_use]
    pub fn age(&self) -> i64 {
        self.world.game_time()
    }
    /// Whether it's day, as for beds and monsters: not in a thunderstorm, nor where time stands still.
    #[must_use]
    pub fn is_day(&self) -> bool {
        self.world.is_bright_outside()
    }
    /// Whether it rains (or snows) in this world. Deserts stay dry: `sees_sky` and `biome` say more of a place.
    #[must_use]
    pub fn is_raining(&self) -> bool {
        self.world.is_raining()
    }
    #[must_use]
    pub fn is_thundering(&self) -> bool {
        self.world.is_thundering()
    }
    /// How light it is at a block now, 0 to 15, of lamps and the sky. Inside a solid block it's dark: ask the one beside it.
    #[must_use]
    pub fn light(&self, pos: Pos) -> u8 {
        self.block_light(pos).max(self.world.effective_sky_brightness(pos.into()))
    }
    /// The light of lamps, fire and the like only.
    #[must_use]
    pub fn block_light(&self, pos: Pos) -> u8 {
        self.world.light_value_at(LightLayer::Block, pos.into())
    }
    /// Whether nothing is over it but sky and glass.
    #[must_use]
    pub fn sees_sky(&self, pos: Pos) -> bool {
        self.world.can_see_sky(pos.into())
    }
    /// The biome there, `"minecraft:plains"`; `None` where the land isn't loaded.
    #[must_use]
    pub fn biome(&self, pos: Pos) -> Option<String> {
        self.world.biome_at(pos.into()).filter(|_| self.is_loaded(pos)).map(|b| b.key.to_string())
    }
    /// The height of the first free block above the ground of a column, water and trees' trunks counting as ground, their leaves not.
    /// `None` where the land isn't loaded, or there is no ground.
    #[must_use]
    pub fn ground(&self, x: i32, z: i32) -> Option<i32> {
        let height = self.world.height_at(HeightmapType::MotionBlockingNoLeaves, x, z)?;
        (height > self.world.get_min_y()).then_some(height)
    }
    /// Whether the land there is loaded: blocks elsewhere can't be read or changed.
    #[must_use]
    pub fn is_loaded(&self, pos: Pos) -> bool {
        let chunk = ChunkPos::new(SectionPos::block_to_section_coord(pos.x), SectionPos::block_to_section_coord(pos.z));
        self.world.chunk_map.with_full_chunk(chunk, |_| ()).is_some()
    }
    /// The dimension, `"minecraft:overworld"`.
    #[must_use]
    pub fn dimension(&self) -> String {
        super::dimensions::name_of(self.world)
    }
    /// The entities within `blocks` of a block's middle, at most 128 blocks, nearest first:
    /// `world.entities_near(pos, 8.0).of("#minecraft:undead").list()`. Whoever asks is among them; players in spectator mode aren't.
    pub fn entities_near(&self, pos: Pos, blocks: f64) -> Nearby<'_> {
        Nearby { world: self.world, owner: self.owner, at: middle(pos), blocks, of: None }
    }
    /// An explosion in a block's middle, when the hook returns: `world.explosion(pos, 3.0).by(&player).explode()`. TNT has power 4, a
    /// charged creeper 6; at most 32.
    pub fn explosion(&self, pos: Pos, power: f32) -> Explosion<'_> {
        Explosion { world: self.world, blast: Blast { at: middle(pos), power, fire: false, spares_blocks: false, by: None } }
    }
    /// Grows the plant there as one use of bone meal would, when the hook returns; nothing for what bone meal does nothing to.
    pub fn grow(&self, pos: Pos) {
        self.ask(Change::Grow(pos.into()));
    }
    /// Moves on to a time of day (0 to 23999), when the hook returns: always forward, so `day()` never goes back. Only this
    /// dimension; nothing where time stands still.
    pub fn set_time(&self, time: i32) {
        self.ask(Change::Time(time));
    }
    /// Starts or ends rain, when the hook returns, for as long as vanilla's rain or dry weather lasts. Ending it ends thunder too.
    pub fn set_raining(&self, raining: bool) {
        self.ask(Change::Weather { rain: raining, thunder: false });
    }
    /// Starts a thunderstorm, or calms one to rain, when the hook returns.
    pub fn set_thundering(&self, thundering: bool) {
        self.ask(Change::Weather { rain: thundering || self.is_raining(), thunder: thundering });
    }
    /// The loot table a chest or the like still waits to be filled from, `"minecraft:chests/simple_dungeon"`; `None` once someone opened it.
    #[must_use]
    pub fn loot_table(&self, pos: Pos) -> Option<String> {
        let entity = self.world.get_block_entity(pos.into())?;
        entity.as_randomizable_container()?;
        // A hook never waits for a container's lock, which another thread may hold while it waits for the mod.
        let (send, table) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(entity.as_randomizable_container().and_then(|c| c.loot_table()).map(|l| l.loot_table().to_string())));
        // Tests run side by side, so it can take long there.
        table.recv_timeout(Duration::from_millis(if cfg!(test) { 5000 } else { 20 })).ok()?
    }
    /// Gives a player what a loot table rolls for them, when the hook returns, as a chest at `pos` would: with `loot_table` and saved data of
    /// who had theirs, a chest with loot for each player. What doesn't fit drops at their feet. Mods' `on_loot` sees it, as any loot.
    pub fn give_loot(&self, table: &str, pos: Pos, player: &EntityView<'_>) {
        let known = table.parse::<Identifier>().ok().filter(|t| crate::loot::LOOT_TABLES.by_key(t).is_some());
        match known {
            Some(table) => self.ask(Change::Loot { table, pos: pos.into(), player: player.entity().uuid() }),
            None => log::error!("[Weld API] mod `{}`: give_loot: there's no loot table \"{table}\"", self.owner),
        }
    }
    fn ask(&self, what: Change) {
        ask(self.world, what);
    }
}

pub(crate) fn ask(world: &Arc<SteelWorld>, what: Change) {
    writes::queue(world, writes::Change::World(Box::new(what)));
}

/// All ticks of a world's days; the time it stands at where it stands still.
fn clock(world: &SteelWorld) -> i64 {
    let kind = world.dimension_type;
    kind.fixed_time.or_else(|| world.clock_total_ticks(kind.default_clock?)).unwrap_or(0)
}

/// Entities near a place (`World::entities_near`).
#[must_use = "`.list()` gives them"]
pub struct Nearby<'a> {
    world: &'a Arc<SteelWorld>,
    owner: &'static str,
    at: DVec3,
    blocks: f64,
    of: Option<String>,
}

impl Nearby<'_> {
    /// Only one kind, `"minecraft:zombie"`, or those of a tag, `"#minecraft:undead"`.
    pub fn of(mut self, kind: impl AsRef<str>) -> Self {
        self.of = Some(kind.as_ref().to_owned());
        self
    }
    /// Only players.
    pub fn players(self) -> Self {
        self.of("minecraft:player")
    }
    /// The nearest first, at most 256.
    #[must_use]
    pub fn list(self) -> Vec<EntityView<'static>> {
        self.found().into_iter().map(EntityView::shared).collect()
    }
    fn found(self) -> Vec<SharedEntity> {
        let of: Option<Kinds> = match self.of.as_deref().map(|name| which!(name, entity_types, "kind of entity")).transpose() {
            Ok(of) => of,
            Err(why) => {
                wrong(self.owner, &format!("entities_near: {why}"));
                return Vec::new();
            }
        };
        let far = if self.blocks.is_finite() { self.blocks.clamp(0.0, FAR) } else { 0.0 };
        let (at, r) = (self.at, DVec3::splat(far));
        let (low, high) = (at - r, at + r);
        let away = |e: &dyn Entity| e.position().distance_squared(at);
        let found = self.world.get_entities_in_aabb_matching(&WorldAabb::new(low.x, low.y, low.z, high.x, high.y, high.z), |e| {
            let kind = e.entity_type();
            of.as_ref().is_none_or(|of| match of {
                Which::One(one) => std::ptr::eq(kind, *one),
                Which::Tag(tag) => REGISTRY.entity_types.is_in_tag(kind, tag),
            }) && !e.is_removed()
                && !e.is_spectator()
                && away(e) <= far * far
        });
        // Each distance once: asking an entity where it is takes a lock.
        let mut by_distance: Vec<_> = found.into_iter().map(|e| (away(e.as_ref()), e)).collect();
        by_distance.sort_by(|a, b| a.0.total_cmp(&b.0));
        by_distance.truncate(MOST);
        by_distance.into_iter().map(|(_, e)| e).collect()
    }
}

/// An explosion about to happen (`World::explosion`).
#[must_use = "it goes off with `.explode()`"]
pub struct Explosion<'a> {
    world: &'a Arc<SteelWorld>,
    blast: Blast,
}

impl Explosion<'_> {
    /// It leaves fires.
    pub const fn fire(mut self) -> Self {
        self.blast.fire = true;
        self
    }
    /// It hurts and throws about, and breaks nothing.
    pub const fn spares_blocks(mut self) -> Self {
        self.blast.spares_blocks = true;
        self
    }
    /// In whose name it hurts: who gets the kill, and whom animals and monsters turn on. By a mob, it breaks blocks only where the
    /// rule `mob_griefing` lets mobs. It hurts them too.
    pub fn by(mut self, entity: &EntityView<'_>) -> Self {
        self.blast.by = Some(entity.entity().uuid());
        self
    }
    /// When the hook returns.
    pub fn explode(self) {
        if self.blast.power.is_finite() && self.blast.power > 0.0 {
            ask(self.world, Change::Explode(self.blast));
        }
    }
}

pub(crate) struct Blast {
    pub at: DVec3,
    pub power: f32,
    pub fire: bool,
    pub spares_blocks: bool,
    pub by: Option<Uuid>,
}

/// One change to a world.
pub(crate) enum Change {
    Explode(Blast),
    Grow(BlockPos),
    Time(i32),
    Weather { rain: bool, thunder: bool },
    Carry(super::carried::Carry),
    Loot { table: Identifier, pos: BlockPos, player: uuid::Uuid },
}

/// Does a queued change.
pub(crate) fn apply(world: &Arc<SteelWorld>, what: Change) {
    match what {
        Change::Explode(blast) if super::happenings::may_explode() => {
            let by = blast.by.and_then(|id| entities::find_in(world, &id));
            let how = match &by {
                _ if blast.spares_blocks => ExplosionInteraction::None,
                Some(by) if by.as_player().is_none() => ExplosionInteraction::Mob,
                _ => ExplosionInteraction::Block,
            };
            let mut options = ExplosionOptions::new(blast.at, blast.power.min(STRONGEST), how);
            options.fire = blast.fire;
            options.damage_source = by.map(|by| DamageSource::explosion(None, Some(by)));
            world.explode(options);
        }
        Change::Explode(_) => {}
        Change::Grow(pos) => grow(world, pos),
        Change::Carry(carry) => super::carried::apply(world, &carry),
        Change::Loot { table, pos, player } => loot(world, &table, pos, &player),
        Change::Time(time) => {
            let kind = world.dimension_type;
            let Some(clock) = kind.default_clock.filter(|_| kind.fixed_time.is_none()) else { return };
            let Some(now) = world.clock_total_ticks(clock) else { return };
            let _ = world.set_clock_total_ticks(clock, now + (i64::from(time) - now).rem_euclid(DAY));
        }
        Change::Weather { rain, thunder } => {
            // As `/weather` without a time.
            let long = |ticks| rand::random_range(ticks);
            match (rain, thunder) {
                (false, _) => world.set_weather_parameters(long(12_000..=180_000), 0, false, false),
                (true, false) => world.set_weather_parameters(0, long(12_000..=24_000), true, false),
                (true, true) => world.set_weather_parameters(0, long(3_600..=15_600), true, true),
            }
        }
    }
}

/// Rolls a loot table for a player, as their opening a chest there would, and gives them all of it.
fn loot(world: &Arc<SteelWorld>, table: &Identifier, pos: BlockPos, player: &uuid::Uuid) {
    let Some(entity) = entities::find_in(world, player) else { return };
    use crate::entity::LivingEntity as _;
    let (Some(player), Some(table)) = (entity.as_player(), crate::loot::LOOT_TABLES.by_key(table)) else { return };
    let equipment = crate::entity::living_loot_equipment(player);
    let rolled = world.with_loot_random(Some(table), 0, |rng| {
        let ctx = crate::loot::LootContext::new(rng).with_world(world).with_origin(pos.get_center());
        table.get_random_items(&mut ctx.with_luck(player.get_luck()).with_this_entity(crate::entity::entity_loot_ref(player, Some(&equipment))))
    });
    match rolled {
        Ok(items) => {
            for item in items.into_iter().filter(|i| !i.is_empty()) {
                player.add_item_or_drop(item, crate::player::player_inventory::Prediction::ServerOnly);
            }
        }
        Err(e) => log::error!("[Weld API] give_loot: \"{}\": {e}", table.key),
    }
}

/// As SteelMC's bone meal on a block.
fn grow(world: &Arc<SteelWorld>, pos: BlockPos) {
    use crate::world::LevelReader as _;
    let state = world.get_block_state(pos);
    let Some(plant) = BLOCK_BEHAVIORS.get_behavior_for_state(state).and_then(|b| b.as_bonemealable()) else { return };
    if !plant.is_valid_bonemeal_target(state, world.as_ref(), pos) {
        return;
    }
    let mut rng = rand::rng();
    if plant.is_bonemeal_success(state, world, &mut rng, pos) {
        plant.perform_bonemeal(state, world, &mut rng, pos);
    }
    world.level_event(level_events::PARTICLES_AND_SOUND_PLANT_GROWTH, pos, 15, None);
}

/// What someone looks at (`EntityView::looks_at`).
pub enum LookedAt {
    /// A block, and which side of it.
    Block { pos: Pos, face: Face },
    Entity(EntityView<'static>),
}

/// The nearest block or entity in front of its eyes, within `range` blocks.
pub(crate) fn looks_at(entity: &dyn Entity, range: f64) -> Option<LookedAt> {
    let world = entity.level()?;
    let range = if range.is_finite() { range.clamp(0.0, FAR) } else { return None };
    let at = entity.position();
    let eyes = DVec3::new(at.x, entity.get_eye_y(), at.z);
    // Blocks by their outlines, as the crosshair does (SteelMC's view vector goes through grass, as arrows do).
    let context = BlockCollisionContext::entity(at.y, entity.is_descending());
    let block = world.clip(eyes, eyes + entity.look_angle() * range, ClipBlockShape::Outline, ClipFluid::None, context);
    let block = (!block.is_miss()).then_some(block);
    let seen = |e: &dyn Entity| !e.is_removed() && !e.is_spectator() && e.is_pickable();
    if let ViewVectorHitResult::Entity(hit) = get_hit_result_on_view_vector(&world, entity, range, seen)
        && block.as_ref().is_none_or(|b| b.location.distance_squared(eyes) > hit.location.distance_squared(eyes))
    {
        return Some(LookedAt::Entity(EntityView::shared(hit.entity)));
    }
    block.map(|b| LookedAt::Block { pos: b.block_pos.into(), face: b.direction.into() })
}

/// One change to an entity from here.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum More {
    Push(Vec3),
    Burn(i32),
    Name(Option<String>),
    Remove,
    Stays(bool),
    Mode(GameMode),
    Feed(i32, f32),
    Xp(i32),
    Take(String, u32),
    /// Another entity's id.
    Ride(String),
    /// A player's bag, in a hand or an extra slot by its name.
    OpenHeld(super::hooks::Hand),
    OpenWorn(String),
}

impl More {
    pub(crate) fn check(self) -> Result<Self, String> {
        match &self {
            Self::Push(v) if !DVec3::from(*v).is_finite() => Err("a push is by numbers".to_owned()),
            Self::Feed(_, saturation) if !saturation.is_finite() => Err("food is by numbers".to_owned()),
            Self::Take(name, _) => items(name).map(|_| self),
            _ => Ok(self),
        }
    }
}

/// Does a queued change to an entity.
pub(crate) fn change(owner: &str, entity: &SharedEntity, what: More) {
    match what {
        More::Push(by) => {
            entity.push_impulse(by.into());
            // Players move themselves: theirs is told what it is now.
            if entity.as_player().is_some() {
                entity.mark_hurt();
            }
        }
        More::Burn(ticks) if ticks > 0 => entity.ignite_for_ticks(ticks),
        More::Burn(_) => entity.clear_fire(),
        More::Name(_) | More::Remove if entity.as_player().is_some() => {
            wrong(owner, "a player can't be renamed or removed");
        }
        More::Name(name) => entity.set_custom_name(name.filter(|n| !n.is_empty()).map(TextComponent::plain)),
        More::Ride(on) => {
            if let Some(on) = entities::find(&on) {
                super::ride::ride(entity, &on);
            }
        }
        More::Remove => entity.set_removed(RemovalReason::Discarded),
        More::Stays(stays) => {
            if let Some(mob) = entity.as_mob() {
                *mob.mob_base().persistence_required().lock() = stays;
            }
        }
        More::Mode(_) | More::Feed(..) | More::Xp(_) | More::Take(..) | More::OpenHeld(_) | More::OpenWorn(_) => {
            if let Some(player) = entity.as_player() {
                change_player(player, what);
            }
        }
    }
}

fn change_player(player: &Player, what: More) {
    match what {
        More::Mode(mode) => {
            player.set_game_mode(game_type(mode));
        }
        More::Feed(food, saturation) => player.food_data.lock().add(food, saturation),
        More::Xp(points) => player.give_experience_points(points),
        More::OpenHeld(hand) => {
            super::kept::bag::open(player, super::kept::bag::Place::in_hand(player, super::entities::game_hand(hand)));
        }
        More::OpenWorn(slot) => super::kept::bag::open_worn(player, &slot),
        More::Take(name, n) if n > 0 => {
            if let Ok(which) = items(&name) {
                player.clear_or_count_matching_items(&|stack| is_one(&which, stack), i32::try_from(n).unwrap_or(i32::MAX));
            }
        }
        _ => {}
    }
}

impl EntityView<'_> {
    /// Where it is, to a fraction of a block: its feet.
    #[must_use]
    pub fn exact_pos(&self) -> Vec3 {
        self.entity().position().into()
    }
    /// Where its eyes are.
    #[must_use]
    pub fn eye_pos(&self) -> Vec3 {
        let at = self.entity().position();
        Vec3::new(at.x, self.entity().get_eye_y(), at.z)
    }
    /// The way it looks, one block long: `e.push_by(e.looking() * 0.5)` is half a block a tick forward.
    #[must_use]
    pub fn looking(&self) -> Vec3 {
        self.entity().look_angle().into()
    }
    /// How it moves, in blocks a tick. Players move themselves, so of theirs the server knows little but falls and pushes.
    #[must_use]
    pub fn velocity(&self) -> Vec3 {
        self.entity().velocity().into()
    }
    /// Pushes it, when the hook returns, in blocks a tick added to how it moves: `e.push(0.0, 0.5, 0.0)` tosses it up a block or so.
    pub fn push(&self, x: f64, y: f64, z: f64) {
        self.push_by(Vec3::new(x, y, z));
    }
    /// The same, by a `Vec3`.
    pub fn push_by(&self, by: Vec3) {
        self.more(More::Push(by));
    }
    /// The way it's turned, in degrees as F3 shows them: 0 south, 90 west, 180 north, -90 east.
    #[must_use]
    pub fn yaw(&self) -> f32 {
        self.entity().rotation().0
    }
    /// How far down it looks, in degrees: 90 straight down, -90 straight up.
    #[must_use]
    pub fn pitch(&self) -> f32 {
        self.entity().rotation().1
    }
    /// The nearest block or entity it looks at, within `range` blocks, at most 128. Players reach 4.5.
    #[must_use]
    pub fn looks_at(&self, range: f64) -> Option<LookedAt> {
        looks_at(self.entity(), range)
    }
    #[must_use]
    pub fn is_sneaking(&self) -> bool {
        self.entity().is_descending()
    }
    #[must_use]
    pub fn is_sprinting(&self) -> bool {
        self.entity().as_living_entity().is_some_and(crate::entity::LivingEntity::is_sprinting)
    }
    #[must_use]
    pub fn is_on_ground(&self) -> bool {
        self.entity().on_ground()
    }
    #[must_use]
    pub fn is_on_fire(&self) -> bool {
        self.entity().is_on_fire()
    }
    /// Sets it on fire for so many ticks, or puts it out with 0, when the hook returns. One that burns longer already goes on; Fire
    /// Protection shortens it.
    pub fn set_on_fire(&self, ticks: i32) {
        self.more(More::Burn(ticks));
    }
    /// The name a name tag gave it, or a mod.
    #[must_use]
    pub fn custom_name(&self) -> Option<String> {
        self.entity().custom_name().map(|_| self.entity().plain_text_name())
    }
    /// Names it as a name tag does, or takes its name away with `None`, when the hook returns. Not players.
    pub fn set_custom_name<'s>(&self, name: impl Into<Option<&'s str>>) {
        self.more(More::Name(name.into().map(str::to_owned)));
    }
    /// Takes it away, when the hook returns: no death, no drops. Not players.
    pub fn remove(&self) {
        self.more(More::Remove);
    }
    /// Whether it stays when nobody's near, as named mobs do; `true` for what never goes by itself.
    #[must_use]
    pub fn stays(&self) -> bool {
        self.entity().as_mob().is_none_or(|mob| mob.is_persistence_required() || mob.requires_custom_persistence())
    }
    /// Whether a mob stays when nobody's near, when the hook returns. Animals do anyway.
    pub fn set_stays(&self, stays: bool) {
        self.more(More::Stays(stays));
    }

    /// How a player plays; `None` for anyone else.
    #[must_use]
    pub fn game_mode(&self) -> Option<GameMode> {
        Some(self.entity().as_player()?.game_mode().into())
    }
    /// Changes how a player plays, when the hook returns.
    pub fn set_game_mode(&self, mode: GameMode) {
        self.more(More::Mode(mode));
    }
    /// A player's food, 0 to 20 (ten drumsticks); `None` for anyone else.
    #[must_use]
    pub fn food(&self) -> Option<i32> {
        fed(self.entity()).map(|(food, _)| food)
    }
    /// What a player has left before `food` goes down, at most as much as it.
    #[must_use]
    pub fn saturation(&self) -> Option<f32> {
        fed(self.entity()).map(|(_, saturation)| saturation)
    }
    /// Feeds a player, when the hook returns: bread is `feed(5, 6.0)`. Below 0 makes them hungry.
    pub fn feed(&self, food: i32, saturation: f32) {
        self.more(More::Feed(food, saturation));
    }
    /// A player's level of experience; `None` for anyone else.
    #[must_use]
    pub fn xp_level(&self) -> Option<i32> {
        xp_level(self.entity())
    }
    /// Gives a player experience points, when the hook returns, or takes them (below 0).
    pub fn give_xp(&self, points: i32) {
        self.more(More::Xp(points));
    }
    /// How many of an item, `"minecraft:gold_ingot"`, or of a tag's, `"#minecraft:logs"`, a player has in their inventory, their armour
    /// and off hand included; 0 for anyone else.
    #[must_use]
    pub fn count_items(&self, item: impl AsRef<str>) -> u32 {
        count_items(self.entity(), item.as_ref())
    }
    /// Takes up to `n` of them away, when the hook returns. What the hook did before isn't counted yet: ask `count_items` once, take once.
    pub fn take_items(&self, item: impl AsRef<str>, n: u32) {
        self.more(More::Take(item.as_ref().to_owned(), n));
    }
    pub(crate) fn more(&self, what: More) {
        entities::ask(self.entity(), Ask::More(what));
    }
}

/// A player's food and saturation.
pub(crate) fn fed(entity: &dyn Entity) -> Option<(i32, f32)> {
    let player = entity.as_player()?;
    patient(|| player.food_data.try_lock().map(|f| (f.food_level, f.saturation_level)))
}

pub(crate) fn xp_level(entity: &dyn Entity) -> Option<i32> {
    let player = entity.as_player()?;
    patient(|| player.experience.try_lock().map(|x| x.level()))
}

pub(crate) fn count_items(entity: &dyn Entity, name: &str) -> u32 {
    use crate::inventory::container::Container as _;
    let Some(player) = entity.as_player() else { return 0 };
    let which = match items(name) {
        Ok(which) => which,
        Err(why) => {
            wrong("count_items", &why);
            return 0;
        }
    };
    let count = patient(|| player.inventory.try_lock().map(|mut inv| inv.clear_or_count_matching_items(&|stack| is_one(&which, stack), 0, true)));
    count.map_or(0, |n| u32::try_from(n).unwrap_or(0))
}

#[cfg(test)]
pub(super) mod tests;
