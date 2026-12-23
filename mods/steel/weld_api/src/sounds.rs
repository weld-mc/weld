//! Sounds a mod adds (design, step9g.md, "the four calls"): `reg.sound("polish_hum").register()` for
//! `assets/<mod>/sounds/polish_hum.ogg`, `ctx.world().sound(pos, hum).play()`, and a block's own with `.sounds(..)`.
//!
//! - They're **registered**, so a packet names one by its number: Weld Client registers the same ones in the same order
//!   (bundle format 12), and checks that vanilla's count is the same (bug G1).
//! - Weld writes the mod's `sounds.json` for the files it finds (`add_files`); an entry in the mod's own file wins.
//! - Players without Weld Client (`require_companion = false`) are sent a mod's sound by name, which their game skips: a
//!   number it doesn't have would disconnect them.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::DVec3;
use serde_json::{Map, Value, json};
use steel_protocol::packets::game::{CSound, SoundSource};
use steel_registry::sound_event::{SoundEvent, SoundEventHolder, SoundEventRef};
use steel_registry::sound_types::SoundType;
use steel_registry::weld_names::Of;
use steel_registry::{REGISTRY, RegistryExt as _};
use steel_utils::{BlockPos, Identifier};

use crate::player::Player;
use crate::world::World;

use super::hooks::Pos;
use super::settings_file::distance;
use super::{Registered, Registrar};

#[path = "sound.rs"]
mod words;
pub use words::{BlockSounds, Sound, SoundKind};

/// The furthest a sound's fixed range may be, in blocks.
const MAX_RANGE: f32 = 512.0;

/// A registered sound, as the bundle has it.
#[derive(Debug, Clone, PartialEq)]
pub struct ModSound {
    pub id: Identifier,
    pub subtitle: Option<String>,
    pub range: Option<f32>,
}

impl SoundKind {
    const fn source(self) -> SoundSource {
        match self {
            Self::Master => SoundSource::Master,
            Self::Music => SoundSource::Music,
            Self::Records => SoundSource::Records,
            Self::Weather => SoundSource::Weather,
            Self::Blocks => SoundSource::Blocks,
            Self::Hostile => SoundSource::Hostile,
            Self::Neutral => SoundSource::Neutral,
            Self::Players => SoundSource::Players,
            Self::Ambient => SoundSource::Ambient,
            Self::Voice => SoundSource::Voice,
            Self::Ui => SoundSource::Ui,
        }
    }
}

/// A sound being added (`Registrar::sound`).
#[must_use = "finish the sound with .register()"]
pub struct SoundBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    name: String,
    subtitle: Option<String>,
    range: Option<f32>,
}

impl<'r, 'a> SoundBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, name: name.to_owned(), subtitle: None, range: None }
    }

    /// What players with subtitles on read when it plays ("Polisher hums"). A `subtitles.<mod>.<name>` in the mod's
    /// language files wins.
    pub fn subtitle(mut self, text: &str) -> Self {
        self.subtitle = Some(text.to_owned());
        self
    }

    /// How far it's heard, in blocks, however loud it's played. Without it: 16, further when louder.
    pub const fn range(mut self, blocks: f32) -> Self {
        self.range = Some(blocks);
        self
    }

    /// Adds the sound, `<mod id>:<name>`.
    pub fn register(self) -> Sound {
        let Self { reg, name, subtitle, range } = self;
        let Some(id) = reg.own_key(&name) else { return Sound("") };
        let sound = Sound(Box::leak(id.to_string().into_boxed_str()));
        if range.is_some_and(|r| !(r > 0.0 && r <= MAX_RANGE)) {
            reg.error(format_args!("sound \"{id}\": its range must be above 0, at most {MAX_RANGE} blocks"));
            return sound;
        }
        if reg.registry.sound_events.by_key(&id).is_some() {
            reg.error(format_args!("sound \"{id}\" is registered twice"));
            return sound;
        }
        reg.registry.sound_events.register(Box::leak(Box::new(SoundEvent { key: id.clone(), sound_id: id.clone(), fixed_range: range })));
        reg.out.entries.push((Of::Sound, id.clone()));
        reg.out.sounds.push(ModSound { id, subtitle, range });
        sound
    }
}

