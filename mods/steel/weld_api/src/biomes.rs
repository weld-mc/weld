//! Mods' biomes (step9j.md): `reg.biome("ruby_grove").copy_of("minecraft:birch_forest").instead_of("#minecraft:is_forest", 0.1).register()`.
//!
//! - **What it is**: vanilla's own file of the copied biome, the calls over it, and `data/<mod>/worldgen/biome/<name>.json` over both, field
//!   by field. SteelMC gets its `Biome` from that; players get the file itself, as SteelMC's own way of sending a biome leaves things out.
//! - **Where it is**: `steel_worldgen::weld` has a table per land, and asks it for every place SteelMC chose a biome for.
//! - **What grows there**: SteelMC sorts vanilla's features as ever; ours get their lists afterwards (`features::more_features`).
//! - **The ground** follows SteelMC's rules for the copied biome (or `surface_of`'s): they know biomes by their numbers, so ours is asked for
//!   as that one. `ground.rs` lays the mod's own over it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::OnceLock;

use serde_json::{Map, Value, json};
use steel_registry::biome::{
    AdditionsSound, Biome, BiomeEffects, BiomeRef, GrassColorModifier, MoodSound, Music, Particle, ParticleOptions, TemperatureModifier, WeightedMusic,
};
use steel_registry::feature::PlacedFeatureEntryRef;
use steel_registry::particle_type::SimpleParticleOptions;
use steel_registry::sound_event::SoundEventRef;
use steel_registry::weld_names::Of;
use steel_registry::{REGISTRY, Registry, RegistryEntry as _, RegistryExt as _, TaggedRegistryExt as _};
use steel_utils::{DowncastType as _, Identifier};
use steel_worldgen::weld::{Land, Mixed, Place, Row, Rows};

use crate::entity::EntityRegistry;
use crate::worldgen::spawn::{SpawnCount, WorldgenCreatureSpawn};

use super::Registrar;
use super::data::{DataFile, World, tags};
use super::features::{Step, collect, full};
use super::sounds::did_you_mean;

pub(super) mod ground;
pub(crate) use ground::{borders as ground_borders, lay as lay_ground};
#[path = "biome.rs"]
mod words;
pub use words::{BiomeSpec, Colored};

/// What vanilla's file folder is called, and the registry.
pub(crate) const FOLDER: &str = "worldgen/biome";
const MUSIC: &str = "minecraft:audio/background_music";
const SOUNDS: &str = "minecraft:audio/ambient_sounds";
const PARTICLES: &str = "minecraft:visual/ambient_particles";
const MOBS: &str = "minecraft:gameplay/natural_mob_spawns";
/// The attributes of gameplay a player's game knows; it knows all `visual/` and `audio/` ones.
const SENT: [&str; 5] = ["sky_light_level", "water_evaporates", "fast_lava", "piglins_zombify", "creaking_active"];
const LANDS: [(Land, &str); 3] = [(Land::Overworld, "is_overworld"), (Land::Nether, "is_nether"), (Land::End, "is_end")];
/// Vanilla's cave biomes: `in_caves` leaves them.
const CAVES: [&str; 4] = ["lush_caves", "dripstone_caves", "sulfur_caves", "deep_dark"];

/// A mod's biome, named (`Registrar::biome`): for `migrate_rename`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModBiome(pub(crate) &'static str);

impl ModBiome {
    /// Its full name, `example_gems:ruby_grove`.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        self.0
    }
}

/// A biome asked for in `register`, until the files are read.
pub(crate) struct Asked {
    owner: &'static str,
    key: Identifier,
    spec: BiomeSpec,
}

/// One as registered.
#[derive(Debug)]
pub struct Made {
    pub owner: &'static str,
    pub key: Identifier,
    pub id: usize,
    pub base: Identifier,
    /// The one whose ground SteelMC lays there (`surface_of`).
    surface: usize,
    /// Its own ground, over that.
    ground: Option<ground::Ground>,
    spec: BiomeSpec,
    /// Its animals for new land, by its data.
    creatures: Vec<Creature>,
    pub lands: Vec<Land>,
    /// Its features, by step.
    pub features: Vec<Vec<PlacedFeatureEntryRef>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Creature {
    mob: Identifier,
    weight: i32,
    group: (i32, i32),
    /// A call named it, so its absence is worth a word.
    asked: bool,
}

/// What registration made, for the hooks.
#[derive(Debug, Default)]
pub struct Biomes {
    pub made: Vec<Made>,
    /// The land of each of vanilla's, by number.
    lands: Vec<Option<Land>>,
    /// Whether any has ground of its own.
    pub(super) any_ground: bool,
}

/// A biome being added (`Registrar::biome`).
#[must_use = "finish the biome with .register()"]
pub struct BiomeBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    name: String,
    spec: BiomeSpec,
}

