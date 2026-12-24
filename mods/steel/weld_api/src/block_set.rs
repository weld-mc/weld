//! A block with its stairs, slab and the rest, and a whole kind of wood, from one call each (design: docs/design/step9l.md §2).
//!
//! ```ignore
//! let bricks = reg.block_set("ruby_bricks").copy_of("minecraft:stone_bricks").mined_with(Tool::Pickaxe, Tier::Stone).stairs().slab().wall().register();
//! let wood = reg.wood("gemwood").planks_like("minecraft:cherry_planks").register();
//! reg.block_tag("example_gems:pretty", bricks.block(Piece::Stairs));
//! ```
//!
//! Every piece is an ordinary block of the mod's (`copy_of` vanilla's of its kind, `vanilla_behavior()`) with its item. What a mod would
//! else write by hand is made here: drops, tags, recipes (`recipes`), and what the players' games draw them with (`files`). A file the
//! mod ships itself wins over the one made here.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde_json::{Value, json};
use steel_registry::RegistryExt as _;
use steel_utils::Identifier;

use super::data::DataFile;
use super::loot::{Loot, any, shears, silk_touch};
use super::set_model as words;
use super::set_model::{SetSpec, root};
use super::{ModBlock, ModItem, Registered, Registrar};

pub use super::set_model::Piece;

/// A set as it was registered, for its recipes and files.
#[derive(Debug, Clone)]
pub struct Made {
    owner: &'static str,
    spec: SetSpec,
}

/// A registered set of blocks (`Registrar::block_set`) or kind of wood (`Registrar::wood`).
#[derive(Debug, Clone)]
pub struct ModBlockSet {
    spec: SetSpec,
    all: Vec<(ModBlock, ModItem)>,
}

impl ModBlockSet {
    /// One of its blocks. Panics when the set hasn't got it.
    #[must_use]
    pub fn block(&self, piece: Piece) -> ModBlock {
        self.all[self.spec.at(piece)].0
    }
    /// The item of one of its blocks. Panics when the set hasn't got it.
    #[must_use]
    pub fn item(&self, piece: Piece) -> ModItem {
        self.all[self.spec.at(piece)].1
    }
    /// All its blocks.
    pub fn blocks(&self) -> impl Iterator<Item = ModBlock> + '_ {
        self.all.iter().map(|(b, _)| *b)
    }
    /// All its items.
    pub fn items(&self) -> impl Iterator<Item = ModItem> + '_ {
        self.all.iter().map(|(_, i)| *i)
    }
    /// The blocks and items in the order of `SetSpec::pieces`, for a package's numbers.
    pub(crate) fn handles(&self) -> &[(ModBlock, ModItem)] {
        &self.all
    }
}

/// The set's own old name: each piece had the name that goes with it.
impl super::migrate::Renamed for &ModBlockSet {
    fn rename(self, reg: &mut Registrar<'_>, old_name: &str) {
        for (piece, (block, _)) in self.spec.pieces.iter().zip(&self.all) {
            reg.rename_block(&self.spec.name_of(old_name, *piece), *block);
        }
    }
}

/// A set being built (`Registrar::block_set`).
#[must_use = "finish the set with .register()"]
pub struct SetBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    spec: SetSpec,
}

impl SetBuilder<'_, '_> {
    words::set_words!(both);
    words::set_words!(blocks);

    /// Adds the blocks, each with its item. Mistakes are reported when registration ends.
    pub fn register(self) -> ModBlockSet {
        register(self.reg, self.spec)
    }
}

/// A kind of wood being built (`Registrar::wood`).
#[must_use = "finish the wood with .register()"]
pub struct WoodBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    spec: SetSpec,
}

impl WoodBuilder<'_, '_> {
    words::set_words!(both);
    words::set_words!(wood);

    /// Adds the blocks, each with its item. Mistakes are reported when registration ends.
    pub fn register(self) -> ModBlockSet {
        register(self.reg, self.spec)
    }
}

impl<'a> Registrar<'a> {
    /// A block with its stairs, slab, wall and what else is asked for: `reg.block_set("ruby_bricks").copy_of("minecraft:stone_bricks")
    /// .stairs().slab().wall().register()`. Each has its item, drops, recipes and looks; the mod ships one picture,
    /// `textures/block/ruby_bricks.png` (a door and a trapdoor have their own, as in vanilla). A file of the mod's own wins.
    pub fn block_set(&mut self, name: &str) -> SetBuilder<'_, 'a> {
        SetBuilder { reg: self, spec: SetSpec::blocks(name) }
    }

