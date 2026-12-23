//! The words a mod uses for attributes (step9g.md): the same file for woven mods and packages (`weld-mod` includes it).

/// An attribute a mod registered (`reg.attribute("gem_luck")`): wherever one is asked for, this or a name such as
/// `"minecraft:max_health"` fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModAttribute(pub(crate) &'static str);

impl ModAttribute {
    /// Its full name, "example_gems:gem_luck".
    #[must_use]
    pub const fn name(self) -> &'static str {
        self.0
    }
}

impl AsRef<str> for ModAttribute {
    fn as_ref(&self) -> &str {
        self.0
    }
}

/// How a change works on an attribute's value. First all `Add`s, then the `MultiplyBase`s on what that gave, then each
/// `MultiplyTotal`, as vanilla counts them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// Plus the amount: 4.0 on `minecraft:max_health` is two hearts.
    Add,
    /// Plus a share of the value before: 0.5 is half as much again.
    MultiplyBase,
    /// A share on top of everything: 0.5 is half as much again, after all others.
    MultiplyTotal,
}

/// Where an item has to be worn or held for its `.modifier(..)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WornIn {
    Any,
    MainHand,
    OffHand,
    /// Either hand.
    Hand,
    Feet,
    Legs,
    Chest,
    Head,
    /// Any of the four armor slots.
    Armor,
    /// An animal's armor.
    Body,
    Saddle,
}

/// An attribute being made, as both forms' builders collect it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AttributeSpec {
    pub(crate) default: f64,
    pub(crate) range: Option<(f64, f64)>,
    pub(crate) on_players: bool,
    pub(crate) on_all: bool,
    pub(crate) on: Vec<(String, f64)>,
    pub(crate) name: Option<String>,
}

/// The builder's words, for a `self.spec`.
macro_rules! attribute_words {
    () => {
        /// Its value where nothing changed it (0 until set).
        pub const fn default(mut self, value: f64) -> Self {
            self.spec.default = value;
            self
        }
        /// The least and the most it can be, whatever changes it (any number until set).
        pub const fn range(mut self, min: f64, max: f64) -> Self {
            self.spec.range = Some((min, max));
            self
        }
        /// Players have it.
        pub const fn on_players(mut self) -> Self {
            self.spec.on_players = true;
            self
        }
        /// Every living entity has it, players too.
        pub const fn on_all(mut self) -> Self {
            self.spec.on_all = true;
            self
        }
        /// This kind of living entity has it, starting at `value`: `.on("minecraft:zombie", 2.0)`.
        pub fn on(mut self, entity: &str, value: f64) -> Self {
            self.spec.on.push((entity.to_owned(), value));
            self
        }
        /// What players read in an item's tooltip. Without it: its name in title case. An `attribute.name.<mod>.<name>` in
        /// the mod's language files wins.
        pub fn name(mut self, text: &str) -> Self {
            self.spec.name = Some(text.to_owned());
            self
        }
    };
}
pub(crate) use attribute_words;
