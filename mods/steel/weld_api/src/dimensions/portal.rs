//! A portal to a mod's dimension (step9j.md, "Portal"): `.portal(Portal::frame("example_gems:ruby_block").lit_with("example_gems:ruby"))`.
//!
//! - **A block of its own**, `<dimension>_portal`, a copy of the Nether portal's, in the mod's colour (`add_files`). It stands as long as its
//!   frame does. Who stands in it is in a portal for SteelMC, so waiting, cooling down and leaving are SteelMC's own.
//! - **Lighting it** (`light`) comes before what the item does by itself.
//! - **Going through** is SteelMC's journey to the Nether, with four things changed: where it leads (`target`), how far around a portal
//!   is looked for (`near`), which portal is looked for (`find`) and what a new one is made of (`floor`, `build`). SteelMC's functions
//!   don't say which portal they're for, so `journey` notes it around the one that calls them.

use std::cell::Cell;
use std::collections::BTreeMap;

use steel_registry::blocks::BlockRef;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::blocks::properties::BlockStateProperties;
use steel_registry::items::ItemRef;
use steel_registry::items::item::BlockHitResult;
use steel_registry::poi::{PoiBlockMatcher, PointOfInterestType};
use steel_registry::{REGISTRY, sound_events, vanilla_blocks};
use steel_utils::axis::Axis;
use steel_utils::types::{InteractionHand, UpdateFlags};
use steel_utils::{BlockPos, BlockStateId, Direction};

use super::*;
use crate::behavior::{BlockBehavior, BlockPlaceContext, InteractionResult, InventoryAccess};
use crate::entity::{Entity, InsideBlockEffectCollector, SharedEntity};
use crate::mods::weld_api::Registered;
use crate::player::Player;
use crate::poi::OccupationStatus;
use crate::portal::portal_shape::{PortalFrameConfig, PortalShape};
use crate::portal::{PortalKind, TeleportTransition, nether_portal};
use crate::world::ScheduledTickAccess;

mod swirl;

/// How far around a portal is looked for on the other side, in blocks: as the way out of the Nether, or near.
const FAR: i32 = 128;
const NEAR: i32 = 32;

/// A dimension's portal, as registered.
#[derive(Debug)]
pub struct Made {
    /// What's in the frame.
    pub(crate) block: BlockRef,
    frame: BlockRef,
    lit_with: Vec<ItemRef>,
    color: u32,
}

impl Made {
    fn shape(&self) -> PortalFrameConfig {
        PortalFrameConfig { min_width: 2, max_width: 21, min_height: 3, max_height: 21, frame: self.frame, portal: self.block }
    }
}

// ---- Registration ----

/// Adds the block; what it's framed and lit with is looked up once everything is registered.
pub(super) fn register(reg: &mut Registrar<'_>, dimension: &str) -> Option<BlockRef> {
    let block = reg.block(&format!("{dimension}_portal")).copy_of("minecraft:nether_portal").register();
    reg.block_behavior(block, |block| Box::new(PortalBlock { block }));
    block.0.map(|i| reg.infos[i].block)
}

/// Looks up what a portal is made of, among the portals so far.
pub(super) fn make(reg: &mut Registrar<'_>, whose: &str, owner: &str, asked: &Portal, block: BlockRef) -> Option<Made> {
    let mut wrong = Vec::new();
    let blocks = &reg.registry.blocks;
    let frame = full(owner, &asked.frame).and_then(|k| blocks.by_key(&k));
    match frame {
        None => wrong.push(format!("there's no block \"{}\"{}", asked.frame, did_you_mean(&asked.frame, blocks.iter().map(|(_, b)| &b.key)))),
        Some(b) if b.config.is_air || b.config.liquid || !b.config.has_collision => {
            wrong.push(format!("\"{}\" can't be a frame: it isn't a solid block", b.key));
        }
        Some(_) => {}
    }
    let items = &reg.registry.items;
    let lit_with: Vec<ItemRef> = match asked.lit_with.strip_prefix('#') {
        Some(tag) => full(owner, tag).and_then(|t| items.get_tag(&t)).unwrap_or_default(),
        None => full(owner, &asked.lit_with).and_then(|k| items.by_key(&k)).into_iter().collect(),
    };
    if lit_with.is_empty() {
        let near = if asked.lit_with.starts_with('#') { String::new() } else { did_you_mean(&asked.lit_with, items.iter().map(|(_, i)| &i.key)) };
        wrong.push(format!("there's no item \"{}\"{near}", asked.lit_with));
    }
    if asked.color > 0xFF_FF_FF {
        wrong.push(format!("color: {:#x} isn't a colour, 0xRRGGBB", asked.color));
    }
    if let Some(frame) = frame {
        let vanillas = |i: &&ItemRef| i.key.namespace == "minecraft" && matches!(&*i.key.path, "flint_and_steel" | "fire_charge");
        if frame.key == vanilla_blocks::OBSIDIAN.key
            && let Some(item) = lit_with.iter().find(vanillas)
        {
            wrong.push(format!("obsidian lit with \"{}\" is the Nether's portal", item.key));
        }
        for d in &reg.out.dimensions {
            let same = d.portal.as_ref().filter(|p| p.frame.key == frame.key);
            if let Some(item) = same.and_then(|p| p.lit_with.iter().find(|i| lit_with.iter().any(|o| o.key == i.key))) {
                wrong.push(format!("a frame of \"{}\" lit with \"{}\" already leads to \"{}\"", frame.key, item.key, d.key));
            }
        }
    }
    let good = wrong.is_empty();
    reg.errors.extend(wrong.into_iter().map(|why| format!("{whose}: portal: {why}")));
    let frame = frame.filter(|_| good)?;
    // SteelMC keeps where portals are by this.
    let poi = PointOfInterestType {
        key: block.key.clone(),
        blocks: Box::leak(Box::new([PoiBlockMatcher { block, properties: &[] }])),
        ticket_count: 0,
        search_distance: 1,
    };
    reg.registry.poi_types.register(Box::leak(Box::new(poi)));
    Some(Made { block, frame, lit_with, color: asked.color })
}

