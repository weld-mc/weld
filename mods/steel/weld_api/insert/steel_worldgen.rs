//! Weld's module in steel-worldgen (inserted by the `weld_api` mod): mods' structures (step9h.md, 9h-3) and where mods'
//! biomes are (step9j.md).
//!
//! Pools, templates and structure sets aren't registries: each world's generator asks two functions for vanilla's. Hooks
//! here give it the mods' too. `weld_api` lays them ready, as this crate can't see it.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Mutex, PoisonError, RwLock};
use std::thread::LocalKey;

use rustc_hash::FxHashSet;
use steel_registry::RegistryEntry as _;
use steel_registry::biome::BiomeRef;
use steel_registry::template_pool::{TemplateData, TemplatePoolData};
use steel_utils::Identifier;
use steel_utils::random::legacy_random::LegacyRandom;

use crate::biomes::{BiomeSourceKind, ChunkBiomeSampler};
use crate::multi_noise::get_overworld_biome_cached;
use crate::structure::generator::StructureGeneratorAssets;
use crate::structure::placement::{StructureSet, convert_structure_set};

/// What mods add and change.
#[derive(Debug, Default)]
pub struct Structures {
    /// New pools, and vanilla's as mods changed them.
    pub pools: Vec<TemplatePoolData>,
    /// Their structure files' sizes and jigsaw blocks.
    pub templates: Vec<(Identifier, TemplateData)>,
    /// All sets, vanilla's first, where a mod changed any.
    pub sets: Option<Vec<(Identifier, StructureSet)>>,
}

static MODS: RwLock<Option<&'static Structures>> = RwLock::new(None);

/// Only vanilla's: for SteelMC's tests that compare with a vanilla server.
static ONLY_VANILLA: AtomicBool = AtomicBool::new(false);

/// Lays the mods' structures ready, for every world made from then on. Called when the mods are registered.
pub fn set(structures: Structures) {
    *MODS.write().unwrap_or_else(PoisonError::into_inner) = Some(Box::leak(Box::new(structures)));
}

/// What was set, unless a test wants vanilla's only.
pub fn get() -> Option<&'static Structures> {
    if ONLY_VANILLA.load(Ordering::Relaxed) { None } else { *MODS.read().unwrap_or_else(PoisonError::into_inner) }
}

/// For tests that compare with a vanilla server, from now on.
pub fn only_vanilla(yes: bool) {
    ONLY_VANILLA.store(yes, Ordering::Relaxed);
}

/// Vanilla's sets, whatever mods changed.
pub fn vanilla_sets() -> Vec<(Identifier, StructureSet)> {
    steel_registry::vanilla_structure_sets::vanilla_structure_sets().into_iter().map(convert_structure_set).collect()
}

/// The names of an asset bundle's pools and templates, for tests.
pub fn names(assets: &StructureGeneratorAssets) -> (Vec<Identifier>, Vec<Identifier>) {
    (assets.template_pools.keys().cloned().collect(), assets.templates.keys().cloned().collect())
}

/// Hook (`tail` on `StructureGeneratorAssets::vanilla`).
pub fn more_assets(assets: &mut StructureGeneratorAssets) {
    let Some(mods) = get() else { return };
    assets.template_pools.extend(mods.pools.iter().map(|p| (p.key.clone(), p.clone())));
    assets.templates.extend(mods.templates.iter().cloned());
}

/// Hook (`tail` on `load_vanilla_structure_sets`).
pub fn more_sets(sets: &mut Vec<(Identifier, StructureSet)>) {
    if NO_SETS.get() {
        sets.clear();
        return;
    }
    if let Some(all) = get().and_then(|m| m.sets.as_ref()) {
        sets.clone_from(all);
    }
}

// ---- Mods' biomes ----

/// A shape of land SteelMC makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Land {
    /// The overworld's.
    Overworld,
    /// The Nether's.
    Nether,
    /// The End's.
    End,
}

/// A mod's biome in one land.
#[derive(Debug)]
pub struct Place {
    /// The biome.
    pub biome: BiomeRef,
    /// From its oldest name, so a renamed one stays where it was.
    pub name: u64,
    /// How wide a patch is, in blocks.
    pub size: u32,
    /// By a vanilla biome's number, the share of it that is this one.
    pub instead: Vec<f32>,
    /// The share of the land under which it is in the caves.
    pub caves: f32,
}

