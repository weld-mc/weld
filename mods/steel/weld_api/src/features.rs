//! What mods let the world generate (step9h.md, 9h-1): ores and other features, from files and calls.
//!
//! - **Files**: `data/<mod>/worldgen/feature/`, `placed_feature/` and `processor_list/`, in vanilla's format. SteelMC's own
//!   build-time reader reads them (`data::features`); what would stop the server in some far chunk is an error at start.
//! - **An ore** (`Registrar::ore`) is written as the two files it stands for and read with them. A file of its name wins.
//! - **A biome's list** isn't touched (`generate`, `dont_generate`): SteelMC sorts vanilla's features as ever, and a hook
//!   puts ours after them in the same step, so vanilla's keep their random numbers.
//! - **A replaced feature** takes the old one's place in its registry. Vanilla's others, and saplings, still point to the
//!   old one itself: two hooks look by its address.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use serde_json::{Map, Value, json};
use steel_registry::feature::{
    ConfiguredFeature, ConfiguredFeatureEntryRef, ConfiguredFeatureKind, PlacedFeature, PlacedFeatureData, PlacedFeatureEntryRef,
};
use steel_registry::structure_processor::{StructureProcessorList, StructureProcessorListData};
use steel_registry::{Registry, RegistryEntry as _, RegistryExt as _, TaggedRegistryExt as _};
use steel_registry::{weld_feature_files as files, weld_processor_files as processor_files};
use steel_utils::random::worldgen_random::WorldgenRandom;
use steel_utils::{BlockPos, Identifier};

use crate::worldgen::feature::FeatureDecorationRunner;
use crate::worldgen::feature::sorter::FeatureStepData;
use crate::worldgen::region::WorldGenRegion;

use super::Registrar;
use super::data::features::{Cx, Look, Make, Miss, wrong_part};
use super::data::{DataFile, Kind, World, classify, conditions};
use super::sounds::did_you_mean;

#[path = "ore.rs"]
mod words;
pub use words::{OreSpec, OreSpread, Step};

/// What mods asked for in their `register`, until the files are read.
#[derive(Default)]
pub(crate) struct Asked {
    ores: Vec<(&'static str, String, OreSpec)>,
    biomes: Vec<Biomes>,
}

/// `generate` (with its step) or `dont_generate` (without).
struct Biomes {
    owner: &'static str,
    feature: String,
    step: Option<Step>,
    biomes: String,
}

/// What registration made of it, for the hooks.
#[derive(Debug, Default)]
pub struct Features {
    /// A replaced feature's address, and what stands for it.
    kinds: HashMap<usize, &'static ConfiguredFeatureKind>,
    placed: HashMap<usize, &'static PlacedFeatureData>,
    /// By biome number.
    biomes: BTreeMap<usize, Changed>,
    /// Every feature `biomes` adds or takes away somewhere.
    touched: HashSet<Identifier>,
}

#[derive(Debug, Default)]
struct Changed {
    /// In the mods' order.
    more: Vec<(Step, PlacedFeatureEntryRef)>,
    gone: Vec<PlacedFeatureEntryRef>,
}

// ---- Registering ----

/// An ore being added (`Registrar::ore`).
#[must_use = "finish the ore with .register()"]
pub struct OreBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    name: String,
    spec: OreSpec,
}