// ---- Which one ----

fn portals() -> impl Iterator<Item = (&'static Dimension, &'static Made)> {
    dimensions().iter().filter_map(|d| Some((d, d.portal.as_ref()?)))
}

fn of_block(block: BlockRef) -> Option<(&'static Dimension, &'static Made)> {
    portals().find(|(_, p)| p.block == block)
}

/// Where a portal to `d` leads from a world: there, or from there back to the main world.
fn other_side(server: &Server, d: &Dimension, from: &World) -> Option<Arc<World>> {
    let inside = |world: &World| of_world(&world.key).is_some_and(|o| o.key == d.key);
    if inside(from) {
        server.worlds.default_world(from.domain()).filter(|w| !inside(w)).cloned()
    } else {
        find(server, &d.key.to_string(), Some(from.domain()))
    }
}

// ---- The block ----

struct PortalBlock {
    block: BlockRef,
}

impl BlockBehavior for PortalBlock {
    fn update_shape(
        &self,
        state: BlockStateId,
        world: &dyn ScheduledTickAccess,
        pos: BlockPos,
        direction: Direction,
        _neighbor_pos: BlockPos,
        neighbor_state: BlockStateId,
    ) -> BlockStateId {
        let axis: Axis = state.get_value(&BlockStateProperties::HORIZONTAL_AXIS);
        let side = direction.get_axis();
        if (side != axis && side != Axis::Y) || neighbor_state.get_block() == self.block {
            return state;
        }
        let whole = of_block(self.block).and_then(|(_, p)| PortalShape::find_any_shape(world, pos, axis, &p.shape())).is_some_and(|s| s.is_complete());
        if whole { state } else { vanilla_blocks::AIR.default_state() }
    }

    fn get_state_for_placement(&self, _: &BlockPlaceContext<'_>) -> Option<BlockStateId> {
        Some(self.block.default_state())
    }

    fn entity_inside(&self, _: BlockStateId, _: &Arc<World>, pos: BlockPos, entity: &dyn Entity, _: &mut InsideBlockEffectCollector, _: bool) {
        if entity.can_use_portal(false) {
            entity.set_as_inside_portal(PortalKind::Nether, pos);
        }
    }
}

/// Hook (`before` SteelMC makes the item's use in `use_item_on`): the block had no use of its own, and the player may build here.
pub(crate) fn light(player: &&Arc<Player>, world: &&Arc<World>, hand: &InteractionHand, hit: &&BlockHitResult) -> Option<InteractionResult> {
    portals().next()?;
    let clicked = world.get_block_state(hit.block_pos).get_block();
    let item = player.inventory.lock().get_item_in_hand(*hand).item;
    let (d, portal) = portals().find(|(_, p)| p.frame == clicked && p.lit_with.contains(&item))?;
    let inside = hit.block_pos.relative(hit.direction);
    let shape = PortalShape::find_empty_portal_shape(world.as_ref(), inside, &portal.shape())?;
    if other_side(&player.server(), d, world).is_none() {
        super::super::events::Who(player).tell(&format!("There's no {} here for a portal to lead to.", d.key));
        return Some(InteractionResult::Fail);
    }
    shape.place_portal_blocks(world);
    let used = InventoryAccess::new(Arc::clone(&player.inventory), *hand);
    let infinite = player.has_infinite_materials();
    // What can wear out does; anything else stays as it is.
    let wears = used.with_item(|item| {
        let wears = item.is_damageable_item();
        if wears {
            item.hurt_and_break(1, infinite);
        }
        wears
    });
    let sound = if wears { &sound_events::ITEM_FLINTANDSTEEL_USE } else { &sound_events::BLOCK_AMETHYST_BLOCK_CHIME };
    world.play_block_sound(sound, inside, 1.0, rand::random_range(0.8..1.2), None);
    Some(InteractionResult::SuccessServer)
}