    /// A whole kind of wood: log, wood, both stripped by an axe, planks, stairs, slab, fence, gate, door, trapdoor, button, pressure
    /// plate, signs (standing, hanging, and both on a wall), leaves, and a sapling that grows. `reg.wood("gemwood").planks_like("minecraft:cherry_planks").register()`. The mod ships
    /// the pictures vanilla has for a wood, by the same names.
    pub fn wood(&mut self, name: &str) -> WoodBuilder<'_, 'a> {
        WoodBuilder { reg: self, spec: SetSpec::wood(name) }
    }
}

/// The names vanilla has for a piece of the family of `root`, and the one to copy when it hasn't got it.
fn vanillas(spec: &SetSpec, piece: Piece, root: &str) -> (Vec<String>, &'static str) {
    let wood = SetSpec { wood: true, ..spec.clone() };
    let (mut names, or) = match piece {
        Piece::Block => (Vec::new(), "stone"),
        Piece::Stairs => (vec![], if spec.wood { "oak_stairs" } else { "stone_stairs" }),
        Piece::Slab => (vec![], if spec.wood { "oak_slab" } else { "stone_slab" }),
        Piece::Wall => (vec![], "cobblestone_wall"),
        Piece::Fence => (vec![], if spec.wood { "oak_fence" } else { "nether_brick_fence" }),
        Piece::FenceGate => (vec![], "oak_fence_gate"),
        Piece::Door => (vec![], "oak_door"),
        Piece::Trapdoor => (vec![], "oak_trapdoor"),
        Piece::Button => (vec![], if spec.wood { "oak_button" } else { "stone_button" }),
        Piece::PressurePlate => (vec![], if spec.wood { "oak_pressure_plate" } else { "stone_pressure_plate" }),
        Piece::Log => (vec![format!("{root}_stem"), format!("{root}_block")], "oak_log"),
        Piece::Wood => (vec![format!("{root}_hyphae")], "oak_wood"),
        Piece::StrippedLog => (vec![format!("stripped_{root}_stem"), format!("stripped_{root}_block")], "stripped_oak_log"),
        Piece::StrippedWood => (vec![format!("stripped_{root}_hyphae")], "stripped_oak_wood"),
        Piece::Leaves => (vec![], "oak_leaves"),
        Piece::Sapling => (vec![], "oak_sapling"),
        Piece::Sign => (vec![], "oak_sign"),
        Piece::WallSign => (vec![], "oak_wall_sign"),
        Piece::HangingSign => (vec![], "oak_hanging_sign"),
        Piece::WallHangingSign => (vec![], "oak_wall_hanging_sign"),
    };
    names.insert(0, wood.name_of(root, piece));
    (names, or)
}

/// The vanilla block a piece copies, and whether it's of the set's own family (so its hardness and sounds are right as they are).
fn vanilla_of(reg: &Registrar<'_>, spec: &SetSpec, piece: Piece) -> (String, bool) {
    if piece == Piece::Block {
        return (spec.copy_of.clone(), true);
    }
    let (names, or) = vanillas(spec, piece, root(spec.copy_of.strip_prefix("minecraft:").unwrap_or(&spec.copy_of)));
    let fits = |name: &String| {
        let key = Identifier::new("minecraft", name.clone());
        // Copper's rust, and would become vanilla's.
        reg.registry.blocks.by_key(&key).is_some_and(|b| piece.partner().is_some() || super::block_kinds::problem(reg.registry, b).is_none()) && !super::block_kinds::of(&key).0.starts_with("Weathering")
    };
    match names.into_iter().find(fits) {
        Some(name) => (format!("minecraft:{name}"), true),
        None => (format!("minecraft:{or}"), false),
    }
}

/// What's as solid as the block itself, and so as hard.
const fn solid(piece: Piece) -> bool {
    matches!(piece, Piece::Block | Piece::Stairs | Piece::Slab | Piece::Wall | Piece::Fence | Piece::FenceGate)
}

