//! What mods build in the world (step9h.md, 9h-3): structures, from files and calls.
//!
//! - **Files**: `data/<mod>/structure/<name>.nbt` (what a structure block saves), and `template_pool/`, `structure/`,
//!   `structure_set/` under `worldgen/`, in vanilla's format (`data::structures` reads them).
//! - **A building** (`Registrar::building`) is written as the three files it stands for. A file of its name wins.
//! - **Structures** are a registry; **pools, templates and sets** aren't: each world's generator asks for vanilla's, and hooks
//!   in steel-worldgen give it ours too (`insert/steel_worldgen.rs`). The blocks of a template are asked for here
//!   (`mods_template`).
//! - **What a removed mod built**: a saved chunk may still name a piece of it that isn't placed yet. SteelMC would stop
//!   there; those pieces are left out.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use steel_registry::structure::{StructureConfigData, StructureData};
use steel_registry::structure_processor::StructureProcessorKind;
use steel_registry::template_pool::{PoolElement, ProcessorList, Projection, TemplateData, TemplatePoolData};
use steel_registry::vanilla_template_pools::{vanilla_template_nbt_bytes, vanilla_template_pools};
use steel_registry::{Registry, RegistryExt as _, TaggedRegistryExt as _};
use steel_utils::random::worldgen_random::WorldgenRandom;
use steel_utils::{BlockPos, Identifier};
use steel_worldgen::structure::placement::{StructureSelectionEntry, StructureSet};
use steel_worldgen::weld::Structures as ForGenerators;

use crate::worldgen::region::WorldGenRegion;
use crate::worldgen::template::StructureTemplate;

use super::Registrar;
use super::data::structures::{self as files, Wrong};
use super::data::{DataFile, Kind, World, classify};
use super::features::{Source, Sources, collect, full};
use super::sounds::did_you_mean;

#[path = "building.rs"]
mod words;
pub use words::BuildingSpec;

/// What mods asked for in their `register`, until the files are read.
#[derive(Default)]
pub(crate) struct Asked {
    buildings: Vec<(&'static str, String, BuildingSpec)>,
    to_pools: Vec<More>,
    to_sets: Vec<More>,
    gone: Vec<(&'static str, String)>,
}

/// `what` more in the pool or set `to`.
struct More {
    owner: &'static str,
    to: String,
    what: String,
    weight: u32,
}

/// What registration made of it.
#[derive(Debug, Default)]
pub struct Structures {
    /// For the worlds' generators; taken out when registration is done.
    pub(crate) generators: ForGenerators,
    templates: HashMap<Identifier, Arc<StructureTemplate>>,
}

// ---- Registering ----

/// A building being added (`Registrar::building`).
#[must_use = "finish the building with .register()"]
pub struct BuildingBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    name: String,
    spec: BuildingSpec,
}

impl<'r, 'a> BuildingBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, name: name.to_owned(), spec: BuildingSpec::default() }
    }

    words::building_words!();

    pub(crate) fn spec(mut self, spec: BuildingSpec) -> Self {
        self.spec = spec;
        self
    }

    /// Adds the building: the world generates it from now on, in new chunks.
    pub fn register(self) {
        let Self { reg, name, spec } = self;
        let Some(key) = reg.own_key(&name) else { return };
        let owner = reg.owner;
        if reg.asked_structures.buildings.iter().any(|(o, n, _)| *o == owner && *n == name) {
            reg.error(format_args!("building \"{name}\" is registered twice"));
            return;
        }
        let mut wrong = Vec::new();
        if !(1..=4096).contains(&spec.every) {
            wrong.push(format!("every {} chunks isn't 1 to 4096", spec.every));
        }
        if let Some((low, high)) = spec.underground {
            if low > high {
                wrong.push(format!("underground between {low} and {high}: the lowest comes first"));
            }
            if spec.sunk != 0 {
                wrong.push("`.sunk(..)` is for one on the ground; `.underground(..)` says where the lowest layer is".to_owned());
            }
        }
        let right = wrong.is_empty();
        for w in wrong {
            reg.error(format_args!("building \"{key}\": {w}"));
        }
        if right {
            reg.asked_structures.buildings.push((owner, name, spec));
        }
    }
}

