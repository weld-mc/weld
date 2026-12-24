//! Blocks with states and a shape of their own (design: docs/design/step9l.md §3): from what the mod said (`block_states.rs`) to
//! SteelMC's block, and how such a block is placed, joined and held up.
//!
//! The states: properties by name, as vanilla sorts them, each value in vanilla's order. Weld Client gets the finished list with
//! a shape for every state (`json`), so the rules are worked out once, here (bug L1).

use std::cmp::Ordering;
use std::sync::Arc;

use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::blocks::properties::{BlockStateProperties as P, BoolProperty, DoubleBlockHalf, IntProperty, Property};
use steel_registry::blocks::shapes::{SupportType, VoxelShape, is_shape_full_block};
use steel_registry::blocks::{Block, BlockLightProperties, BlockRef, StateBooleanData, StateBooleanOverwrite, StateFluidData, StateFluidOverwrite};
use steel_registry::fluid::FluidState;
use steel_registry::weld::OwnShapes;
use steel_registry::{REGISTRY, Registry, RegistryExt as _, TaggedRegistryExt as _, vanilla_blocks, vanilla_fluids};
use steel_utils::types::{InteractionHand, UpdateFlags};
use steel_utils::{BlockLocalAabb, BlockPos, BlockStateId, Direction, Identifier, axis::Axis};

use super::block_states::{Faces, OwnStates, SIDES, Values, turned};
use super::hooks::BlockHooks;
use super::settings::Light;
use crate::behavior::BlockBehavior;
use crate::behavior::{BlockPlaceContext, PlacementSource};
use crate::fluid::fluid_state_to_block;
use crate::entity::Entity as _;
use crate::player::Player;
use crate::world::{LevelReader, ScheduledTickAccess, World};

/// More states than this are said in the log; more than `MOST` are refused: all blocks together have 65,536.
const MANY: u32 = 256;
const MOST: u32 = 1024;

/// A property whose values are a mod's words.
#[derive(Debug)]
struct WordProperty {
    name: &'static str,
    words: &'static [&'static str],
}

impl Property for WordProperty {
    type Value = &'static str;

    fn get_value(&self, value: &str) -> Option<Self::Value> {
        self.words.iter().copied().find(|w| *w == value)
    }
    fn get_possible_values(&self) -> Box<[Self::Value]> {
        self.words.into()
    }
    fn get_internal_index(&self, value: &Self::Value) -> usize {
        self.words.iter().position(|w| w == value).unwrap_or_default()
    }
    fn value_from_index(&self, index: usize) -> Self::Value {
        self.words[index]
    }
    fn value_count(&self) -> usize {
        self.words.len()
    }
    fn value_name_from_index(&self, index: usize) -> &str {
        self.words[index]
    }
    fn get_possible_value_names(&self) -> Box<[&str]> {
        self.words.iter().copied().collect()
    }
    fn get_name(&self) -> &'static str {
        self.name
    }
    fn compare_value_names(&self, left: &str, right: &str) -> Option<Ordering> {
        let at = |v| self.words.iter().position(|w| *w == v);
        Some(at(left)?.cmp(&at(right)?))
    }
}

const ROW: WordProperty = WordProperty { name: "row", words: &["single", "left", "middle", "right"] };

/// A block or a `#tag`, "" being the block itself (`connects`) or any whole top (`stands`).
#[derive(Debug, Clone, PartialEq)]
enum Which {
    Own,
    Block(Identifier),
    Tag(Identifier),
}

impl Which {
    fn parse(name: &str) -> Option<Self> {
        if name.is_empty() {
            return Some(Self::Own);
        }
        match name.strip_prefix('#') {
            Some(tag) => tag.parse().ok().map(Self::Tag),
            None => name.parse().ok().map(Self::Block),
        }
    }

    fn is(&self, block: BlockRef) -> bool {
        match self {
            Self::Own => false,
            Self::Block(id) => block.key == *id,
            Self::Tag(id) => REGISTRY.blocks.is_in_tag(block, id),
        }
    }
}

/// How such a block is placed and held up, for its behaviour and for Weld Client.
#[derive(Debug, Clone)]
pub struct Placing {
    pub(crate) spec: OwnStates,
    connects: Vec<Which>,
    stands: Vec<Which>,
    /// Every state's shape, by number, and the shapes.
    shapes: (Vec<u16>, Vec<Vec<[f64; 6]>>),
}

/// What `build` made of a mod's wishes.
pub(crate) struct Made {
    pub properties: &'static [&'static dyn Property],
    pub default_state_offset: u16,
    pub suffocating: StateBooleanData,
    pub redstone_conductor: StateBooleanData,
    pub fluid_state: StateFluidData,
    pub shapes: &'static OwnShapes,
    pub light: Vec<BlockLightProperties>,
    pub placing: Arc<Placing>,
}

