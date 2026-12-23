//! Vanilla's files for structures, template pools, structure sets and templates (step9h.md, 9h-3), as SteelMC's own types.
//!
//! SteelMC's build script turns vanilla's into Rust text and stops at anything it doesn't expect, so this is a reader of
//! our own; a test compares it with what SteelMC compiled for each of vanilla's files. What SteelMC leaves out of a file
//! without a word, or would stop at while a chunk is made, is a mistake here. Whether the names in a file exist is looked at
//! once everything is read (`structures::apply`).

use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read as _, Write as _};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use simdnbt::owned::{BaseNbt, NbtCompound};
use steel_registry::structure::{
    DimensionPadding, JigsawConfig, LiquidSettingsData, PoolAlias, StartHeight, StructureConfigData, StructureData, StructureGenerationStep,
    StructureSpawnBoundingBox, StructureSpawnOverrideData, StructureSpawnerData, TerrainAdjustment,
};
use steel_registry::template_pool::{JigsawBlock, JigsawOrientation, JointType, PoolElement, ProcessorList, Projection, TemplateData, TemplatePoolData};
use steel_registry::{Registry, RegistryExt as _};
use steel_utils::Identifier;
use steel_worldgen::structure::placement::{
    ExclusionZone, FrequencyReductionMethod, PlacementKind, SpreadType, StructurePlacement, StructureSelectionEntry, StructureSet,
};

/// The mistakes in one file.
#[derive(Default)]
pub(crate) struct Wrong(pub Vec<String>);

impl Wrong {
    fn at(&mut self, at: &str, what: impl std::fmt::Display) {
        self.0.push(if at.is_empty() { what.to_string() } else { format!("{at}: {what}") });
    }

    /// `json` as a `T`, or a mistake.
    fn read<T: DeserializeOwned>(&mut self, at: &str, json: &Value) -> Option<T> {
        serde_json::from_value(json.clone()).map_err(|e| self.at(at, e)).ok()
    }

    /// One of `known`, or a mistake that lists them.
    fn one_of<T: Copy>(&mut self, at: &str, name: &str, known: &[(&str, T)]) -> Option<T> {
        let found = known.iter().find(|(n, _)| *n == name).map(|(_, t)| *t);
        if found.is_none() {
            let names: Vec<&str> = known.iter().map(|(n, _)| *n).collect();
            self.at(at, format_args!("\"{name}\" isn't one of {}", names.join(", ")));
        }
        found
    }

    fn within(&mut self, at: &str, n: i32, low: i32, high: i32) {
        if !(low..=high).contains(&n) {
            self.at(at, format_args!("{n} isn't {low} to {high}"));
        }
    }
}

/// `minecraft:x` as `x`.
fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

/// The biomes of a name, a `#tag` or a list, or nothing if there are none.
pub(crate) type Biomes<'a> = &'a dyn Fn(&str) -> Option<Vec<Identifier>>;

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMore {
    One(String),
    More(Vec<String>),
}

fn biomes(names: OneOrMore, at: &str, look: Biomes<'_>, wrong: &mut Wrong) -> Vec<Identifier> {
    let names = match names {
        OneOrMore::One(name) => vec![name],
        OneOrMore::More(names) => names,
    };
    let mut out = Vec::new();
    for name in names {
        match look(&name) {
            Some(found) => out.extend(found),
            None => wrong.at(at, format_args!("there's no biome{} \"{name}\"", if name.starts_with('#') { " tag" } else { "" })),
        }
    }
    out.sort_by_key(ToString::to_string);
    out.dedup();
    out
}

// ---- Template pools ----

#[derive(Deserialize)]
struct PoolFile {
    fallback: Identifier,
    elements: Vec<WeightedFile>,
}

#[derive(Deserialize)]
struct WeightedFile {
    element: Value,
    weight: i32,
}

