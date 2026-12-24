//! Items that hold an inventory (step9m.md §1): `reg.item("pouch").keeps(menu)`, and the items of blocks that keep theirs (`.opens_in_hand()`).
//!
//! **The stack is what counts, and an open screen only a view of it.** The screen's slots are a container of its own, which at every moment
//! between two things that happen to the player says the same as the stack in the bag's place:
//!
//! - before a click, a hook and every tick the stack is looked at (`look`): changed by anyone since, it's read again; no such bag there any
//!   more, the click is refused and the screen closes;
//! - after a click and after a hook the slots are written to it (`write`), under the locks that saw the change.
//!
//! So a bag needs no mark: of two alike that change places, either is what the screen shows. And a bag doesn't go in a bag (`may_nest`), so no
//! click both changes the slots and moves the bag.

use std::sync::{Arc, Mutex};

use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_registry::data_components::vanilla_components::{CONTAINER, CUSTOM_DATA, CUSTOM_NAME, MAX_STACK_SIZE};
use steel_registry::data_components::{CustomData, ItemContainerContents};
use steel_registry::item_stack::ItemStack;
use steel_registry::item_stack_template::ItemStackTemplate;
use steel_registry::items::ItemRef;
use steel_registry::{RegistryEntry as _, RegistryExt as _};
use steel_utils::Identifier;
use steel_utils::types::InteractionHand;
use text_components::TextComponent;

use super::slots::{accepts, fill, same_stack};
use super::{HELD_KEY, KeptBlock, KeptLayout};
use crate::behavior::ItemBehavior;
use crate::entity::Entity as _;
use crate::inventory::container::{Container as _, SimpleContainer};
use crate::inventory::lock::{ContainerLockGuard, ContainerRef};
use steel_utils::locks::IntoShared as _;
use crate::mods::weld_api::menus::{self, ModMenu};
use crate::mods::weld_api::worn::{self, WornStore};
use crate::mods::weld_api::{Registrar, lock, values, worn_code};
use crate::player::Player;
use crate::player::player_inventory::{PlayerInventory, Prediction};

/// An item that opens in the hand.
#[derive(Debug, Clone)]
pub(crate) struct BagDef {
    pub(crate) layout: Arc<KeptLayout>,
    /// An item of its own; a block's item says so with its block.
    pub(crate) own: Option<Identifier>,
    /// Its screen, by number.
    pub(crate) menu: usize,
    /// The name players see.
    name: TextComponent,
}

/// What an item holds, by its layout.
pub(crate) struct Contents {
    pub(super) items: Vec<ItemStack>,
    pub(super) numbers: Vec<i32>,
    pub(super) signal: i32,
    /// Of slots it no longer has, by their names.
    pub(super) leftovers: Vec<(String, ItemStack)>,
}

/// Reads what a block or bag put on its item.
pub(super) fn read(layout: &KeptLayout, contents: &ItemContainerContents, custom: Option<&CustomData>) -> Contents {
    let data = custom.and_then(|c| c.as_compound().compound(HELD_KEY));
    // By name, where the item says (an item from a command doesn't): the mod may have reordered its slots since.
    let names: Vec<String> = data.and_then(|d| d.list("slots")).and_then(|l| l.strings()).into_iter().flatten().map(|s| s.to_string()).collect();
    let mut items = vec![ItemStack::empty(); layout.slots.len()];
    let mut leftovers = Vec::new();
    for (i, stack) in contents.items().iter().enumerate().filter_map(|(i, t)| Some((i, t.as_ref()?.create()))) {
        let slot = names.get(i).map_or_else(|| layout.slots.get(i).map(|s| s.name.clone()).unwrap_or_default(), Clone::clone);
        match layout.slots.iter().position(|s| s.name == slot) {
            Some(at) if items[at].is_empty() => items[at] = stack,
            _ => leftovers.push((slot, stack)),
        }
    }
    let saved = data.and_then(|d| d.compound("numbers"));
    let numbers = layout.numbers.iter().map(|n| saved.and_then(|c| c.int(&n.name)).unwrap_or(0).clamp(0, n.max)).collect();
    let signal = data.and_then(|d| d.int("signal")).map_or(-1, |n| n.clamp(0, 15));
    Contents { items, numbers, signal, leftovers }
}

fn read_stack(layout: &KeptLayout, stack: &ItemStack) -> Contents {
    let empty = ItemContainerContents::empty();
    read(layout, stack.get(CONTAINER).unwrap_or(&empty), stack.get(CUSTOM_DATA))
}