impl<'r, 'a> BiomeBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, name: name.to_owned(), spec: BiomeSpec::default() }
    }

    words::biome_words!();

    /// A package's, collected on its side.
    pub(crate) fn spec(mut self, spec: BiomeSpec) -> Self {
        self.spec = spec;
        self
    }

    /// Adds the biome, `<mod id>:<name>`.
    pub fn register(self) -> ModBiome {
        let Self { reg, name, spec } = self;
        let Some(key) = reg.own_key(&name) else { return ModBiome("") };
        let handle = ModBiome(Box::leak(key.to_string().into_boxed_str()));
        if reg.asked_biomes.iter().any(|a| a.key == key) {
            reg.error(format_args!("biome \"{key}\" is registered twice"));
            return handle;
        }
        for why in wrong(&spec) {
            reg.error(format_args!("biome \"{key}\": {why}"));
        }
        let owner = reg.owner;
        reg.asked_biomes.push(Asked { owner, key, spec });
        handle
    }
}

/// What can be seen without any registry.
fn wrong(spec: &BiomeSpec) -> Vec<String> {
    let mut out = Vec::new();
    let whole = |v: f32| (0.0..=1.0).contains(&v);
    if spec.base.is_none() {
        out.push("a copy of which biome? `.copy_of(\"minecraft:plains\")`: what isn't said is as there".to_owned());
    }
    for (biome, share) in &spec.instead_of {
        if !whole(*share) {
            out.push(format!("instead_of \"{biome}\": a share of {share} isn't 0.0 to 1.0"));
        }
    }
    if let Some(share) = spec.in_caves.filter(|s| !whole(*s)) {
        out.push(format!("in_caves: a share of {share} isn't 0.0 to 1.0"));
    }
    for (dimension, share) in spec.in_caves_of.iter().filter(|(_, s)| !whole(*s)) {
        out.push(format!("in_caves_of \"{dimension}\": a share of {share} isn't 0.0 to 1.0"));
    }
    if !(64..=4000).contains(&spec.size) {
        out.push(format!("size: {} blocks isn't 64 to 4000", spec.size));
    }
    if let Some(t) = spec.temperature.filter(|t| !(-2.0..=2.0).contains(t)) {
        out.push(format!("temperature: {t} isn't -2.0 to 2.0"));
    }
    if let Some(d) = spec.downfall.filter(|d| !whole(*d)) {
        out.push(format!("downfall: {d} isn't 0.0 to 1.0"));
    }
    for (what, layer) in [("ground", &spec.ground), ("sea_floor", &spec.sea_floor)] {
        if let Some((.., deep)) = layer.as_ref().filter(|(.., deep)| *deep > 32) {
            out.push(format!("{what}: {deep} blocks deep isn't 0 to 32"));
        }
    }
    out.extend(spec.colors.iter().filter(|(_, c)| *c > 0xFF_FF_FF).map(|(of, c)| format!("{of:?}: {c:#x} isn't a colour, 0xRRGGBB")));
    if let Some((name, chance)) = spec.particles.as_ref().filter(|(_, c)| !whole(*c)) {
        out.push(format!("particles \"{name}\": a chance of {chance} isn't 0.0 to 1.0"));
    }
    for (mob, weight, (least, most)) in &spec.creatures {
        if !(1..=10_000).contains(weight) {
            out.push(format!("creature \"{mob}\": a weight of {weight} isn't 1 to 10000"));
        }
        if *least == 0 || least > most || *most > 64 {
            out.push(format!("creature \"{mob}\": a group of {least} to {most}; at least 1, the lowest first, at most 64"));
        }
    }
    out
}

// ---- Its description ----

/// Vanilla's file of one of its biomes.
fn vanillas_file(key: &Identifier) -> Option<Map<String, Value>> {
    let path = format!("data/{}/{FOLDER}/{}.json", key.namespace, key.path);
    let at = tags::VANILLA_DATA.binary_search_by(|(p, _)| (*p).cmp(path.as_str())).ok()?;
    serde_json::from_slice(tags::VANILLA_DATA[at].1).ok()
}

/// A part of the file that is an object, made where it's missing.
fn part<'m>(file: &'m mut Map<String, Value>, name: &str) -> &'m mut Map<String, Value> {
    let it = file.entry(name).or_insert_with(|| json!({}));
    if !it.is_object() {
        *it = json!({});
    }
    it.as_object_mut().expect("just made one")
}