pub(crate) fn pool(key: &Identifier, json: &Value, wrong: &mut Wrong) -> Option<TemplatePoolData> {
    let file: PoolFile = wrong.read("", json)?;
    let mut elements = Vec::new();
    for (i, entry) in file.elements.iter().enumerate() {
        let at = format!("elements[{i}]");
        wrong.within(&format!("{at}.weight"), entry.weight, 1, 150);
        if let Some(made) = element(&entry.element, &format!("{at}.element"), wrong) {
            elements.push((made, entry.weight));
        }
    }
    Some(TemplatePoolData { key: key.clone(), fallback: file.fallback, elements })
}

fn element(json: &Value, at: &str, wrong: &mut Wrong) -> Option<PoolElement> {
    #[derive(Deserialize)]
    struct Kind {
        element_type: String,
    }
    #[derive(Deserialize)]
    struct Single {
        location: Identifier,
        processors: Value,
        projection: String,
        override_liquid_settings: Option<String>,
    }
    #[derive(Deserialize)]
    struct Feature {
        feature: Identifier,
        projection: String,
    }
    #[derive(Deserialize)]
    struct List {
        elements: Vec<Value>,
        projection: String,
    }
    let projection = |name: &str, wrong: &mut Wrong| {
        let known = [("rigid", Projection::Rigid), ("terrain_matching", Projection::TerrainMatching)];
        wrong.one_of(&format!("{at}.projection"), name, &known)
    };
    let Kind { element_type } = wrong.read(at, json)?;
    Some(match short(&element_type) {
        "empty_pool_element" => PoolElement::Empty,
        kind @ ("single_pool_element" | "legacy_single_pool_element") => {
            let it: Single = wrong.read(at, json)?;
            if it.override_liquid_settings.is_some() {
                wrong.at(at, "SteelMC has no `override_liquid_settings`; the structure's own `liquid_settings` counts for every piece");
            }
            let processors = processors(&it.processors, &format!("{at}.processors"), wrong)?;
            let projection = projection(&it.projection, wrong)?;
            if kind == "single_pool_element" {
                PoolElement::Single { location: it.location, processors, projection }
            } else {
                PoolElement::LegacySingle { location: it.location, processors, projection }
            }
        }
        "feature_pool_element" => {
            let it: Feature = wrong.read(at, json)?;
            PoolElement::Feature { feature: it.feature, projection: projection(&it.projection, wrong)? }
        }
        "list_pool_element" => {
            let it: List = wrong.read(at, json)?;
            if it.elements.is_empty() {
                wrong.at(at, "`elements` is empty: it needs at least one");
            }
            let elements = it.elements.iter().enumerate().filter_map(|(i, e)| element(e, &format!("{at}.elements[{i}]"), wrong)).collect();
            PoolElement::List { elements, projection: projection(&it.projection, wrong)? }
        }
        _ => {
            wrong.at(at, format_args!("SteelMC has no pool element \"{element_type}\""));
            return None;
        }
    })
}

/// A name, or an empty list written out.
fn processors(json: &Value, at: &str, wrong: &mut Wrong) -> Option<ProcessorList> {
    let list = json.as_array().or_else(|| json.get("processors")?.as_array());
    match list {
        Some(list) if list.is_empty() => Some(ProcessorList::Empty),
        Some(_) => {
            wrong.at(at, "SteelMC only takes the name of a processor list here: put these in a file under worldgen/processor_list/");
            None
        }
        None => wrong.read(at, json).map(ProcessorList::Registry),
    }
}

// ---- Structures ----

#[derive(Deserialize)]
struct StructureFile {
    biomes: OneOrMore,
    step: String,
    #[serde(default)]
    spawn_overrides: BTreeMap<String, SpawnsFile>,
    #[serde(default)]
    terrain_adaptation: Option<String>,
    start_pool: Identifier,
    size: i32,
    start_height: Value,
    #[serde(default)]
    project_start_to_heightmap: Option<String>,
    max_distance_from_center: Value,
    use_expansion_hack: bool,
    #[serde(default)]
    start_jigsaw_name: Option<Identifier>,
    #[serde(default)]
    dimension_padding: Option<Value>,
    #[serde(default)]
    pool_aliases: Vec<Value>,
    #[serde(default)]
    liquid_settings: Option<String>,
}