/// The nearest of `known` to a name that isn't one of them, as the end of a message.
pub(crate) fn did_you_mean<'k>(name: &str, known: impl Iterator<Item = &'k Identifier>) -> String {
    known
        .map(ToString::to_string)
        .map(|k| (distance(name, &k), k))
        .min()
        .filter(|(far, k)| *far <= 2.max(k.len() / 4))
        .map(|(_, k)| format!("; did you mean \"{k}\"?"))
        .unwrap_or_default()
}

/// A block's sounds from what the mod said, on top of `base` (what it has until then). Names are looked up at once, as
/// the block is made with them: a sound of another mod must be registered before.
pub(crate) fn of_block(reg: &Registrar<'_>, base: SoundType, set: &BlockSounds) -> Result<SoundType, String> {
    let mut out = base;
    if let Some(block) = &set.like {
        let found = block.parse::<Identifier>().ok().and_then(|id| reg.registry.blocks.by_key(&id));
        out = found.ok_or_else(|| format!("sounds: \"{block}\" is not a block"))?.config.sound_type;
    }
    let all = [&mut out.break_sound, &mut out.step_sound, &mut out.place_sound, &mut out.hit_sound, &mut out.fall_sound];
    for (to, name) in all.into_iter().zip(&set.sounds) {
        let Some(name) = name else { continue };
        let events = &reg.registry.sound_events;
        *to = name.parse::<Identifier>().ok().and_then(|id| events.by_key(&id)).ok_or_else(|| {
            let hint = did_you_mean(name, events.iter().map(|(_, e)| &e.key));
            format!("sounds: \"{name}\" is not a sound yet{hint} (another mod's is there when that mod loads first: `after` in mod.toml)")
        })?;
    }
    for (what, to, v) in [("volume", &mut out.volume, set.volume), ("pitch", &mut out.pitch, set.pitch)] {
        let Some(v) = v else { continue };
        if !(v.is_finite() && v >= 0.0) {
            return Err(format!("sounds: its {what} must be 0 or more"));
        }
        *to = v;
    }
    Ok(out)
}

/// The five sounds with their names in the bundle.
pub(crate) const fn five(s: &SoundType) -> [(&'static str, SoundEventRef); 5] {
    [("break", s.break_sound), ("step", s.step_sound), ("place", s.place_sound), ("hit", s.hit_sound), ("fall", s.fall_sound)]
}

/// Whether two blocks sound the same.
pub(crate) fn same(a: &SoundType, b: &SoundType) -> bool {
    a.volume.to_bits() == b.volume.to_bits()
        && a.pitch.to_bits() == b.pitch.to_bits()
        && five(a).iter().zip(five(b)).all(|((_, x), (_, y))| x.key == y.key)
}

// ---- Playing ----

/// The sound of this name; an unknown one is an error in the log, and nothing plays.
fn find(owner: &str, name: &str) -> Option<SoundEventRef> {
    let found = name.parse::<Identifier>().ok().and_then(|id| REGISTRY.sound_events.by_key(&id));
    if found.is_none() {
        let hint = did_you_mean(name, REGISTRY.sound_events.iter().map(|(_, e)| &e.key));
        log::error!("[Weld API] mod `{owner}`: \"{name}\" is not a sound, so none is played{hint}");
    }
    found
}

fn holder(sound: SoundEventRef) -> SoundEventHolder {
    if sound.key.namespace != Identifier::VANILLA_NAMESPACE && !super::kept::everyone_has_client() {
        return SoundEventHolder::Direct { sound_id: sound.sound_id.clone(), fixed_range: sound.fixed_range };
    }
    SoundEventHolder::Registry(sound)
}

/// 1.0 for a number that isn't one.
const fn sane(v: f32) -> f32 {
    if v.is_finite() && v >= 0.0 { v } else { 1.0 }
}

/// A sound about to be played in the world (`ctx.world().sound(pos, hum)`): `.play()` it.
#[must_use = "it's heard once you .play() it"]
pub struct WorldSound<'a> {
    pub(crate) world: &'a Arc<World>,
    pub(crate) owner: &'static str,
    pub(crate) sound: String,
    pub(crate) pos: Pos,
    pub(crate) kind: SoundKind,
    pub(crate) volume: f32,
    pub(crate) pitch: f32,
}

