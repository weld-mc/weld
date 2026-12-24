//! Changing other blocks' drops (events.md D2, D3; step 7d): `reg.change_drops(block, loot)` on a block the
//! mod doesn't own (vanilla's or another mod's), and `reg.blocks().with_tag(..).each(..)`, which runs at the
//! end of registration over every block, so a mod loaded later gets the rule too.
//!
//! Changes apply in load order, each wrapping the drops so far: `Loot::current()` is the block's drops as
//! they stand (vanilla's own, or what its mod declared). Two mods that both replace a block's drops without
//! `current()` stop the server, naming both. A changed vanilla block's behaviour is wrapped in Weld's adapter
//! (`wrap_changed_behavior`, `changed_defaults`), so its declared drops decide, with every other method its
//! own.

use std::collections::HashMap;

use steel_registry::blocks::BlockRef;
use steel_registry::{RegistryEntry as _, RegistryExt as _, TaggedRegistryExt as _};
use steel_utils::Identifier;

use super::loot::{Declared, Loot, Tier};
use super::{Registrar, hooks};
use crate::behavior::{BlockBehavior, BlockBehaviorRegistry, DefaultBlockBehavior};

/// A block of any mod or of vanilla, as `blocks().each` hands it over.
#[derive(Debug, Clone)]
pub struct OtherBlock {
    block: BlockRef,
    tier: Option<Tier>,
}

impl OtherBlock {
    /// Its id, as "minecraft:gold_ore".
    #[must_use]
    pub fn key(&self) -> String {
        self.block.key.to_string()
    }
    /// Its name without the mod id, as "gold_ore".
    #[must_use]
    pub fn name(&self) -> String {
        self.block.key.path.to_string()
    }
    /// The tool tier it needs to drop anything (`None` for a block any tool, or a hand, mines).
    #[must_use]
    pub const fn tier(&self) -> Option<Tier> {
        self.tier
    }
}

/// What `change_drops` takes: an `OtherBlock` or a block id.
pub trait BlockName {
    fn block_key(&self) -> String;
}
impl BlockName for &OtherBlock {
    fn block_key(&self) -> String {
        self.key()
    }
}
impl BlockName for &str {
    fn block_key(&self) -> String {
        (*self).to_owned()
    }
}
impl BlockName for String {
    fn block_key(&self) -> String {
        self.clone()
    }
}

/// `reg.blocks()`: which blocks an `each` goes through.
pub struct Blocks<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    tag: Option<String>,
}