impl Registrar<'_> {
    pub(crate) fn ask_pool(&mut self, pool: &str, template: &str, weight: u32) {
        let owner = self.owner;
        self.asked_structures.to_pools.push(More { owner, to: pool.to_owned(), what: template.to_owned(), weight });
    }

    pub(crate) fn ask_set(&mut self, set: &str, structure: &str, weight: u32) {
        let owner = self.owner;
        self.asked_structures.to_sets.push(More { owner, to: set.to_owned(), what: structure.to_owned(), weight });
    }

    pub(crate) fn ask_no_structure(&mut self, structure: &str) {
        let owner = self.owner;
        self.asked_structures.gone.push((owner, structure.to_owned()));
    }
}

/// The structure, pool and set a building stands for.
fn building_files(owner: &str, name: &str, spec: &BuildingSpec) -> (Value, Value, Value) {
    let key = format!("{owner}:{name}");
    let biomes = if spec.biomes.is_empty() { vec!["#minecraft:is_overworld".to_owned()] } else { spec.biomes.clone() };
    let mut structure = json!({
        "type": "minecraft:jigsaw",
        "biomes": biomes,
        "start_pool": key,
        // One with jigsaw blocks grows from there, as a village does.
        "size": 7,
        "max_distance_from_center": 80,
        "use_expansion_hack": false,
    });
    let more = match spec.underground {
        // One above the lowest layer: vanilla counts from the floor's top.
        Some((low, high)) => json!({
            "step": "underground_structures",
            "start_height": { "type": "minecraft:uniform", "min_inclusive": { "absolute": low + 1 }, "max_inclusive": { "absolute": high + 1 } },
        }),
        None => json!({
            "step": "surface_structures",
            "terrain_adaptation": "beard_thin",
            "project_start_to_heightmap": "WORLD_SURFACE_WG",
            "start_height": { "absolute": -spec.sunk },
        }),
    };
    let (Value::Object(all), Value::Object(more)) = (&mut structure, more) else { unreachable!("both are written as objects") };
    all.extend(more);
    let processors = spec.processors.as_ref().map_or_else(|| json!([]), |p| json!(full(owner, p).map_or_else(|| p.clone(), |k| k.to_string())));
    let element = json!({ "element_type": "minecraft:single_pool_element", "location": key, "processors": processors, "projection": "rigid" });
    let pool = json!({ "fallback": "minecraft:empty", "elements": [{ "element": element, "weight": 1 }] });
    let set = json!({
        "structures": [{ "structure": key, "weight": 1 }],
        "placement": { "type": "minecraft:random_spread", "salt": salt(&key), "spacing": spec.every, "separation": spec.every / 4 },
    });
    (structure, pool, set)
}