impl<'r, 'a> OreBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, name: name.to_owned(), spec: OreSpec::default() }
    }

    words::ore_words!();

    pub(crate) fn spec(mut self, spec: OreSpec) -> Self {
        self.spec = spec;
        self
    }

    /// Adds the ore: the world generates it from now on, in new chunks.
    pub fn register(self) {
        let Self { reg, name, spec } = self;
        let Some(key) = reg.own_key(&name) else { return };
        let owner = reg.owner;
        if reg.asked.ores.iter().any(|(o, n, _)| *o == owner && *n == name) {
            reg.error(format_args!("ore \"{name}\" is registered twice"));
            return;
        }
        let mut wrong = Vec::new();
        if spec.replaces.is_empty() {
            wrong.push("it replaces nothing: `.replaces(\"#minecraft:stone_ore_replaceables\", \"<block>\")`".to_owned());
        }
        if !(1..=64).contains(&spec.vein) {
            wrong.push(format!("a vein of {} blocks isn't 1 to 64", spec.vein));
        }
        match spec.one_in {
            Some(0) => wrong.push("one in 0 chunks isn't a number of them".to_owned()),
            None if !(1..=256).contains(&spec.per_chunk) => wrong.push(format!("{} veins per chunk isn't 1 to 256", spec.per_chunk)),
            _ => {}
        }
        if spec.between.0 > spec.between.1 {
            wrong.push(format!("between {} and {}: the lowest comes first", spec.between.0, spec.between.1));
        }
        if !(0.0..=1.0).contains(&spec.hidden) {
            wrong.push(format!("hidden {} isn't 0.0 to 1.0", spec.hidden));
        }
        let right = wrong.is_empty();
        for w in wrong {
            reg.error(format_args!("ore \"{key}\": {w}"));
        }
        if !right {
            return;
        }
        let everywhere = ["#minecraft:is_overworld".to_owned()];
        for biomes in if spec.biomes.is_empty() { &everywhere[..] } else { &spec.biomes } {
            reg.asked.biomes.push(Biomes { owner, feature: name.clone(), step: Some(Step::UndergroundOres), biomes: biomes.clone() });
        }
        reg.asked.ores.push((owner, name, spec));
    }
}

impl Registrar<'_> {
    pub(crate) fn ask_generate(&mut self, feature: &str, step: Option<Step>, biomes: &str) {
        let owner = self.owner;
        self.asked.biomes.push(Biomes { owner, feature: feature.to_owned(), step, biomes: biomes.to_owned() });
    }
}

/// `ruby_ore` is `<owner>:ruby_ore`.
pub(super) fn full(owner: &str, name: &str) -> Option<Identifier> {
    if name.contains(':') { name.parse().ok() } else { format!("{owner}:{name}").parse().ok() }
}

/// The two files an ore stands for.
fn ore_files(owner: &str, name: &str, spec: &OreSpec) -> (Value, Value) {
    let targets: Vec<Value> = spec
        .replaces
        .iter()
        .map(|(what, with)| {
            let target = match what.strip_prefix('#') {
                Some(tag) => json!({ "predicate_type": "minecraft:tag_match", "tag": tag }),
                None => json!({ "predicate_type": "minecraft:block_match", "block": full(owner, what).map_or_else(|| what.clone(), |k| k.to_string()) }),
            };
            json!({ "target": target, "state": full(owner, with).map_or_else(|| with.clone(), |k| k.to_string()) })
        })
        .collect();
    let count = match spec.one_in {
        Some(chunks) => json!({ "type": "minecraft:rarity_filter", "chance": chunks }),
        None => json!({ "type": "minecraft:count", "count": spec.per_chunk }),
    };
    let spread = match spec.spread {
        OreSpread::Middle => "minecraft:trapezoid",
        OreSpread::Even => "minecraft:uniform",
    };
    let height = json!({ "type": spread, "min_inclusive": { "absolute": spec.between.0 }, "max_inclusive": { "absolute": spec.between.1 } });
    (
        json!({ "type": "minecraft:ore", "size": spec.vein, "discard_chance_on_air_exposure": spec.hidden, "targets": targets }),
        json!({ "feature": format!("{owner}:{name}"), "placement": [
            count,
            { "type": "minecraft:in_square" },
            { "type": "minecraft:height_range", "height": height },
            { "type": "minecraft:biome" },
        ] }),
    )
}

// ---- Reading ----

/// A feature or processor list to read.
pub(super) struct Source {
    pub owner: &'static str,
    /// Which mod's what, for messages.
    pub whose: String,
    pub json: Value,
    /// Its name is another mod's or vanilla's.
    pub replaces: bool,
}

pub(super) type Sources = BTreeMap<String, Source>;

