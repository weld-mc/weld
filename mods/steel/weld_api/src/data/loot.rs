//! Loot tables from mods' data files (api.md 9a-3): vanilla 26.3's format, read into a small tree and run by an
//! interpreter that mirrors SteelMC's loot compiler (`steel-core/build/loot_tables`) step for step, so a table
//! read from a file draws the same random numbers and drops the same items as SteelMC's compiled one. Checked
//! against vanilla's block tables.
//!
//! What SteelMC itself only fails on when it runs, Weld does itself (step 9f-5): `copy_components` with any list,
//! `copy_state`, and `location_check` for blocks. `dynamic` (a decorated pot's sherds) is refused when the file is
//! read: SteelMC keeps no sherds. A `Loot` reaches a table through
//! `Rule::File(key)`; the tables live in `FileTables`, kept with what registration produced.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};
use steel_registry::blocks::BlockRef;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::item_stack::ItemStack;
use steel_registry::items::ItemRef;
use steel_registry::{REGISTRY, Registry, RegistryEntry as _, RegistryExt as _, TaggedRegistryExt as _};
use steel_utils::random::Random as _;
use steel_utils::{BlockPos, BlockStateId, Identifier};

use crate::loot::{LOOT_TABLES, LootContext, LootContextEntity, LootOutput, LootResult};

// ---- The tree ----

/// A loot table read from a file.
#[derive(Debug)]
pub struct Table {
    pools: Vec<Pool>,
    modifier: Option<Modifier>,
}

#[derive(Debug)]
struct Pool {
    rolls: IntP,
    bonus_rolls: Option<FloatP>,
    entries: Vec<Entry>,
    condition: Option<Cond>,
    modifier: Option<Modifier>,
}

#[derive(Debug)]
struct Entry {
    kind: EntryKind,
    condition: Option<Cond>,
    modifier: Option<Modifier>,
}

#[derive(Debug)]
enum EntryKind {
    Single { weight: i32, quality: i32, what: What },
    /// A tag with `expand`: one candidate per item.
    Expand { weight: i32, quality: i32, tag: Identifier },
    Alternatives(Vec<Entry>),
    Sequence(Vec<Entry>),
    Group(Vec<Entry>),
}

/// What a chosen single entry emits.
#[derive(Debug)]
enum What {
    Item(ItemRef),
    Empty,
    /// Every item of the tag.
    Tag(Identifier),
    /// Another table: a file's (if one has the key) or vanilla's.
    Table(Identifier),
    Inline(Box<Table>),
}

#[derive(Debug)]
enum Cond {
    SurvivesExplosion,
    KilledByPlayer,
    MatchBlock { block: BlockRef, state: Vec<(String, String)> },
    MatchTool(ItemPred),
    RandomChance(FloatP),
    TableBonus { enchantment: Identifier, chances: Vec<f32> },
    ChanceWithEnchantedBonus { enchantment: Identifier, unenchanted: f32, enchanted: Level },
    Not(Box<Cond>),
    Any(Vec<Cond>),
    All(Vec<Cond>),
    Entity { target: LootContextEntity, predicate: EntityPred },
    /// `location_check`: the block at this offset from the broken one.
    BlockAt { offset: (i32, i32, i32), blocks: Option<Blocks>, state: Vec<(String, String)> },
}

#[derive(Debug)]
enum Blocks {
    Some(Vec<BlockRef>),
    Tag(Identifier),
}

#[derive(Debug)]
enum Level {
    Constant(f32),
    Linear { base: f32, per_level_above_first: f32 },
}

#[derive(Debug, Default)]
struct ItemPred {
    item: Option<ItemOrTag>,
    count: (Option<i32>, Option<i32>),
    /// `(enchantment or tag, is a tag, min, max)`.
    enchantments: Vec<(Identifier, bool, i32, i32)>,
    /// Components the item must have.
    presence: Vec<Identifier>,
}

#[derive(Debug)]
enum ItemOrTag {
    Item(ItemRef),
    Tag(Identifier),
}

#[derive(Debug, Default)]
struct EntityPred {
    entity_type: Option<(Identifier, bool)>,
    flags: Vec<(Flag, bool)>,
}

#[derive(Debug, Clone, Copy)]
enum Flag {
    OnFire,
    Sneaking,
    Sprinting,
    Swimming,
    Baby,
}

#[derive(Debug)]
enum Modifier {
    Sequence(Vec<Modifier>),
    Function(Box<Function>, Option<Cond>),
}

#[derive(Debug)]
enum Function {
    /// `set_components`: these on top of the item's own.
    SetComponents(steel_registry::data_components::DataComponentPatch),
    SetCount { count: IntP, add: bool },
    ExplosionDecay,
    Discard,
    OreBonus(Identifier),
    UniformBonus(Identifier, i32),
    BinomialBonus(Identifier, i32, f32),
    EnchantedCountIncrease { enchantment: Identifier, count: FloatP, limit: i32 },
    LimitCount { min: Option<IntP>, max: Option<IntP> },
    FurnaceSmelt(bool),
    Filtered { filter: ItemPred, on_pass: Option<Modifier>, on_fail: Option<Modifier> },
    /// `copy_components` of the block entity's custom name (the only form SteelMC runs).
    CopyName,
    /// `copy_components` of the block entity: these (every one without a list), but not those.
    CopyComponents { include: Option<Vec<Identifier>>, exclude: Vec<Identifier> },
    /// `copy_state`: these properties of the broken block, onto its item.
    CopyState { block: BlockRef, properties: Vec<String> },
    /// `copy_components` with nothing to copy.
    Nothing,
    Sequence(Modifier),
}

#[derive(Debug)]
enum IntP {
    Constant(i32),
    Uniform(Box<IntP>, Box<IntP>),
    Binomial(Box<IntP>, Box<FloatP>),
}

#[derive(Debug)]
enum FloatP {
    Constant(f32),
    Uniform(Box<FloatP>, Box<FloatP>),
}

/// The loot tables read from files, by key (`example_gems:blocks/ruby_ore`), and which block each override
/// replaces the table of (so `Loot::like` and copies follow it).
#[derive(Debug, Default)]
pub struct FileTables {
    pub(crate) tables: HashMap<Identifier, Table>,
    pub(crate) overrides: HashMap<usize, Identifier>,
    /// Every offset the tables' `location_check`s look at.
    offsets: Vec<(i32, i32, i32)>,
}

/// A block a player is breaking, and what stood at the offsets the tables look at.
type Around = (BlockPos, Vec<((i32, i32, i32), BlockStateId)>);

thread_local! {
    /// Taken just before a player breaks a block: by the time its drops are asked for, it's gone, and so is the
    /// other half of a tall plant (vanilla drops a tall plant's loot before it breaks; SteelMC doesn't).
    static BEFORE: RefCell<Option<Around>> = const { RefCell::new(None) };
    /// The same, while the drops of that block are worked out.
    static AROUND: RefCell<Option<Around>> = const { RefCell::new(None) };
}

/// Runs `f`, a player-mined block's drops, with what stood around the block before it broke.
pub(crate) fn with_surroundings<R>(player_mined: bool, f: impl FnOnce() -> R) -> R {
    struct Clear;
    impl Drop for Clear {
        fn drop(&mut self) {
            AROUND.set(None);
        }
    }
    let _clear = Clear;
    AROUND.set(if player_mined { BEFORE.take() } else { None });
    f()
}

fn state_at(ctx: &LootContext<'_>, offset: (i32, i32, i32)) -> Option<BlockStateId> {
    let at = ctx.origin.map(|o| BlockPos::containing(o.x, o.y, o.z))?;
    let before = AROUND.with_borrow(|a| a.as_ref().filter(|(pos, _)| *pos == at).and_then(|(_, list)| list.iter().find(|(o, _)| *o == offset).map(|(_, s)| *s)));
    before.or_else(|| ctx.world.map(|w| w.get_block_state(at.offset(offset.0, offset.1, offset.2))))
}

// ---- Running a table: SteelMC's generated code, interpreted ----

impl FileTables {
    /// A player is about to break the block at `pos`: remembers what the tables may look at.
    pub(crate) fn before_break(&self, world: &crate::world::World, pos: BlockPos) {
        if !self.offsets.is_empty() {
            BEFORE.set(Some((pos, self.offsets.iter().map(|&o| (o, world.get_block_state(pos.offset(o.0, o.1, o.2)))).collect())));
        }
    }

