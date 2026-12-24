//! Mods' mobs that appear by themselves (step9i.md, "Spawning"): with new land (`.in_new_chunks(..)`) and while playing (`.up_to(..)`).
//!
//! Weld's own and for mods' mobs only: SteelMC spawns nothing while playing, and vanilla's weights only mean something against
//! vanilla's other mobs. Nothing here loads a chunk, and vanilla's animals stay where they were for a seed (its random numbers
//! aren't touched).

use std::collections::HashSet;
use std::sync::Arc;

use glam::DVec3;
use rand::RngExt as _;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::entity_type::EntityTypeRef;
use steel_registry::vanilla_block_tags::BlockTag;
use steel_registry::vanilla_game_rules::SPAWN_MOBS;
use steel_registry::{RegistryEntry as _, RegistryExt as _, TaggedRegistryExt as _};
use steel_utils::random::Random as _;
use steel_utils::random::legacy_random::LegacyRandom;
use steel_utils::types::Difficulty;
use steel_utils::{BlockPos, Identifier, WorldAabb};

use crate::behavior::BLOCK_BEHAVIORS;
use crate::chunk::heightmap::HeightmapType;
use crate::entity::{ENTITIES, Entity as _, EntitySpawnPlacement, EntitySpawnReason, EntitySpawnRequest, spawn_entity};
use crate::physics::collision::has_spawn_block_collision;
use crate::world::{LevelReader, World};
use crate::worldgen::generator::vanilla::fuzzed_biome_at_block;
use crate::worldgen::region::WorldGenRegion;

use super::Registrar;
use super::mobs::{MobDef, Spawn, dark_enough};
use super::sounds::did_you_mean;

/// How far around a player mobs are counted.
const COUNTED: f64 = 128.0;
/// How near to and far from a player one appears, in a straight line: a monster farther than 128 blocks would be gone at once.
const NEAREST: f64 = 24.0;
const FARTHEST: f64 = 96.0;
/// Places tried before a try is given up.
const PLACES: u32 = 16;
/// How far down a monster's place is looked for below a random height.
const DOWN: i32 = 24;
/// Far enough from a group's first to stand apart, near enough to be one group.
const APART: i32 = 4;

/// One `.spawn(..)`, looked up.
#[derive(Debug, Clone)]
pub(crate) struct Appears {
    biomes: HashSet<usize>,
    up_to: usize,
    /// One try in so many ticks for each player, on average.
    every: f64,
    group: (u32, u32),
    /// Groups in a new chunk, on average.
    new_chunks: f64,
}

/// What's wrong with one, before its biomes are looked at.
pub(super) fn check(spawn: &Spawn, despawns: bool) -> Vec<String> {
    let mut errors = Vec::new();
    if spawn.up_to.is_some_and(|n| n == 0 || n > 200) {
        errors.push("spawn: up_to: 1 to 200".to_owned());
    }
    if spawn.every == Some(0) {
        errors.push("spawn: every: at least 1 second".to_owned());
    }
    if spawn.group.0 == 0 || spawn.group.0 > spawn.group.1 || spawn.group.1 > 32 {
        errors.push(format!("spawn: group: {}..={} isn't one (1 to 32)", spawn.group.0, spawn.group.1));
    }
    if let Some(n) = spawn.new_chunks {
        if !(n.is_finite() && n > 0.0 && n <= 1000.0) {
            errors.push(format!("spawn: in_new_chunks: {n} groups in 100 chunks; more than 0, at most 1000"));
        }
        if despawns {
            errors.push("spawn: in_new_chunks: it goes away far from players, so it would be gone before anyone comes; use `.up_to(..)`, or `.despawns(false)`".to_owned());
        }
    }
    errors
}