pub(crate) fn register(reg: &mut Registrar<'_>, spec: SetSpec) -> ModBlockSet {
    let name = |piece| spec.name_of(&spec.name, piece);
    let what = if spec.wood { "wood" } else { "block set" };
    let none = |spec: SetSpec| ModBlockSet { all: vec![(ModBlock(None), ModItem(None)); spec.pieces.len()], spec };
    let word = if spec.wood { "planks_like" } else { "copy_of" };
    let Some(base) = spec.copy_of.parse::<Identifier>().ok().and_then(|k| reg.registry.blocks.by_key(&k)).filter(|b| &*b.key.namespace == "minecraft") else {
        reg.error(format_args!("{what} \"{}\": `.{word}(..)` needs a vanilla block, not \"{}\"", spec.name, spec.copy_of));
        return none(spec);
    };
    if spec.wood && !spec.copy_of.ends_with("_planks") {
        reg.error(format_args!("wood \"{}\": `.planks_like(\"{}\")` isn't planks, as \"minecraft:cherry_planks\"", spec.name, spec.copy_of));
        return none(spec);
    }
    // A package says its pieces itself.
    if spec.pieces.iter().enumerate().any(|(i, p)| matches!(p, Piece::WallSign | Piece::WallHangingSign) && (i == 0 || Some(spec.pieces[i - 1]) != p.partner())) {
        reg.error(format_args!("{what} \"{}\": a sign on a wall comes right after the one that stands", spec.name));
        return none(spec);
    }
    let (hard, tough, sounds) = (base.config.destroy_time, base.config.explosion_resistance, base.config.sound_type);
    let has = |piece| spec.pieces.contains(&piece);
    let mut all = Vec::new();
    for &piece in &spec.pieces {
        let (vanilla, family) = vanilla_of(reg, &spec, piece);
        let loot = match piece {
            Piece::Leaves => leaves(has(Piece::Sapling).then(|| format!("{}:{}", reg.owner, name(Piece::Sapling)))),
            Piece::Block | Piece::Sign | Piece::HangingSign => Loot::itself(),
            // The one that stands, or hangs.
            Piece::WallSign => Loot::new().item(&format!("{}:{}", reg.owner, name(Piece::Sign))),
            Piece::WallHangingSign => Loot::new().item(&format!("{}:{}", reg.owner, name(Piece::HangingSign))),
            // A double slab's two, a door's one for two halves.
            _ => Loot::like(&vanilla),
        };
        let mut b = reg.block(&name(piece)).copy_of(&vanilla).vanilla_behavior().drops(loot);
        if !family {
            b = b.configure(move |c| c.sound_type = sounds);
            if solid(piece) {
                b = b.configure(move |c| (c.destroy_time, c.explosion_resistance) = (hard, tough));
            }
        }
        if let Some(value) = spec.strength.filter(|_| solid(piece)) {
            b = b.strength(value);
        }
        if let Some((tool, tier)) = spec.mined {
            b = b.mined_with(tool, tier);
        }
        match piece {
            Piece::Log if has(Piece::StrippedLog) => b = b.strips_to(&name(Piece::StrippedLog)),
            Piece::Wood if has(Piece::StrippedWood) => b = b.strips_to(&name(Piece::StrippedWood)),
            Piece::Sapling if spec.trees.is_empty() => b = b.grows_tree(&format!("{}_tree", spec.name)),
            Piece::Sapling => b = spec.trees.iter().fold(b, |b, tree| b.grows_tree(tree)),
            _ => {}
        }
        if piece.partner().is_some() {
            b = b.sign();
        }
        let block = b.register();
        let item = match piece {
            // It places its partner too, which comes next.
            Piece::Sign | Piece::HangingSign => ModItem(None),
            Piece::WallSign | Piece::WallHangingSign => {
                let (standing, item): &mut (ModBlock, ModItem) = all.last_mut().expect("a wall's sign comes after the one that stands");
                *item = reg.item_of(*standing, Some(block));
                *item
            }
            _ => reg.block_item(block),
        };
        if spec.wood && spec.mined.is_none() {
            match piece {
                Piece::Sapling => {}
                Piece::Leaves => reg.block_tag("minecraft:mineable/hoe", block),
                _ => reg.block_tag("minecraft:mineable/axe", block),
            }
        }
        if matches!(piece, Piece::Log | Piece::Wood | Piece::StrippedLog | Piece::StrippedWood) {
            // Its own tag, as vanilla's `cherry_logs`: any of the four makes planks.
            let tag = format!("{}:{}_logs", reg.owner, spec.name);
            for folder in ["block", "item"] {
                if let Ok(key) = format!("{}:{}", reg.owner, name(piece)).parse::<Identifier>() {
                    // Counts as a file: a call alone doesn't make a tag.
                    let source = super::data::tags::Source { file: Some(format!("the tag of the wood \"{}\"", spec.name)), ..super::data::tags::Source::call(reg.owner, &key) };
                    reg.tags.add(folder, tag.clone(), source);
                }
            }
        }
        all.push((block, item));
    }
    reg.out.sets.push(Made { owner: reg.owner, spec: spec.clone() });
    ModBlockSet { spec, all }
}

