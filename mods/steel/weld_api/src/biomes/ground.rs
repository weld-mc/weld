//! What a mod's biome is made of (step9j.md, "Our own ground"): `.replaces("minecraft:stone", "ruby_stone")`,
//! `.ground("ruby_moss", "minecraft:dirt", 3)`, `.sea_floor("minecraft:gravel", "minecraft:stone", 2)`.
//!
//! After SteelMC has laid the ground of the copied biome and before caves are cut, the blocks of a chunk that are in such a biome are gone
//! through again. Which biome a block is in is asked as SteelMC does: borders are uneven, and one is up to two blocks into the next chunk.

use std::cell::Cell;
use std::sync::LazyLock;

use glam::IVec3;
use steel_registry::blocks::BlockRef;
use steel_utils::{BlockPos, BlockStateId};
use steel_worldgen::density::DimensionNoises;
use steel_worldgen::noise::Beardifier;

use crate::worldgen::generator::vanilla::{VanillaGenerator, fuzzed_biome_at_block};
use crate::worldgen::generator::{ChunkGenerator, GenerationChunk, TerrainPhase};

use super::*;

/// Blocks a mod's own ground can't take the place of.
const STAYS: [&str; 3] = ["bedrock", "barrier", "end_portal_frame"];
/// What SteelMC and vanilla ask of stone before anything grows in it.
const STONES: [(&str, &str); 4] = [
    ("stone_ore_replaceables", "no ores that grow in stone"),
    ("deepslate_ore_replaceables", "no ores that grow in deepslate"),
    ("base_stone_overworld", "no dripstone, geodes or cave plants"),
    ("base_stone_nether", "no Nether ores or fire"),
];

/// One layer of ground: a block of `top`, and `deep` of `under` below it.
#[derive(Debug, Clone, Copy)]
struct Layer {
    top: BlockStateId,
    under: BlockStateId,
    deep: u32,
}

/// What a biome is made of.
#[derive(Debug)]
pub struct Ground {
    /// By a block state's number, the one in its place.
    replaces: Option<Box<[Option<BlockStateId>]>>,
    ground: Option<Layer>,
    sea_floor: Option<Layer>,
    /// A cave biome has its ground on every floor, another only below the sky.
    every_floor: bool,
}

