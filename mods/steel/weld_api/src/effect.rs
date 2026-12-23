//! The words a mod uses for effects and potions (step9g.md): the same file for woven mods and packages (`weld-mod`
//! includes it).

/// An effect a mod registered (`reg.effect("ruby_sight")`): wherever one is asked for, this or a name such as
/// `"minecraft:speed"` fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModEffect(pub(crate) &'static str);

impl ModEffect {
    /// Its full name, "example_gems:ruby_sight".
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0
    }
}

impl AsRef<str> for ModEffect {
    fn as_ref(&self) -> &str {
        self.0
    }
}

/// A potion a mod registered (`reg.potion("ruby_sight")`). `ctx.give(&potion.bottle(), 1)` gives a player one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModPotion(pub(crate) &'static str);

impl ModPotion {
    /// Its full name, "example_gems:ruby_sight".
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0
    }
    fn in_item(self, item: &str) -> String {
        format!("minecraft:{item}[potion_contents={{potion:\"{}\"}}]", self.0)
    }
    /// A bottle to drink, as an item to give or drop.
    #[must_use]
    pub fn bottle(self) -> String {
        self.in_item("potion")
    }
    /// A splash potion.
    #[must_use]
    pub fn splash(self) -> String {
        self.in_item("splash_potion")
    }
    /// A lingering potion.
    #[must_use]
    pub fn lingering(self) -> String {
        self.in_item("lingering_potion")
    }
    /// An arrow with it.
    #[must_use]
    pub fn arrow(self) -> String {
        self.in_item("tipped_arrow")
    }
}

impl AsRef<str> for ModPotion {
    fn as_ref(&self) -> &str {
        self.0
    }
}

/// What an effect is to whoever has it: the colour of its text, and its place in the inventory's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EffectKind {
    Beneficial,
    Harmful,
    #[default]
    Neutral,
}

/// An effect being made, as both forms' builders collect it (its hooks are the builder's own).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct EffectSpec {
    pub(crate) kind: EffectKind,
    pub(crate) color: Option<u32>,
    pub(crate) particle: Option<String>,
    pub(crate) sound: Option<String>,
    pub(crate) changes: Vec<(String, super::Change, f64)>,
    pub(crate) name: Option<String>,
}

/// The effect builder's words, for a `self.spec`.
macro_rules! effect_words {
    () => {
        /// Good for whoever has it (blue in tooltips), as speed.
        pub const fn beneficial(mut self) -> Self {
            self.spec.kind = EffectKind::Beneficial;
            self
        }
        /// Bad for whoever has it (red in tooltips), as poison.
        pub const fn harmful(mut self) -> Self {
            self.spec.kind = EffectKind::Harmful;
            self
        }
        /// Neither, as glowing: what it is until set.
        pub const fn neutral(mut self) -> Self {
            self.spec.kind = EffectKind::Neutral;
            self
        }
        /// The colour of its swirls and of a potion of it, `0xRRGGBB`.
        pub const fn color(mut self, rgb: u32) -> Self {
            self.spec.color = Some(rgb);
            self
        }
        /// Another particle around whoever has it than the coloured swirls: the mod's own (`Registrar::particle`), or a
        /// name of one that takes nothing with it.
        pub fn particle(mut self, particle: impl AsRef<str>) -> Self {
            self.spec.particle = Some(particle.as_ref().to_owned());
            self
        }
        /// A sound when someone gets it.
        pub fn sound(mut self, sound: impl AsRef<str>) -> Self {
            self.spec.sound = Some(sound.as_ref().to_owned());
            self
        }
        /// Changes an attribute while it lasts, by `amount` for each level:
        /// `.changes("minecraft:max_health", Change::Add, 4.0)`. As often as needed.
        pub fn changes(mut self, attribute: impl AsRef<str>, how: Change, amount: f64) -> Self {
            self.spec.changes.push((attribute.as_ref().to_owned(), how, amount));
            self
        }
        /// What players read. Without it: its name in title case. An `effect.<mod>.<name>` in the mod's language files wins.
        pub fn name(mut self, text: &str) -> Self {
            self.spec.name = Some(text.to_owned());
            self
        }
    };
}
pub(crate) use effect_words;

/// A potion being made.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PotionSpec {
    pub(crate) effects: Vec<(String, i32, u32)>,
    pub(crate) name: Option<String>,
}

/// The potion builder's words, for a `self.spec`.
macro_rules! potion_words {
    () => {
        /// What it gives: an effect for `ticks` (20 a second; -1 for good) at `level`, 1 and up. As often as needed. For one
        /// that works at once (`minecraft:instant_health`) the ticks don't count.
        pub fn effect(mut self, effect: impl AsRef<str>, ticks: i32, level: u32) -> Self {
            self.spec.effects.push((effect.as_ref().to_owned(), ticks, level));
            self
        }
        /// What it's of, "Ruby Sight": the bottle is then "Potion of Ruby Sight", and so on. Without it: its name in title
        /// case. An `item.minecraft.potion.effect.<mod>.<name>` in the mod's language files wins.
        pub fn name(mut self, text: &str) -> Self {
            self.spec.name = Some(text.to_owned());
            self
        }
    };
}
pub(crate) use potion_words;
