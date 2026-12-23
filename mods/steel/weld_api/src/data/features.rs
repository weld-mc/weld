//! Vanilla's files for features, placed features and processor lists (step9h.md), as SteelMC's own types.
//!
//! SteelMC reads these files in its build script only. The weave copies those readers into `steel_registry`
//! (`weld_feature_files`, `weld_processor_files`), and this turns what they read into the types the server runs on: the
//! same shapes, with blocks, tags and other entries looked up instead of named. A field SteelMC adds or renames stops
//! the build here.
//!
//! A mistake doesn't stop the reading: it's noted with a harmless value in its place, so one start lists them all.

use steel_registry::blocks::{Block, BlockRef};
use steel_registry::feature as to;
use steel_registry::fluid::FluidRef;
use steel_registry::structure_processor as to_proc;
use steel_registry::{Registry, RegistryExt as _, Tag, TagRef, vanilla_blocks, vanilla_fluids};
use steel_registry::{weld_build_shared as from_shared, weld_feature_files as from, weld_processor_files as from_proc};
use steel_utils::value_providers::{FloatProvider, HeightProvider, IntProvider, UniformIntProvider, VerticalAnchor};
use steel_utils::{Direction, Identifier, Rotation};

/// Finds what files name, reading it first when it's in a mod's file not read yet.
pub(crate) trait Look {
    fn feature(&mut self, key: &Identifier) -> Result<to::ConfiguredFeatureEntryRef, Miss>;
    fn placed(&mut self, key: &Identifier) -> Result<to::PlacedFeatureEntryRef, Miss>;
    /// Whether there is such a processor list, or structure file.
    fn processors(&mut self, key: &Identifier) -> bool;
    fn template(&mut self, key: &Identifier) -> bool;
}

/// Why something named isn't there.
pub(crate) enum Miss {
    None,
    /// It's inside itself; the way around.
    Loop(String),
    /// It's wrong itself, which was said.
    Told,
}

/// Where names are looked up, and what was wrong.
pub(crate) struct Cx<'r> {
    registry: &'r Registry,
    look: &'r mut dyn Look,
    pub mistakes: Vec<String>,
    /// Something it needs was wrong, which was said.
    pub told: bool,
    /// Block tags named, to be checked once the tags are final.
    pub block_tags: Vec<Identifier>,
}

impl<'r> Cx<'r> {
    pub(crate) fn new(registry: &'r Registry, look: &'r mut dyn Look) -> Self {
        Self { registry, look, mistakes: Vec::new(), told: false, block_tags: Vec::new() }
    }

    fn missed(&mut self, miss: Miss, none: String) {
        match miss {
            Miss::None => self.wrong(none),
            Miss::Loop(round) => self.wrong(format_args!("it's inside itself: {round}")),
            Miss::Told => self.told = true,
        }
    }

    fn wrong(&mut self, what: impl std::fmt::Display) {
        let what = what.to_string();
        if !self.mistakes.contains(&what) {
            self.mistakes.push(what);
        }
    }

    fn block(&mut self, name: &Identifier) -> BlockRef {
        self.registry.blocks.by_key(name).unwrap_or_else(|| {
            self.wrong(format_args!("there's no block \"{name}\""));
            &vanilla_blocks::STONE
        })
    }

    /// Checks a block's properties, which SteelMC looks at while a chunk generates.
    fn state(&mut self, name: &Identifier, properties: &std::collections::BTreeMap<String, String>) -> BlockRef {
        let block = self.block(name);
        if block.key != *name {
            return block;
        }
        for (key, value) in properties {
            match block.properties.iter().find(|p| p.get_name() == key) {
                None => self.wrong(format_args!("block \"{name}\" has no property \"{key}\"")),
                Some(p) if !p.get_possible_value_names().contains(&value.as_str()) => {
                    self.wrong(format_args!("block \"{name}\": \"{key}\" can't be \"{value}\""));
                }
                Some(_) => {}
            }
        }
        block
    }
}