/// A biome's blocks, looked up once the tags are known. Mistakes are named.
pub(super) fn made_of(reg: &mut Registrar<'_>, whose: &str, owner: &str, spec: &BiomeSpec) -> Option<Ground> {
    if spec.replaces.is_empty() && spec.ground.is_none() && spec.sea_floor.is_none() {
        return None;
    }
    let blocks = &reg.registry.blocks;
    let stands = |b: BlockRef| !b.config.is_air && !b.config.liquid && b.config.has_collision;
    let near = |name: &str| did_you_mean(name, blocks.iter().map(|(_, b)| &b.key));
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut block = |what: &str, name: &str| -> Option<BlockRef> {
        let Some(found) = full(owner, name).and_then(|k| blocks.by_key(&k)) else {
            errors.push(format!("{whose}: {what}: there's no block \"{name}\"{}", near(name)));
            return None;
        };
        // The heights are known already, and what lies on it would fall.
        if !stands(found) {
            errors.push(format!("{whose}: {what}: \"{name}\" isn't something to stand on"));
            return None;
        }
        Some(found)
    };
    let mut layer = |what: &str, asked: &Option<(String, String, u32)>| {
        let (top, under, deep) = asked.as_ref()?;
        let (top, under) = (block(what, top), block(what, under));
        Some(Layer { top: blocks.get_default_state_id(top?), under: blocks.get_default_state_id(under?), deep: *deep })
    };
    let (ground, sea_floor) = (layer("ground", &spec.ground), layer("sea_floor", &spec.sea_floor));
    let targets: Vec<Option<BlockRef>> = spec.replaces.iter().map(|(_, with)| block("replaces", with)).collect();
    let mut replaces: Option<Box<[Option<BlockStateId>]>> = None;
    for ((what, with), target) in spec.replaces.iter().zip(targets) {
        let Some(target) = target else { continue };
        let from: Vec<BlockRef> = match what.strip_prefix('#') {
            Some(tag) => {
                let Some(all) = tag.parse::<Identifier>().ok().and_then(|t| blocks.get_tag(&t)) else {
                    errors.push(format!("{whose}: replaces: there's no block tag \"{what}\""));
                    continue;
                };
                all.iter().copied().filter(|b| stands(b)).collect()
            }
            None => match full("minecraft", what).and_then(|k| blocks.by_key(&k)) {
                Some(b) if stands(b) => vec![b],
                Some(_) => {
                    errors.push(format!("{whose}: replaces: \"{what}\" isn't something to stand on; air, water and lava stay"));
                    continue;
                }
                None => {
                    errors.push(format!("{whose}: replaces: there's no block \"{what}\"{}", near(what)));
                    continue;
                }
            },
        };
        for (tag, lost) in STONES {
            let tag = Identifier::vanilla_static(tag);
            if from.iter().any(|b| blocks.is_in_tag(b, &tag)) && !blocks.is_in_tag(target, &tag) {
                warnings.push(format!("{whose}: \"{with}\" isn't in the block tag #{tag}, so where it takes the place of \"{what}\" there are {lost}"));
            }
        }
        let map = replaces.get_or_insert_with(|| vec![None; blocks.iter().map(|(_, b)| usize::from(b.state_count())).sum()].into_boxed_slice());
        let to = blocks.get_default_state_id(target);
        for b in from.into_iter().filter(|b| !stays(b) && !std::ptr::eq(*b, target)) {
            let first = usize::from(blocks.get_base_state_id(b).0);
            for slot in &mut map[first..first + usize::from(b.state_count())] {
                // The first that fits counts, as for an ore.
                slot.get_or_insert(to);
            }
        }
    }
    reg.errors.append(&mut errors);
    for w in warnings {
        log::warn!("[Weld API] {w}");
    }
    Some(Ground { replaces, ground, sea_floor, every_floor: spec.in_caves.is_some() || !spec.in_caves_of.is_empty() })
}

/// What a whole dimension's ground is made of.
pub(crate) fn everywhere(reg: &mut Registrar<'_>, whose: &str, owner: &str, replaces: &[(String, String)]) -> Option<Ground> {
    made_of(reg, whose, owner, &BiomeSpec { replaces: replaces.to_vec(), ..BiomeSpec::default() })
}

fn stays(block: BlockRef) -> bool {
    block.key.namespace == Identifier::VANILLA_NAMESPACE && STAYS.contains(&&*block.key.path)
}

impl Ground {
    /// One column from the bottom up; `ours` says which of its blocks are in this biome. What changed goes to `writes`.
    fn lay(&self, column: &mut [BlockStateId], ours: impl Fn(usize) -> bool, writes: &mut Vec<(usize, BlockStateId)>) {
        if let Some(map) = &self.replaces {
            for (y, state) in column.iter_mut().enumerate() {
                if let Some(to) = map.get(usize::from(state.0)).copied().flatten().filter(|_| ours(y)) {
                    *state = to;
                    writes.push((y, to));
                }
            }
        }
        if self.ground.is_none() && self.sea_floor.is_none() {
            return;
        }
        let kinds = &**KINDS;
        let kind = |state: BlockStateId| kinds.get(usize::from(state.0)).copied().unwrap_or(Kind::Solid);
        // From the top: what's above the block being looked at.
        let mut above = Above::Air;
        let mut y = column.len();
        while y > 0 {
            y -= 1;
            match kind(column[y]) {
                Kind::Air => {
                    above = Above::Air;
                    continue;
                }
                Kind::Water => {
                    above = Above::Water;
                    continue;
                }
                Kind::Liquid => {
                    above = Above::Other;
                    continue;
                }
                Kind::Solid | Kind::Stays => {}
            }
            let layer = match above {
                Above::Air => self.ground,
                Above::Water => self.sea_floor,
                Above::Other => None,
            };
            if let Some(layer) = layer.filter(|_| ours(y)) {
                for (depth, at) in (0..=y).rev().take(layer.deep as usize + 1).enumerate() {
                    let old = column[at];
                    if kind(old) != Kind::Solid {
                        break;
                    }
                    let to = if depth == 0 { layer.top } else { layer.under };
                    if old != to {
                        column[at] = to;
                        writes.push((at, to));
                    }
                }
            }
            above = Above::Other;
            if !self.every_floor {
                break;
            }
        }
    }
}