/// The number vanilla asks a set's author to invent, so that no two are at the same places: made from the name, so it
/// stays the same (FNV-1a).
fn salt(name: &str) -> i32 {
    let hash = name.bytes().fold(0x811c_9dc5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    (hash >> 1).cast_signed()
}

/// Sets that put their structures in the same chunks: one's `salt` was copied. Only where a mod's (`mine`) is one of them, as
/// two of vanilla's are, in different dimensions.
fn same_places(sets: &[(Identifier, StructureSet)], mine: impl Fn(&Identifier) -> bool) -> Vec<(&Identifier, &Identifier)> {
    let grid = |set: &StructureSet| match set.placement.kind {
        steel_worldgen::structure::placement::PlacementKind::RandomSpread { spacing, separation, .. } => Some((set.placement.salt, spacing, separation)),
        _ => None,
    };
    let mut out = Vec::new();
    for (i, (other, set)) in sets.iter().enumerate() {
        let Some(places) = grid(set) else { continue };
        out.extend(sets[i + 1..].iter().filter(|(one, s)| grid(s) == Some(places) && (mine(one) || mine(other))).map(|(one, _)| (one, other)));
    }
    out
}

// ---- Reading ----

/// The structure files, by name, with whose they are. Read before the features, which may name them.
pub(crate) fn template_files<'d>(reg: &mut Registrar<'_>, data: &'d [DataFile]) -> BTreeMap<String, (String, &'d [u8])> {
    let mut out: BTreeMap<String, (String, &'d [u8])> = BTreeMap::new();
    let mut replaced: HashMap<String, &'static str> = HashMap::new();
    let found = data.iter().filter(|f| !f.lenient).filter_map(|f| match classify(&f.path) {
        Ok(Kind::Template { key }) => Some((f, key)),
        _ => None,
    });
    let (own, others): (Vec<_>, Vec<_>) = found.partition(|(f, key)| key.split_once(':').is_some_and(|(ns, _)| ns == f.owner));
    for (f, key) in own {
        out.insert(key, (format!("mod `{}`: {}", f.owner, f.path), &*f.bytes));
    }
    for (f, key) in others {
        let whose = format!("mod `{}`: {}", f.owner, f.path);
        if let Some(first) = replaced.insert(key.clone(), f.owner) {
            reg.errors.push(format!("{whose}: structure file \"{key}\" is replaced by mods `{first}` and `{}`; only one may", f.owner));
        } else if !out.contains_key(&key) && key.parse().is_ok_and(|k: Identifier| vanilla_template_nbt_bytes(&k).is_none()) {
            reg.errors.push(format!("{whose}: there's no structure file \"{key}\" to replace (the mod's own go under data/{}/structure/)", f.owner));
        } else {
            out.insert(key, (whose, &*f.bytes));
        }
    }
    out
}

/// The biomes of a name or `#tag`.
fn biomes_of(registry: &Registry, name: &str) -> Option<Vec<Identifier>> {
    match name.strip_prefix('#') {
        Some(tag) => registry.biomes.get_tag(&tag.parse::<Identifier>().ok()?).map(|all| all.iter().map(|b| b.key.clone()).collect()),
        None => registry.biomes.by_key(&full("minecraft", name)?).map(|b| vec![b.key.clone()]),
    }
}

/// Vanilla's structures keep a flat list of their biomes, made when SteelMC was built. Where a mod changed the tag behind
/// one, the list is made again.
fn vanillas_biomes(registry: &mut Registry) {
    for (path, bytes) in super::data::tags::VANILLA_DATA {
        let Some(name) = path.strip_prefix("data/minecraft/worldgen/structure/").and_then(|p| p.strip_suffix(".json")) else { continue };
        let file: Value = serde_json::from_slice(bytes).expect("vanilla's own file");
        let Some(now) = file["biomes"].as_str().and_then(|b| biomes_of(registry, b)) else { continue };
        let Some(old) = registry.structures.by_key(&Identifier::vanilla(name.to_owned())) else { continue };
        if old.allowed_biomes.iter().collect::<HashSet<_>>() != now.iter().collect() {
            let new = StructureData {
                key: old.key.clone(),
                id: std::sync::OnceLock::new(),
                structure_type: old.structure_type.clone(),
                allowed_biomes: now,
                spawn_overrides: old.spawn_overrides.clone(),
                step: old.step,
                terrain_adjustment: old.terrain_adjustment,
                config: old.config.clone(),
            };
            steel_registry::weld::put_structure(registry, Box::leak(Box::new(new)));
        }
    }
}

/// Everything that's there once the mods' files count, and what's wrong with them.
struct Check<'r> {
    registry: &'r Registry,
    templates: BTreeMap<Identifier, TemplateData>,
    pools: BTreeMap<Identifier, TemplatePoolData>,
    /// Names some structure stands another pool for.
    aliases: HashSet<Identifier>,
    errors: Vec<String>,
}