/// The calls, over the copied biome's file.
fn describe(owner: &str, file: &mut Map<String, Value>, spec: &BiomeSpec) {
    if let Some(rain) = spec.rain {
        file.insert("has_precipitation".into(), rain.into());
    }
    if let Some(t) = spec.temperature {
        file.insert("temperature".into(), t.into());
        file.remove("temperature_modifier");
    }
    if let Some(d) = spec.downfall {
        file.insert("downfall".into(), d.into());
    }
    let own = |name: &str| if name.contains(':') { name.to_owned() } else { format!("{owner}:{name}") };
    for (of, rgb) in &spec.colors {
        let (at, name) = match of {
            Colored::Sky => ("attributes", "minecraft:visual/sky_color"),
            Colored::Fog => ("attributes", "minecraft:visual/fog_color"),
            Colored::WaterFog => ("attributes", "minecraft:visual/water_fog_color"),
            Colored::Water => ("effects", "water_color"),
            Colored::Grass => ("effects", "grass_color"),
            Colored::Leaves => ("effects", "foliage_color"),
            Colored::DryLeaves => ("effects", "dry_foliage_color"),
        };
        part(file, at).insert(name.into(), format!("#{rgb:06x}").into());
        if *of == Colored::Grass {
            // The dark forest and the swamp mix their own into it.
            part(file, "effects").remove("grass_color_modifier");
        }
    }
    if let Some(music) = &spec.music {
        let attributes = part(file, "attributes");
        attributes.insert(MUSIC.into(), json!({ "default": { "sound": own(music), "min_delay": 12000, "max_delay": 24000 } }));
        attributes.remove("minecraft:audio/music_volume");
    }
    if let Some(hum) = &spec.hum {
        let sounds = part(part(file, "attributes"), SOUNDS);
        sounds.insert("loop".into(), own(hum).into());
        // The overworld's cave sounds are lost to a biome that says anything here.
        sounds.entry("mood").or_insert_with(|| json!({ "sound": "minecraft:ambient.cave", "tick_delay": 6000, "block_search_extent": 8, "offset": 2.0 }));
    }
    if let Some((particle, chance)) = &spec.particles {
        part(file, "attributes").insert(PARTICLES.into(), json!([{ "particle": { "type": own(particle) }, "probability": chance }]));
    }
    if spec.no_creatures || !spec.creatures.is_empty() {
        let spawns = part(part(file, "attributes"), MOBS);
        spawns.entry("modifier").or_insert_with(|| "overlay".into());
        let groups = part(part(spawns, "argument"), "spawns_by_category");
        if spec.no_creatures {
            groups.remove("creature");
        }
        if !spec.creatures.is_empty()
            && let Some(list) = groups.entry("creature").or_insert_with(|| json!([])).as_array_mut()
        {
            list.extend(spec.creatures.iter().map(|(mob, weight, (least, most))| {
                let count = json!({ "type": "minecraft:uniform", "min_inclusive": least, "max_inclusive": most });
                json!({ "type": if mob.contains(':') { mob.clone() } else { format!("minecraft:{mob}") }, "weight": weight, "count": count })
            }));
        }
    }
    if let Some(steps) = file.entry("features").or_insert_with(|| json!([])).as_array_mut() {
        for (feature, step) in &spec.features {
            let feature = own(feature);
            for list in steps.iter_mut().filter_map(Value::as_array_mut) {
                list.retain(|f| f.as_str() != Some(&feature));
            }
            let Some(step) = step else { continue };
            while steps.len() <= *step as usize {
                steps.push(json!([]));
            }
            if let Some(list) = steps[*step as usize].as_array_mut() {
                list.push(feature.into());
            }
        }
    }
}

/// The mod's file, over what's there: whole fields, and in `effects` and `attributes` each one's own.
fn lay_over(file: &mut Map<String, Value>, own: Map<String, Value>) {
    for (name, value) in own {
        match value {
            Value::Object(fields) if name == "effects" || name == "attributes" => part(file, &name).extend(fields),
            value => {
                file.insert(name, value);
            }
        }
    }
}

/// A biome's file, read for the server. Mistakes are collected, each with its place in the file.
struct Reader<'r> {
    registry: &'r Registry,
    wrong: Vec<String>,
}

