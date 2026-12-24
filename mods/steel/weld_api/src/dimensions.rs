//! Mods' dimensions (step9j.md): `reg.dimension("ruby_depths").land(Land::Overworld).biome("ruby_grove", 3).night().register()`.
//!
//! - **What it is**: a dimension type of its own, copied from the land's, and vanilla's file of it with what differs for the players. The
//!   sky's and fog's colours, and a day that stands still, are a *timeline*: those go over what biomes say, the dimension type under it.
//! - **Its world**: added to the default domain when the server reads `worlds.toml`, unless that lists it. Its seed is the default world's
//!   saved one mixed with the dimension's name.
//! - **When it goes**, moves, is renamed or starts over: `gone`.
//! - **Its land**: SteelMC's own generator of that land. `steel_worldgen::weld` has its biomes in a row of its own, found by the seed.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use rayon::ThreadPool;
use serde_json::{Map, Value, json};
use steel_registry::blocks::BlockRef;
use steel_registry::dimension_type::{BedRule, DimensionType, DimensionTypeRef, MonsterSpawnLightLevel};
use steel_registry::timeline::{Keyframe, KeyframeValue, Timeline, Track};
use steel_registry::vanilla_dimension_types::{OVERWORLD, THE_END, THE_NETHER};
use steel_registry::{RegistryExt as _, TaggedRegistryExt as _, vanilla_world_clocks};
use steel_utils::Identifier;
use steel_worldgen::biomes::obfuscate_biome_seed;
use steel_worldgen::weld::{self as gen_table, Row};

use crate::config::{ResolvedWorldConfig, ResolvedWorldsConfig};
use crate::server::Server;
use crate::world::World;
use crate::worldgen::generator::registry::{GeneratorOutput, ValidatedWorldGeneratorConfig, WorldGeneratorRegistry};

use super::Registrar;
use super::biomes::ground::Ground;
use super::data::enchantments::plain_nbt;
use super::data::tags;
use super::features::full;
use super::sounds::did_you_mean;

pub(crate) mod gone;
pub(crate) mod portal;
mod send;
pub(crate) mod went;
pub(crate) use send::{To, send};
#[path = "dimension.rs"]
mod words;
pub use words::{Always, DimensionSpec, Land, Portal};

const TYPES: &str = "dimension_type";
const TIMELINES: &str = "timeline";
const NOON: i64 = 6_000;
const MIDNIGHT: i64 = 18_000;

impl From<Land> for gen_table::Land {
    fn from(land: Land) -> Self {
        match land {
            Land::Overworld => Self::Overworld,
            Land::Nether => Self::Nether,
            Land::End => Self::End,
        }
    }
}

impl Land {
    /// SteelMC's generator, and vanilla's dimension type.
    const fn vanillas(self) -> (&'static str, DimensionTypeRef) {
        match self {
            Self::Overworld => ("overworld", &OVERWORLD),
            Self::Nether => ("the_nether", &THE_NETHER),
            Self::End => ("the_end", &THE_END),
        }
    }
}

/// A mod's dimension, named (`Registrar::dimension`): for `send` and `cmd.world(..)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModDimension(pub(crate) &'static str);

impl ModDimension {
    /// Its full name, `example_gems:ruby_depths`.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.0
    }
}

impl AsRef<str> for ModDimension {
    fn as_ref(&self) -> &str {
        self.0
    }
}

/// A dimension asked for in `register`, until the biomes are known.
#[derive(Debug, Clone)]
pub(crate) struct Asked {
    pub(crate) owner: &'static str,
    pub(crate) key: Identifier,
    pub(crate) spec: DimensionSpec,
    /// Its portal's block.
    pub(crate) portal: Option<BlockRef>,
}

/// One as registered.
#[derive(Debug)]
pub struct Dimension {
    pub owner: &'static str,
    pub key: Identifier,
    pub land: Land,
    pub kind: DimensionTypeRef,
    no_structures: bool,
    /// What its ground is made of, whatever the biome.
    pub(crate) ground: Option<Ground>,
    /// Its biomes, for the generators' crate.
    row: &'static Row,
    pub(crate) portal: Option<portal::Made>,
}

