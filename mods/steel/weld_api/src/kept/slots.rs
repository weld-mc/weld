//! The slot calls of `Kept` and of a WebAssembly hook's `KeptCopy`, over plain stacks, so the two forms can't differ.
//!
//! A name is one slot or a grid (`.slots("items", ..)`), so each call works on a range of slots, in order: putting in
//! goes on stacks of the same item first, then into empty slots, as vanilla does.

use std::ops::Range;

use steel_registry::item_stack::ItemStack;
use steel_registry::recipe::{SingleItemRecipeInput, vanilla_recipe_types};
use steel_registry::{REGISTRY, RegistryExt as _, TaggedRegistryExt as _};
use steel_utils::Identifier;

use super::KeptLayout;
use crate::behavior::ITEM_BEHAVIORS;
use crate::inventory::container::Container;
use crate::inventory::fuel_values::VANILLA_FUEL_VALUES;
use crate::mods::weld_api::hooks::Hand;
use crate::mods::weld_api::menus::Accepts;
use crate::player::player_inventory::PlayerInventory;

/// Whether an item may go inside a block or item that holds items: not shulker boxes and the like (bug F13).
pub(crate) fn may_nest(stack: &ItemStack) -> bool {
    ITEM_BEHAVIORS.get_behavior(stack.item()).can_fit_inside_container_items()
}

/// Whether what a slot accepts lets this stack in.
pub(crate) fn accepts(rule: &Accepts, stack: &ItemStack) -> bool {
    match rule {
        Accepts::Anything => true,
        Accepts::Nothing => false,
        Accepts::Item(id) => stack.item.key == *id,
        Accepts::Tag(tag) => REGISTRY.items.is_in_tag(stack.item, tag),
    }
}

pub(crate) fn same_stack(a: &ItemStack, b: &ItemStack) -> bool {
    a.count() == b.count() && ItemStack::is_same_item_same_components(a, b)
}

/// Puts as much of `stack` as fits in the slots of `order`: on stacks of the same first, then in empty ones.
pub(crate) fn fill(slots: &mut [ItemStack], order: impl Iterator<Item = usize> + Clone, stack: &mut ItemStack) {
    let max = stack.max_stack_size();
    for empty in [false, true] {
        for i in order.clone() {
            if stack.is_empty() {
                return;
            }
            let slot = &mut slots[i];
            if slot.is_empty() != empty {
                continue;
            }
            if empty {
                *slot = stack.split(stack.count().min(max));
            } else if ItemStack::is_same_item_same_components(slot, stack) {
                let n = stack.count().min(max - slot.count()).max(0);
                slot.grow(n);
                stack.shrink(n);
            }
        }
    }
}

/// `n` of an item by its name.
fn made(item: &str, n: i32) -> Result<ItemStack, String> {
    let found = item.parse::<Identifier>().ok().and_then(|id| REGISTRY.items.by_key(&id));
    Ok(ItemStack::with_count(found.ok_or_else(|| format!("\"{item}\" is not an item"))?, n))
}

impl KeptLayout {
    /// Whether a mod may put this stack in at all (`accepts` is for players and other blocks).
    pub(crate) fn takes(&self, stack: &ItemStack) -> bool {
        !self.holds || may_nest(stack)
    }

    /// What's in the slots: their first stack.
    pub(super) fn item(&self, slots: &[ItemStack], at: Range<usize>) -> ItemStack {
        slots[at].iter().find(|s| !s.is_empty()).cloned().unwrap_or_else(ItemStack::empty)
    }

    pub(super) fn count(&self, slots: &[ItemStack], at: Range<usize>) -> i32 {
        slots[at].iter().map(ItemStack::count).sum()
    }

    pub(super) fn remove(&self, slots: &mut [ItemStack], at: Range<usize>, n: i32) -> i32 {
        let mut left = n.max(0);
        for s in &mut slots[at] {
            left -= s.split(left).count();
        }
        n.max(0) - left
    }

    /// Returns how many didn't fit.
    pub(super) fn insert(&self, slots: &mut [ItemStack], at: Range<usize>, item: &str, n: i32) -> Result<i32, String> {
        Ok(self.insert_stack(slots, at, made(item, n.max(0))?))
    }

    /// Returns how many didn't fit.
    pub(super) fn insert_stack(&self, slots: &mut [ItemStack], at: Range<usize>, mut stack: ItemStack) -> i32 {
        if self.takes(&stack) {
            fill(slots, at, &mut stack);
        }
        stack.count()
    }

    /// Sets or removes a value of what `item` answers; whether that changed it.
    pub(super) fn put_value(&self, slots: &mut [ItemStack], at: Range<usize>, key: &str, value: Option<&[u8]>) -> Result<bool, String> {
        let Some(stack) = slots[at].iter_mut().find(|s| !s.is_empty()) else { return Ok(false) };
        super::super::values::put(stack, key, value).map_err(|why| format!("item data `{key}` isn't set: {why}"))
    }

    /// All `n` or none of them.
    pub(super) fn move_items(&self, slots: &mut [ItemStack], from: Range<usize>, to: Range<usize>, n: i32) -> bool {
        if from == to || n <= 0 {
            return n == 0;
        }
        let mut after = slots.to_vec();
        let mut left = n;
        for i in from {
            let mut stack = after[i].split(left);
            left -= stack.count();
            fill(&mut after, to.clone(), &mut stack);
            if !stack.is_empty() {
                return false;
            }
        }
        if left > 0 {
            return false;
        }
        slots.clone_from_slice(&after);
        true
    }