/// Reads each feature once, those another names first.
struct Maker<'r> {
    registry: &'r Registry,
    features: Sources,
    placed: Sources,
    made_features: Vec<ConfiguredFeatureEntryRef>,
    made_placed: Vec<PlacedFeatureEntryRef>,
    /// Being read now, outermost first.
    open: Vec<String>,
    /// Couldn't be read; the reason is in `errors`.
    failed: HashSet<String>,
    errors: Vec<String>,
    /// Block tags that must exist once the tags are final, and who says so.
    tags: Vec<(String, Identifier)>,
    /// Processor lists mods' files make: read before, so features may name them.
    lists: HashSet<Identifier>,
    /// The mods' structure files.
    templates: HashSet<Identifier>,
}

impl Maker<'_> {
    /// Reads what `source` says as SteelMC's build would, then turns it into the server's type.
    fn read<A: serde::de::DeserializeOwned + Make<B>, B>(&mut self, source: Source) -> Option<B> {
        let read: A = match serde_json::from_value(source.json.clone()) {
            Ok(read) => read,
            Err(e) => {
                let why = wrong_part(&source.json).unwrap_or_else(|| e.to_string());
                self.errors.push(format!("{}: {why}", source.whose));
                return None;
            }
        };
        let registry = self.registry;
        let mut cx = Cx::new(registry, self);
        let made = read.make(&mut cx);
        let (mistakes, told, tags) = (cx.mistakes, cx.told, cx.block_tags);
        self.tags.extend(tags.into_iter().map(|t| (source.whose.clone(), t)));
        let right = mistakes.is_empty() && !told;
        self.errors.extend(mistakes.into_iter().map(|m| format!("{}: {m}", source.whose)));
        right.then_some(made)
    }

    /// `make` once for `name`, unless it's being made (a loop) or was wrong.
    fn once<T>(&mut self, name: String, make: impl FnOnce(&mut Self) -> Option<T>) -> Result<T, Miss> {
        self.open.push(name);
        let made = make(self);
        let name = self.open.pop().expect("pushed above");
        made.ok_or_else(|| {
            self.failed.insert(name);
            Miss::Told
        })
    }

    fn stopped(&self, name: &str) -> Option<Miss> {
        if let Some(from) = self.open.iter().position(|n| n == name) {
            let round: Vec<&str> = self.open[from..].iter().map(String::as_str).chain([name]).collect();
            return Some(Miss::Loop(round.join(" -> ")));
        }
        self.failed.contains(name).then_some(Miss::Told)
    }
}

impl Look for Maker<'_> {
    fn feature(&mut self, key: &Identifier) -> Result<ConfiguredFeatureEntryRef, Miss> {
        let name = format!("feature {key}");
        if let Some(miss) = self.stopped(&name) {
            return Err(miss);
        }
        if let Some(made) = self.made_features.iter().find(|f| f.key == *key) {
            return Ok(made);
        }
        let Some(source) = self.features.remove(&key.to_string()) else {
            return self.registry.configured_features.by_key(key).ok_or(Miss::None);
        };
        let kind = self.once(name, |maker| maker.read::<files::ConfiguredFeatureKind, ConfiguredFeatureKind>(source))?;
        let made: ConfiguredFeatureEntryRef = Box::leak(Box::new(ConfiguredFeature { key: key.clone(), kind, id: OnceLock::new() }));
        self.made_features.push(made);
        Ok(made)
    }

    fn placed(&mut self, key: &Identifier) -> Result<PlacedFeatureEntryRef, Miss> {
        let name = format!("placed feature {key}");
        if let Some(miss) = self.stopped(&name) {
            return Err(miss);
        }
        if let Some(made) = self.made_placed.iter().find(|f| f.key == *key) {
            return Ok(made);
        }
        let Some(source) = self.placed.remove(&key.to_string()) else {
            return self.registry.placed_features.by_key(key).ok_or(Miss::None);
        };
        let data = self.once(name, |maker| maker.read::<files::PlacedFeatureData, PlacedFeatureData>(source))?;
        let made: PlacedFeatureEntryRef = Box::leak(Box::new(PlacedFeature { key: key.clone(), data, id: OnceLock::new() }));
        self.made_placed.push(made);
        Ok(made)
    }

    fn processors(&mut self, key: &Identifier) -> bool {
        self.lists.contains(key) || self.registry.structure_processors.by_key(key).is_some()
    }

    fn template(&mut self, key: &Identifier) -> bool {
        self.templates.contains(key) || steel_registry::vanilla_template_pools::vanilla_template_nbt_bytes(key).is_some()
    }
}