/// Turns a value from a file into the server's.
pub(crate) trait Make<T> {
    fn make(self, cx: &mut Cx<'_>) -> T;
}

macro_rules! as_is {
    ($($t:ty),* $(,)?) => { $(impl Make<$t> for $t { fn make(self, _: &mut Cx<'_>) -> $t { self } })* };
}
as_is!(
    bool, i32, u32, i64, f32, f64, String, Identifier, Direction, Rotation, UniformIntProvider, FloatProvider,
    HeightProvider, VerticalAnchor, [i32; 2], std::borrow::Cow<'static, Identifier>,
);

impl<A: Make<B>, B> Make<Vec<B>> for Vec<A> {
    fn make(self, cx: &mut Cx<'_>) -> Vec<B> {
        self.into_iter().map(|a| a.make(cx)).collect()
    }
}

impl<A: Make<B>, B> Make<Option<B>> for Option<A> {
    fn make(self, cx: &mut Cx<'_>) -> Option<B> {
        self.map(|a| a.make(cx))
    }
}

impl<A: Make<B>, B> Make<Box<B>> for Box<A> {
    fn make(self, cx: &mut Cx<'_>) -> Box<B> {
        Box::new((*self).make(cx))
    }
}

impl Make<to::Offset> for from::Offset {
    fn make(self, _: &mut Cx<'_>) -> to::Offset {
        self.into()
    }
}

impl Make<BlockRef> for Identifier {
    fn make(self, cx: &mut Cx<'_>) -> BlockRef {
        cx.block(&self)
    }
}

impl Make<TagRef<Block>> for Identifier {
    fn make(self, cx: &mut Cx<'_>) -> TagRef<Block> {
        cx.block_tags.push(self.clone());
        Box::leak(Box::new(Tag::new(self)))
    }
}

impl Make<to::BlockRefList> for from::IdentifierList {
    fn make(self, cx: &mut Cx<'_>) -> to::BlockRefList {
        to::BlockRefList(self.0.make(cx))
    }
}

impl Make<to::FluidRefList> for from::IdentifierList {
    fn make(self, cx: &mut Cx<'_>) -> to::FluidRefList {
        to::FluidRefList(self.0.iter().map(|name| fluid(name, cx)).collect())
    }
}

fn fluid(name: &Identifier, cx: &mut Cx<'_>) -> FluidRef {
    cx.registry.fluids.by_key(name).unwrap_or_else(|| {
        cx.wrong(format_args!("there's no fluid \"{name}\""));
        &vanilla_fluids::EMPTY
    })
}

impl Make<to::BlockHolderSet> for from::BlockHolderSet {
    fn make(self, cx: &mut Cx<'_>) -> to::BlockHolderSet {
        match self {
            Self::Tag(tag) => to::BlockHolderSet::Tag(tag.make(cx)),
            Self::Entries(blocks) => to::BlockHolderSet::Entries(blocks.make(cx)),
        }
    }
}

fn leaked(properties: std::collections::BTreeMap<String, String>) -> &'static [(&'static str, &'static str)] {
    let list: Vec<(&'static str, &'static str)> = properties.into_iter().map(|(k, v)| (&*k.leak(), &*v.leak())).collect();
    list.leak()
}

impl Make<to::BlockStateData> for from_shared::BlockStateData {
    fn make(self, cx: &mut Cx<'_>) -> to::BlockStateData {
        to::BlockStateData { block: cx.state(&self.name, &self.properties), properties: leaked(self.properties) }
    }
}

/// Processor lists keep the names; they're only checked.
impl Make<steel_registry::shared_structs::BlockStateData> for from_shared::BlockStateData {
    fn make(self, cx: &mut Cx<'_>) -> steel_registry::shared_structs::BlockStateData {
        cx.state(&self.name, &self.properties);
        steel_registry::shared_structs::BlockStateData { name: self.name, properties: self.properties }
    }
}

impl Make<to::FluidStateData> for from_shared::FluidStateData {
    fn make(self, cx: &mut Cx<'_>) -> to::FluidStateData {
        let fluid = fluid(&self.name, cx);
        for (key, value) in &self.properties {
            let right = match key.as_str() {
                "falling" if !fluid.is_empty => matches!(value.as_str(), "true" | "false"),
                "level" if !fluid.is_empty && !fluid.is_source => value.parse::<u8>().is_ok_and(|l| (1..=8).contains(&l)),
                _ => false,
            };
            if !right {
                cx.wrong(format_args!("fluid \"{}\" can't have \"{key}\": \"{value}\"", self.name));
            }
        }
        to::FluidStateData { fluid, properties: leaked(self.properties) }
    }
}

impl Make<to::ConfiguredFeatureRef> for from::ConfiguredFeatureRef {
    fn make(self, cx: &mut Cx<'_>) -> to::ConfiguredFeatureRef {
        match self {
            Self::Inline(kind) => to::ConfiguredFeatureRef::Inline(kind.make(cx)),
            Self::Reference(name) => match cx.look.feature(&name) {
                Ok(it) => to::ConfiguredFeatureRef::Reference(it),
                Err(miss) => {
                    cx.missed(miss, format!("there's no feature \"{name}\" (worldgen/feature)"));
                    to::ConfiguredFeatureRef::Inline(Box::new(to::ConfiguredFeatureKind::NoOp))
                }
            },
        }
    }
}

/// A placed feature inside another one. SteelMC can't check its biome there: vanilla stops with an error too.
impl Make<to::PlacedFeatureRef> for from::PlacedFeatureRef {
    fn make(self, cx: &mut Cx<'_>) -> to::PlacedFeatureRef {
        let made = match self {
            Self::Inline(data) => to::PlacedFeatureRef::Inline(data.make(cx)),
            Self::Reference(name) => match cx.look.placed(&name) {
                Ok(it) => to::PlacedFeatureRef::Reference(it),
                Err(miss) => {
                    cx.missed(miss, format!("there's no placed feature \"{name}\" (worldgen/placed_feature)"));
                    let feature = to::ConfiguredFeatureRef::Inline(Box::new(to::ConfiguredFeatureKind::NoOp));
                    to::PlacedFeatureRef::Inline(Box::new(to::PlacedFeatureData { feature, placement: Vec::new() }))
                }
            },
        };
        let (name, data) = match &made {
            to::PlacedFeatureRef::Reference(it) => (format!("\"{}\"", it.key), &it.data),
            to::PlacedFeatureRef::Inline(data) => ("one written inside it".to_owned(), &**data),
        };
        if data.placement.iter().any(|p| matches!(p, to::PlacementModifier::Biome)) {
            cx.wrong(format_args!("it places another placed feature, {name}, that has a `minecraft:biome` rule; that rule only works for one a biome lists"));
        }
        made
    }
}

impl Make<to::BlockStateProviderKind> for from::BlockStateProviderKind {
    fn make(self, cx: &mut Cx<'_>) -> to::BlockStateProviderKind {
        type To = to::BlockStateProviderKind;
        match self {
            Self::Reference(name) => match cx.registry.block_state_providers.by_key(&name) {
                Some(it) => To::Reference(it),
                None => {
                    cx.wrong(format_args!("there's no block state provider \"{name}\"; write it out in place of the name"));
                    To::Simple { state: to::BlockStateData { block: &vanilla_blocks::STONE, properties: &[] } }
                }
            },
            Self::Simple { state } => To::Simple { state: state.make(cx) },
            Self::Weighted { entries } => {
                weights(cx, "states", entries.iter().map(|e| i64::from(e.weight)));
                To::Weighted { entries: entries.make(cx) }
            }
            Self::RotatedBlock { state, direction } => To::RotatedBlock { state: state.make(cx), direction },
            Self::RandomizedInt { property, source, values } => To::RandomizedInt { property, source: source.make(cx), values },
            Self::RuleBased { fallback, rules } => To::RuleBased { fallback: fallback.make(cx), rules: rules.make(cx) },
            Self::Noise(it) => {
                some(cx, "states", it.states.len());
                To::Noise(it.make(cx))
            }
            Self::NoiseThreshold(it) => {
                some(cx, "low_states", it.low_states.len());
                some(cx, "high_states", it.high_states.len());
                To::NoiseThreshold(it.make(cx))
            }
            Self::DualNoise(it) => {
                some(cx, "states", it.states.len());
                if it.variety[0] < 1 || it.variety[0] > it.variety[1] {
                    cx.wrong(format_args!("variety {:?} must be two numbers from 1 up, the lower first", it.variety));
                }
                To::DualNoise(it.make(cx))
            }
            Self::CopyProperties { source } => To::CopyProperties { source: source.make(cx) },
            Self::RandomBlock { blocks } => To::RandomBlock { blocks: blocks.make(cx) },
        }
    }
}

/// What a block is compared with. The names stay names here, so they're checked by hand.
impl Make<to_proc::StructureRuleTestData> for from_proc::StructureRuleTestData {
    fn make(self, cx: &mut Cx<'_>) -> to_proc::StructureRuleTestData {
        type To = to_proc::StructureRuleTestData;
        match self {
            Self::AlwaysTrue => To::AlwaysTrue,
            Self::BlockMatch { block } => {
                cx.block(&block);
                To::BlockMatch { block }
            }
            Self::RandomBlockMatch { block, probability } => {
                cx.block(&block);
                To::RandomBlockMatch { block, probability }
            }
            Self::TagMatch { tag } => {
                cx.block_tags.push(tag.clone());
                To::TagMatch { tag }
            }
            Self::BlockStateMatch { block_state } => To::BlockStateMatch { block_state: block_state.make(cx) },
            Self::RandomBlockStateMatch { block_state, probability } => To::RandomBlockStateMatch { block_state: block_state.make(cx), probability },
            Self::AllOf { rules } => To::AllOf { rules: rules.make(cx) },
            Self::AnyOf { rules } => To::AnyOf { rules: rules.make(cx) },
            Self::Not { rule } => To::Not { rule: rule.make(cx) },
            Self::HeightMatch { min_inclusive, max_inclusive } => To::HeightMatch { min_inclusive, max_inclusive },
        }
    }
}

// ---- Where a file is wrong ----

/// The innermost part of a file that can't be read, as the reader itself only says "no variant fits" for a part that may
/// be written in more than one way.
pub(crate) fn wrong_part(json: &serde_json::Value) -> Option<String> {
    use serde_json::Value;

    fn inside(json: &Value, at: &str) -> Option<String> {
        match json {
            Value::Array(list) => list.iter().enumerate().find_map(|(i, v)| inside(v, &format!("{at}[{i}]"))),
            Value::Object(map) => {
                let path = |k: &str| if at.is_empty() { k.to_owned() } else { format!("{at}.{k}") };
                map.iter().find_map(|(k, v)| inside(v, &path(k))).or_else(|| {
                    let kind = map.get("type").or_else(|| map.get("predicate_type"))?.as_str()?;
                    let why = part(json, kind)?;
                    let at = if at.is_empty() { String::new() } else { format!("{at}: ") };
                    Some(if why.is_empty() { format!("{at}SteelMC has no \"{kind}\" here, or one of its fields is missing or wrong") } else { format!("{at}\"{kind}\": {why}") })
                })
            }
            _ => None,
        }
    }

    /// `None`: it's one of the parts a file has. Else why it isn't the one it says it is, empty when no kind has its name.
    fn part(json: &Value, kind: &str) -> Option<String> {
        fn as_a<T: serde::de::DeserializeOwned>(json: &Value) -> Result<(), String> {
            serde_json::from_value::<T>(json.clone()).map(drop).map_err(|e| e.to_string())
        }
        let mut why = String::new();
        for read in [
            as_a::<from::ConfiguredFeatureKind>,
            as_a::<from::BlockStateProviderKind>,
            as_a::<from::PlacementModifier>,
            as_a::<from::BlockPredicate>,
            as_a::<from::TrunkPlacer>,
            as_a::<from::FoliagePlacer>,
            as_a::<from::FeatureSize>,
            as_a::<from::RootPlacer>,
            as_a::<from::TreeDecorator>,
            as_a::<IntProvider>,
            as_a::<HeightProvider>,
            as_a::<FloatProvider>,
            as_a::<from_proc::StructureRuleTestData>,
            as_a::<from_proc::PosRuleTestData>,
            as_a::<from_proc::RuleBlockEntityModifierData>,
        ] {
            match read(json) {
                Ok(()) => return None,
                Err(e) if why.is_empty() && ![kind, "untagged", "missing field `predicate_type`", "missing field `type`"].iter().any(|w| e.contains(w)) => why = e,
                Err(_) => {}
            }
        }
        Some(why)
    }

    inside(json, "")
}

// ---- What would stop the server while a chunk is made, or make no sense there ----

fn some(cx: &mut Cx<'_>, what: &str, count: usize) {
    if count == 0 {
        cx.wrong(format_args!("`{what}` is empty: it needs at least one"));
    }
}

fn weights(cx: &mut Cx<'_>, what: &str, all: impl Iterator<Item = i64>) {
    let (mut total, mut below) = (0, false);
    for weight in all {
        total += weight;
        below |= weight < 0;
    }
    if below || total == 0 || total > i64::from(i32::MAX) {
        cx.wrong(format_args!("the weights in `{what}` add up to {total}: none may be below 0, and one must be above"));
    }
}

/// Number ranges the wrong way round.
impl Make<IntProvider> for IntProvider {
    fn make(self, cx: &mut Cx<'_>) -> IntProvider {
        let range = match &self {
            Self::Constant(_) => None,
            Self::Uniform { min_inclusive, max_inclusive }
            | Self::BiasedToBottom { min_inclusive, max_inclusive }
            | Self::VeryBiasedToBottom { min_inclusive, max_inclusive }
            | Self::ClampedNormal { min_inclusive, max_inclusive, .. } => Some((*min_inclusive, *max_inclusive)),
            Self::Clamped { source, min_inclusive, max_inclusive } => {
                let _: IntProvider = (**source).clone().make(cx);
                Some((*min_inclusive, *max_inclusive))
            }
            Self::Trapezoid { min, max, plateau } => {
                if *plateau < 0 {
                    cx.wrong(format_args!("a plateau of {plateau} is below 0"));
                }
                Some((*min, *max))
            }
            Self::WeightedList { distribution } => {
                weights(cx, "distribution", distribution.iter().map(|e| i64::from(e.weight)));
                for entry in distribution {
                    let _: IntProvider = entry.data.clone().make(cx);
                }
                None
            }
        };
        if let Some((min, max)) = range.filter(|(min, max)| min > max) {
            cx.wrong(format_args!("a number from {min} to {max}: the lower one comes first"));
        }
        self
    }
}

fn placement_rules(made: &to::PlacedFeatureData, cx: &mut Cx<'_>) {
    for rule in &made.placement {
        match rule {
            to::PlacementModifier::RarityFilter { chance } if *chance < 1 => {
                cx.wrong(format_args!("`rarity_filter` with a chance of {chance}: it must be 1 or more"));
            }
            to::PlacementModifier::RandomlySelected { placements } => {
                some(cx, "placements", placements.len());
                if placements.iter().any(|p| !matches!(p, to::PlacementModifier::Offset { .. })) {
                    cx.wrong("inside `randomly_selected`, SteelMC only knows `minecraft:offset`");
                }
            }
            _ => {}
        }
    }
}

fn ore(made: &to::OreConfiguration, cx: &mut Cx<'_>) {
    fn known(rule: &to_proc::StructureRuleTestData) -> bool {
        type Rule = to_proc::StructureRuleTestData;
        match rule {
            Rule::AlwaysTrue | Rule::BlockMatch { .. } | Rule::TagMatch { .. } | Rule::HeightMatch { .. } => true,
            Rule::Not { rule } => known(rule),
            Rule::AllOf { rules } | Rule::AnyOf { rules } => rules.iter().all(known),
            _ => false,
        }
    }
    if !(0..=64).contains(&made.size) {
        cx.wrong(format_args!("an ore's size of {} isn't 0 to 64", made.size));
    }
    if !made.targets.iter().all(|t| known(&t.target)) {
        cx.wrong("in an ore's `target`, SteelMC only knows `always_true`, `block_match`, `tag_match`, `height_match`, `not`, `all_of` and `any_of`");
    }
}

fn pick_one(made: &to::SimpleRandomSelectorConfiguration, cx: &mut Cx<'_>) {
    some(cx, "features", made.features.len());
}

fn pick_weighted(made: &to::WeightedRandomFeatureConfiguration, cx: &mut Cx<'_>) {
    weights(cx, "features", made.features.iter().map(|f| i64::from(f.weight)));
}

fn spring(made: &to::SpringConfiguration, cx: &mut Cx<'_>) {
    if made.rock_count < 0 || made.hole_count < 0 {
        cx.wrong("a spring's `rock_count` and `hole_count` can't be below 0");
    }
}

fn on_leaves(made: &to::AttachedToLeavesDecorator, cx: &mut Cx<'_>) {
    some(cx, "directions", made.directions.len());
}

fn on_logs(made: &to::AttachedToLogsDecorator, cx: &mut Cx<'_>) {
    some(cx, "directions", made.directions.len());
}

fn is_template(name: &Identifier, cx: &mut Cx<'_>) {
    if !cx.look.template(name) {
        cx.wrong(format_args!("there's no structure file \"{name}\""));
    }
}

fn template(made: &to::TemplateFeatureConfiguration, cx: &mut Cx<'_>) {
    weights(cx, "templates", made.templates.iter().map(|t| i64::from(t.weight)));
    for entry in &made.templates {
        is_template(&entry.data.id, cx);
        some(cx, "rotations", entry.data.rotations.len());
    }
}

fn fossil(made: &to::FossilConfiguration, cx: &mut Cx<'_>) {
    some(cx, "fossil_structures", made.fossil_structures.len());
    if made.fossil_structures.len() != made.overlay_structures.len() {
        cx.wrong("a fossil needs as many `overlay_structures` as `fossil_structures`");
    }
    for name in made.fossil_structures.iter().chain(&made.overlay_structures) {
        is_template(name, cx);
    }
    for name in [&made.fossil_processors, &made.overlay_processors] {
        if !cx.look.processors(name) {
            cx.wrong(format_args!("there's no processor list \"{name}\" (worldgen/processor_list)"));
        }
    }
}

macro_rules! structs {
    ($from:ident => $to:ident; $($name:ident { $($field:ident),* $(,)? } $(=> $check:ident)?)*) => { $(
        impl Make<$to::$name> for $from::$name {
            fn make(self, cx: &mut Cx<'_>) -> $to::$name {
                let Self { $($field),* } = self;
                let made = $to::$name { $($field: $field.make(cx)),* };
                $($check(&made, cx);)?
                made
            }
        }
    )* };
}

macro_rules! enums {
    ($from:ident => $to:ident; $($name:ident {
        $($variant:ident $(($it:ident))? $({ $($field:ident),* $(,)? })?),* $(,)?
    })*) => { $(
        impl Make<$to::$name> for $from::$name {
            #[allow(unused_variables)]
            fn make(self, cx: &mut Cx<'_>) -> $to::$name {
                match self {
                    $(Self::$variant $(($it))? $({ $($field),* })? => {
                        $to::$name::$variant $(($it.make(cx)))? $({ $($field: $field.make(cx)),* })?
                    })*
                }
            }
        }
    )* };
}

structs! { from => to;
    PlacedFeatureData { feature, placement } => placement_rules
    WeightedBlockState { data, weight }
    RuleBasedStateProviderRule { if_true, then }
    FeatureNoiseParameters { base_amplitude, base_octave, octave_count, normalize, amplitude_modifiers }
    NoiseProvider { noise, scale, seed, states }
    NoiseThresholdProvider { noise, scale, seed, threshold, high_chance, default_state, low_states, high_states }
    DualNoiseProvider { noise, scale, seed, slow_noise, slow_scale, states, variety }
    BambooConfiguration { probability }
    BasaltColumnsConfiguration { height, reach }
    BlockBlobConfiguration { state, can_place_on }
    BlockColumnConfiguration { direction, allowed_placement, layers, prioritize_tip }
    BlockColumnLayer { height, provider }
    BlockPileConfiguration { state_provider }
    DeltaFeatureConfiguration { contents, rim, size, rim_size }
    DiskConfiguration { state_provider, target, radius, half_height }
    ProjectedRandomPatchySquareConfiguration { block, project_through, size, max_projection_height }
    RandomNeighborSpreadConfiguration { block, accepted_neighbors, can_replace, attempts, xz_offset, y_offset }
    SingleBlockPillarConfiguration { block, can_replace, direction, chance_to_continue, cap_feature }
    SteppedColumnClusterConfiguration {
        block, continue_through, can_replace, cannot_place_on, cluster_reach, column_count, column_reach, height,
    }
    DripstoneClusterConfiguration {
        floor_to_ceiling_search_range, height, radius, max_stalagmite_stalactite_height_diff, height_deviation,
        dripstone_block_layer_thickness, density, wetness, chance_of_dripstone_column_at_max_distance_from_center,
        max_distance_from_center_affecting_height_bias, max_distance_from_edge_affecting_chance_of_dripstone_column,
    }
    SpeleothemClusterConfiguration {
        base_block, pointed_block, replaceable_blocks, floor_to_ceiling_search_range, height, radius,
        max_stalagmite_stalactite_height_diff, height_deviation, speleothem_block_layer_thickness, density, wetness,
        chance_of_speleothem_at_max_distance_from_center, max_distance_from_edge_affecting_chance_of_speleothem,
        max_distance_from_center_affecting_height_bias,
    }
    SpeleothemConfiguration {
        base_block, pointed_block, replaceable_blocks, chance_of_taller_generation, chance_of_directional_spread,
        chance_of_spread_radius2, chance_of_spread_radius3,
    }
    EndGatewayConfiguration { exit, exact }
    EndSpikeConfiguration { spikes, crystal_invulnerable, crystal_beam_target }
    EndSpike { center_x, center_z, radius, height, guarded }
    FallenTreeConfiguration { trunk_provider, log_length, stump_decorators, log_decorators }
    FossilConfiguration {
        fossil_structures, overlay_structures, fossil_processors, overlay_processors, max_empty_corners_allowed,
    } => fossil
    GeodeConfiguration {
        blocks, layers, crack, use_potential_placements_chance, use_alternate_layer0_chance,
        placements_require_layer0_alternate, outer_wall_distance, distribution_points, point_offset, min_gen_offset,
        max_gen_offset, invalid_blocks_threshold, noise_multiplier,
    }
    GeodeBlockSettings {
        filling_provider, inner_layer_provider, alternate_inner_layer_provider, middle_layer_provider,
        outer_layer_provider, inner_placements, cannot_replace, invalid_blocks,
    }
    GeodeLayerSettings { filling, inner_layer, middle_layer, outer_layer }
    GeodeCrackSettings { generate_crack_chance, base_crack_size, crack_point_offset }
    HugeMushroomConfiguration { cap_provider, stem_provider, foliage_radius, can_place_on }
    HugeFungusConfiguration { valid_base_block, stem_state, hat_state, decor_state, replaceable_blocks, planted }
    LakeConfiguration { fluid, barrier, can_place_feature, can_replace_with_air_or_fluid, can_replace_with_barrier }
    LargeDripstoneConfiguration {
        replaceable_blocks, floor_to_ceiling_search_range, column_radius, height_scale,
        max_column_radius_to_cave_height_ratio, stalactite_bluntness, stalagmite_bluntness, wind_speed,
        min_radius_for_wind, min_bluntness_for_wind,
    }
    MultifaceGrowthConfiguration {
        block, search_range, can_place_on_floor, can_place_on_ceiling, can_place_on_wall, chance_of_spreading,
        can_be_placed_on,
    }
    NetherForestVegetationConfiguration { state_provider, spread_width, spread_height }
    NetherrackReplaceBlobsConfiguration { target, state, radius }
    OreConfiguration { targets, size, discard_chance_on_air_exposure } => ore
    OreTarget { target, state }
    PointedDripstoneConfiguration {
        chance_of_taller_dripstone, chance_of_directional_spread, chance_of_spread_radius2, chance_of_spread_radius3,
    }
    RandomBooleanSelectorConfiguration { feature_true, feature_false }
    RandomSelectorConfiguration { features, default }
    WeightedPlacedFeature { chance, feature }
    WeightedRandomFeatureConfiguration { features } => pick_weighted
    WeightedRandomPlacedFeature { data, weight }
    SimpleRandomSelectorConfiguration { features } => pick_one
    CompositeFeatureConfiguration { features }
    RootSystemConfiguration {
        feature, required_vertical_space_for_tree, level_test_distance, max_level_deviation, root_radius,
        root_placement_attempts, root_column_max_height, hanging_root_radius, hanging_roots_vertical_span,
        hanging_root_placement_attempts, allowed_vertical_water_for_tree, root_state_provider,
        hanging_root_state_provider, root_replaceable, allowed_tree_position,
    }
    SculkPatchConfiguration { charge_count, amount_per_charge, spread_attempts, growth_rounds, spread_rounds }
    SeaPickleConfiguration { count }
    SeagrassConfiguration { probability }
    SimpleBlockConfiguration { to_place, schedule_tick }
    SpikeConfiguration { state, can_place_on, can_replace }
    SpringConfiguration { state, requires_block_below, rock_count, hole_count, valid_blocks } => spring
    TemplateFeatureConfiguration { templates, processors } => template
    WeightedTemplateEntry { data, weight }
    TemplateEntry { id, rotations }
    TreeConfiguration {
        trunk_provider, below_trunk_provider, foliage_provider, trunk_placer, foliage_placer, minimum_size,
        decorators, root_placer, ignore_vines,
    }
    PoplarTrunkPlacer { base_height, height_rand_a, height_rand_b, trunk_height_above_branches, branch_amount }
    TrunkPlacerBase { base_height, height_rand_a, height_rand_b }
    BendingTrunkPlacer { base_height, height_rand_a, height_rand_b, min_height_for_leaves, bend_length }
    UpwardsBranchingTrunkPlacer {
        base_height, height_rand_a, height_rand_b, extra_branch_steps, extra_branch_length,
        place_branch_per_log_probability, can_grow_through,
    }
    CherryTrunkPlacer {
        base_height, height_rand_a, height_rand_b, branch_count, branch_horizontal_length,
        branch_start_offset_from_top, branch_end_offset_from_top,
    }
    PoplarFoliagePlacer { radius, offset, height, side_hole_chance }
    FoliagePlacerBase { radius, offset }
    BlobFoliagePlacer { radius, offset, height }
    SpruceFoliagePlacer { radius, offset, trunk_height }
    PineFoliagePlacer { radius, offset, height }
    MegaPineFoliagePlacer { radius, offset, crown_height }
    RandomSpreadFoliagePlacer { radius, offset, foliage_height, leaf_placement_attempts }
    CherryFoliagePlacer {
        radius, offset, height, wide_bottom_layer_hole_chance, corner_hole_chance, hanging_leaves_chance,
        hanging_leaves_extension_chance,
    }
    TwoLayersFeatureSize { limit, lower_size, upper_size, min_clipped_height }
    ThreeLayersFeatureSize { limit, lower_size, middle_size, upper_limit, upper_size, min_clipped_height }
    MangroveRootPlacer { trunk_offset_y, root_provider, above_root_placement, mangrove_root_placement }
    AboveRootPlacement { above_root_provider, above_root_placement_chance }
    MangroveRootPlacement {
        can_grow_through, muddy_roots_in, muddy_roots_provider, max_root_width, max_root_length, random_skew_chance,
    }
    AttachedToLeavesDecorator {
        probability, exclusion_radius_xz, exclusion_radius_y, required_empty_blocks, block_provider, directions,
    } => on_leaves
    AttachedToLogsDecorator { probability, block_provider, directions } => on_logs
    PlaceOnGroundDecorator { block_state_provider, tries, radius, height }
    TwistingVinesConfiguration { spread_width, spread_height, max_height }
    UnderwaterMagmaConfiguration {
        floor_search_range, placement_radius_around_floor, placement_probability_per_valid_position,
    }
    VegetationPatchConfiguration {
        replaceable, ground_state, vegetation_feature, surface, depth, extra_bottom_block_chance, vertical_range,
        vegetation_chance, xz_radius, extra_edge_column_chance,
    }
}

enums! { from => to;
    ConfiguredFeatureKind {
        Bamboo(it), BasaltColumns(it), BasaltPillar, BlockBlob(it), BlockColumn(it), BlockPile(it), BlueIce,
        BonusChest, ChorusPlant, CoralClaw { feature }, CoralMushroom, CoralTree { feature }, DeltaFeature(it),
        DesertWell, Disk(it), DripstoneCluster(it), EndGateway(it), EndIsland, EndPlatform, EndPodium { active },
        EndSpike(it), FallenTree(it), Fossil(it), FreezeTopLayer, Geode(it), GlowstoneBlob, HugeBrownMushroom(it),
        HugeFungus(it), HugeRedMushroom(it), Iceberg(it), Kelp, Lake(it), LargeDripstone(it), MonsterRoom, NoOp,
        MultifaceGrowth(it), NetherForestVegetation(it), NetherrackReplaceBlobs(it), Overlay { features }, Ore(it),
        ProjectedRandomPatchySquare(it), PointedDripstone(it), RandomNeighborSpread(it), RandomBooleanSelector(it),
        RandomSelector(it), RootSystem(it), ScatteredOre(it), SculkPatch(it), SeaPickle(it), Seagrass(it),
        Sequence(it), SimpleBlock(it), SingleBlockPillar(it), SteppedColumnCluster(it), SimpleRandomSelector(it),
        Speleothem(it), SpeleothemCluster(it), Spike(it), SpringFeature(it), Template(it), Tree(it),
        TwistingVines(it), UnderwaterMagma(it), VegetationPatch(it), Vines, VoidStartPlatform,
        WaterloggedVegetationPatch(it), WeightedRandomSelector(it), WeepingVines,
    }
    BlockPredicate {
        True, AllOf { predicates }, AnyOf { predicates }, Not { predicate }, MatchingBlockTag { tag, offset },
        MatchingBlocks { blocks, offset }, MatchingFluids { fluids, offset }, Solid { offset },
        WouldSurvive { state, offset }, Replaceable { offset }, HasSturdyFace { direction, offset },
        InsideWorldBounds { offset }, HeightRange { min_inclusive, max_inclusive },
        VolumeMatch { min, max, matches },
    }
    PlacementModifier {
        Biome, BlockPredicateFilter { predicate }, Count { count }, CountOnEveryLayer { count },
        EnvironmentScan { direction_of_search, target_condition, allowed_search_condition, max_steps },
        FixedPlacement { positions }, HeightRange { height }, Heightmap { heightmap }, InSquare, Offset { x, y, z },
        RandomlySelected { placements }, RandomChance { chance },
        Cuboid { xz_size, y_size, include_edges, include_interior },
        NoiseBasedCount { noise_to_count_ratio, noise_factor, noise_offset },
        NoiseThresholdCount { noise_level, below_noise, above_noise }, RandomOffset { xz_spread, y_spread },
        RarityFilter { chance }, SurfaceRelativeThresholdFilter { heightmap, min_inclusive, max_inclusive },
        SurfaceWaterDepthFilter { max_water_depth },
    }
    FeatureHeightmap {
        WorldSurface, MotionBlocking, MotionBlockingNoLeaves, OceanFloor, WorldSurfaceWg, OceanFloorWg,
    }
    TrunkPlacer {
        Straight(it), Giant(it), Fancy(it), Forking(it), DarkOak(it), MegaJungle(it), Bending(it),
        UpwardsBranching(it), Cherry(it), Poplar(it),
    }
    FoliagePlacer {
        Blob(it), Spruce(it), Pine(it), Acacia(it), Bush(it), Fancy(it), Jungle(it), MegaPine(it), DarkOak(it),
        RandomSpread(it), Cherry(it), Poplar(it),
    }
    FeatureSize { TwoLayers(it), ThreeLayers(it) }
    RootPlacer { Mangrove(it) }
    TreeDecorator {
        AlterGround { provider }, Beehive { probability }, Cocoa { probability }, CreakingHeart { probability },
        LeaveVine { probability }, TrunkVine, AttachedToLeaves(it), AttachedToLogs(it), PlaceOnGround(it),
        PaleMoss { leaves_probability, trunk_probability, ground_probability }, ShelfMushroom { probability },
    }
    VerticalSurface { Floor, Ceiling }
}

structs! { from_proc => to_proc;
    StructureProcessorListData { processors }
    ProcessorRuleData { input_predicate, location_predicate, position_predicate, output_state, block_entity_modifier }
}

enums! { from_proc => to_proc;
    StructureProcessorKind {
        BlockRot { rottable_blocks, integrity }, ProtectedBlocks { cannot_replace }, Rule { rules },
        BlockAge { mossiness }, LavaSubmergedBlock, BlackstoneReplace, Capped { delegate, limit },
    }
    PosRuleTestData { AlwaysTrue, AxisAlignedLinearPos { axis, min_chance, max_chance, min_dist, max_dist } }
    StructureProcessorAxis { X, Y, Z }
    RuleBlockEntityModifierData { Passthrough, AppendLoot { loot_table } }
}

#[cfg(test)]
mod tests {
    use steel_registry::REGISTRY;

    use super::super::loot::tests::vanilla;
    use super::*;

    struct Vanilla;

    impl Look for Vanilla {
        fn feature(&mut self, key: &Identifier) -> Result<to::ConfiguredFeatureEntryRef, Miss> {
            REGISTRY.configured_features.by_key(key).ok_or(Miss::None)
        }
        fn placed(&mut self, key: &Identifier) -> Result<to::PlacedFeatureEntryRef, Miss> {
            REGISTRY.placed_features.by_key(key).ok_or(Miss::None)
        }
        fn processors(&mut self, key: &Identifier) -> bool {
            REGISTRY.structure_processors.by_key(key).is_some()
        }
        fn template(&mut self, key: &Identifier) -> bool {
            steel_registry::vanilla_template_pools::vanilla_template_nbt_bytes(key).is_some()
        }
    }

    fn cx<R>(f: impl FnOnce(&mut Cx<'_>) -> R) -> (R, Vec<String>) {
        let mut look = Vanilla;
        let mut cx = Cx::new(&REGISTRY, &mut look);
        let made = f(&mut cx);
        (made, cx.mistakes)
    }

    /// Every vanilla file, read our way, is what SteelMC's build made of it.
    #[test]
    fn vanillas_files_read_as_steelmc_compiled_them() {
        crate::bootstrap::init_globals();
        let (mut features, mut placed, mut lists) = (0, 0, 0);
        for (key, json) in vanilla("worldgen/feature") {
            assert_eq!(wrong_part(&json), None, "{key}");
            let read: from::ConfiguredFeatureKind = serde_json::from_value(json).unwrap_or_else(|e| panic!("{key}: {e}"));
            let (made, mistakes): (to::ConfiguredFeatureKind, _) = cx(|cx| read.make(cx));
            assert!(mistakes.is_empty(), "{key}: {mistakes:?}");
            assert_eq!(format!("{made:?}"), format!("{:?}", REGISTRY.configured_features.by_key(&key).unwrap().kind), "{key}");
            features += 1;
        }
        for (key, json) in vanilla("worldgen/placed_feature") {
            assert_eq!(wrong_part(&json), None, "{key}");
            let read: from::PlacedFeatureData = serde_json::from_value(json).unwrap_or_else(|e| panic!("{key}: {e}"));
            let (made, mistakes): (to::PlacedFeatureData, _) = cx(|cx| read.make(cx));
            assert!(mistakes.is_empty(), "{key}: {mistakes:?}");
            assert_eq!(format!("{made:?}"), format!("{:?}", REGISTRY.placed_features.by_key(&key).unwrap().data), "{key}");
            placed += 1;
        }
        for (key, json) in vanilla("worldgen/processor_list") {
            let read: from_proc::StructureProcessorListData = serde_json::from_value(json).unwrap_or_else(|e| panic!("{key}: {e}"));
            let (made, mistakes): (to_proc::StructureProcessorListData, _) = cx(|cx| read.make(cx));
            assert!(mistakes.is_empty(), "{key}: {mistakes:?}");
            assert_eq!(format!("{made:?}"), format!("{:?}", REGISTRY.structure_processors.by_key(&key).unwrap().data), "{key}");
            lists += 1;
        }
        assert!(features > 150 && placed > 250 && lists > 35, "{features} {placed} {lists}");
    }
}