impl Reader<'_> {
    fn number(&mut self, v: Option<&Value>, at: &str) -> f32 {
        v.and_then(Value::as_f64).map(|n| n as f32).unwrap_or_else(|| {
            self.wrong.push(format!("{at}: must be a number"));
            0.0
        })
    }

    fn whole(&mut self, v: Option<&Value>, at: &str) -> i32 {
        v.and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).unwrap_or_else(|| {
            self.wrong.push(format!("{at}: must be a whole number"));
            0
        })
    }

    fn color(&mut self, v: Option<&Value>, at: &str) -> Option<i32> {
        let v = v?;
        let found = match v {
            Value::String(s) => s.strip_prefix('#').filter(|h| h.len() == 6).and_then(|h| i32::from_str_radix(h, 16).ok()),
            v => v.as_i64().and_then(|n| i32::try_from(n).ok()),
        };
        if found.is_none() {
            self.wrong.push(format!("{at}: {v} isn't a colour, \"#rrggbb\""));
        }
        found
    }

    fn sound(&mut self, v: Option<&Value>, at: &str) -> Option<SoundEventRef> {
        let name = v?.as_str().unwrap_or_default();
        let sounds = &self.registry.sound_events;
        let found = name.parse::<Identifier>().ok().and_then(|k| sounds.by_key(&k));
        if found.is_none() {
            self.wrong.push(format!("{at}: there's no sound \"{name}\"{}", did_you_mean(name, sounds.iter().map(|(_, s)| &s.key))));
        }
        found
    }

    fn biome(&mut self, key: &Identifier, file: &Map<String, Value>) -> Biome {
        let nothing = Map::new();
        let inside = |name: &str| file.get(name).and_then(Value::as_object).unwrap_or(&nothing);
        let (attributes, effects) = (inside("attributes"), inside("effects"));
        let temperature_modifier = match file.get("temperature_modifier").and_then(Value::as_str) {
            Some("frozen") => TemperatureModifier::Frozen,
            None | Some("none") => TemperatureModifier::None,
            Some(other) => {
                self.wrong.push(format!("temperature_modifier: \"{other}\" is not none or frozen"));
                TemperatureModifier::None
            }
        };
        let grass_color_modifier = match effects.get("grass_color_modifier").and_then(Value::as_str) {
            Some("dark_forest") => GrassColorModifier::DarkForest,
            Some("swamp") => GrassColorModifier::Swamp,
            None | Some("none") => GrassColorModifier::None,
            Some(other) => {
                self.wrong.push(format!("effects.grass_color_modifier: \"{other}\" is not none, dark_forest or swamp"));
                GrassColorModifier::None
            }
        };
        let sounds = attributes.get(SOUNDS);
        let of_sound = |name: &str| sounds.and_then(|s| s.get(name));
        let additions_sound = of_sound("additions").and_then(|a| {
            let sound = self.sound(a.get("sound"), "ambient_sounds.additions")?;
            Some(AdditionsSound { sound, tick_chance: a.get("tick_chance").and_then(Value::as_f64).unwrap_or(0.0) })
        });
        let mood_sound = of_sound("mood").and_then(|m| {
            let at = "ambient_sounds.mood";
            let sound = self.sound(m.get("sound"), at)?;
            let (tick_delay, block_search_extent) = (self.whole(m.get("tick_delay"), at), self.whole(m.get("block_search_extent"), at));
            Some(MoodSound { sound, tick_delay, block_search_extent, offset: m.get("offset").and_then(Value::as_f64).unwrap_or(0.0) })
        });
        // The game's own words for the rest; every sound it names has to be there, or players are thrown out.
        for when in ["creative", "underwater"] {
            self.sound(attributes.get(MUSIC).and_then(|m| m.get(when)).and_then(|m| m.get("sound")), "background_music");
        }
        let music = attributes.get(MUSIC).and_then(|m| m.get("default")).and_then(|m| {
            let sound = self.sound(m.get("sound"), "background_music")?;
            let (max_delay, min_delay) = (self.whole(m.get("max_delay"), "background_music"), self.whole(m.get("min_delay"), "background_music"));
            Some(vec![WeightedMusic { data: Music { replace_current_music: false, max_delay, min_delay, sound }, weight: 1 }])
        });
        let particle = attributes.get(PARTICLES).and_then(Value::as_array).and_then(|l| l.first()).and_then(|p| {
            let particle_type = p.pointer("/particle/type")?.as_str()?.parse().ok()?;
            Some(Particle { options: ParticleOptions { particle_type }, probability: self.number(p.get("probability"), "ambient_particles") })
        });
        let effects = BiomeEffects {
            // SteelMC's own numbers for a biome that doesn't say; the game doesn't get them from here.
            fog_color: self.color(attributes.get("minecraft:visual/fog_color"), "fog_color").unwrap_or(12_638_463),
            sky_color: self.color(attributes.get("minecraft:visual/sky_color"), "sky_color").unwrap_or(8_103_167),
            water_color: self.color(effects.get("water_color"), "effects.water_color").unwrap_or(0x3f_76_e4),
            water_fog_color: self.color(attributes.get("minecraft:visual/water_fog_color"), "water_fog_color").unwrap_or(329_011),
            foliage_color: self.color(effects.get("foliage_color"), "effects.foliage_color"),
            grass_color: self.color(effects.get("grass_color"), "effects.grass_color"),
            dry_foliage_color: self.color(effects.get("dry_foliage_color"), "effects.dry_foliage_color"),
            grass_color_modifier,
            music,
            ambient_sound: self.sound(of_sound("loop"), "ambient_sounds.loop"),
            additions_sound,
            mood_sound,
            particle,
        };
        let carvers = match file.get("carvers") {
            Some(Value::Array(all)) => self.names(all, "carvers"),
            Some(one) => self.names(std::slice::from_ref(one), "carvers"),
            None => Vec::new(),
        };
        let mut features = Vec::new();
        for (step, list) in file.get("features").and_then(Value::as_array).into_iter().flatten().enumerate() {
            let list = list.as_array().map(Vec::as_slice).unwrap_or_default();
            features.push(self.names(list, &format!("features, step {step}")));
        }
        Biome {
            key: key.clone(),
            has_precipitation: file.get("has_precipitation").and_then(Value::as_bool).unwrap_or(true),
            temperature: self.number(file.get("temperature"), "temperature"),
            downfall: self.number(file.get("downfall"), "downfall"),
            temperature_modifier,
            effects,
            creature_spawn_probability: 0.0,
            creature_world_gen_spawn_probability: attributes
                .get("minecraft:gameplay/creature_world_gen_spawn_probability")
                .map(|p| self.number(Some(p), "creature_world_gen_spawn_probability")),
            spawners: Default::default(),
            spawn_costs: Default::default(),
            carvers,
            features,
            id: OnceLock::new(),
        }
    }

    fn names(&mut self, list: &[Value], at: &str) -> Vec<Identifier> {
        let mut out = Vec::new();
        for v in list {
            match v.as_str().and_then(|s| s.parse().ok()) {
                Some(name) => out.push(name),
                None => self.wrong.push(format!("{at}: {v} isn't a name")),
            }
        }
        out
    }

    /// The animals that come with new land; SteelMC knows no others by biome.
    fn creatures(&mut self, file: &Map<String, Value>) -> Vec<Creature> {
        let at = format!("/attributes/{}/argument/spawns_by_category/creature", MOBS.replace('/', "~1"));
        let file = Value::Object(file.clone());
        let mut out = Vec::new();
        for c in file.pointer(&at).and_then(Value::as_array).into_iter().flatten() {
            let name = c.get("type").and_then(Value::as_str).unwrap_or_default();
            let kinds = &self.registry.entity_types;
            let Some(mob) = name.parse::<Identifier>().ok().filter(|k| kinds.by_key(k).is_some()) else {
                self.wrong.push(format!("creature: there's no mob \"{name}\"{}", did_you_mean(name, kinds.iter().map(|(_, t)| &t.key))));
                continue;
            };
            if mob.namespace != Identifier::VANILLA_NAMESPACE {
                self.wrong.push(format!("creature: \"{mob}\" is a mod's: its own registration says where it comes, `.spawn(Spawn::in_biomes(\"..\").in_new_chunks(2.0))`"));
                continue;
            }
            let count = c.get("count");
            let group = match count {
                Some(Value::Object(range)) => (self.whole(range.get("min_inclusive"), "creature: count"), self.whole(range.get("max_inclusive"), "creature: count")),
                one => {
                    let n = self.whole(one, "creature: count");
                    (n, n)
                }
            };
            let weight = c.get("weight").and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).unwrap_or(1).max(0);
            out.push(Creature { mob, weight, group, asked: false });
        }
        out
    }
}