/// The biomes a mod's dimension has, by weight.
#[derive(Debug)]
pub struct Mixed {
    /// Each biome, and where its part of 0 to 1 ends.
    pub biomes: Vec<(BiomeRef, f32)>,
    /// From the dimension's name.
    pub name: u64,
    /// How wide a patch is, in blocks.
    pub size: u32,
    /// By a vanilla biome's number: there they are.
    pub instead: Vec<bool>,
}

/// A land's biomes of mods, in the order of their names: the first that wants a place has it.
#[derive(Debug, Default)]
pub struct Row {
    places: Vec<Place>,
    /// By a vanilla biome's number: some place is instead of it.
    wanted: Vec<bool>,
    caves: bool,
    /// Vanilla's cave biomes, by number: those stay.
    in_caves: Vec<bool>,
    /// A dimension's own.
    mixed: Option<Mixed>,
}

impl Row {
    /// From its places; `in_caves` marks vanilla's cave biomes, by number.
    #[must_use]
    pub fn new(mut places: Vec<Place>, in_caves: Vec<bool>) -> Self {
        places.sort_by_cached_key(|p| p.biome.key.to_string());
        let most = places.iter().map(|p| p.instead.len()).max().unwrap_or(0);
        let wanted = (0..most).map(|id| places.iter().any(|p| p.instead.get(id).is_some_and(|s| *s > 0.0))).collect();
        let caves = places.iter().any(|p| p.caves > 0.0);
        Self { places, wanted, caves, in_caves, mixed: None }
    }

    /// A dimension's: its own biomes, and what is in its caves.
    #[must_use]
    pub fn mixed(mixed: Option<Mixed>, places: Vec<Place>, in_caves: Vec<bool>) -> Self {
        Self { mixed, ..Self::new(places, in_caves) }
    }

    /// Whether it changes nothing.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.places.is_empty() && self.mixed.is_none()
    }

    /// Its biomes.
    pub fn biomes(&self) -> impl Iterator<Item = BiomeRef> + '_ {
        self.places.iter().map(|p| p.biome).chain(self.mixed.iter().flat_map(|m| m.biomes.iter().map(|(b, _)| *b)))
    }

    /// The biome at a place (in quarters of a chunk's side) where SteelMC chose `theirs`; `deep`: under the ground.
    #[must_use]
    pub fn choose(&self, seed: u64, theirs: BiomeRef, x: i32, z: i32, deep: bool) -> BiomeRef {
        let Some(id) = theirs.try_id() else { return theirs };
        let mixed = self.mixed.as_ref().filter(|m| m.instead.get(id).copied().unwrap_or(false));
        let wanted = self.wanted.get(id).copied().unwrap_or(false);
        let caves = deep && self.caves && !self.in_caves.get(id).copied().unwrap_or(false);
        if !wanted && !caves && mixed.is_none() {
            return theirs;
        }
        COLUMNS.with_borrow_mut(|columns| {
            let Some(column) = columns.get_mut(((x & 3) | ((z & 3) << 2)) as usize) else { return theirs };
            let at = (std::ptr::from_ref(self).addr(), seed, x, z);
            if column.at != at {
                column.numbers.clear();
                column.numbers.extend(self.places.iter().map(|p| patch(seed, p.name, p.size, x, z)));
                column.mixed = self.mixed.as_ref().map_or(0.0, |m| patch(seed, m.name, m.size, x, z));
                column.at = at;
            }
            let first = |share: &dyn Fn(&Place) -> f32| self.places.iter().zip(&column.numbers).find(|(p, n)| **n < share(p)).map(|(p, _)| p.biome);
            let ours = if caves { first(&|p| p.caves) } else { None };
            let ours = ours.or_else(|| if wanted { first(&|p| p.instead.get(id).copied().unwrap_or(0.0)) } else { None });
            // The last one's part ends at 1, but for rounding.
            let its = || mixed.and_then(|m| m.biomes.iter().find(|(_, end)| column.mixed < *end).or(m.biomes.last())).map(|(b, _)| *b);
            ours.or_else(its).unwrap_or(theirs)
        })
    }
}

/// The patches' numbers in one column of a chunk, kept while the next heights are asked for.
struct Column {
    at: (usize, u64, i32, i32),
    numbers: Vec<f32>,
    mixed: f32,
}

thread_local! {
    static COLUMNS: RefCell<[Column; 16]> = const { RefCell::new([const { Column { at: (0, 0, 0, 0), numbers: Vec::new(), mixed: 0.0 } }; 16]) };
    /// While a stronghold's place is looked for: SteelMC's own choice.
    static THEIRS: Cell<bool> = const { Cell::new(false) };
    /// While the generator of a dimension without structures is made.
    static NO_SETS: Cell<bool> = const { Cell::new(false) };
}