/// A dimension being added (`Registrar::dimension`).
#[must_use = "finish the dimension with .register()"]
pub struct DimensionBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    name: String,
    spec: DimensionSpec,
}

impl<'r, 'a> DimensionBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, name: name.to_owned(), spec: DimensionSpec::default() }
    }

    words::dimension_words!();

    /// A package's, collected on its side.
    pub(crate) fn spec(mut self, spec: DimensionSpec) -> Self {
        self.spec = spec;
        self
    }

    /// Adds the dimension, `<mod id>:<name>`.
    pub fn register(self) -> ModDimension {
        let Self { reg, name, spec } = self;
        let Some(key) = reg.own_key(&name) else { return ModDimension("") };
        let handle = ModDimension(Box::leak(key.to_string().into_boxed_str()));
        if reg.asked_dimensions.iter().any(|a| world_name(&a.key) == world_name(&key)) {
            reg.error(format_args!("dimension \"{key}\" is registered twice"));
            return handle;
        }
        for why in wrong(&spec) {
            reg.error(format_args!("dimension \"{key}\": {why}"));
        }
        let portal = spec.portal.as_ref().and_then(|_| portal::register(reg, &name));
        let owner = reg.owner;
        reg.asked_dimensions.push(Asked { owner, key, spec, portal });
        handle
    }
}

/// What can be seen without any registry.
fn wrong(spec: &DimensionSpec) -> Vec<String> {
    let mut out = Vec::new();
    if spec.land.is_none() {
        out.push("which land does it have? `.land(Land::Overworld)`, `Land::Nether` or `Land::End`".to_owned());
    }
    out.extend(spec.biomes.iter().filter(|(_, w)| !(1..=10_000).contains(w)).map(|(b, w)| format!("biome \"{b}\": a weight of {w} isn't 1 to 10000")));
    if spec.everywhere && spec.biomes.is_empty() {
        out.push("everywhere: which biomes? `.biome(\"..\", 1)`".to_owned());
    }
    if let Some(size) = spec.size.filter(|s| !(64..=4000).contains(s)) {
        out.push(format!("size: {size} blocks isn't 64 to 4000"));
    }
    if let Some(light) = spec.light.filter(|l| !(0.0..=1.0).contains(l)) {
        out.push(format!("light: {light} isn't 0.0 to 1.0"));
    }
    if let Some(scale) = spec.scale.filter(|s| !(0.001..=1000.0).contains(s)) {
        out.push(format!("scale: {scale} isn't 0.001 to 1000.0"));
    }
    for (what, rgb) in [("sky", spec.sky), ("fog", spec.fog)] {
        if let Some(rgb) = rgb.filter(|c| *c > 0xFF_FF_FF) {
            out.push(format!("{what}: {rgb:#x} isn't a colour, 0xRRGGBB"));
        }
    }
    if spec.always.is_some() && spec.no_sky {
        out.push("day() and night() need a sky; without one, `.light(..)` says how bright it is".to_owned());
    }
    if spec.always.is_some() && spec.land == Some(Land::Nether) {
        out.push("day() and night(): the Nether's land has a roof; `.light(..)` says how bright it is".to_owned());
    }
    out
}

// ---- Its description ----

/// One of vanilla's data files.
fn vanillas_file(folder: &str, name: &str) -> Option<Map<String, Value>> {
    let path = format!("data/minecraft/{folder}/{name}.json");
    let at = tags::VANILLA_DATA.binary_search_by(|(p, _)| (*p).cmp(path.as_str())).ok()?;
    serde_json::from_slice(tags::VANILLA_DATA[at].1).ok()
}

fn attributes(file: &mut Map<String, Value>) -> &mut Map<String, Value> {
    let it = file.entry("attributes").or_insert_with(|| json!({}));
    if !it.is_object() {
        *it = json!({});
    }
    it.as_object_mut().expect("just made one")
}

fn color(rgb: u32) -> Value {
    format!("#{rgb:06x}").into()
}

