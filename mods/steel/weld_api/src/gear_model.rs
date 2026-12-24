//! The words a mod uses for tools, armour and food (step9l.md §8): the same file for woven mods and packages (`weld-mod` includes it).

use super::{Tier, Tool};

/// A tool or a piece of armour of vanilla's kinds: `.gear(Gear::Pickaxe, Tier::Diamond)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gear {
    Pickaxe,
    Axe,
    Shovel,
    Hoe,
    Sword,
    Helmet,
    Chestplate,
    Leggings,
    Boots,
}

impl Gear {
    /// The five tools, sword and all.
    pub const TOOLS: [Self; 5] = [Self::Pickaxe, Self::Axe, Self::Shovel, Self::Hoe, Self::Sword];
    /// The four pieces of armour.
    pub const ARMOR: [Self; 4] = [Self::Helmet, Self::Chestplate, Self::Leggings, Self::Boots];
    /// Both.
    pub const ALL: [Self; 9] =
        [Self::Pickaxe, Self::Axe, Self::Shovel, Self::Hoe, Self::Sword, Self::Helmet, Self::Chestplate, Self::Leggings, Self::Boots];

    /// "pickaxe": how vanilla's item names end.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pickaxe => "pickaxe",
            Self::Axe => "axe",
            Self::Shovel => "shovel",
            Self::Hoe => "hoe",
            Self::Sword => "sword",
            Self::Helmet => "helmet",
            Self::Chestplate => "chestplate",
            Self::Leggings => "leggings",
            Self::Boots => "boots",
        }
    }

    /// Worn, not held.
    #[must_use]
    pub const fn is_armor(self) -> bool {
        matches!(self, Self::Helmet | Self::Chestplate | Self::Leggings | Self::Boots)
    }
}

/// What an item is beyond its settings, as both forms' builders collect it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GearSpec {
    pub(crate) like: Option<(Gear, Tier)>,
    pub(crate) also: Vec<Tool>,
    pub(crate) made_of: Option<String>,
    pub(crate) repaired_with: Option<String>,
    pub(crate) speed: Option<f32>,
    pub(crate) attack: Option<(f64, f64)>,
    pub(crate) enchantable: Option<u32>,
    /// Armour, toughness, resistance against being pushed.
    pub(crate) protection: Option<f64>,
    pub(crate) toughness: Option<f64>,
    pub(crate) steady: Option<f64>,
    pub(crate) worn_texture: Option<String>,
    pub(crate) always_edible: bool,
    pub(crate) eaten_in: Option<u32>,
    pub(crate) drunk: bool,
    /// Effect, ticks, level, chance.
    pub(crate) effects: Vec<(String, u32, u32, f32)>,
    pub(crate) leaves: Option<String>,
}