/// The files of one folder, by name. A mod's own come first; one other mod may replace each.
pub(super) fn collect(reg: &mut Registrar<'_>, mods: &[&str], data: &[DataFile], folder: World, exists: impl Fn(&Registry, &Identifier) -> bool) -> Sources {
    let wanted = |kind: Kind| match kind {
        Kind::World { folder: of, key } if of == folder => Some(key),
        _ => None,
    };
    collect_as(reg, mods, data, (folder.word(), "worldgen"), false, wanted, exists)
}

/// The same for any kind of file: what one is, its folder, and whether the tags are done.
pub(super) fn collect_as(
    reg: &mut Registrar<'_>,
    mods: &[&str],
    data: &[DataFile],
    (word, dir): (&str, &str),
    tags_ready: bool,
    wanted: impl Fn(Kind) -> Option<String>,
    exists: impl Fn(&Registry, &Identifier) -> bool,
) -> Sources {
    let mut out = Sources::new();
    let found: Vec<(&DataFile, String)> = data.iter().filter_map(|f| classify(&f.path).ok().and_then(&wanted).map(|k| (f, k))).collect();
    let own = |f: &DataFile, key: &str| key.split_once(':').is_some_and(|(ns, _)| ns == f.owner);
    let ordered = found.iter().filter(|(f, k)| own(f, k)).chain(found.iter().filter(|(f, k)| !own(f, k)));
    for (f, key) in ordered {
        let whose = format!("mod `{}`: {}", f.owner, f.path);
        if f.lenient {
            log::warn!("[Weld API] {whose}: skipped: the package predates data files");
            continue;
        }
        let mut json: Map<String, Value> = match serde_json::from_slice(&f.bytes) {
            Ok(json) => json,
            Err(e) => {
                reg.errors.push(format!("{whose}: not a JSON object: {e}"));
                continue;
            }
        };
        let mut ctx = conditions::Ctx { mods, registry: &*reg.registry, tags_ready, warnings: Vec::new() };
        let met = conditions::met(&json, &mut ctx);
        for w in ctx.warnings {
            log::warn!("[Weld API] {whose}: {w}");
        }
        if !met {
            log::info!("[Weld API] {whose}: skipped, its load conditions aren't met");
            continue;
        }
        json.retain(|k, _| !conditions::KEYS.contains(&k.as_str()));
        let replaces = !own(f, key);
        if replaces {
            let id: Identifier = key.parse().expect("classify checked it");
            match out.get(key) {
                Some(first) if first.replaces => {
                    reg.errors.push(format!("{whose}: {word} \"{key}\" is replaced by mods `{}` and `{}`; only one may", first.owner, f.owner));
                    continue;
                }
                None if !exists(reg.registry, &id) => {
                    reg.errors.push(format!("{whose}: there's no {word} \"{key}\" to replace (the mod's own go under data/{}/{dir}/)", f.owner));
                    continue;
                }
                _ => {}
            }
        }
        out.insert(key.clone(), Source { owner: f.owner, whose, json: Value::Object(json), replaces });
    }
    out
}

