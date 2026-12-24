//! The words a mod uses for a thing that's thrown (step9l.md §9): the same file for woven mods and packages (`weld-mod` includes it).

/// How an item is thrown, as both forms' builders collect it (what happens when it hits is the builder's own).
#[derive(Debug, Clone, PartialEq)]
pub struct ThrowSpec {
    pub(crate) speed: f32,
    pub(crate) spread: f32,
    pub(crate) gravity: f64,
    pub(crate) damage: f32,
    pub(crate) sound: Option<String>,
}

impl Default for ThrowSpec {
    /// A snowball's.
    fn default() -> Self {
        Self { speed: 1.5, spread: 1.0, gravity: 0.03, damage: 0.0, sound: None }
    }
}

/// The throw builder's words, for a `self.spec`.
macro_rules! throw_words {
    () => {
        /// How fast it leaves the hand, in blocks a tick: 1.5 is a snowball's (until set), 3.0 an arrow's from a full bow.
        pub const fn speed(mut self, blocks: f32) -> Self {
            self.spec.speed = blocks;
            self
        }
        /// How far off it may go: 1.0 is a snowball's (until set), 0.0 flies exactly where they look.
        pub const fn spread(mut self, spread: f32) -> Self {
            self.spec.spread = spread;
            self
        }
        /// How much faster it falls each tick: 0.03 is a snowball's (until set), 0.05 an arrow's or a potion's, 0.0 flies straight on.
        pub const fn gravity(mut self, blocks: f64) -> Self {
            self.spec.gravity = blocks;
            self
        }
        /// How much it hurts whom it hits: 2.0 is a heart. Nothing until set, but it's felt, as a snowball is.
        pub const fn damage(mut self, damage: f32) -> Self {
            self.spec.damage = damage;
            self
        }
        /// What's heard when it's thrown, a mod's sound or the game's; a snowball's until set.
        pub fn sound(mut self, sound: impl AsRef<str>) -> Self {
            self.spec.sound = Some(sound.as_ref().to_owned());
            self
        }
    };
}
pub(crate) use throw_words;