impl Blocks<'_, '_> {
    /// Only blocks with this tag, as "c:ores".
    #[must_use]
    pub fn with_tag(mut self, tag: &str) -> Self {
        self.tag = Some(tag.to_owned());
        self
    }
    /// Runs `f` for each block, at the end of registration (after every mod's `register`), with the
    /// registrar open: it may register items and change drops, not register blocks.
    pub fn each(self, f: impl Fn(&mut Registrar<'_>, &OtherBlock) + Send + Sync + 'static) {
        let owner = self.reg.owner;
        self.reg.note_order();
        self.reg.late.push(Late { owner, tag: self.tag, run: LateRun::Native(Box::new(f)) });
    }
}

pub(crate) type EachFn = Box<dyn Fn(&mut Registrar<'_>, &OtherBlock) + Send + Sync>;

/// One `each`, run in the late pass.
pub(crate) struct Late {
    pub(crate) owner: &'static str,
    pub(crate) tag: Option<String>,
    pub(crate) run: LateRun,
}

pub(crate) enum LateRun {
    Native(EachFn),
    /// A package's `each` handler number.
    Wasm(u32),
}

/// One `change_drops`, applied after the late pass.
pub(crate) struct Change {
    pub(crate) owner: &'static str,
    pub(crate) block: String,
    pub(crate) loot: Loot,
}

impl<'a> Registrar<'a> {
    /// Goes through blocks (vanilla and every mod's) at the end of registration: `.with_tag(..).each(..)`.
    pub fn blocks(&mut self) -> Blocks<'_, 'a> {
        Blocks { reg: self, tag: None }
    }

    /// Changes the drops of a block this mod doesn't own (vanilla's or another mod's); `Loot::current()` is
    /// its drops as they stand. Applied once every mod has registered, in load order.
    pub fn change_drops(&mut self, block: impl BlockName, loot: Loot) {
        let owner = self.owner;
        self.note_order();
        self.changes.push(Change { owner, block: block.block_key(), loot });
    }

    /// Changes any other loot table, vanilla's or a mod's: chests, mobs, fishing and so on. `Loot::current()` is what it
    /// gives as it stands: `reg.change_loot("minecraft:chests/simple_dungeon", Loot::current().chance(0.3, |l|
    /// l.item("ruby:ruby")))`. For a mob, an enchantment's level is the one on its attacker's weapon.
    pub fn change_loot(&mut self, table: &str, loot: Loot) {
        let owner = self.owner;
        self.loot_changes.push((owner, table.to_owned(), loot));
    }

    /// Keeps this screen's slots and bars in a vanilla block, every one of them: using it opens the screen, its items are saved, drop when
    /// it's broken, and hoppers and comparators work with it. `reg.keep_in("minecraft:bookshelf", shelf)`. Not a block that keeps something
    /// itself, as a chest, nor one in two parts, as a door; and take one players put down, not one the land is made of.
    pub fn keep_in(&mut self, block: &str, menu: super::menus::ModMenu) {
        super::kept::keep_in(self, block, menu);
    }

    /// Records the current mod's place in load order the first time it changes drops or goes through blocks
    /// (both happen in `register`, in load order), so changes apply in that order even when one mod's come
    /// from the late pass and another's straight from `register`.
    pub(crate) fn note_order(&mut self) {
        if !self.change_order.contains(&self.owner) {
            self.change_order.push(self.owner);
        }
    }

    /// The blocks an `each` goes through, in id order.
    fn each_blocks(&self, tag: Option<&str>) -> Result<Vec<OtherBlock>, String> {
        let tag = match tag {
            Some(t) => {
                let id = t.parse::<Identifier>().ok().filter(|id| self.registry.blocks.tag_keys().any(|k| k == id));
                Some(id.ok_or_else(|| format!("`blocks().with_tag(\"{t}\")`: there is no block tag \"{t}\""))?)
            }
            None => None,
        };
        let blocks = &self.registry.blocks;
        Ok(blocks
            .iter()
            .map(|(_, b)| b)
            .filter(|b| tag.as_ref().is_none_or(|t| blocks.is_in_tag(b, t)))
            .map(|block| {
                let has = |t: &str| t.parse::<Identifier>().is_ok_and(|t| blocks.is_in_tag(block, &t));
                let tier = block.config.requires_correct_tool_for_drops.then(|| {
                    [Tier::Netherite, Tier::Diamond, Tier::Iron, Tier::Stone]
                        .into_iter()
                        .find(|t| t.needs_tag().is_some_and(has))
                        .unwrap_or(Tier::Wood)
                });
                OtherBlock { block, tier }
            })
            .collect())
    }
}

/// The late pass: every mod's `each` (woven mods, then packages, each in load order; blocks by id), then
/// every drops change in the order made. Called by `register_all` after every mod has registered.
pub(crate) fn run_late(reg: &mut Registrar<'_>) {
    let blocks_before = reg.out.blocks.len();
    reg.settings.late = true;
    for late in std::mem::take(&mut reg.late) {
        let blocks = match reg.each_blocks(late.tag.as_deref()) {
            Ok(b) => b,
            Err(e) => {
                reg.owner = late.owner;
                reg.error(e);
                continue;
            }
        };
        reg.owner = late.owner;
        for block in &blocks {
            match &late.run {
                LateRun::Native(f) => {
                    if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(reg, block))) {
                        let message = super::panic_message(&*payload);
                        reg.error(format_args!("`blocks().each` panicked on \"{}\": {message}", block.key()));
                        break;
                    }
                }
                LateRun::Wasm(n) => super::package::run_each(reg, *n, block),
            }
        }
        if !reg.late.is_empty() {
            reg.late.clear();
            reg.error("`blocks().each` was called inside a `blocks().each`; call it from `register`");
        }
        if reg.out.blocks.len() != blocks_before {
            reg.error("`blocks().each` registered a block; it may register items and change drops, not add blocks");
            return;
        }
    }
    apply_changes(reg);
}