/// As vanilla's: themselves to shears and Silk Touch, else now and then a sapling, or a stick or two.
fn leaves(sapling: Option<String>) -> Loot {
    Loot::new().when(any([shears(), silk_touch()]), Loot::this_block).otherwise(|l| {
        let l = match sapling {
            Some(s) => l.chance_by_level("minecraft:fortune", [0.05, 0.0625, 0.083_333_336, 0.1], |l| l.item(&s)),
            None => l,
        };
        l.chance_by_level("minecraft:fortune", [0.02, 0.022_222_223, 0.025, 0.033_333_335, 0.1], |l| l.item("minecraft:stick").count(1..=2))
    })
}

// ---- What a mod would write by hand ----

/// The recipes of the sets, as files of their mods, but those the mods ship.
pub(crate) fn recipes(registered: &Registered, files: &mut Vec<DataFile>) {
    let mut made = Vec::new();
    for set in registered.sets.iter().filter(|s| s.spec.recipes) {
        for (name, json) in recipes_of(set) {
            let path = format!("data/{}/recipe/{name}.json", set.owner);
            if !files.iter().any(|f| f.path == path) {
                made.push(DataFile { owner: set.owner, path, bytes: Cow::Owned(json.to_string().into_bytes()), lenient: false });
            }
        }
    }
    files.append(&mut made);
}

fn recipes_of(set: &Made) -> Vec<(String, Value)> {
    let (owner, spec) = (set.owner, &set.spec);
    let name = |piece| spec.name_of(&spec.name, piece);
    let id = |piece| format!("{owner}:{}", name(piece));
    let has = |piece| spec.pieces.contains(&piece);
    let shaped = |piece, count: u32, of: String, pattern: &[&str], stick: bool, group: &str, category: &str| {
        let mut keys = json!({ "#": of });
        if stick {
            keys["/"] = json!("minecraft:stick");
        }
        let mut r = json!({ "type": "minecraft:crafting_shaped", "category": category, "key": keys, "pattern": pattern, "result": { "id": id(piece), "count": count } });
        if spec.wood && !group.is_empty() {
            r["group"] = json!(group);
        }
        (name(piece), r)
    };
    let hanging = |of: String| {
        let (name, mut r) = shaped(Piece::HangingSign, 6, of, &["X X", "###", "###"], false, "wooden_hanging_sign", "misc");
        r["key"]["X"] = json!("minecraft:iron_chain");
        (name, r)
    };
    let mut out = Vec::new();
    let planks = || id(Piece::Block);
    for &piece in &spec.pieces {
        out.push(match piece {
            Piece::Block if spec.wood && has(Piece::Log) => {
                let logs = format!("#{owner}:{}_logs", spec.name);
                (name(piece), json!({ "type": "minecraft:crafting_shapeless", "category": "building", "group": "planks", "ingredients": [logs], "result": { "id": id(piece), "count": 4 } }))
            }
            Piece::Wood if has(Piece::Log) => shaped(piece, 3, id(Piece::Log), &["##", "##"], false, "bark", "building"),
            Piece::StrippedWood if has(Piece::StrippedLog) => shaped(piece, 3, id(Piece::StrippedLog), &["##", "##"], false, "bark", "building"),
            Piece::HangingSign if has(Piece::StrippedLog) => hanging(id(Piece::StrippedLog)),
            _ if !has(Piece::Block) => continue,
            Piece::Sign => shaped(piece, 3, planks(), &["###", "###", " / "], true, "wooden_sign", "misc"),
            Piece::HangingSign => hanging(planks()),
            Piece::Stairs => shaped(piece, 4, planks(), &["#  ", "## ", "###"], false, "wooden_stairs", "building"),
            Piece::Slab => shaped(piece, 6, planks(), &["###"], false, "wooden_slab", "building"),
            Piece::Wall => shaped(piece, 6, planks(), &["###", "###"], false, "", "misc"),
            Piece::Fence => shaped(piece, 3, planks(), &["#/#", "#/#"], true, "wooden_fence", "misc"),
            Piece::FenceGate => shaped(piece, 1, planks(), &["/#/", "/#/"], true, "wooden_fence_gate", "redstone"),
            Piece::Door => shaped(piece, 3, planks(), &["##", "##", "##"], false, "wooden_door", "redstone"),
            // With a wall, that is what this shape makes; the stonecutter still has it.
            Piece::Trapdoor if !has(Piece::Wall) => shaped(piece, 2, planks(), &["###", "###"], false, "wooden_trapdoor", "redstone"),
            Piece::PressurePlate => shaped(piece, 1, planks(), &["##"], false, "wooden_pressure_plate", "redstone"),
            Piece::Button => {
                let mut r = json!({ "type": "minecraft:crafting_shapeless", "category": "redstone", "ingredients": [planks()], "result": { "id": id(piece) } });
                if spec.wood {
                    r["group"] = json!("wooden_button");
                }
                (name(piece), r)
            }
            _ => continue,
        });
    }
    // What a pickaxe mines, a stonecutter cuts.
    let stone = !spec.wood && spec.mined.is_some_and(|(tool, _)| tool == words::Tool::Pickaxe);
    for (piece, count) in [(Piece::Stairs, 1), (Piece::Slab, 2), (Piece::Wall, 1), (Piece::Trapdoor, 1)] {
        if stone && has(piece) {
            out.push((format!("{}_from_{}_stonecutting", name(piece), spec.name), json!({ "type": "minecraft:stonecutting", "ingredient": planks(), "result": { "id": id(piece), "count": count } })));
        }
    }
    out
}

