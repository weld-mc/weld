//! Sitting and sleeping (step9l.md §4).
//!
//! A player sits on a block display that shows nothing, which any client knows and nobody can click. Its tag says which block it
//! belongs to: `weld.seat 1 64 -3 gems:chair`. It goes with its rider or its block, and is saved with a player who leaves sitting, as
//! a minecart is. SteelMC doesn't put a player beside what they get off, so Weld does.
//!
//! Sleeping goes by the dimension's rules for beds. SteelMC's own `start_sleep_in_bed` needs a bed (its facing, its two blocks), and
//! its tick wakes who sleeps on anything else.

use std::cell::Cell;
use std::sync::Arc;

use glam::DVec3;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::blocks::properties::BlockStateProperties;
use steel_registry::blocks::shapes::VoxelShape;
use steel_registry::{vanilla_custom_stats, vanilla_entities};
use steel_utils::types::GameType;
use steel_utils::{BlockPos, Direction, WorldAabb, axis::Axis};
use text_components::{TextComponent, translation::TranslatedMessage};

use crate::entity::entities::BlockDisplayEntity;
use crate::entity::{Entity, LivingEntity, RemovalReason, SharedEntity, dismount_helper, next_entity_id};
use crate::player::{Player, PlayerRespawnConfig};
use crate::world::World;

const TAG: &str = "weld.seat ";
/// How far a player may be from what they sit or sleep on.
const REACH: f64 = 16.0;

fn tag(pos: BlockPos, block: &steel_utils::Identifier) -> String {
    format!("{TAG}{} {} {} {block}", pos.x(), pos.y(), pos.z())
}

/// The block a seat belongs to and its name; `None` for any other entity.
fn seat_of(entity: &dyn Entity) -> Option<(BlockPos, String)> {
    if entity.entity_type() != &vanilla_entities::BLOCK_DISPLAY {
        return None;
    }
    let tags = entity.tags();
    let mut parts = tags.iter().find_map(|t| t.strip_prefix(TAG))?.split(' ');
    let mut number = || parts.next()?.parse().ok();
    let pos = BlockPos::new(number()?, number()?, number()?);
    Some((pos, parts.next()?.to_owned()))
}

/// The block a player sits on.
pub(crate) fn sitting_on(entity: &dyn Entity) -> Option<BlockPos> {
    seat_of(entity.vehicle()?.as_ref()).map(|(pos, _)| pos)
}

fn near(player: &Player, pos: BlockPos) -> bool {
    player.position().distance(pos.get_center()) <= REACH
}

fn taken(world: &World, pos: BlockPos) -> bool {
    let c = pos.get_bottom_center();
    let around = WorldAabb::new(c.x - 1.0, c.y - 1.0, c.z - 1.0, c.x + 1.0, c.y + 3.0, c.z + 1.0);
    world.has_entity_in_aabb_matching(&around, |e| seat_of(e).is_some_and(|(at, _)| at == pos))
}

/// Sits a player down on a block, `height` blocks above its floor. Nothing happens when somebody sits there, for who sneaks, sleeps or
/// is too far away.
pub(crate) fn sit(player: &Player, pos: BlockPos, height: f64) {
    let world = player.get_world();
    let state = world.get_block_state(pos);
    if state.is_air() || !near(player, pos) || !Entity::is_alive(player) || player.is_spectator() || player.is_sleeping() || player.is_crouching() || taken(&world, pos) {
        return;
    }
    let c = pos.get_bottom_center();
    let at = DVec3::new(c.x, c.y + height.clamp(0.0, 2.0), c.z);
    let seat: SharedEntity = Arc::new(BlockDisplayEntity::new(&vanilla_entities::BLOCK_DISPLAY, next_entity_id(), at, Arc::downgrade(&world)));
    seat.add_tag(tag(pos, &state.get_block().key));
    if world.try_add_entity(Arc::clone(&seat)).is_err() {
        return;
    }
    if let Some(facing) = front(state) {
        player.set_rotation((facing.to_yaw(), 0.0));
    }
    if !player.start_riding(&seat) {
        seat.set_removed(RemovalReason::Discarded);
    }
}