impl Check<'_> {
    fn wrong(&mut self, whose: &str, what: impl std::fmt::Display) {
        let line = format!("{whose}: {what}");
        if !self.errors.contains(&line) {
            self.errors.push(line);
        }
    }

    fn pool(&mut self, whose: &str, at: &str, key: &Identifier) {
        if !self.pools.contains_key(key) && !self.aliases.contains(key) && *key != Identifier::vanilla_static("empty") {
            let near = did_you_mean(&key.to_string(), self.pools.keys());
            self.wrong(whose, format_args!("{at}: there's no template pool \"{key}\" (worldgen/template_pool){near}"));
        }
    }

    fn template(&mut self, whose: &str, at: &str, key: &Identifier) -> bool {
        let there = self.templates.contains_key(key) || vanilla_template_nbt_bytes(key).is_some();
        if !there {
            let near = did_you_mean(&key.to_string(), self.templates.keys());
            self.wrong(whose, format_args!("{at}: there's no structure file \"{key}\" (data/{}/structure/{}.nbt){near}", key.namespace, key.path));
        }
        there
    }

    fn element(&mut self, whose: &str, at: &str, element: &PoolElement) {
        match element {
            PoolElement::Single { location, processors, .. } | PoolElement::LegacySingle { location, processors, .. } => {
                self.template(whose, at, location);
                if let ProcessorList::Registry(list) = processors
                    && self.registry.structure_processors.by_key(list).is_none()
                {
                    self.wrong(whose, format_args!("{at}: there's no processor list \"{list}\" (worldgen/processor_list)"));
                }
            }
            PoolElement::Feature { feature, .. } => {
                if self.registry.placed_features.by_key(feature).is_none() {
                    self.wrong(whose, format_args!("{at}: there's no placed feature \"{feature}\" (worldgen/placed_feature)"));
                }
            }
            PoolElement::List { elements, .. } => {
                for element in elements {
                    self.element(whose, at, element);
                }
            }
            PoolElement::Empty => {}
        }
    }
}

/// The pools a structure may put in the place of a name.
fn aliased(structure: &StructureData) -> Vec<(&Identifier, &Identifier)> {
    use steel_registry::structure::PoolAlias;

    let Some(config) = structure.config.as_jigsaw() else { return Vec::new() };
    let mut out = Vec::new();
    for alias in &config.pool_aliases {
        match alias {
            PoolAlias::Direct { alias, target } => out.push((alias, target)),
            PoolAlias::Random { alias, targets } => out.extend(targets.iter().map(|(t, _)| (alias, t))),
            PoolAlias::RandomGroup { groups } => out.extend(groups.iter().flat_map(|(all, _)| all.iter().map(|(a, t)| (a, t)))),
        }
    }
    out
}

