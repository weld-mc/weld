//! Blocks that keep items and numbers (design, step9f.md): `.keeps(menu)`, `.slot(name)` and `.number(name, max)`
//! on a block, `ctx.kept()` in its hooks.
//!
//! ```ignore
//! reg.block("ruby_polisher")
//!     .copy_of("minecraft:polished_andesite")
//!     .keeps(polisher)                   // the screen's slots and bars are the block's: they stay in it
//!     .number("polished", 1_000_000)     // a number no screen shows
//!     .register();
//! ```
//!
//! - One block entity type, `weld:block`, holds every such block (`WeldBlockEntity`); what it has comes from the
//!   block (`KeptBlock`). It saves slots and numbers **by name**, so a mod may reorder them. Items in a slot the mod
//!   no longer has stay in the block, unseen, and drop when it's broken.
//! - **Locks: containers first, then the mod, everything else after both are let go** (step9f.md, "Locks"). `Kept`
//!   holds the locks while a hook runs; `Kept::finish` writes the numbers, lets go, and only then tells the block
//!   entity what changed (it reaches comparators, so other blocks).
//! - Clients without block entities of ours: `weld:block` is left out of chunk packets (`hide_from_clients`) and has
//!   no update tag. An unknown type number would disconnect them.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Weak};

use simdnbt::borrow::{BaseNbtCompound, NbtCompound as BorrowedCompound};
use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_protocol::packets::game::{CSystemChat, SoundSource};
use steel_registry::block_entity_type::{BlockEntityType, BlockEntityTypeRef};
use steel_registry::blocks::BlockRef;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::item_stack::ItemStack;
use steel_registry::{REGISTRY, RegistryEntry as _, RegistryExt as _, TaggedRegistryExt as _, sound_events};
use steel_utils::locks::SyncMutex;
use steel_utils::{BlockPos, BlockStateId, ChunkPos, Downcast as _, DowncastType, DowncastTypeKey, Identifier, translations};
use text_components::{Modifier as _, TextComponent};

use crate::behavior::InteractionResult;
use crate::block_entity::container_properties::ContainerProperties;
use crate::block_entity::{BlockEntity, BlockEntityBase, BlockEntityRegistry, ImplicitComponentGetter, SharedBlockEntity};
use crate::inventory::container::Container;
use crate::inventory::lock::{ContainerId, ContainerLockGuard, ContainerRef};
use crate::nameable::Nameable;
use crate::player::Player;
use crate::world::World;

use super::hooks::{Held, ModRef};
use super::menus::{Accepts, Layout, ModMenu, PLAYER, insert_into, move_between, valid_name};

// ---- What a block (or a screen) has ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptSlot {
    pub name: String,
    pub accepts: Accepts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptNumber {
    pub name: String,
    pub max: i32,
}

/// The slots and numbers a hook reaches by name: a screen's own, or a block's (its screen's first, in the screen's
/// order, then those only the block has).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeptLayout {
    /// For messages: "menu example_gems:polisher", "block example_gems:ruby_polisher".
    what: String,
    /// What the numbers are called in messages.
    number: &'static str,
    pub slots: Vec<KeptSlot>,
    pub numbers: Vec<KeptNumber>,
}

impl KeptLayout {
    pub(crate) fn of_menu(layout: &Layout) -> Self {
        Self {
            what: format!("menu {}", layout.id),
            number: "progress",
            slots: layout.slots.iter().map(|s| KeptSlot { name: s.name.clone(), accepts: s.accepts.clone() }).collect(),
            numbers: layout.progress.iter().map(|p| KeptNumber { name: p.name.clone(), max: p.max }).collect(),
        }
    }

    fn slot(&self, name: &str) -> usize {
        self.slots.iter().position(|s| s.name == name).unwrap_or_else(|| panic!("{} has no slot \"{name}\"", self.what))
    }