/// The trees Weld makes for the woods whose mod named none: the mod, the name, the feature.
pub(crate) fn trees(registered: &Registered) -> Vec<(&'static str, String, Value)> {
    let of = |set: &&Made| set.spec.wood && set.spec.trees.is_empty() && [Piece::Log, Piece::Leaves].iter().all(|p| set.spec.pieces.contains(p));
    let tree = |set: &Made| {
        let id = |piece| format!("{}:{}", set.owner, set.spec.name_of(&set.spec.name, piece));
        let json = json!({
            "type": "minecraft:tree",
            "trunk_provider": { "id": id(Piece::Log), "properties": { "axis": "y" } },
            "trunk_placer": { "type": "minecraft:straight_trunk_placer", "base_height": 4, "height_rand_a": 2, "height_rand_b": 0 },
            "foliage_provider": { "id": id(Piece::Leaves), "properties": { "distance": "7", "persistent": "false", "waterlogged": "false" } },
            "foliage_placer": { "type": "minecraft:blob_foliage_placer", "radius": 2, "offset": 0, "height": 3 },
            "minimum_size": { "type": "minecraft:two_layers_feature_size" },
            "below_trunk_provider": "minecraft:soil_beneath_tree",
            "decorators": [],
            "ignore_vines": true,
        });
        (set.owner, format!("{}_tree", set.spec.name), json)
    };
    registered.sets.iter().filter(of).map(tree).collect()
}

/// What each set made, for the start of the log.
pub(crate) fn told(registered: &Registered) -> Vec<String> {
    let line = |set: &Made| {
        let what = if set.spec.wood { "wood" } else { "block set" };
        let names: Vec<String> = set.spec.pieces.iter().map(|p| set.spec.name_of(&set.spec.name, *p)).collect();
        format!("mod `{}`: {what} \"{}\" made {} blocks: {}", set.owner, set.spec.name, names.len(), names.join(", "))
    };
    registered.sets.iter().map(line).collect()
}

/// Pictures the sets are drawn with that no mod ships: those blocks would be purple and black.
pub(crate) fn warnings(registered: &Registered, assets: &[(&str, &[u8])]) -> Vec<String> {
    let mut out = Vec::new();
    let ships = |file: &str| assets.iter().any(|(path, _)| *path == file);
    for set in &registered.sets {
        for &piece in &set.spec.pieces {
            let look = Look::new(set, piece);
            if ships(&look.path("blockstates")) {
                continue;
            }
            for picture in look.pictures() {
                let Some((space, path)) = picture.split_once(':').filter(|(space, _)| *space != "minecraft") else { continue };
                let file = format!("assets/{space}/textures/{path}.png");
                if !ships(&file) && !out.iter().any(|w: &String| w.contains(&file)) {
                    out.push(format!("mod `{}`: \"{}\" has no picture: {file}", set.owner, look.name));
                }
            }
        }
    }
    out
}

/// What the players' games draw the sets with, but what the mods ship themselves.
pub(crate) fn add_files(registered: &Registered, files: &mut BTreeMap<String, Vec<u8>>) {
    for set in &registered.sets {
        for &piece in &set.spec.pieces {
            for (path, json) in Look::new(set, piece).files() {
                files.entry(path).or_insert_with(|| json.to_string().into_bytes());
            }
        }
    }
}

/// How one piece looks.
struct Look<'s> {
    set: &'s Made,
    piece: Piece,
    name: String,
}

impl<'s> Look<'s> {
    fn new(set: &'s Made, piece: Piece) -> Self {
        Self { set, piece, name: set.spec.name_of(&set.spec.name, piece) }
    }