    /// No file tables (tests, and before registration).
    pub(crate) fn none() -> &'static Self {
        static NONE: std::sync::LazyLock<FileTables> = std::sync::LazyLock::new(FileTables::default);
        &NONE
    }

    /// The drops of the file table `key`, split into stacks as `LootTable::get_random_items` does.
    pub(crate) fn items(&self, key: &Identifier, ctx: &mut LootContext<'_>) -> LootResult<Vec<ItemStack>> {
        let mut items = Vec::new();
        let mut visited = Vec::new();
        self.emit(key, ctx, &mut visited, &mut |_, mut item| {
            let max = item.max_stack_size();
            if item.count() < max {
                items.push(item);
            } else {
                while item.count() > 0 {
                    items.push(item.split(max));
                }
            }
            Ok(())
        })?;
        Ok(items)
    }

    fn emit<'t>(&'t self, key: &'t Identifier, ctx: &mut LootContext<'_>, visited: &mut Vec<&'t Identifier>, out: &mut LootOutput<'_>) -> LootResult<()> {
        match self.tables.get(key) {
            Some(table) => {
                if visited.contains(&key) {
                    log::warn!("Detected infinite loop in loot table {key}");
                    return Ok(());
                }
                visited.push(key);
                let result = self.table(table, ctx, visited, out);
                visited.pop();
                result
            }
            None => match LOOT_TABLES.by_key(key) {
                Some(table) => table.emit_raw(ctx, out),
                None => Err(crate::loot::LootError::MissingTable(key.clone())),
            },
        }
    }

    fn table<'t>(&'t self, table: &'t Table, ctx: &mut LootContext<'_>, visited: &mut Vec<&'t Identifier>, out: &mut LootOutput<'_>) -> LootResult<()> {
        with(ctx, out, table.modifier.as_ref(), |ctx, out| {
            for pool in &table.pools {
                self.pool(pool, ctx, visited, out)?;
            }
            Ok(())
        })
    }

    fn pool<'t>(&'t self, pool: &'t Pool, ctx: &mut LootContext<'_>, visited: &mut Vec<&'t Identifier>, out: &mut LootOutput<'_>) -> LootResult<()> {
        if let Some(c) = &pool.condition
            && !c.holds(ctx)
        {
            return Ok(());
        }
        with(ctx, out, pool.modifier.as_ref(), |ctx, out| {
            let rolls = pool.rolls.get(ctx);
            let bonus = pool.bonus_rolls.as_ref().map_or(0.0, |b| b.get(ctx));
            let rolls = rolls.wrapping_add((bonus * ctx.luck).floor() as i32);
            for _ in 0..rolls {
                let mut candidates = Vec::new();
                for entry in &pool.entries {
                    entry.expand(ctx, &mut candidates)?;
                }
                self.select(&candidates, ctx, visited, out)?;
            }
            Ok(())
        })
    }

    /// `LootCandidate::select`: a single positive entry draws no random number.
    fn select<'t>(&'t self, candidates: &[Candidate<'t>], ctx: &mut LootContext<'_>, visited: &mut Vec<&'t Identifier>, out: &mut LootOutput<'_>) -> LootResult<()> {
        let mut positive = candidates.iter().filter(|c| c.weight > 0);
        let Some(first) = positive.next() else { return Ok(()) };
        let Some(second) = positive.next() else { return self.create(first, ctx, visited, out) };
        let total = positive.fold(first.weight.wrapping_add(second.weight), |sum, c| sum.wrapping_add(c.weight));
        if total == 0 {
            return Ok(());
        }
        let mut choice = ctx.rng.next_i32_bounded(total);
        for c in candidates.iter().filter(|c| c.weight > 0) {
            choice -= c.weight;
            if choice < 0 {
                return self.create(c, ctx, visited, out);
            }
        }
        Ok(())
    }

    fn create<'t>(&'t self, c: &Candidate<'t>, ctx: &mut LootContext<'_>, visited: &mut Vec<&'t Identifier>, out: &mut LootOutput<'_>) -> LootResult<()> {
        let out = &mut |ctx: &mut LootContext<'_>, mut item: ItemStack| {
            for m in &c.modifiers {
                m.apply(ctx, &mut item)?;
            }
            out(ctx, item)
        };
        match c.what {
            What::Item(item) => out(ctx, ItemStack::new(item)),
            What::Empty => Ok(()),
            What::Tag(tag) => {
                let Some(items) = REGISTRY.items.get_tag(tag) else {
                    return ctx.unsupported("minecraft:tag entry: the item tag is not registered");
                };
                for item in items {
                    out(ctx, ItemStack::new(item))?;
                }
                Ok(())
            }
            What::Table(key) => self.emit(key, ctx, visited, out),
            What::Inline(table) => self.table(table, ctx, visited, out),
        }
    }
}

/// `with_modifier`: the modifier on every stack the inner part emits.
fn with(ctx: &mut LootContext<'_>, out: &mut LootOutput<'_>, modifier: Option<&Modifier>, inner: impl FnOnce(&mut LootContext<'_>, &mut LootOutput<'_>) -> LootResult<()>) -> LootResult<()> {
    match modifier {
        None => inner(ctx, out),
        Some(m) => inner(ctx, &mut |ctx, mut item| {
            m.apply(ctx, &mut item)?;
            out(ctx, item)
        }),
    }
}

/// One expanded weighted entry (`LootCandidate`), with the modifiers of the entries around it, innermost first.
struct Candidate<'t> {
    weight: i32,
    what: &'t What,
    modifiers: Vec<&'t Modifier>,
}

impl Entry {
    /// Expands into candidates. The result is what an `alternatives` or `sequence` around it sees.
    fn expand<'t>(&'t self, ctx: &mut LootContext<'_>, out: &mut Vec<Candidate<'t>>) -> LootResult<bool> {
        if let Some(c) = &self.condition
            && !c.holds(ctx)
        {
            return Ok(false);
        }
        let start = out.len();
        let result = match &self.kind {
            EntryKind::Single { weight, quality, what } => {
                out.push(Candidate { weight: luck_weight(*weight, *quality, ctx.luck), what, modifiers: Vec::new() });
                true
            }
            EntryKind::Expand { weight, quality, tag } => {
                let Some(items) = REGISTRY.items.get_tag(tag) else {
                    return ctx.unsupported("minecraft:tag entry: the item tag is not registered");
                };
                for item in items {
                    // Each tag item is its own candidate; leaked once per item, like the tag itself (static).
                    out.push(Candidate { weight: luck_weight(*weight, *quality, ctx.luck), what: leaked_item(item), modifiers: Vec::new() });
                }
                true
            }
            EntryKind::Alternatives(children) => {
                let mut any = false;
                for child in children {
                    if child.expand(ctx, out)? {
                        any = true;
                        break;
                    }
                }
                any
            }
            EntryKind::Sequence(children) => {
                let mut all = true;
                for child in children {
                    if !child.expand(ctx, out)? {
                        all = false;
                        break;
                    }
                }
                all
            }
            // One child is that child (its result counts); more are statements, so the group is true.
            EntryKind::Group(children) => match children.as_slice() {
                [only] => only.expand(ctx, out)?,
                _ => {
                    for child in children {
                        child.expand(ctx, out)?;
                    }
                    true
                }
            },
        };
        if let Some(m) = &self.modifier {
            for c in &mut out[start..] {
                c.modifiers.push(m);
            }
        }
        Ok(result)
    }
}

/// An `ItemStack`-making `What` for one item of an expanded tag, kept for the server's life (a tag's items
/// are fixed once the registry is frozen, so there are only ever as many as items in tags).
fn leaked_item(item: ItemRef) -> &'static What {
    static ITEMS: std::sync::OnceLock<std::sync::Mutex<HashMap<usize, &'static What>>> = std::sync::OnceLock::new();
    let mut map = ITEMS.get_or_init(Default::default).lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    *map.entry(std::ptr::from_ref(item).addr()).or_insert_with(|| Box::leak(Box::new(What::Item(item))))
}

/// Vanilla's luck-adjusted weight.
fn luck_weight(weight: i32, quality: i32, luck: f32) -> i32 {
    (weight as f32 + quality as f32 * luck).floor().max(0.0) as i32
}

impl Cond {
    fn holds(&self, ctx: &mut LootContext<'_>) -> bool {
        match self {
            Self::SurvivesExplosion => ctx.explosion_radius.is_none_or(|r| ctx.rng.next_f32() <= 1.0 / r),
            Self::KilledByPlayer => ctx.killed_by_player,
            Self::MatchBlock { block, state } => ctx.block_state.is_some_and(|s| {
                s.get_block().key == block.key && state.iter().all(|(k, v)| s.get_property_str(k).is_some_and(|x| x == v))
            }),
            Self::BlockAt { offset, blocks, state } => state_at(ctx, *offset).is_some_and(|s| {
                let block = s.get_block();
                (match blocks {
                    None => true,
                    Some(Blocks::Some(list)) => list.iter().any(|b| b.key == block.key),
                    Some(Blocks::Tag(tag)) => REGISTRY.blocks.is_in_tag(block, tag),
                }) && state.iter().all(|(k, v)| s.get_property_str(k).is_some_and(|x| x == v))
            }),
            Self::MatchTool(p) => ctx.tool.is_some_and(|item| p.matches(item)),
            Self::RandomChance(p) => {
                let p = p.get(ctx);
                ctx.rng.next_f32() < p
            }
            Self::TableBonus { enchantment, chances } => {
                let level = ctx.get_enchantment_level_by_id(enchantment).max(0) as usize;
                ctx.rng.next_f32() < chances[level.min(chances.len() - 1)]
            }
            Self::ChanceWithEnchantedBonus { enchantment, unenchanted, enchanted } => {
                let level = ctx.attacker_enchantment_level(enchantment);
                let chance = if level > 0 {
                    match enchanted {
                        Level::Constant(c) => *c,
                        Level::Linear { base, per_level_above_first } => base + per_level_above_first * (level - 1) as f32,
                    }
                } else {
                    *unenchanted
                };
                ctx.rng.next_f32() < chance
            }
            Self::Not(c) => !c.holds(ctx),
            Self::Any(list) => list.iter().any(|c| c.holds(ctx)),
            Self::All(list) => list.iter().all(|c| c.holds(ctx)),
            Self::Entity { target, predicate } => ctx.get_entity(*target).is_some_and(|e| {
                predicate.entity_type.as_ref().is_none_or(|(id, tag)| match tag {
                    false => e.entity_type == Some(id),
                    true => e.entity_type.and_then(|k| REGISTRY.entity_types.by_key(k)).is_some_and(|k| REGISTRY.entity_types.is_in_tag(k, id)),
                }) && predicate.flags.iter().all(|(flag, want)| {
                    let f = &e.flags;
                    let has = match flag {
                        Flag::OnFire => f.is_on_fire,
                        Flag::Sneaking => f.is_sneaking,
                        Flag::Sprinting => f.is_sprinting,
                        Flag::Swimming => f.is_swimming,
                        Flag::Baby => f.is_baby,
                    };
                    has == *want
                })
            }),
        }
    }
}

impl ItemPred {
    fn matches(&self, item: &ItemStack) -> bool {
        let kind = || match &self.item {
            None => true,
            Some(ItemOrTag::Item(i)) => item.is(i),
            Some(ItemOrTag::Tag(t)) => REGISTRY.items.is_in_tag(item.item, t),
        };
        let count = || self.count.0.is_none_or(|m| item.count() >= m) && self.count.1.is_none_or(|m| item.count() <= m);
        let enchantments = || self.enchantments.iter().all(|(key, tag, min, max)| enchantment_matches(item, key, *tag, *min, *max));
        let presence = || self.presence.iter().all(|id| item.has_component(id));
        // Pure checks (no random numbers), so their order is SteelMC's only in spirit.
        kind() && count() && enchantments() && presence()
    }
}

/// SteelMC's `item_enchantment_matches`.
fn enchantment_matches(item: &ItemStack, key: &Identifier, tag: bool, min: i32, max: i32) -> bool {
    let level_ok = |level| level > 0 && (min..=max).contains(&level);
    if !tag {
        return level_ok(item.get_enchantment_level(key));
    }
    item.get_enchantments().is_some_and(|list| {
        list.iter().any(|(id, level)| level_ok(*level as i32) && REGISTRY.enchantments.by_key(id).is_some_and(|e| REGISTRY.enchantments.is_in_tag(e, key)))
    })
}

