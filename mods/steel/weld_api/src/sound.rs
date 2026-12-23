//! The words a mod uses for sounds (step9g.md): the same file for woven mods and packages (`weld-mod` includes it).

use std::fmt;

/// A sound a mod registered (`reg.sound("polish_hum")`), or by `name()` any other: wherever a sound is asked for, this
/// or a name such as `"minecraft:block.anvil.land"` fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sound(pub(crate) &'static str);

impl Sound {
    /// Its full name, "example_gems:polish_hum".
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0
    }
}

impl AsRef<str> for Sound {
    fn as_ref(&self) -> &str {
        self.0
    }
}

impl fmt::Display for Sound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// Which of the game's volume sliders a sound is under.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoundKind {
    Master,
    Music,
    /// "Jukebox/Note Blocks".
    Records,
    Weather,
    #[default]
    Blocks,
    Hostile,
    /// "Friendly Creatures".
    Neutral,
    Players,
    Ambient,
    Voice,
    Ui,
}

/// A block's sounds (`.sounds(..)` on a block): `BlockSounds::of("minecraft:amethyst_block").step(chime)`. What's left out
/// stays as the copied block has it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlockSounds {
    pub(crate) like: Option<String>,
    /// Breaking, stepping, placing, hitting and falling, in SteelMC's order.
    pub(crate) sounds: [Option<String>; 5],
    pub(crate) volume: Option<f32>,
    pub(crate) pitch: Option<f32>,
}

impl BlockSounds {
    /// Those of the copied block, to change some.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Those of another block, vanilla's or a mod's that registered before this one.
    #[must_use]
    pub fn of(block: &str) -> Self {
        Self { like: Some(block.to_owned()), ..Self::default() }
    }

    /// One sound for everything.
    #[must_use]
    pub fn all(sound: impl AsRef<str>) -> Self {
        Self { sounds: std::array::from_fn(|_| Some(sound.as_ref().to_owned())), ..Self::default() }
    }

    fn with(mut self, i: usize, sound: &str) -> Self {
        self.sounds[i] = Some(sound.to_owned());
        self
    }

    /// When it breaks.
    #[must_use]
    pub fn break_(self, sound: impl AsRef<str>) -> Self {
        self.with(0, sound.as_ref())
    }
    /// When someone walks on it.
    #[must_use]
    pub fn step(self, sound: impl AsRef<str>) -> Self {
        self.with(1, sound.as_ref())
    }
    /// When it's placed.
    #[must_use]
    pub fn place(self, sound: impl AsRef<str>) -> Self {
        self.with(2, sound.as_ref())
    }
    /// While it's being mined.
    #[must_use]
    pub fn hit(self, sound: impl AsRef<str>) -> Self {
        self.with(3, sound.as_ref())
    }
    /// When someone falls on it.
    #[must_use]
    pub fn fall(self, sound: impl AsRef<str>) -> Self {
        self.with(4, sound.as_ref())
    }
    /// How loud they all are (1.0 is normal).
    #[must_use]
    pub const fn volume(mut self, volume: f32) -> Self {
        self.volume = Some(volume);
        self
    }
    /// How high they all are (1.0 is normal, 0.5 to 2.0).
    #[must_use]
    pub const fn pitch(mut self, pitch: f32) -> Self {
        self.pitch = Some(pitch);
        self
    }
}