fn apply_changes(reg: &mut Registrar<'_>) {
    // Who replaced each block's drops without `current()`, to name both when a second mod does too.
    // A data file overriding a block's table replaces its drops too (api.md 9a-3).
    let mut replaced: HashMap<usize, &'static str> = std::mem::take(&mut reg.loot_replaced);
    let mut changes = std::mem::take(&mut reg.changes);
    let rank = |owner| reg.change_order.iter().position(|o| *o == owner).unwrap_or(usize::MAX);
    changes.sort_by_key(|c| rank(c.owner)); // stable: one mod's changes keep their order
    for change in changes {
        reg.owner = change.owner;
        let block = change.block.parse::<Identifier>().ok().and_then(|id| reg.registry.blocks.by_key(&id));
        let Some(block) = block else {
            reg.error(format_args!("`change_drops(\"{}\")`: there is no such block", change.block));
            continue;
        };
        let id = block.id();
        if !change.loot.uses_current() {
            if let Some(&earlier) = replaced.get(&id).filter(|&&m| m != change.owner) {
                reg.error(format_args!(
                    "mods `{earlier}` and `{}` both replace the drops of \"{}\" without `Loot::current()`; one of them must keep the drops as they stand",
                    change.owner, block.key
                ));
                continue;
            }
            replaced.insert(id, change.owner);
        }
        match id.checked_sub(reg.out.vanilla_blocks) {
            Some(i) => {
                let declared = &mut reg.out.drops[i];
                if declared.owner == change.owner {
                    reg.error(format_args!("`change_drops(\"{}\")` on the mod's own block: use `.drops(..)` there", block.key));
                    continue;
                }
                declared.change(change.loot);
            }
            None => {
                let current = reg.out.changed.remove(&id).map_or_else(|| Loot::like(&block.key.to_string()), |d| d.loot);
                let table = block.config.loot_table.cloned().unwrap_or_else(|| Identifier::vanilla(format!("blocks/{}", block.key.path)));
                reg.out.changed.insert(id, Declared::new(Some(change.loot.with_current(current)), table, change.owner));
            }
        }
    }
}

/// Hook (`head` on `BlockBehaviorRegistry::set_behavior`): a changed vanilla block's incoming behaviour is
/// wrapped in Weld's adapter, so its declared drops decide, or it keeps a screen (`keep_in`); every other method stays the block's own.
pub fn wrap_changed_behavior(_registry: &mut BlockBehaviorRegistry, block: &mut BlockRef, behavior: &mut Box<dyn BlockBehavior>) -> Option<()> {
    let r = super::registered()?;
    let kept = r.kept.get(&block.id()).filter(|_| block.id() < r.vanilla_blocks);
    let owner = r.changed.get(&block.id()).map(|c| c.owner).or_else(|| kept.map(super::kept::KeptBlock::owner))?;
    let inner = std::mem::replace(behavior, Box::new(DefaultBlockBehavior::new(block)));
    let hooks = hooks::BlockHooks { owner: hooks::ModRef::of(owner), on: hooks::HookSet::default(), keeps: kept.is_some(), holds: false, two_high: false };
    *behavior = Box::new(super::adapter::ModBlockBehavior::around_vanilla(inner, hooks));
    None
}

/// Hook (`tail` on `BlockBehaviorRegistry::new`): the changed vanilla blocks' default behaviours are set
/// again, so `wrap_changed_behavior` wraps them (vanilla's own `set_behavior` calls replace them later
/// for the blocks it has behaviours for, and are wrapped the same way).
pub fn changed_defaults(registry: &mut BlockBehaviorRegistry) {
    let Some(r) = super::registered() else { return };
    let mut ids: Vec<usize> = r.changed.keys().chain(r.kept.keys().filter(|id| **id < r.vanilla_blocks)).copied().collect();
    ids.sort_unstable();
    ids.dedup();
    for id in ids {
        if let Some(block) = steel_registry::REGISTRY.blocks.by_id(id) {
            registry.set_behavior(block, Box::new(DefaultBlockBehavior::new(block)));
        }
    }
}