    fn number(&self, name: &str) -> usize {
        self.numbers.iter().position(|n| n.name == name).unwrap_or_else(|| panic!("{} has no {} \"{name}\"", self.what, self.number))
    }
}

/// A registered block that keeps something.
pub struct KeptBlock {
    pub(crate) layout: Arc<KeptLayout>,
    /// The screen it keeps (`.keeps`), by number.
    pub(crate) menu: Option<usize>,
    /// The name players see (its item's).
    name: TextComponent,
    owner: ModRef,
}

/// What the block builder collected.
#[derive(Debug, Default)]
pub(crate) struct Keeps {
    menus: Vec<ModMenu>,
    slots: Vec<KeptSlot>,
    numbers: Vec<KeptNumber>,
    /// Whether the last call was a `.slot` or a rule of one.
    after_slot: bool,
    errors: Vec<String>,
}

impl Keeps {
    pub(crate) fn menu(&mut self, menu: ModMenu) {
        self.menus.push(menu);
        self.after_slot = false;
    }
    pub(crate) fn slot(&mut self, name: &str) {
        self.slots.push(KeptSlot { name: name.to_owned(), accepts: Accepts::Anything });
        self.after_slot = true;
    }
    pub(crate) fn number(&mut self, name: &str, max: i32) {
        self.numbers.push(KeptNumber { name: name.to_owned(), max });
        self.after_slot = false;
    }
    /// The last slot's rule; `id` is the item or tag it names.
    pub(crate) fn rule(&mut self, call: &str, id: &str, rule: impl FnOnce(Identifier) -> Accepts) {
        match (id.parse(), self.slots.last_mut().filter(|_| self.after_slot)) {
            (Ok(id), Some(s)) => s.accepts = rule(id),
            (Err(_), _) => self.errors.push(format!("{call}: \"{id}\" is not a valid id")),
            (_, None) => self.errors.push(format!("{call} goes right after a slot")),
        }
    }

    /// The block's layout and its screen; `None` when it keeps nothing, `Err` with every mistake.
    pub(crate) fn plan(mut self, reg: &mut super::Registrar<'_>, key: &Identifier) -> Result<Option<(KeptLayout, Option<usize>)>, Vec<String>> {
        if self.menus.is_empty() && self.slots.is_empty() && self.numbers.is_empty() {
            return if self.errors.is_empty() { Ok(None) } else { Err(self.errors) };
        }
        let mut problems = std::mem::take(&mut self.errors);
        if self.menus.len() > 1 {
            problems.push("keeps more than one screen (a block has one)".to_owned());
        }
        let mut layout = KeptLayout { what: format!("block {key}"), number: "number", slots: Vec::new(), numbers: Vec::new() };
        // A screen that failed to register has reported that itself.
        let menu = self.menus.first().and_then(|m| m.0);
        if let Some(def) = menu.map(|i| Arc::clone(&reg.out.menus[i])) {
            if def.on_tick.is_some() {
                problems.push(format!(
                    "keeps the screen {}, which has an on_tick: that runs once per player looking, so a block's work goes in the \
                     block's on_block_tick",
                    def.layout.id
                ));
            }
            layout.slots.clone_from(&def.kept.slots);
            layout.numbers.clone_from(&def.kept.numbers);
        }
        let mut names: HashSet<String> = layout.slots.iter().map(|s| &s.name).chain(layout.numbers.iter().map(|n| &n.name)).cloned().collect();
        for name in self.slots.iter().map(|s| &s.name).chain(self.numbers.iter().map(|n| &n.name)) {
            if name == PLAYER || !valid_name(name) {
                problems.push(format!("\"{name}\" is not a valid name (a-z, 0-9, _; not \"{PLAYER}\")"));
            } else if !names.insert(name.clone()) {
                problems.push(format!("two of its slots and numbers are named \"{name}\" (its screen's count too)"));
            }
        }
        for s in &self.slots {
            match &s.accepts {
                Accepts::Item(id) if reg.registry.items.by_key(id).is_none() => {
                    problems.push(format!("slot \"{}\": \"{id}\" is not an item", s.name));
                }
                Accepts::Tag(t) => {
                    let error = format!("mod `{}`: block \"{key}\": slot \"{}\": item tag \"{t}\" doesn't exist", reg.owner(), s.name);
                    reg.tags.need("item", t.to_string(), error);
                }
                _ => {}
            }
        }
        for n in self.numbers.iter().filter(|n| n.max < 1) {
            problems.push(format!("number \"{}\": its max {} is not 1 or more", n.name, n.max));
        }
        layout.slots.append(&mut self.slots);
        layout.numbers.append(&mut self.numbers);
        if problems.is_empty() { Ok(Some((layout, menu))) } else { Err(problems) }
    }
}

