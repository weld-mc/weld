//! The words a mod uses for how an item is worn (step9k.md §3): the same file for woven mods and packages (`weld-mod` includes it).

/// How an item is worn, as both forms' builders collect it (its hooks are the builder's own).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WornSpec {
    pub(crate) keeps: bool,
    pub(crate) only_one: bool,
    pub(crate) glides: bool,
    pub(crate) modifiers: Vec<(String, super::Change, f64)>,
    pub(crate) effects: Vec<(String, u32)>,
}

/// The worn builder's words, for a `self.spec`.
macro_rules! worn_words {
    () => {
        /// Changes an attribute of who wears it: `.modifier("minecraft:max_health", Change::Add, 4.0)` is two more hearts. The mod's own
        /// attribute, vanilla's, or another mod's by name. As often as needed; two of the item count twice.
        pub fn modifier(mut self, attribute: impl AsRef<str>, how: Change, amount: f64) -> Self {
            self.spec.modifiers.push((attribute.as_ref().to_owned(), how, amount));
            self
        }
        /// Gives who wears it an effect, at `level` (1 and up), without its sparks: `.effect("minecraft:night_vision", 1)`. Of the same effect on
        /// several things the highest level counts. A potion of it goes on below it, and is back when this comes off.
        pub fn effect(mut self, effect: impl AsRef<str>, level: u32) -> Self {
            self.spec.effects.push((effect.as_ref().to_owned(), level));
            self
        }
        /// Nobody wears two of this item.
        pub const fn only_one(mut self) -> Self {
            self.spec.only_one = true;
            self
        }
        /// Who wears it glides as with an elytra: jump in the air. It wears out as one does, each second, if it has a durability, and stops
        /// just before it breaks. The wings aren't drawn on them.
        pub const fn glides(mut self) -> Self {
            self.spec.glides = true;
            self
        }
        /// It stays on when the player dies (else it drops with the rest, unless the world keeps inventories).
        pub const fn keeps_on_death(mut self) -> Self {
            self.spec.keeps = true;
            self
        }
    };
}
pub(crate) use worn_words;