fn leak<T>(value: T) -> &'static T {
    Box::leak(Box::new(value))
}

fn word(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

/// Vanilla's kinds of property by this name: whether some are true or false, numbers, or words.
fn vanilla_kinds(registry: &Registry, name: &str) -> [bool; 3] {
    let mut kinds = [false; 3];
    for p in registry.blocks.iter().filter(|(_, b)| &*b.key.namespace == "minecraft").flat_map(|(_, b)| b.properties).filter(|p| p.get_name() == name) {
        let first = p.value_name_from_index(0);
        kinds[if first == "true" { 0 } else if first.parse::<u8>().is_ok() { 1 } else { 2 }] = true;
    }
    kinds
}

fn good_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The properties, each with the number of its usual value, sorted as vanilla sorts them.
fn properties(registry: &Registry, spec: &OwnStates, wrong: &mut Vec<String>) -> Vec<(&'static dyn Property, usize)> {
    let mut all: Vec<(&'static dyn Property, usize)> = Vec::new();
    match spec.faces {
        Faces::Nowhere => {}
        Faces::Player => all.push((&P::HORIZONTAL_FACING, 0)),
        Faces::All => all.push((&P::FACING, 0)),
        Faces::Axis => all.push((&P::AXIS, 1)),
    }
    if spec.waterlogged {
        all.push((&P::WATERLOGGED, 1));
    }
    if spec.two_high {
        all.push((&P::DOUBLE_BLOCK_HALF, 1));
    }
    if spec.in_a_row {
        all.push((&ROW, 0));
    }
    if !spec.connects.is_empty() {
        all.extend([&P::NORTH, &P::EAST, &P::SOUTH, &P::WEST].map(|p| (p as &'static dyn Property, 1)));
    }
    for (name, values) in &spec.states {
        if !good_name(name) {
            wrong.push(format!("the state \"{name}\": a name is lowercase letters, digits and _"));
            continue;
        }
        if all.iter().any(|(p, _)| p.get_name() == name) {
            wrong.push(format!("has the state \"{name}\" twice"));
            continue;
        }
        // SteelMC goes by a property's name: anything with `shape` is stairs to it (bug L10).
        let [flags, numbers, words] = vanilla_kinds(registry, name);
        let taken = match values {
            Values::Flag => numbers || words,
            Values::Number(..) => flags || words,
            Values::Words(_) => flags || numbers || words,
        };
        if taken {
            let instead = match name.as_str() {
                "facing" => " (`faces_player` and `faces_all` give it)",
                "axis" => " (`axis` gives it)",
                "half" => " (`two_high` gives it)",
                _ => "",
            };
            wrong.push(format!("the state \"{name}\" is another kind of thing in vanilla{instead}: take another name"));
            continue;
        }
        match values {
            Values::Flag => all.push((leak(BoolProperty::new(word(name))), 1)),
            Values::Number(from, to) if from < to && *to <= 25 => all.push((leak(IntProperty::new(word(name), *from, *to)), 0)),
            Values::Number(from, to) => wrong.push(format!("the state \"{name}\": {from} to {to} isn't a range within 0 to 25")),
            Values::Words(list) => {
                let twice = list.iter().enumerate().any(|(i, w)| list[..i].contains(w));
                if list.len() < 2 || twice || !list.iter().all(|w| good_name(w)) {
                    wrong.push(format!("the state \"{name}\" needs two or more different words, of lowercase letters, digits and _"));
                } else {
                    let words: Vec<&'static str> = list.iter().map(|w| word(w)).collect();
                    all.push((leak(WordProperty { name: word(name), words: words.leak() }), 0));
                }
            }
        }
    }
    all.sort_by_key(|(p, _)| p.get_name());
    all
}

/// Each state's values, in the order of the states: the last property changes fastest.
fn states(properties: &[(&'static dyn Property, usize)]) -> Vec<Vec<(&'static str, &'static str)>> {
    let mut out: Vec<Vec<(&'static str, &'static str)>> = vec![Vec::new()];
    for &(p, _) in properties {
        out = out.iter().flat_map(|state| (0..p.value_count()).map(move |i| state.iter().copied().chain([(p.get_name(), p.value_name_from_index(i))]).collect())).collect();
    }
    out
}

/// A box drawn to the north, or upright, as this state has it.
fn placed_box(b: [f64; 6], faces: Faces, state: &[(&str, &str)]) -> [f64; 6] {
    // North down, up to the north; and north up, up to the south: as vanilla's models turn by `x` 90 and 270.
    let down = |[x1, y1, z1, x2, y2, z2]: [f64; 6]| [x1, z1, 16.0 - y2, x2, z2, 16.0 - y1];
    let up = |[x1, y1, z1, x2, y2, z2]: [f64; 6]| [x1, 16.0 - z2, y1, x2, 16.0 - z1, y2];
    let of = |name: &str| state.iter().find(|(p, _)| *p == name).map_or("", |(_, v)| *v);
    match (faces, of("facing"), of("axis")) {
        (Faces::Player | Faces::All, "east", _) => turned(b),
        (Faces::Player | Faces::All, "south", _) => turned(turned(b)),
        (Faces::Player | Faces::All, "west", _) => turned(turned(turned(b))),
        (Faces::All, "down", _) => down(b),
        (Faces::All, "up", _) => up(b),
        (Faces::Axis, _, "z") => down(b),
        (Faces::Axis, _, "x") => turned(down(b)),
        _ => b,
    }
}

/// The boxes of one state: the last rule instead of the others that fits, and all the ones as well. None without any rule.
fn shape(spec: &OwnStates, state: &[(&str, &str)]) -> Option<Vec<[f64; 6]>> {
    if spec.shapes.is_empty() {
        return None;
    }
    let fits = |when: &Option<(String, String)>| when.as_ref().is_none_or(|(p, v)| state.contains(&(p.as_str(), v.as_str())));
    let turn = |when: &Option<(String, String)>, b: &[f64; 6]| {
        // A side it's joined to is that side of the world, whichever way it faces.
        if when.as_ref().is_some_and(|(p, _)| SIDES.contains(&p.as_str())) { *b } else { placed_box(*b, spec.faces, state) }
    };
    let instead = spec.shapes.iter().rfind(|r| !r.also && fits(&r.when));
    let whole = !spec.shapes.iter().any(|r| !r.also && r.when.is_none());
    let base: Vec<[f64; 6]> = match instead {
        Some(r) => r.boxes.iter().map(|b| turn(&r.when, b)).collect(),
        // Only rules for some states: a whole block in the others.
        None if whole && spec.shapes.iter().any(|r| !r.also) => vec![[0.0, 0.0, 0.0, 16.0, 16.0, 16.0]],
        None => Vec::new(),
    };
    let more = spec.shapes.iter().filter(|r| r.also && fits(&r.when)).flat_map(|r| r.boxes.iter().map(|b| turn(&r.when, b)));
    Some(base.into_iter().chain(more).collect())
}

fn voxels(boxes: &[[f64; 6]]) -> VoxelShape {
    let list: Vec<BlockLocalAabb> = boxes.iter().map(|b| b.map(|v| v / 16.0)).map(|[x1, y1, z1, x2, y2, z2]| BlockLocalAabb::new(x1, y1, z1, x2, y2, z2)).collect();
    VoxelShape::from_boxes(list.leak())
}

/// A yes or no per state, with the fewest exceptions: SteelMC looks through them one by one.
fn bools(values: &[bool]) -> StateBooleanData {
    let usual = values.iter().filter(|v| **v).count() * 2 > values.len();
    let others: Vec<StateBooleanOverwrite> = (0..).zip(values).filter(|(_, v)| **v != usual).map(|(i, v)| StateBooleanOverwrite::new(i, *v)).collect();
    StateBooleanData::new(usual, others.leak())
}

/// Works a block's states out, or says what's wrong with them.
pub(crate) fn build(registry: &Registry, source: BlockRef, mut spec: OwnStates, light: Option<&Light>) -> Result<Made, Vec<String>> {
    let mut wrong = Vec::new();
    // A crop may copy wheat: its `age` takes the place of wheat's.
    if source.properties.iter().any(|p| !spec.states.iter().any(|(name, _)| name == p.get_name())) {
        wrong.push(format!("has states or a shape of its own, so it can't copy \"{}\", which has states: copy a plain block", source.key));
    }
    if spec.in_a_row && spec.faces != Faces::Player {
        wrong.push("`in_a_row` needs `faces_player`: which side is left depends on it".to_owned());
    }
    if spec.walls && spec.faces != Faces::Player {
        wrong.push("`hangs_on_walls` faces away from the wall, so not `faces_all` or `axis` as well".to_owned());
    }
    let all = properties(registry, &spec, &mut wrong);
    let count: u32 = all.iter().map(|(p, _)| u32::try_from(p.value_count()).unwrap_or(u32::MAX)).fold(1, u32::saturating_mul);
    if count > MOST {
        wrong.push(format!("has {count} states, more than {MOST}: all blocks of a server have 65,536 together"));
    }
    for r in &spec.shapes {
        if let Some((p, v)) = &r.when
            && !all.iter().any(|(q, _)| q.get_name() == p && q.get_possible_value_names().contains(&v.as_str()))
        {
            wrong.push(format!("a shape for \"{p}\" being \"{v}\", which it can't be"));
        }
        for b in &r.boxes {
            let [x1, y1, z1, x2, y2, z2] = *b;
            let inside = [x1, z1, x2, z2].iter().all(|v| (0.0..=16.0).contains(v)) && [y1, y2].iter().all(|v| (0.0..=24.0).contains(v));
            let room = !matches!(spec.faces, Faces::All | Faces::Axis) || y2 <= 16.0;
            if !(x1 < x2 && y1 < y2 && z1 < z2 && inside && room) {
                wrong.push(format!("the box {b:?}: west, bottom, north come before east, top, south; all within 0 to 16, the top up to 24 for one that doesn't lie down"));
            }
        }
    }
    if let Some(name) = &spec.grows
        && !spec.states.iter().any(|(n, v)| n == name && matches!(v, Values::Number(..)))
    {
        wrong.push(format!("grows(\"{name}\") isn't one of its numbers (state_number)"));
    }
    let mut which = |list: &[String], call: &str| -> Vec<Which> {
        let mut out = Vec::new();
        for name in list {
            match Which::parse(name) {
                Some(w) => out.push(w),
                None => wrong.push(format!("{call}(\"{name}\") isn't a block's name or a `#tag`")),
            }
        }
        out
    };
    let connects = which(&spec.connects, "connects_to");
    let stands = which(&spec.stands, "stands_on");
    if let Some(l) = light
        && let Err(why) = l.check(&all.iter().map(|(p, _)| *p).collect::<Vec<_>>())
    {
        wrong.push(why);
    }
    if !wrong.is_empty() {
        return Err(wrong);
    }

    let list = states(&all);
    let usual: Vec<(&str, &str)> = all.iter().map(|(p, i)| (p.get_name(), p.value_name_from_index(*i))).collect();
    let default_state_offset = u16::try_from(list.iter().position(|s| *s == usual).unwrap_or_default()).unwrap_or_default();
    spec.no_collision |= source.get_collision_shape(0).is_empty();
    // As vanilla's `noCollision` has it.
    spec.see_through |= spec.no_collision || !source.config.can_occlude;
    let (see_through, no_collision) = (spec.see_through, spec.no_collision);

    // Every different shape once: many states share one.
    let mut different: Vec<Vec<[f64; 6]>> = Vec::new();
    let mut number: Vec<u16> = Vec::with_capacity(list.len());
    for state in &list {
        let own = shape(&spec, state).unwrap_or_else(|| source.get_outline_shape(0).boxes().iter().map(|b| [b.min_x(), b.min_y(), b.min_z(), b.max_x(), b.max_y(), b.max_z()].map(|v| v * 16.0)).collect());
        let at = different.iter().position(|d| *d == own).unwrap_or_else(|| {
            different.push(own);
            different.len() - 1
        });
        number.push(u16::try_from(at).unwrap_or_default());
    }
    let voxel: Vec<VoxelShape> = different.iter().map(|d| voxels(d)).collect();
    let outline: Vec<VoxelShape> = number.iter().map(|n| voxel[usize::from(*n)]).collect();
    let pick = |empty: bool| -> &'static [VoxelShape] { if empty { vec![VoxelShape::EMPTY; outline.len()].leak() } else { outline.clone().leak() } };
    let (collision, occlusion) = (pick(no_collision), pick(see_through));
    let shapes = leak(OwnShapes { outline: outline.clone().leak(), collision, occlusion });
    let wet = |state: &[(&str, &str)]| state.contains(&("waterlogged", "true"));

    let light = list
        .iter()
        .enumerate()
        .map(|(i, state)| {
            let whole = is_shape_full_block(outline[i]);
            let copied = source.get_light_properties(0);
            BlockLightProperties {
                light_emission: light.map_or(copied.light_emission, |l| l.level(|name| state.iter().find(|(p, _)| *p == name).map(|(_, v)| *v))),
                // As vanilla works it out: a whole block that hides others stops it, water and whole glass dim it.
                light_dampening: if is_shape_full_block(occlusion[i]) { 15 } else { u8::from(!see_through && whole || wet(state)) },
                use_shape_for_light_occlusion: false,
            }
        })
        .collect();
    let whole: Vec<bool> = collision.iter().map(|s| is_shape_full_block(*s)).collect();
    let and = |copied: bool| bools(&whole.iter().map(|w| *w && copied && !see_through).collect::<Vec<_>>());
    let water: Vec<StateFluidOverwrite> = (0..).zip(&list).filter(|(_, s)| wet(s)).map(|(i, _)| StateFluidOverwrite::new(i, FluidState::source(&vanilla_fluids::WATER))).collect();
    Ok(Made {
        properties: all.iter().map(|(p, _)| *p).collect::<Vec<_>>().leak(),
        default_state_offset,
        suffocating: and(source.suffocating.value(0)),
        redstone_conductor: and(source.redstone_conductor.value(0)),
        fluid_state: StateFluidData::new(source.fluid_state.value(0), water.leak()),
        shapes,
        light,
        placing: Arc::new(Placing { spec, connects, stands, shapes: (number, different) }),
    })
}

impl Made {
    /// The copy with these states and shapes.
    pub(crate) fn put(&self, block: &mut Block) {
        block.properties = self.properties;
        block.default_state_offset = self.default_state_offset;
        block.suffocating = self.suffocating;
        block.redstone_conductor = self.redstone_conductor;
        block.fluid_state = self.fluid_state;
        block.weld_shapes = Some(self.shapes);
    }

    /// Whether vanilla would count it as solid, by its usual state: as high as a block, or nearly as big.
    pub(crate) fn solid(&self) -> bool {
        let shape = self.shapes.collision[usize::from(self.default_state_offset)];
        let size = |axis| shape.max(axis) - shape.min(axis);
        !shape.is_empty() && (size(Axis::Y) >= 1.0 || (size(Axis::X) + size(Axis::Y) + size(Axis::Z)) / 3.0 >= 0.729_166_666_666_666_6)
    }

    /// What to say in the log about a block with this many states.
    pub(crate) fn many(&self) -> Option<usize> {
        (self.light.len() > MANY as usize).then_some(self.light.len())
    }
}

impl Placing {
    /// The blocks and tags it names that this server hasn't, once every mod registered.
    pub(crate) fn unknown(&self, registry: &Registry) -> Vec<String> {
        let gone = |w: &&Which| match w {
            Which::Own => false,
            Which::Block(id) => registry.blocks.by_key(id).is_none(),
            Which::Tag(id) => registry.blocks.get_tag(id).is_none(),
        };
        self.connects
            .iter()
            .chain(&self.stands)
            .filter(gone)
            .map(|w| match w {
                Which::Tag(id) => format!("there's no block tag \"#{id}\""),
                Which::Block(id) => format!("there's no block \"{id}\""),
                Which::Own => String::new(),
            })
            .collect()
    }

    /// For Weld Client (format 20): the properties with their values in order, the usual state, each state's shape, and how it's placed.
    pub(crate) fn json(&self, block: BlockRef, asks_server: bool) -> serde_json::Value {
        let names = |list: &[Which]| list.iter().map(|w| match w { Which::Own => String::new(), Which::Block(id) => id.to_string(), Which::Tag(id) => format!("#{id}") }).collect::<Vec<_>>();
        let faces = match self.spec.faces {
            Faces::Nowhere => "",
            Faces::Player => "player",
            Faces::All => "all",
            Faces::Axis => "axis",
        };
        serde_json::json!({
            "states": block.properties.iter().map(|p| serde_json::json!({ "name": p.get_name(), "values": p.get_possible_value_names() })).collect::<Vec<_>>(),
            "usual": block.default_state_offset,
            "shapes": self.shapes.1,
            "shape": self.shapes.0,
            "no_collision": self.spec.no_collision,
            "see_through": self.spec.see_through,
            "faces": faces,
            "walls": self.spec.walls,
            "two_high": self.spec.two_high,
            "row": self.spec.in_a_row,
            "connects": names(&self.connects),
            "stands": names(&self.stands),
            "asks_server": asks_server,
        })
    }

    fn joins(&self, own: BlockRef, other: BlockRef) -> bool {
        self.connects.iter().any(|w| if *w == Which::Own { std::ptr::eq(own, other) } else { w.is(other) })
    }
}

/// The blockstate file of a block of a mod's that ships none: its model (`<name>`, or `<name>_lower` and `<name>_upper`) turned the way it
/// faces or lies, with `<name>_side`, drawn to the north, on each side it's joined to. `has`: whether the mod has a model by that name.
pub(crate) fn blockstate(id: &Identifier, own: &serde_json::Value, has: impl Fn(&str) -> bool) -> Option<serde_json::Value> {
    use serde_json::json;
    let halves: &[(&str, &str)] = if own["two_high"] == true { &[("lower", "_lower"), ("upper", "_upper")] } else { &[("", "")] };
    if !halves.iter().all(|(_, end)| has(&format!("{}{end}", id.path))) {
        return None;
    }
    let turns: &[(&str, &str, i32, i32)] = match own["faces"].as_str()? {
        "player" => &[("facing", "north", 0, 0), ("facing", "east", 0, 90), ("facing", "south", 0, 180), ("facing", "west", 0, 270)],
        "all" => &[("facing", "north", 0, 0), ("facing", "east", 0, 90), ("facing", "south", 0, 180), ("facing", "west", 0, 270), ("facing", "up", 270, 0), ("facing", "down", 90, 0)],
        "axis" => &[("axis", "y", 0, 0), ("axis", "z", 90, 0), ("axis", "x", 90, 90)],
        _ => &[("", "", 0, 0)],
    };
    let model = |end: &str, x: i32, y: i32| {
        let mut m = json!({ "model": format!("{}:block/{}{end}", id.namespace, id.path) });
        for (name, turn) in [("x", x), ("y", y)] {
            if turn != 0 {
                m[name] = json!(turn);
            }
        }
        m
    };
    let each = turns.iter().flat_map(|&(p, v, x, y)| halves.iter().map(move |&(half, end)| (p, v, half, end, x, y)));
    let sides = own["connects"].as_array().is_some_and(|c| !c.is_empty()) && has(&format!("{}_side", id.path));
    if !sides {
        let variants: serde_json::Map<_, _> = each
            .map(|(p, v, half, end, x, y)| {
                let when: Vec<String> = [(p, v), ("half", half)].iter().filter(|(p, v)| !p.is_empty() && !v.is_empty()).map(|(p, v)| format!("{p}={v}")).collect();
                (when.join(","), model(end, x, y))
            })
            .collect();
        return Some(json!({ "variants": variants }));
    }
    let mut parts: Vec<_> = each
        .map(|(p, v, half, end, x, y)| {
            let when: serde_json::Map<_, _> = [(p, v), ("half", half)].iter().filter(|(p, v)| !p.is_empty() && !v.is_empty()).map(|(p, v)| ((*p).to_owned(), json!(v))).collect();
            if when.is_empty() { json!({ "apply": model(end, x, y) }) } else { json!({ "when": when, "apply": model(end, x, y) }) }
        })
        .collect();
    for (side, y) in SIDES.iter().zip([0, 90, 180, 270]) {
        let mut apply = model("_side", 0, y);
        apply["uvlock"] = json!(true);
        parts.push(json!({ "when": { *side: "true" }, "apply": apply }));
    }
    Some(json!({ "multipart": parts }))
}

/// The two halves' property.
const HALF: &steel_registry::blocks::properties::EnumProperty<DoubleBlockHalf> = &P::DOUBLE_BLOCK_HALF;

/// Whether this is the upper half of a two-high block of a mod's.
pub(crate) fn is_upper(state: BlockStateId) -> bool {
    state.try_get_value(HALF) == Some(DoubleBlockHalf::Upper)
}

/// The behaviour of a block with states of its own, under Weld's adapter.
pub(crate) struct OwnBlock {
    pub block: BlockRef,
    pub placing: Arc<Placing>,
    pub hooks: BlockHooks,
}

impl OwnBlock {
    /// `state` with its joints and its place in a row, from the blocks around `pos`; `known`: a side already looked at.
    fn joined(&self, mut state: BlockStateId, world: &dyn LevelReader, pos: BlockPos, known: Option<(Direction, BlockStateId)>) -> BlockStateId {
        let beside = |d: Direction| match known {
            Some((side, state)) if side == d => state,
            _ => world.get_block_state(d.relative(pos)),
        };
        if !self.placing.connects.is_empty() {
            for (d, p) in [(Direction::North, &P::NORTH), (Direction::East, &P::EAST), (Direction::South, &P::SOUTH), (Direction::West, &P::WEST)] {
                state = state.set_value(p, self.placing.joins(self.block, beside(d).get_block()));
            }
        }
        if self.placing.spec.in_a_row {
            let facing = state.get_value(&P::HORIZONTAL_FACING);
            let same = |d: Direction| {
                let other = beside(d);
                std::ptr::eq(other.get_block(), self.block) && other.get_value(&P::HORIZONTAL_FACING) == facing
            };
            // Seen from the front, its left is a quarter turn right of where it faces.
            let row = match (same(facing.rotate_y_clockwise()), same(facing.rotate_y_counter_clockwise())) {
                (false, false) => "single",
                (false, true) => "left",
                (true, true) => "middle",
                (true, false) => "right",
            };
            state = super::hooks::State { state }.with("row", row).map_or(state, |s| s.state);
        }
        state
    }

    /// The state it would have here, before its joints: facing, water, and a wall for one that hangs.
    fn usual_state(&self, context: &BlockPlaceContext<'_>) -> Option<BlockStateId> {
        let (spec, pos) = (&self.placing.spec, context.place_pos());
        let mut state = self.block.default_state();
        if spec.waterlogged {
            state = state.set_value(&P::WATERLOGGED, context.is_water_source());
        }
        if spec.walls {
            return context.get_nearest_looking_directions().into_iter().filter(|d| d.get_axis() != Axis::Y).map(|d| state.set_value(&P::HORIZONTAL_FACING, d.opposite())).find(|s| self.can_survive(*s, context.world.as_ref(), pos));
        }
        Some(match spec.faces {
            Faces::Nowhere => state,
            Faces::Player => state.set_value(&P::HORIZONTAL_FACING, context.horizontal_direction().opposite()),
            Faces::All => state.set_value(&P::FACING, context.get_nearest_looking_direction().opposite()),
            Faces::Axis => state.set_value(&P::AXIS, context.clicked_face().get_axis()),
        })
    }

    /// The other half is taken away without its drops: in creative, or with the wrong tool.
    fn no_drops_below(&self, world: &Arc<World>, pos: BlockPos, player: &Player) {
        let below = pos.below();
        let lower = world.get_block_state(below);
        if std::ptr::eq(lower.get_block(), self.block) && !is_upper(lower) {
            world.set_block(below, fluid_state_to_block(lower.get_fluid_state()), UpdateFlags::UPDATE_ALL | UpdateFlags::UPDATE_SUPPRESS_DROPS);
            world.destroy_block_effect(below, u32::from(lower.0), Some(player.id()));
        }
    }
}

impl BlockBehavior for OwnBlock {
    fn get_state_for_placement(&self, context: &BlockPlaceContext<'_>) -> Option<BlockStateId> {
        let pos = context.place_pos();
        if self.placing.spec.two_high && (pos.y() >= context.world.max_y_exclusive() - 1 || !context.world.get_block_state(pos.above()).is_replaceable()) {
            return None;
        }
        let mut state = self.usual_state(context)?;
        if let Some(decided) = self.hooks.placed_as(state, context) {
            state = decided?.state;
            if !std::ptr::eq(state.get_block(), self.block) {
                return None;
            }
        }
        Some(self.joined(state, context.world.as_ref(), pos, None))
    }

    fn update_shape(&self, state: BlockStateId, world: &dyn ScheduledTickAccess, pos: BlockPos, direction: Direction, _neighbor_pos: BlockPos, neighbor_state: BlockStateId) -> BlockStateId {
        let spec = &self.placing.spec;
        if spec.waterlogged && state.get_value(&P::WATERLOGGED) {
            world.schedule_fluid_tick_default(pos, &vanilla_fluids::WATER, world.fluid_tick_delay(&vanilla_fluids::WATER));
        }
        if direction.get_axis() != Axis::Y {
            if spec.walls && !self.can_survive(state, world, pos) {
                return vanilla_blocks::AIR.default_state();
            }
            return self.joined(state, world, pos, Some((direction, neighbor_state)));
        }
        if spec.two_high && is_upper(state) == (direction == Direction::Down) {
            let other = std::ptr::eq(neighbor_state.get_block(), self.block) && is_upper(neighbor_state) != is_upper(state);
            if !other {
                return vanilla_blocks::AIR.default_state();
            }
            // One block: what a mod sets on a half is so of both, but for what's around each.
            let mut own = neighbor_state.set_value(HALF, state.get_value(HALF));
            if spec.waterlogged {
                own = own.set_value(&P::WATERLOGGED, state.get_value(&P::WATERLOGGED));
            }
            return self.joined(own, world, pos, None);
        }
        if direction == Direction::Down && !self.can_survive(state, world, pos) {
            return vanilla_blocks::AIR.default_state();
        }
        state
    }

    fn can_survive(&self, state: BlockStateId, world: &dyn LevelReader, pos: BlockPos) -> bool {
        if is_upper(state) && self.placing.spec.two_high {
            let below = world.get_block_state(pos.below());
            return std::ptr::eq(below.get_block(), self.block) && !is_upper(below);
        }
        if self.placing.spec.walls {
            let front = state.get_value(&P::HORIZONTAL_FACING);
            let wall = front.opposite().relative(pos);
            if !world.is_face_sturdy(world.get_block_state(wall), wall, front) {
                return false;
            }
        }
        if self.placing.stands.is_empty() {
            return true;
        }
        let below = pos.below();
        let under = world.get_block_state(below);
        self.placing.stands.iter().any(|w| if *w == Which::Own { world.is_face_sturdy_for(under, below, Direction::Up, SupportType::Full) } else { w.is(under.get_block()) })
    }

    fn set_placed_by(&self, state: BlockStateId, world: &Arc<World>, pos: BlockPos, _source: &PlacementSource<'_>) {
        if !self.placing.spec.two_high {
            return;
        }
        let above = pos.above();
        let mut upper = state.set_value(HALF, DoubleBlockHalf::Upper);
        if self.placing.spec.waterlogged {
            let there = world.get_block_state(above).get_fluid_state();
            upper = upper.set_value(&P::WATERLOGGED, there.is_source() && std::ptr::eq(there.fluid_id, &vanilla_fluids::WATER));
        }
        world.set_block(above, self.joined(upper, world.as_ref(), above, None), UpdateFlags::UPDATE_ALL);
    }

    fn random_tick(&self, state: BlockStateId, world: &Arc<World>, pos: BlockPos) {
        self.grow_now_and_then(state, world, pos);
    }

    fn as_bonemealable(&self) -> Option<&dyn crate::behavior::blocks::vegetation::bonemealable::Bonemealable> {
        self.placing.spec.grows.is_some().then_some(self)
    }

    fn player_will_destroy(&self, state: BlockStateId, world: &Arc<World>, pos: BlockPos, player: &Player) -> BlockStateId {
        if self.placing.spec.two_high && is_upper(state) {
            let right_tool = || !self.block.config.requires_correct_tool_for_drops || player.inventory.lock().get_item_in_hand(InteractionHand::MainHand).is_correct_tool_for_drops(state);
            if player.has_infinite_materials() || !right_tool() {
                self.no_drops_below(world, pos, player);
            }
        }
        state
    }
}

/// The lower half's state for this upper one.
pub(crate) fn lower(state: BlockStateId) -> BlockStateId {
    state.set_value(HALF, DoubleBlockHalf::Lower)
}

/// The blocks and `#tags` the mods' blocks join and stand on must be there, now that everything registered.
pub(crate) fn check_names(reg: &mut super::Registrar<'_>) {
    let wrong: Vec<String> = reg
        .infos
        .iter()
        .filter_map(|i| Some((i.block, i.own.as_ref()?)))
        .flat_map(|(block, own)| own.unknown(reg.registry).into_iter().map(move |why| format!("block \"{}\": {why}", block.key)))
        .collect();
    reg.errors.extend(wrong);
}

/// Blocks for the tests, of the mod `weld_test`.
#[cfg(test)]
pub(crate) fn register_test_blocks(reg: &mut super::Registrar<'_>) {
    use super::hooks::{Face, Used};
    use super::loot::Loot;
    reg.owner = "weld_test";
    let chair = reg
        .block("chair")
        .copy_of("minecraft:oak_planks")
        .faces_player()
        .state("cushion", &["none", "red", "blue"])
        .state_bool("lit")
        .waterlogged()
        .shape(&[[2, 0, 2, 14, 8, 14], [2, 8, 12, 14, 16, 14]])
        .shape_when("lit", "true", &[[0, 0, 0, 16, 16, 16]])
        .shape_also_when("cushion", "red", &[[3.0, 8.0, 3.0, 13.0, 8.5, 12.0]])
        .light_when("lit", "true", 9)
        .register();
    reg.migrate_state(chair, "cushion", "pink", "red");
    let post = reg
        .block("post")
        .copy_of("minecraft:iron_block")
        .two_high()
        .waterlogged()
        .state_bool("lit")
        .state_number("clicks", 0..=3)
        .no_collision()
        .shape(&[[6, 0, 6, 10, 16, 10]])
        .slot("note")
        .drops(Loot::itself())
        .stands_on_any()
        .on_used(|ctx| {
            let state = ctx.state().with("lit", if ctx.clicked_upper() { "true" } else { "false" }).and_then(|s| s.with("clicks", "2"));
            ctx.world().set_block(ctx.pos(), state.expect("its states"));
            Used::Handled
        })
        .register();
    reg.block_item(post);
    let _ = reg
        .block("bars")
        .copy_of("minecraft:oak_planks")
        .connects_to_itself()
        .connects_to("#minecraft:wool")
        .shape(&[[6, 0, 6, 10, 24, 10]])
        .shape_per_connection(&[[7, 6, 0, 9, 15, 6]])
        .register();
    let _ = reg.block("sofa").copy_of("minecraft:oak_planks").faces_player().in_a_row().shape(&[[0, 0, 0, 16, 8, 16]]).register();
    let sign = reg.block("sign").copy_of("minecraft:oak_planks").hangs_on_walls().shape(&[[0, 4, 14, 16, 12, 16]]).drops(Loot::itself()).register();
    reg.block_item(sign);
    let _ = reg.block("beam").copy_of("minecraft:oak_planks").axis().see_through().shape(&[[4, 0, 4, 12, 16, 12]]).register();
    let _ = reg.block("nozzle").copy_of("minecraft:oak_planks").faces_all().shape(&[[4, 4, 0, 12, 10, 8]]).register();
    // Only on top of something; on its clicked half.
    let _ = reg
        .block("dial")
        .copy_of("minecraft:oak_planks")
        .state("side", &["west", "east"])
        .placed_as(|ctx| if ctx.face() == Face::Up { ctx.state().with("side", if ctx.spot()[0] < 0.5 { "west" } else { "east" }) } else { None })
        .register();
}

#[cfg(test)]
#[path = "own_states/tests.rs"]
mod tests;