impl std::fmt::Debug for KeptBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptBlock").field("layout", &self.layout).field("menu", &self.menu).finish_non_exhaustive()
    }
}

impl KeptBlock {
    pub(crate) fn new(layout: KeptLayout, menu: Option<usize>, name: TextComponent, owner: ModRef) -> Self {
        Self { layout: Arc::new(layout), menu, name, owner }
    }

    /// What a block keeps, if it keeps something.
    pub(crate) fn of(block: BlockRef) -> Option<&'static Self> {
        super::registered()?.kept.get(&block.id())
    }
}

/// Registers `weld:block` for every block that keeps something, after all of them. Also when there are none: a
/// type this server doesn't know keeps old chunks on disk (`load`).
pub(crate) fn register_type(reg: &mut super::Registrar<'_>) {
    let mut blocks: Vec<BlockRef> = reg.out.blocks.iter().copied().filter(|b| reg.out.kept.contains_key(&b.id())).collect();
    blocks.sort_unstable_by_key(|b| b.id());
    let entity_type = BlockEntityType { key: type_key(), valid_blocks: Box::leak(blocks.into_boxed_slice()) };
    reg.registry.block_entity_types.register(Box::leak(Box::new(entity_type)));
}

const fn type_key() -> Identifier {
    Identifier::new_static("weld", "block")
}

fn entity_type() -> BlockEntityTypeRef {
    REGISTRY.block_entity_types.by_key(&type_key()).expect("Weld registered its block entity type")
}

/// Hook (`tail` on `BlockEntityRegistry::new`): how a saved `weld:block` is made.
pub fn block_entity_factory(registry: &mut BlockEntityRegistry) {
    // Vanilla-only registries (some of SteelMC's tests) don't have it.
    if let Some(entity_type) = REGISTRY.block_entity_types.by_key(&type_key()) {
        registry.register(entity_type, new_entity);
    }
}

/// Hook (`after` on `get_all` in `FullChunkRef::extract_chunk_data`): clients don't know `weld:block`, and an unknown
/// type number disconnects them (bug F4).
pub fn hide_from_clients<C>(_chunk: &C, entities: &mut Vec<SharedBlockEntity>) {
    entities.retain(|e| e.downcast_ref::<WeldBlockEntity>().is_none());
}

pub(crate) fn new_entity(level: Weak<World>, pos: BlockPos, state: BlockStateId) -> SharedBlockEntity {
    Arc::new(WeldBlockEntity::new(level, pos, state))
}

// ---- The block entity ----

/// The slots of one block. Its methods stay in its own storage (`Container`'s locking contract).
pub(crate) struct KeptContainer {
    layout: Arc<KeptLayout>,
    items: Vec<ItemStack>,
}

// SAFETY: this Weld-owned key uniquely identifies `KeptContainer` in the process.
unsafe impl DowncastType for KeptContainer {
    const TYPE_KEY: DowncastTypeKey = DowncastTypeKey::new("weld:container/kept");
}

