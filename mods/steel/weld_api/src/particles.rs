//! Particles a mod adds (design, step9g.md): `reg.particle("ruby_sparkle").glows().rises().register()` for
//! `assets/<mod>/textures/particle/ruby_sparkle.png`, and `ctx.world().particles(pos, sparkle).count(5).send()`.
//!
//! - They're types without a payload, after vanilla's by number: Weld Client registers the same ones and draws them from
//!   their `Look` in the bundle (format 13). Vanilla's that take a colour, block or item go through `Particle`.
//! - Weld writes `particles/<name>.json` for the pictures it finds (`add_files`); the mod's own file wins.
//! - With `require_companion = false` a mod's particles aren't sent: a player without Weld Client would be disconnected.

use std::collections::BTreeMap;
use std::sync::Arc;

use glam::DVec3;
use serde_json::json;

use steel_registry::item_stack_template::ItemStackTemplate;
use steel_registry::particle_type::{
    BlockParticleOption, ColorParticleOption, DustColorTransitionOptions, DustParticleOptions, ItemParticleOption, ParticleData, ParticleType,
    PowerParticleOption, SimpleParticleOptions, SpellParticleOption,
};
use steel_registry::{REGISTRY, RegistryExt as _};
use steel_utils::{ArgbColor, DowncastType as _, Identifier, RgbColor};

use crate::world::World;

use super::hooks::Pos;
use super::sounds::{did_you_mean, files_of};
use super::{Registered, Registrar};

#[path = "particle.rs"]
mod words;
pub(crate) use words::With;
pub use words::{Look, ModParticle, Particle};

/// The most one call sends: more only costs the players frames.
const MAX_COUNT: u32 = 1000;

/// A registered particle, as the bundle has it.
#[derive(Debug, Clone, PartialEq)]
pub struct ParticleKind {
    pub id: Identifier,
    pub look: Look,
}

/// A particle being added (`Registrar::particle`).
#[must_use = "finish the particle with .register()"]
pub struct ParticleBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    name: String,
    look: Look,
}

impl<'r, 'a> ParticleBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, name: name.to_owned(), look: Look::default() }
    }

    words::look_words!();

    /// All of it at once (packages send it so).
    pub(crate) fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    /// Adds the particle, `<mod id>:<name>`.
    pub fn register(self) -> ModParticle {
        let Self { reg, name, look } = self;
        let Some(id) = reg.own_key(&name) else { return ModParticle("") };
        let handle = ModParticle(Box::leak(id.to_string().into_boxed_str()));
        // What Weld Client takes, too.
        let wrong = if !(look.size > 0.0 && look.size <= 16.0) {
            Some("its size must be above 0, at most 16 blocks")
        } else if !(1..=12_000).contains(&look.lasts) {
            Some("it must last 1 to 12000 ticks")
        } else if !(look.gravity.abs() <= 10.0) {
            Some("its gravity must be -10 to 10")
        } else {
            None
        };
        if let Some(why) = wrong {
            reg.error(format_args!("particle \"{id}\": {why}"));
            return handle;
        }
        if reg.registry.particle_types.by_key(&id).is_some() {
            reg.error(format_args!("particle \"{id}\" is registered twice"));
            return handle;
        }
        reg.registry.particle_types.register(Box::leak(Box::new(ParticleType::of::<SimpleParticleOptions>(id.clone(), look.always_shown))));
        reg.out.particles.push(ParticleKind { id, look });
        handle
    }
}