/// The biomes and the animals' food, once the mods' tags are there.
pub(crate) fn look_up(reg: &mut Registrar<'_>) {
    super::mobs::look_up_food(reg);
    for mob in &reg.out.mobs {
        let mut all = Vec::new();
        for spawn in &mob.spawns {
            let mut biomes = HashSet::new();
            for name in &spawn.biomes {
                let found: Option<Vec<usize>> = match name.strip_prefix('#') {
                    Some(tag) => tag.parse().ok().and_then(|t: Identifier| reg.registry.biomes.get_tag(&t)).map(|all| all.iter().filter_map(|b| b.try_id()).collect()),
                    None => name.parse().ok().and_then(|k: Identifier| reg.registry.biomes.id_from_key(&k)).map(|id| vec![id]),
                };
                match found {
                    Some(found) => biomes.extend(found),
                    None => {
                        let near = if name.starts_with('#') { String::new() } else { did_you_mean(name, reg.registry.biomes.iter().map(|(_, b)| &b.key)) };
                        let what = if name.starts_with('#') { "biome tag" } else { "biome" };
                        reg.errors.push(format!("mod `{}`: mob \"{}\": spawn: there's no {what} \"{name}\"{near}", mob.id.namespace, mob.id));
                    }
                }
            }
            all.push(Appears {
                biomes,
                // With new land only, unless the mod says how many.
                up_to: spawn.up_to.map_or(if spawn.new_chunks.is_some() { 0 } else { 4 }, |n| n as usize),
                every: 20.0 * f64::from(spawn.every.unwrap_or(if mob.monster() { 10 } else { 120 })),
                group: spawn.group,
                new_chunks: spawn.new_chunks.unwrap_or(0.0) / 100.0,
            });
        }
        let _ = mob.appears.set(all);
    }
}

fn all() -> impl Iterator<Item = (&'static MobDef, &'static Appears)> {
    let mobs = super::registered().map_or(&[][..], |r| &r.mobs);
    mobs.iter().flat_map(|m| m.appears.get().into_iter().flatten().map(move |a| (&**m, a)))
}

// ---- Where one can stand ----

/// Down from `y` to the first ground, at most `down` blocks: where its feet would be.
fn ground(level: &dyn LevelReader, x: i32, y: i32, z: i32, down: i32) -> Option<BlockPos> {
    let mut pos = BlockPos::new(x, y, z);
    for _ in 0..=down {
        if level.is_outside_build_height(pos.y() - 1) {
            return None;
        }
        if !level.get_block_state(pos.below()).is_air() {
            return Some(pos);
        }
        pos = pos.below();
    }
    None
}

fn body(kind: EntityTypeRef, pos: BlockPos) -> WorldAabb {
    let (x, y, z) = (f64::from(pos.x()) + 0.5, f64::from(pos.y()), f64::from(pos.z()) + 0.5);
    let half = f64::from(kind.dimensions.width) / 2.0;
    WorldAabb::new(x - half, y, z - half, x + half, y + f64::from(kind.dimensions.height), z + half)
}

/// Whether it has ground a mob may stand on, room for its size, and nothing wet or hurting around it.
fn fits(level: &dyn LevelReader, kind: EntityTypeRef, pos: BlockPos) -> bool {
    let below = pos.below();
    let under = level.get_block_state(below);
    if !BLOCK_BEHAVIORS.get_behavior(under.get_block()).is_valid_spawn(under, level, below, kind) {
        return false;
    }
    let body = body(kind, pos);
    if has_spawn_block_collision(level, body) {
        return false;
    }
    let (from, to) = (BlockPos::from(DVec3::new(body.min_x(), body.min_y(), body.min_z())), BlockPos::from(DVec3::new(body.max_x(), body.max_y(), body.max_z())));
    for x in from.x()..=to.x() {
        for y in from.y()..=to.y() {
            for z in from.z()..=to.z() {
                let state = level.get_block_state(BlockPos::new(x, y, z));
                if state.has_fluid() || state.get_block().has_tag(BlockTag::PREVENT_MOB_SPAWNING_INSIDE) {
                    return false;
                }
            }
        }
    }
    true
}

