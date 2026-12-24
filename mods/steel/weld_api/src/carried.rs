//! Blocks and creatures a player carries (step9l.md §5): `let held = reg.carried("held");`, `ctx.world().pick_up_block(pos, &held, &player)`,
//! `entity.pick_up(&held, &player)`, `ctx.world().put_down(&held, &player, pos)`. All of it goes along, what's in a chest too, in one step once
//! the hook has returned, and only while it's still there and the player's place is free: nothing is ever there twice, or lost. It's kept with
//! the player's saved data, and put down where they die.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use glam::DVec3;
use serde::{Deserialize, Serialize};
use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::{REGISTRY, RegistryEntry as _, RegistryExt as _, vanilla_blocks};
use steel_utils::types::UpdateFlags;
use steel_utils::{BlockPos, BlockStateId, Direction, Identifier};
use uuid::Uuid;

use crate::behavior::BLOCK_BEHAVIORS;
use crate::entity::{Entity, EntitySpawnReason, RemovalReason, add_spawned_entity, load_entity_recursive_owned};
use crate::player::Player;
use crate::world::World as SteelWorld;

use super::asking::{self, Change};
use super::events_ii::EntityView;
use super::hooks::{Pos, State, World};
use super::saved::{self, Scope, Slot};

/// The most saved bytes of one thing; more (a chest full of full shulker boxes of books) stays where it is.
const LARGEST: usize = 1 << 20;

/// A place on a player for one block or creature (`Registrar::carried`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModCarried {
    pub(crate) key: &'static str,
}

impl ModCarried {
    /// What the player carries there, `"minecraft:chest"`, `"minecraft:pig"`; `None` for nothing.
    #[must_use]
    pub fn what(&self, player: &EntityView<'_>) -> Option<String> {
        what(player.entity(), self.key)
    }
}

/// As it's saved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Load {
    name: String,
    /// A block's state; `None` for a creature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    block: Option<BTreeMap<String, String>>,
    /// Its data, as NBT in hex digits.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    nbt: String,
    /// What mods keep for the block (`Registrar::block_data`), as JSON by full key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    values: BTreeMap<String, String>,
}

fn hex(nbt: &NbtCompound) -> Result<String, String> {
    use std::fmt::Write as _;
    let mut bytes = Vec::new();
    nbt.write(&mut bytes);
    if bytes.len() > LARGEST {
        return Err("there's too much in it".to_owned());
    }
    Ok(bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    }))
}

fn unhex(text: &str) -> Option<NbtCompound> {
    let digits = text.as_bytes().chunks(2).map(|two| std::str::from_utf8(two).ok().and_then(|two| u8::from_str_radix(two, 16).ok()));
    let bytes: Vec<u8> = digits.collect::<Option<_>>()?;
    simdnbt::owned::read_compound(&mut Cursor::new(bytes.as_slice())).ok()
}

/// `Registrar::carried`, both forms.
pub(crate) fn register(reg: &mut super::Registrar<'_>, name: &str) -> ModCarried {
    let key = match saved::declare(reg.owner(), &key(name), Scope::Player) {
        Ok(key) => key,
        Err(why) => {
            reg.error(format_args!("carried: {why}"));
            "error"
        }
    };
    if reg.out.carried.contains(&key) {
        reg.error(format_args!("carried: there are two \"{name}\""));
    }
    reg.out.carried.push(key);
    ModCarried { key }
}

/// Apart from the mod's own saved data of the same name.
pub(crate) fn key(name: &str) -> String {
    format!("carried/{name}")
}

fn slot(player: &Player) -> Slot {
    Slot::Player(player.get_world().domain().to_owned(), player.gameprofile.id())
}

fn load(player: &Player, key: &str) -> Option<Load> {
    saved::decode(key, &saved::stored(&slot(player), key)?)
}

pub(crate) fn what(entity: &dyn Entity, key: &str) -> Option<String> {
    Some(load(entity.as_player()?, key)?.name)
}

/// What others see of it.
pub(crate) enum Looks {
    Block(BlockStateId),
    /// Its kind's number.
    Entity(usize),
}

/// How what the player carries in this place looks; `None` for nothing, or a thing this server no longer knows.
pub(crate) fn looks(player: &Player, key: &str) -> Option<Looks> {
    let load = load(player, key)?;
    let id = load.name.parse::<Identifier>().ok()?;
    let Some(states) = load.block else { return Some(Looks::Entity(REGISTRY.entity_types.by_key(&id)?.id())) };
    let state = State { state: REGISTRY.blocks.by_key(&id)?.default_state() };
    Some(Looks::Block(states.iter().fold(state, |s, (name, value)| s.with(name, value).unwrap_or(s)).state))
}