/// Well mixed bits (splitmix64).
#[must_use]
pub const fn mix(mut v: u64) -> u64 {
    v = v.wrapping_add(0x9e37_79b9_7f4a_7c15);
    v = (v ^ (v >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    v ^ (v >> 31)
}

const fn at(salt: u64, x: i64, z: i64) -> u64 {
    mix(mix(salt ^ x.cast_unsigned()).wrapping_add(z.cast_unsigned()))
}

/// 0 to 1.
fn unit(bits: u64) -> f64 {
    (bits >> 11) as f64 / (1_u64 << 53) as f64
}

/// Smooth noise, -1 to 1, with hills about `scale` apart.
fn wave(salt: u64, x: f64, z: f64, scale: f64) -> f64 {
    let (x, z) = (x / scale, z / scale);
    let (x0, z0) = (x.floor(), z.floor());
    let smooth = |t: f64| t * t * (3.0 - 2.0 * t);
    let (tx, tz) = (smooth(x - x0), smooth(z - z0));
    let corner = |dx: i64, dz: i64| unit(at(salt, x0 as i64 + dx, z0 as i64 + dz));
    let near = corner(0, 0) * (1.0 - tx) + corner(1, 0) * tx;
    let far = corner(0, 1) * (1.0 - tx) + corner(1, 1) * tx;
    (near * (1.0 - tz) + far * tz) * 2.0 - 1.0
}

/// The number, 0 to 1, of the patch a place is in: patches are the land nearest to points about `size` blocks apart, with
/// uneven borders.
fn patch(seed: u64, name: u64, size: u32, x: i32, z: i32) -> f32 {
    let salt = mix(seed ^ name);
    let size = f64::from(size.max(1));
    let (bx, bz) = (f64::from(x) * 4.0 + 2.0, f64::from(z) * 4.0 + 2.0);
    let beside = |salt: u64| wave(salt, bx, bz, size * 0.25) * size * 0.12 + wave(salt ^ 1, bx, bz, size * 0.06) * size * 0.03;
    let (px, pz) = ((bx + beside(salt ^ 2)) / size, (bz + beside(salt ^ 4)) / size);
    let (cx, cz) = (px.floor() as i64, pz.floor() as i64);
    let mut best = (f64::INFINITY, 0);
    for dx in -1..=1 {
        for dz in -1..=1 {
            let bits = at(salt, cx + dx, cz + dz);
            // 0.2 to 0.8 of its square: then the nearest point is never outside these nine.
            let ox = (cx + dx) as f64 + 0.2 + 0.6 * unit(bits) - px;
            let oz = (cz + dz) as f64 + 0.2 + 0.6 * unit(mix(bits)) - pz;
            let far = ox * ox + oz * oz;
            if far < best.0 {
                best = (far, bits);
            }
        }
    }
    unit(mix(best.1 ^ 0x5bd1_e995)) as f32
}

/// The three lands' rows.
#[derive(Debug, Default)]
pub struct Rows {
    /// The overworld's.
    pub overworld: Row,
    /// The Nether's.
    pub nether: Row,
    /// The End's.
    pub end: Row,
}

static ROWS: AtomicPtr<Rows> = AtomicPtr::new(std::ptr::null_mut());

/// Lays the mods' biomes ready, for every world made from then on. Called when the mods are registered.
pub fn set_biomes(rows: Rows) {
    ROWS.store(Box::into_raw(Box::new(rows)), Ordering::Release);
}

/// The rows of mods' dimensions, by their land and seed. Written while the server makes its worlds, read for each place.
static DIMENSIONS: AtomicPtr<Vec<(Land, u64, &'static Row)>> = AtomicPtr::new(std::ptr::null_mut());

/// A mod's dimension about to get its generator: from now on places of this land and seed go by its row.
pub fn add_dimension(land: Land, seed: u64, row: &'static Row) {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let mut all = dimensions().to_vec();
    all.retain(|(l, s, _)| (*l, *s) != (land, seed));
    all.push((land, seed, row));
    // The old list stays: a chunk being made may still look at it. There are as many as dimensions.
    DIMENSIONS.store(Box::into_raw(Box::new(all)), Ordering::Release);
}

fn dimensions() -> &'static [(Land, u64, &'static Row)] {
    // SAFETY: null, or from `add_dimension`'s box, which is never freed or changed.
    unsafe { DIMENSIONS.load(Ordering::Acquire).as_ref() }.map(Vec::as_slice).unwrap_or_default()
}

/// The row of a world of this land and seed, if it has a mod's biome.
pub fn row(land: Land, seed: u64) -> Option<&'static Row> {
    if let Some((_, _, row)) = dimensions().iter().find(|(l, s, _)| *l == land && *s == seed) {
        return (!row.is_empty() && !THEIRS.get()).then_some(row);
    }
    // SAFETY: null, or from `set_biomes`' box, which is never freed or changed.
    let rows = unsafe { ROWS.load(Ordering::Acquire).as_ref() }?;
    let row = match land {
        Land::Overworld => &rows.overworld,
        Land::Nether => &rows.nether,
        Land::End => &rows.end,
    };
    (!row.is_empty() && !THEIRS.get() && !ONLY_VANILLA.load(Ordering::Relaxed)).then_some(row)
}