/// What players get: the land's file of vanilla, and what differs.
fn describe(spec: &DimensionSpec, land: Land, file: &mut Map<String, Value>, overworld: &Map<String, Value>, nether: &Map<String, Value>) {
    let of = |file: &Map<String, Value>, name: &str| file.get("attributes").and_then(|a| a.get(name)).cloned();
    let opened = land == Land::End && (spec.always.is_some() || spec.sky.is_some());
    file.insert("has_ender_dragon_fight".into(), false.into());
    if opened {
        // The End's sky is a picture over everything; this one has a colour, or a day.
        file.remove("skybox");
        attributes(file).retain(|name, _| !name.starts_with("minecraft:visual/"));
        for (name, value) in overworld.get("attributes").and_then(Value::as_object).into_iter().flatten() {
            if name.starts_with("minecraft:visual/") {
                attributes(file).insert(name.clone(), value.clone());
            }
        }
        if spec.clouds.is_none() {
            attributes(file).remove("minecraft:visual/cloud_color");
        }
    }
    if spec.no_sky {
        file.insert("has_skylight".into(), false.into());
        file.insert("skybox".into(), "none".into());
        file.insert("has_fixed_time".into(), true.into());
        attributes(file).insert("minecraft:visual/sky_light_factor".into(), 0.0.into());
    }
    if let Some(light) = spec.light {
        file.insert("ambient_light".into(), light.into());
        let grey = (10.0 + light * 245.0).round() as u32;
        attributes(file).insert("minecraft:visual/ambient_light_color".into(), color(grey * 0x01_01_01));
    }
    if let Some(clouds) = spec.clouds {
        let at = attributes(file);
        at.insert("minecraft:visual/cloud_color".into(), if clouds { "#ccffffff" } else { "#00000000" }.into());
        if clouds {
            at.entry("minecraft:visual/cloud_height").or_insert_with(|| of(overworld, "minecraft:visual/cloud_height").unwrap_or_else(|| 192.33.into()));
        }
    }
    if let Some(beds) = spec.beds {
        let from = if beds { overworld } else { nether };
        for name in ["minecraft:gameplay/bed_rule", "minecraft:gameplay/straw_bed_rule"] {
            if let Some(rule) = of(from, name) {
                attributes(file).insert(name.into(), rule);
            }
        }
    }
    if let Some(anchors) = spec.anchors {
        attributes(file).insert("minecraft:gameplay/respawn_anchor_works".into(), anchors.into());
    }
    if spec.water_evaporates {
        attributes(file).insert("minecraft:gameplay/water_evaporates".into(), true.into());
    }
    if let Some(scale) = spec.scale {
        file.insert("coordinate_scale".into(), scale.into());
    }
}

const fn bed_rule(rule: &BedRule) -> BedRule {
    BedRule { error_message_key: rule.error_message_key, error_message: rule.error_message, ..*rule }
}