/// Puts what a bag holds on its stack, and leaves the rest of the stack alone: its name, its values. Emptied, it's as one that never held
/// anything, so empty crates stack.
fn put(layout: &KeptLayout, items: &[ItemStack], numbers: &[i32], signal: i32, stack: &mut ItemStack) {
    let mut custom = stack.get(CUSTOM_DATA).map(CustomData::copy_tag).unwrap_or_default();
    custom.remove(HELD_KEY);
    if items.iter().all(ItemStack::is_empty) && numbers.iter().all(|n| *n == 0) && signal < 0 {
        stack.clear(CONTAINER);
        stack.clear(MAX_STACK_SIZE);
        values::set_custom(stack, custom);
        return;
    }
    let held = items.iter().map(|s| if s.is_empty() { None } else { ItemStackTemplate::from_stack(s).ok() }).collect();
    stack.set(CONTAINER, ItemContainerContents::new(held).expect("checked at registration: 256 slots at most"));
    let mut data = NbtCompound::new();
    data.insert("slots", NbtTag::List(NbtList::String(layout.slots.iter().map(|s| s.name.as_str().into()).collect())));
    let mut kept = NbtCompound::new();
    for (number, n) in layout.numbers.iter().zip(numbers).filter(|(_, n)| **n != 0) {
        kept.insert(number.name.as_str(), *n);
    }
    if !kept.is_empty() {
        data.insert("numbers", kept);
    }
    if signal >= 0 {
        data.insert("signal", signal);
    }
    custom.insert(HELD_KEY, data);
    values::set_custom(stack, custom);
    // Two filled ones don't stack, also when they hold the same.
    stack.set(MAX_STACK_SIZE, 1);
}

// ---- Which items are bags ----

/// An item that can't go inside a bag, a crate, a shulker box or a bundle.
struct Holds;

impl ItemBehavior for Holds {
    fn can_fit_inside_container_items(&self) -> bool {
        false
    }
}

/// `ItemBuilder::keeps`.
pub(crate) fn register(reg: &mut Registrar<'_>, item: ItemRef, menu: ModMenu, name: TextComponent) {
    // A screen that failed to register has reported that itself.
    let Some(at) = menu.0 else { return };
    let def = Arc::clone(&reg.out.menus[at]);
    if def.on_tick.is_some() {
        reg.error(format_args!("item \"{}\" keeps the screen {}, which has an on_tick: a bag does nothing by itself", item.key, def.layout.id));
    }
    if def.from_block {
        reg.error(format_args!("item \"{}\" keeps the screen {}, which only opens from a block (from_block)", item.key, def.layout.id));
    }
    if def.kept.slots.len() > super::MAX_SLOTS as usize {
        reg.error(format_args!("item \"{}\" keeps a screen of more than {} slots", item.key, super::MAX_SLOTS));
    }
    let layout = KeptLayout { what: format!("item {}", item.key), holds: true, ..(*def.kept).clone() };
    reg.out.bags.insert(item.id(), BagDef { layout: Arc::new(layout), own: Some(item.key.clone()), menu: at, name });
    reg.item_behaviors.push((reg.owner, item, Box::new(|_| Box::new(Holds))));
}

/// Every block and its item is known: those that open in the hand.
pub(crate) fn add_blocks(reg: &mut Registrar<'_>) {
    let mut bags = Vec::new();
    for block in reg.out.kept.values().filter(|b| b.in_hand) {
        let item = reg.registry.blocks.by_key(&block.key).map(|b| reg.registry.items.by_block(b)).filter(|i| i.key == block.key);
        match (item, block.menu) {
            (Some(item), Some(menu)) => bags.push((item.id(), BagDef { layout: Arc::clone(&block.layout), own: None, menu, name: block.name.clone() })),
            (None, _) => reg.errors.push(format!("block \"{}\" opens in the hand, but has no item (`reg.block_item`)", block.key)),
            // `Keeps::plan` has said so.
            (_, None) => {}
        }
    }
    reg.out.bags.extend(bags);
}

/// How an item opens in the hand, if it does.
pub(crate) fn of(item: ItemRef) -> Option<&'static BagDef> {
    let bags = &super::super::registered()?.bags;
    if bags.is_empty() { None } else { bags.get(&item.id()) }
}

/// What's in an item that holds things, a bag or a filled crate: each slot with something in it.
pub(crate) fn inside(stack: &ItemStack) -> Vec<(String, ItemStack)> {
    let layout = of(stack.item).map(|d| &d.layout).or_else(|| stack.item.block.and_then(KeptBlock::of).map(|b| &b.layout).filter(|l| l.holds));
    let Some(layout) = layout else { return Vec::new() };
    let found = read_stack(layout, stack);
    layout.slots.iter().map(|s| s.name.clone()).zip(found.items).filter(|(_, s)| !s.is_empty()).chain(found.leftovers).collect()
}