/// What laying ground asks of a block, for every state: a look-up for each block of a column would cost most of the time.
static KINDS: LazyLock<Box<[Kind]>> = LazyLock::new(|| {
    let kind = |(_, block): (usize, BlockRef)| {
        let kind = match &*block.key.path {
            _ if block.config.is_air => Kind::Air,
            "water" if block.config.liquid => Kind::Water,
            _ if block.config.liquid => Kind::Liquid,
            _ if stays(block) => Kind::Stays,
            _ => Kind::Solid,
        };
        std::iter::repeat_n(kind, block.state_count().into())
    };
    REGISTRY.blocks.iter().flat_map(kind).collect()
});

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Air,
    Water,
    /// Lava, or a mod's.
    Liquid,
    /// Bedrock and the like.
    Stays,
    Solid,
}

#[derive(Clone, Copy)]
enum Above {
    Air,
    Water,
    Other,
}

thread_local! {
    /// How the borders of the world being made lie, from `build_surface` to `lay`.
    static BORDERS: Cell<Option<i64>> = const { Cell::new(None) };
}

/// Hook (`head` on SteelMC's generator's `build_surface`): only that one has biomes, and only it knows how its borders lie.
pub(crate) fn borders<N: DimensionNoises, C, B: ?Sized>(generator: &VanillaGenerator<N>, _: &mut C, _: &mut &B) -> Option<()> {
    BORDERS.set(biomes().filter(|b| b.any_ground).map(|_| generator.biome_zoom_seed));
    None
}

/// Hook (`after` that call in `build_terrain`, before the caves).
pub(crate) fn lay<G: ChunkGenerator + ?Sized>(_: &G, chunk: &GenerationChunk<'_, TerrainPhase>, _: &Option<&Beardifier>, near: &&dyn Fn(IVec3) -> u16, _: &mut ()) {
    let Some(borders) = BORDERS.take() else { return };
    let Some(biomes) = biomes().filter(|b| b.any_ground) else { return };
    if super::super::features::only_vanilla() {
        return;
    }
    let pos = chunk.pos();
    lay_chunk(biomes, super::super::dimensions::ground_of(borders), borders, *chunk, (pos.0.x, pos.0.y), *near);
}

/// Four blocks on a side, and one more all around: the biomes a block near a border may be in.
const WIDE: usize = 6;