/// The same for the server.
fn kind(spec: &DimensionSpec, key: Identifier, from: DimensionTypeRef, timelines: Option<&'static str>) -> DimensionType {
    let beds = |ours: &'static BedRule, works: fn(DimensionTypeRef) -> &'static BedRule| {
        bed_rule(match spec.beds {
            Some(true) => works(&OVERWORLD),
            Some(false) => works(&THE_NETHER),
            None => ours,
        })
    };
    DimensionType {
        key,
        // SteelMC has no day and no night at all in a dimension with a fixed time: ours has one of them.
        fixed_time: if spec.always.is_some() {
            None
        } else if spec.no_sky {
            THE_NETHER.fixed_time
        } else {
            from.fixed_time
        },
        has_skylight: from.has_skylight && !spec.no_sky,
        has_ceiling: from.has_ceiling,
        coordinate_scale: spec.scale.unwrap_or(from.coordinate_scale),
        min_y: from.min_y,
        height: from.height,
        logical_height: from.logical_height,
        infiniburn: from.infiniburn,
        ambient_light: spec.light.unwrap_or(from.ambient_light),
        default_clock: if spec.always.is_some() { Some(&vanilla_world_clocks::OVERWORLD) } else { from.default_clock },
        timelines,
        has_ender_dragon_fight: false,
        monster_spawn_light_level: match from.monster_spawn_light_level {
            MonsterSpawnLightLevel::Simple(level) => MonsterSpawnLightLevel::Simple(level),
            MonsterSpawnLightLevel::Complex { distribution_type, min_inclusive, max_inclusive } => {
                MonsterSpawnLightLevel::Complex { distribution_type, min_inclusive, max_inclusive }
            }
        },
        monster_spawn_block_light_limit: from.monster_spawn_block_light_limit,
        skybox: from.skybox,
        cardinal_light: from.cardinal_light,
        sky_color: from.sky_color,
        fog_color: from.fog_color,
        cloud_color: from.cloud_color,
        cloud_height: from.cloud_height,
        ambient_light_color: from.ambient_light_color,
        sky_light_color: from.sky_light_color,
        sky_light_factor: from.sky_light_factor,
        fog_start_distance: from.fog_start_distance,
        fog_end_distance: from.fog_end_distance,
        default_dripstone_particle: from.default_dripstone_particle,
        respawn_anchor_works: spec.anchors.unwrap_or(from.respawn_anchor_works),
        can_start_raid: from.can_start_raid,
        fast_lava: from.fast_lava,
        piglins_zombify: from.piglins_zombify,
        sky_light_level: from.sky_light_level,
        snow_golem_melts: from.snow_golem_melts,
        water_evaporates: spec.water_evaporates || from.water_evaporates,
        nether_portal_spawns_piglin: from.nether_portal_spawns_piglin,
        bed_rule: beds(&from.bed_rule, |t| &t.bed_rule),
        straw_bed_rule: beds(&from.straw_bed_rule, |t| &t.straw_bed_rule),
        // Only players hear these, and they get the file.
        mood_sound: None,
        background_music: None,
    }
}

/// Vanilla's day as it is at one moment, as tracks that stay there: `(attribute, how it goes over what's under it, value)`.
fn moment(day: &Map<String, Value>, at: i64) -> Vec<(String, Option<String>, Value)> {
    let mut out = Vec::new();
    for (name, track) in day.get("tracks").and_then(Value::as_object).into_iter().flatten() {
        let how = track.get("modifier").and_then(Value::as_str).map(str::to_owned);
        // The sun, the moon and the stars go round; everything else is level at noon and at midnight.
        let value = match name.as_str() {
            "minecraft:visual/sun_angle" | "minecraft:visual/star_angle" => Some(if at == NOON { 0.0.into() } else { 180.0.into() }),
            "minecraft:visual/moon_angle" => Some(if at == NOON { 180.0.into() } else { 0.0.into() }),
            _ => {
                let frames = track.get("keyframes").and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
                let ticks = |f: &&Value| f.get("ticks").and_then(Value::as_i64).unwrap_or(0);
                frames.iter().rfind(|f| ticks(f) <= at).or(frames.last()).and_then(|f| f.get("value")).cloned()
            }
        };
        if let Some(value) = value {
            out.push((name.clone(), how, value));
        }
    }
    out
}

/// A dimension's own timeline: its colours over the biomes', and its one time of the day.
fn tracks(spec: &DimensionSpec, day: &Map<String, Value>) -> Vec<(String, Option<String>, Value)> {
    let mut out = spec.always.map(|a| moment(day, if a == Always::Day { NOON } else { MIDNIGHT })).unwrap_or_default();
    for (name, rgb) in [("minecraft:visual/sky_color", spec.sky), ("minecraft:visual/fog_color", spec.fog)] {
        if let Some(rgb) = rgb {
            out.retain(|(n, ..)| n != name);
            out.push((name.to_owned(), None, color(rgb)));
        }
    }
    out
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_owned().into_boxed_str())
}