impl Modifier {
    fn apply(&self, ctx: &mut LootContext<'_>, item: &mut ItemStack) -> LootResult<()> {
        match self {
            Self::Sequence(list) => {
                for m in list {
                    m.apply(ctx, item)?;
                }
                Ok(())
            }
            Self::Function(f, condition) => {
                if condition.as_ref().is_none_or(|c| c.holds(ctx)) {
                    f.apply(ctx, item)?;
                }
                Ok(())
            }
        }
    }
}

impl Function {
    fn apply(&self, ctx: &mut LootContext<'_>, item: &mut ItemStack) -> LootResult<()> {
        match self {
            Self::SetCount { count, add } => {
                let n = count.get(ctx);
                item.set_count(if *add { item.count().wrapping_add(n) } else { n });
            }
            Self::ExplosionDecay => {
                if let Some(radius) = ctx.explosion_radius {
                    let mut kept = 0;
                    for _ in 0..item.count() {
                        if ctx.rng.next_f32() <= 1.0 / radius {
                            kept += 1;
                        }
                    }
                    item.set_count(kept);
                }
            }
            Self::Discard => *item = ItemStack::empty(),
            Self::OreBonus(e) | Self::UniformBonus(e, _) | Self::BinomialBonus(e, _, _) => {
                if ctx.tool.is_some() {
                    let level = ctx.get_enchantment_level_by_id(e);
                    match self {
                        Self::OreBonus(_) => {
                            if level > 0 {
                                let bonus = (ctx.rng.next_i32_bounded(level + 2) - 1).max(0);
                                item.set_count(item.count().wrapping_mul(bonus + 1));
                            }
                        }
                        Self::UniformBonus(_, m) => {
                            let bonus = ctx.rng.next_i32_bounded(m * level + 1);
                            item.set_count(item.count().wrapping_add(bonus));
                        }
                        Self::BinomialBonus(_, extra, p) => {
                            for _ in 0..level + extra {
                                if ctx.rng.next_f32() < *p {
                                    item.grow(1);
                                }
                            }
                        }
                        _ => unreachable!(),
                    }
                }
            }
            Self::EnchantedCountIncrease { enchantment, count, limit } => {
                let level = ctx.attacker_enchantment_level(enchantment);
                if level > 0 {
                    let c = count.get(ctx);
                    item.set_count(item.count().wrapping_add(steel_math::round_f32(level as f32 * c)));
                    if *limit > 0 {
                        item.set_count(item.count().min(*limit));
                    }
                }
            }
            Self::LimitCount { min, max } => {
                if let Some(min) = min {
                    let m = min.get(ctx);
                    item.set_count(item.count().max(m));
                }
                if let Some(max) = max {
                    let m = max.get(ctx);
                    item.set_count(item.count().min(m));
                }
            }
            Self::FurnaceSmelt(use_input_count) => smelt(item, *use_input_count),
            Self::Filtered { filter, on_pass, on_fail } => {
                let m = if filter.matches(item) { on_pass } else { on_fail };
                if let Some(m) = m {
                    m.apply(ctx, item)?;
                }
            }
            Self::CopyName => {
                if let Some(block_entity) = ctx.block_entity {
                    let Some(nameable) = block_entity.as_nameable() else {
                        return ctx.unsupported("copy_components/block_entity custom name");
                    };
                    if let Some(name) = nameable.custom_name() {
                        item.set(steel_registry::data_components::vanilla_components::CUSTOM_NAME, name);
                    }
                }
            }
            Self::CopyComponents { include, exclude } => {
                if let Some(block_entity) = ctx.block_entity {
                    let mut from = block_entity.collect_components();
                    // Not every nameable block entity of SteelMC's collects its name.
                    let name = steel_registry::data_components::vanilla_components::CUSTOM_NAME;
                    if !from.has(name.clone()) {
                        from.set(name, block_entity.as_nameable().and_then(|n| n.custom_name()));
                    }
                    // Vanilla leaves out a container's last empty slots, so an empty one stacks with new ones; SteelMC lists them.
                    let container = steel_registry::data_components::vanilla_components::CONTAINER;
                    if let Some(c) = from.get(container.clone()) {
                        let used = c.items().iter().rposition(Option::is_some).map_or(0, |last| last + 1);
                        from.set(container, steel_registry::data_components::components::ItemContainerContents::new(c.items()[..used].to_vec()).ok());
                    }
                    let mut patch = item.components_patch().clone();
                    let wanted = |id: &Identifier| include.as_ref().is_none_or(|l| l.contains(id)) && !exclude.contains(id);
                    for (id, data) in from.iter().filter(|(id, _)| wanted(id)) {
                        patch.set_raw(id.clone(), data.clone());
                    }
                    *item = ItemStack::with_count_and_patch(item.item, item.count(), patch);
                }
            }
            Self::CopyState { block, properties } => {
                use steel_registry::data_components::{components::BlockItemStateProperties, vanilla_components::BLOCK_STATE};
                if let Some(state) = ctx.block_state.filter(|s| s.get_block().key == block.key) {
                    let mut all = item.get(BLOCK_STATE).map(|b| b.properties().clone()).unwrap_or_default();
                    all.extend(properties.iter().filter_map(|p| Some((p.clone(), state.get_property_str(p)?.to_string()))));
                    item.set(BLOCK_STATE, BlockItemStateProperties::new(all));
                }
            }
            Self::Nothing => {}
            Self::SetComponents(add) => {
                let mut patch = item.components_patch().clone();
                patch.apply(add);
                *item = ItemStack::with_count_and_patch(item.item, item.count(), patch);
            }
            Self::Sequence(m) => m.apply(ctx, item)?,
        }
        Ok(())
    }
}

/// SteelMC's `smelt`.
fn smelt(item: &mut ItemStack, use_input_count: bool) {
    use steel_registry::recipe::{SingleItemRecipeInput, vanilla_recipe_types::SMELTING};
    if item.is_empty() {
        return;
    }
    let input = SingleItemRecipeInput::new(item.copy_with_count(item.count()));
    let Some(recipe) = REGISTRY.recipes.find_match(&SMELTING, &input) else {
        log::warn!("Couldn't smelt {} because there is no smelting recipe", item.item.key);
        return;
    };
    let mut result = recipe.data().result.create();
    if result.is_empty() {
        return;
    }
    let count = if use_input_count { item.count() } else { 1 };
    result.set_count(count.wrapping_mul(result.count()).min(result.max_stack_size()));
    *item = result;
}

impl IntP {
    fn get(&self, ctx: &mut LootContext<'_>) -> i32 {
        match self {
            Self::Constant(n) => *n,
            Self::Uniform(min, max) => {
                let (min, max) = (min.get(ctx), max.get(ctx));
                if min >= max { min } else { ctx.rng.next_i32_between(min, max) }
            }
            Self::Binomial(n, p) => {
                let (n, p) = (n.get(ctx), p.get(ctx));
                let mut count = 0;
                for _ in 0..n {
                    if ctx.rng.next_f32() < p {
                        count += 1;
                    }
                }
                count
            }
        }
    }
}

impl FloatP {
    fn get(&self, ctx: &mut LootContext<'_>) -> f32 {
        match self {
            Self::Constant(n) => *n,
            Self::Uniform(min, max) => {
                let (min, max) = (min.get(ctx), max.get(ctx));
                if min >= max { min } else { ctx.rng.next_f32() * (max - min) + min }
            }
        }
    }
}

// ---- Reading a file ----

/// What reading needs: the registry (items and blocks must exist), the predicate files by id (vanilla's and
/// the mods'), and the table keys that exist (vanilla's and the files').
pub(crate) struct Reader<'r> {
    pub registry: &'r Registry,
    pub predicates: &'r HashMap<Identifier, Value>,
    pub tables: &'r HashSet<Identifier>,
    /// The predicate files being read, to refuse one that includes itself.
    stack: Vec<Identifier>,
    /// The offsets of the `location_check`s read so far.
    pub offsets: Vec<(i32, i32, i32)>,
}

/// One JSON object being read: its keys are checked off, and a key nobody read is an error.
pub(super) struct Obj<'j> {
    pub map: &'j Map<String, Value>,
    at: String,
    seen: Vec<&'static str>,
}

pub(super) fn obj<'j>(v: &'j Value, at: &str) -> Result<Obj<'j>, String> {
    match v {
        Value::Object(map) => Ok(Obj { map, at: at.to_owned(), seen: Vec::new() }),
        _ => Err(format!("{at}: must be an object")),
    }
}

pub(super) fn join(at: &str, key: &str) -> String {
    if at.is_empty() { key.to_owned() } else { format!("{at}.{key}") }
}

impl<'j> Obj<'j> {
    pub fn get(&mut self, key: &'static str) -> Option<&'j Value> {
        self.seen.push(key);
        self.map.get(key)
    }
    pub fn need(&mut self, key: &'static str) -> Result<&'j Value, String> {
        let at = join(&self.at, key);
        self.get(key).ok_or_else(|| format!("{at}: missing"))
    }
    pub fn at(&self, key: &str) -> String {
        join(&self.at, key)
    }
    pub fn text(&mut self, key: &'static str) -> Result<Option<&'j str>, String> {
        let at = self.at(key);
        self.get(key).map(|v| v.as_str().ok_or_else(|| format!("{at}: must be text"))).transpose()
    }
    pub fn int(&mut self, key: &'static str, default: i32) -> Result<i32, String> {
        let at = self.at(key);
        self.get(key).map_or(Ok(default), |v| v.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or_else(|| format!("{at}: must be a whole number")))
    }
    pub fn float(&mut self, key: &'static str) -> Result<f32, String> {
        let at = self.at(key);
        self.need(key)?.as_f64().map(|f| f as f32).ok_or_else(|| format!("{at}: must be a number"))
    }
    pub fn boolean(&mut self, key: &'static str, default: bool) -> Result<bool, String> {
        let at = self.at(key);
        self.get(key).map_or(Ok(default), |v| v.as_bool().ok_or_else(|| format!("{at}: must be true or false")))
    }
    /// Every key was read (vanilla's `deny_unknown_fields`), besides `type` and the load conditions.
    pub fn done(&self) -> Result<(), String> {
        let extra = self.map.keys().find(|k| *k != "type" && !self.seen.contains(&k.as_str()) && !super::conditions::KEYS.contains(&k.as_str()));
        extra.map_or(Ok(()), |k| Err(format!("{}: unknown field", self.at(k))))
    }
}

pub(super) fn kind_of<'j>(o: &mut Obj<'j>) -> Result<&'j str, String> {
    let at = o.at("type");
    let t = o.map.get("type").and_then(Value::as_str).ok_or_else(|| format!("{at}: missing"))?;
    Ok(t.strip_prefix("minecraft:").unwrap_or(t))
}

/// A block predicate's `state`: each property's value as text.
fn state_values(o: &mut Obj<'_>) -> Result<Vec<(String, String)>, String> {
    match o.get("state") {
        None => Ok(Vec::new()),
        Some(Value::Object(m)) => m
            .iter()
            .map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_owned())).ok_or_else(|| format!("{}: give the value as text", o.at(&format!("state.{k}")))))
            .collect(),
        Some(_) => Err(format!("{}: must be an object", o.at("state"))),
    }
}