/// What the test mod's `each` saw: (block name, tier), in order.
#[cfg(test)]
pub(crate) static TEST_EACH_SAW: std::sync::Mutex<Vec<(String, Option<Tier>)>> = std::sync::Mutex::new(Vec::new());

/// A test mod changing vanilla blocks (only deepslate ores, which SteelMC's own tests don't break): the
/// ore-pieces rule on deepslate gold ore, a stick added to deepslate diamond ore, and an `each` over `c:ores`.
#[cfg(test)]
pub(crate) fn register_test_changes(reg: &mut Registrar<'_>) {
    use super::loot::{all, correct_tool, tool_tag, tool_tier};
    reg.owner = "test_changes";
    reg.change_drops(
        "minecraft:deepslate_gold_ore",
        Loot::new()
            .when(correct_tool(), |l| l.preset(Loot::current()))
            .when(all([tool_tag("minecraft:pickaxes"), tool_tier(Tier::Stone)]), |l| l.item("minecraft:gold_nugget")),
    );
    // `current()` keeps vanilla's tool rule for vanilla's drops only: the stick drops with any tool.
    reg.change_drops("minecraft:deepslate_diamond_ore", Loot::current().item("minecraft:stick"));
    reg.change_loot("minecraft:chests/spawn_bonus_chest", Loot::current().item("minecraft:stick").count(63));
    reg.blocks().with_tag("c:ores").each(|_, ore| {
        TEST_EACH_SAW.lock().unwrap().push((ore.name(), ore.tier()));
    });
}

#[cfg(test)]
mod tests {
    use steel_registry::item_stack::ItemStack;
    use steel_registry::{REGISTRY, Registry, RegistryEntry as _, RegistryExt as _, vanilla_blocks, vanilla_items};
    use steel_utils::BlockPos;

    use super::super::loot::{self, Loot, Tier};
    use super::super::{Registrar, registered};
    use crate::behavior::{BLOCK_BEHAVIORS, BlockLootContext};

    fn drops(block: steel_registry::blocks::BlockRef, tool: &ItemStack) -> Vec<(String, i32)> {
        let fixture = crate::test_support::fresh_test_world("changed_drops");
        let state = REGISTRY.blocks.get_default_state_id(block);
        let context = BlockLootContext::new(&fixture.world, BlockPos::new(0, 64, 0)).with_tool(tool);
        loot::mark_player_mined();
        let items = BLOCK_BEHAVIORS.get_behavior(block).get_drops(state, &context).unwrap_or_default();
        items.iter().filter(|i| i.count() > 0).map(|i| (i.item.key.to_string(), i.count())).collect()
    }

    fn names(list: &[(String, i32)]) -> Vec<&str> {
        list.iter().map(|(i, _)| i.as_str()).collect()
    }

    #[test]
    fn a_changed_vanilla_block_gets_the_adapter_and_current_is_vanillas_drops() {
        crate::bootstrap::init_globals();
        let ore = &vanilla_blocks::DEEPSLATE_GOLD_ORE;
        // The right tier: vanilla's own drops, through `current()`, on the roll's own random source.
        assert_eq!(names(&drops(ore, &ItemStack::new(&vanilla_items::IRON_PICKAXE))), ["minecraft:raw_gold"]);
        // One tier too low: the piece; by hand: nothing.
        assert_eq!(names(&drops(ore, &ItemStack::new(&vanilla_items::STONE_PICKAXE))), ["minecraft:gold_nugget"]);
        assert!(drops(ore, &ItemStack::empty()).is_empty());
    }

    #[test]
    fn current_keeps_vanillas_tool_rule() {
        crate::bootstrap::init_globals();
        let ore = &vanilla_blocks::DEEPSLATE_DIAMOND_ORE;
        assert_eq!(names(&drops(ore, &ItemStack::empty())), ["minecraft:stick"], "no diamond by hand; the unconditioned stick drops");
        assert_eq!(names(&drops(ore, &ItemStack::new(&vanilla_items::IRON_PICKAXE))), ["minecraft:diamond", "minecraft:stick"]);
    }

