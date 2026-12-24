//! The words for a set of blocks and a kind of wood (step9l.md §2): the same file for woven mods and packages (`weld-mod` includes it).

pub use super::loot::{Tier, Tool};

/// One block of a set (`Registrar::block_set`) or a wood (`Registrar::wood`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Piece {
    /// The set's own block; a wood's planks.
    Block,
    Stairs,
    Slab,
    Wall,
    Fence,
    FenceGate,
    Door,
    Trapdoor,
    Button,
    PressurePlate,
    /// A wood's; the four after it too, and its leaves and sapling.
    Log,
    Wood,
    StrippedLog,
    StrippedWood,
    Leaves,
    Sapling,
    /// Standing; it and the one on a wall share an item, and so do the two that hang.
    Sign,
    WallSign,
    HangingSign,
    WallHangingSign,
}

impl Piece {
    /// The one it shares an item with: a sign's that's on a wall.
    pub(crate) const fn partner(self) -> Option<Self> {
        match self {
            Self::Sign => Some(Self::WallSign),
            Self::WallSign => Some(Self::Sign),
            Self::HangingSign => Some(Self::WallHangingSign),
            Self::WallHangingSign => Some(Self::HangingSign),
            _ => None,
        }
    }
}

/// What a wood has, in the order its blocks are added.
const WOOD: [Piece; 19] = [
    Piece::Log,
    Piece::Wood,
    Piece::StrippedLog,
    Piece::StrippedWood,
    Piece::Block,
    Piece::Stairs,
    Piece::Slab,
    Piece::Fence,
    Piece::FenceGate,
    Piece::Door,
    Piece::Trapdoor,
    Piece::PressurePlate,
    Piece::Button,
    Piece::Leaves,
    Piece::Sapling,
    Piece::Sign,
    Piece::WallSign,
    Piece::HangingSign,
    Piece::WallHangingSign,
];

/// A set being made, as both forms' builders collect it.
#[derive(Debug, Clone, PartialEq)]
pub struct SetSpec {
    pub(crate) wood: bool,
    pub(crate) name: String,
    pub(crate) copy_of: String,
    pub(crate) pieces: Vec<Piece>,
    pub(crate) mined: Option<(Tool, Tier)>,
    pub(crate) strength: Option<f32>,
    pub(crate) texture: Option<String>,
    pub(crate) side_texture: Option<String>,
    /// The trees its sapling grows; none: one Weld makes of its log and leaves.
    pub(crate) trees: Vec<String>,
    pub(crate) recipes: bool,
}

impl SetSpec {
    pub(crate) fn blocks(name: &str) -> Self {
        Self::new(name, false, "", vec![Piece::Block])
    }
    pub(crate) fn wood(name: &str) -> Self {
        Self::new(name, true, "minecraft:oak_planks", WOOD.to_vec())
    }
    fn new(name: &str, wood: bool, copy_of: &str, pieces: Vec<Piece>) -> Self {
        Self { wood, name: name.to_owned(), copy_of: copy_of.to_owned(), pieces, mined: None, strength: None, texture: None, side_texture: None, trees: Vec::new(), recipes: true }
    }
    pub(crate) fn with(&mut self, piece: Piece) {
        if !self.pieces.contains(&piece) {
            self.pieces.push(piece);
            self.pieces.extend(piece.partner());
        }
    }
    pub(crate) fn without(&mut self, piece: Piece) {
        self.pieces.retain(|p| *p != piece && Some(*p) != piece.partner());
    }
    /// The place of a piece among the set's; for the handles.
    pub(crate) fn at(&self, piece: Piece) -> usize {
        self.pieces.iter().position(|p| *p == piece).unwrap_or_else(|| panic!("\"{}\" has no {piece:?}", self.name))
    }
    /// What a piece is called, as vanilla would: `ruby_bricks` has `ruby_brick_stairs`, `ruby_block` has `ruby_stairs`.
    pub(crate) fn name_of(&self, name: &str, piece: Piece) -> String {
        if !self.wood && piece == Piece::Block {
            return name.to_owned();
        }
        let root = if self.wood { name } else { root(name) };
        match piece {
            Piece::Block => format!("{root}_planks"),
            Piece::Stairs => format!("{root}_stairs"),
            Piece::Slab => format!("{root}_slab"),
            Piece::Wall => format!("{root}_wall"),
            Piece::Fence => format!("{root}_fence"),
            Piece::FenceGate => format!("{root}_fence_gate"),
            Piece::Door => format!("{root}_door"),
            Piece::Trapdoor => format!("{root}_trapdoor"),
            Piece::Button => format!("{root}_button"),
            Piece::PressurePlate => format!("{root}_pressure_plate"),
            Piece::Log => format!("{root}_log"),
            Piece::Wood => format!("{root}_wood"),
            Piece::StrippedLog => format!("stripped_{root}_log"),
            Piece::StrippedWood => format!("stripped_{root}_wood"),
            Piece::Leaves => format!("{root}_leaves"),
            Piece::Sapling => format!("{root}_sapling"),
            Piece::Sign => format!("{root}_sign"),
            Piece::WallSign => format!("{root}_wall_sign"),
            Piece::HangingSign => format!("{root}_hanging_sign"),
            Piece::WallHangingSign => format!("{root}_wall_hanging_sign"),
        }
    }
}