pub(super) fn id(text: &str, at: &str) -> Result<Identifier, String> {
    text.parse().map_err(|e| format!("{at}: \"{text}\": {e}"))
}

impl<'r> Reader<'r> {
    pub fn new(registry: &'r Registry, predicates: &'r HashMap<Identifier, Value>, tables: &'r HashSet<Identifier>) -> Self {
        Self { registry, predicates, tables, stack: Vec::new(), offsets: Vec::new() }
    }

    /// A whole table file.
    pub fn table(&mut self, v: &Value, at: &str) -> Result<Table, String> {
        let mut o = obj(v, at)?;
        if let Some(t) = o.text("type")? {
            let t = t.strip_prefix("minecraft:").unwrap_or(t);
            if t != "block" {
                return Err(format!("{}: \"{t}\" tables aren't read yet (only block tables, \"minecraft:block\")", o.at("type")));
            }
        }
        o.get("random_sequence");
        let pools = match o.get("pools") {
            None => Vec::new(),
            Some(Value::Array(list)) => list.iter().enumerate().map(|(i, p)| self.pool(p, &o.at(&format!("pools[{i}]")))).collect::<Result<_, _>>()?,
            Some(_) => return Err(format!("{}: must be a list", o.at("pools"))),
        };
        let modifier = o.get("modifier").map(|m| self.modifier(m, &o.at("modifier"))).transpose()?;
        o.done()?;
        Ok(Table { pools, modifier })
    }

    fn pool(&mut self, v: &Value, at: &str) -> Result<Pool, String> {
        let mut o = obj(v, at)?;
        let rolls = self.int_p(o.need("rolls")?, &o.at("rolls"))?;
        let bonus_rolls = o.get("bonus_rolls").map(|b| self.float_p(b, &o.at("bonus_rolls"))).transpose()?;
        let Some(Value::Array(list)) = o.get("entries") else { return Err(format!("{}: must be a list", o.at("entries"))) };
        let entries = list.iter().enumerate().map(|(i, e)| self.entry(e, &o.at(&format!("entries[{i}]")))).collect::<Result<_, _>>()?;
        let condition = o.get("condition").map(|c| self.cond(c, &o.at("condition"))).transpose()?;
        let modifier = o.get("modifier").map(|m| self.modifier(m, &o.at("modifier"))).transpose()?;
        o.done()?;
        Ok(Pool { rolls, bonus_rolls, entries, condition, modifier })
    }