/// It for the server, and what players get.
fn timeline(key: Identifier, tracks: &[(String, Option<String>, Value)]) -> (Timeline, Value) {
    let mut sent = Map::new();
    let mut own = Vec::new();
    for (name, how, value) in tracks {
        let mut track = json!({ "keyframes": [{ "ticks": 0, "value": value }] });
        if let Some(how) = how {
            track["modifier"] = how.as_str().into();
        }
        sent.insert(name.clone(), track);
        let value = match value {
            Value::Bool(b) => KeyframeValue::Bool(*b),
            Value::String(s) => KeyframeValue::String(leak(s)),
            v => KeyframeValue::Float(v.as_f64().unwrap_or(0.0) as f32),
        };
        let keyframes = Box::leak(Box::new([Keyframe { ticks: 0, value }]));
        own.push(Track { name: leak(name), ease: None, modifier: how.as_deref().map(leak), keyframes });
    }
    let clock = &vanilla_world_clocks::OVERWORLD;
    let sent = json!({ "clock": clock.key.to_string(), "tracks": sent });
    (Timeline { key, clock, period_ticks: None, tracks: Box::leak(own.into_boxed_slice()), time_markers: &[] }, sent)
}

// ---- Registration ----

/// Which lands a biome is in because a dimension lists it, by the biome's name.
pub(crate) fn lands_of(asked: &[Asked]) -> BTreeMap<String, BTreeSet<gen_table::Land>> {
    let mut out: BTreeMap<String, BTreeSet<gen_table::Land>> = BTreeMap::new();
    for a in asked {
        let Some(land) = a.spec.land else { continue };
        for (biome, _) in &a.spec.biomes {
            if let Some(key) = full(a.owner, biome) {
                out.entry(key.to_string()).or_default().insert(land.into());
            }
        }
    }
    out
}

/// Leaves out what `.if_there()` allows to be missing.
fn only_there(reg: &Registrar<'_>, owner: &str, spec: &mut DimensionSpec) {
    let may_miss = std::mem::take(&mut spec.if_there);
    let biomes = &reg.registry.biomes;
    let blocks = &reg.registry.blocks;
    spec.biomes.retain(|(name, _)| !may_miss.contains(name) || full(owner, name).is_some_and(|k| biomes.by_key(&k).is_some()));
    // A name without a `:` is vanilla's for what's replaced, and the mod's own for what's there instead.
    let there = |of: &str, name: &String| {
        !may_miss.contains(name)
            || match name.strip_prefix('#') {
                Some(tag) => full(of, tag).is_some_and(|t| blocks.get_tag(&t).is_some()),
                None => full(of, name).is_some_and(|k| blocks.by_key(&k).is_some()),
            }
    };
    spec.replaces.retain(|(what, with)| there("minecraft", what) && there(owner, with));
}