/// Beside the first of a group: up to a block higher, two lower.
fn beside(level: &dyn LevelReader, first: BlockPos, dx: i32, dz: i32) -> Option<BlockPos> {
    ground(level, first.x() + dx, first.y() + 1, first.z() + dz, 3)
}

// ---- While playing ----

/// Every tick that runs, after the world's entities and block entities.
pub(crate) fn tick(world: &Arc<World>) {
    let mut mobs = all().filter(|(_, a)| a.up_to > 0).peekable();
    if mobs.peek().is_none() || !world.tick_runs_normally() {
        return;
    }
    let mut players = Vec::new();
    world.players.iter_players(|_, player| {
        if !player.is_spectator() && !player.is_removed() {
            players.push(player.position());
        }
        true
    });
    if players.is_empty() || !world.get_game_rule(&SPAWN_MOBS) {
        return;
    }
    let peaceful = world.difficulty() == Difficulty::Peaceful;
    let mut random = rand::rng();
    for (mob, appears) in mobs.filter(|(m, _)| !(peaceful && m.monster())) {
        for near in &players {
            if random.random::<f64>() * appears.every < 1.0 {
                attempt(world, mob, appears, *near, &players, &mut random);
            }
        }
    }
}

/// One try for one player: a group of them, if there's room for more and a place is found. How many.
fn attempt(world: &Arc<World>, mob: &MobDef, appears: &Appears, near: DVec3, players: &[DVec3], random: &mut impl rand::Rng) -> usize {
    let around = WorldAabb::new(near.x - COUNTED, near.y - COUNTED, near.z - COUNTED, near.x + COUNTED, near.y + COUNTED, near.z + COUNTED);
    let there = world.get_entities_in_aabb_matching(&around, |e| std::ptr::eq(e.entity_type(), mob.entity_type)).len();
    let room = appears.up_to.saturating_sub(there);
    if room == 0 {
        return 0;
    }
    let good = |pos: BlockPos| {
        let at = DVec3::new(f64::from(pos.x()) + 0.5, f64::from(pos.y()), f64::from(pos.z()) + 0.5);
        at.distance(near) <= FARTHEST
            && players.iter().all(|p| at.distance(*p) >= NEAREST)
            && ticks(world, pos)
            && world.is_block_within_world_border(pos)
            && fits(world.as_ref(), mob.entity_type, pos)
            && (!mob.monster() || dark_enough(world, pos))
    };
    let first = (0..PLACES).find_map(|_| {
        let (angle, away) = (random.random::<f64>() * std::f64::consts::TAU, random.random_range(0.0..FARTHEST));
        // As the straight line counts, one right below the player may do.
        let (x, z) = ((near.x + angle.cos() * away).floor() as i32, (near.z + angle.sin() * away).floor() as i32);
        let top = world.as_ref().height_at(HeightmapType::MotionBlockingNoLeaves, x, z)?;
        // A creature stands under the open sky; where there's none (the Nether), anywhere.
        let pos = if mob.monster() || world.dimension_type.has_ceiling {
            let low = (near.y - FARTHEST).max(f64::from(world.min_y())) as i32;
            let high = (near.y + FARTHEST).min(f64::from(top)) as i32;
            ground(world.as_ref(), x, random.random_range(low..=high.max(low)), z, DOWN)?
        } else {
            BlockPos::new(x, top, z)
        };
        let here = world.biome_at(pos)?.try_id()?;
        (appears.biomes.contains(&here) && good(pos)).then_some(pos)
    });
    let Some(first) = first else { return 0 };
    let wanted = (random.random_range(appears.group.0..=appears.group.1) as usize).min(room);
    let mut made = usize::from(make(world, mob, first));
    for _ in 1..wanted {
        let next = (0..PLACES).find_map(|_| {
            let mut off = || random.random_range(-APART..=APART);
            beside(world.as_ref(), first, off(), off()).filter(|pos| good(*pos))
        });
        made += usize::from(next.is_some_and(|pos| make(world, mob, pos)));
    }
    made
}

