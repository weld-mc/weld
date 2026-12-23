//! The words for a building the world generates (step9h.md): the same file for woven mods and packages (`weld-mod` includes
//! it).

/// A building being made, as both forms' builders collect it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildingSpec {
    pub(crate) biomes: Vec<String>,
    pub(crate) every: u32,
    /// Its lowest layer's height, between these; without it, on the ground.
    pub(crate) underground: Option<(i32, i32)>,
    pub(crate) sunk: i32,
    pub(crate) processors: Option<String>,
}

impl Default for BuildingSpec {
    fn default() -> Self {
        Self { biomes: Vec::new(), every: 32, underground: None, sunk: 0, processors: None }
    }
}

/// The builder's words, for a `self.spec`.
macro_rules! building_words {
    () => {
        /// Where it generates: a biome or a `#tag` of them, again for more. Without it, everywhere in the overworld.
        pub fn in_biomes(mut self, biomes: &str) -> Self {
            self.spec.biomes.push(biomes.to_owned());
            self
        }
        /// About how many chunks there are from one to the next (32 until set; vanilla's villages have 34). Where the biome
        /// is another one, that place stays empty.
        pub const fn every(mut self, chunks: u32) -> Self {
            self.spec.every = chunks;
            self
        }
        /// Under the ground, its lowest layer somewhere between these heights (the `y` of a block).
        pub const fn underground(mut self, lowest: i32, highest: i32) -> Self {
            self.spec.underground = Some((lowest, highest));
            self
        }
        /// How many layers are below the ground. Without it, its lowest layer takes the place of the grass, so a floor is
        /// level with the land.
        pub const fn sunk(mut self, blocks: i32) -> Self {
            self.spec.sunk = blocks;
            self
        }
        /// A processor list that changes blocks while it's built (`data/<mod id>/worldgen/processor_list/`), or one of
        /// vanilla's: `.processors("minecraft:mossify_20_percent")`.
        pub fn processors(mut self, list: &str) -> Self {
            self.spec.processors = Some(list.to_owned());
            self
        }
    };
}
pub(crate) use building_words;