/// `everywhere`: a dimension's own ground, before that of its biomes.
fn lay_chunk(biomes: &Biomes, everywhere: Option<&Ground>, borders: i64, chunk: GenerationChunk<'_, TerrainPhase>, (cx, cz): (i32, i32), near: &dyn Fn(IVec3) -> u16) {
    let vanilla = biomes.lands.len();
    let ground_of = |id: u16| if usize::from(id) < vanilla { None } else { biomes.one(usize::from(id)).and_then(|m| m.ground.as_ref()) };
    let own = chunk.read_all_biomes();
    let tall = own.len() / 16;
    let (left, front, bottom) = (cx * 4, cz * 4, chunk.min_y() >> 2);
    let mut all = vec![0_u16; WIDE * WIDE * tall];
    let mut last = None;
    let mut any = false;
    for y in 0..tall {
        for z in 0..WIDE {
            for x in 0..WIDE {
                let inside = (1..=4).contains(&x) && (1..=4).contains(&z);
                let id = if inside {
                    own[y * 16 + (z - 1) * 4 + x - 1]
                } else {
                    near(IVec3::new(left + x as i32 - 1, bottom + y as i32, front + z as i32 - 1))
                };
                all[(y * WIDE + z) * WIDE + x] = id;
                if last != Some(id) {
                    last = Some(id);
                    any |= ground_of(id).is_some();
                }
            }
        }
    }
    if !any && everywhere.is_none() {
        return;
    }
    let at = |x: i32, y: i32, z: i32| {
        let y = (y - bottom).clamp(0, tall as i32 - 1) as usize;
        all[(y * WIDE + (z - front + 1) as usize) * WIDE + (x - left + 1) as usize]
    };
    let mut scratch = vec![BlockStateId::default(); tall * 4];
    let mut writes = Vec::new();
    // Each block's biome in this column, asked four at a time where all around is one.
    let mut all_ids = vec![0_u16; tall * 4];
    let mut here_too: Vec<&Made> = Vec::new();
    for z in 0..16_i32 {
        for x in 0..16_i32 {
            let (wx, wz) = (cx * 16 + x, cz * 16 + z);
            let (px, pz) = ((wx - 2) >> 2, (wz - 2) >> 2);
            // Above the ground there's nothing to lay.
            let high = (chunk.world_surface_height_at(x as usize, z as usize) - chunk.min_y()).clamp(0, tall as i32 * 4) as usize;
            let ids = &mut all_ids[..high];
            here_too.clear();
            let mut last = None;
            let mut here: Option<u16> = None;
            let mut below = [0_u16; 4];
            for (y, id) in ids.iter_mut().enumerate() {
                let wy = chunk.min_y() + y as i32;
                let py = (wy - 2) >> 2;
                if y == 0 || (wy - 2) & 3 == 0 {
                    let four = |y: i32| [at(px, y, pz), at(px + 1, y, pz), at(px, y, pz + 1), at(px + 1, y, pz + 1)];
                    if y == 0 {
                        below = four(py);
                    }
                    let above = four(py + 1);
                    here = below.iter().chain(&above).all(|b| *b == below[0]).then_some(below[0]);
                    below = above;
                }
                *id = here.unwrap_or_else(|| fuzzed_biome_at_block(borders, BlockPos::new(wx, wy, wz), |q| at(q.x, q.y, q.z)));
                if last != Some(*id) {
                    last = Some(*id);
                    if let Some(made) = Some(usize::from(*id)).filter(|id| *id >= vanilla).and_then(|id| biomes.one(id))
                        && !here_too.iter().any(|m| m.id == made.id)
                    {
                        here_too.push(made);
                    }
                }
            }
            if here_too.is_empty() && everywhere.is_none() {
                continue;
            }
            let column = &mut *chunk.read_column_prefix_into(x as usize, z as usize, high.div_ceil(16), &mut scratch);
            let column = &mut column[..high];
            writes.clear();
            if let Some(ground) = everywhere {
                ground.lay(column, |_| true, &mut writes);
            }
            for made in &here_too {
                if let Some(ground) = &made.ground {
                    ground.lay(column, |y| usize::from(ids[y]) == made.id, &mut writes);
                }
            }
            if !writes.is_empty() {
                // A block laid twice is written once, as it ended.
                writes.sort_by_key(|(y, _)| *y);
                writes.dedup_by_key(|(y, _)| *y);
                for (y, state) in &mut writes {
                    *state = column[*y];
                }
                chunk.write_column(x as usize, z as usize, &writes);
            }
        }
    }
}

#[cfg(test)]
mod tests;