/// A block's name as its stairs have it.
pub(crate) fn root(name: &str) -> &str {
    if name.ends_with("bricks") || name.ends_with("tiles") {
        return &name[..name.len() - 1];
    }
    name.strip_suffix("_planks").or_else(|| name.strip_suffix("_block")).unwrap_or(name)
}

/// The builders' words, for a `self.spec`: those of both, a set's, a wood's.
macro_rules! set_words {
    (both) => {
        /// The tool that mines it fast, and the tier without which it drops nothing, for each of its blocks.
        pub const fn mined_with(mut self, tool: words::Tool, tier: words::Tier) -> Self {
            self.spec.mined = Some((tool, tier));
            self
        }
        /// Hardness and blast resistance together, of what's as solid as the block itself: stairs, slab, wall, fence, gate.
        pub const fn strength(mut self, value: f32) -> Self {
            self.spec.strength = Some(value);
            self
        }
        /// The picture they're drawn with, in place of `textures/block/<its name>.png`: one of the mod's, or `minecraft:block/..`.
        pub fn texture(mut self, name: &str) -> Self {
            self.spec.texture = Some(name.to_owned());
            self
        }
        /// No recipes made by Weld. A recipe file of the mod's with a piece's name replaces just that one.
        pub const fn no_recipes(mut self) -> Self {
            self.spec.recipes = false;
            self
        }
    };
    (blocks) => {
        /// The vanilla block to start from: its hardness, sounds and the like. Its own stairs, slab and wall are copied where
        /// vanilla has them, else stone's. Required.
        pub fn copy_of(mut self, key: &str) -> Self {
            self.spec.copy_of = key.to_owned();
            self
        }
        /// Another picture for the sides, where top and side differ.
        pub fn side_texture(mut self, name: &str) -> Self {
            self.spec.side_texture = Some(name.to_owned());
            self
        }
        words::set_words!(pieces stairs Stairs, slab Slab, wall Wall, fence Fence, fence_gate FenceGate, door Door, trapdoor Trapdoor, button Button, pressure_plate PressurePlate, sign Sign, hanging_sign HangingSign);
    };
    (wood) => {
        /// The vanilla planks it's like (oak's until set): its sounds, and what its blocks copy.
        pub fn planks_like(mut self, key: &str) -> Self {
            self.spec.copy_of = key.to_owned();
            self
        }
        /// Leaves a block out; of a sign, also the one on a wall.
        pub fn without(mut self, piece: words::Piece) -> Self {
            self.spec.without(piece);
            self
        }
        /// What its sapling grows: a `minecraft:tree` of a feature file (`data/<mod>/worldgen/feature/ruby_tree.json`), again for
        /// more, of which it takes one. Without it, a tree as oak's of its own log and leaves, which `reg.generate(..)` and
        /// feature files know as `<its name>_tree`.
        pub fn tree(mut self, feature: &str) -> Self {
            self.spec.trees.push(feature.to_owned());
            self
        }
    };
    (pieces $($word:ident $piece:ident),*) => {$(
        pub fn $word(mut self) -> Self {
            self.spec.with(words::Piece::$piece);
            self
        }
    )*};
}
pub(crate) use set_words;