/// What the packet has for a particle, or what's wrong with it.
fn data(p: &Particle) -> Result<ParticleData, String> {
    let name = &p.name;
    let types = &REGISTRY.particle_types;
    let Some(kind) = name.parse::<Identifier>().ok().and_then(|id| types.by_key(&id)) else {
        return Err(format!("\"{name}\" is not a particle{}", did_you_mean(name, types.iter().map(|(_, t)| &t.key))));
    };
    let takes = kind.expected_type_key;
    #[expect(clippy::cast_possible_wrap, reason = "a colour's bits")]
    let rgb = |c: u32| RgbColor::new((c & 0xFF_FF_FF) as i32);
    Ok(match &p.with {
        With::Nothing if takes == SimpleParticleOptions::TYPE_KEY => ParticleData::simple(kind),
        With::Nothing if takes == PowerParticleOption::TYPE_KEY => ParticleData::new(kind, PowerParticleOption::new(1.0)),
        With::Dust(color, size) if takes == DustParticleOptions::TYPE_KEY => ParticleData::new(kind, DustParticleOptions::new(rgb(*color), dust_size(*size))),
        With::DustFade(from, to, size) if takes == DustColorTransitionOptions::TYPE_KEY => {
            ParticleData::new(kind, DustColorTransitionOptions::new(rgb(*from), rgb(*to), dust_size(*size)))
        }
        With::Block(block) if takes == BlockParticleOption::TYPE_KEY => {
            let found = block.parse::<Identifier>().ok().and_then(|id| REGISTRY.blocks.by_key(&id));
            ParticleData::new(kind, BlockParticleOption::new(found.ok_or_else(|| format!("\"{block}\" is not a block"))?.default_state()))
        }
        With::Item(item) if takes == ItemParticleOption::TYPE_KEY => {
            let found = item.parse::<Identifier>().ok().and_then(|id| REGISTRY.items.by_key(&id)).ok_or_else(|| format!("\"{item}\" is not an item"))?;
            if found == &*steel_registry::vanilla_items::AIR {
                return Err(format!("\"{item}\" has no picture"));
            }
            let stack = ItemStackTemplate::new(found);
            ParticleData::new(kind, ItemParticleOption::new(stack))
        }
        #[expect(clippy::cast_possible_wrap, reason = "a colour's bits")]
        With::Color(color) if takes == ColorParticleOption::TYPE_KEY => {
            ParticleData::new(kind, ColorParticleOption::new(ArgbColor::new((color | 0xFF_00_00_00) as i32)))
        }
        With::Color(color) if takes == SpellParticleOption::TYPE_KEY => ParticleData::new(kind, SpellParticleOption::new(rgb(*color), 1.0)),
        With::Nothing => return Err(format!("\"{name}\" takes something with it: see `Particle::dust`, `of_block`, `item` and `colored`")),
        _ => return Err(format!("\"{name}\" doesn't take that with it")),
    })
}

/// The sizes the game takes for dust.
const fn dust_size(size: f32) -> f32 {
    if size.is_finite() { size.clamp(0.01, 4.0) } else { 1.0 }
}

/// 0 for a number that isn't one.
fn sane(v: f32) -> f64 {
    if v.is_finite() { f64::from(v) } else { 0.0 }
}

/// Particles about to be shown (`ctx.world().particles(pos, sparkle)`): `.send()` them.
#[must_use = "they're seen once you .send() them"]
pub struct WorldParticles<'a> {
    pub(crate) world: &'a Arc<World>,
    pub(crate) owner: &'static str,
    pub(crate) particle: Particle,
    pub(crate) pos: Pos,
    pub(crate) at: [f64; 3],
    pub(crate) count: u32,
    pub(crate) spread: f32,
    pub(crate) speed: f32,
}

impl WorldParticles<'_> {
    /// Where in the block, from its corner (its middle until set): `.at(0.5, 1.1, 0.5)` is just above it.
    pub const fn at(mut self, x: f64, y: f64, z: f64) -> Self {
        self.at = [x, y, z];
        self
    }
    /// How many (1 until set, at most 1000).
    pub const fn count(mut self, count: u32) -> Self {
        self.count = count;
        self
    }
    /// How far around the place they are, in blocks: most within this, some a bit further.
    pub const fn spread(mut self, blocks: f32) -> Self {
        self.spread = blocks;
        self
    }
    /// How fast they fly off, any way, in blocks a tick (0 until set).
    pub const fn speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }
    /// Shows them to everyone within 32 blocks (512 for `.always_shown()`), when the hook returns.
    pub fn send(self) {
        if self.count == 0 {
            return;
        }
        if !self.at.iter().all(|v| v.is_finite()) {
            log::error!("[Weld API] mod `{}`: particles at {:?}, which isn't a place", self.owner, self.at);
            return;
        }
        let data = match data(&self.particle) {
            Ok(data) => data,
            Err(why) => {
                log::error!("[Weld API] mod `{}`: no particles are shown: {why}", self.owner);
                return;
            }
        };
        let corner = DVec3::new(f64::from(self.pos.x), f64::from(self.pos.y), f64::from(self.pos.z));
        let burst = Burst { data, at: corner + DVec3::from(self.at), count: self.count.min(MAX_COUNT).cast_signed(), spread: sane(self.spread), speed: sane(self.speed) };
        super::writes::queue(self.world, super::writes::Change::Particles(Box::new(burst)));
    }
}

