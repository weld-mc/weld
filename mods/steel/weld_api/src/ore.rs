//! The words a mod uses for what the world generates (step9h.md): the same file for woven mods and packages (`weld-mod`
//! includes it).

/// When in a chunk's making something is placed, in vanilla's order. An ore goes in `UndergroundOres`, flowers and trees
/// in `VegetalDecoration`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Step {
    RawGeneration,
    Lakes,
    LocalModifications,
    UndergroundStructures,
    SurfaceStructures,
    Strongholds,
    UndergroundOres,
    UndergroundDecoration,
    FluidSprings,
    VegetalDecoration,
    TopLayerModification,
}

/// How an ore's veins are spread between its lowest and highest place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum OreSpread {
    /// Most halfway, fewer to both ends, as vanilla's iron and diamond.
    #[default]
    Middle,
    /// As many everywhere, as vanilla's coal high up.
    Even,
}

/// An ore being made, as both forms' builders collect it.
#[derive(Debug, Clone, PartialEq)]
pub struct OreSpec {
    /// What's replaced (`#tag` or block), and the block put there.
    pub(crate) replaces: Vec<(String, String)>,
    pub(crate) vein: u32,
    pub(crate) per_chunk: u32,
    /// One try in this many chunks, in place of `per_chunk`.
    pub(crate) one_in: Option<u32>,
    pub(crate) between: (i32, i32),
    pub(crate) spread: OreSpread,
    pub(crate) hidden: f32,
    pub(crate) biomes: Vec<String>,
}

impl Default for OreSpec {
    fn default() -> Self {
        Self {
            replaces: Vec::new(),
            vein: 8,
            per_chunk: 8,
            one_in: None,
            between: (-64, 64),
            spread: OreSpread::Middle,
            hidden: 0.0,
            biomes: Vec::new(),
        }
    }
}

/// The builder's words, for a `self.spec`.
macro_rules! ore_words {
    () => {
        /// What it grows in, and which block it is there: `.replaces("#minecraft:stone_ore_replaceables", "ruby_ore")`. A `#tag`
        /// or a block; the first that fits counts, so stone and deepslate can each have their own. A block without a `:` is
        /// the mod's own.
        pub fn replaces(mut self, what: &str, with: &str) -> Self {
            self.spec.replaces.push((what.to_owned(), with.to_owned()));
            self
        }
        /// About how many blocks a vein has, 1 to 64 (8 until set; vanilla's iron has 9, its coal 17).
        pub const fn vein(mut self, blocks: u32) -> Self {
            self.spec.vein = blocks;
            self
        }
        /// How many veins are tried in each chunk, up to 256 (8 until set). Those that land in air or the wrong stone aren't
        /// placed.
        pub const fn per_chunk(mut self, veins: u32) -> Self {
            self.spec.per_chunk = veins;
            self.spec.one_in = None;
            self
        }
        /// For a rare one: a single vein in one of this many chunks, in place of `.per_chunk(..)`.
        pub const fn one_in(mut self, chunks: u32) -> Self {
            self.spec.one_in = Some(chunks);
            self
        }
        /// The lowest and the highest place, as the `y` of a block (-64 to 64 until set).
        pub const fn between(mut self, lowest: i32, highest: i32) -> Self {
            self.spec.between = (lowest, highest);
            self
        }
        /// Equally many at each height. Without it most are halfway between the lowest and the highest place.
        pub const fn even(mut self) -> Self {
            self.spec.spread = words::OreSpread::Even;
            self
        }
        /// How often a block of it that would touch air is left out, 0.0 to 1.0 (0.0 until set): 1.0 never shows in a cave's
        /// wall, as vanilla's buried ores.
        pub const fn hidden(mut self, chance: f32) -> Self {
            self.spec.hidden = chance;
            self
        }
        /// Where it generates: a biome or a `#tag` of them, again for more. Without it, everywhere in the overworld.
        pub fn in_biomes(mut self, biomes: &str) -> Self {
            self.spec.biomes.push(biomes.to_owned());
            self
        }
    };
}
pub(crate) use ore_words;
