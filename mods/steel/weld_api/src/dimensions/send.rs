//! Sending someone to another dimension (step9j.md, "Moving"): `entity.send("example_gems:ruby_depths", pos)`.
//!
//! The land there may have to be made first, so it's a job of the server's: it asks for the chunks, looks each tick whether they're
//! there, and gives up after half a minute, with the entity still where it was. Nothing waits.

use glam::DVec3;
use steel_protocol::packets::game::RelativeMovement;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::vanilla_blocks;
use steel_utils::types::UpdateFlags;
use steel_utils::{BlockPos, ChunkPos, SectionPos};

use crate::chunk::chunk_request::{ChunkRequestHandle, ChunkRequestState, ChunkTicketKind};
use crate::chunk::status::ChunkStatus;
use crate::entity::{PendingWorldChangeToken, SharedEntity, change_entity_world};
use crate::player::connection::NetworkConnection as _;
use crate::portal::{TeleportPostTransition, TeleportTransition};
use crate::server::jobs::{JobPoll, ServerJob, ServerJobContext};

use super::*;

/// Ticks the land has to be there.
const PATIENCE: u32 = 600;
/// How far from the asked place there may be ground, in blocks.
const NEAR: i32 = 16;

/// Where to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum To {
    /// On this block, whatever is there.
    Pos(BlockPos),
    /// On the highest free ground near a column.
    Ground(i32, i32),
}

/// Starts sending an entity to a world, by its name. An error says why it can't.
pub(crate) fn send(server: &Server, entity: &SharedEntity, dimension: &str, to: To) -> Result<(), String> {
    let Some(from) = entity.level() else { return Err("it isn't in a world".to_owned()) };
    let Some(target) = find(server, dimension, Some(from.domain())) else { return Err(no_world(server, dimension, from.domain())) };
    if target.domain() != from.domain() {
        return Err(format!("\"{dimension}\" belongs to another group of worlds, with other inventories"));
    }
    let (x, z) = match to {
        To::Pos(pos) => (pos.x(), pos.z()),
        To::Ground(x, z) => (x, z),
    };
    if x.abs().max(z.abs()) >= World::MAX_LEVEL_SIZE {
        return Err(format!("{x}, {z} is outside the world"));
    }
    // One that is on its way already goes there.
    let Some(token) = entity.begin_pending_world_change() else { return Ok(()) };
    let middle = ChunkPos::new(SectionPos::block_to_section_coord(x), SectionPos::block_to_section_coord(z));
    let around = if matches!(to, To::Ground(..)) { 1 } else { 0 };
    let request = target.chunk_map.request_square(middle, around, ChunkStatus::Full, ChunkTicketKind::Portal);
    server.jobs.spawn(Sending { entity: Arc::clone(entity), from, target, to, token, request, waited: 0 });
    Ok(())
}

struct Sending {
    entity: SharedEntity,
    from: Arc<World>,
    target: Arc<World>,
    to: To,
    token: PendingWorldChangeToken,
    request: ChunkRequestHandle,
    waited: u32,
}

impl Sending {
    fn still_there(&self) -> bool {
        !self.entity.is_removed()
            && self.entity.is_world_change_token_pending(self.token)
            && self.entity.level().is_some_and(|w| Arc::ptr_eq(&w, &self.from))
            && self.entity.as_living_entity().is_none_or(|l| l.get_health() > 0.0)
            && self.entity.as_player().is_none_or(|p| !p.connection.closed())
    }

    fn done(&self) -> JobPoll {
        if self.entity.finish_pending_world_change(self.token)
            && let Some(player) = self.entity.as_player()
        {
            player.retry_deferred_death_respawn();
        }
        JobPoll::Finished
    }
}

impl ServerJob for Sending {
    fn poll(&mut self, _: &mut ServerJobContext) -> JobPoll {
        if !self.still_there() {
            return self.done();
        }
        match self.request.poll() {
            ChunkRequestState::Ready if self.request.ready_chunks().is_some() => {}
            ChunkRequestState::Cancelled => return self.done(),
            _ => {
                self.waited += 1;
                if self.waited < PATIENCE {
                    return JobPoll::Pending;
                }
                log::warn!("[Weld API] {} isn't sent to {}: its land wasn't there after 30 seconds", self.entity.entity_type().key, name_of(&self.target));
                self.request.cancel();
                return self.done();
            }
        }
        let at = match self.to {
            To::Pos(pos) => pos,
            To::Ground(x, z) => ground(&self.target, x, z).unwrap_or_else(|| platform(&self.target, x, z)),
        };
        let there = TeleportTransition {
            target_world: Arc::clone(&self.target),
            position: DVec3::new(f64::from(at.x()) + 0.5, f64::from(at.y()), f64::from(at.z()) + 0.5),
            rotation: self.entity.rotation(),
            velocity: DVec3::ZERO,
            relatives: RelativeMovement::NONE,
            portal_cooldown: 0,
            as_passenger: false,
            post_transition: TeleportPostTransition::do_nothing(),
        };
        match change_entity_world(Arc::clone(&self.entity), &there) {
            // An entity is made anew in the other world, a player is the same one.
            Some(new) if !Arc::ptr_eq(&new, &self.entity) => JobPoll::Finished,
            _ => self.done(),
        }
    }

    fn cancel(&mut self) {
        self.request.cancel();
        self.done();
    }
}

/// Where one can stand in a column: the highest place with solid ground and two blocks of air, or `None`.
fn stand(world: &World, x: i32, z: i32) -> Option<i32> {
    let low = world.get_min_y();
    let top = low + world.dimension_type.logical_height - 1;
    let free = |y: i32| {
        let state = world.get_block_state(BlockPos::new(x, y, z));
        !state.has_fluid() && state.get_collision_shape_at(BlockPos::new(x, y, z)).is_empty()
    };
    let (mut above, mut higher) = (false, false);
    for y in (low..=top).rev() {
        let here = free(y);
        if !here && above && higher {
            let pos = BlockPos::new(x, y, z);
            let state = world.get_block_state(pos);
            // The leaves of a tree are ground to nobody.
            let holds = !state.has_fluid() && !state.get_block().has_tag(steel_registry::vanilla_block_tags::BlockTag::LEAVES);
            if holds {
                return Some(y + 1);
            }
        }
        (higher, above) = (above, here);
    }
    None
}

/// The nearest column one can stand in.
pub(super) fn ground(world: &World, x: i32, z: i32) -> Option<BlockPos> {
    for ring in 0..=NEAR {
        for dx in -ring..=ring {
            let edge = dx.abs() == ring;
            for dz in (-ring..=ring).step_by(if edge || ring == 0 { 1 } else { 2 * ring as usize }) {
                if let Some(y) = stand(world, x + dx, z + dz) {
                    return Some(BlockPos::new(x + dx, y, z + dz));
                }
            }
        }
    }
    None
}

/// Five blocks square of stone with air over it: on the sea, or in nothing at the height of the End's.
pub(super) fn platform(world: &Arc<World>, x: i32, z: i32) -> BlockPos {
    let y = world.sea_level.max(world.get_min_y() + 48);
    let floor = vanilla_blocks::STONE.default_state();
    let air = vanilla_blocks::AIR.default_state();
    for dx in -2..=2 {
        for dz in -2..=2 {
            world.set_block(BlockPos::new(x + dx, y, z + dz), floor, UpdateFlags::UPDATE_ALL);
            for up in 1..=3 {
                world.set_block(BlockPos::new(x + dx, y + up, z + dz), air, UpdateFlags::UPDATE_ALL);
            }
        }
    }
    BlockPos::new(x, y + 1, z)
}