impl Container for KeptContainer {
    fn items(&self) -> &[ItemStack] {
        &self.items
    }
    fn items_mut(&mut self) -> &mut [ItemStack] {
        &mut self.items
    }
    fn set_changed(&mut self) {}
    fn can_place_item(&self, slot: usize, stack: &ItemStack) -> bool {
        self.layout.slots.get(slot).is_some_and(|s| match &s.accepts {
            Accepts::Anything => true,
            Accepts::Nothing => false,
            Accepts::Item(id) => stack.item.key == *id,
            Accepts::Tag(tag) => REGISTRY.items.is_in_tag(stack.item, tag),
        })
    }
}

/// What a hook or an open screen holds on to of a block: its container and numbers. Outlives the block; check
/// `is_gone` once the container is locked.
pub(crate) struct KeptStore {
    base: Arc<BlockEntityBase>,
    level: Weak<World>,
    pos: BlockPos,
    pub(crate) layout: Arc<KeptLayout>,
    pub(crate) container: ContainerRef,
    items: Arc<SyncMutex<KeptContainer>>,
    /// Read anywhere; written only with the container locked, so a save never has one without the other.
    numbers: Box<[AtomicI32]>,
}

impl KeptStore {
    pub(crate) fn is_gone(&self) -> bool {
        self.base.is_removed()
    }

    pub(crate) fn numbers(&self) -> Vec<i32> {
        self.numbers.iter().map(|n| n.load(Ordering::Relaxed)).collect()
    }

    /// The store of the block at `pos`, if it keeps something.
    pub(crate) fn at(world: &Arc<World>, pos: BlockPos) -> Option<Arc<Self>> {
        world.get_block_entity(pos)?.downcast_ref::<WeldBlockEntity>().map(|e| Arc::clone(&e.store))
    }
}

/// Items of a slot the mod no longer has.
struct Leftover {
    slot: String,
    at: i32,
    stack: ItemStack,
}

pub(crate) struct WeldBlockEntity {
    pub(crate) store: Arc<KeptStore>,
    properties: ContainerProperties,
    /// Kept in the save and dropped with the block. Locked only with the container locked first.
    leftovers: SyncMutex<Vec<Leftover>>,
    kept: &'static KeptBlock,
}

// SAFETY: this Weld-owned key uniquely identifies `WeldBlockEntity` in the process.
unsafe impl DowncastType for WeldBlockEntity {
    const TYPE_KEY: DowncastTypeKey = DowncastTypeKey::new("weld:block_entity/block");
}

impl WeldBlockEntity {
    fn new(level: Weak<World>, pos: BlockPos, state: BlockStateId) -> Self {
        let kept = KeptBlock::of(state.get_block()).expect("`weld:block` only accepts blocks that keep something");
        let layout = Arc::clone(&kept.layout);
        let base = Arc::new(BlockEntityBase::new(entity_type(), Weak::clone(&level), pos, state));
        let items = Arc::new(SyncMutex::new(KeptContainer { layout: Arc::clone(&layout), items: vec![ItemStack::empty(); layout.slots.len()] }));
        let shared: crate::inventory::lock::SharedContainer = Arc::<SyncMutex<KeptContainer>>::clone(&items);
        let container = ContainerRef::owned_by_block_entity(shared, Arc::clone(&base));
        let numbers = layout.numbers.iter().map(|_| AtomicI32::new(0)).collect();
        let store = Arc::new(KeptStore { base, level, pos, layout, container, items, numbers });
        Self { store, properties: ContainerProperties::default(), leftovers: SyncMutex::new(Vec::new()), kept }
    }
}

impl Nameable for WeldBlockEntity {
    fn custom_name(&self) -> Option<TextComponent> {
        self.properties.custom_name()
    }
    fn name(&self) -> TextComponent {
        self.custom_name().unwrap_or_else(|| self.kept.name.clone())
    }
}

impl BlockEntity for WeldBlockEntity {
    fn base(&self) -> &BlockEntityBase {
        &self.store.base
    }