    /// Takes `n` and makes `m` of `item`, both or neither.
    pub(super) fn convert(&self, slots: &mut [ItemStack], from: Range<usize>, n: i32, to: Range<usize>, item: &str, m: i32) -> Result<bool, String> {
        let stack = made(item, m.max(0))?;
        if n < 0 || m < 0 || self.count(slots, from.clone()) < n || !self.takes(&stack) {
            return Ok(false);
        }
        let mut after = slots.to_vec();
        self.remove(&mut after, from, n);
        if self.insert(&mut after, to, item, m)? > 0 {
            return Ok(false);
        }
        slots.clone_from_slice(&after);
        Ok(true)
    }

    /// Moves up to `n` of what the player holds into the slots, as far as they accept it; returns how many moved.
    pub(super) fn put_held(&self, slots: &mut [ItemStack], to: Range<usize>, purse: &mut Purse, n: i32) -> i32 {
        let held = &purse.items[purse.hand];
        let mut stack = held.copy_with_count(held.count().min(n.max(0)));
        if stack.is_empty() || !self.takes(&stack) {
            return 0;
        }
        let offered = stack.count();
        let taking: Vec<usize> = to.filter(|&i| accepts(&self.slots[i].accepts, &stack)).collect();
        fill(slots, taking.into_iter(), &mut stack);
        let moved = offered - stack.count();
        if !purse.creative {
            purse.items[purse.hand].shrink(moved);
        }
        moved
    }

    /// Moves up to `n` items from the slots to the player, as far as they fit; returns how many moved.
    pub(super) fn give(&self, slots: &mut [ItemStack], from: Range<usize>, purse: &mut Purse, n: i32) -> i32 {
        let mut left = n.max(0);
        for s in &mut slots[from] {
            let whole = s.clone();
            let mut stack = s.split(left);
            let taken = stack.count();
            purse.add(&mut stack);
            left -= taken - stack.count();
            if !stack.is_empty() {
                *s = whole.copy_with_count(whole.count() - (taken - stack.count()));
                break;
            }
        }
        n.max(0) - left
    }
}

/// A player's inventory, for `put_held` and `give`: a copy, put back when the call (or the package's hook) is done.
#[derive(Clone)]
pub(crate) struct Purse {
    items: Vec<ItemStack>,
    selected: usize,
    /// The slot of the hand it's about.
    hand: usize,
    /// Creative mode: the hand keeps its items.
    creative: bool,
}

impl Purse {
    pub(super) fn of(inventory: &PlayerInventory, hand: Hand, creative: bool) -> Self {
        let selected = usize::from(inventory.get_selected_slot());
        let hand = if hand == Hand::Main { selected } else { PlayerInventory::SLOT_OFFHAND };
        Self { items: inventory.items().to_vec(), selected, hand, creative }
    }

    /// As vanilla's `Inventory.add`: on the held stacks first, then any other, then in the first empty slot.
    fn add(&mut self, stack: &mut ItemStack) {
        let on_held = [self.selected, PlayerInventory::SLOT_OFFHAND].into_iter().filter(|&i| !self.items[i].is_empty()).collect::<Vec<_>>();
        fill(&mut self.items, on_held.into_iter(), stack);
        fill(&mut self.items, 0..PlayerInventory::INVENTORY_SIZE, stack);
    }

    pub(super) fn put_back(self, inventory: &mut PlayerInventory) {
        for (i, stack) in self.items.into_iter().enumerate() {
            if !same_stack(inventory.get_item(i), &stack) {
                inventory.with_item_mut(i, |s| *s = stack);
            }
        }
    }
}

/// What an item becomes in a furnace or on a campfire (`ctx.cooked`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cooked {
    /// The item it becomes, as "minecraft:iron_ingot".
    pub item: String,
    /// How many of them.
    pub count: i32,
    /// How long it takes, in ticks.
    pub ticks: i32,
}

/// What the recipes of `how` make of a stack: "smelting", "blasting", "smoking" or "campfire_cooking".
pub(crate) fn cooked(how: &str, stack: &ItemStack) -> Result<Option<Cooked>, String> {
    // SteelMC's blast furnace and smoker take half their recipes' time.
    let (recipes, part) = match how.trim_start_matches("minecraft:") {
        "smelting" => (&vanilla_recipe_types::SMELTING, 1),
        "blasting" => (&vanilla_recipe_types::BLASTING, 2),
        "smoking" => (&vanilla_recipe_types::SMOKING, 2),
        "campfire_cooking" => (&vanilla_recipe_types::CAMPFIRE_COOKING, 1),
        _ => return Err(format!("cooked: \"{how}\" is not smelting, blasting, smoking or campfire_cooking")),
    };
    if stack.is_empty() {
        return Ok(None);
    }
    let found = REGISTRY.recipes.find_match(recipes, &SingleItemRecipeInput::new(stack.copy_with_count(1)));
    Ok(found.map(|r| {
        let made = r.data().result.create();
        Cooked { item: made.item.key.to_string(), count: made.count(), ticks: r.data().cooking_time / part }
    }))
}

/// How long a stack's item burns in a furnace, in ticks; 0 when it's no fuel.
pub(crate) fn fuel_ticks(stack: &ItemStack) -> i32 {
    if stack.is_empty() { 0 } else { VANILLA_FUEL_VALUES.burn_duration(stack.item()) }
}