#[derive(Deserialize)]
struct SpawnsFile {
    bounding_box: String,
    spawns: Vec<SpawnFile>,
}

#[derive(Deserialize)]
struct SpawnFile {
    r#type: Identifier,
    weight: i32,
    count: Value,
}

const MOB_GROUPS: &[&str] =
    &["monster", "creature", "ambient", "axolotls", "underground_water_creature", "water_creature", "water_ambient", "misc"];

pub(crate) fn structure(key: &Identifier, json: &Value, registry: &Registry, look: Biomes<'_>, wrong: &mut Wrong) -> Option<StructureData> {
    let kind = json.get("type").and_then(Value::as_str).unwrap_or_default();
    if short(kind) != "jigsaw" {
        wrong.at("type", if kind.is_empty() {
            "missing; a mod's structure is a \"minecraft:jigsaw\"".to_owned()
        } else {
            format!("\"{kind}\" is one of vanilla's own buildings, or not known; a mod's structure is a \"minecraft:jigsaw\"")
        });
        return None;
    }
    let file: StructureFile = wrong.read("", json)?;
    let allowed_biomes = biomes(file.biomes, "biomes", look, wrong);
    let step = wrong.one_of("step", &file.step, &[
        ("surface_structures", StructureGenerationStep::SurfaceStructures),
        ("underground_structures", StructureGenerationStep::UndergroundStructures),
        ("underground_decoration", StructureGenerationStep::UndergroundDecoration),
    ]);
    let terrain_adjustment = wrong.one_of("terrain_adaptation", file.terrain_adaptation.as_deref().unwrap_or("none"), &[
        ("none", TerrainAdjustment::None),
        ("bury", TerrainAdjustment::Bury),
        ("beard_thin", TerrainAdjustment::BeardThin),
        ("beard_box", TerrainAdjustment::BeardBox),
        ("encapsulate", TerrainAdjustment::Encapsulate),
    ]);
    let mut spawn_overrides = Vec::new();
    for (category, spawns) in file.spawn_overrides {
        let at = format!("spawn_overrides.{category}");
        if !MOB_GROUPS.contains(&category.as_str()) {
            wrong.at("spawn_overrides", format_args!("\"{category}\" isn't one of {}", MOB_GROUPS.join(", ")));
        }
        let bounding_box =
            wrong.one_of(&format!("{at}.bounding_box"), &spawns.bounding_box, &[("full", StructureSpawnBoundingBox::Full), ("piece", StructureSpawnBoundingBox::Piece)]);
        let mut made = Vec::new();
        for (i, spawn) in spawns.spawns.into_iter().enumerate() {
            let at = format!("{at}.spawns[{i}]");
            if registry.entity_types.by_key(&spawn.r#type).is_none() {
                wrong.at(&at, format_args!("there's no entity \"{}\"", spawn.r#type));
            }
            wrong.within(&format!("{at}.weight"), spawn.weight, 1, i32::MAX);
            let Some((min_count, max_count)) = range(&spawn.count, &format!("{at}.count"), wrong) else { continue };
            if min_count < 1 || min_count > max_count {
                wrong.at(&format!("{at}.count"), format_args!("{min_count} to {max_count}: both from 1 up, the lower first"));
            }
            made.push(StructureSpawnerData { entity_type: spawn.r#type, weight: spawn.weight, min_count, max_count });
        }
        if let Some(bounding_box) = bounding_box {
            spawn_overrides.push(StructureSpawnOverrideData { category, bounding_box, spawns: made });
        }
    }
    wrong.within("size", file.size, 0, 20);
    let start_height = start_height(&file.start_height, wrong);
    if let Some(map) = file.project_start_to_heightmap.as_deref().filter(|m| *m != "WORLD_SURFACE_WG") {
        wrong.at("project_start_to_heightmap", format_args!("SteelMC only has \"WORLD_SURFACE_WG\" here, not \"{map}\""));
    }
    let far = file.max_distance_from_center.as_i64().and_then(|n| i32::try_from(n).ok());
    match far {
        // Vanilla's limits: with the land shaped round it, a structure reaches 12 blocks further.
        Some(n) => wrong.within("max_distance_from_center", n, 1, if terrain_adjustment == Some(TerrainAdjustment::None) { 128 } else { 116 }),
        None => wrong.at("max_distance_from_center", "SteelMC takes one whole number, for sideways and up alike"),
    }
    let dimension_padding = padding(file.dimension_padding.as_ref(), wrong);
    let pool_aliases = file.pool_aliases.iter().enumerate().filter_map(|(i, a)| alias(a, &format!("pool_aliases[{i}]"), wrong)).collect();
    let liquid_settings = wrong.one_of("liquid_settings", file.liquid_settings.as_deref().unwrap_or("apply_waterlogging"), &[
        ("apply_waterlogging", LiquidSettingsData::ApplyWaterlogging),
        ("ignore_waterlogging", LiquidSettingsData::IgnoreWaterlogging),
    ]);
    Some(StructureData {
        key: key.clone(),
        id: std::sync::OnceLock::new(),
        structure_type: Identifier::vanilla_static("jigsaw"),
        allowed_biomes,
        spawn_overrides,
        step: step?,
        terrain_adjustment: terrain_adjustment?,
        config: StructureConfigData::Jigsaw(JigsawConfig {
            start_pool: file.start_pool,
            max_depth: file.size,
            use_expansion_hack: file.use_expansion_hack,
            project_start_to_heightmap: file.project_start_to_heightmap,
            start_height: start_height?,
            max_distance_from_center: far?,
            start_jigsaw_name: file.start_jigsaw_name,
            dimension_padding: dimension_padding?,
            pool_aliases,
            liquid_settings: liquid_settings?,
        }),
    })
}

/// A whole number, or an even spread between two.
fn range(json: &Value, at: &str, wrong: &mut Wrong) -> Option<(i32, i32)> {
    let int = |v: Option<&Value>| v.and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok());
    let found = match json.get("type").and_then(Value::as_str).map(short) {
        None => int(Some(json)).map(|n| (n, n)),
        Some("constant") => int(json.get("value")).map(|n| (n, n)),
        Some("uniform") => int(json.get("min_inclusive")).zip(int(json.get("max_inclusive"))),
        Some(_) => None,
    };
    if found.is_none() {
        wrong.at(at, "SteelMC takes a whole number here, or a \"minecraft:uniform\" with `min_inclusive` and `max_inclusive`");
    }
    found
}

fn start_height(json: &Value, wrong: &mut Wrong) -> Option<StartHeight> {
    let anchor = |v: &Value| v.as_i64().or_else(|| v.get("absolute")?.as_i64()).and_then(|n| i32::try_from(n).ok());
    let found = match json.get("type").and_then(Value::as_str).map(short) {
        None => anchor(json.get("value").unwrap_or(json)).map(StartHeight::Constant),
        Some("constant") => json.get("value").and_then(anchor).map(StartHeight::Constant),
        Some("uniform") => json
            .get("min_inclusive")
            .and_then(anchor)
            .zip(json.get("max_inclusive").and_then(anchor))
            .map(|(min, max)| StartHeight::Uniform { min, max }),
        Some(_) => None,
    };
    match &found {
        None => wrong.at("start_height", "SteelMC takes a fixed height here ({\"absolute\": 0}) or a \"minecraft:uniform\" between two"),
        Some(StartHeight::Uniform { min, max }) if min > max => wrong.at("start_height", format_args!("{min} to {max}: the lower one comes first")),
        Some(_) => {}
    }
    found
}

fn padding(json: Option<&Value>, wrong: &mut Wrong) -> Option<DimensionPadding> {
    let Some(json) = json else { return Some(DimensionPadding { bottom: 0, top: 0 }) };
    let part = |v: Option<&Value>| match v {
        None => Some(0),
        Some(v) => v.as_i64().and_then(|n| i32::try_from(n).ok()).filter(|n| *n >= 0),
    };
    let found = if json.is_object() { part(json.get("bottom")).zip(part(json.get("top"))) } else { part(Some(json)).map(|n| (n, n)) };
    if found.is_none() {
        wrong.at("dimension_padding", "it's a number from 0 up, or one each for `bottom` and `top`");
    }
    found.map(|(bottom, top)| DimensionPadding { bottom, top })
}

fn alias(json: &Value, at: &str, wrong: &mut Wrong) -> Option<PoolAlias> {
    #[derive(Deserialize)]
    struct Weighted<T> {
        data: T,
        weight: i32,
    }
    #[derive(Deserialize)]
    #[serde(tag = "type")]
    enum File {
        #[serde(rename = "minecraft:direct", alias = "direct")]
        Direct { alias: Identifier, target: Identifier },
        #[serde(rename = "minecraft:random", alias = "random")]
        Random { alias: Identifier, targets: Vec<Weighted<Identifier>> },
        #[serde(rename = "minecraft:random_group", alias = "random_group")]
        RandomGroup { groups: Vec<Weighted<Vec<Value>>> },
    }
    let weights = |what: &str, all: &[i32], wrong: &mut Wrong| {
        if all.is_empty() || all.iter().any(|w| *w < 1) {
            wrong.at(at, format_args!("`{what}` needs at least one, each with a weight from 1 up"));
        }
    };
    Some(match wrong.read::<File>(at, json)? {
        File::Direct { alias, target } => PoolAlias::Direct { alias, target },
        File::Random { alias, targets } => {
            weights("targets", &targets.iter().map(|t| t.weight).collect::<Vec<_>>(), wrong);
            PoolAlias::Random { alias, targets: targets.into_iter().map(|t| (t.data, t.weight)).collect() }
        }
        File::RandomGroup { groups } => {
            weights("groups", &groups.iter().map(|g| g.weight).collect::<Vec<_>>(), wrong);
            let mut made = Vec::new();
            for group in groups {
                let mut all = Vec::new();
                for binding in &group.data {
                    match wrong.read::<File>(at, binding)? {
                        File::Direct { alias, target } => all.push((alias, target)),
                        _ => wrong.at(at, "inside a \"minecraft:random_group\", SteelMC only knows \"minecraft:direct\""),
                    }
                }
                made.push((all, group.weight));
            }
            PoolAlias::RandomGroup { groups: made }
        }
    })
}

// ---- Structure sets ----

#[derive(Deserialize)]
struct SetFile {
    structures: Vec<SetEntryFile>,
    placement: PlacementFile,
}

#[derive(Deserialize)]
struct SetEntryFile {
    structure: Identifier,
    weight: i32,
}

#[derive(Deserialize)]
struct PlacementFile {
    r#type: String,
    salt: i32,
    #[serde(default)]
    frequency: Option<f32>,
    #[serde(default)]
    frequency_reduction_method: Option<String>,
    #[serde(default)]
    exclusion_zone: Option<ZoneFile>,
    #[serde(default)]
    locate_offset: [i32; 3],
    spacing: Option<i32>,
    separation: Option<i32>,
    spread_type: Option<String>,
    distance: Option<i32>,
    spread: Option<i32>,
    count: Option<i32>,
    preferred_biomes: Option<OneOrMore>,
}

#[derive(Deserialize)]
struct ZoneFile {
    other_set: Identifier,
    chunk_count: i32,
}

pub(crate) fn set(json: &Value, look: Biomes<'_>, wrong: &mut Wrong) -> Option<StructureSet> {
    let SetFile { structures, placement: p } = wrong.read("", json)?;
    if structures.is_empty() {
        wrong.at("structures", "it needs at least one");
    }
    for (i, entry) in structures.iter().enumerate() {
        wrong.within(&format!("structures[{i}].weight"), entry.weight, 1, i32::MAX);
    }
    wrong.within("placement.salt", p.salt, 0, i32::MAX);
    let frequency = p.frequency.unwrap_or(1.0);
    if !(0.0..=1.0).contains(&frequency) {
        wrong.at("placement.frequency", format_args!("{frequency} isn't 0.0 to 1.0"));
    }
    let method = wrong.one_of("placement.frequency_reduction_method", p.frequency_reduction_method.as_deref().unwrap_or("default"), &[
        ("default", FrequencyReductionMethod::Default),
        ("legacy_type_1", FrequencyReductionMethod::LegacyType1),
        ("legacy_type_2", FrequencyReductionMethod::LegacyType2),
        ("legacy_type_3", FrequencyReductionMethod::LegacyType3),
    ]);
    if let Some(zone) = &p.exclusion_zone {
        wrong.within("placement.exclusion_zone.chunk_count", zone.chunk_count, 1, 16);
    }
    let mut needs = |what: &str, n: Option<i32>, low: i32, high: i32| {
        let at = format!("placement.{what}");
        match n {
            Some(n) => wrong.within(&at, n, low, high),
            None => wrong.at(&at, "missing"),
        }
        n
    };
    let kind = match short(&p.r#type) {
        "random_spread" => {
            let spacing = needs("spacing", p.spacing, 1, 4096);
            let separation = needs("separation", p.separation, 0, 4096);
            let (spacing, separation) = spacing.zip(separation)?;
            if spacing <= separation {
                wrong.at("placement", format_args!("a `spacing` of {spacing} must be more than the `separation`, {separation}"));
            }
            let known = [("linear", SpreadType::Linear), ("triangular", SpreadType::Triangular)];
            let spread_type = wrong.one_of("placement.spread_type", p.spread_type.as_deref().unwrap_or("linear"), &known)?;
            PlacementKind::RandomSpread { spacing, separation, spread_type }
        }
        "concentric_rings" => {
            let distance = needs("distance", p.distance, 1, 1023);
            let spread = needs("spread", p.spread, 1, 1023);
            let count = needs("count", p.count, 1, 4095);
            let preferred_biomes = p.preferred_biomes.map(|b| biomes(b, "placement.preferred_biomes", look, wrong)).unwrap_or_default();
            PlacementKind::ConcentricRings { distance: distance?, spread: spread?, count: count?, preferred_biomes }
        }
        _ => {
            wrong.at("placement.type", format_args!("\"{}\" isn't \"minecraft:random_spread\" or \"minecraft:concentric_rings\"", p.r#type));
            return None;
        }
    };
    let [x, y, z] = p.locate_offset;
    Some(StructureSet {
        structures: structures.into_iter().map(|e| StructureSelectionEntry { structure: e.structure, weight: e.weight }).collect(),
        placement: StructurePlacement {
            salt: p.salt,
            frequency,
            frequency_reduction_method: method?,
            exclusion_zone: p.exclusion_zone.map(|z| ExclusionZone { other_set: z.other_set, chunk_count: z.chunk_count }),
            locate_offset: glam::IVec3::new(x, y, z),
            kind,
        },
    })
}

// ---- Templates: what a structure block saves ----

/// A template as Weld's checks need it, and as SteelMC reads it.
pub(crate) struct Template {
    pub data: TemplateData,
    /// Packed again, with 26.3's names.
    pub bytes: Vec<u8>,
    /// Loot tables its chests name.
    pub loot: Vec<Identifier>,
}

/// More than any building has: a file that unpacks to more is broken, or meant to be.
const LARGEST: u64 = 64 << 20;

pub(crate) fn template(bytes: &[u8], registry: &Registry, wrong: &mut Wrong) -> Option<Template> {
    let mut plain = Vec::new();
    if let Err(e) = flate2::read::GzDecoder::new(bytes).take(LARGEST + 1).read_to_end(&mut plain) {
        wrong.at("", format_args!("not a structure file (what a structure block saves): {e}"));
        return None;
    }
    if plain.len() as u64 > LARGEST {
        wrong.at("", "it unpacks to more than 64 MB");
        return None;
    }
    let mut root = match simdnbt::owned::read(&mut Cursor::new(&plain)) {
        Ok(nbt) if nbt.is_some() => nbt.unwrap().as_compound(),
        Ok(_) => {
            wrong.at("", "it's empty");
            return None;
        }
        Err(e) => {
            wrong.at("", format_args!("not a structure file (what a structure block saves): {e}"));
            return None;
        }
    };
    let before = wrong.0.len();
    let size = triple(&root, "size").unwrap_or_else(|| {
        wrong.at("size", "it isn't three numbers");
        [0; 3]
    });
    let states = palettes(&mut root, registry, wrong);
    let (jigsaws, loot) = blocks(&root, &states, registry, wrong);
    if wrong.0.len() > before {
        return None;
    }
    let mut again = Vec::new();
    BaseNbt::new("", root).write(&mut again);
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(&again).expect("writing to memory");
    Some(Template { data: TemplateData { size, jigsaws }, bytes: packed.finish().expect("writing to memory"), loot })
}

fn triple(nbt: &NbtCompound, name: &str) -> Option<[i32; 3]> {
    nbt.list(name)?.ints()?.get(..3)?.try_into().ok()
}

/// Checks the blocks a template names, puts 26.3's names on older files, and gives the turn of each that is a jigsaw (of
/// the first palette, as vanilla).
fn palettes(root: &mut NbtCompound, registry: &Registry, wrong: &mut Wrong) -> Vec<Option<JigsawOrientation>> {
    use simdnbt::owned::NbtList;

    let many = root.list("palette").is_none();
    let Some(list) = root.list_mut(if many { "palettes" } else { "palette" }) else {
        wrong.at("", "it has no `palette`");
        return Vec::new();
    };
    let mut all: Vec<&mut Vec<NbtCompound>> = Vec::new();
    match list {
        NbtList::Compound(one) if !many => all.push(one),
        NbtList::List(lists) if many => {
            for one in lists {
                if let NbtList::Compound(one) = one {
                    all.push(one);
                }
            }
        }
        _ => {}
    }
    if all.is_empty() {
        wrong.at("palette", "it isn't a list of blocks");
        return Vec::new();
    }
    let mut turns = Vec::new();
    let mut told = HashSet::new();
    for (n, palette) in all.into_iter().enumerate() {
        for entry in palette {
            for (old, new) in [("Name", "id"), ("Properties", "properties")] {
                if !entry.contains(new)
                    && let Some(tag) = entry.remove(old)
                {
                    entry.insert(new, tag);
                }
            }
            let name = entry.string("id").map(|s| s.to_str().into_owned()).unwrap_or_default();
            let mut say = |what: String| {
                if told.insert(what.clone()) {
                    wrong.at("palette", what);
                }
            };
            let block = name.parse::<Identifier>().ok().and_then(|key| registry.blocks.by_key(&key));
            let mut turn = None;
            match block {
                None => say(format!("there's no block \"{name}\" (a block that was renamed since the file was saved has to be saved again)")),
                Some(block) => {
                    for (key, value) in entry.compound("properties").into_iter().flat_map(NbtCompound::iter) {
                        let (key, value) = (key.to_str(), value.string().map(|v| v.to_str()).unwrap_or_default());
                        match block.properties.iter().find(|p| p.get_name() == key) {
                            None => say(format!("block \"{name}\" has no property \"{key}\"")),
                            Some(p) if !p.get_possible_value_names().contains(&&*value) => say(format!("block \"{name}\": \"{key}\" can't be \"{value}\"")),
                            Some(_) if key == "orientation" && name == "minecraft:jigsaw" => turn = JigsawOrientation::parse(&value),
                            Some(_) => {}
                        }
                    }
                    if name == "minecraft:jigsaw" && turn.is_none() {
                        say("a jigsaw block without its `orientation`".to_owned());
                    }
                }
            }
            if n == 0 {
                turns.push(turn);
            }
        }
    }
    turns
}

fn blocks(root: &NbtCompound, states: &[Option<JigsawOrientation>], registry: &Registry, wrong: &mut Wrong) -> (Vec<JigsawBlock>, Vec<Identifier>) {
    let (mut jigsaws, mut loot) = (Vec::new(), Vec::new());
    let list = root.list("blocks");
    let Some(blocks) = list.and_then(|l| l.compounds()) else {
        wrong.at("blocks", "it isn't a list of blocks");
        return (jigsaws, loot);
    };
    for block in blocks {
        let state = block.int("state").and_then(|s| usize::try_from(s).ok()).and_then(|s| states.get(s));
        let (Some(turn), Some(pos)) = (state, triple(block, "pos")) else {
            wrong.at("blocks", "one has no `pos`, or a `state` that isn't in the palette");
            return (jigsaws, loot);
        };
        let nbt = block.compound("nbt");
        if let Some(table) = nbt.and_then(|n| n.string("LootTable")).map(|t| t.to_str().into_owned()) {
            match table.parse::<Identifier>() {
                Ok(key) if !loot.contains(&key) => loot.push(key),
                Ok(_) => {}
                Err(_) => wrong.at("blocks", format_args!("the one at {pos:?} has \"{table}\" as its loot table, which isn't a name")),
            }
        }
        let Some(orientation) = *turn else { continue };
        let at = format!("the jigsaw block at {} {} {}", pos[0], pos[1], pos[2]);
        let Some(nbt) = nbt else {
            wrong.at(&at, "it has no settings");
            continue;
        };
        let mut name = |field: &str, or: &str| {
            let text = nbt.string(field).map_or_else(|| or.to_owned(), |s| s.to_str().into_owned());
            // SteelMC keeps the block only, without its properties; the block itself is placed from the file.
            text.parse::<Identifier>().or_else(|e| text.split('[').next().unwrap_or_default().parse().map_err(|_| e)).map_err(|e| wrong.at(&at, format_args!("{field}: {e}"))).ok()
        };
        let made = (name("name", "minecraft:empty"), name("target", "minecraft:empty"), name("pool", "minecraft:empty"), name("final_state", "minecraft:air"));
        let (Some(name), Some(target), Some(pool), Some(final_state)) = made else { continue };
        if registry.blocks.by_key(&final_state).is_none() {
            wrong.at(&at, format_args!("it turns into \"{final_state}\", which isn't a block"));
        }
        // As vanilla: without one, a jigsaw that looks sideways is aligned.
        let up = matches!(orientation.front_direction(), steel_utils::Direction::Up | steel_utils::Direction::Down);
        let joint = nbt.string("joint").map_or(if up { "rollable" } else { "aligned" }.to_owned(), |s| s.to_str().into_owned());
        let Some(joint) = wrong.one_of(&at, &joint, &[("rollable", JointType::Rollable), ("aligned", JointType::Aligned)]) else { continue };
        jigsaws.push(JigsawBlock {
            pos,
            orientation,
            name,
            target,
            pool,
            joint,
            final_state,
            selection_priority: nbt.int("selection_priority").unwrap_or(0),
            placement_priority: nbt.int("placement_priority").unwrap_or(0),
        });
    }
    jigsaws.sort_by_key(|j| (j.pos[1], j.pos[0], j.pos[2]));
    (jigsaws, loot)
}