    fn load_additional(&self, nbt: &BaseNbtCompound<'_>) {
        self.properties.load(nbt);
        let nbt: BorrowedCompound<'_, '_> = nbt.into();
        let layout = &self.store.layout;
        let mut container = self.store.items.lock();
        let mut leftovers = self.leftovers.lock();
        container.items.fill(ItemStack::empty());
        leftovers.clear();
        for entry in nbt.list("slots").and_then(|l| l.compounds()).into_iter().flatten() {
            let slot = entry.string("slot").map(|s| s.to_string()).unwrap_or_default();
            let at = entry.int("at").unwrap_or(0);
            // An item this server doesn't know keeps the whole chunk on disk (`load`), so a `None` is damage.
            let Some(stack) = entry.compound("item").and_then(|c| ItemStack::from_borrowed_compound(&c)).filter(|s| !s.is_empty()) else {
                log::warn!("[Weld API] {} at {:?}: skipped a damaged entry of slot \"{slot}\"", layout.what, self.store.pos);
                continue;
            };
            match layout.slots.iter().position(|s| at == 0 && s.name == slot) {
                Some(i) if container.items[i].is_empty() => container.items[i] = stack,
                _ => leftovers.push(Leftover { slot, at, stack }),
            }
        }
        let saved = nbt.compound("numbers");
        for (number, value) in layout.numbers.iter().zip(&*self.store.numbers) {
            let n = saved.as_ref().and_then(|c| c.int(&number.name)).unwrap_or(0);
            value.store(n.clamp(0, number.max), Ordering::Relaxed);
        }
    }

    fn save_additional(&self, nbt: &mut NbtCompound) {
        self.properties.save(nbt);
        let layout = &self.store.layout;
        let container = self.store.items.lock();
        let leftovers = self.leftovers.lock();
        let entry = |slot: &str, at: i32, stack: &ItemStack| {
            let mut e = NbtCompound::new();
            e.insert("slot", slot);
            e.insert("at", at);
            e.insert("item", stack.to_nbt_tag_ref());
            e
        };
        let mut slots: Vec<NbtCompound> =
            layout.slots.iter().zip(&container.items).filter(|(_, i)| !i.is_empty()).map(|(s, i)| entry(&s.name, 0, i)).collect();
        slots.extend(leftovers.iter().map(|l| entry(&l.slot, l.at, &l.stack)));
        if !slots.is_empty() {
            nbt.insert("slots", NbtTag::List(NbtList::Compound(slots)));
        }
        let mut numbers = NbtCompound::new();
        for (number, value) in layout.numbers.iter().zip(self.store.numbers()).filter(|(_, v)| *v != 0) {
            numbers.insert(number.name.as_str(), value);
        }
        if !numbers.is_empty() {
            nbt.insert("numbers", numbers);
        }
    }

    /// The block goes: everything in it drops, as a chest's.
    fn pre_remove_side_effects(&self, pos: BlockPos, _state: BlockStateId) {
        let mut out = Vec::new();
        {
            let mut container = self.store.items.lock();
            out.extend(container.items.iter_mut().map(std::mem::take));
            out.extend(self.leftovers.lock().drain(..).map(|l| l.stack));
            for n in &*self.store.numbers {
                n.store(0, Ordering::Relaxed);
            }
        }
        let Some(world) = self.store.level.upgrade() else { return };
        for stack in out.into_iter().filter(|s| !s.is_empty()) {
            world.drop_item_stack(pos, stack);
        }
    }

    fn apply_implicit_components(&self, components: &mut ImplicitComponentGetter<'_>) {
        self.properties.apply_components(components);
    }

    fn container_ref(&self) -> Option<ContainerRef> {
        Some(self.store.container.clone())
    }

    fn as_nameable(&self) -> Option<&dyn Nameable> {
        Some(self)
    }
}

// ---- What a hook gets ----