/// Only where the world runs. (Test worlds' chunks have no tickets.)
fn ticks(world: &World, pos: BlockPos) -> bool {
    if cfg!(test) { world.is_full_chunk_loaded_at(pos) } else { world.is_entity_ticking_chunk_loaded(pos) }
}

fn make(world: &Arc<World>, mob: &MobDef, pos: BlockPos) -> bool {
    let request = EntitySpawnRequest {
        entity_type: mob.entity_type,
        placement: EntitySpawnPlacement::Block { pos, try_move_down: false, moved_up: false },
        reason: EntitySpawnReason::Natural,
        finalize_spawn: true,
        play_ambient_sound: false,
        item_stack: None,
        user_is_operator: false,
    };
    super::happenings::by_nature(|| spawn_entity(world, request)).is_ok()
}

// ---- With new land ----

/// Hook (`after` the call of `spawn_original_mobs`): a new chunk has its vanilla animals; now the mods' mobs, with random numbers of
/// their own.
pub(crate) fn new_chunk(region: &&mut WorldGenRegion<'_>, _world: &&Arc<World>, seed: &i64, biome_zoom_seed: &i64, _done: &mut ()) {
    // SteelMC's own tests of vanilla's world compare its animals too.
    if super::features::only_vanilla() {
        return;
    }
    for (mob, appears) in all().filter(|(_, a)| a.new_chunks > 0.0) {
        fill(region, mob, appears, *seed, *biome_zoom_seed);
    }
}

/// The groups of one kind in one new chunk: the same ones for the same seed, whatever other mods there are.
fn fill(region: &WorldGenRegion<'_>, mob: &MobDef, appears: &Appears, seed: i64, biome_zoom_seed: i64) {
    let chunk = region.center();
    let (x0, z0) = (chunk.0.x * 16, chunk.0.y * 16);
    let own = mob.id.to_string().bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    let mut random = LegacyRandom::for_chunk_generation(seed ^ own.cast_signed(), x0, z0);
    let sure = appears.new_chunks.floor();
    let groups = sure as u32 + u32::from(f64::from(random.next_f32()) < appears.new_chunks - sure);
    for _ in 0..groups {
        let (x, z) = (x0 + random.next_i32_bounded(16), z0 + random.next_i32_bounded(16));
        let top = region.height_at(HeightmapType::MotionBlockingNoLeaves, x, z);
        let first = if region.weak_world().upgrade().is_some_and(|w| w.dimension_type.has_ceiling) {
            let low = region.min_y() + 1;
            ground(region, x, low + random.next_i32_bounded((top - low).max(1)), z, DOWN)
        } else {
            Some(BlockPos::new(x, top, z))
        };
        let Some(first) = first else { continue };
        let biome = fuzzed_biome_at_block(biome_zoom_seed, first, |quart| region.noise_biome_id(quart.x, quart.y, quart.z));
        if !appears.biomes.contains(&usize::from(biome)) || !fits(region, mob.entity_type, first) {
            continue;
        }
        let (least, most) = (appears.group.0.cast_signed(), appears.group.1.cast_signed());
        put(region, mob, first, &mut random);
        for _ in 1..least + random.next_i32_bounded(most - least + 1) {
            let next = (0..PLACES).find_map(|_| {
                let mut off = || random.next_i32_bounded(2 * APART + 1) - APART;
                let (dx, dz) = (off(), off());
                // Its body may reach over the edge, its place not.
                let inside = |v: i32, from: i32| (from..from + 16).contains(&v);
                if !inside(first.x() + dx, x0) || !inside(first.z() + dz, z0) {
                    return None;
                }
                beside(region, first, dx, dz).filter(|pos| fits(region, mob.entity_type, *pos))
            });
            if let Some(pos) = next {
                put(region, mob, pos, &mut random);
            }
        }
    }
}