/// Reads the files and buildings. Biomes' tags, features and loot tables are there; the last resolve of the tags is still
/// to come, as tags may name structures.
pub(crate) fn apply(reg: &mut Registrar<'_>, data: &[DataFile]) {
    vanillas_biomes(reg.registry);
    let asked = std::mem::take(&mut reg.asked_structures);
    let mods: Vec<&str> = reg.out.mods.clone();
    let templates = template_files(reg, data);
    let vanilla_sets = steel_worldgen::weld::vanilla_sets();
    let mut pools = collect(reg, &mods, data, World::TemplatePool, |_, k| vanilla_template_pools().iter().any(|p| p.key == *k));
    let mut structures = collect(reg, &mods, data, World::Structure, |r, k| r.structures.by_key(k).is_some());
    let mut sets = collect(reg, &mods, data, World::StructureSet, |_, k| vanilla_sets.iter().any(|(s, _)| s == k));
    if templates.is_empty() && pools.is_empty() && structures.is_empty() && sets.is_empty() && asked.is_empty() {
        return;
    }
    for (owner, name, spec) in &asked.buildings {
        let (structure, pool, set) = building_files(owner, name, spec);
        for (to, json) in [(&mut structures, structure), (&mut pools, pool), (&mut sets, set)] {
            let whose = format!("mod `{owner}`: building \"{name}\"");
            to.entry(format!("{owner}:{name}")).or_insert(Source { owner, whose, json, replaces: false });
        }
    }

    let registry = &*reg.registry;
    let mut check = Check { registry, templates: BTreeMap::new(), pools: BTreeMap::new(), aliases: HashSet::new(), errors: Vec::new() };
    let parsed = |key: &str| -> Identifier { key.parse().expect("checked when read") };

    // Templates first: everything else ends there.
    let mut ready = HashMap::new();
    let mut doors: Vec<(String, Identifier)> = Vec::new();
    for (key, (whose, bytes)) in templates {
        let mut wrong = Wrong::default();
        let made = files::template(bytes, registry, &mut wrong);
        for w in wrong.0 {
            check.wrong(&whose, w);
        }
        let Some(made) = made else { continue };
        let [x, y, z] = made.data.size;
        if x > 128 || z > 128 || y > 384 {
            check.wrong(&whose, format_args!("it's {x} x {y} x {z} blocks: more than 128 wide or 384 high can't be placed; join smaller ones with jigsaw blocks"));
        }
        for table in &made.loot {
            if !reg.out.loot_files.exists(table) {
                check.wrong(&whose, format_args!("a chest in it names the loot table \"{table}\", which doesn't exist"));
            }
        }
        doors.extend(made.data.jigsaws.iter().map(|j| (whose.clone(), j.pool.clone())));
        let key = parsed(&key);
        match StructureTemplate::load_gzip_nbt(registry, &made.bytes, &key.to_string()) {
            Ok(template) => {
                ready.insert(key.clone(), Arc::new(template));
            }
            Err(why) => check.wrong(&whose, why),
        }
        check.templates.insert(key, made.data);
    }

    // The files on their own.
    let look = |name: &str| biomes_of(registry, name);
    let read = |sources: Sources, check: &mut Check<'_>, one: &mut dyn FnMut(Identifier, &str, &Value, &mut Wrong)| {
        for (key, source) in sources {
            let mut wrong = Wrong::default();
            one(parsed(&key), &source.whose, &source.json, &mut wrong);
            for w in wrong.0 {
                check.wrong(&source.whose, w);
            }
        }
    };
    let mut made_pools: BTreeMap<Identifier, (String, TemplatePoolData)> = BTreeMap::new();
    read(pools, &mut check, &mut |key, whose, json, wrong| {
        if let Some(pool) = files::pool(&key, json, wrong) {
            made_pools.insert(key, (whose.to_owned(), pool));
        }
    });
    let mut made_structures: BTreeMap<Identifier, (String, StructureData)> = BTreeMap::new();
    read(structures, &mut check, &mut |key, whose, json, wrong| {
        if let Some(structure) = files::structure(&key, json, registry, &look, wrong) {
            made_structures.insert(key, (whose.to_owned(), structure));
        }
    });
    let mut made_sets: BTreeMap<Identifier, (String, StructureSet)> = BTreeMap::new();
    read(sets, &mut check, &mut |key, whose, json, wrong| {
        if let Some(set) = files::set(json, &look, wrong) {
            made_sets.insert(key, (whose.to_owned(), set));
        }
    });

    // A file that couldn't be read would only make the names in the others look wrong.
    if !check.errors.is_empty() {
        reg.errors.append(&mut check.errors);
        return;
    }

    // What they name, with all of them there.
    check.pools = vanilla_template_pools().into_iter().map(|p| (p.key.clone(), p)).collect();
    check.pools.extend(made_pools.iter().map(|(k, (_, p))| (k.clone(), p.clone())));
    let all_structures = registry.structures.iter().map(|(_, s)| s).chain(made_structures.values().map(|(_, s)| s));
    check.aliases = all_structures.flat_map(|s| aliased(s)).map(|(alias, _)| alias.clone()).collect();
    let mut changed: HashSet<Identifier> = made_pools.keys().cloned().collect();
    for More { owner, to, what, weight } in asked.to_pools {
        let whose = format!("mod `{owner}`: add_to_pool(\"{to}\", \"{what}\")");
        let (Some(pool), Some(template)) = (full(owner, &to), full(owner, &what)) else {
            check.wrong(&whose, "that isn't a name");
            continue;
        };
        if !(1..=150).contains(&weight) {
            check.wrong(&whose, format_args!("a weight of {weight} isn't 1 to 150"));
        }
        if !check.pools.contains_key(&pool) {
            check.pool(&whose, "the pool", &pool);
            continue;
        }
        if !check.template(&whose, "the building", &template) {
            continue;
        }
        if check.templates.get(&template).is_some_and(|t| t.jigsaws.is_empty()) {
            check.wrong(&whose, "it has no jigsaw block, so nothing can be joined to it (a village's house has one at the door, with the target \"minecraft:building_entrance\")");
            continue;
        }
        let element = PoolElement::Single { location: template, processors: ProcessorList::Empty, projection: Projection::Rigid };
        check.pools.get_mut(&pool).expect("looked at above").elements.push((element, weight.cast_signed()));
        changed.insert(pool);
    }
    for (whose, pool) in made_pools.values() {
        check.pool(whose, "fallback", &pool.fallback);
        for (i, (element, _)) in pool.elements.iter().enumerate() {
            check.element(whose, &format!("elements[{i}]"), element);
        }
    }
    for (whose, pool) in &doors {
        check.pool(whose, "a jigsaw block", pool);
    }
    for (whose, structure) in made_structures.values() {
        if let StructureConfigData::Jigsaw(config) = &structure.config {
            check.pool(whose, "start_pool", &config.start_pool);
        }
        for (_, target) in aliased(structure) {
            check.pool(whose, "pool_aliases", target);
        }
    }

    // The sets: vanilla's in their order, then the mods'.
    let mut all_sets = vanilla_sets;
    let mut set_changed = !made_sets.is_empty();
    for (key, (_, set)) in &made_sets {
        match all_sets.iter_mut().find(|(k, _)| k == key) {
            Some((_, old)) => old.clone_from(set),
            None => all_sets.push((key.clone(), set.clone())),
        }
    }
    let there = |key: &Identifier| made_structures.contains_key(key) || registry.structures.by_key(key).is_some();
    let near = |name: &str| did_you_mean(name, registry.structures.iter().map(|(_, s)| &s.key).chain(made_structures.keys()));
    for (whose, set) in made_sets.values() {
        for (i, entry) in set.structures.iter().enumerate() {
            if !there(&entry.structure) {
                check.wrong(whose, format_args!("structures[{i}]: there's no structure \"{}\" (worldgen/structure){}", entry.structure, near(&entry.structure.to_string())));
            }
        }
        if let Some(zone) = &set.placement.exclusion_zone
            && !all_sets.iter().any(|(k, _)| *k == zone.other_set)
        {
            check.wrong(whose, format_args!("placement.exclusion_zone: there's no structure set \"{}\"", zone.other_set));
        }
    }
    for More { owner, to, what, weight } in asked.to_sets {
        let whose = format!("mod `{owner}`: add_to_set(\"{to}\", \"{what}\")");
        let structure = full(owner, &what).filter(&there);
        let set = full(owner, &to).and_then(|k| all_sets.iter().position(|(s, _)| *s == k));
        if structure.is_none() {
            check.wrong(&whose, format_args!("there's no structure \"{what}\"{}", near(&what)));
        }
        if set.is_none() {
            check.wrong(&whose, format_args!("there's no structure set \"{to}\"{}", did_you_mean(&to, all_sets.iter().map(|(k, _)| k))));
        }
        if !(1..=1_000_000).contains(&weight) {
            check.wrong(&whose, format_args!("a weight of {weight} isn't 1 to 1000000"));
        }
        let (Some(structure), Some(set)) = (structure, set) else { continue };
        all_sets[set].1.structures.push(StructureSelectionEntry { structure, weight: weight.cast_signed() });
        set_changed = true;
    }
    for (owner, name) in asked.gone {
        let Some(key) = full(owner, &name).filter(&there) else {
            check.wrong(&format!("mod `{owner}`: dont_generate_structure"), format_args!("there's no structure \"{name}\"{}", near(&name)));
            continue;
        };
        for (_, set) in &mut all_sets {
            set.structures.retain(|e| e.structure != key);
        }
        set_changed = true;
    }
    // SteelMC stops at an empty set, and at zones that keep away from each other in a circle.
    all_sets.retain(|(_, set)| !set.structures.is_empty());
    if let Some(round) = circle(&all_sets) {
        check.errors.push(format!("structure sets whose `exclusion_zone`s go in a circle: {round}"));
    }

    for (one, other) in same_places(&all_sets, |k| made_sets.contains_key(k)) {
        log::warn!("[Weld API] structure sets \"{one}\" and \"{other}\" have the same `salt`, `spacing` and `separation`, so they want the same places; give one another salt");
    }

    let Check { templates, pools, errors, .. } = check;
    let right = errors.is_empty();
    reg.errors.extend(errors);
    if !right {
        return;
    }
    for (_, structure) in made_structures.into_values() {
        steel_registry::weld::put_structure(reg.registry, Box::leak(Box::new(structure)));
    }
    reg.out.structures = Structures {
        generators: ForGenerators {
            pools: pools.into_iter().filter(|(k, _)| changed.contains(k)).map(|(_, p)| p).collect(),
            templates: templates.into_iter().collect(),
            sets: set_changed.then_some(all_sets),
        },
        templates: ready,
    };
}