/// The front of a block with `.faces_player()`: who sits on one looks that way.
fn front(state: steel_utils::BlockStateId) -> Option<Direction> {
    let block = state.get_block();
    let flat = block.weld_shapes.is_some() && block.properties.iter().any(|p| p.get_name() == "facing" && p.value_count() == 4);
    flat.then(|| state.try_get_value(&BlockStateProperties::HORIZONTAL_FACING)).flatten()
}

/// A free place beside a block to stand: before it first, then around it, then on it.
fn beside(world: &Arc<World>, player: &Player, pos: BlockPos) -> DVec3 {
    let front = front(world.get_block_state(pos)).unwrap_or(Direction::North);
    let (right, back) = (front.rotate_y_clockwise(), front.opposite());
    let left = right.opposite();
    let step = |d: Direction| d.relative(pos);
    let around = [step(front), step(right), step(left), step(back), right.relative(step(front)), left.relative(step(front)), right.relative(step(back)), left.relative(step(back))];
    let levels = [0, 1, -1].into_iter().flat_map(|dy| around.into_iter().map(move |p| BlockPos::new(p.x(), p.y() + dy, p.z())));
    levels
        .chain([pos, pos.above()])
        .find_map(|p| dismount_helper::find_safe_dismount_location(world, player, p, true))
        .unwrap_or_else(|| pos.above().get_bottom_center())
}

fn get_off(player: &Player, seat: &dyn Entity, pos: BlockPos, stand: bool) {
    use steel_protocol::packets::game::CSetPassengers;
    player.base().stop_riding();
    player.base().set_boarding_cooldown(0);
    player.send_packet(CSetPassengers::new(seat.id(), Vec::new()));
    seat.set_removed(RemovalReason::Discarded);
    if stand && Entity::is_alive(player) {
        let (yaw, pitch) = player.rotation();
        if let Err(e) = player.teleport(beside(&player.get_world(), player, pos), yaw, pitch) {
            log::warn!("[Weld API] a player isn't put beside their seat: {e}");
        }
    }
}

/// Hook (`Player::stop_riding`): the seat goes, and who gets off by themself stands beside it. Anything else that ends the ride (a
/// teleport, a bed, death) puts them elsewhere.
pub fn player_stops_riding(player: &Player) -> Option<()> {
    let seat = player.vehicle()?;
    let Some((pos, _)) = seat_of(seat.as_ref()) else { return super::ride::player_stops(player) };
    get_off(player, seat.as_ref(), pos, player.wants_to_stop_riding());
    Some(())
}

/// Hook (`Display::tick_display`): a seat without a rider, or whose block is gone, goes.
pub fn seat_tick<E: Entity + ?Sized>(seat: &E) -> Option<()> {
    let seat = seat.as_entity_event_source();
    let (pos, block) = seat_of(seat)?;
    let rider = seat.passengers().into_iter().find(|p| p.as_player().is_some());
    let stays = seat.level().is_some_and(|w| w.get_block_state(pos).get_block().key.to_string() == block);
    match rider {
        Some(rider) if !stays || !rider.is_alive() => {
            if let Some(player) = rider.as_player() {
                get_off(player, seat, pos, true);
            }
        }
        Some(_) => {}
        None => seat.set_removed(RemovalReason::Discarded),
    }
    Some(())
}

/// Gets a player up from a seat of ours or a bed.
pub(crate) fn stand_up(player: &Player) {
    if player.is_sleeping() {
        player.stop_sleep_in_bed(true, true);
    } else if let Some(seat) = player.vehicle() {
        match seat_of(seat.as_ref()) {
            Some((pos, _)) => get_off(player, seat.as_ref(), pos, true),
            None => super::ride::get_off(player, seat.as_ref()),
        }
    }
}