// ---- The way there ----

/// Hook (`after` `resolve_nether_portal_target` in `Server::queue_nether_portal_change`).
pub(crate) fn target<T>(server: &Arc<Server>, _: &SharedEntity, from: &Arc<World>, at: &BlockPos, _: &T, _: &u64, _: &bool, found: &mut Option<Arc<World>>) {
    if let Some((d, _)) = of_block(from.get_block_state(*at).get_block()) {
        *found = other_side(server, d, from);
    }
}

/// Hook (`after` `is_nether_dimension_type` there): whether a portal on the other side is looked for near only. Far is 441 chunks to
/// load, so it's only for a way where one step is several.
pub(crate) fn near<T>(server: &Arc<Server>, _: &SharedEntity, from: &Arc<World>, at: &BlockPos, _: &T, _: &u64, _: &bool, near: &mut bool) {
    if let Some((d, _)) = of_block(from.get_block_state(*at).get_block())
        && let Some(to) = other_side(server, d, from)
    {
        *near = DimensionType::get_teleportation_scale(from.dimension_type, to.dimension_type) <= 1.0;
    }
}

thread_local! {
    /// The portal of the journey being made, inside `journey`.
    static JOURNEY: Cell<Option<&'static Made>> = const { Cell::new(None) };
}

/// Which portal a journey goes through. The land on the other side can take a while, and the portal may be broken by then.
fn portal_of(from: &World, to: &World, entry: BlockPos) -> Option<&'static Made> {
    let block = from.get_block_state(entry).get_block();
    if block.key == vanilla_blocks::NETHER_PORTAL.key {
        return None;
    }
    let to_vanillas = [&THE_NETHER.key, &THE_END.key].contains(&&to.dimension_type.key);
    let of = |world: &World| of_world(&world.key).and_then(|d| d.portal.as_ref());
    of_block(block).map(|(_, p)| p).or_else(|| of(to)).or_else(|| of(from).filter(|_| !to_vanillas))
}

/// Hook (`head` on `nether_portal::calculate_transition`): notes whose portal it is, and has SteelMC do the rest.
pub(crate) fn journey(
    from: &mut &Arc<World>,
    to: &mut &Arc<World>,
    entity: &mut &dyn Entity,
    entry: &mut BlockPos,
    exit: &mut BlockPos,
    near: &mut bool,
) -> Option<Option<TeleportTransition>> {
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            JOURNEY.set(None);
        }
    }
    if JOURNEY.get().is_some() {
        return None;
    }
    let portal = portal_of(from, to, *entry)?;
    let _done = Done;
    JOURNEY.set(Some(portal));
    Some(nether_portal::calculate_transition(from, to, *entity, *entry, *exit, *near))
}

/// Hook (`head` on `World::find_closest_nether_portal_position`).
pub(crate) fn find_portal(world: &World, around: &mut BlockPos, near: &mut bool) -> Option<Option<BlockPos>> {
    let portal = JOURNEY.get()?;
    let radius = if *near { NEAR } else { FAR };
    let kind = REGISTRY.poi_types.type_id_for_state(portal.block.default_state())?;
    let known = world.poi_storage.lock().get_in_horizontal_square(&|k| k == kind, *around, radius, OccupationStatus::Any);
    let far = |pos: &BlockPos| {
        let [x, y, z] = [pos.x() - around.x(), pos.y() - around.y(), pos.z() - around.z()].map(i64::from);
        (x * x + y * y + z * z, pos.y())
    };
    let there = |pos: &BlockPos| world.is_block_within_world_border(*pos) && world.get_block_state(*pos).get_block() == portal.block;
    Some(known.into_iter().map(|(pos, _)| pos).filter(there).min_by_key(far))
}

/// A place in or around a frame: `width` along it, `aside` of it.
fn place(origin: BlockPos, along: Direction, width: i32, height: i32, aside: i32) -> BlockPos {
    origin.relative_n(along, width).relative_n(along.rotate_y_clockwise(), aside).above_n(height)
}