/// Reads the files and ores into the registries. Blocks are there; tags aren't, so the ones named are checked later.
pub(crate) fn apply(reg: &mut Registrar<'_>, data: &[DataFile]) {
    let mods: Vec<&str> = reg.out.mods.clone();
    let lists = collect(reg, &mods, data, World::ProcessorList, |r, k| r.structure_processors.by_key(k).is_some());
    let mut features = collect(reg, &mods, data, World::Feature, |r, k| r.configured_features.by_key(k).is_some());
    let mut placed = collect(reg, &mods, data, World::PlacedFeature, |r, k| r.placed_features.by_key(k).is_some());
    for (owner, name, spec) in std::mem::take(&mut reg.asked.ores) {
        let (feature, place) = ore_files(owner, &name, &spec);
        for (to, json) in [(&mut features, feature), (&mut placed, place)] {
            let whose = format!("mod `{owner}`: ore \"{name}\"");
            to.entry(format!("{owner}:{name}")).or_insert(Source { owner, whose, json, replaces: false });
        }
    }
    for (owner, name, json) in super::block_set::trees(&reg.out) {
        let whose = format!("mod `{owner}`: the tree Weld makes, \"{name}\"");
        features.entry(format!("{owner}:{name}")).or_insert(Source { owner, whose, json, replaces: false });
    }
    let keys = |of: &Sources| -> Vec<Identifier> { of.keys().map(|k| k.parse().expect("checked when read")).collect() };
    let (feature_keys, placed_keys) = (keys(&features), keys(&placed));

    let mut maker = Maker {
        registry: &*reg.registry,
        features,
        placed,
        made_features: Vec::new(),
        made_placed: Vec::new(),
        open: Vec::new(),
        failed: HashSet::new(),
        errors: Vec::new(),
        tags: Vec::new(),
        lists: keys(&lists).into_iter().collect(),
        templates: data
            .iter()
            .filter_map(|f| match classify(&f.path) {
                Ok(Kind::Template { key }) => key.parse().ok(),
                _ => None,
            })
            .collect(),
    };
    let mut made_lists: Vec<StructureProcessorList> = Vec::new();
    for (key, source) in lists {
        if let Some(data) = maker.read::<processor_files::StructureProcessorListData, StructureProcessorListData>(source) {
            made_lists.push(StructureProcessorList { key: key.parse().expect("checked when read"), data, id: OnceLock::new() });
        }
    }
    for key in &feature_keys {
        let _ = maker.feature(key);
    }
    for key in &placed_keys {
        let _ = maker.placed(key);
    }
    let Maker { made_features, made_placed, errors, tags, .. } = maker;
    let right = errors.is_empty();
    reg.errors.extend(errors);
    for (whose, tag) in tags {
        reg.tags.need("block", tag.to_string(), format!("{whose}: block tag \"#{tag}\" doesn't exist"));
    }
    // With an error the server stops anyway, and half the features would only give more of them.
    if !right {
        return;
    }
    for list in made_lists {
        steel_registry::weld::put_processors(reg.registry, Box::leak(Box::new(list)));
    }
    for new in made_features {
        if let Some(old) = steel_registry::weld::put_feature(reg.registry, new) {
            reg.out.features.kinds.insert(address(&old.kind), &new.kind);
        }
    }
    for new in made_placed {
        if let Some(old) = steel_registry::weld::put_placed_feature(reg.registry, new) {
            reg.out.features.placed.insert(address(&old.data), &new.data);
        }
    }
}