impl WorldSound<'_> {
    /// How loud (1.0 until set). Above 1.0 it's heard from further away.
    pub const fn volume(mut self, volume: f32) -> Self {
        self.volume = volume;
        self
    }
    /// How high, 0.5 to 2.0 (1.0 until set).
    pub const fn pitch(mut self, pitch: f32) -> Self {
        self.pitch = pitch;
        self
    }
    /// Its volume slider (`Blocks` until set).
    pub const fn kind(mut self, kind: SoundKind) -> Self {
        self.kind = kind;
        self
    }
    /// Plays it for everyone near, when the hook returns.
    pub fn play(self) {
        if let Some(sound) = find(self.owner, &self.sound) {
            let change =
                super::writes::Change::Sound { pos: self.pos.into(), sound, source: self.kind.source(), volume: sane(self.volume), pitch: sane(self.pitch) };
            super::writes::queue(self.world, change);
        }
    }
}

/// What was played on this thread: the sound, where (none: to one player), its slider, volume and pitch.
#[cfg(test)]
pub(crate) type Heard = (String, Option<BlockPos>, i32, f32, f32);
#[cfg(test)]
thread_local! {
    pub(crate) static HEARD: std::cell::RefCell<Vec<Heard>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Plays a queued sound, from the middle of the block.
pub(crate) fn play(world: &World, pos: BlockPos, sound: SoundEventRef, source: SoundSource, volume: f32, pitch: f32) {
    #[cfg(test)]
    HEARD.with_borrow_mut(|h| h.push((sound.key.to_string(), Some(pos), source as i32, volume, pitch)));
    let at = DVec3::new(f64::from(pos.x()) + 0.5, f64::from(pos.y()) + 0.5, f64::from(pos.z()) + 0.5);
    world.play_sound_holder_at(&holder(sound), source, at, volume, pitch, None);
}

/// Plays a sound only `player` hears, where they stand.
pub(crate) fn play_to(player: &Player, owner: &str, sound: &str) {
    use crate::entity::Entity as _;
    if let Some(sound) = find(owner, sound) {
        #[cfg(test)]
        HEARD.with_borrow_mut(|h| h.push((sound.key.to_string(), None, SoundSource::Ui as i32, 1.0, 1.0)));
        player.send_packet(CSound::new_holder(holder(sound), SoundSource::Ui, player.position(), 1.0, 1.0, rand::random()));
    }
}

// ---- Files in the bundle ----

/// The files of a sound or particle in the mod's assets, by their names without the ending: `hum`, or `hum_1`, `hum_2`, ..
/// A numbered one that is one of its `own` isn't among them.
pub(crate) fn files_of<'f>(id: &Identifier, folder: &str, ending: &str, own: impl Fn(&str) -> bool, has: impl Iterator<Item = &'f str>) -> Vec<String> {
    let folder = format!("assets/{}/{folder}", id.namespace);
    let mut found: Vec<(u32, String)> = has
        .filter_map(|path| {
            let name = path.strip_prefix(&folder)?.strip_suffix(ending)?;
            let rest = name.strip_prefix(&*id.path)?;
            if rest.is_empty() {
                return Some((0, name.to_owned()));
            }
            let n = rest.strip_prefix('_')?.parse().ok()?;
            (!own(name)).then(|| (n, name.to_owned()))
        })
        .collect();
    found.sort();
    found.into_iter().map(|(_, name)| name).collect()
}

fn oggs<'f>(sound: &ModSound, registered: &Registered, has: impl Iterator<Item = &'f str>) -> Vec<String> {
    let own = |name: &str| registered.sounds.iter().any(|s| s.id.namespace == sound.id.namespace && s.id.path == name);
    files_of(&sound.id, "sounds/", ".ogg", own, has)
}