    fn path(&self, folder: &str) -> String {
        format!("assets/{}/{folder}/{}.json", self.set.owner, self.name)
    }

    /// A picture by the name a mod gives it.
    fn picture(&self, name: &str) -> String {
        if name.contains(':') { name.to_owned() } else { format!("{}:block/{name}", self.set.owner) }
    }

    /// The set's picture.
    fn main(&self) -> String {
        let spec = &self.set.spec;
        spec.texture.as_ref().map_or_else(|| self.picture(&spec.name_of(&spec.name, Piece::Block)), |t| self.picture(t))
    }

    /// What flies off a sign that breaks: its planks, or the log it hangs by.
    fn sign_bits(&self) -> String {
        let hangs = matches!(self.piece, Piece::HangingSign | Piece::WallHangingSign);
        if hangs && self.set.spec.pieces.contains(&Piece::StrippedLog) { self.bark(true) } else { self.main() }
    }

    fn side(&self) -> String {
        self.set.spec.side_texture.as_ref().map_or_else(|| self.main(), |t| self.picture(t))
    }

    /// A log's side: its wood is drawn with it too.
    fn bark(&self, stripped: bool) -> String {
        let spec = &self.set.spec;
        self.picture(&spec.name_of(&spec.name, if stripped { Piece::StrippedLog } else { Piece::Log }))
    }

    /// The picture of a sign, also of the one on a wall.
    fn sign(&self) -> String {
        let spec = &self.set.spec;
        let stands = if matches!(self.piece, Piece::WallHangingSign) { Piece::HangingSign } else { Piece::Sign };
        self.picture(&spec.name_of(&spec.name, stands))
    }

    fn pictures(&self) -> Vec<String> {
        let own = |end: &str| self.picture(&format!("{}{end}", self.name));
        match self.piece {
            Piece::Door => vec![own("_bottom"), own("_top"), format!("{}:item/{}", self.set.owner, self.name)],
            Piece::Log | Piece::StrippedLog => vec![own(""), own("_top")],
            Piece::Wood => vec![self.bark(false)],
            Piece::StrippedWood => vec![self.bark(true)],
            Piece::Trapdoor | Piece::Leaves | Piece::Sapling => vec![own("")],
            Piece::Sign | Piece::HangingSign => vec![own(""), format!("{}:item/{}", self.set.owner, self.name)],
            Piece::WallSign | Piece::WallHangingSign => vec![self.sign()],
            _ => vec![self.main(), self.side()],
        }
    }

