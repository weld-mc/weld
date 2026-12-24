//! The "loot generated" event (events.md part D1, step 7c): `reg.on_loot(|ev| ...)` sees and changes the items
//! of every loot roll, vanilla tables (blocks, chests, mobs, fishing...) and mods' declared drops alike.
//!
//! Vanilla tables fire it from a hook woven `before` the final `Ok(items)` of `LootTable::get_random_items`.
//! Declared drops fire it themselves, under the block's own id, and the vanilla rolls they make inside
//! (`Rule::Like`) don't fire it again. Blocks with an `on_drops` hook fire it with what the hook returned.
//!
//! Handlers can't change the world, and must be short: the roll holds a random stream that another world
//! may be waiting for (a handler over 1 ms gets a warning). Chance comes from the roll's own random source
//! (`chance`, `between`), so seeded loot stays seeded.

use std::cell::Cell;
use std::sync::Arc;
use std::time::{Duration, Instant};

use steel_registry::item_stack::ItemStack;
use steel_utils::Identifier;
use steel_utils::random::Random as _;

use super::hooks::{Hook, Limits};
use crate::loot::{LootContext, LootResult, LootTable};

/// One stack of a roll's items, as a handler sees it.
pub struct LootItem<'a>(&'a ItemStack);

impl LootItem<'_> {
    /// The item's key, as "minecraft:diamond".
    #[must_use]
    pub fn item(&self) -> String {
        self.0.item.key.to_string()
    }
    /// Whether it's this item.
    #[must_use]
    pub fn is(&self, item: &str) -> bool {
        self.0.item.key.to_string() == item
    }
    /// How many.
    #[must_use]
    pub fn count(&self) -> i32 {
        self.0.count()
    }
}

/// What `on_loot` handlers get: a roll's table and its items, which they may change. Stacks they don't touch
/// come back exactly as they were (enchantments, potions and all).
pub struct LootEvent<'a, 'c> {
    table: &'a Identifier,
    items: &'a mut Vec<ItemStack>,
    ctx: &'a mut LootContext<'c>,
    owner: &'static str,
}

impl LootEvent<'_, '_> {
    /// The table's id, as "minecraft:chests/simple_dungeon" or "ruby:blocks/ruby_ore".
    #[must_use]
    pub fn table(&self) -> String {
        self.table.to_string()
    }
    /// What the table is for, from its id's folder: "blocks", "chests", "entities", "gameplay"...
    #[must_use]
    pub fn kind(&self) -> &str {
        self.table.path.split('/').next().unwrap_or("")
    }
    /// The items, in order.
    pub fn items(&self) -> impl Iterator<Item = LootItem<'_>> {
        self.items.iter().filter(|s| !s.is_empty()).map(LootItem)
    }
    /// Whether any stack is this item.
    #[must_use]
    pub fn has(&self, item: &str) -> bool {
        self.items().any(|i| i.is(item))
    }
    /// Adds `count` of an item (an unknown item is reported and skipped).
    pub fn add(&mut self, item: &str, count: i32) {
        self.items.extend(super::hooks::stacks(self.owner, vec![(item.to_owned(), count)]));
    }
    /// Removes every stack of an item.
    pub fn remove(&mut self, item: &str) {
        self.items.retain(|s| s.is_empty() || !LootItem(s).is(item));
    }
    /// Sets the count of every stack of an item (0 removes them).
    pub fn set_count(&mut self, item: &str, count: i32) {
        for s in self.items.iter_mut().filter(|s| s.item.key.to_string() == item) {
            s.set_count(count.max(0));
        }
        self.items.retain(|s| s.count() > 0 || s.is_empty());
    }
    /// Removes every item.
    pub fn clear(&mut self) {
        self.items.clear();
    }
    /// True with probability `p` (0 to 1), from the roll's own random source.
    pub fn chance(&mut self, p: f32) -> bool {
        self.ctx.rng.next_f32() < p
    }
    /// A whole number from `min` to `max`, both included, from the roll's own random source.
    pub fn between(&mut self, min: i32, max: i32) -> i32 {
        if max <= min { min } else { self.ctx.rng.next_i32_between(min, max) }
    }
    pub(crate) const fn owner(&self) -> &'static str {
        self.owner
    }
    pub(crate) fn stacks(&mut self) -> &mut Vec<ItemStack> {
        self.items
    }
    /// A seed for a WebAssembly handler's own random source (one number drawn from the roll's).
    pub(crate) fn seed(&mut self) -> u64 {
        self.ctx.rng.next_i64().cast_unsigned()
    }
    /// The fortune level of the tool (0 without one).
    #[must_use]
    pub fn fortune(&self) -> i32 {
        super::loot::ctx_fortune(self.ctx)
    }
}