fn subtitle_key(id: &Identifier) -> String {
    format!("subtitles.{}.{}", id.namespace, id.path.replace('/', "."))
}

pub(crate) fn json_file(files: &BTreeMap<String, Vec<u8>>, path: &str) -> Option<Map<String, Value>> {
    match files.get(path) {
        None => Some(Map::new()),
        Some(bytes) => serde_json::from_slice(bytes).ok(),
    }
}

pub(crate) fn write(files: &mut BTreeMap<String, Vec<u8>>, path: String, json: Map<String, Value>) {
    if let Ok(mut text) = serde_json::to_vec_pretty(&Value::Object(json)) {
        text.push(b'\n');
        files.insert(path, text);
    }
}

/// Adds texts to a mod's English language file; its own win.
pub(crate) fn add_texts(files: &mut BTreeMap<String, Vec<u8>>, owner: &str, texts: impl IntoIterator<Item = (String, String)>) {
    let path = format!("assets/{owner}/lang/en_us.json");
    let Some(mut lang) = json_file(files, &path) else { return };
    let before = lang.len();
    for (key, text) in texts {
        lang.entry(key).or_insert_with(|| text.into());
    }
    if lang.len() > before {
        write(files, path, lang);
    }
}

/// Writes each mod's `sounds.json`, and its subtitles into its English texts. What the mod's own files say stays; a file
/// of its own that isn't JSON is left alone (the game's log names it).
pub(crate) fn add_files(registered: &Registered, files: &mut BTreeMap<String, Vec<u8>>) {
    let mut mods: Vec<&str> = registered.sounds.iter().map(|s| &*s.id.namespace).collect();
    mods.sort_unstable();
    mods.dedup();
    for owner in mods {
        let of_mod = || registered.sounds.iter().filter(|s| s.id.namespace == owner);
        let list_path = format!("assets/{owner}/sounds.json");
        if let Some(mut list) = json_file(files, &list_path) {
            let before = list.len();
            for s in of_mod().filter(|s| !list.contains_key(&*s.id.path)).collect::<Vec<_>>() {
                let found = oggs(s, registered, files.keys().map(String::as_str));
                if found.is_empty() {
                    continue; // `warnings` told of it
                }
                let sounds = found.iter().map(|name| {
                    let mut one = json!({ "name": format!("{owner}:{name}") });
                    if let Some(range) = s.range {
                        #[expect(clippy::cast_possible_truncation, reason = "at most MAX_RANGE")]
                        let blocks = range.ceil() as i32;
                        one["attenuation_distance"] = blocks.into();
                    }
                    one
                });
                let mut entry = json!({ "sounds": sounds.collect::<Vec<_>>() });
                if s.subtitle.is_some() {
                    entry["subtitle"] = subtitle_key(&s.id).into();
                }
                list.insert(s.id.path.to_string(), entry);
            }
            if list.len() > before {
                write(files, list_path, list);
            }
        }
        add_texts(files, owner, of_mod().filter_map(|s| Some((subtitle_key(&s.id), s.subtitle.clone()?))));
    }
}

/// How many channels an Ogg Vorbis file has; none for anything else.
fn channels(ogg: &[u8]) -> Option<u8> {
    const HEADER: &[u8] = b"\x01vorbis";
    let start = ogg.starts_with(b"OggS").then(|| ogg.get(..128.min(ogg.len()))?.windows(HEADER.len()).position(|w| w == HEADER)).flatten()?;
    ogg.get(start + HEADER.len() + 4).copied()
}