    /// The blockstate, the models and the item's definition.
    fn files(&self) -> Vec<(String, Value)> {
        let (owner, name) = (self.set.owner, &self.name);
        let own = |end: &str| self.picture(&format!("{name}{end}"));
        let mut out = Vec::new();
        let mut model = |end: &str, parent: &str, pictures: Value| {
            out.push((format!("assets/{owner}/models/block/{name}{end}.json"), json!({ "parent": format!("minecraft:block/{parent}"), "textures": pictures })));
        };
        let sided = || json!({ "bottom": self.main(), "side": self.side(), "top": self.main() });
        let one = |key: &str, picture: String| {
            let mut m = json!({});
            m[key] = json!(picture);
            m
        };
        let mut held = format!("{owner}:block/{name}");
        match self.piece {
            Piece::Block if self.set.spec.side_texture.is_some() => model("", "cube_column", json!({ "end": self.main(), "side": self.side() })),
            Piece::Block => model("", "cube_all", one("all", self.main())),
            Piece::Leaves => model("", "cube_all", one("all", own(""))),
            Piece::Log | Piece::StrippedLog => model("", "cube_column", json!({ "end": own("_top"), "side": own("") })),
            Piece::Wood | Piece::StrippedWood => model("", "cube_all", one("all", self.bark(self.piece == Piece::StrippedWood))),
            Piece::Sapling => model("", "cross", one("cross", own(""))),
            Piece::Stairs => {
                for (end, parent) in [("", "stairs"), ("_inner", "inner_stairs"), ("_outer", "outer_stairs")] {
                    model(end, parent, sided());
                }
            }
            Piece::Slab => {
                model("", "slab", sided());
                model("_top", "slab_top", sided());
            }
            Piece::Wall => {
                for (end, parent) in [("_post", "template_wall_post"), ("_side", "template_wall_side"), ("_side_tall", "template_wall_side_tall"), ("_inventory", "wall_inventory")] {
                    model(end, parent, one("wall", self.side()));
                }
                held += "_inventory";
            }
            Piece::Fence => {
                for (end, parent) in [("_post", "fence_post"), ("_side", "fence_side"), ("_inventory", "fence_inventory")] {
                    model(end, parent, one("texture", self.side()));
                }
                held += "_inventory";
            }
            Piece::FenceGate => {
                for end in ["", "_open", "_wall", "_wall_open"] {
                    model(end, &format!("template_fence_gate{end}"), one("texture", self.side()));
                }
            }
            Piece::Door => {
                for end in DOOR {
                    model(end, &format!("door{end}"), json!({ "bottom": own("_bottom"), "top": own("_top") }));
                }
            }
            Piece::Trapdoor => {
                for end in ["_bottom", "_top", "_open"] {
                    model(end, &format!("template_trapdoor{end}"), one("texture", own("")));
                }
                held += "_bottom";
            }
            Piece::Button => {
                for end in ["", "_pressed", "_inventory"] {
                    model(end, &format!("button{end}"), one("texture", self.main()));
                }
                held += "_inventory";
            }
            Piece::PressurePlate => {
                model("", "pressure_plate_up", one("texture", self.main()));
                model("_down", "pressure_plate_down", one("texture", self.main()));
            }
            Piece::Sign | Piece::HangingSign => {
                let hangs = self.piece == Piece::HangingSign;
                for (end, parent) in if hangs { vec![("", "template_hanging_sign"), ("_attached", "template_attached_hanging_sign")] } else { vec![("", "template_sign")] } {
                    for turn in 0..4 {
                        model(&format!("{end}_rot_{turn}"), &format!("{parent}_rot_{turn}"), json!({ "all": own(""), "particle": self.sign_bits() }));
                    }
                }
            }
            Piece::WallSign => model("", "template_wall_sign", json!({ "all": self.sign(), "particle": self.sign_bits() })),
            Piece::WallHangingSign => model("", "template_wall_hanging_sign", json!({ "all": self.sign(), "particle": self.sign_bits() })),
        }
        // A flat picture in the hand.
        let flat = match self.piece {
            Piece::Door | Piece::Sign | Piece::HangingSign => Some(format!("{owner}:item/{name}")),
            Piece::Sapling => Some(own("")),
            _ => None,
        };
        if let Some(picture) = flat {
            held = format!("{owner}:item/{name}");
            out.push((format!("assets/{owner}/models/item/{name}.json"), json!({ "parent": "minecraft:item/generated", "textures": { "layer0": picture } })));
        }
        // On a wall, a sign is the item of the one that stands.
        if !matches!(self.piece, Piece::WallSign | Piece::WallHangingSign) {
            out.push((self.path("items"), json!({ "model": { "type": "minecraft:model", "model": held } })));
        }
        let whole = format!("{owner}:block/{}", self.set.spec.name_of(&self.set.spec.name, Piece::Block));
        out.push((self.path("blockstates"), blockstate(self.piece, &format!("{owner}:block/{name}"), &whole)));
        out
    }
}

const DOOR: [&str; 8] = ["_bottom_left", "_bottom_left_open", "_bottom_right", "_bottom_right_open", "_top_left", "_top_left_open", "_top_right", "_top_right_open"];
/// What faces east unturned, and what faces north unturned.
const FROM_EAST: [(&str, i32); 4] = [("east", 0), ("south", 90), ("west", 180), ("north", 270)];
const FROM_NORTH: [(&str, i32); 4] = [("north", 0), ("east", 90), ("south", 180), ("west", 270)];