/// The block's slots and numbers, lent to one hook call (`ctx.kept()`; a screen's `MenuContext` has the same calls).
/// Changes happen at once. A name it doesn't have fails the hook.
pub struct Kept {
    layout: Arc<KeptLayout>,
    /// The block, for a block's; `None` for a screen's own container.
    store: Option<Arc<KeptStore>>,
    storage: ContainerId,
    guard: RefCell<ContainerLockGuard>,
    /// Written back when the hook is done.
    numbers: Vec<Cell<i32>>,
    /// Whether an item really changed (a read isn't one).
    changed: Cell<bool>,
}

impl Kept {
    /// Over containers already locked; `None` when the block has gone meanwhile.
    pub(crate) fn new(layout: Arc<KeptLayout>, store: Option<Arc<KeptStore>>, storage: ContainerId, guard: ContainerLockGuard, numbers: &[i32]) -> Option<Self> {
        if store.as_ref().is_some_and(|s| s.is_gone()) {
            return None;
        }
        let numbers = numbers.iter().map(|&n| Cell::new(n)).collect();
        Some(Self { layout, store, storage, guard: RefCell::new(guard), numbers, changed: Cell::new(false) })
    }

    /// Locks what the block at `pos` keeps (and the player's inventory, with one) for a hook of the block; `None`
    /// when it's gone, or from inside a mod.
    pub(crate) fn lend(world: &Arc<World>, pos: BlockPos, player: Option<&Player>) -> Option<Self> {
        if super::hooks::inside_mod() {
            return None;
        }
        let store = KeptStore::at(world, pos)?;
        let mut containers = vec![store.container.clone()];
        containers.extend(player.map(|p| ContainerRef::from(&p.inventory)));
        let guard = ContainerLockGuard::lock_storage(&containers);
        // Read under the lock: they're written under it.
        let numbers = store.numbers();
        let storage = store.container.container_id();
        Self::new(Arc::clone(&store.layout), Some(store), storage, guard, &numbers)
    }

    /// The hook is done (or failed: its slot changes stay, each is whole): writes the numbers, lets go of the locks,
    /// then tells the block. Returns the numbers.
    pub(crate) fn finish(self) -> Vec<i32> {
        let Self { store, guard, numbers, changed, .. } = self;
        let numbers: Vec<i32> = numbers.iter().map(Cell::get).collect();
        let Some(store) = store else { return numbers };
        let mut moved = false;
        for (kept, &now) in store.numbers.iter().zip(&numbers) {
            moved |= kept.swap(now, Ordering::Relaxed) != now;
        }
        drop(guard);
        if changed.get() {
            // Unsaved, and comparators read it again.
            store.base.set_changed();
        } else if moved && let Some(world) = store.level.upgrade() {
            // Only unsaved: a working machine changes a number every tick.
            world.mark_chunk_dirty(ChunkPos::from_block_pos(store.pos));
        }
        numbers
    }

    fn with<R>(&self, f: impl FnOnce(&mut dyn Container) -> R) -> R {
        f(self.guard.borrow_mut().get_mut(self.storage).expect("locked for this call"))
    }

    /// What's in a slot.
    #[must_use]
    pub fn item(&self, slot: &str) -> Held {
        let i = self.layout.slot(slot);
        Held::new(self.with(|c| c.get_item(i).clone()))
    }

    /// How many items are in a slot.
    #[must_use]
    pub fn count(&self, slot: &str) -> i32 {
        let i = self.layout.slot(slot);
        self.with(|c| c.get_item(i).count())
    }

    /// Removes up to `n` items from a slot; returns how many were removed (they're gone).
    pub fn remove(&self, slot: &str, n: i32) -> i32 {
        let i = self.layout.slot(slot);
        let removed = self.with(|c| c.get_item_mut(i).split(n.max(0)).count());
        self.changed.set(self.changed.get() || removed > 0);
        removed
    }

