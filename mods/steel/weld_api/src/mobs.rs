//! Mobs a mod adds (design, step9i.md): `reg.mob("ruby_golem").health(60.0).goals(|g| g.melee(1.0)).register()`.
//!
//! - **One Rust type for all of them** (`ModMobEntity`): SteelMC's factories get the entity's type, which leads to the mod's
//!   description (`MobDef`). `mob_factories` puts it in SteelMC's table for each.
//! - **Monster or not** is the description's to say, so `as_monster` and `as_enemy` are answered here, and what SteelMC
//!   leaves to each monster's own code (sounds, loot, light) asks the kind.
//! - **Animal or not** in the same way: `as_animal` and `as_ageable_mob`. The synced data is a squid's, which is a mob's with the two
//!   values of an ageable one; those are only sent when set.
//! - **Attributes** are vanilla's whole list for a mob with the described ones over it: SteelMC panics on a missing one.
//! - **Drops** are a loot table of their own, `<mod>:entities/<name>`; SteelMC would look in vanilla's namespace.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, OnceLock, Weak};

use glam::DVec3;
use simdnbt::borrow::NbtCompound as BorrowedNbtCompoundView;
use simdnbt::owned::NbtCompound;
use steel_protocol::packets::game::SoundSource;
use steel_registry::data_components::components::{CustomData, EntityData};
use steel_registry::data_components::vanilla_components::ENTITY_DATA;
use steel_registry::entity_data::EntityPose;
use steel_registry::entity_type::{EntityDimensions, EntityType, EntityTypeRef, MobCategory};
use steel_registry::item_stack::ItemStack;
use steel_registry::items::{Item, ItemRef};
use steel_registry::sound_event::SoundEventRef;
use steel_registry::vanilla_entity_data::SquidEntityData;
use steel_registry::{REGISTRY, RegistryExt as _, TaggedRegistryExt as _, vanilla_attributes, vanilla_entities};
use steel_utils::codec::VarInt;
use steel_utils::locks::SyncMutex;
use steel_utils::random::legacy_random::LegacyRandom;
use steel_utils::serial::WriteTo as _;
use steel_utils::types::{Difficulty, InteractionHand};
use steel_utils::{BlockPos, BlockStateId, Downcast as _, DowncastType, DowncastTypeKey, Identifier, WorldAabb};

use crate::behavior::InteractionResult;
use crate::behavior::items::SpawnEggItem;
use crate::entity::ai::goal::{
    BreedGoal, FloatGoal, FollowParentGoal, Goal as SteelGoal, HurtByTargetGoal, LookAtPlayerGoal, MeleeAttackGoal, NearestAttackableTargetGoal, PanicGoal,
    RandomLookAroundGoal, TemptGoal, WaterAvoidingRandomStrollGoal,
};
use crate::entity::ai::goal::leap_at_target::LeapAtTargetGoal;
use crate::entity::ai::goal::selector::GoalControls;
use crate::entity::damage::DamageSource;
use crate::entity::{
    AgeableMob, AgeableMobBase, Animal, AnimalBase, DefaultEntityPush, Enemy, Entity, EntityBase, EntityBaseLoad, EntityRegistry, EntitySpawnReason, EntitySyncedData, LivingEntity, LivingEntityBase, Mob, MobBase, Monster,
    PathfinderMob, SharedEntity, SpawnGroupData, sync_dirty_mob_effects,
};
use crate::loot::{LOOT_TABLES, LootTableRef};
use crate::physics::MoveResult;
use crate::player::Player;
use crate::world::{DifficultyInstance, World};

use super::loot::Loot;
use super::hooks::{Hook, ModRef};
use steel_registry::weld_names::Of;
use super::mob_animation::Animation;
use super::mob_code::{self, Code, Orders};
use super::mob_model::Model;
use super::sounds::did_you_mean;
use super::{ClientEntry, Kind, LookAlike, Registered, Registrar};

#[path = "mob.rs"]
mod words;
pub(crate) use words::{Goal, Target};
pub use super::mob_code::{MobContext, MobUseContext};
pub use words::{Goals, MobKind, MobSounds, MobSpec, ModMob, Order, RideSpec, Spawn, Targets};

/// What a mob has when its mod doesn't say.
const BASE: [(&str, f64); 3] = [("max_health", 20.0), ("movement_speed", 0.25), ("attack_damage", 2.0)];
/// How many chunks away players see one (vanilla's animals and golems).
const TRACKING_RANGE: i32 = 10;
/// The largest a mob can be, in blocks: SteelMC looks for entities only so far around a place.
const LARGEST: f32 = 32.0;
/// How far up and down one calls its kind (vanilla's number).
const CALL_HEIGHT: f64 = 10.0;
/// What a step without a word of its own is times a block's (vanilla's for a mob's own step sound).
const STEP_VOLUME: f32 = 0.15;

/// A mod's mob.
#[derive(Debug)]
pub struct MobDef {
    /// How it's ridden.
    pub(crate) ride: Option<RideSpec>,
    pub id: Identifier,
    /// Its mod.
    owner: &'static str,
    /// How it looks (`geo/<name>.geo.json`); a plain box without one.
    pub(crate) look: OnceLock<Model>,
    by: ModRef,
    pub(crate) code: Code,
    /// Its animations, read at start; messages name them by number.
    pub(crate) moves: OnceLock<Vec<Animation>>,
    pub name: String,
    pub entity_type: EntityTypeRef,
    pub kind: MobKind,
    /// Its loot table's name.
    loot: Identifier,
    xp: i32,
    despawns: bool,
    hurt: Option<SoundEventRef>,
    death: Option<SoundEventRef>,
    step: Option<SoundEventRef>,
    ambient: Option<SoundEventRef>,
    /// What it starts with of mods' attributes, for its players' games.
    of_mods: Vec<(Identifier, f64)>,
    pub(crate) goals: Vec<Goal>,
    targets: Vec<Hunts>,
    pub(super) spawns: Vec<Spawn>,
    /// The same, looked up once the biomes' tags are there.
    pub(super) appears: OnceLock<Vec<super::spawning::Appears>>,
    pub(super) food: Vec<String>,
    /// The items of `food`, once the tags are there.
    eats: OnceLock<HashSet<Identifier>>,
}

/// Whom it goes for, looked up.
#[derive(Debug, Clone)]
enum Hunts {
    WhoHurtMe { call: bool },
    Players,
    Kind(EntityTypeRef),
    Tag(Identifier),
}

impl MobDef {
    pub(super) fn monster(&self) -> bool {
        self.kind == MobKind::Monster
    }

    fn animal(&self) -> bool {
        self.kind == MobKind::Animal
    }

    fn eats(&self, stack: &ItemStack) -> bool {
        !stack.is_empty() && self.eats.get().is_some_and(|all| all.contains(&stack.item().key))
    }

    /// The description of one of the mods' types.
    fn of(entity_type: EntityTypeRef) -> Option<&'static Arc<Self>> {
        super::registered()?.mobs.iter().find(|d| std::ptr::eq(d.entity_type, entity_type))
    }
}

// ---- Registering ----

/// A mob being added (`Registrar::mob`).
#[must_use = "finish the mob with .register()"]
pub struct MobBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    id: String,
    spec: MobSpec,
    drops: Option<Loot>,
    code: Code,
}