impl World<'_> {
    /// Has a player pick a block up, with all that's in it, when the hook returns. Nothing happens when they carry something there already,
    /// or it can't be taken: bedrock and the like, a liquid, a half of a door or a bed.
    pub fn pick_up_block(&self, pos: Pos, carried: &ModCarried, player: &EntityView<'_>) {
        self.carry(What::Block(pos.into()), carried.key, player.entity().uuid());
    }
    /// Has a player put down what they carry, when the hook returns: a block turned to face them, a creature on its feet. Only where there's
    /// room: `carried.what(player)` says next time whether it's gone.
    pub fn put_down(&self, carried: &ModCarried, player: &EntityView<'_>, pos: Pos) {
        self.carry(What::Down(pos.into()), carried.key, player.entity().uuid());
    }
    pub(crate) fn carry(&self, what: What, key: &'static str, player: Uuid) {
        asking::ask(self.world, Change::Carry(Carry { what, key, player }));
    }
}

impl EntityView<'_> {
    /// Has a player pick it up, when the hook returns, as `pick_up_block`. Not players.
    pub fn pick_up(&self, carried: &ModCarried, player: &EntityView<'_>) {
        if let Some(world) = self.entity().level() {
            asking::ask(&world, Change::Carry(Carry { what: What::Entity(self.entity().uuid()), key: carried.key, player: player.entity().uuid() }));
        }
    }
}

pub(crate) enum What {
    Block(BlockPos),
    Entity(Uuid),
    Down(BlockPos),
}

pub(crate) struct Carry {
    pub what: What,
    pub key: &'static str,
    pub player: Uuid,
}

/// Does a queued change.
pub(crate) fn apply(world: &Arc<SteelWorld>, carry: &Carry) {
    let Some(entity) = super::entities::find_in(world, &carry.player) else { return };
    let Some(player) = entity.as_player() else { return };
    let done = match &carry.what {
        What::Down(pos) => put_down(world, player, carry.key, *pos),
        _ if load(player, carry.key).is_some() => Ok(()),
        What::Block(pos) => take_block(world, *pos).map(|load| keep(player, carry.key, &load)),
        What::Entity(id) => take_entity(world, id).map(|load| keep(player, carry.key, &load)),
    };
    super::seen::refresh(player);
    if let Err(why) = done {
        log::debug!("[Weld API] `{}`: nothing is carried: {why}", carry.key);
    }
}

fn keep(player: &Player, key: &str, load: &Load) {
    saved::apply(None, slot(player), key, saved::encode(key, load));
}

/// Takes the block out of the world.
fn take_block(world: &Arc<SteelWorld>, pos: BlockPos) -> Result<Load, String> {
    let state = world.get_block_state(pos);
    let block = state.get_block();
    let view = State { state };
    let half = matches!(view.property("half").as_deref(), Some("lower" | "upper")) || view.property("part").is_some() || view.property("extended").as_deref() == Some("true");
    if state.is_air() || block.config.destroy_time < 0.0 || block.config.liquid || half || block == &vanilla_blocks::PISTON_HEAD {
        return Err(format!("{} can't be", block.key));
    }
    // What a chest of loot holds isn't rolled: it stays a secret.
    let nbt = match world.get_block_entity(pos) {
        Some(entity) => hex(&entity.save_without_metadata())?,
        None => String::new(),
    };
    let values = saved::of_block(world, pos).into_iter().filter_map(|(key, value)| Some((key, String::from_utf8(value).ok()?))).collect();
    let states = REGISTRY.blocks.properties(state).map(|(k, v)| (k.to_owned(), v.to_owned())).collect();
    let left = if view.property("waterlogged").as_deref() == Some("true") { vanilla_blocks::WATER.default_state() } else { vanilla_blocks::AIR.default_state() };
    // What's in it goes along, so it doesn't drop.
    if !world.set_block(pos, left, UpdateFlags::UPDATE_ALL | UpdateFlags::UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS) {
        return Err("the world kept it".to_owned());
    }
    Ok(Load { name: block.key.to_string(), block: Some(states), nbt, values })
}

/// Takes the creature out of the world.
fn take_entity(world: &Arc<SteelWorld>, id: &Uuid) -> Result<Load, String> {
    let entity = super::entities::find_in(world, id).filter(|e| !e.is_removed() && e.as_player().is_none()).ok_or("it's gone, or a player")?;
    if entity.as_living_entity().is_some_and(|l| l.is_dead_or_dying()) {
        return Err("it's dead".to_owned());
    }
    if let Some(tied) = entity.as_leashable().filter(|e| e.is_leashed()) {
        tied.drop_leash();
    }
    entity.eject_passengers();
    entity.stop_riding();
    let nbt = entity.nbt_for_passenger_save().ok_or("it's never saved")?;
    let load = Load { name: entity.entity_type().key.to_string(), block: None, nbt: hex(&nbt)?, values: BTreeMap::new() };
    // Not discarded, which would spill a chest minecart.
    entity.set_removed(RemovalReason::ChangedWorld);
    Ok(load)
}

