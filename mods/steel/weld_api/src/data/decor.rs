//! The small data files (step9g.md): armor trims' materials and patterns, music disc songs and banner patterns. Each
//! field has a default, so `{}` in `data/<mod>/trim_material/ruby.json` is a whole trim material: its picture and its text
//! have the places vanilla gives its own.
//!
//! An item may name one while the mods register, before the data files are read: the file is read then ([`wanted`]).

use std::collections::BTreeMap;
use std::io::Cursor;

use serde_json::{Map, Value, json};
use simdnbt::FromNbtTag;
use simdnbt::borrow::read_tag;
use steel_registry::banner_pattern::{BannerPattern, BannerPatternValue};
use steel_registry::data_components::DataComponentMap;
use steel_registry::data_components::components::{JukeboxPlayable, ProvidesTrimMaterial};
use steel_registry::data_components::vanilla_components::{JUKEBOX_PLAYABLE, PROVIDES_BANNER_PATTERNS, PROVIDES_TRIM_MATERIAL};
use steel_registry::jukebox_song::{JukeboxSong, JukeboxSongValue};
use steel_registry::trim_material::{TrimMaterial, TrimMaterialValue};
use steel_registry::trim_pattern::{TrimPattern, TrimPatternValue};
use steel_registry::weld_names::Of;
use steel_registry::{Registry, RegistryExt as _, RegistryHolder, RegistryHolderSet};
use steel_utils::Identifier;

use super::super::sounds::did_you_mean;
use super::super::{Registrar, title_case};
use super::{DataFile, components, conditions, entries};

const COLORS: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
];
const LAYERS: [&str; 2] = ["humanoid", "humanoid_leggings"];

/// The pictures an entry is drawn with, for the start's warnings.
#[derive(Debug, PartialEq)]
pub struct Pictures {
    what: String,
    paths: Vec<String>,
}

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