    fn entry(&mut self, v: &Value, at: &str) -> Result<Entry, String> {
        let mut o = obj(v, at)?;
        let t = kind_of(&mut o)?;
        let condition = o.get("condition").map(|c| self.cond(c, &o.at("condition"))).transpose()?;
        let modifier = o.get("modifier").map(|m| self.modifier(m, &o.at("modifier"))).transpose()?;
        let children = |r: &mut Self, o: &mut Obj<'_>| -> Result<Vec<Entry>, String> {
            let Some(Value::Array(list)) = o.get("children") else { return Err(format!("{}: must be a list", o.at("children"))) };
            list.iter().enumerate().map(|(i, e)| r.entry(e, &o.at(&format!("children[{i}]")))).collect()
        };
        let kind = match t {
            "alternatives" => EntryKind::Alternatives(children(self, &mut o)?),
            "sequence" => EntryKind::Sequence(children(self, &mut o)?),
            "group" => EntryKind::Group(children(self, &mut o)?),
            "item" | "empty" | "tag" | "loot_table" => {
                let weight = o.int("weight", 1)?;
                let quality = o.int("quality", 0)?;
                let what = match t {
                    "item" => {
                        let name = o.text("name")?.ok_or_else(|| format!("{}: missing", o.at("name")))?;
                        What::Item(self.item(name, &o.at("name"))?)
                    }
                    "empty" => What::Empty,
                    "tag" => {
                        let items = o.text("items")?.ok_or_else(|| format!("{}: missing", o.at("items")))?;
                        let Some(tag) = items.strip_prefix('#') else {
                            return Err(format!("{}: \"{items}\": name an item tag (\"#...\"); lists aren't read yet", o.at("items")));
                        };
                        let tag = self.item_tag(tag, &o.at("items"))?;
                        if o.boolean("expand", false)? {
                            o.done()?;
                            return Ok(Entry { kind: EntryKind::Expand { weight, quality, tag }, condition, modifier });
                        }
                        What::Tag(tag)
                    }
                    _ => match o.need("value")? {
                        Value::String(key) => {
                            let key = id(key, &o.at("value"))?;
                            if !self.tables.contains(&key) {
                                return Err(format!("{}: \"{key}\" is not a loot table", o.at("value")));
                            }
                            What::Table(key)
                        }
                        inline => What::Inline(Box::new(self.table(inline, &o.at("value"))?)),
                    },
                };
                EntryKind::Single { weight, quality, what }
            }
            "dynamic" => return Err(format!("{}: \"minecraft:dynamic\" entries (a decorated pot's sherds) aren't supported: SteelMC keeps no sherds", o.at("type"))),
            other => return Err(format!("{}: \"{other}\" is not a loot entry type", o.at("type"))),
        };
        o.done()?;
        Ok(Entry { kind, condition, modifier })
    }

    fn cond(&mut self, v: &Value, at: &str) -> Result<Cond, String> {
        if let Value::String(key) = v {
            let key = id(key, at)?;
            let Some(file) = self.predicates.get(&key) else { return Err(format!("{at}: \"{key}\" is not a predicate")) };
            if self.stack.contains(&key) {
                return Err(format!("{at}: predicate \"{key}\" includes itself"));
            }
            self.stack.push(key.clone());
            let c = self.cond(file, &format!("predicate {key}"));
            self.stack.pop();
            return c;
        }
        let mut o = obj(v, at)?;
        let t = kind_of(&mut o)?;
        let terms = |r: &mut Self, o: &mut Obj<'_>| -> Result<Vec<Cond>, String> {
            let Some(Value::Array(list)) = o.get("terms") else { return Err(format!("{}: must be a list", o.at("terms"))) };
            list.iter().enumerate().map(|(i, c)| r.cond(c, &o.at(&format!("terms[{i}]")))).collect()
        };
        let c = match t {
            "survives_explosion" => Cond::SurvivesExplosion,
            "killed_by_player" => Cond::KilledByPlayer,
            "match_block" => {
                let name = o.text("blocks")?.ok_or_else(|| format!("{}: missing", o.at("blocks")))?;
                let block = self.registry.blocks.by_key(&id(name, &o.at("blocks"))?).ok_or_else(|| format!("{}: \"{name}\" is not a block", o.at("blocks")))?;
                let state = state_values(&mut o)?;
                Cond::MatchBlock { block, state }
            }
            "match_tool" => Cond::MatchTool(self.item_pred(o.need("predicate")?, &o.at("predicate"))?),
            "random_chance" => Cond::RandomChance(self.float_p(o.need("chance")?, &o.at("chance"))?),
            "table_bonus" => {
                let enchantment = id(o.text("enchantment")?.ok_or_else(|| format!("{}: missing", o.at("enchantment")))?, &o.at("enchantment"))?;
                let chances = o.need("chances")?.as_array().map(|l| l.iter().filter_map(Value::as_f64).map(|f| f as f32).collect::<Vec<_>>()).unwrap_or_default();
                if chances.is_empty() {
                    return Err(format!("{}: must be a list of numbers, at least one", o.at("chances")));
                }
                Cond::TableBonus { enchantment, chances }
            }
            "random_chance_with_enchanted_bonus" => {
                let enchantment = id(o.text("enchantment")?.ok_or_else(|| format!("{}: missing", o.at("enchantment")))?, &o.at("enchantment"))?;
                let unenchanted = o.float("unenchanted_chance")?;
                let at = o.at("enchanted_chance");
                let enchanted = match o.need("enchanted_chance")? {
                    Value::Number(n) => Level::Constant(n.as_f64().unwrap_or_default() as f32),
                    v => {
                        let mut l = obj(v, &at)?;
                        if kind_of(&mut l)? != "linear" {
                            return Err(format!("{at}: only \"minecraft:linear\" level values are read"));
                        }
                        let base = l.float("base")?;
                        let per_level_above_first = l.float("per_level_above_first")?;
                        l.done()?;
                        Level::Linear { base, per_level_above_first }
                    }
                };
                Cond::ChanceWithEnchantedBonus { enchantment, unenchanted, enchanted }
            }
            "inverted" => Cond::Not(Box::new(self.cond(o.need("term")?, &o.at("term"))?)),
            "any_of" => Cond::Any(terms(self, &mut o)?),
            "all_of" => Cond::All(terms(self, &mut o)?),
            "entity_properties" => {
                let target = match o.text("entity")? {
                    Some("this") => LootContextEntity::This,
                    Some("attacker") => LootContextEntity::Killer,
                    Some("direct_attacker") => LootContextEntity::DirectKiller,
                    Some("last_damage_player") => LootContextEntity::KillerPlayer,
                    Some("interacting_entity") => LootContextEntity::Interacting,
                    _ => return Err(format!("{}: must be this, attacker, direct_attacker, last_damage_player or interacting_entity", o.at("entity"))),
                };
                Cond::Entity { target, predicate: self.entity_pred(o.need("predicate")?, &o.at("predicate"))? }
            }
            "location_check" => {
                let offset = (o.int("offsetX", 0)?, o.int("offsetY", 0)?, o.int("offsetZ", 0)?);
                let mut p = obj(o.need("predicate")?, &o.at("predicate"))?;
                if let Some(k) = p.map.keys().find(|k| *k != "block") {
                    return Err(format!("{}: only `block` is read of a location", p.at(k)));
                }
                let mut b = obj(p.need("block")?, &p.at("block"))?;
                let at = b.at("blocks");
                let one = |v: &Value| -> Result<BlockRef, String> {
                    let name = v.as_str().ok_or_else(|| format!("{at}: must be a block, a list of them, or a tag"))?;
                    self.registry.blocks.by_key(&id(name, &at)?).ok_or_else(|| format!("{at}: \"{name}\" is not a block"))
                };
                let blocks = match b.get("blocks") {
                    None => None,
                    Some(Value::String(t)) if t.starts_with('#') => {
                        let tag = id(&t[1..], &at)?;
                        if self.registry.blocks.get_tag(&tag).is_none() {
                            return Err(format!("{at}: \"{t}\" is not a block tag"));
                        }
                        Some(Blocks::Tag(tag))
                    }
                    Some(Value::Array(list)) => Some(Blocks::Some(list.iter().map(one).collect::<Result<_, _>>()?)),
                    Some(v) => Some(Blocks::Some(vec![one(v)?])),
                };
                let state = state_values(&mut b)?;
                b.done()?;
                if !self.offsets.contains(&offset) {
                    self.offsets.push(offset);
                }
                Cond::BlockAt { offset, blocks, state }
            }
            "damage_source_properties" | "time_check" | "weather_check" | "entity_scores" | "enchantment_active_check" | "value_check" => {
                return Err(format!("{}: \"minecraft:{t}\" conditions aren't supported yet", o.at("type")));
            }
            other => return Err(format!("{}: \"{other}\" is not a loot condition", o.at("type"))),
        };
        o.done()?;
        Ok(c)
    }

    fn item_pred(&self, v: &Value, at: &str) -> Result<ItemPred, String> {
        let mut o = obj(v, at)?;
        let mut p = ItemPred::default();
        o.seen.push("predicates");
        if let Some(items) = o.text("items")? {
            p.item = Some(match items.strip_prefix('#') {
                Some(tag) => ItemOrTag::Tag(self.item_tag(tag, &o.at("items"))?),
                None => ItemOrTag::Item(self.item(items, &o.at("items"))?),
            });
        }
        match o.get("count") {
            None => {}
            Some(Value::Number(n)) => {
                let n = n.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or_else(|| format!("{}: must be a whole number", o.at("count")))?;
                p.count = (Some(n), Some(n));
            }
            Some(b) => {
                let mut b = obj(b, &o.at("count"))?;
                p.count = (b.get("min").and_then(Value::as_i64).map(|n| n as i32), b.get("max").and_then(Value::as_i64).map(|n| n as i32));
                b.done()?;
            }
        }
        if let Some(preds) = o.map.get("predicates") {
            let preds = obj(preds, &o.at("predicates"))?;
            let mut keys: Vec<&String> = preds.map.keys().collect();
            keys.sort();
            for key in keys {
                let at = preds.at(key);
                if key == "minecraft:enchantments" {
                    let Some(Value::Array(list)) = preds.map.get(key) else { return Err(format!("{at}: must be a list")) };
                    for (i, e) in list.iter().enumerate() {
                        let mut e = obj(e, &format!("{at}[{i}]"))?;
                        let name = e.text("enchantments")?.ok_or_else(|| format!("{}: missing (Weld reads one enchantment or tag)", e.at("enchantments")))?;
                        let tag = name.starts_with('#');
                        let key = id(name.trim_start_matches('#'), &e.at("enchantments"))?;
                        let (min, max) = match e.get("levels") {
                            None => (0, i32::MAX),
                            Some(l) => (l.get("min").and_then(Value::as_i64).map_or(0, |n| n as i32), l.get("max").and_then(Value::as_i64).map_or(i32::MAX, |n| n as i32)),
                        };
                        e.done()?;
                        p.enchantments.push((key, tag, min, max));
                    }
                } else {
                    if preds.map.get(key).is_none_or(|v| !v.as_object().is_some_and(Map::is_empty)) {
                        return Err(format!("{at}: only an empty object (the component is there) is read"));
                    }
                    p.presence.push(id(key, &at)?);
                }
            }
        }
        o.done()?;
        Ok(p)
    }

    fn entity_pred(&self, v: &Value, at: &str) -> Result<EntityPred, String> {
        let mut o = obj(v, at)?;
        let mut p = EntityPred::default();
        if let Some(t) = o.text("minecraft:entity_type")? {
            p.entity_type = Some(match t.strip_prefix('#') {
                Some(tag) => (id(tag, &o.at("minecraft:entity_type"))?, true),
                None => (id(t, &o.at("minecraft:entity_type"))?, false),
            });
        }
        if let Some(flags) = o.get("minecraft:flags") {
            let Value::Object(map) = flags else { return Err(format!("{}: must be an object", o.at("minecraft:flags"))) };
            for (k, v) in map {
                let flag = match k.as_str() {
                    "is_on_fire" => Flag::OnFire,
                    "is_sneaking" => Flag::Sneaking,
                    "is_sprinting" => Flag::Sprinting,
                    "is_swimming" => Flag::Swimming,
                    "is_baby" => Flag::Baby,
                    _ => return Err(format!("{}: the \"{k}\" flag isn't read yet", o.at("minecraft:flags"))),
                };
                p.flags.push((flag, v.as_bool().ok_or_else(|| format!("{}.{k}: must be true or false", o.at("minecraft:flags")))?));
            }
        }
        if let Some(k) = o.map.keys().find(|k| !o.seen.contains(&k.as_str())) {
            return Err(format!("{}: entity predicate \"{k}\" isn't supported yet", o.at(k)));
        }
        Ok(p)
    }

    fn modifier(&mut self, v: &Value, at: &str) -> Result<Modifier, String> {
        match v {
            Value::Array(list) => Ok(Modifier::Sequence(list.iter().enumerate().map(|(i, m)| self.modifier(m, &format!("{at}[{i}]"))).collect::<Result<_, _>>()?)),
            Value::String(key) => Err(format!("{at}: \"{key}\": item modifier files aren't read yet")),
            _ => {
                let mut o = obj(v, at)?;
                let t = kind_of(&mut o)?;
                let condition = o.get("condition").map(|c| self.cond(c, &o.at("condition"))).transpose()?;
                let enchantment = |o: &mut Obj<'_>| -> Result<Identifier, String> {
                    id(o.text("enchantment")?.ok_or_else(|| format!("{}: missing", o.at("enchantment")))?, &o.at("enchantment"))
                };
                let f = match t {
                    "set_count" => Function::SetCount { count: self.int_p(o.need("count")?, &o.at("count"))?, add: o.boolean("add", false)? },
                    "explosion_decay" => Function::ExplosionDecay,
                    "discard" => Function::Discard,
                    "apply_bonus" => {
                        let e = enchantment(&mut o)?;
                        let formula = o.text("formula")?.unwrap_or_default();
                        let params = o.get("parameters");
                        let num = |key: &str| params.and_then(|p| p.get(key)).and_then(Value::as_f64);
                        match formula.strip_prefix("minecraft:").unwrap_or(formula) {
                            "ore_drops" if params.is_none() => Function::OreBonus(e),
                            "uniform_bonus_count" => Function::UniformBonus(e, num("bonusMultiplier").ok_or_else(|| format!("{}: needs bonusMultiplier", o.at("parameters")))? as i32),
                            "binomial_with_bonus_count" => Function::BinomialBonus(
                                e,
                                num("extra").ok_or_else(|| format!("{}: needs extra", o.at("parameters")))? as i32,
                                num("probability").ok_or_else(|| format!("{}: needs probability", o.at("parameters")))? as f32,
                            ),
                            _ => return Err(format!("{}: \"{formula}\" with these parameters is not a bonus formula", o.at("formula"))),
                        }
                    }
                    "enchanted_count_increase" => Function::EnchantedCountIncrease {
                        enchantment: enchantment(&mut o)?,
                        count: self.float_p(o.need("count")?, &o.at("count"))?,
                        limit: o.int("limit", 0)?,
                    },
                    "limit_count" => {
                        let at = o.at("limit");
                        let mut l = obj(o.need("limit")?, &at)?;
                        let min = l.get("min").map(|v| self.int_p(v, &join(&at, "min"))).transpose()?;
                        let max = l.get("max").map(|v| self.int_p(v, &join(&at, "max"))).transpose()?;
                        l.done()?;
                        Function::LimitCount { min, max }
                    }
                    "furnace_smelt" => Function::FurnaceSmelt(o.boolean("use_input_count", true)?),
                    "filtered" => Function::Filtered {
                        filter: self.item_pred(o.need("item_filter")?, &o.at("item_filter"))?,
                        on_pass: o.get("on_pass").map(|m| self.modifier(m, &o.at("on_pass"))).transpose()?,
                        on_fail: o.get("on_fail").map(|m| self.modifier(m, &o.at("on_fail"))).transpose()?,
                    },
                    "sequence" => Function::Sequence(self.modifier(o.need("functions")?, &o.at("functions"))?),
                    "copy_components" => {
                        let source = o.text("source")?;
                        if source != Some("block_entity") {
                            return Err(format!("{}: only components of the \"block_entity\" are copied", o.at("source")));
                        }
                        let list = |o: &mut Obj<'_>, key: &'static str| -> Result<Option<Vec<Identifier>>, String> {
                            let at = o.at(key);
                            let Some(v) = o.get(key) else { return Ok(None) };
                            let names = v.as_array().ok_or_else(|| format!("{at}: must be a list"))?;
                            let one = |v: &Value| v.as_str().ok_or_else(|| format!("{at}: must be a list of component names")).and_then(|n| id(n, &at));
                            names.iter().map(one).collect::<Result<_, _>>().map(Some)
                        };
                        let include = list(&mut o, "include")?;
                        let exclude = list(&mut o, "exclude")?.unwrap_or_default();
                        let name = Identifier::vanilla_static("custom_name");
                        match &include {
                            // SteelMC runs the name alone, and this does exactly what it does.
                            Some(l) if l.iter().all(|c| *c == name) => {
                                if l.is_empty() || exclude.contains(&name) {
                                    Function::Nothing
                                } else {
                                    Function::CopyName
                                }
                            }
                            _ => Function::CopyComponents { include, exclude },
                        }
                    }
                    "copy_state" => {
                        let name = o.text("block")?.ok_or_else(|| format!("{}: missing", o.at("block")))?;
                        let block = self.registry.blocks.by_key(&id(name, &o.at("block"))?).ok_or_else(|| format!("{}: \"{name}\" is not a block", o.at("block")))?;
                        let at = o.at("properties");
                        let list = o.need("properties")?.as_array().ok_or_else(|| format!("{at}: must be a list"))?;
                        let mut properties = Vec::new();
                        for p in list {
                            let p = p.as_str().ok_or_else(|| format!("{at}: must be a list of property names"))?;
                            if !block.properties.iter().any(|have| have.get_name() == p) {
                                return Err(format!("{at}: \"{name}\" has no property \"{p}\""));
                            }
                            properties.push(p.to_owned());
                        }
                        Function::CopyState { block, properties }
                    }
                    "set_components" => Function::SetComponents(super::components::read(o.need("components")?, &o.at("components"), self.registry)?),
                    "set_name" | "set_stew_effect" | "enchant_randomly" | "enchant_with_levels" | "exploration_map" | "set_enchantments" | "set_damage"
                    | "set_potion" | "set_instrument" | "set_ominous_bottle_amplifier" => {
                        return Err(format!("{}: \"minecraft:{t}\" isn't supported yet (`set_components` gives an item any component)", o.at("type")));
                    }
                    other => return Err(format!("{}: \"{other}\" is not an item modifier", o.at("type"))),
                };
                o.done()?;
                Ok(Modifier::Function(Box::new(f), condition))
            }
        }
    }

    fn int_p(&self, v: &Value, at: &str) -> Result<IntP, String> {
        match v {
            // A whole number written as `1.0` (as many data generators write `rolls`) is read as one.
            Value::Number(n) => n
                .as_i64()
                .or_else(|| n.as_f64().filter(|f| f.fract() == 0.0).map(|f| f as i64))
                .and_then(|n| i32::try_from(n).ok())
                .map(IntP::Constant)
                .ok_or_else(|| format!("{at}: must be a whole number")),
            Value::Object(_) => {
                let mut o = obj(v, at)?;
                let p = match kind_of(&mut o)? {
                    "constant" => self.int_p(o.need("value")?, &o.at("value"))?,
                    "uniform" => IntP::Uniform(Box::new(self.int_p(o.need("min")?, &o.at("min"))?), Box::new(self.int_p(o.need("max")?, &o.at("max"))?)),
                    "binomial" => IntP::Binomial(Box::new(self.int_p(o.need("n")?, &o.at("n"))?), Box::new(self.float_p(o.need("p")?, &o.at("p"))?)),
                    other => return Err(format!("{}: \"{other}\" number providers aren't read yet (constant, uniform, binomial)", o.at("type"))),
                };
                o.done()?;
                Ok(p)
            }
            _ => Err(format!("{at}: must be a number or a number provider")),
        }
    }

    fn float_p(&self, v: &Value, at: &str) -> Result<FloatP, String> {
        match v {
            Value::Number(n) => Ok(FloatP::Constant(n.as_f64().unwrap_or_default() as f32)),
            Value::Object(_) => {
                let mut o = obj(v, at)?;
                let p = match kind_of(&mut o)? {
                    "constant" => self.float_p(o.need("value")?, &o.at("value"))?,
                    "uniform" => FloatP::Uniform(Box::new(self.float_p(o.need("min")?, &o.at("min"))?), Box::new(self.float_p(o.need("max")?, &o.at("max"))?)),
                    other => return Err(format!("{}: \"{other}\" number providers aren't read yet (constant, uniform)", o.at("type"))),
                };
                o.done()?;
                Ok(p)
            }
            _ => Err(format!("{at}: must be a number or a number provider")),
        }
    }

    fn item(&self, name: &str, at: &str) -> Result<ItemRef, String> {
        self.registry.items.by_key(&id(name, at)?).ok_or_else(|| format!("{at}: \"{name}\" is not an item"))
    }

    fn item_tag(&self, tag: &str, at: &str) -> Result<Identifier, String> {
        let t = id(tag, at)?;
        if self.registry.items.get_tag(&t).is_none() {
            return Err(format!("{at}: \"#{tag}\" is not an item tag"));
        }
        Ok(t)
    }
}