fn say(key: &'static str) -> TextComponent {
    TranslatedMessage { key: key.into(), fallback: None, args: None }.component()
}

/// Lays a player down on a mod's block, by the rules of a bed in this dimension: when it's dark, with no monsters near, one to a block.
/// Why not is said above their hotbar. `Err` is for the log: a mistake of the mod.
pub(crate) fn sleep(player: &Player, pos: BlockPos) -> Result<(), String> {
    let world = player.get_world();
    let state = world.get_block_state(pos);
    if !is_mods(state) {
        return Err(format!("\"{}\" is no block of a mod: `sleep` needs one", state.get_block().key));
    }
    if player.is_sleeping() || !Entity::is_alive(player) || !near(player, pos) {
        return Ok(());
    }
    let rule = &world.dimension_type.bed_rule;
    let lies = |other: &Arc<Player>| other.id() != player.id() && other.sleeping_pos() == Some(pos);
    let mut somebody = false;
    world.players.iter_players(|_, other| {
        somebody |= lies(other);
        !somebody
    });
    let why = if somebody {
        Some(say("block.minecraft.bed.occupied"))
    } else if rule.destroy_on_use || !player.bed_rule_value_allows(rule.can_sleep) {
        Some(rule.error_message.map_or_else(|| say("block.minecraft.bed.no_sleep"), |m| m()))
    } else if player.game_mode() != GameType::Creative && player.monster_prevents_rest(pos) {
        Some(say("block.minecraft.bed.not_safe"))
    } else {
        None
    };
    if let Some(why) = why {
        player.send_overlay_message(&why);
        return Ok(());
    }
    if !super::happenings::sleeps(player, pos) {
        return Ok(());
    }
    player.set_sleep_counter(0);
    if let Err(e) = player.start_sleeping(pos) {
        return Err(e.to_string());
    }
    player.reset_custom_stat(&vanilla_custom_stats::TIME_SINCE_REST);
    let (yaw, pitch) = player.rotation();
    if let Err(e) = player.teleport(player.position(), yaw, pitch) {
        log::warn!("[Weld API] a sleeping player isn't moved: {e}");
    }
    player.sync_entity_data();
    player.award_custom_stat(&vanilla_custom_stats::SLEEP_IN_BED);
    if !world.can_sleep_through_nights() {
        player.send_overlay_message(&say("sleep.not_possible"));
    }
    world.update_sleeping_player_list();
    Ok(())
}

/// Where a player comes back after death, whatever is there, as `/spawnpoint` sets it.
pub(crate) fn set_respawn(player: &Player, pos: BlockPos) {
    let (yaw, pitch) = player.rotation();
    let at = crate::level_data::RespawnData::of(player.get_world().key.clone(), pos, yaw, pitch);
    player.set_respawn_position(Some(PlayerRespawnConfig::new(at, true)), true);
}

fn is_mods(state: steel_utils::BlockStateId) -> bool {
    super::registered().is_some_and(|r| state.0 >= r.vanilla_states)
}

/// How high above a mod's block one lies: on its shape.
pub(crate) fn sleep_height(shape: VoxelShape) -> f64 {
    if shape.is_empty() { 0.0 } else { shape.max(Axis::Y).clamp(0.0, 1.0) }
}

thread_local! {
    /// Whether the player in `tick_living_entity` lies on a mod's block that's still there.
    static LIES: Cell<bool> = const { Cell::new(false) };
}

/// Hook (before SteelMC's tick asks whether the bed is still there).
pub fn sleeper_checked(player: &Player) -> Option<()> {
    LIES.set(player.sleeping_pos().is_some_and(|pos| is_mods(player.get_world().get_block_state(pos))));
    None
}

/// Hook (around "no bed there any more"): a mod's block is one.
pub fn bed_is_gone(ask: impl FnOnce() -> bool) -> bool {
    let lies = LIES.take();
    ask() && !lies
}

#[cfg(test)]
#[path = "seats/tests.rs"]
mod tests;