/// Adds the entry `key` of `owner`'s from its file (or from nothing but a sound, for a song).
pub(super) fn make(reg: &mut Registrar<'_>, owner: &'static str, of: Of, key: &Identifier, file: &Map<String, Value>) -> Result<(), String> {
    let mut json: Map<String, Value> = file.iter().filter(|(k, _)| !conditions::KEYS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    let fields: &[&str] = match of {
        Of::TrimMaterial => &["palette_id", "description"],
        Of::TrimPattern => &["asset_id", "description", "decal"],
        Of::Song => &["sound_event", "description", "length_in_seconds", "comparator_output"],
        _ => &["asset_id", "translation_key"],
    };
    if let Some(unknown) = json.keys().find(|k| !fields.contains(&k.as_str())) {
        return Err(format!("unknown field \"{unknown}\" (a {} has {})", of.word(), fields.join(", ")));
    }
    let (ns, dotted, title) = (key.namespace.to_string(), key.path.replace('/', "."), title_case(&key.path));
    let mut texts = Vec::new();
    let mut describe = |json: &mut Map<String, Value>, text_key: String, text: String| {
        let given = json.entry("description").or_insert_with(|| json!({ "translate": text_key }));
        if given.get("translate").and_then(Value::as_str) == Some(&text_key) {
            texts.push((text_key, text));
        }
    };
    let bad = || format!("a field has a value it doesn't take (a {} has {})", of.word(), fields.join(", "));
    let own = |id: &Identifier| id.namespace == owner;
    let mut pictures = Vec::new();
    match of {
        Of::TrimMaterial => {
            json.entry("palette_id").or_insert_with(|| format!("{ns}:trim/{}", key.path).into());
            describe(&mut json, format!("trim_material.{ns}.{dotted}"), format!("{title} Material"));
            let value: TrimMaterialValue = value(reg.registry, json).ok_or_else(bad)?;
            let palette = value.palette_id();
            if own(palette) {
                pictures.push(format!("assets/{}/textures/palettes/{}.png", palette.namespace, palette.path));
            }
            reg.registry.trim_materials.register(leak(TrimMaterial::new(key.clone(), value)));
        }
        Of::TrimPattern => {
            json.entry("asset_id").or_insert_with(|| key.to_string().into());
            json.entry("decal").or_insert(Value::Bool(false));
            describe(&mut json, format!("trim_pattern.{ns}.{dotted}"), format!("{title} Armor Trim"));
            let value: TrimPatternValue = value(reg.registry, json).ok_or_else(bad)?;
            if own(value.asset_id()) {
                pictures.extend(LAYERS.map(|layer| pattern_picture(value.asset_id(), layer)));
                reg.out.data.trims.push(value.asset_id().clone());
            }
            reg.registry.trim_patterns.register(leak(TrimPattern::new(key.clone(), value)));
        }
        Of::Song => {
            describe(&mut json, format!("jukebox_song.{ns}.{dotted}"), title);
            song(reg, &mut json)?;
            let value: JukeboxSongValue = value(reg.registry, json).ok_or_else(bad)?;
            reg.registry.jukebox_songs.register(leak(JukeboxSong::new(key.clone(), value)));
        }
        _ => {
            json.entry("asset_id").or_insert_with(|| key.to_string().into());
            let text_key = format!("block.{ns}.banner.{dotted}");
            if json.entry("translation_key").or_insert_with(|| text_key.clone().into()).as_str() == Some(&text_key) {
                texts.extend(COLORS.map(|c| (format!("{text_key}.{c}"), format!("{} {title}", title_case(c)))));
            }
            let value: BannerPatternValue = value(reg.registry, json).ok_or_else(bad)?;
            let asset = value.asset_id();
            if own(asset) {
                pictures.extend(["banner", "shield"].map(|on| format!("assets/{}/textures/entity/{on}/{}.png", asset.namespace, asset.path)));
            }
            reg.registry.banner_patterns.register(leak(BannerPattern::new(key.clone(), value)));
        }
    }
    reg.out.entries.push((of, key.clone()));
    reg.out.data.texts.extend(texts.into_iter().map(|(k, text)| (owner, k, text)));
    if !pictures.is_empty() {
        reg.out.data.pictures.push(Pictures { what: format!("{} \"{key}\"", of.word()), paths: pictures });
    }
    Ok(())
}

/// A song's sound, checked, and what its file left out: the length (the `.ogg`'s own) and a comparator's signal (15).
fn song(reg: &Registrar<'_>, json: &mut Map<String, Value>) -> Result<(), String> {
    let sound = json.get("sound_event").ok_or("sound_event: missing")?.clone();
    if let Some(name) = sound.as_str() {
        let events = &reg.registry.sound_events;
        let id = name.parse::<Identifier>().ok().filter(|id| events.by_key(id).is_some());
        let Some(id) = id else {
            let hint = did_you_mean(name, events.iter().map(|(_, e)| &e.key));
            return Err(format!("sound_event: \"{name}\" is not a sound yet{hint} (`reg.sound(..)` makes one, before the item that plays it)"));
        };
        if !json.contains_key("length_in_seconds") {
            let length = length(reg, &id).ok_or_else(|| format!("length_in_seconds: missing (Weld takes it from the .ogg of a mod's own sound, and \"{id}\" has none it can read)"))?;
            json.insert("length_in_seconds".into(), length.into());
        }
    }
    if !json.get("length_in_seconds").and_then(Value::as_f64).is_some_and(|s| s > 0.0) {
        return Err("length_in_seconds: must be a number above 0".into());
    }
    if !json.entry("comparator_output").or_insert(15.into()).as_i64().is_some_and(|n| (0..=15).contains(&n)) {
        return Err("comparator_output: must be 0 to 15".into());
    }
    Ok(())
}

/// How long a mod's own sound is; with several files, the first.
fn length(reg: &Registrar<'_>, sound: &Identifier) -> Option<f32> {
    let assets = super::super::bundle::assets(&reg.out);
    ["", "_1"].iter().find_map(|n| {
        let path = format!("assets/{}/sounds/{}{n}.ogg", sound.namespace, sound.path);
        assets.iter().find(|(p, _)| *p == path).and_then(|(_, ogg)| seconds(ogg))
    })
}

/// An Ogg Vorbis file's length: the sample number of its last page over the samples per second of its header.
fn seconds(ogg: &[u8]) -> Option<f32> {
    const HEADER: &[u8] = b"\x01vorbis";
    let header = ogg.windows(HEADER.len()).take(128).position(|w| w == HEADER)?;
    let rate = u32::from_le_bytes(ogg.get(header + 12..header + 16)?.try_into().ok()?);
    let last = ogg.windows(4).rposition(|w| w == b"OggS")?;
    let samples = u64::from_le_bytes(ogg.get(last + 6..last + 14)?.try_into().ok()?);
    (rate > 0 && samples > 0 && samples != u64::MAX).then(|| (samples as f64 / f64::from(rate)) as f32)
}

/// A value through SteelMC's own reader.
fn value<V: FromNbtTag>(registry: &Registry, json: Map<String, Value>) -> Option<V> {
    let mut bytes = Vec::new();
    components::plain(&Value::Object(json)).write(&mut bytes);
    steel_registry::weld::while_filling(registry, || read_tag(&mut Cursor::new(bytes.as_slice())).ok().and_then(|tag| V::from_nbt_tag(tag.as_tag())))
}

fn pattern_picture(asset: &Identifier, layer: &str) -> String {
    format!("assets/{}/textures/trims/entity/{layer}/{}.png", asset.namespace, asset.path)
}

/// The bundle's part: a trim pattern's picture is drawn in the material's colours when a file beside it says so, which
/// Weld writes where the mod has none.
pub(super) fn add_files(trims: &[Identifier], files: &mut BTreeMap<String, Vec<u8>>) {
    for asset in trims {
        for layer in LAYERS {
            let picture = pattern_picture(asset, layer);
            let beside = format!("{picture}.mcmeta");
            if files.contains_key(&picture) && !files.contains_key(&beside) {
                files.insert(beside, b"{ \"palette\": { \"base_palette\": \"trim_base\" } }\n".to_vec());
            }
        }
    }
}

pub(super) fn warnings<'p>(all: &'p [Pictures], assets: &'p [(&str, &[u8])]) -> impl Iterator<Item = String> + 'p {
    all.iter().flat_map(move |p| {
        p.paths.iter().filter(|path| !assets.iter().any(|(have, _)| have == path)).map(|path| format!("{} has no picture: there's no {path}", p.what))
    })
}

/// The data file of an entry of the mod that is registering.
fn file_of(reg: &Registrar<'_>, of: Of, key: &Identifier) -> Option<DataFile> {
    let path = format!("data/{}/{}/{}.json", key.namespace, entries::folder_of(of)?, key.path);
    if key.namespace != reg.owner {
        return None;
    }
    let woven = crate::mods::DATA.iter().find(|(owner, p, _)| *owner == reg.owner && *p == path).map(|(_, _, bytes)| bytes.to_vec());
    let bytes = woven.or_else(|| reg.out.packages.iter().find(|p| p.id == reg.owner)?.data.iter().find(|(p, _)| *p == path).map(|(_, b)| b.clone()))?;
    Some(DataFile { owner: reg.owner, path, bytes: bytes.into(), lenient: false })
}

/// An entry an item names while the mods register: vanilla's, an earlier mod's, or the mod's own, whose file is read now.
fn wanted(reg: &mut Registrar<'_>, of: Of, name: &str) -> Result<Identifier, String> {
    let key: Identifier = name.parse().map_err(|e| format!("\"{name}\": {e}"))?;
    if of.registered(reg.registry, &key) {
        return Ok(key);
    }
    if let Some(file) = file_of(reg, of, &key) {
        let said = |why: String| format!("{}: {why}", file.path);
        let json: Value = serde_json::from_slice(&file.bytes).map_err(|e| said(format!("not valid JSON: {e}")))?;
        let Value::Object(json) = json else { return Err(said("must be a JSON object".into())) };
        if json.keys().any(|k| conditions::KEYS.contains(&k.as_str())) {
            return Err(said("an item names it, so it can't have load conditions".into()));
        }
        make(reg, reg.owner, of, &key, &json).map_err(said)?;
        return Ok(key);
    }
    // A disc that names a sound: that's all a song needs.
    if of == Of::Song && key.namespace == reg.owner && reg.registry.sound_events.by_key(&key).is_some() {
        let mut json = Map::new();
        json.insert("sound_event".into(), key.to_string().into());
        make(reg, reg.owner, of, &key, &json)?;
        return Ok(key);
    }
    let or = if of == Of::Song { ", or the sound itself, registered before the item" } else { "" };
    Err(format!(
        "\"{key}\" is not a {} yet: the mod's own is a file, data/{}/{}/{}.json{or}; another mod's is there when that mod loads first (`after` in mod.toml)",
        of.word(),
        key.namespace,
        entries::folder_of(of).unwrap_or_default(),
        key.path
    ))
}

/// What an item provides (`trim_material`, `plays` and `banner_patterns` on its builder), looked up.
#[derive(Default)]
pub(crate) struct Provides {
    trim: Option<ProvidesTrimMaterial>,
    song: Option<JukeboxPlayable>,
    patterns: Option<RegistryHolderSet<BannerPattern>>,
}

pub(crate) fn provides(reg: &mut Registrar<'_>, item: &Identifier, s: &super::super::settings::ItemSettings) -> Result<Provides, String> {
    let mut out = Provides::default();
    if let Some(name) = &s.trim_material {
        let key = wanted(reg, Of::TrimMaterial, name).map_err(|e| format!("trim_material: {e}"))?;
        out.trim = reg.registry.trim_materials.by_key(&key).map(|m| ProvidesTrimMaterial::new(RegistryHolder::reference(m)));
    }
    if let Some(name) = &s.plays {
        let key = wanted(reg, Of::Song, name).map_err(|e| format!("plays: {e}"))?;
        out.song = reg.registry.jukebox_songs.by_key(&key).map(JukeboxPlayable::new);
    }
    if let Some(name) = &s.banner_patterns {
        out.patterns = Some(if let Some(tag) = name.strip_prefix('#') {
            let tag: Identifier = tag.parse().map_err(|e| format!("banner_patterns: \"{name}\": {e}"))?;
            let owner = reg.owner;
            reg.tags.need("banner_pattern", tag.to_string(), format!("mod `{owner}`: item \"{item}\": banner_patterns: tag \"#{tag}\" doesn't exist (data/{}/tags/banner_pattern/{}.json)", tag.namespace, tag.path));
            RegistryHolderSet::from_tag_key(tag)
        } else {
            let key = wanted(reg, Of::BannerPattern, name).map_err(|e| format!("banner_patterns: {e}"))?;
            RegistryHolderSet::Direct(reg.registry.banner_patterns.by_key(&key).into_iter().collect())
        });
    }
    Ok(out)
}

impl Provides {
    /// Sets them, and adds which components changed.
    pub(crate) fn put(self, c: &mut DataComponentMap, changed: &mut Vec<Identifier>) {
        if self.trim.is_some() {
            c.set(PROVIDES_TRIM_MATERIAL, self.trim);
            changed.push(PROVIDES_TRIM_MATERIAL.key().clone());
        }
        if self.song.is_some() {
            c.set(JUKEBOX_PLAYABLE, self.song);
            changed.push(JUKEBOX_PLAYABLE.key().clone());
        }
        if self.patterns.is_some() {
            c.set(PROVIDES_BANNER_PATTERNS, self.patterns);
            changed.push(PROVIDES_BANNER_PATTERNS.key().clone());
        }
        changed.sort_unstable();
    }
}

#[cfg(test)]
mod tests {
    use steel_registry::REGISTRY;
    use steel_registry::item_stack::ItemStack;

    use super::super::loot::tests::vanilla;
    use super::*;

    /// Vanilla's own files, read by Weld, are SteelMC's entries.
    #[test]
    fn every_vanilla_file_reads_as_steelmc_built_it() {
        crate::bootstrap::init_globals();
        let map = |v: Value| v.as_object().cloned().unwrap();
        let mut read = 0;
        for (key, json) in vanilla("trim_material") {
            let ours: TrimMaterialValue = value(&REGISTRY, map(json)).unwrap_or_else(|| panic!("{key}"));
            assert_eq!(&ours, REGISTRY.trim_materials.by_key(&key).unwrap().value(), "{key}");
            read += 1;
        }
        for (key, json) in vanilla("trim_pattern") {
            let ours: TrimPatternValue = value(&REGISTRY, map(json)).unwrap_or_else(|| panic!("{key}"));
            assert_eq!(&ours, REGISTRY.trim_patterns.by_key(&key).unwrap().value(), "{key}");
            read += 1;
        }
        for (key, json) in vanilla("jukebox_song") {
            let ours: JukeboxSongValue = value(&REGISTRY, map(json)).unwrap_or_else(|| panic!("{key}"));
            assert_eq!(&ours, REGISTRY.jukebox_songs.by_key(&key).unwrap().value(), "{key}");
            read += 1;
        }
        for (key, json) in vanilla("banner_pattern") {
            let ours: BannerPatternValue = value(&REGISTRY, map(json)).unwrap_or_else(|| panic!("{key}"));
            assert_eq!(&ours, REGISTRY.banner_patterns.by_key(&key).unwrap().value(), "{key}");
            read += 1;
        }
        assert!(read > 80, "{read}");
    }

    /// `{}` is enough, texts and pictures come from the name, and mistakes name the field.
    #[test]
    fn empty_files_are_whole_entries() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        let id = |path| Identifier::new_static("gems", path);
        for (of, path) in [(Of::TrimMaterial, "ruby"), (Of::TrimPattern, "star"), (Of::BannerPattern, "odd/gem")] {
            make(&mut reg, "gems", of, &id(path), &Map::new()).unwrap();
        }
        let sound = |name: &str| json!({ "sound_event": name }).as_object().cloned().unwrap();
        let why = make(&mut reg, "gems", Of::Song, &id("tune"), &sound("minecraft:music_disc.cat")).unwrap_err();
        assert!(why.starts_with("length_in_seconds: missing"), "{why}");
        let why = make(&mut reg, "gems", Of::Song, &id("tune"), &sound("minecraft:music_disc.cta")).unwrap_err();
        assert!(why.contains("did you mean \"minecraft:music_disc.cat\"?"), "{why}");
        for (of, json, want) in [
            (Of::Song, json!({ "sound_event": "minecraft:music_disc.cat", "length_in_seconds": 0 }), "above 0"),
            (Of::Song, json!({ "sound_event": "minecraft:music_disc.cat", "length_in_seconds": 3, "comparator_output": 16 }), "0 to 15"),
            (Of::TrimMaterial, json!({ "asset_name": "ruby" }), "unknown field \"asset_name\""),
            (Of::TrimPattern, json!({ "decal": "yes" }), "a value it doesn't take"),
        ] {
            let why = make(&mut reg, "gems", of, &id("bad"), json.as_object().unwrap()).unwrap_err();
            assert!(why.contains(want), "{want}: {why}");
        }
        assert_eq!(reg.registry.trim_materials.by_key(&id("ruby")).unwrap().value().palette_id().to_string(), "gems:trim/ruby");
        let texts = &reg.out.data.texts;
        assert_eq!((texts[0].1.as_str(), texts[0].2.as_str()), ("trim_material.gems.ruby", "Ruby Material"));
        assert_eq!((texts[1].1.as_str(), texts[1].2.as_str()), ("trim_pattern.gems.star", "Star Armor Trim"));
        assert!(texts.iter().any(|t| t.1 == "block.gems.banner.odd.gem.light_blue" && t.2 == "Light Blue Gem"), "{texts:?}");
        let star = "assets/gems/textures/trims/entity/humanoid/star.png";
        let have: &[(&str, &[u8])] = &[(star, b""), ("assets/gems/textures/palettes/trim/ruby.png", b"")];
        let told: Vec<String> = warnings(&reg.out.data.pictures, have).collect();
        assert_eq!(told.len(), 3, "{told:?}");
        assert!(told[0].contains("trim pattern \"gems:star\" has no picture: there's no assets/gems/textures/trims/entity/humanoid_leggings/star.png"), "{told:?}");
        let mut files: BTreeMap<String, Vec<u8>> = have.iter().map(|(p, b)| ((*p).to_owned(), b.to_vec())).collect();
        add_files(&reg.out.data.trims, &mut files);
        assert!(files.contains_key(&format!("{star}.mcmeta")) && files.len() == 3, "{files:?}");
    }

    #[test]
    fn an_oggs_length_is_read_from_its_last_page() {
        let page = |samples: u64, body: &[u8]| [b"OggS\0\0".as_slice(), &samples.to_le_bytes(), &[0; 13], body].concat();
        let mut header = b"\x01vorbis\0\0\0\0\x01".to_vec();
        header.extend(48_000_u32.to_le_bytes());
        let ogg = [page(0, &header), page(48_000, &[1; 300]), page(120_000, &[2; 300])].concat();
        assert_eq!(seconds(&ogg), Some(2.5));
        assert_eq!((seconds(b"RIFF"), seconds(&page(0, &header))), (None, None));
    }

    /// The server as built: Example Gems' ruby trim, disc and banner, given by its recipes and items.
    #[test]
    fn example_gems_trims_discs_and_banners() {
        use steel_registry::data_components::vanilla_components::{BANNER_PATTERNS, TRIM};
        use steel_registry::recipe::{CraftingInput, vanilla_recipe_types};
        crate::bootstrap::init_globals();
        let item = |name: &str| REGISTRY.items.by_key(&name.parse().unwrap()).unwrap_or_else(|| panic!("{name}"));
        let ruby = ItemStack::new(item("example_gems:ruby"));
        let material = ruby.get(PROVIDES_TRIM_MATERIAL).expect("ruby is a trim material");
        assert_eq!(material.material().as_reference().unwrap().key.to_string(), "example_gems:ruby");
        let disc = ItemStack::new(item("example_gems:ruby_disc"));
        let song = disc.get(JUKEBOX_PLAYABLE).expect("it plays").song().value().clone();
        assert!((15.0..60.0).contains(&song.length_in_seconds), "from the .ogg: {}", song.length_in_seconds);
        let craft = |items: &[&str]| {
            let stacks: Vec<ItemStack> = items.iter().map(|i| ItemStack::new(item(i))).collect();
            let input = CraftingInput::new(stacks.len(), 1, stacks);
            let recipe = REGISTRY.recipes.find_match(&vanilla_recipe_types::CRAFTING, &input).unwrap_or_else(|| panic!("{items:?}"));
            recipe.data().assemble(&input)
        };
        let plate = craft(&["minecraft:iron_chestplate", "example_gems:ruby"]);
        assert_eq!(plate.get(TRIM).expect("trimmed").material().as_reference().unwrap().key.to_string(), "example_gems:ruby");
        let banner = craft(&["minecraft:white_banner", "example_gems:ruby"]);
        let layers = format!("{:?}", banner.get(BANNER_PATTERNS).expect("a pattern"));
        assert!(layers.contains("example_gems") && layers.contains("gem"), "{layers}");
    }
}