/// Queued particles.
pub(crate) struct Burst {
    data: ParticleData,
    at: DVec3,
    count: i32,
    spread: f64,
    speed: f64,
}

#[cfg(test)]
thread_local! {
    /// What was sent on this thread: the packet's particle, where, how many, the spread and speed.
    pub(crate) static SEEN: std::cell::RefCell<Vec<(ParticleData, DVec3, i32, f64, f64)>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub(crate) fn send(world: &World, b: Burst) {
    let kind = b.data.particle_type();
    let modded = kind.key.namespace != Identifier::VANILLA_NAMESPACE;
    if modded && !super::kept::everyone_has_client() {
        return;
    }
    #[cfg(test)]
    SEEN.with_borrow_mut(|s| s.push((b.data.clone(), b.at, b.count, b.spread, b.speed)));
    let far = modded && kind.override_limiter;
    world.send_particles_with_options(b.data, far, far, b.at, b.count, DVec3::splat(b.spread), b.speed);
}

// ---- Files in the bundle ----

fn pictures<'f>(id: &Identifier, registered: &Registered, has: impl Iterator<Item = &'f str>) -> Vec<String> {
    files_of(id, "textures/particle/", ".png", |name| registered.particles.iter().any(|p| p.id.namespace == id.namespace && p.id.path == name), has)
}

/// Writes `particles/<name>.json` for each: its picture, or `<name>_0`, `<name>_1`, .. shown one after another. One without
/// a picture gets vanilla's round one, as `warnings` told of it. A mod's own file stays.
pub(crate) fn add_files(registered: &Registered, files: &mut BTreeMap<String, Vec<u8>>) {
    for p in &registered.particles {
        let path = format!("assets/{}/particles/{}.json", p.id.namespace, p.id.path);
        if files.contains_key(&path) {
            continue;
        }
        let mut textures: Vec<_> = pictures(&p.id, registered, files.keys().map(String::as_str)).iter().map(|name| format!("{}:{name}", p.id.namespace)).collect();
        if textures.is_empty() {
            textures.push("minecraft:generic_7".to_owned());
        }
        files.insert(path, format!("{:#}\n", json!({ "textures": textures })).into_bytes());
    }
}

