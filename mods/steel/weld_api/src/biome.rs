//! The words for a mod's biome (step9j.md): the same file for woven mods and packages (`weld-mod` includes it).

use super::Step;

/// Something in a biome with a colour of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Colored {
    Sky,
    Fog,
    Water,
    WaterFog,
    Grass,
    Leaves,
    DryLeaves,
}

/// A biome being made, as both forms' builders collect it.
#[derive(Debug, Clone, PartialEq)]
pub struct BiomeSpec {
    pub(crate) base: Option<String>,
    pub(crate) rain: Option<bool>,
    pub(crate) temperature: Option<f32>,
    pub(crate) downfall: Option<f32>,
    pub(crate) colors: Vec<(Colored, u32)>,
    pub(crate) music: Option<String>,
    pub(crate) hum: Option<String>,
    pub(crate) particles: Option<(String, f32)>,
    /// Placed features: with a step it generates them, without it doesn't.
    pub(crate) features: Vec<(String, Option<Step>)>,
    /// Mob, weight, the least and the most in a group.
    pub(crate) creatures: Vec<(String, u32, (u32, u32))>,
    pub(crate) no_creatures: bool,
    pub(crate) no_structures: bool,
    pub(crate) tags: Vec<String>,
    /// Vanilla biomes (or a `#tag`) and the share of them it takes.
    pub(crate) instead_of: Vec<(String, f32)>,
    pub(crate) in_caves: Option<f32>,
    /// A mod's dimension, and the share of its land under which it is.
    pub(crate) in_caves_of: Vec<(String, f32)>,
    pub(crate) surface_of: Option<String>,
    /// A block or `#tag`, and what is there instead.
    pub(crate) replaces: Vec<(String, String)>,
    /// The uppermost block, the one under it, and how many of those.
    pub(crate) ground: Option<(String, String, u32)>,
    pub(crate) sea_floor: Option<(String, String, u32)>,
    pub(crate) size: u32,
}

impl Default for BiomeSpec {
    fn default() -> Self {
        Self {
            base: None,
            rain: None,
            temperature: None,
            downfall: None,
            colors: Vec::new(),
            music: None,
            hum: None,
            particles: None,
            features: Vec::new(),
            creatures: Vec::new(),
            no_creatures: false,
            no_structures: false,
            tags: Vec::new(),
            instead_of: Vec::new(),
            in_caves: None,
            in_caves_of: Vec::new(),
            surface_of: None,
            replaces: Vec::new(),
            ground: None,
            sea_floor: None,
            size: 400,
        }
    }
}

impl BiomeSpec {
    pub(crate) fn color(&mut self, of: Colored, rgb: u32) {
        self.colors.retain(|(c, _)| *c != of);
        self.colors.push((of, rgb));
    }
}