impl Asked {
    fn is_empty(&self) -> bool {
        self.buildings.is_empty() && self.to_pools.is_empty() && self.to_sets.is_empty() && self.gone.is_empty()
    }
}

fn circle(sets: &[(Identifier, StructureSet)]) -> Option<String> {
    let next = |key: &Identifier| sets.iter().find(|(k, _)| k == key)?.1.placement.exclusion_zone.as_ref().map(|z| z.other_set.clone());
    for (start, _) in sets {
        let (mut round, mut at) = (vec![start.clone()], next(start));
        while let Some(key) = at {
            if key == *start {
                return Some(round.iter().chain([start]).map(ToString::to_string).collect::<Vec<_>>().join(" -> "));
            }
            if round.contains(&key) {
                break;
            }
            at = next(&key);
            round.push(key);
        }
    }
    None
}

// ---- While a chunk is made ----

/// Says once that something a removed mod built is left out.
fn left_out(what: &str, name: &Identifier) {
    static TOLD: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let line = format!("{what} \"{name}\"");
    let mut told = super::lock(&TOLD);
    if !told.contains(&line) {
        log::warn!("[Weld API] A saved structure names the {line}, which no mod has any more; that part is left out.");
        told.push(line);
    }
}

/// Hook (`head` on `StructureTemplate::load_vanilla`): the mods' templates, and nothing for one that's gone.
pub(crate) fn mods_template(_registry: &mut &Registry, key: &mut &Identifier) -> Option<Result<Arc<StructureTemplate>, String>> {
    let structures = &super::registered()?.structures;
    if let Some(template) = structures.templates.get(*key) {
        return Some(Ok(Arc::clone(template)));
    }
    if vanilla_template_nbt_bytes(key).is_some() {
        return None;
    }
    left_out("structure file", key);
    Some(Ok(Arc::new(StructureTemplate { size: glam::IVec3::ONE, palettes: Vec::new(), entities: Vec::new() })))
}

/// Hook (`head` on `StructurePiecePlacer::pool_processors`): no processors for a list that's gone.
pub(crate) fn processors_gone<'a>(registry: &mut &'a Registry, processors: &mut &'a ProcessorList) -> Option<&'a [StructureProcessorKind]> {
    match processors {
        ProcessorList::Registry(key) if registry.structure_processors.by_key(key).is_none() => {
            left_out("processor list", key);
            Some(&[])
        }
        _ => None,
    }
}

/// Hook (`head` on `FeatureDecorationRunner::place_structure_pool_feature`): nothing for a feature that's gone.
pub(crate) fn feature_gone(
    _region: &mut &mut WorldGenRegion<'_>,
    registry: &mut &Registry,
    _random: &mut &mut WorldgenRandom,
    _origin: &mut BlockPos,
    feature: &mut &Identifier,
    _biome_zoom_seed: &mut i64,
) -> Option<bool> {
    registry.placed_features.by_key(feature).is_none().then(|| {
        left_out("placed feature", feature);
        true
    })
}

#[cfg(test)]
mod tests;