/// Which biomes get what, once the tags are final.
pub(crate) fn biomes(reg: &mut Registrar<'_>) {
    let mut out = std::mem::take(&mut reg.out.features);
    for Biomes { owner, feature, step, biomes } in std::mem::take(&mut reg.asked.biomes) {
        let call = if step.is_some() { "generate" } else { "dont_generate" };
        let registry = &*reg.registry;
        let placed = full(owner, &feature).and_then(|k| registry.placed_features.by_key(&k));
        let found: Option<Vec<usize>> = match biomes.strip_prefix('#') {
            Some(tag) => tag.parse::<Identifier>().ok().and_then(|t| registry.biomes.get_tag(&t)).map(|all| all.iter().filter_map(|b| b.try_id()).collect()),
            None => full("minecraft", &biomes).and_then(|k| registry.biomes.id_from_key(&k)).map(|id| vec![id]),
        };
        // An ore that was wrong has been named already.
        if placed.is_none() && reg.errors.is_empty() {
            let near = did_you_mean(&feature, registry.placed_features.iter().map(|(_, f)| &f.key));
            reg.errors.push(format!("mod `{owner}`: {call}: there's no placed feature \"{feature}\"{near}"));
        }
        if found.is_none() {
            let near = if biomes.starts_with('#') { String::new() } else { did_you_mean(&biomes, registry.biomes.iter().map(|(_, b)| &b.key)) };
            reg.errors.push(format!("mod `{owner}`: {call} \"{feature}\": there's no biome{} \"{biomes}\"{near}", if near.is_empty() && biomes.starts_with('#') { " tag" } else { "" }));
        }
        let (Some(placed), Some(found)) = (placed, found) else { continue };
        out.touched.insert(placed.key.clone());
        for biome in found {
            let changed = out.biomes.entry(biome).or_default();
            match step {
                Some(step) if !changed.more.contains(&(step, placed)) => changed.more.push((step, placed)),
                None if !changed.gone.contains(&placed) => changed.gone.push(placed),
                _ => {}
            }
        }
    }
    reg.out.features = out;
}

// ---- While a chunk is made ----

fn address<T>(it: &T) -> usize {
    std::ptr::from_ref(it).addr()
}

/// SteelMC's own tests of vanilla's world compare every block.
pub(crate) fn only_vanilla() -> bool {
    #[cfg(test)]
    return tests::ONLY_VANILLA.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(test))]
    false
}

fn features() -> Option<&'static Features> {
    if only_vanilla() {
        return None;
    }
    super::registered().map(|r| &r.features)
}

/// Hook (`tail` on `FeatureDecorationRunner::new`): the mods' features, after vanilla's in the same step.
pub(crate) fn more_features(runner: &mut FeatureDecorationRunner) {
    let Some(features) = features() else { return };
    if let Some(biomes) = super::registered().map(|r| &r.biomes) {
        add_biomes(biomes, runner);
    }
    if !features.biomes.is_empty() {
        features.add_to(runner);
    }
}

/// The mods' biomes of this runner's land, each with its whole list (step9j.md): one the sorter doesn't know would be passed over.
fn add_biomes(biomes: &super::biomes::Biomes, runner: &mut FeatureDecorationRunner) {
    let Some(land) = biomes.land(&runner.source_biome_lookup) else { return };
    let here: Vec<_> = biomes.made.iter().filter(|m| m.lands.contains(&land)).collect();
    let Some(last) = here.iter().map(|m| m.id).max() else { return };
    let mut known = std::mem::take(&mut runner.source_biome_lookup).into_vec();
    known.resize(known.len().max(last + 1), false);
    let mut steps = std::mem::take(&mut runner.sorter.steps).into_vec();
    for m in here {
        known[m.id] = true;
        for (at, features) in m.features.iter().enumerate() {
            for feature in features {
                put_in(&mut steps, at, m.id, feature);
            }
        }
    }
    runner.sorter.steps = steps.into_boxed_slice();
    runner.source_biome_lookup = known.into_boxed_slice();
}

/// A feature in a biome's list of a step: at its number where the step has it, else after the others.
fn put_in(steps: &mut Vec<FeatureStepData>, at: usize, biome: usize, feature: PlacedFeatureEntryRef) {
    let Some(id) = feature.try_id() else { return };
    while steps.len() <= at {
        steps.push(FeatureStepData {
            features: Box::default(),
            index_by_placed_feature_id: rustc_hash::FxHashMap::default(),
            feature_indices_by_biome_id: rustc_hash::FxHashMap::default(),
        });
    }
    let step = &mut steps[at];
    let index = *step.index_by_placed_feature_id.entry(id).or_insert_with(|| {
        let mut all = std::mem::take(&mut step.features).into_vec();
        all.push(feature);
        step.features = all.into_boxed_slice();
        step.features.len() - 1
    });
    let list = step.feature_indices_by_biome_id.entry(biome).or_default();
    if !list.contains(&index) {
        let mut all = std::mem::take(list).into_vec();
        all.push(index);
        all.sort_unstable();
        *list = all.into_boxed_slice();
    }
}