pub(crate) type LootHandler = Arc<dyn Fn(&mut LootEvent<'_, '_>) + Send + Sync>;

thread_local! {
    /// Inside a declared roll: the vanilla tables it rolls (`Rule::Like`) don't fire the event again.
    static INSIDE_DECLARED: Cell<bool> = const { Cell::new(false) };
}

/// Marks a declared roll; reset when dropped, also on the error path.
pub(crate) struct DeclaredRoll(bool);

impl DeclaredRoll {
    pub(crate) fn start() -> Self {
        Self(INSIDE_DECLARED.with(|f| f.replace(true)))
    }
}

impl Drop for DeclaredRoll {
    fn drop(&mut self) {
        INSIDE_DECLARED.with(|f| f.set(self.0));
    }
}

/// A handler holding the roll longer than this gets a warning (another world may be waiting for the stream).
const SLOW: Duration = Duration::from_millis(1);

/// Runs every `on_loot` handler, in load order, over `items`.
pub(crate) fn fire(table: &Identifier, items: &mut Vec<ItemStack>, ctx: &mut LootContext<'_>) {
    let Some(events) = super::events::loot_handlers() else { return };
    if events.is_empty() {
        return;
    }
    for (owner, hook) in events {
        let started = Instant::now();
        match hook {
            Hook::Native(f) => {
                let mut ev = LootEvent { table, items: &mut *items, ctx: &mut *ctx, owner: owner.id() };
                owner.call("on_loot", || f(&mut ev));
            }
            Hook::Wasm(n) => {
                let mut ev = LootEvent { table, items: &mut *items, ctx: &mut *ctx, owner: owner.id() };
                owner.enter("on_loot", Limits::from_settings(), |live| super::package::call_loot(live, *n, &mut ev));
            }
        }
        let took = started.elapsed();
        if took > SLOW {
            log::warn!(
                "[Weld API] mod `{}`: an on_loot handler took {:.1} ms on \"{table}\"; loot handlers hold the roll's random stream, keep them short",
                owner.id(),
                took.as_secs_f64() * 1000.0
            );
        }
    }
}

/// Hook (`before` the final `Ok(items)` call in `LootTable::get_random_items`, `fn_args_mut`, `call_args`):
/// fires the event for a vanilla table's roll. `Some(Ok(changed))` replaces the result.
pub fn loot_generated(table: &LootTable, ctx: &mut &mut LootContext<'_>, items: &Vec<ItemStack>) -> Option<LootResult<Vec<ItemStack>>> {
    if INSIDE_DECLARED.with(Cell::get) || super::events::loot_handlers().is_none_or(<[_]>::is_empty) {
        return None;
    }
    let mut changed = items.clone();
    fire(&table.key, &mut changed, ctx);
    Some(Ok(changed))
}