/// Which model a piece shows in which state. `model` is the piece's, `whole` that of the set's own block (two slabs in one).
fn blockstate(piece: Piece, model: &str, whole: &str) -> Value {
    let show = |end: &str, x: i32, y: i32, lock: bool| {
        let mut m = json!({ "model": format!("{model}{end}") });
        for (axis, turn) in [("x", x), ("y", y.rem_euclid(360))] {
            if turn != 0 {
                m[axis] = json!(turn);
            }
        }
        if lock {
            m["uvlock"] = json!(true);
        }
        m
    };
    let mut variants = serde_json::Map::new();
    match piece {
        Piece::Block | Piece::Leaves | Piece::Sapling => {
            variants.insert(String::new(), show("", 0, 0, false));
        }
        Piece::Log | Piece::Wood | Piece::StrippedLog | Piece::StrippedWood => {
            for (axis, x, y) in [("x", 90, 90), ("y", 0, 0), ("z", 90, 0)] {
                variants.insert(format!("axis={axis}"), show("", x, y, false));
            }
        }
        Piece::PressurePlate => {
            variants.insert("powered=false".into(), show("", 0, 0, false));
            variants.insert("powered=true".into(), show("_down", 0, 0, false));
        }
        Piece::Sign => {
            for turn in 0..16 {
                variants.insert(format!("rotation={turn}"), show(&format!("_rot_{}", turn % 4), 0, turn / 4 * 90, false));
            }
        }
        Piece::HangingSign => {
            for (attached, end) in [("false", ""), ("true", "_attached")] {
                for turn in 0..16 {
                    variants.insert(format!("attached={attached},rotation={turn}"), show(&format!("{end}_rot_{}", turn % 4), 0, turn / 4 * 90, false));
                }
            }
        }
        Piece::WallSign | Piece::WallHangingSign => {
            // Its model faces south.
            for (facing, turn) in FROM_NORTH {
                variants.insert(format!("facing={facing}"), show("", 0, turn + 180, false));
            }
        }
        Piece::Slab => {
            variants.insert("type=bottom".into(), show("", 0, 0, false));
            variants.insert("type=top".into(), show("_top", 0, 0, false));
            variants.insert("type=double".into(), json!({ "model": whole }));
        }
        Piece::Stairs => {
            for (facing, turn) in FROM_EAST {
                for (half, x) in [("bottom", 0), ("top", 180)] {
                    for shape in ["straight", "inner_left", "inner_right", "outer_left", "outer_right"] {
                        let end = shape.split_once('_').map_or(String::new(), |(kind, _)| format!("_{kind}"));
                        // A corner's model is its right one; upside down, its left.
                        let more = match (half, shape.rsplit('_').next()) {
                            ("bottom", Some("left")) => -90,
                            ("top", Some("right")) => 90,
                            _ => 0,
                        };
                        let y = (turn + more).rem_euclid(360);
                        variants.insert(format!("facing={facing},half={half},shape={shape}"), show(&end, x, y, x != 0 || y != 0));
                    }
                }
            }
        }
        Piece::FenceGate => {
            for (facing, turn) in FROM_NORTH {
                for (wall, a) in [("false", ""), ("true", "_wall")] {
                    for (open, b) in [("false", ""), ("true", "_open")] {
                        // Its model faces south.
                        variants.insert(format!("facing={facing},in_wall={wall},open={open}"), show(&format!("{a}{b}"), 0, turn + 180, true));
                    }
                }
            }
        }
        Piece::Door => {
            for (facing, turn) in FROM_EAST {
                for (half, a) in [("lower", "_bottom"), ("upper", "_top")] {
                    for (hinge, swing) in [("left", 90), ("right", -90)] {
                        variants.insert(format!("facing={facing},half={half},hinge={hinge},open=false"), show(&format!("{a}_{hinge}"), 0, turn, false));
                        variants.insert(format!("facing={facing},half={half},hinge={hinge},open=true"), show(&format!("{a}_{hinge}_open"), 0, turn + swing, false));
                    }
                }
            }
        }
        Piece::Trapdoor => {
            for (facing, turn) in FROM_NORTH {
                for half in ["bottom", "top"] {
                    variants.insert(format!("facing={facing},half={half},open=false"), show(&format!("_{half}"), 0, 0, false));
                    variants.insert(format!("facing={facing},half={half},open=true"), show("_open", 0, turn, false));
                }
            }
        }
        Piece::Button => {
            for (facing, turn) in FROM_NORTH {
                for (powered, end) in [("false", ""), ("true", "_pressed")] {
                    for (face, x, more, lock) in [("floor", 0, 0, false), ("wall", 90, 0, true), ("ceiling", 180, 180, false)] {
                        variants.insert(format!("face={face},facing={facing},powered={powered}"), show(end, x, turn + more, lock));
                    }
                }
            }
        }
        Piece::Fence => {
            let sides = FROM_NORTH.map(|(side, turn)| json!({ "when": { side: "true" }, "apply": show("_side", 0, turn, true) }));
            let parts: Vec<Value> = std::iter::once(json!({ "apply": show("_post", 0, 0, false) })).chain(sides).collect();
            return json!({ "multipart": parts });
        }
        Piece::Wall => {
            let mut parts = vec![json!({ "when": { "up": "true" }, "apply": show("_post", 0, 0, false) })];
            for (height, end) in [("low", "_side"), ("tall", "_side_tall")] {
                parts.extend(FROM_NORTH.map(|(side, turn)| json!({ "when": { side: height }, "apply": show(end, 0, turn, true) })));
            }
            return json!({ "multipart": parts });
        }
    }
    json!({ "variants": variants })
}

#[cfg(test)]
mod tests;