// ---- Applying the files ----

/// Reads the mods' block loot tables (after the first tag resolve, before the late pass, so overrides are the
/// base every `change_drops` builds on). `data/<mod>/loot_table/blocks/<b>.json` is the mod's own block `b`'s
/// drops, as `.drops(..)` would be; another namespace's replaces that block's table. Both get vanilla's tool
/// rule (`correct_tool()`), which vanilla's JSON leaves to the block. A file whose conditions fail removes the
/// table: the block drops nothing.
pub(crate) fn apply(reg: &mut super::super::Registrar<'_>, files: &[super::DataFile]) {
    use super::super::loot::{Declared, Loot as Drops, correct_tool};
    let mods: Vec<&str> = reg.out.mods.clone();
    let mut predicates: HashMap<Identifier, Value> = HashMap::new();
    for (path, bytes) in super::tags::VANILLA_DATA {
        if let Some(p) = path.strip_prefix("data/minecraft/predicate/").and_then(|p| p.strip_suffix(".json"))
            && let Ok(v) = serde_json::from_slice(bytes)
        {
            predicates.insert(Identifier::vanilla(p.to_owned()), v);
        }
    }
    let mut tables: HashSet<Identifier> = LOOT_TABLES.iter().map(|(_, t)| t.key.clone()).collect();
    let mut loot = Vec::new();
    for f in files {
        match super::classify(&f.path) {
            Ok(super::Kind::Predicate { key }) => match serde_json::from_slice::<Value>(&f.bytes) {
                Ok(v) => {
                    predicates.insert(key.parse().expect("classify checked it"), v);
                }
                Err(e) => reg.errors.push(format!("mod `{}`: {}: not valid JSON: {e}", f.owner, f.path)),
            },
            Ok(super::Kind::LootTable { key }) => {
                let key: Identifier = key.parse().expect("classify checked it");
                tables.insert(key.clone());
                loot.push((f, key));
            }
            _ => {}
        }
    }
    // A mod's own tables first, then the overrides of others', as recipes.
    let own = |f: &super::DataFile, key: &Identifier| key.namespace == f.owner;
    let ordered: Vec<_> = loot.iter().filter(|(f, k)| own(f, k)).chain(loot.iter().filter(|(f, k)| !own(f, k))).collect();
    for (f, key) in ordered {
        let whose = format!("mod `{}`: {}", f.owner, f.path);
        let fail = |reg: &mut super::super::Registrar<'_>, why: String| {
            if f.lenient {
                log::warn!("[Weld API] {whose}: {why} (skipped: the package predates data files)");
            } else {
                reg.errors.push(format!("{whose}: {why}"));
            }
        };
        let json = match serde_json::from_slice::<Value>(&f.bytes) {
            Ok(v @ Value::Object(_)) => v,
            Ok(_) => {
                fail(reg, "a loot table file must be a JSON object".into());
                continue;
            }
            Err(e) => {
                fail(reg, format!("not valid JSON: {e}"));
                continue;
            }
        };
        let Some(name) = key.path.strip_prefix("blocks/") else {
            fail(reg, "only block tables (`loot_table/blocks/<block>.json`) are read yet; chest, entity and other tables come later".into());
            continue;
        };
        let Some(block) = reg.registry.blocks.by_key(&Identifier::new(key.namespace.to_string(), name.to_owned())) else {
            fail(reg, format!("there is no block \"{}:{name}\" for this table", key.namespace));
            continue;
        };
        let mut ctx = super::conditions::Ctx { mods: &mods, registry: &*reg.registry, tags_ready: true, warnings: Vec::new() };
        let met = json.as_object().is_some_and(|o| super::conditions::met(o, &mut ctx));
        for w in ctx.warnings {
            log::warn!("[Weld API] {whose}: {w}");
        }
        let table = if met {
            let mut reader = Reader::new(reg.registry, &predicates, &tables);
            match reader.table(&json, "") {
                Ok(t) => {
                    let offsets = &mut reg.out.loot_files.offsets;
                    for o in reader.offsets {
                        if !offsets.contains(&o) {
                            offsets.push(o);
                        }
                    }
                    t
                }
                Err(e) => {
                    fail(reg, e);
                    continue;
                }
            }
        } else {
            log::info!("[Weld API] {whose}: load conditions not met, so block \"{}\" drops nothing", block.key);
            Table { pools: Vec::new(), modifier: None }
        };
        let id = block.id();
        let drops = Drops::new().when(correct_tool(), |l| l.preset(Drops::file(&key.to_string())));
        let modded = id.checked_sub(reg.out.vanilla_blocks);
        if own(f, key) {
            let Some(declared) = modded.and_then(|i| reg.out.drops.get_mut(i)).filter(|d| d.owner == f.owner) else {
                fail(reg, format!("block \"{}\" isn't this mod's (a table for another's block goes under its namespace)", block.key));
                continue;
            };
            if declared.is_declared() {
                fail(reg, format!("block \"{}\" has both `.drops(..)` and this file; keep one", block.key));
                continue;
            }
            declared.declare(drops);
        } else {
            if let Some(first) = reg.loot_replaced.get(&id) {
                fail(reg, format!("the table of \"{}\" is overridden by mods `{first}` and `{}`; only one may replace it", block.key, f.owner));
                continue;
            }
            reg.loot_replaced.insert(id, f.owner);
            reg.out.loot_files.overrides.insert(id, key.clone());
            match modded {
                Some(i) => reg.out.drops[i].declare(drops),
                None => {
                    let vanilla = block.config.loot_table.cloned().unwrap_or_else(|| Identifier::vanilla(format!("blocks/{}", block.key.path)));
                    reg.out.changed.insert(id, Declared::new(Some(drops), vanilla, f.owner));
                }
            }
        }
        reg.out.loot_files.tables.insert(key.clone(), table);
    }
}