/// The stack without what it holds, to tell whether it's still the same bag.
pub(crate) fn without_contents(stack: &mut ItemStack) {
    if of(stack.item).is_some() {
        stack.clear(CONTAINER);
        stack.clear(MAX_STACK_SIZE);
    }
}

// ---- Where one is ----

/// Where a player has a bag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    /// A slot of their inventory.
    Inventory(usize),
    /// An extra slot.
    Worn(usize),
}

impl Place {
    pub(crate) fn in_hand(player: &Player, hand: InteractionHand) -> Self {
        Self::Inventory(match hand {
            InteractionHand::MainHand => usize::from(player.inventory.lock().get_selected_slot()),
            InteractionHand::OffHand => PlayerInventory::SLOT_OFFHAND,
        })
    }

    const fn index(self) -> usize {
        match self {
            Self::Inventory(i) | Self::Worn(i) => i,
        }
    }

    fn stack(self, player: &Player) -> ItemStack {
        match self {
            Self::Inventory(i) => player.inventory.lock().items().get(i).cloned().unwrap_or_else(ItemStack::empty),
            Self::Worn(i) => worn::store(player).at(i),
        }
    }
}

/// The bag behind an open screen.
pub(crate) struct Bag {
    layout: Arc<KeptLayout>,
    item: ItemRef,
    /// The screen's slots.
    pub(crate) container: ContainerRef,
    place: Place,
    /// The container the place is in.
    pub(crate) home: ContainerRef,
    worn: Option<Arc<WornStore>>,
    view: Mutex<View>,
}

/// What the screen last knew.
struct View {
    /// The stack as it was read or written; empty: no bag.
    stack: ItemStack,
    numbers: Vec<i32>,
    signal: i32,
}

impl Bag {
    /// The bag of that kind in this place, for a screen that's opening. What's in slots it no longer has goes back to the player (bug N7).
    pub(crate) fn new(def: &'static BagDef, item: ItemRef, player: &Player, place: Place) -> Arc<Self> {
        let layout = Arc::clone(&def.layout);
        let container = ContainerRef::from(SimpleContainer::new(layout.slots.len()).into_shared());
        let worn = matches!(place, Place::Worn(_)).then(|| worn::store(player));
        let home = worn.as_ref().map_or_else(|| ContainerRef::from(&player.inventory), |w| w.container.clone());
        let numbers = vec![0; layout.numbers.len()];
        let bag = Arc::new(Self { layout, item, container, place, home, worn, view: Mutex::new(View { stack: ItemStack::empty(), numbers, signal: -1 }) });
        let mut lost = Vec::new();
        {
            let mut guard = bag.lock();
            if let Some(stack) = bag.there(&guard) {
                let mut found = read_stack(&bag.layout, &stack);
                lost = std::mem::take(&mut found.leftovers);
                if !lost.is_empty() {
                    let mut stack = stack;
                    put(&bag.layout, &found.items, &found.numbers, found.signal, &mut stack);
                    bag.set(&mut guard, stack);
                }
            }
            bag.look(&mut guard);
        }
        for (_, stack) in lost {
            player.add_item_or_drop(stack, Prediction::ServerOnly);
        }
        bag
    }

    fn lock(&self) -> ContainerLockGuard {
        ContainerLockGuard::lock_storage(&[&self.home, &self.container])
    }

    /// The stack in its place, if it's a bag of this kind.
    fn there(&self, guard: &ContainerLockGuard) -> Option<ItemStack> {
        guard.get(self.home.container_id())?.items().get(self.place.index()).filter(|s| s.item.key == self.item.key && s.count() == 1).cloned()
    }

    fn set(&self, guard: &mut ContainerLockGuard, stack: ItemStack) {
        if let Some(home) = guard.get_mut(self.home.container_id()) {
            home.items_mut()[self.place.index()] = stack;
            home.set_changed();
        }
    }

    /// Whether the bag is still there; if it changed, the screen's slots change with it.
    pub(crate) fn look(&self, guard: &mut ContainerLockGuard) -> bool {
        let Some(stack) = self.there(guard) else { return false };
        let mut view = lock(&self.view);
        if same_stack(&stack, &view.stack) {
            return true;
        }
        let found = read_stack(&self.layout, &stack);
        // Only at its opening is there someone to give them to.
        if !found.leftovers.is_empty() {
            return false;
        }
        let Some(slots) = guard.get_mut(self.container.container_id()) else { return false };
        slots.items_mut().clone_from_slice(&found.items);
        *view = View { stack, numbers: found.numbers, signal: found.signal };
        true
    }