impl<'r, 'a> MobBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, id: name.to_owned(), spec: MobSpec::default(), drops: None, code: Code::default() }
    }

    words::mob_words!();

    /// What it drops: `Loot::new().item("example_gems:ruby").count(1..=3)`, and so on. Instead, a file of the mod's can say it,
    /// `data/<mod id>/loot_table/entities/<name>.json`. Without either: nothing.
    pub fn drops(mut self, loot: Loot) -> Self {
        self.drops = Some(loot);
        self
    }

    /// Runs every `ticks` ticks for each of them (20 are a second), while its chunk is active and it's alive:
    /// `.on_tick(100, |ctx| ctx.me().heal(1.0))`.
    pub fn on_tick(mut self, ticks: u32, hook: impl Fn(&MobContext<'_>) + Send + Sync + 'static) -> Self {
        self.code.tick = Some((ticks, Hook::Native(Arc::new(hook))));
        self
    }

    /// Runs when a player right-clicks one: true when that did something (their arm swings). It then takes the click also when the answer
    /// is false, so what's in their hand isn't used on something behind it.
    pub fn on_use(mut self, hook: impl Fn(&MobUseContext<'_>) -> bool + Send + Sync + 'static) -> Self {
        self.code.used = Some(Hook::Native(Arc::new(hook)));
        self
    }

    /// `Registrar::on_entity_damaged`, for this mob only.
    pub fn on_hurt(self, hook: impl Fn(&super::events_ii::DamagedEvent<'_>) + Send + Sync + 'static) -> Self {
        let kind = format!("{}:{}", self.reg.owner, self.id);
        self.reg.on_entity_damaged(move |ev| {
            if ev.entity().kind() == kind {
                hook(ev);
            }
        });
        self
    }

    /// `Registrar::on_entity_death`, for this mob only.
    pub fn on_death(self, hook: impl Fn(&super::events_ii::DeathEvent<'_>) + Send + Sync + 'static) -> Self {
        let kind = format!("{}:{}", self.reg.owner, self.id);
        self.reg.on_entity_death(move |ev| {
            if ev.entity().kind() == kind {
                hook(ev);
            }
        });
        self
    }

    /// All of it at once (packages send it so).
    pub(crate) fn package(mut self, spec: MobSpec, drops: Option<Loot>, code: Code) -> Self {
        self.spec = spec;
        self.drops = drops;
        self.code = code;
        self
    }

    /// Adds the mob, `<mod id>:<name>`.
    pub fn register(self) -> ModMob {
        let Self { reg, id: name, spec, drops, code } = self;
        let Some(id) = reg.own_key(&name) else { return ModMob("") };
        let handle = ModMob(Box::leak(id.to_string().into_boxed_str()));
        if reg.registry.entity_types.by_key(&id).is_some() {
            reg.error(format_args!("mob \"{id}\" is registered twice"));
            return handle;
        }
        let mut errors = Vec::new();
        let (width, height) = spec.size;
        let fits = |n: f32| n.is_finite() && n > 0.0 && n <= LARGEST;
        if !fits(width) || !fits(height) {
            errors.push(format!("size: {width} by {height} isn't one (each more than 0, at most {LARGEST})"));
        }
        if spec.eyes.is_some_and(|e| !(0.0..=height).contains(&e)) {
            errors.push(format!("eyes: they must be between 0 and its height, {height}"));
        }
        let (attributes, of_mods) = attributes(reg, &spec, &mut errors);
        if spec.goals.iter().any(|g| matches!(g, Goal::Melee(_))) && !spec.attributes.iter().any(|(a, _)| a == "minecraft:attack_damage" || a == "attack_damage") {
            errors.push("`melee` in its goals needs `.attack(..)`, how hard it hits".to_owned());
        }
        for goal in &spec.goals {
            if let Goal::Melee(speed) | Goal::Panic(speed) | Goal::Stroll(speed) | Goal::Breed(speed) | Goal::FollowFood(speed) | Goal::FollowParent(speed) = goal
                && !(speed.is_finite() && *speed > 0.0)
            {
                errors.push(format!("goals: the speed {speed} isn't more than 0"));
            }
        }
        let family = spec.goals.iter().any(|g| matches!(g, Goal::Breed(_) | Goal::FollowFood(_) | Goal::FollowParent(_)));
        if spec.kind != MobKind::Animal && (family || !spec.food.is_empty()) {
            errors.push("`food`, `breed`, `follow_food` and `follow_parent` are for animals: `reg.animal(..)`".to_owned());
        } else if spec.food.is_empty() && spec.goals.iter().any(|g| matches!(g, Goal::Breed(_) | Goal::FollowFood(_))) {
            errors.push("`breed` and `follow_food` in its goals need `.food(..)`, what it eats".to_owned());
        }
        if code.tick.as_ref().is_some_and(|(every, _)| *every == 0) {
            errors.push("on_tick: every 0 ticks; at least 1".to_owned());
        }
        errors.extend(spec.ride.as_ref().and_then(super::ride::check));
        for spawn in &spec.spawns {
            errors.extend(super::spawning::check(spawn, spec.despawns.unwrap_or(spec.kind == MobKind::Monster)));
        }
        let targets = targets(reg, &id, &spec, &mut errors);
        let [hurt, death, step, ambient] = sounds(reg, &spec.sounds, &mut errors);
        if !errors.is_empty() {
            for e in errors {
                reg.error(format_args!("mob \"{id}\": {e}"));
            }
            return handle;
        }
        let entity_type = entity_type(id.clone(), &spec, attributes);
        reg.registry.entity_types.register(entity_type);
        for (attribute, value) in &of_mods {
            reg.out.attributes.start_with(&id, attribute.clone(), *value, reg.owner);
        }
        let loot = Identifier::new(id.namespace.to_string(), format!("entities/{}", id.path));
        if let Some(drops) = drops {
            reg.mob_drops.push((reg.owner, loot.clone(), drops));
        }
        let shown = spec.name.unwrap_or_else(|| super::title_case(&name));
        if spec.egg {
            spawn_egg(reg, entity_type, &shown, spec.sounds.like.as_deref());
        }
        reg.out.entries.push((Of::EntityType, id.clone()));
        reg.out.mobs.push(Arc::new(MobDef {
            name: shown,
            owner: reg.owner,
            by: ModRef::of(reg.owner),
            code,
            look: OnceLock::new(),
            moves: OnceLock::new(),
            entity_type,
            kind: spec.kind,
            loot,
            xp: i32::try_from(spec.xp).unwrap_or(i32::MAX),
            despawns: spec.despawns.unwrap_or(spec.kind == MobKind::Monster),
            hurt,
            death,
            step,
            ambient,
            of_mods,
            ride: spec.ride,
            goals: spec.goals,
            targets,
            spawns: spec.spawns,
            appears: OnceLock::new(),
            food: spec.food,
            eats: OnceLock::new(),
            id,
        }));
        handle
    }
}

/// What animals eat, once the mods' items and tags are there.
pub(super) fn look_up_food(reg: &mut Registrar<'_>) {
    for m in &reg.out.mobs {
        let mut eats = HashSet::new();
        for name in &m.food {
            let items = &reg.registry.items;
            let (tag, key) = name.strip_prefix('#').map_or((false, name.as_str()), |t| (true, t));
            let key = key.parse::<Identifier>().ok();
            if tag && let Some(all) = key.as_ref().and_then(|k| items.get_tag(k)) {
                eats.extend(all.iter().map(|i| i.key.clone()));
            } else if !tag && let Some(item) = key.as_ref().and_then(|k| items.by_key(k)) {
                eats.insert(item.key.clone());
            } else {
                let near = if tag { String::new() } else { did_you_mean(name, items.iter().map(|(_, i)| &i.key)) };
                let what = if tag { "item tag" } else { "item" };
                reg.errors.push(format!("mod `{}`: mob \"{}\": food: there's no {what} \"{name}\"{near}", m.id.namespace, m.id));
            }
        }
        let _ = m.eats.set(eats);
    }
}

/// A mob's spawn egg, `<name>_spawn_egg`: SteelMC's own, with this mob in it.
fn spawn_egg(reg: &mut Registrar<'_>, mob: EntityTypeRef, name: &str, sounds_like: Option<&str>) {
    let key = Identifier::new(mob.key.namespace.to_string(), format!("{}_spawn_egg", mob.key.path));
    if reg.registry.items.by_key(&key).is_some() {
        reg.error(format_args!("mob \"{}\": `.spawn_egg()` adds the item \"{key}\", which the mod has already", mob.key));
        return;
    }
    let egg_like = |mob: &str| reg.registry.items.by_key(&Identifier::vanilla(format!("{}_spawn_egg", mob.trim_start_matches("minecraft:"))));
    let Some(source) = sounds_like.and_then(egg_like).or_else(|| egg_like("pig")) else {
        reg.error(format_args!("mob \"{}\": this Minecraft has no spawn egg to start from", mob.key));
        return;
    };
    let name = format!("{name} Spawn Egg");
    let mut item = Item::new(key.clone(), super::translated_name("item", &key, &name), None);
    Registrar::copy_components(&mut item, source, source);
    item.components.set(ENTITY_DATA, Some(EntityData::new(mob, CustomData::try_from_compound(NbtCompound::new()).expect("nothing in it is wrong"))));
    let item: ItemRef = Box::leak(Box::new(item));
    reg.registry.items.register(item);
    reg.item_behaviors.push((reg.owner, item, Box::new(|_| Box::new(SpawnEggItem))));
    reg.out.items.push(item);
    reg.out.look_alikes.push(LookAlike { kind: Kind::Item, modded: key.clone(), vanilla: source.key.clone() });
    reg.out.client.push(ClientEntry {
        kind: Kind::Item,
        id: key,
        copy_of: source.key.clone(),
        looks_like: source.key.clone(),
        name,
        block_item: false,
        block: None,
        model: None,
        light: None,
        components: Vec::new(),
        egg_of: Some(mob.key.clone()),
        places: None,
        own: None,
    });
}

/// Reads the mobs' models from the mods' files. What's wrong in one stops the start; what's missing is a warning.
fn read_models(mobs: &[Arc<MobDef>], assets: &[(&str, &[u8])]) -> (Vec<(&'static str, String)>, Vec<String>) {
    let (mut errors, mut warnings) = (Vec::new(), Vec::new());
    let file = |path: &str| assets.iter().rev().find(|(p, _)| *p == path).map(|(_, bytes)| *bytes);
    for m in mobs {
        let path = format!("assets/{}/geo/{}.geo.json", m.id.namespace, m.id.path);
        match file(&path).map(Model::read) {
            None => warnings.push(format!("mob \"{}\" has no model ({path}, from Blockbench), so it's a plain box", m.id)),
            Some(Ok(model)) => {
                let path = format!("assets/{}/animations/{}.animation.json", m.id.namespace, m.id.path);
                match file(&path).map(|bytes| Animation::read(bytes, &model)) {
                    None => {}
                    Some(Ok(moves)) => {
                        let _ = m.moves.set(moves);
                    }
                    Some(Err(wrong)) => errors.extend(wrong.into_iter().map(|e| (m.owner, format!("{path}: {e}")))),
                }
                let _ = m.look.set(model);
            }
            Some(Err(wrong)) => errors.extend(wrong.into_iter().map(|e| (m.owner, format!("{path}: {e}")))),
        }
        let picture = format!("assets/{}/textures/entity/{}.png", m.id.namespace, m.id.path);
        if file(&picture).is_none() {
            warnings.push(format!("mob \"{}\" has no picture ({picture})", m.id));
        }
    }
    for (path, _) in assets {
        let Some(rest) = path.strip_prefix("assets/") else { continue };
        let Some(((namespace, name), end, what)) = rest
            .split_once("/geo/")
            .map(|p| (p, ".geo.json", "model"))
            .or_else(|| rest.split_once("/animations/").map(|p| (p, ".animation.json", "animations")))
        else {
            continue;
        };
        let name = name.strip_suffix(end).unwrap_or(name);
        match mobs.iter().find(|m| m.id.namespace == namespace && m.id.path == name) {
            None => warnings.push(format!("{path}: `{namespace}` has no mob \"{name}\", so nothing uses this {what} file")),
            Some(_) if what == "animations" && file(&format!("assets/{namespace}/geo/{name}.geo.json")).is_none() => {
                warnings.push(format!("{path}: the mob has no model for these to move"));
            }
            Some(_) => {}
        }
    }
    (errors, warnings)
}

/// Once every mod registered: a player whose game doesn't know the mobs can't be let in, so that setting stops the start.
pub(super) fn check_start(reg: &mut Registrar<'_>) {
    let Some(first) = reg.out.mobs.first().map(|m| m.id.clone()) else { return };
    if !super::companion::settings().require_companion {
        reg.owner = super::weld::ID;
        reg.error(format_args!(
            "`require_companion = false` in config/weld/weld_api.toml can't go with mods' mobs (\"{first}\"): a game without Weld Client doesn't know them and \
             would be disconnected. Set it to true, or leave the mod out"
        ));
    }
    let (errors, warnings) = read_models(&reg.out.mobs, &super::bundle::assets(&reg.out));
    for (owner, error) in errors {
        reg.owner = owner;
        reg.error(format_args!("{error}"));
    }
    for warning in warnings {
        log::warn!("[Weld API] {warning}");
    }
}

/// The animations asked for since the last tick's packets: the world, the mob's number, the animation's, and whether it starts.
static PLAYS: SyncMutex<Vec<(usize, i32, usize, bool)>> = SyncMutex::new(Vec::new());

fn number_of(world: &Arc<World>) -> usize {
    Arc::as_ptr(world).addr()
}

/// `EntityView::play` and `stop_playing`, once the hook returned.
pub(crate) fn play(world: &Arc<World>, entity: &dyn Entity, animation: &str, start: bool) -> Result<(), String> {
    let Some(mob) = entity.downcast_ref::<ModMobEntity>() else {
        return Err(format!("{} isn't a mod's mob, and only those have animations by name", entity.entity_type().key));
    };
    if matches!(animation, "idle" | "walk" | "death") {
        return Err(format!("\"{animation}\" plays by itself"));
    }
    let moves = mob.def().moves.get().map_or(&[][..], Vec::as_slice);
    let Some(i) = moves.iter().position(|a| a.name == animation) else {
        let has: Vec<&str> = moves.iter().map(|a| &*a.name).collect();
        return Err(format!("{} has no animation \"{animation}\"; it has: {}", mob.def().id, if has.is_empty() { "none".to_owned() } else { has.join(", ") }));
    };
    PLAYS.lock().push((number_of(world), entity.id(), i, start));
    Ok(())
}

/// Hook (`after` the tick's packets about entities): sends them to who sees the mob.
pub fn flush_plays(world: &Arc<World>, _sent: &mut ()) {
    for (mob, animation, start) in take_plays(world) {
        let mut payload = Vec::with_capacity(8);
        let _ = VarInt(mob).write(&mut payload);
        let _ = VarInt(i32::try_from(animation).unwrap_or(i32::MAX)).write(&mut payload);
        payload.push(u8::from(start));
        for id in world.entity_tracker().tracking_player_ids(mob) {
            if let Some(player) = world.players.get_by_entity_id(id).filter(|p| super::menus::has_client(p)) {
                super::hud::send_weld(&player, "play", &payload);
            }
        }
    }
}

fn take_plays(world: &Arc<World>) -> Vec<(i32, usize, bool)> {
    let here = number_of(world);
    PLAYS.lock().extract_if(.., |p| p.0 == here).map(|(_, mob, animation, start)| (mob, animation, start)).collect()
}

/// Their part of the content list (format 17): the count of vanilla's their numbers follow, and what the game needs of each.
pub(crate) fn json(registered: &Registered) -> String {
    use serde_json::json;
    if registered.mobs.is_empty() {
        return String::new();
    }
    let mobs = registered.mobs.iter().map(|m| {
        let size = &m.entity_type.dimensions;
        let vanilla = m.entity_type.default_attributes.iter().map(|(name, value)| json!({ "id": format!("minecraft:{name}"), "value": value }));
        let of_mods = m.of_mods.iter().map(|(id, value)| json!({ "id": id.to_string(), "value": value }));
        let mut mob = json!({
            "id": m.id.to_string(),
            "kind": match m.kind {
                MobKind::Creature => "creature",
                MobKind::Animal => "animal",
                MobKind::Monster => "monster",
            },
            "width": size.width,
            "height": size.height,
            "eyes": size.eye_height,
            "fire_immune": m.entity_type.fire_immune,
            "attributes": vanilla.chain(of_mods).collect::<Vec<_>>(),
        });
        // As a used block: the player's game leaves the click to the server.
        if m.code.used.is_some() {
            mob["used"] = json!(true);
        }
        // Format 20: how it's ridden.
        if let Some(ride) = &m.ride {
            mob["ride"] = json!({ "speed": ride.speed, "flies": ride.flies, "seats": ride.seats });
        }
        if m.animal() {
            let mut food: Vec<String> = m.eats.get().into_iter().flatten().map(ToString::to_string).collect();
            food.sort_unstable();
            mob["food"] = json!(food);
        }
        if let Some(look) = m.look.get() {
            mob["model"] = look.json();
        }
        if let Some(moves) = m.moves.get() {
            mob["animations"] = moves.iter().map(Animation::json).collect();
        }
        mob
    });
    format!("  \"vanilla_entity_types\": {},\n  \"mobs\": {},\n", registered.vanilla_entity_types, serde_json::Value::Array(mobs.collect()))
}

/// Vanilla's list for a mob with the described values over it, and what mods' own attributes start with.
#[expect(clippy::type_complexity, reason = "two lists, taken apart at once")]
fn attributes(reg: &Registrar<'_>, spec: &MobSpec, errors: &mut Vec<String>) -> (&'static [(&'static str, f64)], Vec<(Identifier, f64)>) {
    let mut list = vanilla_entities::ENDERMITE.default_attributes.to_vec();
    let mut set = |name: &str, value: f64| match list.iter_mut().find(|(n, _)| *n == name) {
        Some(has) => has.1 = value,
        None => list.push((Box::leak(name.to_owned().into_boxed_str()), value)),
    };
    for (name, value) in BASE {
        set(name, value);
    }
    if spec.kind == MobKind::Animal {
        // How near food must be for it to come (vanilla's).
        set("tempt_range", 10.0);
    }
    let mut of_mods = Vec::new();
    let known = &reg.registry.attributes;
    for (name, value) in &spec.attributes {
        let Some(found) = name.parse::<Identifier>().ok().and_then(|k| known.by_key(&k)) else {
            errors.push(format!(
                "attribute: \"{name}\" is not an attribute yet{} (another mod's is there when that mod loads first: `after` in mod.toml)",
                did_you_mean(name, known.iter().map(|(_, a)| &a.key))
            ));
            continue;
        };
        if !value.is_finite() {
            errors.push(format!("attribute: the value of \"{name}\" isn't a number"));
        } else if found.key.namespace == Identifier::VANILLA_NAMESPACE {
            set(&found.key.path, *value);
        } else {
            of_mods.retain(|(k, _)| *k != found.key);
            of_mods.push((found.key.clone(), *value));
        }
    }
    (Box::leak(list.into_boxed_slice()), of_mods)
}

fn targets(reg: &mut Registrar<'_>, id: &Identifier, spec: &MobSpec, errors: &mut Vec<String>) -> Vec<Hunts> {
    let mut out = Vec::new();
    for target in &spec.targets {
        match target {
            Target::WhoHurtMe { call } => out.push(Hunts::WhoHurtMe { call: *call }),
            Target::Nearest(name) if name == "minecraft:player" => out.push(Hunts::Players),
            Target::Nearest(name) => {
                let types = &reg.registry.entity_types;
                if let Some(tag) = name.strip_prefix('#') {
                    match tag.parse::<Identifier>() {
                        Ok(tag) => {
                            reg.tags.need("entity_type", tag.to_string(), format!("mod `{}`: mob \"{id}\": targets: entity type tag \"{tag}\" doesn't exist", reg.owner));
                            out.push(Hunts::Tag(tag));
                        }
                        Err(_) => errors.push(format!("targets: \"{name}\" is not a tag's name")),
                    }
                } else if let Some(kind) = name.parse::<Identifier>().ok().and_then(|k| types.by_key(&k)) {
                    out.push(Hunts::Kind(kind));
                } else {
                    errors.push(format!("targets: \"{name}\" is not a kind of entity yet{}", did_you_mean(name, types.iter().map(|(_, t)| &t.key))));
                }
            }
        }
    }
    out
}

/// Hurt, death, step and ambient.
fn sounds(reg: &Registrar<'_>, words: &MobSounds, errors: &mut Vec<String>) -> [Option<SoundEventRef>; 4] {
    let known = &reg.registry.sound_events;
    let like = words.like.as_deref().and_then(|name| {
        let id = name.parse::<Identifier>().ok().filter(|k| k.namespace == Identifier::VANILLA_NAMESPACE && reg.registry.entity_types.by_key(k).is_some());
        if id.is_none() {
            errors.push(format!("sounds: \"{name}\" is not one of the game's mobs{}", did_you_mean(name, reg.registry.entity_types.iter().map(|(_, t)| &t.key))));
        }
        id
    });
    let mut one = |own: &Option<String>, which: &str| match own {
        Some(name) => {
            let found = name.parse::<Identifier>().ok().and_then(|k| known.by_key(&k));
            if found.is_none() {
                errors.push(format!("sounds: \"{name}\" is not a sound yet{}", did_you_mean(name, known.iter().map(|(_, s)| &s.key))));
            }
            found
        }
        None => like.as_ref().and_then(|mob| known.by_key(&Identifier::vanilla(format!("entity.{}.{which}", mob.path)))),
    };
    [one(&words.hurt, "hurt"), one(&words.death, "death"), one(&words.step, "step"), one(&words.ambient, "ambient")]
}

fn entity_type(key: Identifier, spec: &MobSpec, default_attributes: &'static [(&'static str, f64)]) -> EntityTypeRef {
    let (width, height) = spec.size;
    let monster = spec.kind == MobKind::Monster;
    let like = &vanilla_entities::ENDERMITE;
    Box::leak(Box::new(EntityType {
        key,
        client_tracking_range: TRACKING_RANGE,
        update_interval: like.update_interval,
        track_deltas: like.track_deltas,
        dimensions: super::ride::seated(
            spec.eyes.map_or_else(|| EntityDimensions::with_default_eye_height(width, height), |eyes| EntityDimensions::new(width, height, eyes)),
            spec.ride.as_ref(),
        ),
        fixed: false,
        mob_category: if monster { MobCategory::Monster } else { MobCategory::Creature },
        spawn_placement: None,
        fire_immune: spec.fire_immune,
        summonable: true,
        allowed_in_peaceful: !monster,
        can_spawn_far_from_player: !monster,
        can_serialize: true,
        only_op_can_set_nbt: false,
        is_abstract_boat: false,
        is_abstract_minecart: false,
        is_projectile: false,
        is_abstract_arrow: false,
        is_abstract_horse: false,
        is_abstract_nautilus: false,
        flags: like.flags,
        default_attributes,
    }))
}

/// Hook (`tail` on `EntityRegistry::new`): how the mods' mobs are made and loaded.
pub fn mob_factories(registry: &mut EntityRegistry) {
    for def in super::registered().map_or(&[][..], |r| &r.mobs) {
        // A registry of only vanilla's (some of SteelMC's tests) doesn't have them.
        if REGISTRY.entity_types.by_key(&def.id).is_none() {
            continue;
        }
        registry.register(def.entity_type, |entity_type, id, position, world| Arc::new(ModMobEntity::new(entity_type, id, position, world)));
        registry.register_load(def.entity_type, |entity_type, load| Arc::new(ModMobEntity::from_saved(entity_type, load)));
    }
}

/// Hook (`head` on `SpawnPlacements::check_spawner_spawn_rules`): SteelMC lets a spawner make a kind without a rule anywhere, so
/// the mods' monsters get vanilla's for the dark here.
pub fn spawner_rule(entity_type: &mut EntityTypeRef, world: &mut &World, pos: &mut BlockPos, _random: &mut &mut dyn rand::Rng) -> Option<bool> {
    let def = MobDef::of(entity_type)?;
    // In Peaceful SteelMC says no by itself.
    (def.monster() && world.difficulty() != Difficulty::Peaceful).then(|| dark_enough(world, *pos))
}

/// Vanilla's rule for monsters.
pub(super) fn dark_enough(world: &World, pos: BlockPos) -> bool {
    ModMobEntity::is_dark_enough_to_spawn(world, pos, &mut LegacyRandom::from_seed(rand::random()))
}

// ---- The entity ----

/// A mod's mob in a world.
pub struct ModMobEntity {
    def: &'static MobDef,
    base: EntityBase,
    living_base: LivingEntityBase,
    mob_base: MobBase,
    /// An animal's; the others' are never asked for.
    ageable_base: AgeableMobBase,
    animal_base: AnimalBase,
    entity_data: SyncMutex<SquidEntityData>,
    orders: SyncMutex<Orders>,
}

// SAFETY: The owner-scoped type key uniquely identifies ModMobEntity.
unsafe impl DowncastType for ModMobEntity {
    const TYPE_KEY: DowncastTypeKey = DowncastTypeKey::new("weld:entity/mod_mob");
}

impl ModMobEntity {
    #[must_use]
    pub fn new(entity_type: EntityTypeRef, id: i32, position: DVec3, world: Weak<World>) -> Self {
        Self::with_base(EntityBase::new(id, position, entity_type.dimensions, world), entity_type)
    }

    #[must_use]
    pub fn from_saved(entity_type: EntityTypeRef, load: EntityBaseLoad) -> Self {
        Self::with_base(EntityBase::from_load(load, entity_type.dimensions), entity_type)
    }

    fn with_base(base: EntityBase, entity_type: EntityTypeRef) -> Self {
        let def: &'static MobDef = MobDef::of(entity_type).expect("only the mods' types are given to this factory");
        let living_base = LivingEntityBase::new(entity_type);
        let mob_base = MobBase::new();
        mob_base.set_xp_reward(def.xp);
        if def.animal() {
            AnimalBase::initialize_pathfinding_malus(&mob_base);
        }
        let mut entity_data = SquidEntityData::new();
        living_base.initialize_synced_data(&mut entity_data);
        {
            let mut goals = mob_base.goal_selector().lock();
            for (priority, goal) in (0..).zip(&def.goals) {
                match *goal {
                    Goal::Float => goals.add_goal(priority, FloatGoal::new(&mob_base)),
                    Goal::Melee(speed) => goals.add_goal(priority, MeleeAttackGoal::new(speed, false)),
                    Goal::Leap(height) => goals.add_goal(priority, LeapAtTargetGoal::new(height)),
                    Goal::Panic(speed) => goals.add_goal(priority, PanicGoal::new(speed)),
                    Goal::Stroll(speed) => goals.add_goal(priority, WaterAvoidingRandomStrollGoal::new(speed)),
                    Goal::LookAtPlayers(distance) => goals.add_goal(priority, LookAtPlayerGoal::new(f64::from(distance))),
                    Goal::LookAround => goals.add_goal(priority, RandomLookAroundGoal::new()),
                    Goal::Breed(speed) => goals.add_goal(priority, BreedGoal::new(speed)),
                    Goal::FollowFood(speed) => goals.add_goal(priority, TemptGoal::new(speed, |stack| def.eats(stack), false)),
                    Goal::FollowParent(speed) => goals.add_goal(priority, FollowParentGoal::new(speed)),
                    Goal::Orders => {
                        goals.add_goal(priority, mob_code::WalkGoal::default());
                        goals.add_goal(priority, mob_code::LookGoal)
                    }
                };
            }
        }
        {
            let mut targets = mob_base.target_selector().lock();
            targets.add_goal(-1, mob_code::FightGoal::default());
            for (priority, target) in (0..).zip(&def.targets) {
                match target {
                    Hunts::WhoHurtMe { call: false } => targets.add_goal(priority, HurtByTargetGoal::new()),
                    Hunts::WhoHurtMe { call: true } => targets.add_goal(priority, CallsItsKind(HurtByTargetGoal::new())),
                    Hunts::Players => targets.add_goal(priority, NearestAttackableTargetGoal::new_for_players(true, |_, _| true)),
                    Hunts::Kind(kind) => {
                        let kind = *kind;
                        targets.add_goal(priority, NearestAttackableTargetGoal::new(true, move |e, _| std::ptr::eq(e.entity_type(), kind)))
                    }
                    Hunts::Tag(tag) => {
                        let tag = tag.clone();
                        targets.add_goal(priority, NearestAttackableTargetGoal::new(true, move |e, _| REGISTRY.entity_types.is_in_tag(e.entity_type(), &tag)))
                    }
                };
            }
        }
        let (ageable_base, animal_base) = (AgeableMobBase::new(), AnimalBase::new());
        Self { def, base, living_base, mob_base, ageable_base, animal_base, entity_data: SyncMutex::new(entity_data), orders: SyncMutex::default() }
    }

    /// What its mod said about it.
    #[must_use]
    pub const fn def(&self) -> &'static MobDef {
        self.def
    }

    /// Whether its rider flies it.
    fn flies(&self) -> bool {
        self.def.ride.as_ref().is_some_and(|r| r.flies)
    }

    pub(crate) const fn orders(&self) -> &SyncMutex<Orders> {
        &self.orders
    }
}

/// `who_hurt_me_or_mine`: SteelMC's goal finds the ones to call by their Rust type, which all mods' mobs share.
struct CallsItsKind(HurtByTargetGoal);

impl SteelGoal for CallsItsKind {
    fn controls(&self) -> GoalControls {
        self.0.controls()
    }
    fn can_use(&mut self, mob: &dyn PathfinderMob) -> bool {
        self.0.can_use(mob)
    }
    fn can_continue_to_use(&mut self, mob: &dyn PathfinderMob) -> bool {
        self.0.can_continue_to_use(mob)
    }
    fn start(&mut self, mob: &dyn PathfinderMob) {
        self.0.start(mob);
        let (Some(world), Some(target)) = (mob.level(), mob.target()) else { return };
        let (at, me) = (mob.position(), mob.uuid());
        let within = mob.attributes().lock().get_value(vanilla_attributes::FOLLOW_RANGE).unwrap_or(16.0);
        let around = WorldAabb::new(at.x, at.y, at.z, at.x + 1.0, at.y + 1.0, at.z + 1.0).inflate_xyz(within, CALL_HEIGHT, within);
        let kind = mob.entity_type();
        for other in world.get_entities_in_aabb_matching(&around, |e| {
            e.uuid() != me && std::ptr::eq(e.entity_type(), kind) && e.as_mob().is_some_and(|m| m.target().is_none() && !m.is_allied_to(target.as_ref()))
        }) {
            if let Some(other) = other.as_mob() {
                let _ = other.set_target(Some(&target));
            }
        }
    }
    fn stop(&mut self, mob: &dyn PathfinderMob) {
        self.0.stop(mob);
    }
}

impl DefaultEntityPush for ModMobEntity {}

impl Entity for ModMobEntity {
    fn is_hard_collision_relevant(&self) -> bool {
        false
    }

    fn as_default_entity_push(&self) -> Option<&dyn DefaultEntityPush> {
        Some(self)
    }

    fn as_monster(&self) -> Option<&dyn Monster> {
        self.def.monster().then_some(self)
    }

    fn as_animal(&self) -> Option<&dyn Animal> {
        self.def.animal().then_some(self)
    }

    fn as_ageable_mob(&self) -> Option<&dyn AgeableMob> {
        self.def.animal().then_some(self)
    }

    fn as_enemy(&self) -> Option<&dyn Enemy> {
        self.def.monster().then_some(self)
    }

    fn base(&self) -> &EntityBase {
        &self.base
    }

    fn entity_type(&self) -> EntityTypeRef {
        self.def.entity_type
    }

    fn base_tick(&self) {
        if self.flies() {
            self.reset_fall_distance();
        }
        Mob::base_tick_mob(self);
    }

    fn controlling_passenger(&self) -> Option<SharedEntity> {
        super::ride::steers(self).or_else(|| self.controlling_passenger_mob())
    }

    fn can_add_passenger(&self, _passenger: &dyn Entity) -> bool {
        super::ride::has_room(self)
    }

    fn is_flying_vehicle(&self) -> bool {
        self.flies()
    }

    fn dimensions_for_pose(&self, _pose: EntityPose) -> EntityDimensions {
        self.def.entity_type.dimensions.scale(LivingEntity::get_scale(self) * LivingEntity::get_age_scale(self))
    }

    fn synced_data(&self) -> Option<&dyn EntitySyncedData> {
        Some(&self.entity_data)
    }

    fn update_data_before_sync(&self) {
        if let Some(display) = sync_dirty_mob_effects(&self.living_base, &self.entity_data) {
            self.entity_data.set_base_glowing_flag(self.has_glowing_tag() || display.glowing);
        }
    }

    #[expect(clippy::cast_possible_truncation, reason = "a step is a small number")]
    fn max_up_step(&self) -> f32 {
        let step = self.attributes().lock().get_value(vanilla_attributes::STEP_HEIGHT).unwrap_or(0.6) as f32;
        // As every ridden one, in its rider's game too.
        if super::ride::steers(self).is_some() { step.max(1.0) } else { step }
    }

    fn sound_source(&self) -> SoundSource {
        if self.def.monster() { self.sound_source_monster() } else { SoundSource::Neutral }
    }

    fn fall_sounds(&self) -> (SoundEventRef, SoundEventRef) {
        if self.def.monster() {
            return self.fall_sounds_monster();
        }
        (&steel_registry::sound_events::ENTITY_GENERIC_SMALL_FALL, &steel_registry::sound_events::ENTITY_GENERIC_BIG_FALL)
    }

    fn swim_sound(&self) -> SoundEventRef {
        if self.def.monster() { self.swim_sound_monster() } else { &steel_registry::sound_events::ENTITY_GENERIC_SWIM }
    }

    fn swim_splash_sound(&self) -> SoundEventRef {
        if self.def.monster() { self.swim_splash_sound_monster() } else { &steel_registry::sound_events::ENTITY_GENERIC_SPLASH }
    }

    fn play_step_sound(&self, _pos: BlockPos, block_state: BlockStateId) {
        match self.def.step {
            Some(sound) => self.play_sound(sound, STEP_VOLUME, 1.0),
            None => self.play_block_step_sound(block_state),
        }
    }

    fn save_additional(&self, nbt: &mut NbtCompound) {
        self.save_mob(nbt);
        if self.def.animal() {
            self.save_ageable_mob(nbt);
            self.save_animal(nbt);
        }
    }

    fn load_additional(&self, nbt: BorrowedNbtCompoundView<'_, '_>) {
        self.load_mob(nbt);
        if self.def.animal() {
            self.load_ageable_mob(nbt);
            self.load_animal(nbt);
        }
    }
}

impl LivingEntity for ModMobEntity {
    fn living_base(&self) -> &LivingEntityBase {
        &self.living_base
    }

    fn get_health(&self) -> f32 {
        *self.entity_data.lock().living_entity().health.get()
    }

    fn set_health(&self, health: f32) {
        let health = health.clamp(0.0, self.get_max_health());
        self.entity_data.lock().living_entity_mut().health.set(health);
    }

    fn hurt_sound(&self, source: &DamageSource) -> Option<SoundEventRef> {
        if self.def.hurt.is_none() && self.def.monster() {
            return self.hurt_sound_monster(source);
        }
        Some(self.def.hurt.unwrap_or(&steel_registry::sound_events::ENTITY_GENERIC_HURT))
    }

    fn death_sound(&self) -> Option<SoundEventRef> {
        if self.def.death.is_none() && self.def.monster() {
            return self.death_sound_monster();
        }
        Some(self.def.death.unwrap_or(&steel_registry::sound_events::ENTITY_GENERIC_DEATH))
    }

    fn death_loot_table(&self) -> Option<LootTableRef> {
        if self.has_custom_death_loot_table() {
            return self.custom_death_loot_table();
        }
        LOOT_TABLES.by_key(&self.def.loot)
    }

    fn tick_ridden(&self, controller: &Player, _ridden_input: DVec3) {
        let (yaw, pitch) = controller.rotation();
        self.set_rotation((yaw, pitch * 0.5));
        self.base.set_old_yaw_to_current();
        let yaw = self.rotation().0;
        self.set_y_body_rot(yaw);
        self.set_y_head_rot(yaw);
    }

    fn server_ai_step(&self, entity: &SharedEntity) {
        Mob::mob_server_ai_step(self, entity);
    }

    fn ai_step(&self, entity: &SharedEntity) -> Option<MoveResult> {
        if self.def.monster() {
            return self.monster_ai_step(entity);
        }
        let moved = Mob::mob_ai_step(self, entity);
        if self.def.animal() {
            AgeableMob::tick_ageable_mob(self);
            Animal::tick_animal_love(self);
        }
        moved
    }
}

impl Mob for ModMobEntity {
    fn mob_base(&self) -> &MobBase {
        &self.mob_base
    }

    fn remove_when_far_away(&self, _dist_sqr: f64) -> bool {
        self.def.despawns
    }

    fn custom_server_ai_step(&self) {
        if self.def.animal() {
            Animal::custom_server_ai_step_animal(self);
        }
        mob_code::ticked(self, self.def.by, &self.def.code);
    }

    fn mob_interact(&self, player: &Player, hand: InteractionHand) -> InteractionResult {
        // `SuccessServer`, as for a used block: the server sends the arm's swing.
        if mob_code::used(self, self.def.by, &self.def.code, player, hand) {
            return InteractionResult::SuccessServer;
        }
        if self.def.animal() {
            let fed = Animal::mob_interact_animal(self, player, hand);
            if fed != InteractionResult::Pass {
                return fed;
            }
        }
        if super::ride::gets_on(self, player) { InteractionResult::Success } else { InteractionResult::Pass }
    }

    fn finalize_spawn(&self, world: &Arc<World>, difficulty: DifficultyInstance, reason: EntitySpawnReason, group: Option<SpawnGroupData>) -> Option<SpawnGroupData> {
        if self.def.animal() {
            self.finalize_spawn_ageable_mob(world, difficulty, reason, group)
        } else {
            self.finalize_spawn_mob_base(world, difficulty, reason, group)
        }
    }

    fn tick_goal_selectors(&self, entity: &SharedEntity) {
        PathfinderMob::tick_pathfinder_goal_selectors(self, entity);
    }

    fn tick_path_navigation(&self) {
        PathfinderMob::tick_pathfinder_path_navigation(self);
    }

    fn ambient_sound(&self) -> Option<SoundEventRef> {
        self.def.ambient
    }

    fn mob_flags(&self) -> i8 {
        *self.entity_data.lock().mob().mob_flags.get()
    }

    fn set_mob_flags(&self, flags: i8) {
        self.entity_data.lock().mob_mut().mob_flags.set(flags);
    }
}

impl Monster for ModMobEntity {}

// Only asked through `as_ageable_mob` and `as_animal`, which answer for animals.
impl AgeableMob for ModMobEntity {
    fn ageable_base(&self) -> &AgeableMobBase {
        &self.ageable_base
    }

    fn is_age_locked(&self) -> bool {
        *self.entity_data.lock().ageable_mob().age_locked.get()
    }

    fn set_age_locked(&self, age_locked: bool) {
        self.entity_data.lock().ageable_mob_mut().age_locked.set(age_locked);
    }

    fn set_synced_baby(&self, baby: bool) {
        self.entity_data.lock().ageable_mob_mut().baby.set(baby);
    }
}

impl Animal for ModMobEntity {
    fn animal_base(&self) -> &AnimalBase {
        &self.animal_base
    }

    fn is_food(&self, stack: &ItemStack) -> bool {
        self.def.eats(stack)
    }

    /// What its mod said, or vanilla's 1 to 3.
    fn base_experience_reward_animal(&self) -> i32 {
        if self.def.xp > 0 { self.def.xp } else { rand::random_range(1..=3) }
    }
}

impl PathfinderMob for ModMobEntity {}

/// The mobs' names, in the bundle's language files (a mod's own text wins), and how an egg with a picture of its own is drawn.
pub(crate) fn add_files(registered: &Registered, files: &mut BTreeMap<String, Vec<u8>>) {
    for m in &registered.mobs {
        let key = format!("entity.{}.{}", m.id.namespace, m.id.path.replace('/', "."));
        super::sounds::add_texts(files, &m.id.namespace, [(key, m.name.clone())]);
        let (mod_id, egg) = (&m.id.namespace, format!("{}_spawn_egg", m.id.path));
        if !files.contains_key(&format!("assets/{mod_id}/textures/item/{egg}.png")) {
            continue;
        }
        let model = format!("{mod_id}:item/{egg}");
        let flat = serde_json::json!({ "parent": "minecraft:item/generated", "textures": { "layer0": model } });
        let item = serde_json::json!({ "model": { "type": "minecraft:model", "model": model } });
        files.entry(format!("assets/{mod_id}/models/item/{egg}.json")).or_insert_with(|| flat.to_string().into_bytes());
        files.entry(format!("assets/{mod_id}/items/{egg}.json")).or_insert_with(|| item.to_string().into_bytes());
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use steel_registry::vanilla_items;
    use steel_utils::ChunkPos;

    use super::*;
    use crate::bootstrap::init_globals;
    use crate::chunk_saver::ChunkStorage;
    use crate::entity::ENTITIES;
    use crate::mods::weld_api::loot::Loot;
    use crate::test_support::{fresh_test_world, insert_ready_full_chunk};

    const OWNER: &str = "weld_api";

    pub(crate) fn register_test_mobs(reg: &mut Registrar<'_>) {
        reg.owner = OWNER;
        let golem = reg
            .mob("test_golem")
            .size(1.4, 2.7)
            .health(60.0)
            .attack(8.0)
            .xp(5)
            .sounds(MobSounds::of("minecraft:iron_golem"))
            .goals(|g| g.float().leap(0.4).melee(1.0).panic(1.2).stroll(0.6).look_at_players(6.0).look_around())
            .targets(|t| t.who_hurt_me_or_mine().nearest("minecraft:pig").nearest("#minecraft:undead"))
            .drops(Loot::new().item("minecraft:brick"))
            .spawn_egg()
            .register();
        reg.migrate_rename("old_golem", golem);
        reg.animal("test_beetle").food("minecraft:apple").food("#minecraft:cow_food").goals(|g| g.like_a_cow()).register();
        reg.animal("test_moth").food("minecraft:apple").goals(|g| g.like_a_cow()).register();
        reg.mob("test_ghoul").kind(MobKind::Monster).targets(|t| t.nearest("minecraft:player")).register();
        reg.mob("test_servant")
            .attack(2.0)
            .goals(|g| g.melee(1.0).orders().stroll(0.6))
            .on_tick(5, |ctx| {
                ctx.me().heal(1.0);
                ctx.world().spawn("weld_api:cow", ctx.pos());
            })
            .on_use(|ctx| ctx.held().is("minecraft:brick") && ctx.take_held(2) > 0)
            .register();
        reg.mob("test_steed").size(1.2, 1.4).rideable(1.0).register();
        reg.animal("test_flier").food("minecraft:apple").rideable(2.0).flies_ridden().seat(1.5, 0.25).seat(1.5, -0.5).register();
        reg.mob("test_cart").seat(0.5, 0.0).register();
        // Named as one of the game's, and with nothing said about it.
        reg.mob("cow").register();
    }

    pub(crate) fn mob(world: &Arc<World>, name: &str, x: f64) -> SharedEntity {
        let id = Identifier::new(OWNER, name.to_owned());
        let kind = REGISTRY.entity_types.by_key(&id).expect("the test mobs are registered");
        let entity = ENTITIES.create(kind, DVec3::new(x, 65.0, 8.0), Arc::downgrade(world)).expect("it has a factory");
        world.try_add_entity(Arc::clone(&entity)).expect("the chunk is loaded");
        entity
    }

    #[test]
    fn a_mob_is_what_its_mod_said() {
        init_globals();
        let fixture = fresh_test_world("mods_mob");
        insert_ready_full_chunk(&fixture.world, ChunkPos::new(0, 0));
        let golem = mob(&fixture.world, "test_golem", 8.0);
        let ghoul = mob(&fixture.world, "test_ghoul", 4.0);
        let living = golem.as_living_entity().unwrap();
        assert_eq!((living.get_max_health(), living.get_health()), (60.0, 60.0));
        assert_eq!(golem.as_mob().unwrap().xp_reward(), 5);
        assert!((golem.entity_type().dimensions.width - 1.4).abs() < 1e-6);
        // Bugs of round 1: monster or not, and who goes away.
        assert!(golem.as_monster().is_none() && golem.as_enemy().is_none());
        assert!(ghoul.as_monster().is_some() && ghoul.as_enemy().is_some());
        assert!(!golem.as_mob().unwrap().remove_when_far_away(1e9) && ghoul.as_mob().unwrap().remove_when_far_away(1e9));
        assert!(!ghoul.entity_type().allowed_in_peaceful && golem.entity_type().allowed_in_peaceful);
    }

    /// The egg of the mob whose sounds it has, with its own mob in it, and what players' games are told.
    #[test]
    #[expect(clippy::cast_possible_truncation, reason = "small numbers")]
    fn a_mob_has_an_egg_and_reaches_the_bundle() {
        use steel_registry::RegistryEntry as _;
        init_globals();
        let r = crate::mods::weld_api::registered().unwrap();
        let egg = r.client.iter().find(|e| &*e.id.path == "test_golem_spawn_egg").expect("it asked for one");
        assert_eq!((egg.name.as_str(), &*egg.copy_of.path), ("Test Golem Spawn Egg", "iron_golem_spawn_egg"));
        assert!(!r.client.iter().any(|e| &*e.id.path == "test_ghoul_spawn_egg"));
        let item = REGISTRY.items.by_key(&egg.id).unwrap();
        assert_eq!(item.components.get_ref(ENTITY_DATA).map(|d| &*d.entity_type().key.path), Some("test_golem"));

        let list: serde_json::Value = serde_json::from_str(&crate::mods::weld_api::bundle::content_json(r, &BTreeMap::new())).unwrap();
        assert_eq!(list["bundle_format"], 20);
        let own = b"{ \"entity.weld_api.cow\": \"Moo\" }".to_vec();
        let picture = "assets/weld_api/textures/item/test_golem_spawn_egg.png".to_owned();
        let mut files = BTreeMap::from([("assets/weld_api/lang/en_us.json".to_owned(), own), (picture, Vec::new())]);
        add_files(r, &mut files);
        let drawn: serde_json::Value = serde_json::from_slice(&files["assets/weld_api/items/test_golem_spawn_egg.json"]).unwrap();
        assert_eq!(drawn["model"]["model"], "weld_api:item/test_golem_spawn_egg");
        assert!(files.contains_key("assets/weld_api/models/item/test_golem_spawn_egg.json"));
        let texts: serde_json::Value = serde_json::from_slice(&files["assets/weld_api/lang/en_us.json"]).unwrap();
        assert_eq!((&texts["entity.weld_api.cow"], &texts["entity.weld_api.test_golem"]), (&"Moo".into(), &"Test Golem".into()));
        let first = list["vanilla_entity_types"].as_u64().unwrap() as usize;
        for (i, mob) in list["mobs"].as_array().unwrap().iter().enumerate() {
            let id: Identifier = mob["id"].as_str().unwrap().parse().unwrap();
            assert_eq!(REGISTRY.entity_types.by_key(&id).unwrap().id(), first + i, "{id}");
        }
        let golem = list["mobs"].as_array().unwrap().iter().find(|m| m["id"] == "weld_api:test_golem").unwrap();
        assert_eq!((&golem["kind"], golem["height"].as_f64().map(|h| h as f32)), (&"creature".into(), Some(2.7)));
        assert!(golem["attributes"].as_array().unwrap().contains(&serde_json::json!({ "id": "minecraft:max_health", "value": 60.0 })));
        let entry = list["entries"].as_array().unwrap().iter().find(|e| e["id"] == "weld_api:test_golem_spawn_egg").unwrap();
        assert_eq!((&entry["kind"], &entry["mob"]), (&"spawn_egg".into(), &"weld_api:test_golem".into()));
    }

    #[test]
    fn models_come_from_the_mods_files() {
        init_globals();
        let r = crate::mods::weld_api::registered().unwrap();
        let find = |name: &str| r.mobs.iter().find(|m| &*m.id.path == name).unwrap();
        // Example Gems' own, woven in: read at start.
        let golem = find("ruby_golem").look.get().expect("it has a model");
        assert!(golem.parts.iter().any(|p| p.name == "head"));
        assert!(find("test_golem").look.get().is_none());
        let mut names: Vec<_> = find("ruby_golem").moves.get().expect("it has animations").iter().map(|a| &*a.name).collect();
        names.sort_unstable();
        assert_eq!(names, ["attack", "death", "idle", "shiver", "walk"]);

        let mobs = [Arc::clone(find("test_golem")), Arc::clone(find("cow"))];
        let files: [(&str, &[u8]); 5] = [
            ("assets/weld_api/animations/test_golem.animation.json", b"{}"),
            ("assets/weld_api/animations/golem.animation.json", b"{}"),
            ("assets/weld_api/geo/cow.geo.json", b"{}"), ("assets/weld_api/geo/cwo.geo.json", b"{}"), ("assets/weld_api/textures/entity/cow.png", b""),
        ];
        let (errors, warnings) = read_models(&mobs, &files);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].1.starts_with("assets/weld_api/geo/cow.geo.json: "));
        for part in ["\"weld_api:test_golem\" has no model", "\"weld_api:test_golem\" has no picture", "has no mob \"cwo\"", "has no mob \"golem\"", "no model for these"] {
            assert!(warnings.iter().any(|w| w.contains(part)), "{part}: {warnings:?}");
        }
        assert_eq!(warnings.len(), 5, "{warnings:?}");
    }

    /// Its own table by its own namespace, and nothing of vanilla's cow for a mod's `cow`.
    #[test]
    fn drops_are_the_mods_own() {
        init_globals();
        let fixture = fresh_test_world("mods_mob_drops");
        insert_ready_full_chunk(&fixture.world, ChunkPos::new(0, 0));
        let golem = mob(&fixture.world, "test_golem", 8.0);
        let table = golem.as_living_entity().unwrap().death_loot_table().expect("it says what it drops");
        let items = fixture.world.with_loot_random(Some(table), 0, |rng| table.get_random_items(&mut crate::loot::LootContext::new(rng))).unwrap();
        assert_eq!(items.iter().map(|i| (i.item.key.to_string(), i.count())).collect::<Vec<_>>(), [(vanilla_items::BRICK.key.to_string(), 1)]);
        assert!(mob(&fixture.world, "cow", 4.0).as_living_entity().unwrap().death_loot_table().is_none());
    }

    /// Every goal there is runs on it, on the barest attributes too (a missing one would stop the server), and one that's hurt
    /// calls its own kind, not every mod's.
    #[test]
    fn goals_run_and_only_its_kind_is_called() {
        init_globals();
        let fixture = fresh_test_world("mods_mob_goals");
        let world = &fixture.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let (one, two) = (mob(world, "test_golem", 8.0), mob(world, "test_golem", 10.0));
        let (ghoul, cow) = (mob(world, "test_ghoul", 12.0), mob(world, "cow", 4.0));
        // A hit in an entity's very first tick doesn't count, in vanilla either.
        one.advance_tick_count();
        one.as_living_entity().unwrap().set_last_hurt_by_mob(Some(&cow));
        for _ in 0..40 {
            for e in [&one, &two, &ghoul, &cow] {
                e.as_living_entity().unwrap().server_ai_step(e);
                e.advance_tick_count();
            }
        }
        let target = |e: &SharedEntity| e.as_mob().unwrap().target().map(|t| t.uuid());
        assert_eq!(target(&one), Some(cow.uuid()));
        assert_eq!(target(&two), Some(cow.uuid()), "its kind joins in");
        assert_eq!((target(&ghoul), target(&cow)), (None, None));
    }

    /// By the animation's number, for its own world, and a wrong name says which there are.
    #[test]
    fn animations_are_asked_for_by_name() {
        init_globals();
        let fixture = fresh_test_world("mods_mob_plays");
        let world = &fixture.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let r = crate::mods::weld_api::registered().unwrap();
        let golem = r.mobs.iter().find(|m| &*m.id.path == "ruby_golem").unwrap();
        let entity: SharedEntity = Arc::new(ModMobEntity::new(golem.entity_type, 7001, DVec3::new(8.0, 64.0, 8.0), Arc::downgrade(world)));
        play(world, entity.as_ref(), "shiver", true).unwrap();
        play(world, entity.as_ref(), "shiver", false).unwrap();
        let at = golem.moves.get().unwrap().iter().position(|a| a.name == "shiver").unwrap();
        assert!(take_plays(&fresh_test_world("mods_mob_plays_elsewhere").world).is_empty());
        assert_eq!(take_plays(world), [(7001, at, true), (7001, at, false)]);
        assert!(play(world, entity.as_ref(), "shivr", true).unwrap_err().contains("it has: "));
        assert!(play(world, entity.as_ref(), "walk", true).unwrap_err().contains("by itself"));
        assert!(play(world, mob(world, "cow", 4.0).as_ref(), "x", true).unwrap_err().contains("none"));
        assert!(take_plays(world).is_empty());
    }

    /// An order is carried out by the goals, after what comes before `orders` in the list, and never takes the mob's goals itself.
    #[test]
    fn a_mob_takes_orders() {
        use crate::mods::weld_api::hooks::Pos;
        use crate::mods::weld_api::mob_code::{LookAt, Tell, order, tell};
        init_globals();
        let fixture = fresh_test_world("mods_mob_orders");
        let world = &fixture.world;
        crate::mods::weld_api::saved::test_world(world);
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let (servant, cow) = (mob(world, "test_servant", 8.0), mob(world, "cow", 4.0));
        let think = |n: usize| {
            for _ in 0..n {
                servant.as_living_entity().unwrap().server_ai_step(&servant);
                servant.advance_tick_count();
            }
        };
        let target = || servant.as_mob().unwrap().target().map(|t| t.uuid());
        let place = Pos { x: 2, y: 65, z: 2 };
        // An order, while the goals are locked as by a hit it's dealing.
        {
            let mob = servant.as_mob().unwrap();
            let (_goals, _targets) = (mob.mob_base().goal_selector().lock(), mob.mob_base().target_selector().lock());
            tell(world, servant.as_ref(), Tell::walk_to(place, 1.0).unwrap()).unwrap();
            tell(world, servant.as_ref(), Tell::Look(LookAt::Entity(cow.uuid()))).unwrap();
        }
        assert_eq!(order(servant.as_ref()), Some(Order::Waiting));
        think(4);
        // In the air there's no path yet; it's on its way all the same.
        assert_eq!(order(servant.as_ref()), Some(Order::Walking));
        // Standing there already.
        tell(world, servant.as_ref(), Tell::walk_to(Pos { x: 8, y: 65, z: 8 }, 1.0).unwrap()).unwrap();
        think(4);
        assert_eq!(order(servant.as_ref()), Some(Order::Arrived));
        tell(world, servant.as_ref(), Tell::Attack(cow.uuid())).unwrap();
        think(4);
        assert_eq!(target(), Some(cow.uuid()));
        tell(world, servant.as_ref(), Tell::Stop).unwrap();
        think(4);
        assert_eq!((target(), order(servant.as_ref())), (None, None));
        // Somebody who isn't there is forgotten.
        tell(world, servant.as_ref(), Tell::Attack(uuid::Uuid::from_u128(1))).unwrap();
        think(4);
        assert_eq!(target(), None);
        for (whom, what, why) in [
            (&servant, Tell::Attack(servant.uuid()), "against itself"),
            (&cow, Tell::Attack(servant.uuid()), "`.melee(..)`"),
            (&cow, Tell::walk_to(place, 1.0).unwrap(), "`.orders()`"),
            (&cow, Tell::look_at_pos(place), "`.orders()`"),
        ] {
            assert!(tell(world, whom.as_ref(), what).unwrap_err().contains(why), "{why}");
        }
        assert!(Tell::walk_to(place, 0.0).is_err());
    }

    /// `on_hurt` and `on_death` run while the attacker's goals are locked: whatever they ask for the attacker must not wait for those.
    /// (Asked on a thread of its own, so that a wait fails the test and doesn't hang it.)
    #[test]
    fn nothing_a_mod_asks_for_waits_for_the_goals() {
        use crate::mods::weld_api::attributes::Change;
        use crate::mods::weld_api::entities::{Ask, apply};
        use crate::mods::weld_api::hooks::Pos;
        init_globals();
        let fixture = fresh_test_world("mods_mob_locks");
        let world = &fixture.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let r = crate::mods::weld_api::registered().unwrap();
        let golem = r.mobs.iter().find(|m| &*m.id.path == "ruby_golem").unwrap();
        let attacker: SharedEntity = ENTITIES.create(golem.entity_type, DVec3::new(8.0, 65.0, 8.0), Arc::downgrade(world)).unwrap();
        world.try_add_entity(Arc::clone(&attacker)).unwrap();
        let cow = mob(world, "cow", 4.0);
        let pos = Pos { x: 2, y: 65, z: 2 };
        let other = cow.uuid().to_string();
        let speed = "minecraft:movement_speed".to_owned();
        let asks = vec![
            Ask::Effect { effect: "minecraft:speed".to_owned(), ticks: 100, level: 1 },
            Ask::EndEffect("minecraft:speed".to_owned()),
            Ask::Heal(1.0),
            Ask::Attribute { attribute: speed, name: "x".to_owned(), to: Some((Change::Add, 0.1)), lasting: false },
            Ask::Play { animation: "shiver".to_owned(), start: true },
            Ask::WalkTo { to: pos, speed: 1.0 },
            Ask::LookAt(other.clone()),
            Ask::LookAtPos(pos),
            Ask::Attack(other.clone()),
            Ask::Stop,
            Ask::Hurt { kind: "minecraft:mob_attack".to_owned(), amount: 1.0, by: Some(other.clone()) },
            // The last blow too.
            Ask::Hurt { kind: "minecraft:mob_attack".to_owned(), amount: 1000.0, by: Some(other) },
        ];
        let (done, waits) = std::sync::mpsc::channel();
        let mob_base = attacker.as_mob().unwrap().mob_base();
        let (goals, targets) = (mob_base.goal_selector().lock(), mob_base.target_selector().lock());
        let (its, id) = (Arc::clone(world), attacker.uuid());
        std::thread::spawn(move || {
            for ask in asks {
                let what = format!("{ask:?}");
                let ask = ask.look_up().unwrap_or_else(|e| panic!("{what}: {e}"));
                apply(&its, "test", &id, ask);
                done.send(what).unwrap();
            }
        });
        let mut last = "nothing yet".to_owned();
        loop {
            match waits.recv_timeout(std::time::Duration::from_secs(20)) {
                Ok(what) => last = what,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                Err(_) => panic!("what comes after {last} waits for the mob's goals"),
            }
        }
        drop((goals, targets));
        assert!(last.contains("1000"), "it stopped after {last}");
        assert!(attacker.as_living_entity().unwrap().is_dead_or_dying());
    }

    /// Its hooks: `on_tick` in its own thinking, every fifth tick here, and `on_use` with what the player holds.
    #[test]
    fn a_mobs_code_runs() {
        use crate::test_support::TestPlayerBuilder;
        use steel_registry::item_stack::ItemStack;
        init_globals();
        let fixture = fresh_test_world("mods_mob_code");
        let world = &fixture.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let servant = mob(world, "test_servant", 8.0);
        servant.as_living_entity().unwrap().set_health(10.0);
        for _ in 0..10 {
            servant.as_living_entity().unwrap().server_ai_step(&servant);
            servant.advance_tick_count();
        }
        assert_eq!(servant.as_living_entity().unwrap().get_health(), 12.0);
        let around = WorldAabb::new(0.0, 0.0, 0.0, 16.0, 128.0, 16.0);
        assert_eq!(world.get_entities_in_aabb_matching(&around, |e| &*e.entity_type().key.path == "cow").len(), 2, "one each time");

        let player = TestPlayerBuilder::new(Arc::clone(world), "Giver", 4401).build();
        let hold = |stack| player.inventory.lock().set_item_in_hand(InteractionHand::MainHand, stack);
        let held = || player.inventory.lock().get_item_in_hand(InteractionHand::MainHand).count();
        let click = |hand| servant.as_mob().unwrap().mob_interact(&player, hand);
        hold(ItemStack::with_count(&vanilla_items::BRICK, 3));
        assert_eq!((click(InteractionHand::MainHand), held()), (InteractionResult::SuccessServer, 1));
        assert_eq!((click(InteractionHand::OffHand), held()), (InteractionResult::Pass, 1));
        hold(ItemStack::with_count(&vanilla_items::STICK, 3));
        assert_eq!((click(InteractionHand::MainHand), held()), (InteractionResult::Pass, 3));
        // Players' games are told that it takes clicks.
        let r = crate::mods::weld_api::registered().unwrap();
        let list: serde_json::Value = serde_json::from_str(&crate::mods::weld_api::bundle::content_json(r, &BTreeMap::new())).unwrap();
        let used: Vec<_> = list["mobs"].as_array().unwrap().iter().filter(|m| m["used"] == true).map(|m| m["id"].as_str().unwrap()).collect();
        assert!(used.contains(&"weld_api:test_servant") && !used.contains(&"weld_api:cow"), "{used:?}");
    }

    /// The way chunks save and load: SteelMC's own.
    #[test]
    fn a_mob_is_saved_and_loaded() {
        init_globals();
        let fixture = fresh_test_world("mods_mob_saved");
        let at = ChunkPos::new(0, 0);
        insert_ready_full_chunk(&fixture.world, at);
        let golem = mob(&fixture.world, "test_golem", 8.0);
        golem.as_living_entity().unwrap().set_health(12.0);
        let saved = ChunkStorage::entity_tree_to_persistent(&golem).expect("it's saved");
        assert_eq!(saved.entity_type.to_string(), "weld_api:test_golem");
        let again = ChunkStorage::persistent_to_entity_at_level(&saved, at, &Arc::downgrade(&fixture.world)).expect("it's loaded");
        assert!(again.downcast_ref::<ModMobEntity>().is_some_and(|m| m.def().name == "Test Golem"));
        assert_eq!((again.uuid(), again.as_living_entity().unwrap().get_health()), (golem.uuid(), 12.0));
    }

    /// An old save's name for it finds it, in chunks and on its egg (9i-5).
    #[test]
    fn a_renamed_mob_is_still_there() {
        init_globals();
        let fixture = fresh_test_world("mods_mob_renamed");
        insert_ready_full_chunk(&fixture.world, ChunkPos::new(0, 0));
        let mut saved = ChunkStorage::entity_tree_to_persistent(&mob(&fixture.world, "test_golem", 8.0)).unwrap();
        saved.entity_type = Identifier::new(OWNER, "old_golem");
        let again = ChunkStorage::persistent_to_entity_at_level(&saved, ChunkPos::new(0, 0), &Arc::downgrade(&fixture.world)).expect("it loads");
        assert_eq!(&*again.entity_type().key.path, "test_golem");
        assert_eq!(&*ChunkStorage::entity_tree_to_persistent(&again).unwrap().entity_type.path, "test_golem");
        let egg = REGISTRY.items.by_key(&Identifier::new(OWNER, "old_golem_spawn_egg")).expect("the egg goes along");
        assert_eq!(&*egg.key.path, "test_golem_spawn_egg");
        // The start check takes both for the same, and a really removed one not.
        use crate::mods::weld_api::content::{ContentList, ModContent};
        let r = crate::mods::weld_api::registered().unwrap();
        let list = |mob: &str, item: &str| {
            let content = ModContent { entries: [("mob".to_owned(), [mob.to_owned()].into())].into(), items: [(item.to_owned(), Default::default())].into(), ..ModContent::default() };
            ContentList { mods: [(OWNER.to_owned(), content)].into(), ..ContentList::default() }
        };
        let now = list("weld_api:test_golem", "weld_api:test_golem_spawn_egg");
        assert_eq!(list("weld_api:old_golem", "weld_api:old_golem_spawn_egg").problems(&now, &r.migrations), Vec::<String>::new());
        assert_eq!(list("weld_api:gone_golem", "weld_api:gone_golem_spawn_egg").problems(&now, &r.migrations).len(), 2);
    }

    #[test]
    fn mistakes_are_told_together() {
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.owner = OWNER;
        reg.mob("bad")
            .size(0.0, 2.0)
            .attribute("minecraft:max_helth", 3.0)
            .goals(|g| g.melee(1.0).stroll(-1.0))
            .targets(|t| t.nearest("minecraft:pigg"))
            .sounds(MobSounds::of("minecraft:cow").hurt("minecraft:nothing"))
            .register();
        let told = reg.errors.join("\n");
        for part in ["size: 0 by 2", "max_helth", "needs `.attack(..)`", "the speed -1", "minecraft:pigg", "minecraft:nothing"] {
            assert!(told.contains(part), "{part} in:\n{told}");
        }
        assert!(reg.out.mobs.is_empty());
    }

    fn feed(world: &Arc<World>, animal: &SharedEntity, item: ItemRef) -> InteractionResult {
        let player = crate::test_support::TestPlayerBuilder::new(Arc::clone(world), "Feeder", 4401).build();
        player.inventory.lock().set_item_in_hand(InteractionHand::MainHand, ItemStack::with_count(item, 2));
        let result = animal.as_mob().unwrap().mob_interact(&player, InteractionHand::MainHand);
        let left = player.inventory.lock().get_item_in_hand(InteractionHand::MainHand).count();
        assert_eq!(left == 1, result != InteractionResult::Pass, "it's eaten when it did something");
        result
    }

    /// Only the animals are animals; two fed ones of a kind mate, not two mods' kinds; the young one is small, grows, and is saved so.
    #[test]
    fn animals_eat_and_have_young() {
        init_globals();
        let fixture = fresh_test_world("mods_animals");
        let world = &fixture.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let (one, two, moth) = (mob(world, "test_beetle", 4.0), mob(world, "test_beetle", 6.0), mob(world, "test_moth", 8.0));
        let golem = mob(world, "test_golem", 12.0);
        assert!(golem.as_animal().is_none() && golem.as_ageable_mob().is_none() && !golem.as_living_entity().unwrap().is_baby());
        assert_eq!(feed(world, &golem, &vanilla_items::APPLE), InteractionResult::Pass);
        assert_eq!(feed(world, &one, &vanilla_items::STONE), InteractionResult::Pass);
        assert_eq!(feed(world, &moth, &vanilla_items::WHEAT), InteractionResult::Pass, "not its food");
        assert_eq!(feed(world, &one, &vanilla_items::APPLE), InteractionResult::SuccessServer);
        assert_eq!(feed(world, &two, &vanilla_items::WHEAT), InteractionResult::SuccessServer, "by the tag");
        assert_eq!(feed(world, &moth, &vanilla_items::APPLE), InteractionResult::SuccessServer);
        let (a, b, m) = (one.as_animal().unwrap(), two.as_animal().unwrap(), moth.as_animal().unwrap());
        assert!(a.can_mate(b) && !a.can_mate(m) && !a.can_mate(a));

        a.spawn_child_from_breeding(world, b);
        assert!(!a.is_in_love() && !b.is_in_love() && a.get_age() > 0);
        let everywhere = WorldAabb::new(0.0, 60.0, 0.0, 16.0, 70.0, 16.0);
        let children = world.get_entities_in_aabb_matching(&everywhere, |e| e.as_living_entity().is_some_and(LivingEntity::is_baby));
        assert_eq!(children.len(), 1);
        let child = &children[0];
        assert!(std::ptr::eq(child.entity_type(), one.entity_type()));
        let width = |e: &SharedEntity| e.bounding_box().max_x() - e.bounding_box().min_x();
        assert!((width(child) * 2.0 - width(&one)).abs() < 1e-5, "{} and {}", width(child), width(&one));

        let before = child.as_animal().unwrap().get_age();
        assert_eq!(feed(world, child, &vanilla_items::APPLE), InteractionResult::Success);
        assert!(child.as_animal().unwrap().get_age() > before, "food makes it grow");
        let mut nbt = NbtCompound::new();
        child.save_additional(&mut nbt);
        assert_eq!(nbt.int("Age"), Some(child.as_animal().unwrap().get_age()));
        child.as_animal().unwrap().set_age(0);
        assert!((width(child) - width(&one)).abs() < 1e-5, "grown up");
    }

    /// Every goal of an animal's runs, on the attributes every animal has: it goes to who holds its food (bug: without `tempt_range` that
    /// stopped the server), a fed pair has a young one by itself, and that follows them.
    #[test]
    fn animals_goals_run() {
        init_globals();
        let fixture = fresh_test_world("mods_animal_goals");
        let world = &fixture.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        for x in 0..16 {
            for z in 0..16 {
                world.set_block(BlockPos::new(x, 64, z), steel_registry::vanilla_blocks::STONE.default_state(), steel_utils::types::UpdateFlags::UPDATE_NONE);
            }
        }
        let (one, two) = (mob(world, "test_beetle", 8.0), mob(world, "test_beetle", 9.0));
        // In the air there's no path.
        one.set_on_ground(true);
        two.set_on_ground(true);
        let player = crate::test_support::TestPlayerBuilder::new(Arc::clone(world), "Holder", 4402).build();
        player.try_set_position(DVec3::new(2.0, 65.0, 8.0)).unwrap();
        assert!(world.add_player(Arc::clone(&player), crate::player::ResetReason::InitialJoin));
        player.inventory.lock().set_item_in_hand(InteractionHand::MainHand, ItemStack::new(&vanilla_items::APPLE));
        let round = |all: &[&SharedEntity]| {
            for e in all {
                e.as_living_entity().unwrap().server_ai_step(e);
                e.advance_tick_count();
            }
        };
        (0..20).for_each(|_| round(&[&one, &two]));
        assert!(!one.as_mob().unwrap().mob_base().navigation().lock().is_done(), "it goes to who has its food");
        player.inventory.lock().set_item_in_hand(InteractionHand::MainHand, ItemStack::empty());
        one.as_animal().unwrap().set_in_love(None);
        two.as_animal().unwrap().set_in_love(None);
        (0..200).for_each(|_| round(&[&one, &two]));
        let everywhere = WorldAabb::new(0.0, 60.0, 0.0, 16.0, 70.0, 16.0);
        let young = world.get_entities_in_aabb_matching(&everywhere, |e| e.as_living_entity().is_some_and(LivingEntity::is_baby));
        assert_eq!(young.len(), 1);
        (0..40).for_each(|_| round(&[&young[0], &one]));
    }

    /// A game that knows a golem as a mob without an age must not be told of one.
    #[test]
    fn only_animals_send_an_age() {
        init_globals();
        let fixture = fresh_test_world("mods_animals_data");
        insert_ready_full_chunk(&fixture.world, ChunkPos::new(0, 0));
        let sent = |e: &SharedEntity| e.synced_data().unwrap().pack_all().iter().map(|d| d.index).max().unwrap_or(0);
        let (golem, beetle) = (mob(&fixture.world, "test_golem", 4.0), mob(&fixture.world, "test_beetle", 8.0));
        let grown = sent(&beetle);
        beetle.as_animal().unwrap().set_baby(true);
        assert!(sent(&beetle) > 15 && grown <= 15 && sent(&golem) <= 15, "{} {grown} {}", sent(&beetle), sent(&golem));
    }

    #[test]
    fn what_animals_eat_is_checked() {
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.owner = OWNER;
        reg.mob("golem").food("minecraft:apple").register();
        reg.mob("other").goals(|g| g.follow_parent(1.0)).register();
        reg.animal("hungry").goals(|g| g.like_a_cow()).register();
        assert_eq!(reg.errors.len(), 3, "{:?}", reg.errors);
        reg.errors.clear();
        reg.animal("moth").food("minecraft:aple").food("#minecraft:nothing_such").food("minecraft:apple").register();
        look_up_food(&mut reg);
        assert_eq!(reg.errors.len(), 2, "{:?}", reg.errors);
        assert!(reg.errors[0].contains("minecraft:apple") && reg.errors[1].contains("item tag"), "{:?}", reg.errors);
    }

    /// Against SteelMC's cow, with the same goals (the budget in step9i.md: 1.1 times). Run by name.
    #[test]
    #[ignore = "measures; run by name"]
    fn mob_tick_timing() {
        init_globals();
        let fixture = fresh_test_world("mods_mob_timing");
        let world = &fixture.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        for x in 0..16 {
            for z in 0..16 {
                world.set_block(BlockPos::new(x, 64, z), steel_registry::vanilla_blocks::STONE.default_state(), steel_utils::types::UpdateFlags::UPDATE_NONE);
            }
        }
        let herd = |kind: EntityTypeRef| -> Vec<SharedEntity> {
            (0..20u8)
                .map(|i| {
                    let e = ENTITIES.create(kind, DVec3::new(2.0 + f64::from(i % 10), 65.0, 3.0 + f64::from(i / 10) * 6.0), Arc::downgrade(world)).unwrap();
                    world.try_add_entity(Arc::clone(&e)).unwrap();
                    e
                })
                .collect()
        };
        let beetle = REGISTRY.entity_types.by_key(&Identifier::new(OWNER, "test_beetle")).unwrap();
        let (cows, beetles) = (herd(&vanilla_entities::COW), herd(beetle));
        let mut took = [Vec::new(), Vec::new()];
        for _ in 0..40 {
            for (herd, took) in [&cows, &beetles].into_iter().zip(&mut took) {
                let start = std::time::Instant::now();
                for _ in 0..200 {
                    for e in herd {
                        e.as_living_entity().unwrap().ai_step(e);
                        e.advance_tick_count();
                    }
                }
                took.push(start.elapsed().as_secs_f64() * 1e9 / 4000.0);
            }
        }
        let [cow, beetle] = took.map(|mut t| {
            t.sort_by(f64::total_cmp);
            t[t.len() / 2]
        });
        println!("a tick: cow {cow:.0} ns, a mod's animal {beetle:.0} ns, {:.2} times", beetle / cow);
    }
}
