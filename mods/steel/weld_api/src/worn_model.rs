//! The words a mod uses for how an item is worn (step9k.md §3): the same file for woven mods and packages (`weld-mod` includes it).

/// A part of a player's body, for `.drawn_on(..)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyPart {
    Head,
    Torso,
    RightArm,
    LeftArm,
    RightLeg,
    LeftLeg,
}

/// Where an item's model is drawn on who wears it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Drawn {
    pub(crate) part: BodyPart,
    pub(crate) at: [f32; 3],
    pub(crate) scale: f32,
    pub(crate) turned: [f32; 3],
}

/// How an item is worn, as both forms' builders collect it (its hooks are the builder's own).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WornSpec {
    pub(crate) keeps: bool,
    pub(crate) only_one: bool,
    pub(crate) glides: bool,
    pub(crate) modifiers: Vec<(String, super::Change, f64)>,
    pub(crate) effects: Vec<(String, u32)>,
    pub(crate) drawn: Vec<Drawn>,
    pub(crate) wings: Option<String>,
}

impl WornSpec {
    /// The last `.drawn_on(..)`; without one, one that's refused at start.
    fn last_drawn(&mut self) -> &mut Drawn {
        if self.drawn.is_empty() {
            self.drawn.push(Drawn { part: BodyPart::Torso, at: [f32::NAN; 3], scale: 1.0, turned: [0.0; 3] });
        }
        self.drawn.last_mut().expect("one was just added")
    }
    pub(crate) fn draw(&mut self, part: BodyPart, at: [f32; 3]) {
        self.drawn.push(Drawn { part, at, scale: 0.5, turned: [0.0; 3] });
    }
    pub(crate) fn scale(&mut self, scale: f32) {
        self.last_drawn().scale = scale;
    }
    pub(crate) fn turn(&mut self, turned: [f32; 3]) {
        self.last_drawn().turned = turned;
    }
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
        /// just before it breaks. `.drawn_as_wings(..)` has them seen.
        pub const fn glides(mut self) -> Self {
            self.spec.glides = true;
            self
        }
        /// Everyone sees it on who wears it: the item's own model, half its size, on a part of the body. The place is in blocks from where the
        /// part turns (the neck, a shoulder, a hip): to the wearer's right, up, and forward. On the back is
        /// `.drawn_on(BodyPart::Torso, 0.0, -0.35, -0.2)`. More than once draws it more than once.
        pub fn drawn_on(mut self, part: BodyPart, right: f32, up: f32, forward: f32) -> Self {
            self.spec.draw(part, [right, up, forward]);
            self
        }
        /// How big the last `.drawn_on(..)` is; 1 is a whole block.
        pub fn drawn_scale(mut self, scale: f32) -> Self {
            self.spec.scale(scale);
            self
        }
        /// Turns the last `.drawn_on(..)`, in degrees around its own x, y and z.
        pub fn drawn_turned(mut self, x: f32, y: f32, z: f32) -> Self {
            self.spec.turn([x, y, z]);
            self
        }
        /// Everyone sees wings on who wears it, folded or spread as an elytra: `.drawn_as_wings("ruby_wings")` for the mod's
        /// `textures/entity/equipment/wings/ruby_wings.png`, laid out as vanilla's `elytra.png`.
        pub fn drawn_as_wings(mut self, picture: impl AsRef<str>) -> Self {
            self.spec.wings = Some(picture.as_ref().to_owned());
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