    #[test]
    fn unchanged_vanilla_blocks_keep_their_tool_rule() {
        crate::bootstrap::init_globals();
        let state = |b| REGISTRY.blocks.get_default_state_id(b);
        assert!(loot::requires_correct_tool(state(&vanilla_blocks::STONE)), "stone by hand still drops nothing");
        assert!(!loot::requires_correct_tool(state(&vanilla_blocks::DEEPSLATE_GOLD_ORE)), "the changed ore's loot decides");
    }

    #[test]
    fn each_goes_through_the_tagged_blocks_in_id_order_with_their_tiers() {
        crate::bootstrap::init_globals();
        let saw = super::TEST_EACH_SAW.lock().unwrap().clone();
        assert!(saw.len() >= 19, "{saw:?}");
        assert!(saw.contains(&("deepslate_gold_ore".to_owned(), Some(Tier::Iron))));
        assert!(saw.contains(&("coal_ore".to_owned(), Some(Tier::Wood))));
        assert!(saw.contains(&("ancient_debris".to_owned(), Some(Tier::Diamond))));
        // vanilla's, then mods' (Example Gems' ruby ore): ids follow
        let id = |n: &str| ["minecraft", "example_gems"].iter().find_map(|ns| REGISTRY.blocks.by_key(&steel_utils::Identifier::new((*ns).to_owned(), n.to_owned()))).unwrap().id();
        let ids: Vec<usize> = saw.iter().map(|(n, _)| id(n)).collect();
        assert!(saw.iter().any(|(n, t)| n == "ruby_ore" && *t == Some(Tier::Iron)), "a mod's ore tagged c:ores");
        assert!(ids.is_sorted(), "id order");
        assert!(registered().unwrap().changed.contains_key(&vanilla_blocks::DEEPSLATE_GOLD_ORE.id()));
    }

    #[test]
    fn two_mods_replacing_drops_without_current_stop_with_both_named() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.owner = "replacer_a";
        reg.change_drops("minecraft:dirt", Loot::nothing());
        reg.owner = "replacer_b";
        reg.change_drops("minecraft:dirt", Loot::itself());
        reg.owner = "keeper_c";
        reg.change_drops("minecraft:dirt", Loot::current().item("minecraft:stick"));
        reg.change_drops("minecraft:no_such_block", Loot::nothing());
        super::run_late(&mut reg);
        assert_eq!(reg.errors.len(), 2, "{:?}", reg.errors);
        assert!(reg.errors[0].contains("replacer_a") && reg.errors[0].contains("replacer_b"), "{:?}", reg.errors);
        assert!(reg.errors[1].contains("no_such_block"));
    }

    #[test]
    fn a_wrong_tool_break_of_a_changed_block_skips_the_stat_hunger_and_player_destroy() {
        crate::bootstrap::init_globals();
        let ore = REGISTRY.blocks.get_default_state_id(&vanilla_blocks::DEEPSLATE_GOLD_ORE);
        let stone = REGISTRY.blocks.get_default_state_id(&vanilla_blocks::STONE);
        let ran = || loot::unless_wrong_tool(|| 1);
        loot::tool_judged(&(), &ore, &mut false);
        assert_eq!(ran(), 0, "skipped with the wrong tool");
        assert!(loot::wrong_tool(), "still set for the experience, after the drops");
        loot::destroy_block_ended(&(), &mut ());
        assert_eq!(ran(), 1, "cleared when destroy_block returns");
        loot::tool_judged(&(), &ore, &mut true);
        assert_eq!(ran(), 1, "the right tool counts");
        loot::tool_judged(&(), &ore, &mut false);
        loot::tool_judged(&(), &stone, &mut false);
        assert_eq!(ran(), 1, "an unchanged block is vanilla's: always written, never set");
        loot::destroy_block_ended(&(), &mut ());
    }
}