/// What a player's game reads of it: the climate, the colours, and the attributes it knows.
fn for_players(file: &Map<String, Value>) -> Value {
    let mut out = Map::new();
    for name in ["has_precipitation", "temperature", "temperature_modifier", "downfall", "effects"] {
        if let Some(v) = file.get(name) {
            out.insert(name.into(), v.clone());
        }
    }
    let known = |name: &str| {
        let name = name.strip_prefix("minecraft:").unwrap_or(name);
        name.starts_with("visual/") || name.starts_with("audio/") || name.strip_prefix("gameplay/").is_some_and(|n| SENT.contains(&n))
    };
    let attributes = file.get("attributes").and_then(Value::as_object);
    let attributes: Map<String, Value> = attributes.into_iter().flatten().filter(|(k, _)| known(k)).map(|(k, v)| (k.clone(), v.clone())).collect();
    out.insert("attributes".into(), Value::Object(attributes));
    Value::Object(out)
}

/// The land a vanilla biome is in.
fn land_of(registry: &Registry, id: usize) -> Option<Land> {
    let biome = registry.biomes.by_id(id)?;
    LANDS.iter().find(|(_, tag)| registry.biomes.is_in_tag(biome, &Identifier::vanilla_static(tag))).map(|(land, _)| *land)
}

/// Makes the biomes, after the other world files and before the tags, which name them.
pub(crate) fn apply(reg: &mut Registrar<'_>, files: &[DataFile]) {
    let mods: Vec<&str> = reg.out.mods.clone();
    let mut own = collect(reg, &mods, files, World::Biome, |_, _| true);
    let vanilla = reg.registry.biomes.len();
    reg.out.biomes.lands = (0..vanilla).map(|id| land_of(reg.registry, id)).collect();
    for Asked { owner, key, spec } in std::mem::take(&mut reg.asked_biomes) {
        let whose = format!("mod `{owner}`: biome \"{key}\"");
        let file = own.remove(&key.to_string());
        let Some(base) = &spec.base else { continue }; // named already
        let base_key = full("minecraft", base).filter(|k| reg.registry.biomes.id_from_key(k).is_some_and(|id| id < vanilla));
        let Some((base, mut json)) = base_key.and_then(|k| vanillas_file(&k).map(|f| (k, f))) else {
            let near = did_you_mean(base, reg.registry.biomes.iter().take(vanilla).map(|(_, b)| &b.key));
            reg.errors.push(format!("{whose}: copy_of: there's no vanilla biome \"{base}\"{near}"));
            continue;
        };
        let base_id = reg.registry.biomes.id_from_key(&base).expect("just found");
        describe(owner, &mut json, &spec);
        if let Some(file) = file {
            lay_over(&mut json, file.json.as_object().cloned().unwrap_or_default());
        }
        let mut reader = Reader { registry: reg.registry, wrong: Vec::new() };
        let mut biome = reader.biome(&key, &json);
        let mut creatures = reader.creatures(&json);
        for c in &mut creatures {
            c.asked = spec.creatures.iter().any(|(m, ..)| full("minecraft", m).as_ref() == Some(&c.mob));
        }
        if let Some((name, _)) = &spec.particles {
            let kinds = &reg.registry.particle_types;
            let simple = full(owner, name).and_then(|k| kinds.by_key(&k)).map(|k| k.expected_type_key == SimpleParticleOptions::TYPE_KEY);
            match simple {
                None => reader.wrong.push(format!("particles: \"{name}\" is not a particle{}", did_you_mean(name, kinds.iter().map(|(_, t)| &t.key)))),
                Some(false) => reader.wrong.push(format!("particles: \"{name}\" takes something with it; write it in data/{owner}/{FOLDER}/{}.json", key.path)),
                Some(true) => {}
            }
        }
        let wrong = reader.wrong;
        if !wrong.is_empty() {
            reg.errors.extend(wrong.iter().map(|w| format!("{whose}: {w}")));
            continue;
        }
        // Each land has one list of caves; another would have SteelMC ask 289 biomes for every chunk.
        let caves_of = reg.registry.biomes.by_id(base_id).map(|b| b.carvers.clone()).unwrap_or_default();
        if biome.carvers != caves_of {
            log::warn!("[Weld API] {whose}: `carvers` isn't read: the caves are the land's own");
        }
        biome.carvers = caves_of;
        let biome: BiomeRef = Box::leak(Box::new(biome));
        // The copied biome's tags, but where it is.
        let its: Vec<Identifier> = {
            let biomes = &reg.registry.biomes;
            let base = biomes.by_id(base_id).expect("just found");
            biomes.tag_keys().filter(|t| biomes.is_in_tag(base, *t)).cloned().collect()
        };
        let id = reg.registry.biomes.register(biome);
        for tag in its {
            let place = tag.namespace == Identifier::VANILLA_NAMESPACE && LANDS.iter().any(|(_, t)| *t == tag.path);
            if place || spec.no_structures && tag.path.starts_with("has_structure/") {
                continue;
            }
            reg.tags.add(FOLDER, tag.to_string(), tags::Source::call(owner, &key));
        }
        let last = std::mem::replace(&mut reg.owner, owner);
        for tag in &spec.tags {
            reg.add_to_tag(FOLDER, "biome", tag.strip_prefix('#').unwrap_or(tag), &key);
        }
        reg.owner = last;
        reg.out.entries.push((Of::Biome, key.clone()));
        reg.out.data.add_text(owner, format!("biome.{}.{}", key.namespace, key.path.replace('/', ".")), super::title_case(&key.path));
        reg.out.data.send(FOLDER, key.clone(), super::data::enchantments::plain_nbt(&for_players(&json)));
        reg.out.biomes.made.push(Made { owner, key, id, base, surface: base_id, ground: None, spec, creatures, lands: Vec::new(), features: Vec::new() });
    }
    for (key, file) in own {
        reg.errors.push(format!(
            "{}: a biome's file goes with a call that says what it's like and where it is: `reg.biome(\"..\").copy_of(\"minecraft:plains\").instead_of(..)` in the same mod{}",
            file.whose,
            if key.starts_with("minecraft:") { " (vanilla's own biomes aren't changed by files: `reg.generate(..)`, `reg.dont_generate(..)`)" } else { "" }
        ));
    }
    reg.biomes_read = true;
    reg.after_files();
}