fn put(region: &WorldGenRegion<'_>, mob: &MobDef, pos: BlockPos, random: &mut LegacyRandom) {
    let at = DVec3::new(f64::from(pos.x()) + 0.5, f64::from(pos.y()), f64::from(pos.z()) + 0.5);
    if let Some(entity) = ENTITIES.create(mob.entity_type, at, region.weak_world()) {
        entity.snap_to(at, random.next_f32() * 360.0, 0.0);
        entity.base().set_old_rotation_to_current();
        let _ = region.add_fresh_entity(entity);
    }
}

#[cfg(test)]
mod tests {
    use steel_registry::vanilla_blocks;
    use steel_utils::ChunkPos;
    use steel_utils::types::UpdateFlags;

    use super::*;
    use crate::bootstrap::init_globals;
    use crate::entity::SharedEntity;
    use crate::test_support::{fresh_test_world, insert_ready_full_chunk};

    fn mob_def(name: &str) -> &'static MobDef {
        crate::mods::weld_api::registered().unwrap().mobs.iter().find(|m| m.id.to_string() == name).unwrap()
    }

    fn appears(world: &World, up_to: usize, group: (u32, u32)) -> Appears {
        // The one biome the test's chunks have.
        let here = world.biome_at(BlockPos::new(48, 70, 8)).and_then(|b| b.try_id()).expect("the chunks are there");
        Appears { biomes: [here].into(), up_to, every: 1.0, group, new_chunks: 0.0 }
    }

    /// A field from x 0 to 111, seven chunks long and three wide, with grass at 64.
    fn field(world: &Arc<World>) {
        for x in 0..7 {
            for z in -1..2 {
                insert_ready_full_chunk(world, ChunkPos::new(x, z));
            }
        }
        for x in 0..112 {
            for z in 0..16 {
                world.set_block(BlockPos::new(x, 64, z), vanilla_blocks::GRASS_BLOCK.default_state(), UpdateFlags::UPDATE_NONE);
            }
        }
    }

    fn of(world: &World, mob: &MobDef) -> Vec<SharedEntity> {
        let everywhere = WorldAabb::new(-200.0, -64.0, -200.0, 300.0, 300.0, 200.0);
        world.get_entities_in_aabb_matching(&everywhere, |e| std::ptr::eq(e.entity_type(), mob.entity_type))
    }

    /// Never more than `up_to`, on the grass, neither beside a player nor far away, and in its biomes only.
    #[test]
    fn creatures_appear_up_to_their_number() {
        init_globals();
        let fixture = fresh_test_world("mods_spawning");
        let world = &fixture.world;
        field(world);
        let mob = mob_def("weld_api:test_golem");
        let near = DVec3::new(8.5, 65.0, 8.5);
        let mut random = rand::rng();
        let mut elsewhere = appears(world, 5, (2, 3));
        elsewhere.biomes = [usize::MAX].into();
        let made: usize = (0..100).map(|_| attempt(world, mob, &elsewhere, near, &[near], &mut random)).sum();
        assert_eq!(made, 0, "another biome");
        let some = appears(world, 5, (2, 3));
        let made: usize = (0..1000).map(|_| attempt(world, mob, &some, near, &[near], &mut random)).sum();
        assert_eq!((made, of(world, mob).len()), (5, 5));
        for golem in of(world, mob) {
            let (at, away) = (golem.position(), golem.position().distance(near));
            assert!((at.y - 65.0).abs() < 1e-9 && (NEAREST..=FARTHEST).contains(&away), "{at:?}, {away} away");
        }
        // Players every 20 blocks leave no place that's far enough from all.
        let crowd: Vec<DVec3> = (0..6).map(|i| DVec3::new(f64::from(i) * 20.0 + 8.0, 65.0, 8.0)).collect();
        let more = appears(world, 50, (1, 1));
        assert_eq!((0..100).map(|_| attempt(world, mob, &more, near, &crowd, &mut random)).sum::<usize>(), 0);
    }

    /// The budget (step9i.md): 1 ms in a tick with a try, 20 µs on average with 10 players and 20 kinds. Run by name.
    #[test]
    #[ignore = "measures; run by name"]
    fn spawning_timing() {
        init_globals();
        let fixture = fresh_test_world("mods_spawning_timing");
        let world = &fixture.world;
        field(world);
        let mob = mob_def("weld_api:test_golem");
        let near = DVec3::new(8.5, 65.0, 8.5);
        let mut random = rand::rng();
        for (what, up_to) in [("places are found", 100_000), ("there are enough", 1), ("no place fits", 100_000)] {
            let mut some = appears(world, up_to, (1, 1));
            if what == "no place fits" {
                some.biomes.clear();
            }
            let start = std::time::Instant::now();
            for _ in 0..300 {
                attempt(world, mob, &some, near, &[near], &mut random);
            }
            println!("a try, when {what}: {:.1} µs", start.elapsed().as_secs_f64() * 1e6 / 300.0);
        }
    }

    /// Room for its size, ground under it, nothing wet.
    #[test]
    fn a_place_must_fit() {
        init_globals();
        let fixture = fresh_test_world("mods_spawning_fits");
        let world = &fixture.world;
        insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let set = |x, y, z, block: &'static steel_registry::blocks::Block| {
            world.set_block(BlockPos::new(x, y, z), block.default_state(), UpdateFlags::UPDATE_NONE);
        };
        for x in 0..16 {
            for z in 0..16 {
                set(x, 64, z, &vanilla_blocks::STONE);
            }
        }
        let golem = mob_def("weld_api:test_golem").entity_type;
        let fits = |x, y, z| fits(world.as_ref(), golem, BlockPos::new(x, y, z));
        assert!(fits(8, 65, 8) && !fits(8, 66, 8) && !fits(8, 64, 8));
        set(8, 67, 8, &vanilla_blocks::STONE);
        assert!(!fits(8, 65, 8), "it's 2.7 high");
        set(4, 65, 5, &vanilla_blocks::STONE);
        assert!(!fits(4, 65, 4), "and 1.4 wide");
        set(12, 65, 12, &vanilla_blocks::WATER);
        assert!(!fits(12, 65, 12) && !fits(12, 65, 11), "wet");
        assert_eq!(ground(world.as_ref(), 2, 80, 2, DOWN), Some(BlockPos::new(2, 65, 2)));
        assert_eq!(ground(world.as_ref(), 2, 120, 2, DOWN), None);
        assert_eq!(beside(world.as_ref(), BlockPos::new(3, 65, 5), 1, 0), Some(BlockPos::new(4, 66, 5)), "up a step");
    }

    #[test]
    fn mistakes_are_told_together() {
        let bad = Spawn::in_biomes("minecraft:desert").up_to(0).every(0).group(3..=1).in_new_chunks(-1.0);
        let errors = check(&bad, true);
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert!(check(&Spawn::in_biomes("minecraft:desert").up_to(2).group(1..=3).in_new_chunks(2.0), false).is_empty());

        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.owner = "weld_api";
        reg.mob("lost").spawn(Spawn::in_biomes("minecraft:dessert").and_in("#minecraft:is_nowhere").and_in("minecraft:plains")).register();
        look_up(&mut reg);
        assert_eq!(reg.errors.len(), 2, "{:?}", reg.errors);
        assert!(reg.errors[0].contains("desert") && reg.errors[1].contains("biome tag"), "{:?}", reg.errors);
        let appears = &reg.out.mobs[0].appears.get().unwrap()[0];
        assert_eq!((appears.biomes.len(), appears.up_to, appears.every), (1, 4, 2400.0));
    }
}