/// The item builder's words for them, for a `self.gear` (`gear_spec`).
macro_rules! gear_words {
    ($spec:ident) => {
        /// A tool or a piece of armour like vanilla's of that tier, to start from in place of `copy_of`: how it mines, hits, protects, wears out and
        /// is enchanted. `.gear(Gear::Pickaxe, Tier::Diamond)`. Armour of `Tier::Wood` is leather's, of `Tier::Stone` chainmail's. The mod ships
        /// `textures/item/<name>.png`; a model of its own is only needed when it isn't drawn as vanilla's.
        pub fn gear(mut self, gear: Gear, tier: Tier) -> Self {
            self.$spec().like = Some((gear, tier));
            self
        }
        /// It mines what this tool does too, as fast: a pickaxe `.also_tool(Tool::Shovel)`.
        pub fn also_tool(mut self, tool: Tool) -> Self {
            self.$spec().also.push(tool);
            self
        }
        /// Crafted from this as vanilla's are, with sticks for a tool, and repaired with it: an item, or `"#a_mod:a_tag"`. A recipe file
        /// of the mod's own by the item's name wins.
        pub fn made_of(mut self, material: &str) -> Self {
            self.$spec().made_of = Some(material.to_owned());
            self
        }
        /// What repairs it in an anvil: an item, or `"#a_mod:a_tag"`.
        pub fn repaired_with(mut self, material: &str) -> Self {
            self.$spec().repaired_with = Some(material.to_owned());
            self
        }
        /// How fast it mines (iron 6, diamond 8, netherite 9).
        pub fn tool_speed(mut self, speed: f32) -> Self {
            self.$spec().speed = Some(speed);
            self
        }
        /// Damage and hits a second, as the tooltip tells them: a diamond sword is `.attack(7.0, 1.6)`.
        pub fn attack(mut self, damage: f64, speed: f64) -> Self {
            self.$spec().attack = Some((damage, speed));
            self
        }
        /// How good the enchantments are that it gets (iron tools 14, diamond 10, gold 22).
        pub fn enchantable(mut self, value: u32) -> Self {
            self.$spec().enchantable = Some(value);
            self
        }
        /// How much armour it gives when worn (a diamond chestplate 8).
        pub fn protection(mut self, armor: f64) -> Self {
            self.$spec().protection = Some(armor);
            self
        }
        /// Armour toughness (each piece of diamond 2, netherite 3).
        pub fn toughness(mut self, toughness: f64) -> Self {
            self.$spec().toughness = Some(toughness);
            self
        }
        /// How much less who wears it is pushed, 0.0 to 1.0 (each piece of netherite 0.1).
        pub fn knockback_resistance(mut self, part: f64) -> Self {
            self.$spec().steady = Some(part);
            self
        }
        /// How armour looks when worn: `.worn_texture("ruby")` for the pictures `textures/entity/equipment/humanoid/ruby.png` and, for leggings,
        /// `humanoid_leggings/ruby.png` (as vanilla's; `humanoid_baby/ruby.png` for small zombies). Several pieces share them.
        pub fn worn_texture(mut self, name: &str) -> Self {
            self.$spec().worn_texture = Some(name.to_owned());
            self
        }
        /// Eaten when not hungry too, as a golden apple.
        pub fn always_edible(mut self) -> Self {
            self.$spec().always_edible = true;
            self
        }
        /// How long eating or drinking it takes, in ticks (32 until set; 0 is at once).
        pub fn eaten_in(mut self, ticks: u32) -> Self {
            self.$spec().eaten_in = Some(ticks);
            self
        }
        /// It's drunk, not eaten. It needn't be food: with `.effect(..)` it's a medicine.
        pub fn drunk(mut self) -> Self {
            self.$spec().drunk = true;
            self
        }
        /// Eating or drinking it gives an effect for so many ticks, at `level` (1 and up), by a chance: `.effect("minecraft:regeneration", 100, 2, 1.0)`.
        /// The mod's own effect, vanilla's, or another mod's by name. As often as needed.
        pub fn effect(mut self, effect: impl AsRef<str>, ticks: u32, level: u32, chance: f32) -> Self {
            self.$spec().effects.push((effect.as_ref().to_owned(), ticks, level, chance));
            self
        }
        /// What's left when it's eaten or drunk: `.leaves("minecraft:bowl")`.
        pub fn leaves(mut self, item: &str) -> Self {
            self.$spec().leaves = Some(item.to_owned());
            self
        }
    };
}
pub(crate) use gear_words;

/// What `reg.gear_set(..)` made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GearSet<I> {
    pub(crate) items: Vec<(Gear, I)>,
}

impl<I: Copy> GearSet<I> {
    /// One of them; `None` when the set was asked without it.
    #[must_use]
    pub fn item(&self, gear: Gear) -> Option<I> {
        self.items.iter().find(|(g, _)| *g == gear).map(|(_, item)| *item)
    }

    /// All of them.
    pub fn items(&self) -> impl Iterator<Item = (Gear, I)> + '_ {
        self.items.iter().copied()
    }
}