    /// Puts up to `n` of `item` in a slot (on what's there, if it's the same item); returns how many didn't
    /// fit. The slot's `accepts` is for players, not for the mod.
    pub fn insert(&self, slot: &str, item: &str, n: i32) -> i32 {
        let i = self.layout.slot(slot);
        let left = self.with(|c| insert_into(c.get_item_mut(i), item, n)).unwrap_or_else(|e| panic!("{e}"));
        self.changed.set(self.changed.get() || left < n);
        left
    }

    /// Moves `n` items from one slot to another, all or nothing: `false` (and nothing moved) when `from` has
    /// fewer or `to` has no room for them.
    pub fn move_items(&self, from: &str, to: &str, n: i32) -> bool {
        let (a, b) = (self.layout.slot(from), self.layout.slot(to));
        if a == b || n <= 0 {
            return n == 0;
        }
        let moved = self.with(|c| {
            let (mut source, mut target) = (c.get_item(a).clone(), c.get_item(b).clone());
            let moved = move_between(&mut source, &mut target, n);
            if moved {
                c.set_item(a, source);
                c.set_item(b, target);
            }
            moved
        });
        self.changed.set(self.changed.get() || moved);
        moved
    }

    /// A number's value (a progress bar's, or one of `.number`).
    #[must_use]
    pub fn data(&self, name: &str) -> i32 {
        self.numbers[self.layout.number(name)].get()
    }

    /// Sets a number (kept within 0 and its max).
    pub fn set_data(&self, name: &str, value: i32) {
        let i = self.layout.number(name);
        self.numbers[i].set(value.clamp(0, self.layout.numbers[i].max));
    }

    /// The slots and numbers, for a WebAssembly hook to work on (`write_back` after).
    pub(crate) fn snapshot(&self) -> (Vec<ItemStack>, Vec<i32>) {
        (self.with(|c| c.items().to_vec()), self.numbers.iter().map(Cell::get).collect())
    }

    /// Puts back what a WebAssembly hook changed in its `snapshot`.
    pub(crate) fn write_back(&self, slots: Vec<ItemStack>, numbers: &[i32]) {
        let changed = self.with(|c| {
            let mut changed = false;
            for (i, s) in slots.into_iter().enumerate() {
                let old = c.get_item(i);
                if old.count() != s.count() || !ItemStack::is_same_item_same_components(old, &s) {
                    c.set_item(i, s);
                    changed = true;
                }
            }
            changed
        });
        self.changed.set(self.changed.get() || changed);
        for (cell, &n) in self.numbers.iter().zip(numbers) {
            cell.set(n);
        }
    }
}

// ---- Using it ----

/// A player used a block that keeps a screen, and nothing else took the click: opens it. `None` when it keeps none
/// (or its mod is off): the base behaviour runs.
pub(crate) fn open_screen(state: BlockStateId, world: &Arc<World>, pos: BlockPos, player: &Player) -> Option<InteractionResult> {
    let kept = KeptBlock::of(state.get_block())?;
    let menu = ModMenu(Some(kept.menu?));
    if kept.owner.is_off() {
        return None;
    }
    let shared = world.get_block_entity(pos)?;
    let entity = shared.downcast_ref::<WeldBlockEntity>()?;
    let title = entity.name();
    // `SuccessServer`, as for `on_used`: the server sends the arm's swing.
    if !entity.properties.can_open(player) {
        player.send_overlay_message(&translations::CONTAINER_IS_LOCKED.message([title]).component());
        world.play_sound_at(&sound_events::BLOCK_CHEST_LOCKED, SoundSource::Blocks, pos.get_center(), 1.0, 1.0, None);
    } else if !super::menus::has_client(player) {
        let content = title.add_child(TextComponent::plain(": its screen needs Weld Client."));
        player.send_packet(CSystemChat { content, overlay: false });
    } else {
        super::menus::open(menu, title, player, Some((pos, state.get_block())));
    }
    Some(InteractionResult::SuccessServer)
}

#[cfg(test)]
pub(crate) mod tests;