/// The builder's words, for a `self.spec`.
macro_rules! biome_words {
    () => {
        /// The vanilla biome it is like: what isn't said here is as there. When the mod is removed, land of this biome becomes that
        /// one.
        pub fn copy_of(mut self, biome: &str) -> Self {
            self.spec.base = Some(biome.to_owned());
            self
        }
        /// Where it is: in place of a vanilla biome (or a `#tag` of them), in this share of it, 0.0 to 1.0. Again for more.
        /// `.instead_of("#minecraft:is_forest", 0.1)`: a tenth of the forests. In land made from then on.
        pub fn instead_of(mut self, biome: &str, share: f32) -> Self {
            self.spec.instead_of.push((biome.to_owned(), share));
            self
        }
        /// Where it is: in the overworld's caves, under this share of the land, 0.0 to 1.0. Vanilla's own cave biomes stay.
        pub const fn in_caves(mut self, share: f32) -> Self {
            self.spec.in_caves = Some(share);
            self
        }
        /// The same in a mod's dimension of the overworld's land: `.in_caves_of("ruby_depths", 0.3)`.
        pub fn in_caves_of(mut self, dimension: &str, share: f32) -> Self {
            self.spec.in_caves_of.push((dimension.to_owned(), share));
            self
        }
        /// About how many blocks one patch of it is wide, 64 to 4000 (400 until set).
        pub const fn size(mut self, blocks: u32) -> Self {
            self.spec.size = blocks;
            self
        }
        /// Whether it rains there.
        pub const fn rain(mut self, does: bool) -> Self {
            self.spec.rain = Some(does);
            self
        }
        /// It snows there, and water freezes.
        pub const fn snow(mut self) -> Self {
            self.spec.rain = Some(true);
            self.spec.temperature = Some(0.0);
            self
        }
        /// How warm it is: under 0.15 it snows; plains have 0.8, a desert 2.0. Grass and leaves without a colour of their own
        /// follow it.
        pub const fn temperature(mut self, degrees: f32) -> Self {
            self.spec.temperature = Some(degrees);
            self
        }
        /// How wet it is, 0.0 to 1.0, for the colour of grass and leaves.
        pub const fn downfall(mut self, wet: f32) -> Self {
            self.spec.downfall = Some(wet);
            self
        }
        /// The sky's colour, `0xRRGGBB`.
        pub fn sky(mut self, rgb: u32) -> Self {
            self.spec.color(words::Colored::Sky, rgb);
            self
        }
        /// The fog's colour, far away.
        pub fn fog(mut self, rgb: u32) -> Self {
            self.spec.color(words::Colored::Fog, rgb);
            self
        }
        /// The water's colour.
        pub fn water(mut self, rgb: u32) -> Self {
            self.spec.color(words::Colored::Water, rgb);
            self
        }
        /// The fog's colour under water.
        pub fn water_fog(mut self, rgb: u32) -> Self {
            self.spec.color(words::Colored::WaterFog, rgb);
            self
        }
        /// The grass's colour.
        pub fn grass(mut self, rgb: u32) -> Self {
            self.spec.color(words::Colored::Grass, rgb);
            self
        }
        /// The leaves' colour (of trees whose leaves take the biome's, as oaks).
        pub fn leaves(mut self, rgb: u32) -> Self {
            self.spec.color(words::Colored::Leaves, rgb);
            self
        }
        /// The colour of dry leaves on the ground.
        pub fn dry_leaves(mut self, rgb: u32) -> Self {
            self.spec.color(words::Colored::DryLeaves, rgb);
            self
        }
        /// The music played there now and then: a sound of the mod's or `minecraft:music.overworld.cherry_grove`.
        pub fn music(mut self, sound: &str) -> Self {
            self.spec.music = Some(sound.to_owned());
            self
        }
        /// A sound that is always there, as the Nether's biomes have.
        pub fn hum(mut self, sound: &str) -> Self {
            self.spec.hum = Some(sound.to_owned());
            self
        }
        /// Particles in the air: one that needs nothing else, as `minecraft:ash`, and how likely one is in a block at a time (vanilla's have
        /// 0.006 to 0.12).
        pub fn particles(mut self, particle: &str, chance: f32) -> Self {
            self.spec.particles = Some((particle.to_owned(), chance));
            self
        }
        /// Has it generate a placed feature, a file's or vanilla's, as `reg.generate(..)` does for other biomes.
        pub fn generate(mut self, feature: &str, step: Step) -> Self {
            self.spec.features.push((feature.to_owned(), Some(step)));
            self
        }
        /// Leaves out a placed feature the copied biome generates.
        pub fn dont_generate(mut self, feature: &str) -> Self {
            self.spec.features.push((feature.to_owned(), None));
            self
        }
        /// Animals that come with new land: a vanilla one, how often against the others (a cow has 8), and how many together.
        /// A mod's own mob says so itself: `.spawn(Spawn::in_biomes("<mod>:<biome>").in_new_chunks(..))`.
        pub fn creature(mut self, mob: &str, weight: u32, group: std::ops::RangeInclusive<u32>) -> Self {
            self.spec.creatures.push((mob.to_owned(), weight, (*group.start(), *group.end())));
            self
        }
        /// None of the copied biome's animals come with new land.
        pub const fn no_creatures(mut self) -> Self {
            self.spec.no_creatures = true;
            self
        }
        /// None of the structures the copied biome has (strongholds may still be under it).
        pub const fn no_structures(mut self) -> Self {
            self.spec.no_structures = true;
            self
        }
        /// Its ground is laid as in this vanilla biome of the same land (the copied one's until set): `minecraft:desert` for sand on sandstone.
        pub fn surface_of(mut self, biome: &str) -> Self {
            self.spec.surface_of = Some(biome.to_owned());
            self
        }
        /// Has one block (or a `#tag` of them) be another there: `.replaces("minecraft:stone", "ruby_stone")`. The first that fits
        /// counts. Air, water, lava and bedrock stay. A block without a `:` is the mod's own.
        pub fn replaces(mut self, what: &str, with: &str) -> Self {
            self.spec.replaces.push((what.to_owned(), with.to_owned()));
            self
        }
        /// What one walks on: a block of `top`, and `deep` blocks (up to 32) of `under` below it. In caves on every floor, else on the land.
        /// `.ground("ruby_moss", "minecraft:dirt", 3)`.
        pub fn ground(mut self, top: &str, under: &str, deep: u32) -> Self {
            self.spec.ground = Some((top.to_owned(), under.to_owned(), deep));
            self
        }
        /// The same under water.
        pub fn sea_floor(mut self, top: &str, under: &str, deep: u32) -> Self {
            self.spec.sea_floor = Some((top.to_owned(), under.to_owned(), deep));
            self
        }
        /// Puts it in a biome tag. It's in all of the copied biome's already.
        pub fn in_tag(mut self, tag: &str) -> Self {
            self.spec.tags.push(tag.to_owned());
            self
        }
    };
}
pub(crate) use biome_words;