/// Makes the dimensions, once the biomes are in their places.
pub(crate) fn apply(reg: &mut Registrar<'_>) {
    let asked = std::mem::take(&mut reg.asked_dimensions);
    for (old, new) in &reg.out.migrations.dimensions {
        let is = |key: &Identifier| asked.iter().any(|a| a.key == *key);
        if is(old) {
            reg.errors.push(format!("mod `{}`: migrate_rename: dimension \"{old}\" is still registered, so it can't be an old name", old.namespace));
        } else if !is(new) {
            reg.errors.push(format!("mod `{}`: migrate_rename: this mod has no dimension \"{new}\"", old.namespace));
        }
    }
    if asked.is_empty() {
        return;
    }
    let files = ["overworld", "the_nether", "the_end"].map(|name| vanillas_file(TYPES, name));
    let ([Some(overworld), Some(nether), Some(end)], Some(day)) = (files, vanillas_file(TIMELINES, "day")) else {
        reg.errors.push("Weld: vanilla's dimension files aren't where they were (SteelMC changed?), so no dimension can be made".to_owned());
        return;
    };
    // A renamed dimension's portals keep standing.
    for (old, new) in &reg.out.migrations.dimensions {
        if let Some(block) = asked.iter().find(|a| a.key == *new).and_then(|a| a.portal) {
            let old = Identifier::new(old.namespace.clone(), format!("{}_portal", old.path));
            reg.out.migrations.renames.push((old, block.key.clone()));
        }
    }
    for Asked { owner, key, mut spec, portal } in asked {
        only_there(reg, owner, &mut spec);
        let whose = format!("mod `{owner}`: dimension \"{key}\"");
        let Some(land) = spec.land else { continue }; // named already
        let row = super::biomes::row_of(reg, &whose, owner, &key, land.into(), &spec);
        let ground = super::biomes::ground::everywhere(reg, &whose, owner, &spec.replaces);
        let mut file = match land {
            Land::Overworld => overworld.clone(),
            Land::Nether => nether.clone(),
            Land::End => end.clone(),
        };
        reg.out.biomes.any_ground |= ground.is_some();
        describe(&spec, land, &mut file, &overworld, &nether);
        // The day and the moon where there are some, and ours: first its colours, then the night over them.
        let from = land.vanillas().1;
        let own = tracks(&spec, &day);
        let its: Vec<String> = if spec.always.is_some() || spec.no_sky {
            Vec::new()
        } else {
            let tag = from.timelines.and_then(|t| t.strip_prefix('#')).and_then(|t| t.parse::<Identifier>().ok());
            tag.and_then(|t| reg.registry.timelines.get_tag(&t)).into_iter().flatten().map(|t| t.key.to_string()).collect()
        };
        let mut timelines = from.timelines;
        let mut list = Vec::new();
        if !own.is_empty() {
            let (made, sent) = timeline(key.clone(), &own);
            reg.registry.timelines.register(Box::leak(Box::new(made)));
            reg.out.data.send(TIMELINES, key.clone(), plain_nbt(&sent));
            list.push(key.to_string());
        }
        if spec.always.is_some() {
            timelines = Some(leak(&key.to_string()));
            file.insert("default_clock".into(), vanilla_world_clocks::OVERWORLD.key.to_string().into());
            file.remove("has_fixed_time");
        } else if spec.no_sky {
            // No day: it's as dark as it is.
            timelines = None;
        }
        list.extend(its);
        file.insert("timelines".into(), list.into());
        let kind: DimensionTypeRef = Box::leak(Box::new(kind(&spec, key.clone(), from, timelines)));
        reg.registry.dimension_types.register(kind);
        reg.out.data.send(TYPES, key.clone(), plain_nbt(&Value::Object(file)));
        let portal = spec.portal.as_ref().zip(portal).and_then(|(asked, block)| portal::make(reg, &whose, owner, asked, block));
        reg.out.dimensions.push(Dimension { owner, key, land, kind, no_structures: spec.no_structures, ground, row, portal });
    }
    if reg.out.dimensions.iter().any(|d| d.portal.is_some()) {
        reg.registry.poi_types.build_state_index(&reg.registry.blocks);
    }
}

// ---- Its world ----

/// A world of a mod's dimension.
struct InWorld {
    world: Identifier,
    dimension: &'static Dimension,
}

/// This server's, and how the borders of their biomes lie (`biome_zoom_seed`), from when their generators are made.
static WORLDS: RwLock<Vec<InWorld>> = RwLock::new(Vec::new());
static BORDERS: RwLock<Vec<(i64, &'static Dimension)>> = RwLock::new(Vec::new());

fn dimensions() -> &'static [Dimension] {
    super::registered().map(|r| r.dimensions.as_slice()).unwrap_or_default()
}

fn one(key: &Identifier) -> Option<&'static Dimension> {
    dimensions().iter().find(|d| d.key == *key)
}

/// Its world's name inside a domain: SteelMC's have no `/` or `:`.
fn world_name(key: &Identifier) -> String {
    format!("{}.{}", key.namespace, key.path.replace('/', "."))
}

/// The seed of a dimension's land, from the default world's.
fn seed_of(seed: i64, key: &Identifier) -> i64 {
    gen_table::mix(seed.cast_unsigned() ^ super::biomes::number_of(key)).cast_signed()
}

/// The default world's seed: what its `level.toml` says, when there is one.
fn saved_seed(root: &Path, world: &ResolvedWorldConfig) -> i64 {
    let storage = world.storage.config_value();
    let dir = match storage.get("path").and_then(|p| p.as_str()) {
        Some(path) => root.join(path),
        None => root.join(&world.domain).join("worlds").join(&world.name),
    };
    let saved = std::fs::read_to_string(dir.join("level.toml")).ok().and_then(|text| text.parse::<toml::Table>().ok());
    saved.and_then(|t| t.get("seed").and_then(toml::Value::as_integer)).unwrap_or(world.seed)
}

