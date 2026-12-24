//! A block's own states and shape, as a mod declares them (design: docs/design/step9l.md §3).
//!
//! ```ignore
//! reg.block("chair").copy_of("minecraft:oak_planks")
//!     .faces_player()
//!     .state("cushion", &["none", "red", "blue"])
//!     .shape(&[[2, 0, 2, 14, 8, 14], [2, 8, 12, 14, 16, 14]])
//!     .register();
//! ```
//!
//! The same file is compiled into `weld-mod` (WebAssembly mods), so it uses only `std`. The server turns it into the block's
//! states and a shape for each (`own_states.rs`).

/// Which way a block faces when it's placed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Faces {
    #[default]
    Nowhere,
    /// Its front to who places it (`facing`: north, south, west, east).
    Player,
    /// As a dispenser: also up and down.
    All,
    /// Along the side it was placed on, as a log (`axis`).
    Axis,
}

/// What a state of a mod's own can be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Values {
    /// The first is the usual one.
    Words(Vec<String>),
    /// From the usual one up to the last.
    Number(u8, u8),
    /// Usually false.
    Flag,
}

/// Boxes for the states where a property has a value; for all of them without one.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeRule {
    pub when: Option<(String, String)>,
    /// As well as the others, not instead of them.
    pub also: bool,
    /// In sixteenths of a block: west, bottom, north, east, top, south.
    pub boxes: Vec<[f64; 6]>,
}

/// Everything a block says about its states, its shape and where it goes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OwnStates {
    pub states: Vec<(String, Values)>,
    pub faces: Faces,
    pub waterlogged: bool,
    pub two_high: bool,
    pub no_collision: bool,
    pub see_through: bool,
    pub in_a_row: bool,
    /// Blocks and `#tags` it joins to the sides; "" is the block itself.
    pub connects: Vec<String>,
    /// Blocks and `#tags` it stands on; "" is any whole top.
    pub stands: Vec<String>,
    pub walls: bool,
    pub shapes: Vec<ShapeRule>,
    /// The number that goes up as it grows.
    pub grows: Option<String>,
}

/// The four sides a block can join, in the order their boxes turn.
pub const SIDES: [&str; 4] = ["north", "east", "south", "west"];

/// The boxes of one shape, in sixteenths; whole numbers or fractions.
pub fn boxes<T: Copy + Into<f64>>(list: &[[T; 6]]) -> Vec<[f64; 6]> {
    list.iter().map(|b| b.map(Into::into)).collect()
}

/// A box a quarter turn to the right, seen from above: what was north is east.
#[must_use]
pub fn turned([x1, y1, z1, x2, y2, z2]: [f64; 6]) -> [f64; 6] {
    [16.0 - z2, y1, x1, 16.0 - z1, y2, x2]
}

impl OwnStates {
    /// Whether the block says anything here, so it isn't just a copy.
    #[must_use]
    pub fn any(&self) -> bool {
        *self != Self::default()
    }

    pub(crate) fn rule(&mut self, when: Option<(&str, &str)>, also: bool, boxes: Vec<[f64; 6]>) {
        self.shapes.push(ShapeRule { when: when.map(|(p, v)| (p.to_owned(), v.to_owned())), also, boxes });
    }

    /// As vanilla's crops: `age`, higher with each, on farmland.
    pub(crate) fn crop(&mut self, last: u8) {
        self.states.push(("age".to_owned(), Values::Number(0, last)));
        self.no_collision = true;
        self.see_through = true;
        self.stands.push("#minecraft:supports_crops".to_owned());
        self.grows = Some("age".to_owned());
        for age in 0..=last {
            let top = 2.0 + 14.0 * f64::from(age) / f64::from(last.max(1));
            self.rule(Some(("age", &age.to_string())), false, vec![[0.0, 0.0, 0.0, 16.0, top, 16.0]]);
        }
    }

    pub(crate) fn per_connection(&mut self, mut north: Vec<[f64; 6]>) {
        for side in SIDES {
            self.rule(Some((side, "true")), true, north.clone());
            north = north.into_iter().map(turned).collect();
        }
    }
}

