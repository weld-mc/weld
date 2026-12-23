//! The words a mod uses for particles (step9g.md): the same file for woven mods and packages (`weld-mod` includes it).

/// A particle a mod registered (`reg.particle("ruby_sparkle")`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModParticle(pub(crate) &'static str);

impl ModParticle {
    /// Its full name, "example_gems:ruby_sparkle".
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0
    }
}

impl AsRef<str> for ModParticle {
    fn as_ref(&self) -> &str {
        self.0
    }
}

/// A particle to show: a mod's own (`ModParticle`), a name such as `"minecraft:heart"`, or one of vanilla's that take
/// something with them (`Particle::dust(0xE0115F, 1.0)`).
#[derive(Debug, Clone, PartialEq)]
pub struct Particle {
    pub(crate) name: String,
    pub(crate) with: With,
}

/// What some of vanilla's particles take with them.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum With {
    Nothing,
    Dust(u32, f32),
    DustFade(u32, u32, f32),
    Block(String),
    Item(String),
    Color(u32),
}

impl Particle {
    fn with(name: &str, with: With) -> Self {
        Self { name: name.to_owned(), with }
    }
    /// Redstone's dust in any colour (0xRRGGBB) and size (0.01 to 4.0; 1.0 is redstone's).
    #[must_use]
    pub fn dust(rgb: u32, size: f32) -> Self {
        Self::with("minecraft:dust", With::Dust(rgb, size))
    }
    /// Dust that goes from one colour to another.
    #[must_use]
    pub fn dust_fading(from: u32, to: u32, size: f32) -> Self {
        Self::with("minecraft:dust_color_transition", With::DustFade(from, to, size))
    }
    /// Bits of a block, as when it breaks.
    #[must_use]
    pub fn block(block: impl AsRef<str>) -> Self {
        Self::of_block("minecraft:block", block)
    }
    /// Another of vanilla's that show a block: `Particle::of_block("minecraft:falling_dust", "minecraft:sand")`.
    #[must_use]
    pub fn of_block(name: &str, block: impl AsRef<str>) -> Self {
        Self::with(name, With::Block(block.as_ref().to_owned()))
    }
    /// Bits of an item, as when it's eaten.
    #[must_use]
    pub fn item(item: impl AsRef<str>) -> Self {
        Self::with("minecraft:item", With::Item(item.as_ref().to_owned()))
    }
    /// One of vanilla's that take a colour (0xRRGGBB): `Particle::colored("minecraft:entity_effect", 0xE0115F)`.
    #[must_use]
    pub fn colored(name: &str, rgb: u32) -> Self {
        Self::with(name, With::Color(rgb))
    }
}

impl From<ModParticle> for Particle {
    fn from(p: ModParticle) -> Self {
        Self::with(p.0, With::Nothing)
    }
}

impl From<&str> for Particle {
    fn from(name: &str) -> Self {
        Self::with(name, With::Nothing)
    }
}

/// How a mod's particle looks and moves (both forms' builders set it with `look_words!`).
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    pub(crate) size: f32,
    pub(crate) lasts: u32,
    pub(crate) gravity: f32,
    pub(crate) glows: bool,
    pub(crate) fades: bool,
    pub(crate) tint: u32,
    pub(crate) collides: bool,
    pub(crate) always_shown: bool,
}

impl Default for Look {
    fn default() -> Self {
        Self { size: 0.2, lasts: 20, gravity: 0.0, glows: false, fades: false, tint: 0xFF_FF_FF, collides: false, always_shown: false }
    }
}

/// The builder's words, for a `self.look`.
macro_rules! look_words {
    () => {
        /// How wide it is, in blocks (0.2 until set).
        pub const fn size(mut self, blocks: f32) -> Self {
            self.look.size = blocks;
            self
        }
        /// How long it's there, in ticks (20 until set); some a little longer, so they don't all go at once.
        pub const fn lasts(mut self, ticks: u32) -> Self {
            self.look.lasts = ticks;
            self
        }
        /// It floats up, slowly.
        pub const fn rises(mut self) -> Self {
            self.look.gravity = -0.1;
            self
        }
        /// It drops.
        pub const fn falls(mut self) -> Self {
            self.look.gravity = 0.4;
            self
        }
        /// It's as bright in the dark.
        pub const fn glows(mut self) -> Self {
            self.look.glows = true;
            self
        }
        /// It goes out over the second half of its time.
        pub const fn fades(mut self) -> Self {
            self.look.fades = true;
            self
        }
        /// A colour (0xRRGGBB) its picture is multiplied with: a white picture gets this colour.
        pub const fn tint(mut self, rgb: u32) -> Self {
            self.look.tint = rgb;
            self
        }
        /// It stops at blocks; without this it goes through them.
        pub const fn collides(mut self) -> Self {
            self.look.collides = true;
            self
        }
        /// Seen from far away, and also by players who turned particles down.
        pub const fn always_shown(mut self) -> Self {
            self.look.always_shown = true;
            self
        }
    };
}
pub(crate) use look_words;