    /// The same, for who has nothing locked; not after its player changed domain, for a worn one.
    pub(crate) fn valid(&self, player: &Player) -> bool {
        self.worn.as_ref().is_none_or(|w| Arc::ptr_eq(w, &worn::store(player))) && self.look(&mut self.lock())
    }

    /// Writes the screen's slots to the stack, with the numbers they have now.
    pub(crate) fn write(&self, guard: &mut ContainerLockGuard, numbers: &[i32], signal: i32) {
        let Some(items) = guard.get(self.container.container_id()).map(|c| c.items().to_vec()) else { return };
        let there = self.there(guard);
        let mut view = lock(&self.view);
        let mut stack = view.stack.clone();
        put(&self.layout, &items, numbers, signal, &mut stack);
        if same_stack(&stack, &view.stack) {
            return;
        }
        if !there.is_some_and(|s| same_stack(&s, &view.stack)) {
            log::error!("[Weld API] {}: its slots changed while it left its place: a bug in Weld, please report it", self.layout.what);
            return;
        }
        self.set(guard, stack.clone());
        *view = View { stack, numbers: numbers.to_vec(), signal };
    }

    /// After a click.
    pub(crate) fn clicked(&self, guard: &mut ContainerLockGuard) {
        let (numbers, signal) = (self.numbers(), self.signal());
        self.write(guard, &numbers, signal);
    }

    pub(crate) fn numbers(&self) -> Vec<i32> {
        lock(&self.view).numbers.clone()
    }
    pub(crate) fn signal(&self) -> i32 {
        lock(&self.view).signal
    }
    pub(crate) fn layout(&self) -> &Arc<KeptLayout> {
        &self.layout
    }
}

// ---- Opening ----

/// Opens the bag a player has there; whether there is one to open. Not from inside a mod.
pub(crate) fn open(player: &Player, place: Place) -> bool {
    let stack = place.stack(player);
    let Some(def) = of(stack.item).filter(|_| !stack.is_empty()) else { return false };
    if !menus::can_open_bag(ModMenu(Some(def.menu)), player) {
        return false;
    }
    if stack.count() > 1 {
        player.send_action_bar(TextComponent::plain("Take one of them to open it"));
        return true;
    }
    let title = stack.get(CUSTOM_NAME).cloned().unwrap_or_else(|| def.name.clone());
    let item = stack.item;
    // Read only once the screen before it has closed: a press waiting there may still change it (step9m.md, bug N9).
    menus::open_bag(ModMenu(Some(def.menu)), title, player, move |player| Bag::new(def, item, player, place));
    true
}

/// A right-click nothing else came of. Sneaking wears one that can also be worn.
pub(crate) fn used(player: &Player, hand: InteractionHand) -> bool {
    let place = Place::in_hand(player, hand);
    let stack = place.stack(player);
    if of(stack.item).is_none() || player.is_item_on_cooldown(&stack) || player.is_descending() && !worn::slots().made_for(stack.item).is_empty() {
        return false;
    }
    open(player, place)
}

/// `player.open_worn(slot)`: the first bag in the slots of this name.
pub(crate) fn open_worn(player: &Player, slot: &str) {
    if let Some(place) = worn_code::places(slot).find(|p| of(worn::store(player).at(*p).item).is_some()) {
        open(player, Place::Worn(place));
    }
}

/// `player.stow(item)`: into the first bags they carry or wear that take it; what's left.
pub(crate) fn stow(player: &Player, mut stack: ItemStack) -> ItemStack {
    let store = worn::store(player);
    for home in [ContainerRef::from(&player.inventory), store.container.clone()] {
        let mut guard = ContainerLockGuard::lock_storage(&[&home]);
        let Some(container) = guard.get_mut(home.container_id()) else { continue };
        let bags: Vec<usize> = container.items().iter().enumerate().filter(|(_, s)| s.count() == 1 && of(s.item).is_some()).map(|(i, _)| i).collect();
        for i in bags {
            let bag = container.items()[i].clone();
            let Some(def) = of(bag.item) else { continue };
            let mut found = read_stack(&def.layout, &bag);
            if stack.is_empty() || !def.layout.takes(&stack) || !found.leftovers.is_empty() {
                continue;
            }
            let before = stack.count();
            let order: Vec<usize> = (0..def.layout.slots.len()).filter(|s| accepts(&def.layout.slots[*s].accepts, &stack)).collect();
            fill(&mut found.items, order.into_iter(), &mut stack);
            if stack.count() != before {
                put(&def.layout, &found.items, &found.numbers, found.signal, &mut container.items_mut()[i]);
                container.set_changed();
            }
        }
    }
    stack
}

#[cfg(test)]
pub(crate) mod tests;