/// Hook (`head` on `World::clear_nether_portal_fallback_box`): room and a floor where there's no ground. SteelMC has looked
/// that every place can be written; `set_block` also says no where the block is there already.
pub(crate) fn floor(world: &Arc<World>, origin: &mut BlockPos, along: &mut Direction) -> Option<bool> {
    let portal = JOURNEY.get()?;
    let (frame, air) = (portal.frame.default_state(), vanilla_blocks::AIR.default_state());
    for aside in -1..2 {
        for width in 0..2 {
            for height in -1..3 {
                let _ = world.set_block(place(*origin, *along, width, height, aside), if height < 0 { frame } else { air }, UpdateFlags::UPDATE_ALL);
            }
        }
    }
    Some(true)
}

/// Hook (`head` on `World::place_nether_portal_frame_and_blocks`).
pub(crate) fn build(world: &Arc<World>, origin: &mut BlockPos, along: &mut Direction, axis: &mut Axis) -> Option<bool> {
    let portal = JOURNEY.get()?;
    let frame = portal.frame.default_state();
    for (width, height) in (-1..3).flat_map(|w| (-1..4).map(move |h| (w, h))) {
        if !(0..2).contains(&width) || !(0..3).contains(&height) {
            let _ = world.set_block(place(*origin, *along, width, height, 0), frame, UpdateFlags::UPDATE_ALL);
        }
    }
    let inside = portal.block.default_state().set_value(&BlockStateProperties::HORIZONTAL_AXIS, *axis);
    for (width, height) in (0..2).flat_map(|w| (0..3).map(move |h| (w, h))) {
        let _ = world.set_block(place(*origin, *along, width, height, 0), inside, UpdateFlags::UPDATE_CLIENTS | UpdateFlags::UPDATE_KNOWN_SHAPE);
    }
    Some(true)
}

// ---- What it looks like ----

fn chunk(out: &mut Vec<u8>, name: &[u8; 4], data: &[u8]) {
    let mut crc = flate2::Crc::new();
    crc.update(name);
    crc.update(data);
    out.extend((data.len() as u32).to_be_bytes());
    out.extend(name);
    out.extend(data);
    out.extend(crc.sum().to_be_bytes());
}

/// The swirl in a colour, from a dark shade of it to a light one, and more see-through where it's dark.
fn picture(rgb: u32) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut head = Vec::new();
    head.extend(16_u32.to_be_bytes());
    head.extend(256_u32.to_be_bytes());
    // Eight bits a pixel, by palette.
    head.extend([8, 3, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &head);
    let [_, colors @ ..] = rgb.to_be_bytes();
    let shade = |i: u8, c: u8| {
        let light = f32::from(i) / 63.0;
        f32::from(c).mul_add(0.75_f32.mul_add(light, 0.25), light.powi(3) * 70.0).min(255.0) as u8
    };
    let palette: Vec<u8> = (0..64).flat_map(|i| colors.map(|c| shade(i, c))).collect();
    chunk(&mut out, b"PLTE", &palette);
    chunk(&mut out, b"tRNS", &(150..214).collect::<Vec<u8>>());
    out.extend(swirl::SWIRL);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// The look of the portals' blocks in the bundle, but for what a mod has itself.
pub(crate) fn add_files(registered: &Registered, files: &mut BTreeMap<String, Vec<u8>>) {
    for portal in registered.dimensions.iter().filter_map(|d| d.portal.as_ref()) {
        let (of, name) = (&portal.block.key.namespace, &portal.block.key.path);
        let mut add = |path: String, json: Value| {
            files.entry(path).or_insert_with(|| format!("{json:#}\n").into_bytes());
        };
        let model = |side: &str| json!({ "model": format!("{of}:block/{name}_{side}") });
        add(format!("assets/{of}/blockstates/{name}.json"), json!({ "variants": { "axis=x": model("ns"), "axis=z": model("ew") } }));
        for (side, from, to, faces) in [("ns", [0, 0, 6], [16, 16, 10], ["north", "south"]), ("ew", [6, 0, 0], [10, 16, 16], ["east", "west"])] {
            let face = json!({ "uv": [0, 0, 16, 16], "texture": "#portal" });
            let texture = format!("{of}:block/{name}");
            let model = json!({
                "textures": { "particle": texture, "portal": texture },
                "elements": [{ "from": from, "to": to, "faces": { faces[0]: face, faces[1]: face } }],
            });
            add(format!("assets/{of}/models/block/{name}_{side}.json"), model);
        }
        let texture = format!("assets/{of}/textures/block/{name}.png");
        if !files.contains_key(&texture) {
            files.insert(format!("{texture}.mcmeta"), b"{ \"animation\": { \"frametime\": 2 } }\n".to_vec());
            files.insert(texture, picture(portal.color));
        }
    }
}

#[cfg(test)]
mod tests;