/// Where they are, by the tags as they are now: once for the tags of the lands (`last` false), then for good.
pub(crate) fn place(reg: &mut Registrar<'_>, last: bool) {
    let mut made = std::mem::take(&mut reg.out.biomes.made);
    let lands = reg.out.biomes.lands.clone();
    let vanilla = lands.len();
    let mut rows: BTreeMap<Land, Vec<Place>> = BTreeMap::new();
    let listed = super::dimensions::lands_of(&reg.asked_dimensions);
    for m in &mut made {
        let whose = format!("mod `{}`: biome \"{}\"", m.owner, m.key);
        let mut instead: BTreeMap<Land, Vec<f32>> = BTreeMap::new();
        for (what, share) in &m.spec.instead_of {
            let biomes = &reg.registry.biomes;
            let found: Option<Vec<usize>> = match what.strip_prefix('#') {
                Some(tag) => tag.parse::<Identifier>().ok().and_then(|t| biomes.get_tag(&t)).map(|all| all.iter().filter_map(|b| b.try_id()).collect()),
                None => full("minecraft", what).and_then(|k| biomes.id_from_key(&k)).map(|id| vec![id]),
            };
            let there: Vec<(usize, Land)> = found.iter().flatten().filter_map(|id| Some((*id, (*lands.get(*id)?)?))).collect();
            if there.is_empty() && last {
                reg.errors.push(match found {
                    None if what.starts_with('#') => format!("{whose}: instead_of: there's no biome tag \"{what}\""),
                    None => format!("{whose}: instead_of: there's no biome \"{what}\"{}", did_you_mean(what, biomes.iter().take(vanilla).map(|(_, b)| &b.key))),
                    Some(_) => format!("{whose}: instead_of \"{what}\": that's none of vanilla's biomes in the overworld, the Nether or the End"),
                });
            }
            for (id, land) in there {
                let shares = instead.entry(land).or_insert_with(|| vec![0.0; vanilla]);
                shares[id] = shares[id].max(*share);
            }
        }
        if m.spec.in_caves.is_some() {
            instead.entry(Land::Overworld).or_default();
        }
        let mut everywhere: BTreeSet<Land> = instead.keys().copied().collect();
        everywhere.extend(listed.get(&m.key.to_string()).into_iter().flatten());
        for (dimension, _) in &m.spec.in_caves_of {
            let known = reg.asked_dimensions.iter().find(|d| full(m.owner, dimension).as_ref() == Some(&d.key));
            match known.map(|d| d.spec.land) {
                Some(Some(land)) if Land::from(land) == Land::Overworld => _ = everywhere.insert(Land::Overworld),
                Some(Some(_)) if last => reg.errors.push(format!("{whose}: in_caves_of \"{dimension}\": only the overworld's land has caves apart from its biomes")),
                None if last => {
                    let near = did_you_mean(dimension, reg.asked_dimensions.iter().map(|d| &d.key));
                    reg.errors.push(format!("{whose}: in_caves_of: there's no dimension \"{dimension}\"{near}"));
                }
                _ => {}
            }
        }
        m.lands = everywhere.into_iter().collect();
        if last {
            if m.lands.is_empty() && reg.errors.is_empty() {
                log::warn!("[Weld API] {whose} is nowhere: say where with `.instead_of(\"minecraft:forest\", 0.1)`, `.in_caves(0.1)` or a dimension's `.biome(..)`");
            }
            // The oldest name: one that was renamed twice is `a`, `b`, now `c`, told in that order.
            let name = oldest_number(reg, &m.key);
            let Some(biome) = reg.registry.biomes.by_id(m.id) else { continue };
            if let Some(name) = &m.spec.surface_of {
                let biomes = &reg.registry.biomes;
                match full("minecraft", name).and_then(|k| biomes.id_from_key(&k)).filter(|id| *id < vanilla) {
                    None => reg.errors.push(format!("{whose}: surface_of: there's no vanilla biome \"{name}\"{}", did_you_mean(name, biomes.iter().take(vanilla).map(|(_, b)| &b.key)))),
                    // SteelMC's rules of one land know only its own biomes.
                    Some(id) if m.lands.iter().any(|l| lands[id] != Some(*l)) => {
                        reg.errors.push(format!("{whose}: surface_of \"{name}\": that one isn't in the same land; `.ground(..)` and `.replaces(..)` say blocks"));
                    }
                    Some(id) => m.surface = id,
                }
            }
            m.ground = ground::made_of(reg, &whose, m.owner, &m.spec);
            for (land, instead) in instead {
                let caves = if land == Land::Overworld { m.spec.in_caves.unwrap_or(0.0) } else { 0.0 };
                rows.entry(land).or_default().push(Place { biome, name, size: m.spec.size, instead, caves });
            }
            let mut unknown = Vec::new();
            for step in &biome.features {
                let look = |f: &Identifier| {
                    let found = reg.registry.placed_features.by_key(f);
                    if found.is_none() {
                        unknown.push(f.clone());
                    }
                    found
                };
                m.features.push(step.iter().filter_map(look).collect());
            }
            for f in unknown {
                let near = did_you_mean(&f.to_string(), reg.registry.placed_features.iter().map(|(_, p)| &p.key));
                reg.errors.push(format!("{whose}: there's no placed feature \"{f}\"{near}"));
            }
        } else {
            for (land, tag) in LANDS {
                if m.lands.contains(&land) {
                    reg.tags.add(FOLDER, format!("minecraft:{tag}"), tags::Source::call(m.owner, &m.key));
                }
            }
        }
    }
    if last {
        let caves: Vec<bool> = reg.registry.biomes.iter().take(vanilla).map(|(_, b)| CAVES.contains(&&*b.key.path)).collect();
        let mut row = |land| rows.remove(&land).map(|places| Row::new(places, caves.clone())).unwrap_or_default();
        reg.out.places = Rows { overworld: row(Land::Overworld), nether: row(Land::Nether), end: row(Land::End) };
    }
    reg.out.biomes.any_ground = made.iter().any(|m| m.ground.is_some());
    reg.out.biomes.made = made;
}

