//! Riding (step9l.md §9): `reg.mob("ruby_golem").rideable(1.0)`, `player.ride(&mob)`.
//!
//! A ridden mob is moved by its rider's own game, as a horse is: Weld Client has the same speeds and seats (`WeldMobs`), and SteelMC checks and takes
//! the moves (`handle_move_vehicle`). Here is who gets on, where they sit, and where they stand after.

use std::cell::Cell;
use std::sync::Arc;

use glam::DVec3;
use steel_registry::entity_data::EntityPose;
use steel_registry::entity_type::{EntityAttachmentPoint, EntityAttachments, EntityDimensions};
use steel_utils::{BlockPos, Downcast as _};

use crate::behavior::BlockCollisionContext;
use crate::entity::{AgeableMob as _, Entity, SharedEntity, dismount_helper};
use crate::player::Player;
use crate::world::{ClipBlockShape, ClipFluid};

use super::mobs::{ModMobEntity, RideSpec};

/// The fastest, and the most seats and how far away one is, in blocks.
const FASTEST: f64 = 10.0;
const MOST_SEATS: usize = 8;
const FARTHEST: f32 = 32.0;

/// What's wrong with it.
pub(crate) fn check(ride: &RideSpec) -> Option<String> {
    if let Some(speed) = ride.speed.filter(|s| !(*s > 0.0 && *s <= FASTEST)) {
        return Some(format!("rideable: {speed} isn't a speed (more than 0, at most {FASTEST})"));
    }
    if ride.flies && ride.speed.is_none() {
        return Some("flies_ridden: it needs `.rideable(..)`, how fast it goes".to_owned());
    }
    if ride.seats.len() > MOST_SEATS {
        return Some(format!("it has {} seats; at most {MOST_SEATS}", ride.seats.len()));
    }
    ride.seats.iter().find(|(up, forward)| !(up.abs() <= FARTHEST && forward.abs() <= FARTHEST)).map(|s| format!("seat: {s:?} is too far away"))
}

/// Where its riders sit, among its measures.
pub(crate) fn seated(mut size: EntityDimensions, ride: Option<&RideSpec>) -> EntityDimensions {
    let seats: Vec<EntityAttachmentPoint> = ride.map_or(&[][..], |r| &r.seats).iter().map(|(up, forward)| EntityAttachmentPoint::new(0.0, f64::from(*up), f64::from(*forward))).collect();
    if !seats.is_empty() {
        size.attachments = EntityAttachments::new(seats.leak(), &[], &[], &[]);
    }
    size
}

/// Who steers it.
pub(crate) fn steers(mob: &ModMobEntity) -> Option<SharedEntity> {
    mob.def().ride.as_ref()?.speed?;
    mob.first_passenger().filter(|p| p.as_player().is_some())
}

pub(crate) fn has_room(mob: &ModMobEntity) -> bool {
    mob.passengers().len() < mob.def().ride.as_ref().map_or(1, |r| r.seats.len().max(1))
}

/// A click that nothing else took: gets them on.
pub(crate) fn gets_on(mob: &ModMobEntity, player: &Player) -> bool {
    if mob.def().ride.is_none() || player.is_secondary_use_active() || player.is_passenger() || !has_room(mob) || !mob.is_alive() || mob.is_baby() {
        return false;
    }
    let me = mob.level().and_then(|world| world.get_entity_by_id(mob.id()));
    me.is_some_and(|me| player.start_riding(&me))
}

thread_local! {
    static GETTING_OFF: Cell<bool> = const { Cell::new(false) };
}

/// Within `Player::stop_riding`: who gets off a mod's mob by themself stands beside it. SteelMC leaves them inside it.
pub(crate) fn player_stops(player: &Player) -> Option<()> {
    let vehicle = player.vehicle()?;
    vehicle.downcast_ref::<ModMobEntity>()?;
    if GETTING_OFF.get() || !player.wants_to_stop_riding() {
        return None;
    }
    get_off(player, vehicle.as_ref());
    Some(())
}

/// Gets a player off, beside it.
pub(crate) fn get_off(player: &Player, vehicle: &dyn Entity) {
    let beside = beside(player, vehicle);
    GETTING_OFF.set(true);
    player.stop_riding();
    GETTING_OFF.set(false);
    if Entity::is_alive(player) {
        let (yaw, pitch) = player.rotation();
        if let Err(e) = player.teleport(beside, yaw, pitch) {
            log::warn!("[Weld API] a player isn't put beside what they rode: {e}");
        }
    }
}

/// The nearest free place to stand that's clear of the mob, however wide it is, and not behind a wall; where the mob is if there's none.
fn beside(player: &Player, vehicle: &dyn Entity) -> DVec3 {
    let (world, at, pos) = (player.get_world(), vehicle.position(), vehicle.block_position());
    // From middle to middle, along an axis.
    let clear = f64::from(vehicle.dimensions_for_pose(EntityPose::Standing).half_width()) + f64::from(player.dimensions_for_pose(EntityPose::Standing).half_width());
    #[expect(clippy::cast_possible_truncation, reason = "a mob is a few blocks wide")]
    let far = (clear.ceil() as i32 + 1).min(16);
    let away = |p: &BlockPos| DVec3::new(f64::from(p.x()) + 0.5 - at.x, 0.0, f64::from(p.z()) + 0.5 - at.z);
    let mut around: Vec<BlockPos> = (-far..=far)
        .flat_map(|x| (-far..=far).map(move |z| BlockPos::new(pos.x() + x, pos.y(), pos.z() + z)))
        .filter(|p| away(p).x.abs().max(away(p).z.abs()) >= clear)
        .collect();
    around.sort_by(|a, b| away(a).length_squared().total_cmp(&away(b).length_squared()));
    let middle = DVec3::new(at.x, at.y + 1.0, at.z);
    let seen = |to: &DVec3| {
        let context = BlockCollisionContext::entity(at.y, false);
        world.clip(middle, *to + DVec3::Y, ClipBlockShape::Collider, ClipFluid::None, context).is_miss()
    };
    [0, 1, -1]
        .into_iter()
        .flat_map(|dy| around.iter().map(move |p| BlockPos::new(p.x(), p.y() + dy, p.z())))
        .find_map(|p| dismount_helper::find_safe_dismount_location(&world, player, p, true).filter(seen))
        .unwrap_or(at)
}

/// `entity.ride(&other)`: anything on anything, as far as the other has room.
pub(crate) fn ride(rider: &SharedEntity, on: &SharedEntity) {
    if Arc::ptr_eq(rider, on) || rider.uuid() == on.uuid() || !rider.is_alive() || !on.is_alive() {
        return;
    }
    rider.start_riding(on);
}

#[cfg(test)]
mod tests;