/// Fires the event for a block whose drops didn't come from a table roll (an `on_drops` hook's result), with
/// a random stream of its own under the block's table id.
pub(crate) fn fire_for_block(world: &crate::world::World, table: &'static LootTable, mut items: Vec<ItemStack>) -> Vec<ItemStack> {
    if super::events::loot_handlers().is_none_or(<[_]>::is_empty) {
        return items;
    }
    let fired = world.with_loot_random(Some(table), 0, |rng| {
        let mut ctx = LootContext::new(rng).with_world(world);
        fire(&table.key, &mut items, &mut ctx);
        Ok(())
    });
    if let Err(error) = fired {
        log::error!("[Weld API] the loot event for \"{}\" couldn't run: {error}", table.key);
    }
    items
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use steel_registry::item_stack::ItemStack;
    use steel_registry::{REGISTRY, RegistryExt as _, vanilla_blocks, vanilla_items};
    use steel_utils::random::RandomSource;
    use steel_utils::random::legacy_random::LegacyRandom;
    use steel_utils::{BlockPos, Identifier};

    use super::super::events::set_test_loot;
    use super::super::hooks::{Hook, ModRef};
    use super::DeclaredRoll;
    use crate::behavior::{BlockLootContext, DefaultBlockBehavior};
    use crate::loot::{LOOT_TABLES, LootContext};

    /// Handlers that note each roll's table, and add a diamond to dirt's.
    fn noting() -> (Arc<Mutex<Vec<String>>>, super::super::events::TestLoot) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let noted = Arc::clone(&seen);
        let guard = set_test_loot(vec![(
            ModRef::of("loot_test"),
            Hook::Native(Arc::new(move |ev| {
                noted.lock().unwrap().push(ev.table());
                if ev.table() == "minecraft:blocks/dirt" {
                    ev.add("minecraft:diamond", 1);
                }
            })),
        )]);
        (seen, guard)
    }

    fn roll(table: &str) -> Vec<(String, i32)> {
        let table = LOOT_TABLES.by_key(&table.parse::<Identifier>().unwrap()).unwrap();
        let mut rng = RandomSource::Legacy(LegacyRandom::from_seed(1));
        let state = REGISTRY.blocks.get_default_state_id(&vanilla_blocks::DIRT);
        let mut ctx = LootContext::new(&mut rng).with_block_state(state);
        table.get_random_items(&mut ctx).unwrap().iter().map(|s| (s.item.key.to_string(), s.count())).collect()
    }

    #[test]
    fn a_vanilla_roll_fires_once_and_its_items_can_change() {
        crate::bootstrap::init_globals();
        let (seen, _handlers) = noting();
        let items = roll("minecraft:blocks/dirt");
        assert_eq!(items, [("minecraft:dirt".to_owned(), 1), ("minecraft:diamond".to_owned(), 1)]);
        assert_eq!(*seen.lock().unwrap(), ["minecraft:blocks/dirt"], "one call per roll");
    }

    #[test]
    fn a_declared_roll_fires_once_under_the_blocks_id_and_its_like_rolls_dont() {
        crate::bootstrap::init_globals();
        let (seen, _handlers) = noting();
        // Inside a declared roll, the vanilla table it rolls doesn't fire.
        {
            let _roll = DeclaredRoll::start();
            roll("minecraft:blocks/dirt");
        }
        assert!(seen.lock().unwrap().is_empty());
        roll("minecraft:blocks/dirt");
        assert_eq!(seen.lock().unwrap().len(), 1, "reset when the declared roll ends");
        seen.lock().unwrap().clear();
        // A woven mod's block: its declared drops fire the event under its own id.
        let ore = REGISTRY.blocks.by_key(&Identifier::new("example_gems", "ruby_ore")).unwrap();
        let fixture = crate::test_support::fresh_test_world("loot_declared");
        let pickaxe = ItemStack::new(&vanilla_items::IRON_PICKAXE);
        let hooks = super::super::hooks::BlockHooks { owner: ModRef::of("example_gems"), on: super::super::hooks::HookSet::default(), keeps: false, holds: false, two_high: false };
        let adapter = super::super::adapter::ModBlockBehavior::new(Box::new(DefaultBlockBehavior::new(ore)), hooks);
        let context = BlockLootContext::new(&fixture.world, BlockPos::new(0, 64, 0)).with_tool(&pickaxe);
        adapter.get_drops(REGISTRY.blocks.get_default_state_id(ore), &context).unwrap();
        assert_eq!(*seen.lock().unwrap(), ["example_gems:blocks/ruby_ore"]);
    }

    #[test]
    fn untouched_stacks_come_back_as_they_were() {
        crate::bootstrap::init_globals();
        let _handlers = set_test_loot(vec![(ModRef::of("loot_test_keep"), Hook::Native(Arc::new(|ev| ev.add("minecraft:stick", 1))))]);
        let mut sword = ItemStack::new(&vanilla_items::DIAMOND_SWORD);
        sword.set_enchantments(&[(Identifier::vanilla("sharpness".to_owned()), 3)], false);
        let mut items = vec![sword.clone()];
        let mut rng = RandomSource::Legacy(LegacyRandom::from_seed(1));
        let mut ctx = LootContext::new(&mut rng);
        super::fire(&Identifier::vanilla("chests/test".to_owned()), &mut items, &mut ctx);
        assert_eq!(items[0], sword);
        assert_eq!(items.len(), 2);
    }
}