/// Hook (`head` on `ChunkBiomeSampler::sample`): the biome of a place, a mod's where one wants it.
pub fn sample(sampler: &mut ChunkBiomeSampler<'_>, x: &mut i32, y: &mut i32, z: &mut i32) -> Option<BiomeRef> {
    let (x, y, z) = (*x, *y, *z);
    Some(match sampler {
        ChunkBiomeSampler::Overworld(s) => {
            let row = row(Land::Overworld, s.source.seed())?;
            // SteelMC's own two steps, as the depth is only known between them.
            let target = s.source.climate_sampler().sample(x, y, z, &mut s.column_cache);
            let theirs = get_overworld_biome_cached(&target, &mut s.biome_cache);
            row.choose(s.source.seed(), theirs, x, z, (2_000..=9_000).contains(&target.depth))
        }
        ChunkBiomeSampler::Nether(s) => {
            let row = row(Land::Nether, s.source.seed())?;
            let theirs = s.sample(x, y, z);
            row.choose(s.source.seed(), theirs, x, z, false)
        }
        ChunkBiomeSampler::End(s) => {
            let row = row(Land::End, s.source.seed())?;
            let theirs = s.sample(x, y, z);
            row.choose(s.source.seed(), theirs, x, z, false)
        }
        ChunkBiomeSampler::Fixed(_) => return None,
    })
}

/// Hook (`tail` on `BiomeSourceKind::possible_biomes`): structures are asked for mods' biomes too.
pub fn more_biomes(source: &BiomeSourceKind, found: &mut FxHashSet<Identifier>) {
    let row = match source {
        BiomeSourceKind::Overworld(s) => row(Land::Overworld, s.seed()),
        BiomeSourceKind::Nether(s) => row(Land::Nether, s.seed()),
        BiomeSourceKind::End(s) => row(Land::End, s.seed()),
        BiomeSourceKind::Fixed(_) => return,
    };
    if let Some(row) = row {
        found.extend(row.biomes().map(|b| b.key.clone()));
    }
}

/// Hook (`head` on `BiomeSourceKind::find_biome_horizontal`), which only strongholds ask: they stay where they are without mods'
/// biomes.
pub fn find_theirs<F: Fn(BiomeRef) -> bool + ?Sized>(
    source: &BiomeSourceKind,
    x: &mut i32,
    z: &mut i32,
    radius: &mut i32,
    allowed: &mut &F,
    random: &mut &mut LegacyRandom,
) -> Option<Option<(i32, i32)>> {
    if THEIRS.get() {
        return None;
    }
    Some(without_mods(|| source.find_biome_horizontal(*x, *z, *radius, *allowed, random)))
}

/// Runs `f` with SteelMC's own choice of biomes, on this thread.
pub fn without_mods<R>(f: impl FnOnce() -> R) -> R {
    with(&THEIRS, f)
}

/// Runs `f`, which makes a generator, with no structure sets at all.
pub fn without_structures<R>(f: impl FnOnce() -> R) -> R {
    with(&NO_SETS, f)
}

/// Runs `f` with a mark on this thread.
fn with<R>(mark: &'static LocalKey<Cell<bool>>, f: impl FnOnce() -> R) -> R {
    /// Also when `f` panics: the thread goes on with other chunks.
    struct Back(&'static LocalKey<Cell<bool>>, bool);
    impl Drop for Back {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }
    let _back = Back(mark, mark.replace(true));
    f()
}