/// Hook (`after` `validate_and_resolve`, when the server starts): the mods' dimensions get their worlds and seeds.
pub(crate) fn worlds(result: &mut Result<ResolvedWorldsConfig, String>) {
    let Ok(config) = result else { return };
    let domains: Vec<String> = config.domains.iter().map(|d| d.name.clone()).collect();
    let found = gone::rename_folders(&config.save_path, &domains).and_then(|()| {
        let found = add_worlds(dimensions(), config, &gone::salts(&config.save_path));
        gone::check_lands(&config.save_path, &found).map(|()| found)
    });
    match found {
        Ok(found) => {
            *WORLDS.write().unwrap_or_else(PoisonError::into_inner) = found;
            BORDERS.write().unwrap_or_else(PoisonError::into_inner).clear();
        }
        Err(why) => *result = Err(why),
    }
}

fn add_worlds(dimensions: &'static [Dimension], config: &mut ResolvedWorldsConfig, salts: &BTreeMap<String, i64>) -> Vec<InWorld> {
    // An admin's `reset --new-seed` asks for other hills.
    let seed_of = |seed: i64, key: &Identifier| seed_of(seed ^ salts.get(&key.to_string()).copied().unwrap_or(0), key);
    let mut found = Vec::new();
    let mut added = Vec::new();
    for domain in &mut config.domains {
        let Some(main) = config.worlds.iter().find(|w| w.key == domain.default_world).cloned() else { continue };
        let main_seed = saved_seed(&config.save_path, &main);
        for d in dimensions {
            let mut listed = false;
            for w in config.worlds.iter_mut().filter(|w| w.domain == domain.name && w.generator == d.key) {
                listed = true;
                // A seed of its own in `worlds.toml` counts; without one it has the domain's, and so has the default world.
                w.seed = seed_of(if w.seed == main.seed { main_seed } else { w.seed }, &d.key);
                found.push(InWorld { world: w.key.clone(), dimension: d });
            }
            if listed || domain.name != config.default_domain {
                continue;
            }
            let name = world_name(&d.key);
            let key = Identifier::new(domain.name.clone(), name.clone());
            if domain.worlds.contains(&key) {
                log::warn!("[Weld API] mod `{}`: worlds.toml has a world \"{name}\" of its own, so the dimension {} gets none", d.owner, d.key);
                continue;
            }
            domain.worlds.push(key.clone());
            found.push(InWorld { world: key.clone(), dimension: d });
            added.push(ResolvedWorldConfig {
                key,
                name,
                generator: d.key.clone(),
                generator_config: plain_config(d.key.clone()),
                seed: seed_of(main_seed, &d.key),
                nether_portal_target: None,
                end_portal_target: None,
                // Where the default world is kept by a path of its own, two worlds can't share it.
                storage: match main.storage.config_value().get("path") {
                    Some(_) => crate::config::StorageSelection { config: None, ..main.storage.clone() },
                    None => main.storage.clone(),
                },
                ..main.clone()
            });
        }
    }
    config.worlds.extend(added);
    found
}

/// The setup of a generator that takes none, as the lands' own.
fn plain_config(generator: Identifier) -> ValidatedWorldGeneratorConfig {
    static OVERWORLDS: LazyLock<ValidatedWorldGeneratorConfig> = LazyLock::new(|| {
        let made = WorldGeneratorRegistry::new_with_builtins()
            .and_then(|all| all.validate_config(&Identifier::vanilla_static("overworld"), &toml::Value::Table(toml::Table::new())));
        made.expect("SteelMC's overworld takes an empty setup")
    });
    let mut config = OVERWORLDS.clone();
    config.generator = generator;
    config
}

/// Hook (`head` on `WorldGeneratorRegistry::validate_config`): `generator = "example_gems:ruby_depths"` in `worlds.toml`.
pub(crate) fn validate(_: &WorldGeneratorRegistry, key: &mut &Identifier, config: &mut &toml::Value) -> Option<Result<ValidatedWorldGeneratorConfig, String>> {
    let d = one(key)?;
    if config.as_table().is_none_or(|t| !t.is_empty()) {
        return Some(Err(format!("{} takes no config: the mod says what it's like", d.key)));
    }
    Some(Ok(plain_config(d.key.clone())))
}