/// A name as a number, for the patches' places and a dimension's seed.
pub(crate) fn number_of(key: &Identifier) -> u64 {
    key.to_string().bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// The number of a biome's oldest name.
fn oldest_number(reg: &Registrar<'_>, key: &Identifier) -> u64 {
    number_of(reg.out.migrations.entries.iter().find(|(of, _, new)| *of == Of::Biome && *new == *key).map_or(key, |(_, old, _)| old))
}

/// Where a dimension's biomes don't go, unless it says `everywhere`.
fn stays_wet(path: &str) -> bool {
    path.contains("ocean") || path.contains("river") || path.contains("beach") || path.contains("shore") || CAVES.contains(&path)
}

/// A mod's dimension's biomes, for the generators' crate. Mistakes are named.
pub(crate) fn row_of(reg: &mut Registrar<'_>, whose: &str, owner: &str, key: &Identifier, land: Land, spec: &super::dimensions::DimensionSpec) -> &'static Row {
    let biomes = &reg.registry.biomes;
    let lands = &reg.out.biomes.lands;
    let mut errors = Vec::new();
    let all = spec.biomes.iter().map(|(_, w)| f64::from(*w)).sum::<f64>().max(1.0);
    let mut so_far = 0.0;
    let mut mixed = Vec::new();
    for (name, weight) in &spec.biomes {
        so_far += f64::from(*weight) / all;
        let id = full(owner, name).and_then(|k| biomes.id_from_key(&k));
        let Some((id, biome)) = id.and_then(|id| Some((id, biomes.by_id(id)?))) else {
            errors.push(format!("{whose}: biome: there's no biome \"{name}\"{}", did_you_mean(name, biomes.iter().map(|(_, b)| &b.key))));
            continue;
        };
        let ours = reg.out.biomes.made.iter().find(|m| m.id == id);
        // SteelMC's rules for the ground know one land's biomes only.
        if lands.get(ours.map_or(id, |m| m.surface)).copied().flatten() != Some(land) {
            errors.push(match ours {
                Some(_) => format!("{whose}: biome \"{name}\" is a copy of one from another land; `.surface_of(..)` says which of this land's its ground is like"),
                None => format!("{whose}: biome \"{name}\" isn't one of this land's; make a copy of it, `reg.biome(\"..\").copy_of(\"{name}\").surface_of(..)`"),
            });
        }
        mixed.push((biome, so_far as f32));
    }
    let instead = |id: usize, b: BiomeRef| lands[id] == Some(land) && (spec.everywhere || !stays_wet(&b.key.path) && b.key.path != "the_end");
    let vanillas = || biomes.iter().take(lands.len());
    let mixed = (!mixed.is_empty()).then(|| Mixed { biomes: mixed, name: number_of(key), size: spec.size.unwrap_or(400), instead: vanillas().map(|(id, b)| instead(id, b)).collect() });
    let mut places = Vec::new();
    for m in &reg.out.biomes.made {
        let share = m.spec.in_caves_of.iter().filter(|(d, _)| full(m.owner, d).as_ref() == Some(key)).map(|(_, s)| *s).fold(0.0, f32::max);
        if let Some(biome) = biomes.by_id(m.id).filter(|_| share > 0.0) {
            places.push(Place { biome, name: oldest_number(reg, &m.key), size: m.spec.size, instead: Vec::new(), caves: share });
        }
    }
    let caves = vanillas().map(|(_, b)| CAVES.contains(&&*b.key.path)).collect();
    let row = Row::mixed(mixed, places, caves);
    reg.errors.append(&mut errors);
    Box::leak(Box::new(row))
}

// ---- While a chunk is made ----

fn biomes() -> Option<&'static Biomes> {
    super::registered().map(|r| &r.biomes).filter(|b| !b.made.is_empty() || b.any_ground)
}

impl Biomes {
    /// The land whose vanilla biomes these are (by number), if they're more than one: a world of one biome has no mods'.
    pub(crate) fn land(&self, marked: &[bool]) -> Option<Land> {
        let mut lands = marked.iter().zip(&self.lands).filter(|(m, _)| **m).map(|(_, land)| *land);
        let first = lands.next()??;
        let rest = lands.collect::<Vec<_>>();
        (!rest.is_empty() && rest.iter().all(|l| *l == Some(first))).then_some(first)
    }

    /// One by its number.
    fn one(&self, id: usize) -> Option<&Made> {
        self.made.iter().find(|m| m.id == id)
    }
}

/// Hook (`tail` on `SurfaceQuartBiomes::biome_at`): the ground is laid as for the copied biome.
pub fn surface_biome<T>(_: &T, id: &mut u16) {
    if let Some(biomes) = biomes()
        && usize::from(*id) >= biomes.lands.len()
        && let Some(base) = biomes.one(usize::from(*id)).and_then(|m| u16::try_from(m.surface).ok())
    {
        *id = base;
    }
}

/// Hook (`head` on `CarvingContext::top_material`): and where a cave opens it.
pub fn surface_under<T, R>(_: &mut T, id: &mut u16, _: &mut i32, _: &mut i32, _: &mut i32, _: &mut bool, _: &mut bool) -> Option<R> {
    surface_biome(&(), id);
    None
}

/// Hook (`head` on `EntityRegistry::worldgen_creature_spawns`): the animals of a mod's biome.
pub(crate) fn creatures(entities: &EntityRegistry, biome: &mut BiomeRef) -> Option<&'static [WorldgenCreatureSpawn]> {
    static LISTS: OnceLock<HashMap<usize, &'static [WorldgenCreatureSpawn]>> = OnceLock::new();
    let biomes = biomes()?;
    let id = biome.try_id()?;
    if id < biomes.lands.len() {
        return None;
    }
    LISTS.get_or_init(|| biomes.made.iter().map(|m| (m.id, list(entities, biomes, m))).collect()).get(&id).copied()
}

/// SteelMC has only some animals, and a table of them by vanilla biome: ours are looked up there.
fn list(entities: &EntityRegistry, biomes: &Biomes, m: &Made) -> &'static [WorldgenCreatureSpawn] {
    let vanillas = || REGISTRY.biomes.iter().take(biomes.lands.len()).flat_map(|(_, b)| entities.worldgen_creature_spawns(b));
    let mut out: Vec<WorldgenCreatureSpawn> = Vec::new();
    let mut weight = 0_i32;
    for c in &m.creatures {
        let Some(known) = vanillas().find(|s| s.creature.placement.entity_type.key == c.mob) else {
            if c.asked {
                log::warn!("[Weld API] mod `{}`: biome \"{}\": SteelMC can't make {} with new land yet, so none come", m.owner, m.key, c.mob);
            }
            continue;
        };
        weight = weight.saturating_add(c.weight);
        let count = if c.group.0 == c.group.1 { SpawnCount::Constant(c.group.0) } else { SpawnCount::Uniform { min: c.group.0, max: c.group.1 } };
        out.push(WorldgenCreatureSpawn { creature: known.creature, count, cumulative_weight: weight });
    }
    Box::leak(out.into_boxed_slice())
}

#[cfg(test)]
pub(super) mod tests;