/// What's likely a mistake in the mods' sound files, for the log at the start: a missing file, one the game can't play,
/// one that sounds the same from everywhere.
#[must_use]
pub fn warnings(registered: &Registered, assets: &[(&str, &[u8])]) -> Vec<String> {
    let mut out = Vec::new();
    for s in &registered.sounds {
        let (owner, name) = (&s.id.namespace, &s.id.path);
        let list = format!("assets/{owner}/sounds.json");
        let own = assets.iter().find(|(p, _)| *p == list).and_then(|(_, b)| serde_json::from_slice::<Map<String, Value>>(b).ok());
        if own.is_some_and(|own| own.contains_key(&**name)) {
            continue;
        }
        let files = oggs(s, registered, assets.iter().map(|(p, _)| *p));
        if files.is_empty() {
            out.push(format!("sound \"{}\" is silent: there's no assets/{owner}/sounds/{name}.ogg (nor {name}_1.ogg, {name}_2.ogg, ..)", s.id));
        }
        for file in files {
            let path = format!("assets/{owner}/sounds/{file}.ogg");
            let Some((_, bytes)) = assets.iter().find(|(p, _)| *p == path) else { continue };
            match channels(bytes) {
                None => out.push(format!("{path} isn't Ogg Vorbis, the only kind the game plays")),
                Some(1) => {}
                Some(n) => out.push(format!("{path} has {n} channels, so it sounds as if it were everywhere: make it mono")),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use steel_registry::RegistryEntry as _;

    use super::*;
    use crate::mods::weld_api::bundle::{Patches, content_json};
    use crate::mods::weld_api::loot::Loot;

    fn registrar(registry: &mut steel_registry::Registry) -> Registrar<'_> {
        let mut reg = Registrar::new(registry);
        reg.owner = "gems";
        reg
    }

    /// An Ogg Vorbis file's start, with this many channels.
    fn ogg(channels: u8) -> Vec<u8> {
        [b"OggS".as_slice(), &[0; 25], b"\x01vorbis\0\0\0\0", &[channels], &[0; 40]].concat()
    }

    #[test]
    fn sounds_and_a_blocks_own_reach_the_bundle() {
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = registrar(&mut registry);
        let _ = reg.block("quiet").copy_of("minecraft:stone").drops(Loot::nothing()).sounds(BlockSounds::of("minecraft:stone")).register();
        assert!(reg.out.block_sounds.is_empty() && reg.out.bundle_format() < 12, "it sounds as before");
        let chime = reg.sound("chime").range(24.5).register();
        let hum = reg.sound("deep/hum").subtitle("Humming").register();
        let sounds = BlockSounds::of("minecraft:amethyst_block").step(chime).fall(hum).hit("minecraft:block.bell.use").pitch(0.5);
        let _ = reg.block("gong").copy_of("minecraft:stone").drops(Loot::nothing()).sounds(sounds).register();
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!((chime.name(), hum.to_string().as_str()), ("gems:chime", "gems:deep/hum"));

        let c: Value = serde_json::from_str(&content_json(&reg.out, &Patches::new())).unwrap();
        assert_eq!(c["bundle_format"], 12);
        assert_eq!(c["vanilla_sound_events"], 1991, "as Minecraft 26.3 counts them");
        assert_eq!(c["sounds"], json!([{ "id": "gems:chime", "range": 24.5 }, { "id": "gems:deep/hum", "range": null }]));
        assert!(c["entries"][0]["block"].get("sounds").is_none());
        assert_eq!(
            c["entries"][1]["block"]["sounds"],
            json!({ "break": "minecraft:block.amethyst_block.break", "step": "gems:chime", "place": "minecraft:block.amethyst_block.place",
                "hit": "minecraft:block.bell.use", "fall": "gems:deep/hum", "volume": 1.0, "pitch": 0.5 })
        );
    }

    #[test]
    fn mistakes_are_reported() {
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = registrar(&mut registry);
        let _ = reg.sound("hum").register();
        let _ = reg.sound("hum").register();
        let _ = reg.sound("Hum").register();
        let _ = reg.sound("far").range(f32::NAN).register();
        for (name, sounds) in [
            ("a", BlockSounds::all("minecraft:block.anvil.lend")),
            ("b", BlockSounds::of("minecraft:nothing")),
            ("c", BlockSounds::new().volume(-1.0)),
        ] {
            let _ = reg.block(name).copy_of("minecraft:stone").drops(Loot::nothing()).sounds(sounds).register();
        }
        let errors = reg.errors.join("\n");
        for expected in [
            "sound \"gems:hum\" is registered twice",
            "\"Hum\" is not a valid name",
            "sound \"gems:far\": its range must be above 0",
            "block \"gems:a\": sounds: \"minecraft:block.anvil.lend\" is not a sound yet; did you mean \"minecraft:block.anvil.land\"?",
            "block \"gems:b\": sounds: \"minecraft:nothing\" is not a block",
            "block \"gems:c\": sounds: its volume must be 0 or more",
        ] {
            assert!(errors.contains(expected), "missing {expected} in:\n{errors}");
        }
        assert_eq!(reg.errors.len(), 6, "{errors}");
    }

    #[test]
    fn sounds_json_is_written_for_the_files_there_are() {
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = registrar(&mut registry);
        for (name, subtitle, range) in [("hum", Some("Humming"), None), ("step", None, Some(8.0)), ("step_9", None, None), ("own", Some("Mine"), None), ("gone", None, None)] {
            let mut b = reg.sound(name);
            if let Some(s) = subtitle {
                b = b.subtitle(s);
            }
            if let Some(r) = range {
                b = b.range(r);
            }
            let _ = b.register();
        }
        let (mono, stereo) = (ogg(1), ogg(2));
        let assets: Vec<(&str, &[u8])> = vec![
            ("assets/gems/sounds/hum.ogg", &mono),
            ("assets/gems/sounds/step_10.ogg", &mono),
            ("assets/gems/sounds/step_2.ogg", &stereo),
            ("assets/gems/sounds/step_9.ogg", b"RIFF"),
            ("assets/gems/sounds/step_up.ogg", &mono),
            ("assets/gems/sounds.json", br#"{ "own": { "sounds": ["gems:hum"] } }"#),
            ("assets/gems/lang/en_us.json", br#"{ "subtitles.gems.own": "Kept" }"#),
        ];
        let mut files: BTreeMap<String, Vec<u8>> = assets.iter().map(|(p, b)| ((*p).to_owned(), b.to_vec())).collect();
        add_files(&reg.out, &mut files);
        let read = |path: &str| -> Value { serde_json::from_slice(&files[path]).unwrap() };
        assert_eq!(
            read("assets/gems/sounds.json"),
            json!({
                "own": { "sounds": ["gems:hum"] },
                "hum": { "sounds": [{ "name": "gems:hum" }], "subtitle": "subtitles.gems.hum" },
                "step": { "sounds": [{ "name": "gems:step_2", "attenuation_distance": 8 }, { "name": "gems:step_10", "attenuation_distance": 8 }] },
                "step_9": { "sounds": [{ "name": "gems:step_9" }] },
            })
        );
        assert_eq!(read("assets/gems/lang/en_us.json"), json!({ "subtitles.gems.own": "Kept", "subtitles.gems.hum": "Humming" }));
        let told = warnings(&reg.out, &assets);
        assert_eq!(told.len(), 3, "{told:?}");
        assert!(told[0].starts_with("assets/gems/sounds/step_2.ogg has 2 channels"), "{told:?}");
        assert!(told[1].starts_with("assets/gems/sounds/step_9.ogg isn't Ogg Vorbis"), "{told:?}");
        assert!(told[2].starts_with("sound \"gems:gone\" is silent"), "{told:?}");
    }

    /// Bug G1: the number on the wire is vanilla's count and up; names are only for players without Weld Client.
    #[test]
    fn example_gems_sounds_follow_vanillas() {
        crate::bootstrap::init_globals();
        let hum = REGISTRY.sound_events.by_key(&"example_gems:polish_hum".parse().unwrap()).expect("Example Gems hums");
        let r = crate::mods::weld_api::registered().unwrap();
        assert!(hum.id() >= r.vanilla_sound_events);
        assert_eq!(REGISTRY.sound_events.len(), r.vanilla_sound_events + r.sounds.len());
        assert!(matches!(holder(hum), SoundEventHolder::Registry(_)));
        let mut told = warnings(r, &crate::mods::weld_api::bundle::assets(r));
        told.retain(|t| !t.contains("weld_test")); // the tests' own sound has no file
        assert_eq!(told, [""; 0]);
    }
}