/// Hook (`head` on `fixed_generator_dimension_type`).
pub(crate) fn kind_of(generator: &mut &Identifier) -> Option<DimensionTypeRef> {
    one(generator).map(|d| d.kind)
}

/// Hook (`head` on `WorldGeneratorRegistry::create`): the land's own generator, with our biomes and type.
pub(crate) fn create(
    generators: &WorldGeneratorRegistry,
    path: &mut Option<&Path>,
    config: &mut &ValidatedWorldGeneratorConfig,
    seed: &mut i64,
    pool: &mut Arc<ThreadPool>,
) -> Option<Result<GeneratorOutput, String>> {
    Some(generate(generators, one(&config.generator)?, *path, *seed, pool))
}

fn generate(generators: &WorldGeneratorRegistry, d: &'static Dimension, path: Option<&Path>, seed: i64, pool: &Arc<ThreadPool>) -> Result<GeneratorOutput, String> {
    gen_table::add_dimension(d.land.into(), seed.cast_unsigned(), d.row);
    BORDERS.write().unwrap_or_else(PoisonError::into_inner).push((obfuscate_biome_seed(seed), d));
    let land = plain_config(Identifier::vanilla_static(d.land.vanillas().0));
    let make = || generators.create(path, &land, seed, Arc::clone(pool));
    let made = if d.no_structures { gen_table::without_structures(make) } else { make() };
    made.map(|out| GeneratorOutput { dimension_type: d.kind, ..out })
}

/// The ground of the dimension whose biome borders lie like this.
pub(crate) fn ground_of(borders: i64) -> Option<&'static Ground> {
    BORDERS.read().unwrap_or_else(PoisonError::into_inner).iter().find(|(b, _)| *b == borders).and_then(|(_, d)| d.ground.as_ref())
}

/// Hook (`tail` on `World::can_have_weather`): the End's land has none, whatever its sky.
pub(crate) fn weather(world: &World, has: &mut bool) {
    if *has && one(&world.dimension_type.key).is_some_and(|d| d.land == Land::End) {
        *has = false;
    }
}

// ---- Its name ----

/// What mods and players call a world: a mod's dimension by its name, another by its key.
pub(crate) fn name_of(world: &World) -> String {
    name_of_key(&world.key)
}

fn name_of_key(world: &Identifier) -> String {
    of_world(world).map_or(world, |d| &d.key).to_string()
}

/// The mod's dimension a world is.
fn of_world(world: &Identifier) -> Option<&'static Dimension> {
    let worlds = WORLDS.read().unwrap_or_else(PoisonError::into_inner);
    worlds.iter().find(|w| w.world == *world).map(|w| w.dimension)
}

/// A world by either name; a dimension that is in several domains, the one in `domain`, or else the default one.
pub(crate) fn find(server: &Server, name: &str, domain: Option<&str>) -> Option<Arc<World>> {
    let key: Identifier = name.parse().ok()?;
    if let Some(world) = server.worlds.get(&key) {
        return Some(Arc::clone(world));
    }
    let worlds = WORLDS.read().unwrap_or_else(PoisonError::into_inner);
    let mut its = worlds.iter().filter(|w| w.dimension.key == key).filter_map(|w| server.worlds.get(&w.world));
    match domain {
        Some(domain) => its.find(|w| w.domain() == domain).cloned(),
        None => its.next().cloned(),
    }
}

/// Every world's name, for a message or a list to choose from.
pub(crate) fn names(server: &Server, domain: &str) -> Vec<Identifier> {
    server.worlds.worlds_in_domain(domain).iter().filter_map(|w| name_of(w).parse().ok()).collect()
}

/// There's no such world: what is meant?
pub(crate) fn no_world(server: &Server, name: &str, domain: &str) -> String {
    let known = names(server, domain);
    format!("there's no dimension \"{name}\"{}", did_you_mean(name, known.iter()))
}

#[cfg(test)]
mod tests;