#[cfg(test)]
pub(super) mod tests {
    use steel_registry::item_stack::ItemStack;
    use steel_registry::{REGISTRY, vanilla_items};
    use steel_utils::BlockStateId;
    use steel_utils::random::RandomSource;
    use steel_utils::random::legacy_random::LegacyRandom;

    use super::*;
    use crate::bootstrap::init_globals;

    /// Vanilla's files of one folder from SteelMC's source: `(id, JSON)`, sorted.
    pub(crate) fn vanilla(folder: &str) -> Vec<(Identifier, Value)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../steel-utils/build_assets/builtin_datapacks/minecraft").join(folder);
        let mut out = Vec::new();
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "json") {
                    let key = path.strip_prefix(&root).unwrap().with_extension("").to_string_lossy().replace('\\', "/");
                    out.push((Identifier::vanilla(key), serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap()));
                }
            }
        }
        out.sort_by(|a, b| a.0.to_string().cmp(&b.0.to_string()));
        out
    }

    fn summary(r: LootResult<Vec<ItemStack>>) -> Result<Vec<(String, i32)>, String> {
        r.map(|items| items.iter().map(|i| (i.item.key.to_string(), i.count())).collect()).map_err(|e| e.to_string())
    }

    fn file(owner: &'static str, path: &str, json: Value) -> super::super::DataFile {
        super::super::DataFile { owner, path: path.into(), bytes: std::borrow::Cow::Owned(json.to_string().into_bytes()), lenient: false }
    }

    fn table_of(item: &str) -> Value {
        serde_json::json!({"type": "minecraft:block", "pools": [{"rolls": 1, "entries": [{"type": "minecraft:item", "name": item}]}]})
    }

    /// Bugs D11 to D13 for loot: a mod's file is its block's drops, with vanilla's tool rule; another
    /// namespace's overrides a table, and `Loot::like` follows it; a file whose conditions fail removes the
    /// table; a second override, a replacing `change_drops` on an overridden block, a file next to `.drops`,
    /// and tables that aren't block tables are errors naming the file.
    #[test]
    fn files_give_drops_override_tables_and_conflicts_are_named() {
        use super::super::super::loot::{Env, Loot as Drops, Tier, Tool};
        use steel_registry::{Registry, RegistryEntry as _};
        init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = super::super::super::Registrar::new(&mut registry);
        reg.out.mods = vec!["t", "u"];
        reg.owner = "t";
        let ore = reg.block("gem_ore").copy_of("minecraft:diamond_ore").mined_with(Tool::Pickaxe, Tier::Iron).register();
        reg.block_item(ore);
        let lamp = reg.block("lamp").copy_of("minecraft:glowstone").drops(Drops::nothing()).register();
        reg.block_item(lamp);
        reg.resolve_tags(false);
        let absent = serde_json::json!({"fabric:load_conditions": {"condition": "fabric:all_mods_loaded", "values": ["not_here"]}, "type": "minecraft:block", "pools": []});
        apply(&mut reg, &[
            file("t", "data/t/loot_table/blocks/gem_ore.json", table_of("minecraft:diamond")),
            file("t", "data/t/loot_table/blocks/lamp.json", table_of("minecraft:diamond")),
            file("t", "data/t/loot_table/blocks/nope.json", table_of("minecraft:diamond")),
            file("t", "data/t/loot_table/chests/box.json", table_of("minecraft:diamond")),
            file("t", "data/minecraft/loot_table/blocks/gravel.json", table_of("minecraft:flint")),
            file("u", "data/minecraft/loot_table/blocks/gravel.json", table_of("minecraft:stick")),
            file("u", "data/minecraft/loot_table/blocks/sand.json", absent),
        ]);
        reg.owner = "u";
        reg.change_drops("minecraft:gravel", Drops::new().item("minecraft:stick"));
        super::super::super::changes::run_late(&mut reg);
        assert_eq!(reg.errors, [
            "mod `t`: data/t/loot_table/blocks/lamp.json: block \"t:lamp\" has both `.drops(..)` and this file; keep one",
            "mod `t`: data/t/loot_table/blocks/nope.json: there is no block \"t:nope\" for this table",
            "mod `t`: data/t/loot_table/chests/box.json: only block tables (`loot_table/blocks/<block>.json`) are read yet; chest, entity and other tables come later",
            "mod `u`: data/minecraft/loot_table/blocks/gravel.json: the table of \"minecraft:gravel\" is overridden by mods `t` and `u`; only one may replace it",
            "mod `u`: mods `t` and `u` both replace the drops of \"minecraft:gravel\" without `Loot::current()`; one of them must keep the drops as they stand",
        ]);
        let r = &reg.out;
        let drops = |loot: &Drops, block: steel_registry::blocks::BlockRef, held: Option<&ItemStack>| {
            let state = REGISTRY.blocks.get_default_state_id(block);
            let mut rng = RandomSource::Legacy(LegacyRandom::from_seed(1));
            let empty = ItemStack::empty();
            let mut ctx = LootContext::new(&mut rng).with_tool(held.unwrap_or(&empty)).with_block_state(state);
            let env = Env { block, state, mined_with: held, files: &r.loot_files };
            summary(loot.evaluate(&mut ctx, &env, REGISTRY.items.by_block(block)))
        };
        // The mod's own block: its file, inside vanilla's tool rule (run below on a vanilla block).
        let gem_ore = &r.drops[0];
        assert!(gem_ore.is_declared());
        assert_eq!(gem_ore.loot(), &Drops::new().when(super::super::super::loot::correct_tool(), |l| l.preset(Drops::file("t:blocks/gem_ore"))));
        let gem_table = r.loot_files.items(&"t:blocks/gem_ore".parse().unwrap(), &mut LootContext::new(&mut RandomSource::Legacy(LegacyRandom::from_seed(1))));
        assert_eq!(summary(gem_table), Ok(vec![("minecraft:diamond".into(), 1)]));
        let gravel = &steel_registry::vanilla_blocks::GRAVEL;
        let changed = &r.changed[&gravel.id()];
        assert_eq!(changed.owner, "t");
        assert_eq!(drops(changed.loot(), gravel, None), Ok(vec![("minecraft:flint".into(), 1)]));
        assert_eq!(drops(&Drops::like("minecraft:gravel"), gravel, None), Ok(vec![("minecraft:flint".into(), 1)]), "like follows the override");
        let sand = &steel_registry::vanilla_blocks::SAND;
        assert_eq!(drops(r.changed[&sand.id()].loot(), sand, None), Ok(vec![]), "a skipped override removes the table");
        // The tool rule on an override of a block that needs one: nothing by hand, the table with a pickaxe.
        let stone = &steel_registry::vanilla_blocks::STONE;
        let mut registry_b = Registry::new_vanilla();
        let mut reg2 = super::super::super::Registrar::new(&mut registry_b);
        reg2.out.mods = vec!["t"];
        apply(&mut reg2, &[file("t", "data/minecraft/loot_table/blocks/stone.json", table_of("minecraft:diamond"))]);
        let stone_loot = reg2.out.changed[&stone.id()].loot().clone();
        let r = &reg2.out;
        let drops = |held: &ItemStack| {
            let state = REGISTRY.blocks.get_default_state_id(stone);
            let mut rng = RandomSource::Legacy(LegacyRandom::from_seed(1));
            let mut ctx = LootContext::new(&mut rng).with_tool(held).with_block_state(state);
            let env = Env { block: stone, state, mined_with: Some(held), files: &r.loot_files };
            summary(stone_loot.evaluate(&mut ctx, &env, REGISTRY.items.by_block(stone)))
        };
        assert_eq!(drops(&ItemStack::empty()), Ok(vec![]), "stone by hand drops nothing");
        assert_eq!(drops(&ItemStack::new(&vanilla_items::WOODEN_PICKAXE)), Ok(vec![("minecraft:diamond".into(), 1)]));
    }

    /// Bug D13c, the test that makes the reader trustworthy: every vanilla block table Weld reads gives the
    /// same drops, and leaves the random source in the same place, as SteelMC's compiled table, over block
    /// states, tools (hand, shears, a pickaxe, with Silk Touch, with Fortune 1 to 3), with and without an
    /// explosion, and seeds. The tables Weld refuses are named by the reason, and only those SteelMC can't run.
    #[test]
    fn every_vanilla_block_table_drops_as_steelmc_compiled_it() {
        init_globals();
        let predicates: HashMap<Identifier, Value> = vanilla("predicate").into_iter().collect();
        let tables: HashSet<Identifier> = LOOT_TABLES.iter().map(|(_, t)| t.key.clone()).collect();
        let mut files = FileTables::default();
        let mut refused: HashMap<String, usize> = HashMap::new();
        for (key, json) in vanilla("loot_table").into_iter().filter(|(k, _)| k.path.starts_with("blocks/")) {
            match Reader::new(&REGISTRY, &predicates, &tables).table(&json, "") {
                Ok(t) => {
                    files.tables.insert(key, t);
                }
                Err(e) => {
                    assert!(key.path == "blocks/decorated_pot" && e.contains("dynamic"), "{key}: refused for another reason: {e}");
                    *refused.entry("dynamic".to_owned()).or_default() += 1;
                }
            }
        }
        let tool = |item, enchantments: &[(&str, u32)]| {
            let mut s = ItemStack::new(item);
            let list: Vec<_> = enchantments.iter().map(|(e, l)| (Identifier::vanilla((*e).to_owned()), *l)).collect();
            if !list.is_empty() {
                s.set_enchantments(&list, false);
            }
            s
        };
        let pick = &vanilla_items::NETHERITE_PICKAXE;
        let tools = [
            ItemStack::empty(),
            tool(&vanilla_items::SHEARS, &[]),
            tool(pick, &[]),
            tool(pick, &[("silk_touch", 1)]),
            tool(pick, &[("fortune", 1)]),
            tool(pick, &[("fortune", 2)]),
            tool(pick, &[("fortune", 3)]),
        ];
        let mut keys: Vec<&Identifier> = files.tables.keys().collect();
        keys.sort_by_key(|k| k.to_string());
        let (mut runs, mut differ) = (0, Vec::new());
        let mut only_here = HashSet::new();
        for key in keys {
            let block = REGISTRY.blocks.by_key(&Identifier::vanilla(key.path.trim_start_matches("blocks/").to_owned()));
            let compiled = LOOT_TABLES.by_key(key).unwrap();
            // Up to 8 states, spread over the block's range.
            let states: Vec<BlockStateId> = block.map_or_else(Vec::new, |b| {
                let base = REGISTRY.blocks.get_base_state_id(b).0;
                let n = b.state_count().max(1);
                (0..n.min(8)).map(|i| BlockStateId(base + i * n / n.min(8))).collect()
            });
            for state in states.iter().copied().map(Some).chain(states.is_empty().then_some(None)) {
                for held in &tools {
                    for explosion in [None, Some(4.0)] {
                        for seed in 0..16 {
                            let run = |ours: bool| {
                                let mut rng = RandomSource::Legacy(LegacyRandom::from_seed(seed));
                                let mut ctx = LootContext::new(&mut rng).with_tool(held);
                                if let Some(s) = state {
                                    ctx = ctx.with_block_state(s);
                                }
                                if let Some(r) = explosion {
                                    ctx = ctx.with_explosion(r);
                                }
                                let items = if ours { files.items(key, &mut ctx) } else { compiled.get_random_items(&mut ctx) };
                                (summary(items), rng.next_i32())
                            };
                            runs += 1;
                            let (ours, theirs) = (run(true), run(false));
                            // What SteelMC's own can't run (9f-5's pieces): checked by the tests below.
                            if theirs.0.as_ref().is_err_and(|e| ["copy_components", "copy_state", "location_check", "set_components"].iter().any(|w| e.contains(w))) {
                                assert!(ours.0.is_ok(), "{key}: {ours:?}");
                                only_here.insert(key);
                                continue;
                            }
                            if ours != theirs && differ.len() < 8 {
                                differ.push(format!("{key} state {state:?} tool {:?} explosion {explosion:?} seed {seed}:\n  ours   {ours:?}\n  theirs {theirs:?}", held.item.key));
                            }
                        }
                    }
                }
            }
        }
        assert!(differ.is_empty(), "{}", differ.join("\n"));
        println!("{} tables read, {runs} runs equal; refused: {refused:?}; {} tables SteelMC can't always run", files.tables.len(), only_here.len());
        assert!(files.tables.len() > 1095, "{} tables read", files.tables.len());
        // 36 with components, 10 with block states, 2 tall plants.
        assert!((40..=48).contains(&only_here.len()), "{only_here:?}");
    }

    /// Vanilla's own table for one block, read by Weld.
    fn vanilla_table(name: &str) -> (FileTables, Identifier) {
        let key = Identifier::vanilla(format!("blocks/{name}"));
        let predicates: HashMap<Identifier, Value> = vanilla("predicate").into_iter().collect();
        let tables: HashSet<Identifier> = LOOT_TABLES.iter().map(|(_, t)| t.key.clone()).collect();
        let json = vanilla("loot_table").into_iter().find(|(k, _)| *k == key).expect("a vanilla table").1;
        let mut reader = Reader::new(&REGISTRY, &predicates, &tables);
        let table = reader.table(&json, "").expect("it reads");
        let mut files = FileTables { offsets: reader.offsets, ..FileTables::default() };
        files.tables.insert(key.clone(), table);
        (files, key)
    }

    fn state(block: &str, properties: &[(&str, &str)]) -> BlockStateId {
        REGISTRY.blocks.state_id_from_properties(&Identifier::vanilla(block.to_owned()), properties).expect("a state")
    }

    /// Bug F15: what SteelMC's own tables can't do. A shulker box keeps its items and name, a banner its patterns, a
    /// copper golem statue its pose; a component that isn't in the list, and one that's as every new item's, isn't copied.
    #[test]
    fn components_and_states_are_copied_onto_the_item() {
        use steel_registry::data_components::vanilla_components::{BANNER_PATTERNS, BLOCK_STATE, CONTAINER, CUSTOM_NAME, LORE};
        use steel_registry::{vanilla_blocks, vanilla_items};
        init_globals();
        crate::behavior::init_behaviors();
        crate::block_entity::init_block_entities();
        let fixture = crate::test_support::fresh_test_world("loot_copies");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, steel_utils::ChunkPos::new(0, 0));
        let pos = BlockPos::new(3, 64, 3);
        let empty = ItemStack::empty();
        let drops = |table: &str, block_state: BlockStateId, entity: Option<&dyn crate::block_entity::BlockEntity>| {
            let (files, key) = vanilla_table(table);
            let mut rng = RandomSource::Legacy(LegacyRandom::from_seed(1));
            let mut ctx = LootContext::new(&mut rng).with_tool(&empty).with_block_state(block_state).with_world(world).with_origin(pos.get_center());
            if let Some(e) = entity {
                ctx = ctx.with_block_entity(e);
            }
            files.items(&key, &mut ctx).expect("drops")
        };
        let entity_of = |block: steel_registry::blocks::BlockRef, from: &ItemStack| {
            use steel_utils::types::UpdateFlags;
            world.set_block(pos, REGISTRY.blocks.get_default_state_id(&vanilla_blocks::AIR), UpdateFlags::UPDATE_CLIENTS);
            world.set_block(pos, REGISTRY.blocks.get_default_state_id(block), UpdateFlags::UPDATE_CLIENTS);
            let e = world.get_block_entity(pos).expect("a block entity");
            e.apply_components_from_item_stack(from);
            e
        };
        let mut filled = ItemStack::new(&vanilla_items::SHULKER_BOX);
        let shulker = &vanilla_blocks::SHULKER_BOX;
        let there = REGISTRY.blocks.get_default_state_id(shulker);
        let plain = entity_of(shulker, &filled);
        assert_eq!(drops("shulker_box", there, Some(&*plain)), [filled.clone()], "an empty one stacks with new ones");
        filled.set(CONTAINER, steel_registry::data_components::components::ItemContainerContents::new(vec![steel_registry::item_stack_template::ItemStackTemplate::from_stack(&ItemStack::with_count(&vanilla_items::COAL, 5)).ok()]).expect("one slot"));
        filled.set(CUSTOM_NAME, text_components::TextComponent::plain("Coal"));
        let mut lore = filled.clone();
        lore.set(LORE, Default::default());
        let full = entity_of(shulker, &lore);
        let out = drops("shulker_box", there, Some(&*full));
        assert_eq!(out.len(), 1);
        assert_eq!((out[0].get(CONTAINER), out[0].get(CUSTOM_NAME)), (filled.get(CONTAINER), filled.get(CUSTOM_NAME)));
        assert_eq!(drops("shulker_box", there, None), [ItemStack::new(&vanilla_items::SHULKER_BOX)], "no block entity: a plain one");

        let banner = entity_of(&vanilla_blocks::RED_BANNER, &ItemStack::new(&vanilla_items::RED_BANNER));
        let out = drops("red_banner", REGISTRY.blocks.get_default_state_id(&vanilla_blocks::RED_BANNER), Some(&*banner));
        assert_eq!(out, [ItemStack::new(&vanilla_items::RED_BANNER)]);
        assert!(out[0].get(BANNER_PATTERNS).is_some());

        let statue = REGISTRY.blocks.by_key(&Identifier::vanilla_static("copper_golem_statue")).expect("a statue");
        let base = REGISTRY.blocks.get_base_state_id(statue).0;
        let poses: HashSet<String> = (0..statue.state_count())
            .map(|i| BlockStateId(base + i))
            .map(|s| {
                let out = drops("copper_golem_statue", s, None);
                let copied = out[0].get(BLOCK_STATE).expect("its pose").clone();
                assert_eq!(copied.properties().len(), 1, "only what the table lists");
                assert_eq!(copied.get("copper_golem_pose"), s.get_property_str("copper_golem_pose").as_deref());
                copied.get("copper_golem_pose").unwrap().to_owned()
            })
            .collect();
        assert_eq!(poses.len(), 4);
    }

    /// Bug F15 for tall plants: with shears one half gives two short grass, once, whichever half the player breaks, though
    /// SteelMC has both halves gone by then; half a plant gives nothing.
    #[test]
    fn a_tall_plant_drops_once_from_either_half() {
        use steel_registry::vanilla_blocks::AIR;
        use steel_utils::types::UpdateFlags;
        init_globals();
        crate::behavior::init_behaviors();
        let fixture = crate::test_support::fresh_test_world("loot_tall");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, steel_utils::ChunkPos::new(0, 0));
        let (files, key) = vanilla_table("tall_grass");
        assert_eq!(files.offsets.len(), 2);
        let (lower, upper) = (state("tall_grass", &[("half", "lower")]), state("tall_grass", &[("half", "upper")]));
        let shears = ItemStack::new(&vanilla_items::SHEARS);
        let bottom = BlockPos::new(3, 64, 3);
        let top = bottom.above();
        let set = |pos, s| {
            let _ = world.set_block(pos, s, UpdateFlags::UPDATE_CLIENTS | UpdateFlags::UPDATE_KNOWN_SHAPE);
        };
        let air = REGISTRY.blocks.get_default_state_id(&AIR);
        let count = |pos: BlockPos, s: BlockStateId, player: bool| {
            with_surroundings(player, || {
                let mut rng = RandomSource::Legacy(LegacyRandom::from_seed(1));
                let mut ctx = LootContext::new(&mut rng).with_tool(&shears).with_block_state(s).with_world(world).with_origin(pos.get_center());
                files.items(&key, &mut ctx).expect("drops").iter().map(ItemStack::count).sum::<i32>()
            })
        };
        for (pos, s, other, other_state) in [(bottom, lower, top, upper), (top, upper, bottom, lower)] {
            set(bottom, lower);
            set(top, upper);
            assert_eq!(count(pos, s, false), 2, "still standing (an explosion)");
            files.before_break(world, pos);
            set(bottom, air);
            set(top, air);
            assert_eq!(count(other, other_state, false), 0, "the half that follows gives nothing");
            assert_eq!(count(pos, s, true), 2, "the half the player broke");
            assert_eq!(count(pos, s, true), 0, "remembered for one break only");
        }
    }
}