impl Features {
    fn add_to(&self, runner: &mut FeatureDecorationRunner) {
        let here = |biome: usize| runner.source_biome_lookup.get(biome).copied().unwrap_or(false);
        let changed: Vec<(usize, &Changed)> = self.biomes.iter().filter(|(b, _)| here(**b)).map(|(b, c)| (*b, c)).collect();
        let mut steps = std::mem::take(&mut runner.sorter.steps).into_vec();
        for (biome, changed) in changed {
            // Only the biome's own list gets shorter: the feature keeps its number, and so do all after it.
            for gone in &changed.gone {
                for step in &mut steps {
                    let Some(index) = gone.try_id().and_then(|id| step.index_by_placed_feature_id.get(&id).copied()) else { continue };
                    if let Some(list) = step.feature_indices_by_biome_id.get_mut(&biome) {
                        *list = list.iter().copied().filter(|i| *i != index).collect();
                    }
                }
            }
            for (at, feature) in &changed.more {
                put_in(&mut steps, *at as usize, biome, feature);
            }
        }
        runner.sorter.steps = steps.into_boxed_slice();
    }

    /// Whether the biome has the feature because of a mod, or not any more; `None`: as SteelMC says.
    pub(crate) fn allowed(&self, biome: usize, feature: &Identifier) -> Option<bool> {
        let changed = self.biomes.get(&biome)?;
        if changed.more.iter().any(|(_, f)| f.key == *feature) {
            return Some(true);
        }
        changed.gone.iter().any(|f| f.key == *feature).then_some(false)
    }
}

/// Hook (`head` on `FeatureDecorationRunner::biome_allows_feature`): the `minecraft:biome` rule, for a feature a mod added
/// to a biome or took away.
pub fn biome_allows(
    region: &mut &WorldGenRegion<'_>,
    _registry: &mut &Registry,
    biome_zoom_seed: &mut i64,
    origin: &mut BlockPos,
    feature: &mut Option<&Identifier>,
) -> Option<bool> {
    let (features, feature) = (features()?, (*feature)?);
    if !features.touched.contains(feature) {
        return None;
    }
    let biome = crate::worldgen::generator::vanilla::fuzzed_biome_at_block(*biome_zoom_seed, *origin, |quart| region.noise_biome_id(quart.x, quart.y, quart.z));
    features.allowed(usize::from(biome), feature)
}

/// Hook (`head` on `FeatureDecorationRunner::place_configured_feature_kind`): a feature a mod's file replaced.
pub fn replaced_kind<R>(
    _region: &mut &mut WorldGenRegion<'_>,
    _registry: &mut &Registry,
    _random: &mut &mut WorldgenRandom,
    kind: &mut &ConfiguredFeatureKind,
    _origin: &mut BlockPos,
    _biome_zoom_seed: &mut i64,
) -> Option<R> {
    if let Some(features) = features().filter(|f| !f.kinds.is_empty())
        && let Some(new) = features.kinds.get(&address(*kind))
    {
        *kind = new;
    }
    None
}

/// Hook (`head` on `FeatureDecorationRunner::place_placed_feature_data`): the same for a placed feature.
#[allow(clippy::too_many_arguments)]
pub fn replaced_placed<R>(
    _region: &mut &mut WorldGenRegion<'_>,
    _registry: &mut &Registry,
    _random: &mut &mut WorldgenRandom,
    _origin: &mut BlockPos,
    feature: &mut &PlacedFeatureData,
    _biome_filter: &mut Option<&Identifier>,
    _biome_zoom_seed: &mut i64,
) -> Option<R> {
    if let Some(features) = features().filter(|f| !f.placed.is_empty())
        && let Some(new) = features.placed.get(&address(*feature))
    {
        *feature = new;
    }
    None
}

#[cfg(test)]
pub(crate) mod tests;