/// Puts what they carry at `pos`, if there's room.
fn put_down(world: &Arc<SteelWorld>, player: &Player, key: &str, pos: BlockPos) -> Result<(), String> {
    let Some(load) = load(player, key) else { return Ok(()) };
    let there = world.get_block_state(pos);
    if !world.is_in_valid_bounds(pos) || !there.is_replaceable() {
        return Err("there's no room".to_owned());
    }
    match &load.block {
        Some(states) => place(world, player, &load, states, pos, there)?,
        None => {
            let mut nbt = unhex(&load.nbt).ok_or("its data doesn't read")?;
            let at = DVec3::new(f64::from(pos.x()) + 0.5, f64::from(pos.y()), f64::from(pos.z()) + 0.5);
            for gone in ["Pos", "Motion", "FallDistance", "fall_distance", "Passengers"] {
                while nbt.remove(gone).is_some() {}
            }
            nbt.insert("Pos", NbtTag::List(NbtList::Double(vec![at.x, at.y, at.z])));
            let loaded = load_entity_recursive_owned(world, &nbt, EntitySpawnReason::Load, |_| {}).ok_or("this server doesn't know it, or it's a monster in Peaceful")?;
            super::happenings::not_new(|| add_spawned_entity(world, loaded.root)).map_err(|e| format!("{e:?}"))?;
        }
    }
    saved::apply(None, slot(player), key, None);
    Ok(())
}

fn place(world: &Arc<SteelWorld>, player: &Player, load: &Load, states: &BTreeMap<String, String>, pos: BlockPos, there: BlockStateId) -> Result<(), String> {
    let block = load.name.parse::<Identifier>().ok().and_then(|id| REGISTRY.blocks.by_key(&id)).ok_or("this server doesn't know the block")?;
    let mut state = State { state: block.default_state() };
    for (name, value) in states {
        state = state.with(name, value).unwrap_or(state);
    }
    // To its holder, as a furnace or a chest is placed; half of a double chest is a chest.
    if matches!(state.property("facing").as_deref(), Some("north" | "south" | "east" | "west")) {
        let facing = Direction::from_yaw(player.rotation().0).opposite();
        state = state.with("facing", facing.as_str()).unwrap_or(state);
    }
    if matches!(state.property("type").as_deref(), Some("left" | "right")) {
        state = state.with("type", "single").unwrap_or(state);
    }
    let wet = there.get_block() == &vanilla_blocks::WATER;
    state = state.with("waterlogged", if wet { "true" } else { "false" }).unwrap_or(state);
    let state = state.state;
    let behavior = BLOCK_BEHAVIORS.get_behavior_for_state(state).ok_or("this server doesn't know the block")?;
    if !behavior.can_survive(state, world.as_ref(), pos) || !world.is_unobstructed(state.get_collision_shape_at(pos), pos) {
        return Err("it can't stand there".to_owned());
    }
    if !world.set_block(pos, state, UpdateFlags::UPDATE_ALL) {
        return Err("the world didn't take it".to_owned());
    }
    if let (Some(entity), Some(nbt)) = (world.get_block_entity(pos), unhex(&load.nbt)) {
        entity.load_with_owned_components(&nbt).map_err(|e| e.to_string())?;
        entity.set_changed();
        world.send_block_updated(pos);
    }
    for (key, value) in &load.values {
        let slot = Slot::Block(world.key.to_string(), pos.x(), pos.y(), pos.z());
        saved::apply(Some(world), slot, key, Some(value.clone().into_bytes()));
    }
    Ok(())
}

/// A player died: all they carry is put down as near as there's room; what finds none they still carry.
pub(crate) fn died(player: &Player) {
    let world = player.get_world();
    let at = player.block_position();
    let mut near: Vec<BlockPos> = (-1..=3).flat_map(|y| (-2..=2).flat_map(move |x| (-2..=2).map(move |z| at.offset(x, y, z)))).collect();
    near.sort_by_key(|p| ((p.x() - at.x()).pow(2) + (p.z() - at.z()).pow(2)) * 2 + (p.y() - at.y()).pow(2) * 3);
    for key in super::registered().map_or(&[][..], |r| r.carried.as_slice()) {
        let _ = near.iter().any(|pos| load(player, key).is_none() || put_down(&world, player, key, *pos).is_ok());
    }
    super::seen::refresh(player);
}

#[cfg(test)]
mod tests;