/// The block builder's calls, the same for a woven mod and a package: each fills `self.own`. `$m` is this module.
macro_rules! own_states_methods {
    ($($m:ident)::+) => {
        /// Its front faces whoever places it, as a furnace: the property `facing`, which turns its shape too. Draw the model and the
        /// shape with the front to the north.
        pub fn faces_player(mut self) -> Self {
            self.own.faces = $($m)::+::Faces::Player;
            self
        }
        /// As `faces_player`, up and down too, as a dispenser.
        pub fn faces_all(mut self) -> Self {
            self.own.faces = $($m)::+::Faces::All;
            self
        }
        /// Lies along the side it's placed on, as a log: the property `axis`. Draw the model and the shape upright.
        pub fn axis(mut self) -> Self {
            self.own.faces = $($m)::+::Faces::Axis;
            self
        }
        /// A state of the block: a property with these words. The first is the usual one. A mod changes it with
        /// `ctx.world().set_block(pos, ctx.state().with("cushion", "red"))`.
        pub fn state(mut self, name: &str, words: &[&str]) -> Self {
            self.own.states.push((name.to_owned(), $($m)::+::Values::Words(words.iter().map(|w| (*w).to_owned()).collect())));
            self
        }
        /// A state that's a number, usually the lowest.
        pub fn state_number(mut self, name: &str, numbers: std::ops::RangeInclusive<u8>) -> Self {
            self.own.states.push((name.to_owned(), $($m)::+::Values::Number(*numbers.start(), *numbers.end())));
            self
        }
        /// A state that's true or false, usually false.
        pub fn state_bool(mut self, name: &str) -> Self {
            self.own.states.push((name.to_owned(), $($m)::+::Values::Flag));
            self
        }
        /// Water can be in it, as in stairs.
        pub fn waterlogged(mut self) -> Self {
            self.own.waterlogged = true;
            self
        }
        /// Two blocks high, as a door: placed, broken and dropped as one. The property `half` is `lower` or `upper`; hooks are
        /// about the lower half, where what it keeps is.
        pub fn two_high(mut self) -> Self {
            self.own.two_high = true;
            self
        }
        /// You walk through it, and can still click it.
        pub fn no_collision(mut self) -> Self {
            self.own.no_collision = true;
            self
        }
        /// Light and sight go through it even where its shape is whole, as glass.
        pub fn see_through(mut self) -> Self {
            self.own.see_through = true;
            self
        }
        /// Its shape: boxes in sixteenths of a block, from west, bottom, north to east, top, south. It turns with `facing` or `axis`.
        /// `.shape(&[[2, 0, 2, 14, 8, 14]])` is a stool.
        pub fn shape<T: Copy + Into<f64>>(mut self, boxes: &[[T; 6]]) -> Self {
            self.own.rule(None, false, $($m)::+::boxes(boxes));
            self
        }
        /// These boxes instead, where the property has this value. The last that fits wins.
        pub fn shape_when<T: Copy + Into<f64>>(mut self, property: &str, value: &str, boxes: &[[T; 6]]) -> Self {
            self.own.rule(Some((property, value)), false, $($m)::+::boxes(boxes));
            self
        }
        /// These boxes as well, where the property has this value.
        pub fn shape_also_when<T: Copy + Into<f64>>(mut self, property: &str, value: &str, boxes: &[[T; 6]]) -> Self {
            self.own.rule(Some((property, value)), true, $($m)::+::boxes(boxes));
            self
        }
        /// These boxes as well on each side it's joined to, drawn for the north side.
        pub fn shape_per_connection<T: Copy + Into<f64>>(mut self, north: &[[T; 6]]) -> Self {
            self.own.per_connection($($m)::+::boxes(north));
            self
        }
        /// Joins this block, or the blocks of this `#tag`, beside it, as a fence: the properties `north`, `east`, `south` and `west`.
        pub fn connects_to(mut self, block_or_tag: &str) -> Self {
            self.own.connects.push(block_or_tag.to_owned());
            self
        }
        /// Joins its own kind beside it.
        pub fn connects_to_itself(mut self) -> Self {
            self.own.connects.push(String::new());
            self
        }
        /// Forms a row with its own kind facing the same way, as a sofa: the property `row` is `single`, `left`, `middle` or
        /// `right`, seen from the front. Needs `faces_player`.
        pub fn in_a_row(mut self) -> Self {
            self.own.in_a_row = true;
            self
        }
        /// Stands only on this block, or on the blocks of this `#tag`; it breaks when that goes. Several calls: on any of them.
        pub fn stands_on(mut self, block_or_tag: &str) -> Self {
            self.own.stands.push(block_or_tag.to_owned());
            self
        }
        /// Stands only on a whole top, as a pressure plate; it breaks when that goes.
        pub fn stands_on_any(mut self) -> Self {
            self.own.stands.push(String::new());
            self
        }
        /// A crop that's ripe at age `last`: the number `age` from 0, on farmland, walked through, growing as wheat does, also by bone meal.
        /// `reg.block("tomatoes").copy_of("minecraft:wheat").crop(3)`, its seeds `reg.item("tomato_seeds").places(tomatoes)`, and what it
        /// drops a loot table that asks for `age`.
        pub fn crop(mut self, last: u8) -> Self {
            self.own.crop(last);
            self
        }
        /// This number (`state_number`) goes up now and then where it's light, as wheat's `age`: faster on wet farmland, slower beside its
        /// own kind; and by bone meal.
        pub fn grows(mut self, number: &str) -> Self {
            self.own.grows = Some(number.to_owned());
            self
        }
        /// Hangs on the side of a whole block, its front away from it; it breaks when that goes. `facing` comes with it. With
        /// `stands_on..` too, it needs both.
        pub fn hangs_on_walls(mut self) -> Self {
            self.own.faces = $($m)::+::Faces::Player;
            self.own.walls = true;
            self
        }
    };
}
pub(crate) use own_states_methods;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_for_the_north_turns_to_each_side() {
        let mut own = OwnStates::default();
        assert!(!own.any());
        own.per_connection(boxes(&[[6, 0, 0, 10, 16, 6]]));
        let all: Vec<_> = own.shapes.iter().map(|r| (r.when.as_ref().unwrap().0.as_str(), r.boxes[0])).collect();
        assert_eq!(all, [
            ("north", [6.0, 0.0, 0.0, 10.0, 16.0, 6.0]),
            ("east", [10.0, 0.0, 6.0, 16.0, 16.0, 10.0]),
            ("south", [6.0, 0.0, 10.0, 10.0, 16.0, 16.0]),
            ("west", [0.0, 0.0, 6.0, 6.0, 16.0, 10.0]),
        ]);
        assert!(own.any());
    }
}
