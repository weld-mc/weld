//! The words for a mod's dimension (step9j.md): the same file for woven mods and packages (`weld-mod` includes it).

/// A shape of land the server can make.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Land {
    /// The overworld's: hills, seas and caves, -64 to 320.
    Overworld,
    /// The Nether's: one big cave with a roof, 0 to 128.
    Nether,
    /// The End's: islands in nothing.
    End,
}

/// A dimension that stays at one time of the day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Always {
    Day,
    Night,
}

/// A portal to a dimension (`.portal(..)`): a frame of blocks as the Nether's, 2 to 21 wide and 3 to 21 high inside, and what lights it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Portal {
    pub(crate) frame: String,
    pub(crate) lit_with: String,
    pub(crate) color: u32,
}

impl Portal {
    /// What its frame is built of; a name without a `:` is the mod's own. On the other side one is built of the same.
    #[must_use]
    pub fn frame(block: &str) -> Self {
        Self { frame: block.to_owned(), lit_with: "minecraft:flint_and_steel".to_owned(), color: 0x70_30_D0 }
    }
    /// The item (or `#tag` of them) used on the inside of the frame. One that wears out does, any other stays. Flint and steel until set.
    #[must_use]
    pub fn lit_with(mut self, item: &str) -> Self {
        item.clone_into(&mut self.lit_with);
        self
    }
    /// The colour of its swirl, `0xRRGGBB`. The mod's own `textures/block/<dimension>_portal.png` wins.
    #[must_use]
    pub const fn color(mut self, rgb: u32) -> Self {
        self.color = rgb;
        self
    }
}

/// A dimension being made, as both forms' builders collect it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DimensionSpec {
    pub(crate) land: Option<Land>,
    /// Biomes and their weights.
    pub(crate) biomes: Vec<(String, u32)>,
    pub(crate) everywhere: bool,
    /// Names of biomes and blocks that may be missing, as another mod's.
    pub(crate) if_there: Vec<String>,
    /// What the last call named, for `if_there`.
    pub(crate) named: Vec<String>,
    /// How wide a patch of one biome is.
    pub(crate) size: Option<u32>,
    /// A block or `#tag`, and what is there instead.
    pub(crate) replaces: Vec<(String, String)>,
    pub(crate) sky: Option<u32>,
    pub(crate) fog: Option<u32>,
    pub(crate) light: Option<f32>,
    pub(crate) always: Option<Always>,
    pub(crate) no_sky: bool,
    pub(crate) clouds: Option<bool>,
    pub(crate) beds: Option<bool>,
    pub(crate) anchors: Option<bool>,
    pub(crate) water_evaporates: bool,
    pub(crate) scale: Option<f64>,
    pub(crate) no_structures: bool,
    pub(crate) portal: Option<Portal>,
}

/// The builder's words, for a `self.spec`.
macro_rules! dimension_words {
    () => {
        /// The shape of its land: `Land::Overworld`, `Land::Nether` or `Land::End`. It has that one's height, seas, caves and structures, but
        /// other hills: it has a seed of its own.
        pub const fn land(mut self, land: words::Land) -> Self {
            self.spec.land = Some(land);
            self
        }
        /// A biome it has, one of the mods' or a vanilla one of that land, and how often against the others. Again for more; without any it
        /// has the land's own. They are on dry land: oceans, rivers, beaches and vanilla's cave biomes stay, and so does the End's middle
        /// island.
        pub fn biome(mut self, biome: &str, weight: u32) -> Self {
            self.spec.biomes.push((biome.to_owned(), weight));
            self.spec.named = vec![biome.to_owned()];
            self
        }
        /// The biome or blocks of the call before may be missing: `.biome("other_mod:marsh", 1).if_there()`. Without it, the server doesn't
        /// start when another mod's are gone.
        pub fn if_there(mut self) -> Self {
            self.spec.if_there.append(&mut self.spec.named);
            self
        }
        /// Its biomes are also where oceans, rivers, beaches and cave biomes would be. Water stays where it is.
        pub const fn everywhere(mut self) -> Self {
            self.spec.everywhere = true;
            self
        }
        /// About how many blocks one patch of a biome is wide, 64 to 4000 (400 until set).
        pub const fn size(mut self, blocks: u32) -> Self {
            self.spec.size = Some(blocks);
            self
        }
        /// Has one block (or a `#tag` of them) be another there: `.replaces("minecraft:stone", "ruby_stone")`. The first that fits
        /// counts, before what its biomes ask. Air, water, lava and bedrock stay. A block without a `:` is the mod's own.
        pub fn replaces(mut self, what: &str, with: &str) -> Self {
            self.spec.replaces.push((what.to_owned(), with.to_owned()));
            self.spec.named = vec![what.to_owned(), with.to_owned()];
            self
        }
        /// The sky's colour, `0xRRGGBB`, over the biomes' own.
        pub const fn sky(mut self, rgb: u32) -> Self {
            self.spec.sky = Some(rgb);
            self
        }
        /// The fog's colour, far away, over the biomes' own.
        pub const fn fog(mut self, rgb: u32) -> Self {
            self.spec.fog = Some(rgb);
            self
        }
        /// How bright it is where no light comes, 0.0 to 1.0: the overworld has 0.0, the Nether 0.1, the End 0.25.
        pub const fn light(mut self, level: f32) -> Self {
            self.spec.light = Some(level);
            self
        }
        /// It's always noon there.
        pub const fn day(mut self) -> Self {
            self.spec.always = Some(words::Always::Day);
            self
        }
        /// It's always midnight there, and monsters come out. `.sky(..)` and `.fog(..)` are the colours as said, not darkened.
        pub const fn night(mut self) -> Self {
            self.spec.always = Some(words::Always::Night);
            self
        }
        /// No light comes from above, and there's no sun, moon, stars or weather, as in the Nether.
        pub const fn no_sky(mut self) -> Self {
            self.spec.no_sky = true;
            self
        }
        /// Whether it has clouds.
        pub const fn clouds(mut self, has: bool) -> Self {
            self.spec.clouds = Some(has);
            self
        }
        /// Whether beds work there, or blow up as in the Nether.
        pub const fn beds(mut self, work: bool) -> Self {
            self.spec.beds = Some(work);
            self
        }
        /// Whether respawn anchors work there, or blow up as in the overworld.
        pub const fn anchors(mut self, work: bool) -> Self {
            self.spec.anchors = Some(work);
            self
        }
        /// Water from a bucket is gone at once, as in the Nether.
        pub const fn water_evaporates(mut self) -> Self {
            self.spec.water_evaporates = true;
            self
        }
        /// How many blocks of the overworld one of its blocks is, for portals: the Nether has 8.0.
        pub const fn scale(mut self, blocks: f64) -> Self {
            self.spec.scale = Some(blocks);
            self
        }
        /// A portal there and back: `.portal(Portal::frame("ruby_block").lit_with("ruby").color(0xd02040))`. Players build and light it in any
        /// other dimension; the way back leads to the overworld.
        pub fn portal(mut self, portal: words::Portal) -> Self {
            self.spec.portal = Some(portal);
            self.spec.named.clear();
            self
        }
        /// None of the land's structures.
        pub const fn no_structures(mut self) -> Self {
            self.spec.no_structures = true;
            self
        }
    };
}
pub(crate) use dimension_words;