/// The particles without a picture, for the log at the start.
#[must_use]
pub fn warnings(registered: &Registered, assets: &[(&str, &[u8])]) -> Vec<String> {
    let has = |path: String| assets.iter().any(|(p, _)| *p == path);
    registered
        .particles
        .iter()
        .filter(|p| !has(format!("assets/{}/particles/{}.json", p.id.namespace, p.id.path)))
        .filter(|p| pictures(&p.id, registered, assets.iter().map(|(p, _)| *p)).is_empty())
        .map(|p| {
            let (owner, name) = (&p.id.namespace, &p.id.path);
            format!("particle \"{}\" has no picture, so a plain dot is shown: there's no assets/{owner}/textures/particle/{name}.png (nor {name}_0.png, {name}_1.png, ..)", p.id)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use steel_registry::RegistryEntry as _;

    use super::*;
    use crate::mods::weld_api::bundle::{Patches, content_json};

    #[test]
    fn particles_reach_the_bundle_and_mistakes_are_reported() {
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.owner = "gems";
        let spark = reg.particle("spark").glows().rises().fades().size(0.25).lasts(30).tint(0xE0_11_5F).register();
        let _ = reg.particle("drop").falls().collides().always_shown().register();
        assert_eq!((spark.name(), reg.errors.len()), ("gems:spark", 0));
        let c: serde_json::Value = serde_json::from_str(&content_json(&reg.out, &Patches::new())).unwrap();
        assert_eq!(c["bundle_format"], 13);
        assert_eq!(c["vanilla_particle_types"], steel_registry::Registry::new_vanilla().particle_types.len());
        assert_eq!(
            c["particles"],
            json!([
                { "id": "gems:spark", "size": 0.25, "lasts": 30, "gravity": -0.1, "glows": true, "fades": true, "tint": 0xE0_11_5F, "collides": false, "always_shown": false },
                { "id": "gems:drop", "size": 0.2, "lasts": 20, "gravity": 0.4, "glows": false, "fades": false, "tint": 0xFF_FF_FF, "collides": true, "always_shown": true },
            ])
        );
        let assets: Vec<(&str, &[u8])> = vec![("assets/gems/textures/particle/spark_1.png", b""), ("assets/gems/textures/particle/spark_0.png", b"")];
        let mut files: BTreeMap<String, Vec<u8>> = assets.iter().map(|(p, b)| ((*p).to_owned(), b.to_vec())).collect();
        add_files(&reg.out, &mut files);
        let read = |path: &str| -> serde_json::Value { serde_json::from_slice(&files[path]).unwrap() };
        assert_eq!(read("assets/gems/particles/spark.json"), json!({ "textures": ["gems:spark_0", "gems:spark_1"] }));
        assert_eq!(read("assets/gems/particles/drop.json"), json!({ "textures": ["minecraft:generic_7"] }));
        let told = warnings(&reg.out, &assets);
        assert!(told.len() == 1 && told[0].starts_with("particle \"gems:drop\" has no picture"), "{told:?}");

        let _ = reg.particle("spark").register();
        let _ = reg.particle("huge").size(17.0).register();
        let _ = reg.particle("never").lasts(0).register();
        let errors = reg.errors.join("\n");
        for expected in ["particle \"gems:spark\" is registered twice", "\"gems:huge\": its size", "\"gems:never\": it must last"] {
            assert!(errors.contains(expected), "missing {expected} in:\n{errors}");
        }
    }

    #[test]
    fn vanillas_get_what_they_take() {
        crate::bootstrap::init_globals();
        for p in [
            Particle::from("minecraft:heart"),
            "minecraft:dragon_breath".into(),
            Particle::dust(0xFF_00_00, 1.0),
            Particle::dust_fading(0xFF_00_00, 0x00_FF_00, f32::NAN),
            Particle::block("minecraft:stone"),
            Particle::of_block("minecraft:falling_dust", "minecraft:sand"),
            Particle::item("minecraft:apple"),
            Particle::colored("minecraft:entity_effect", 0x12_34_56),
            Particle::colored("minecraft:effect", 0x12_34_56),
        ] {
            let data = data(&p).unwrap_or_else(|e| panic!("{p:?}: {e}"));
            // As the game reads it: what SteelMC writes, it reads back the same.
            let mut bytes = Vec::new();
            steel_utils::serial::WriteTo::write(&data, &mut bytes).unwrap();
            let back = <ParticleData as steel_utils::serial::ReadFrom>::read(&mut std::io::Cursor::new(bytes.as_slice())).unwrap();
            assert_eq!(back, data);
        }
        for (p, why) in [
            (Particle::from("minecraft:hart"), "did you mean \"minecraft:heart\"?"),
            ("minecraft:dust".into(), "takes something with it"),
            (Particle::colored("minecraft:heart", 0), "doesn't take that"),
            (Particle::block("minecraft:stonee"), "is not a block"),
            (Particle::item("minecraft:appel"), "is not an item"),
        ] {
            let error = data(&p).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
    }

    #[test]
    fn example_gems_particles_follow_vanillas() {
        crate::bootstrap::init_globals();
        let r = crate::mods::weld_api::registered().unwrap();
        let sparkle = REGISTRY.particle_types.by_key(&"example_gems:ruby_sparkle".parse().unwrap()).expect("Example Gems sparkles");
        assert!(sparkle.id() >= r.vanilla_particle_types);
        assert_eq!(REGISTRY.particle_types.len(), r.vanilla_particle_types + r.particles.len());
        assert_eq!(warnings(r, &crate::mods::weld_api::bundle::assets(r)), [""; 0]);
    }
}
