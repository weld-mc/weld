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
//! - **Working** (`.on_block_tick`): a ticker while the block isn't asleep (`ctx.sleep()`). What wakes it: another
//!   change to a slot or number, a use, a neighbour's change, a screen opening or closing, the chunk loading again.
//! - **`.keeps_items_when_broken()`**: a shulker box. The filled item leaves in one place, when the block entity goes
//!   (`pre_remove_side_effects`), and the block's drops then leave the block's own item out (`leaves_as_item`).
//! - The slot calls themselves are in `slots`, items and numbers between blocks in `moving`.
//! - **Locks: containers first, then the mod, everything else after both are let go** (step9f.md, "Locks"). `Kept`
//!   holds the locks while a hook runs; `Kept::finish` writes the numbers, lets go, and only then tells the block
//!   entity what changed (it reaches comparators, so other blocks).
//! - **`.shows(slot, x, y, z)`**: a pedestal. Weld Client draws that slot's item on the block; only the shown stacks are
//!   sent, in the update tag, when they change (`tell_shown`).
//! - Any other `weld:block` is left out of chunk packets (`hide_from_clients`) and has no update tag: an unknown type number
//!   would disconnect a client.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Weak};

use serde::Serialize;
use serde::de::DeserializeOwned;
use simdnbt::FromNbtTag as _;
use simdnbt::borrow::{BaseNbtCompound, NbtCompound as BorrowedCompound};
use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_protocol::packets::game::{CSystemChat, SoundSource};
use steel_registry::block_entity_type::{BlockEntityType, BlockEntityTypeRef};
use steel_registry::blocks::BlockRef;
use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::blocks::properties::Direction;
use steel_registry::data_components::vanilla_components::{CONTAINER, CUSTOM_DATA, CUSTOM_NAME, LOCK, MAX_STACK_SIZE};
use steel_registry::data_components::{CustomData, DataComponentMap, DataComponentPatch, ItemContainerContents};
use steel_registry::item_predicate::LockCode;
use steel_registry::item_stack::ItemStack;
use steel_registry::item_stack_template::ItemStackTemplate;
use steel_registry::{REGISTRY, RegistryEntry as _, RegistryExt as _, sound_events, vanilla_items};
use steel_utils::locks::SyncMutex;
use steel_utils::{BlockPos, BlockStateId, ChunkPos, Downcast as _, DowncastType, DowncastTypeKey, Identifier, translations};
use text_components::{Modifier as _, TextComponent};
use uuid::Uuid;

use crate::behavior::InteractionResult;
use crate::block_entity::container_properties::ContainerProperties;
use crate::block_entity::{BlockEntity, BlockEntityBase, BlockEntityRegistry, BlockEntityTicker, ImplicitComponentGetter, SharedBlockEntity};
use crate::chunk::full_chunk::FullChunkRef;
use crate::inventory::container::{Container, calculate_redstone_signal_from_containers};
use crate::inventory::lock::{ContainerId, ContainerLockGuard, ContainerRef};
use crate::nameable::Nameable;
use crate::player::Player;
use crate::player::player_inventory::PlayerInventory;
use crate::world::World;

use super::hooks::{BlockTickHook, Hand, Held, Hook, Limits, ModRef, Pos, State, World as HookWorld};
use super::menus::{Accepts, Layout, ModMenu, PLAYER, valid_name};
use super::recipe_kinds::{KindRecipe, ModRecipeKind};
use slots::{Cooked, Purse, same_stack};

pub(crate) mod bag;
pub(crate) mod moving;
pub(crate) mod slots;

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
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct KeptLayout {
    /// For messages: "menu example_gems:polisher", "block example_gems:ruby_polisher".
    what: String,
    /// What the numbers are called in messages.
    number: &'static str,
    pub slots: Vec<KeptSlot>,
    pub numbers: Vec<KeptNumber>,
    /// The grids, each a name for a range of slots.
    groups: Vec<(String, Range<usize>)>,
    /// The block's item holds its items (`keeps_items_when_broken`), so shulker boxes and the like stay out (bug F13).
    pub(crate) holds: bool,
    /// The mod it belongs to.
    owner: String,
    /// The items it shows on the block (`shows`), in the order clients know them by.
    pub(crate) shows: Vec<Shown>,
}

/// One item drawn on a block (`shows`), as the bundle has it (format 11).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Shown {
    slot: usize,
    /// The point it rests on, in blocks from the block's lower north-west corner.
    pub at: [f32; 3],
    pub size: f32,
    pub flat: bool,
    pub spins: bool,
}

/// The most items a block shows (Weld Client refuses more).
const MAX_SHOWN: usize = 32;

impl KeptLayout {
    pub(crate) fn of_menu(layout: &Layout) -> Self {
        Self {
            what: format!("menu {}", layout.id),
            number: "progress",
            slots: layout.slots.iter().map(|s| KeptSlot { name: s.name.clone(), accepts: s.accepts.clone() }).collect(),
            numbers: layout.progress.iter().map(|p| KeptNumber { name: p.name.clone(), max: p.max }).collect(),
            groups: layout.groups.iter().map(|g| (g.name.clone(), g.first..g.first + g.count)).collect(),
            holds: false,
            owner: layout.id.namespace.to_string(),
            shows: Vec::new(),
        }
    }

    /// A slot, or a grid's slots.
    pub(crate) fn find_slot(&self, name: &str) -> Result<Range<usize>, String> {
        let one = self.slots.iter().position(|s| s.name == name).map(|i| i..i + 1);
        one.or_else(|| self.groups.iter().find(|(n, _)| n == name).map(|(_, at)| at.clone())).ok_or_else(|| format!("{} has no slot \"{name}\"", self.what))
    }

    fn find_number(&self, name: &str) -> Result<usize, String> {
        self.numbers.iter().position(|n| n.name == name).ok_or_else(|| format!("{} has no {} \"{name}\"", self.what, self.number))
    }

    /// The names of a grid's slots.
    fn names(&self, group: &str) -> Result<Vec<String>, String> {
        Ok(self.slots[self.find_slot(group)?].iter().map(|s| s.name.clone()).collect())
    }

    fn slot(&self, name: &str) -> Range<usize> {
        self.find_slot(name).unwrap_or_else(|e| panic!("{e}"))
    }

    fn number(&self, name: &str) -> usize {
        self.find_number(name).unwrap_or_else(|e| panic!("{e}"))
    }
}

/// A registered block that keeps something.
pub struct KeptBlock {
    key: Identifier,
    pub(crate) layout: Arc<KeptLayout>,
    /// The screen it keeps (`.keeps`), by number.
    pub(crate) menu: Option<usize>,
    /// Its item opens with a right-click in the air (`opens_in_hand`).
    pub(crate) in_hand: bool,
    /// The name players see (its item's).
    name: TextComponent,
    owner: ModRef,
    tick: Option<Hook<BlockTickHook>>,
}

/// The most slots a block may have: what an item can hold (`keeps_items_when_broken`).
const MAX_SLOTS: u32 = 256;

/// What the block builder collected.
#[derive(Debug, Default)]
pub(crate) struct Keeps {
    menus: Vec<ModMenu>,
    slots: Vec<KeptSlot>,
    numbers: Vec<KeptNumber>,
    groups: Vec<(String, Range<usize>)>,
    /// How many slots the last `.slot` or `.slots` made, for the rules that follow it; 0 after another call.
    last_slots: usize,
    pub(crate) holds: bool,
    /// Its item opens in the hand.
    pub(crate) in_hand: bool,
    /// By the slot's name; its number comes with the layout.
    shows: Vec<(String, Shown)>,
    errors: Vec<String>,
}

impl Keeps {
    pub(crate) fn menu(&mut self, menu: ModMenu) {
        self.menus.push(menu);
        self.last_slots = 0;
    }
    pub(crate) fn slot(&mut self, name: &str) {
        self.slots.push(KeptSlot { name: name.to_owned(), accepts: Accepts::Anything });
        self.last_slots = 1;
    }
    pub(crate) fn slots(&mut self, name: &str, count: u32) {
        let first = self.slots.len();
        // Too many is reported by `plan`, without making them all.
        self.slots.extend((0..count.min(MAX_SLOTS + 1)).map(|i| KeptSlot { name: format!("{name}.{i}"), accepts: Accepts::Anything }));
        self.last_slots = self.slots.len() - first;
        if count == 0 {
            self.errors.push(format!("slots \"{name}\": a group has at least one slot"));
        }
        self.groups.push((name.to_owned(), first..self.slots.len()));
    }
    pub(crate) fn number(&mut self, name: &str, max: i32) {
        self.numbers.push(KeptNumber { name: name.to_owned(), max });
        self.last_slots = 0;
    }
    pub(crate) fn shows_items(&self) -> bool {
        !self.shows.is_empty()
    }

    pub(crate) fn shows(&mut self, slot: &str, x: f32, y: f32, z: f32) {
        self.shows.push((slot.to_owned(), Shown { slot: 0, at: [x, y, z], size: 0.5, flat: false, spins: false }));
        self.last_slots = 0;
    }
    /// How the last `shows` is drawn.
    pub(crate) fn shown(&mut self, call: &str, change: impl FnOnce(&mut Shown)) {
        match self.shows.last_mut() {
            Some((_, s)) => change(s),
            None => self.errors.push(format!("{call} goes after a `shows`")),
        }
    }
    /// The last slot's rule; `id` is the item or tag it names.
    pub(crate) fn rule(&mut self, call: &str, id: &str, rule: impl FnOnce(Identifier) -> Accepts) {
        match id.parse() {
            Ok(_) if self.last_slots == 0 => self.errors.push(format!("{call} goes right after a slot")),
            Ok(id) => {
                let accepts = rule(id);
                for s in self.slots.iter_mut().rev().take(self.last_slots) {
                    s.accepts = accepts.clone();
                }
            }
            Err(_) => self.errors.push(format!("{call}: \"{id}\" is not a valid id")),
        }
    }

    /// The block's layout and its screen; `None` when it keeps nothing and has no `on_block_tick` (`ticks`: it needs a
    /// block entity either way), `Err` with every mistake.
    pub(crate) fn plan(mut self, reg: &mut super::Registrar<'_>, key: &Identifier, ticks: bool) -> Result<Option<(KeptLayout, Option<usize>)>, Vec<String>> {
        if !ticks && !self.holds && !self.in_hand && self.shows.is_empty() && self.menus.is_empty() && self.slots.is_empty() && self.numbers.is_empty() {
            return if self.errors.is_empty() { Ok(None) } else { Err(self.errors) };
        }
        let mut problems = std::mem::take(&mut self.errors);
        if self.holds && self.menus.is_empty() && self.slots.is_empty() && self.numbers.is_empty() {
            problems.push("keeps_items_when_broken needs something it keeps (`keeps`, `slot` or `number`)".to_owned());
        }
        if self.in_hand && !(self.holds && !self.menus.is_empty()) {
            problems.push("opens_in_hand needs keeps_items_when_broken and a screen (`keeps`)".to_owned());
        }
        if self.menus.len() > 1 {
            problems.push("keeps more than one screen (a block has one)".to_owned());
        }
        let mut layout = KeptLayout { what: format!("block {key}"), number: "number", slots: Vec::new(), numbers: Vec::new(), groups: Vec::new(), holds: self.holds, owner: reg.owner().to_owned(), shows: Vec::new() };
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
            layout.groups.clone_from(&def.kept.groups);
        }
        let mut names: HashSet<String> =
            layout.slots.iter().map(|s| &s.name).chain(layout.numbers.iter().map(|n| &n.name)).chain(layout.groups.iter().map(|(n, _)| n)).cloned().collect();
        // A group's own slots are named after it.
        let loose = self.slots.iter().enumerate().filter(|(i, _)| !self.groups.iter().any(|(_, at)| at.contains(i))).map(|(_, s)| &s.name);
        for name in loose.chain(self.groups.iter().map(|(n, _)| n)).chain(self.numbers.iter().map(|n| &n.name)) {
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
                // A recipe kind's tag is made after them.
                Accepts::Tag(t) if !super::recipe_kinds::makes_tag(reg, t) => {
                    let error = format!("mod `{}`: block \"{key}\": slot \"{}\": item tag \"{t}\" doesn't exist", reg.owner(), s.name);
                    reg.tags.need("item", t.to_string(), error);
                }
                _ => {}
            }
        }
        for n in self.numbers.iter().filter(|n| n.max < 1) {
            problems.push(format!("number \"{}\": its max {} is not 1 or more", n.name, n.max));
        }
        if layout.slots.len() + self.slots.len() > MAX_SLOTS as usize {
            problems.push(format!("has more than {MAX_SLOTS} slots (its screen's count too)"));
        }
        let first = layout.slots.len();
        layout.groups.extend(self.groups.drain(..).map(|(n, at)| (n, at.start + first..at.end + first)));
        layout.slots.append(&mut self.slots);
        layout.numbers.append(&mut self.numbers);
        if self.shows.len() > MAX_SHOWN {
            problems.push(format!("shows more than {MAX_SHOWN} items"));
        }
        for (name, mut shown) in self.shows.drain(..) {
            match layout.slots.iter().position(|s| s.name == name) {
                Some(slot) => shown.slot = slot,
                None if layout.groups.iter().any(|(n, _)| *n == name) => problems.push(format!("shows \"{name}\": name one slot of the group (\"{name}.0\")")),
                None => problems.push(format!("shows \"{name}\", which is not a slot of it")),
            }
            // Further off, the game wouldn't draw it while the block itself is out of sight.
            if !shown.at.iter().all(|at| (-1.0..=2.0).contains(at)) {
                problems.push(format!("shows \"{name}\": its place must be within -1 to 2 blocks"));
            }
            if !(shown.size > 0.0 && shown.size <= 4.0) {
                problems.push(format!("shows \"{name}\": its size must be above 0, at most 4"));
            }
            layout.shows.push(shown);
        }
        if problems.is_empty() { Ok(Some((layout, menu))) } else { Err(problems) }
    }
}

impl std::fmt::Debug for KeptBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeptBlock").field("layout", &self.layout).field("menu", &self.menu).finish_non_exhaustive()
    }
}

impl KeptBlock {
    pub(crate) fn new(key: Identifier, layout: KeptLayout, menu: Option<usize>, in_hand: bool, name: TextComponent, owner: ModRef, tick: Option<Hook<BlockTickHook>>) -> Self {
        Self { key, layout: Arc::new(layout), menu, in_hand, name, owner, tick }
    }

    pub(crate) fn key(&self) -> &Identifier {
        &self.key
    }

    pub(crate) fn owner(&self) -> &'static str {
        self.owner.id()
    }

    /// What a block keeps, if it keeps something.
    pub(crate) fn of(block: BlockRef) -> Option<&'static Self> {
        super::registered()?.kept.get(&block.id())
    }
}

/// `Registrar::keep_in`: a vanilla block that keeps a screen's slots and bars (step9m.md §4).
pub(crate) fn keep_in(reg: &mut super::Registrar<'_>, key: &str, menu: ModMenu) {
    // A screen that failed to register has reported that itself.
    let (Some(block), Some(_)) = (reg.vanilla_block_named(key, "keep_in:"), menu.0) else { return };
    let two = block.properties.iter().any(|p| p.get_name() == "part" || p.get_name() == "half" && p.get_possible_value_names().contains(&"upper"));
    let why = if reg.registry.block_entity_types.has_block_entity(block) {
        Some("it keeps something of its own".to_owned())
    } else if reg.registry.items.by_block(block).key == vanilla_items::AIR.key {
        Some("it has no item, so nobody can put it down".to_owned())
    } else if two {
        Some("it takes up two blocks".to_owned())
    } else {
        reg.out.kept.get(&block.id()).map(|k| if k.owner.id() == reg.owner { "this mod asked for that twice".to_owned() } else { format!("mod `{}` keeps something in it too", k.owner.id()) })
    };
    if let Some(why) = why {
        reg.error(format_args!("keep_in: nothing can be kept in \"{key}\": {why}"));
        return;
    }
    let mut keeps = Keeps::default();
    keeps.menu(menu);
    match keeps.plan(reg, &block.key, false) {
        Ok(Some((layout, menu))) => {
            let name = super::translated_name("block", &block.key, &super::title_case(&block.key.path));
            reg.out.kept.insert(block.id(), KeptBlock::new(block.key.clone(), layout, menu, false, name, ModRef::of(reg.owner), None));
        }
        Ok(None) => {}
        Err(problems) => problems.into_iter().for_each(|p| reg.error(format_args!("keep_in \"{key}\": {p}"))),
    }
}

/// Registers `weld:block` for every block that keeps something, after all of them. Also when there are none: a
/// type this server doesn't know keeps old chunks on disk (`load`).
pub(crate) fn register_type(reg: &mut super::Registrar<'_>) {
    let mut blocks: Vec<BlockRef> = reg.out.kept.keys().filter_map(|id| reg.registry.blocks.by_id(*id)).collect();
    blocks.sort_unstable_by_key(|b| b.id());
    let entity_type = BlockEntityType { key: type_key(), valid_blocks: Box::leak(blocks.into_boxed_slice()) };
    reg.registry.block_entity_types.register(Box::leak(Box::new(entity_type)));
}

pub(crate) const fn type_key() -> Identifier {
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

/// Hook (`after` on `get_all` in `FullChunkRef::extract_chunk_data`): an unknown type number disconnects a client (bug F4),
/// so `weld:block` is only sent for blocks that show items, whose bundle makes Weld Client know it.
pub fn hide_from_clients<C>(_chunk: &C, entities: &mut Vec<SharedBlockEntity>) {
    entities.retain(|e| e.downcast_ref::<WeldBlockEntity>().is_none_or(|e| !e.store.layout.shows.is_empty() && clients_know()));
}

/// Whether every client knows `weld:block`: not with `require_companion = false`, where players may join without Weld
/// Client. Once it was off it stays off until a restart, as such a player may still be here.
fn clients_know() -> bool {
    static TOLD: AtomicBool = AtomicBool::new(false);
    let know = everyone_has_client();
    if !know && !TOLD.swap(true, Ordering::AcqRel) {
        log::warn!("[Weld API] items aren't shown on blocks: with `require_companion = false`, players without Weld Client would be disconnected by them");
    }
    know
}

/// Whether every player has had Weld Client since the start.
pub(crate) fn everyone_has_client() -> bool {
    static OFF: AtomicBool = AtomicBool::new(false);
    still_on(super::companion::settings().require_companion, &OFF)
}

fn still_on(required: bool, off: &AtomicBool) -> bool {
    if !required {
        off.store(true, Ordering::Release);
    }
    !off.load(Ordering::Acquire)
}

pub(crate) fn new_entity(level: Weak<World>, pos: BlockPos, state: BlockStateId) -> SharedBlockEntity {
    Arc::new(WeldBlockEntity::new(level, pos, state))
}

// ---- The block entity ----

/// The slots of one block. Its methods stay in its own storage (`Container`'s locking contract).
pub(crate) struct KeptContainer {
    layout: Arc<KeptLayout>,
    items: Vec<ItemStack>,
    /// Someone may have changed an item (SteelMC asks for `items_mut` to look, too): a sleeping block compares then.
    touched: Arc<AtomicBool>,
    /// The items when the block fell asleep.
    slept_with: Vec<ItemStack>,
    /// As `touched`, for `tell_shown`.
    unseen: Arc<AtomicBool>,
}

impl KeptContainer {
    /// The block sleeps from here: with these items.
    fn fall_asleep(&mut self) {
        self.slept_with.clone_from(&self.items);
        self.touched.store(false, Ordering::Release);
    }

    fn changed_since_asleep(&self) -> bool {
        self.items.len() != self.slept_with.len() || self.items.iter().zip(&self.slept_with).any(|(a, b)| !same_stack(a, b))
    }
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
        self.touched.store(true, Ordering::Release);
        self.unseen.store(true, Ordering::Release);
        &mut self.items
    }
    fn set_changed(&mut self) {}
    fn can_place_item(&self, slot: usize, stack: &ItemStack) -> bool {
        self.layout.slots.get(slot).is_some_and(|s| slots::accepts(&s.accepts, stack)) && (!self.layout.holds || slots::may_nest(stack))
    }
    /// Other blocks take from the outputs, or from every slot of a block without one.
    fn can_take_item_through_face(&self, slot: usize, _stack: &ItemStack, _direction: Direction) -> bool {
        let output = |s: &KeptSlot| s.accepts == Accepts::Nothing;
        self.layout.slots.get(slot).is_some_and(output) || !self.layout.slots.iter().any(output)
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
    /// What comparators read (`set_signal`); below 0: how full it is. Written as the numbers.
    signal: AtomicI32,
    /// `AWAKE`, `ASLEEP`, or in how many ticks it wakes by itself.
    sleep: AtomicU32,
    /// Counts what woke it, so a tick that falls asleep doesn't miss what happened while it ran.
    wakes: AtomicU32,
    /// `KeptContainer::touched`, readable without its lock.
    touched: Arc<AtomicBool>,
    /// The players with a screen of it open, once per screen (`Viewer`).
    viewers: SyncMutex<Vec<Uuid>>,
}

const AWAKE: u32 = 0;
const ASLEEP: u32 = u32::MAX;

/// An open screen of a block, counted while it lives.
pub(crate) struct Viewer(Arc<KeptStore>, Uuid);

impl Viewer {
    pub(crate) fn new(store: &Arc<KeptStore>, player: Uuid) -> Self {
        store.viewers.lock().push(player);
        store.wake();
        Self(Arc::clone(store), player)
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        let mut viewers = self.0.viewers.lock();
        if let Some(i) = viewers.iter().position(|p| *p == self.1) {
            viewers.swap_remove(i);
        }
        drop(viewers);
        self.0.wake();
    }
}

impl KeptStore {
    #[cfg(test)]
    pub(crate) fn items(&self) -> &SyncMutex<KeptContainer> {
        &self.items
    }

    /// Its `on_block_tick` runs again from the next tick on.
    pub(crate) fn wake(&self) {
        self.wakes.fetch_add(1, Ordering::SeqCst);
        self.sleep.store(AWAKE, Ordering::SeqCst);
    }

    /// Whether it works this tick; a sleeper's time passes. Called once a tick.
    fn due(&self) -> bool {
        let left = self.sleep.load(Ordering::SeqCst);
        if left == AWAKE {
            return true;
        }
        if self.touched.load(Ordering::Acquire) {
            let container = self.items.lock();
            self.touched.store(false, Ordering::Release);
            if container.changed_since_asleep() {
                self.sleep.store(AWAKE, Ordering::SeqCst);
                return true;
            }
        }
        if left == ASLEEP {
            return false;
        }
        // Unless it was woken just now.
        self.sleep.compare_exchange(left, left - 1, Ordering::SeqCst, Ordering::SeqCst).is_err() || left - 1 == AWAKE
    }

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
    /// As `properties` has it, which doesn't tell.
    lock: SyncMutex<LockCode>,
    /// What was in it left with its item (`keeps_items_when_broken`): its drops leave that item out.
    left: AtomicBool,
    /// An item may have changed since clients were told what it shows (`tell_shown`).
    unseen: Arc<AtomicBool>,
    /// What they were told, one per `shows`.
    told: SyncMutex<Vec<ItemStack>>,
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
        let touched = Arc::new(AtomicBool::new(false));
        let unseen = Arc::new(AtomicBool::new(false));
        let told = SyncMutex::new(vec![ItemStack::empty(); layout.shows.len()]);
        let items = Arc::new(SyncMutex::new(KeptContainer {
            layout: Arc::clone(&layout),
            items: vec![ItemStack::empty(); layout.slots.len()],
            touched: Arc::clone(&touched),
            slept_with: Vec::new(),
            unseen: Arc::clone(&unseen),
        }));
        let shared: crate::inventory::lock::SharedContainer = Arc::<SyncMutex<KeptContainer>>::clone(&items);
        let container = ContainerRef::owned_by_block_entity(shared, Arc::clone(&base));
        let numbers = layout.numbers.iter().map(|_| AtomicI32::new(0)).collect();
        let store = Arc::new(KeptStore {
            base,
            level,
            pos,
            layout,
            container,
            items,
            numbers,
            signal: AtomicI32::new(-1),
            sleep: AtomicU32::new(AWAKE),
            wakes: AtomicU32::new(0),
            touched,
            viewers: SyncMutex::new(Vec::new()),
        });
        Self { store, properties: ContainerProperties::default(), leftovers: SyncMutex::new(Vec::new()), kept, lock: SyncMutex::new(LockCode::NO_LOCK), left: AtomicBool::new(false), unseen, told }
    }

    /// The shown stacks, as they are now.
    fn shown(&self) -> Vec<ItemStack> {
        let container = self.store.items.lock();
        self.store.layout.shows.iter().map(|s| container.items[s.slot].clone()).collect()
    }

    /// Tells the players around when something it shows changed; whether it did (bug F16). Every tick of such a block, so it
    /// only looks after someone had the items in hand.
    fn tell_shown(&self, world: &World) -> bool {
        if self.store.layout.shows.is_empty() || !self.unseen.swap(false, Ordering::AcqRel) {
            return false;
        }
        let now = self.shown();
        {
            let mut told = self.told.lock();
            if told.iter().zip(&now).all(|(a, b)| same_stack(a, b)) {
                return false;
            }
            *told = now;
        }
        world.broadcast_block_entity_if_needed(self.store.pos);
        true
    }

    /// Whether there's something in it that its item would hold.
    fn is_filled(&self, items: &[ItemStack]) -> bool {
        items.iter().any(|s| !s.is_empty()) || self.store.numbers.iter().any(|n| n.load(Ordering::Relaxed) > 0)
    }

    /// What its item holds of it: the items as a shulker box's (players see them in its tooltip), and in the custom data
    /// each one's slot by name, the numbers and the signal.
    fn contents(&self, items: &[ItemStack], components: &mut DataComponentMap) {
        components.set(CUSTOM_NAME, self.properties.custom_name());
        let lock = self.lock.lock().clone();
        components.set(LOCK, (lock != LockCode::NO_LOCK).then_some(lock));
        // Any other block's items drop beside it: on its item too, a loot file could copy them (bug F18).
        if !self.store.layout.holds {
            return;
        }
        let held = items.iter().map(|s| if s.is_empty() { None } else { ItemStackTemplate::from_stack(s).ok() }).collect();
        components.set(CONTAINER, Some(ItemContainerContents::new(held).expect("checked at registration: 256 slots at most")));
        let layout = &self.store.layout;
        let mut data = NbtCompound::new();
        data.insert("slots", NbtTag::List(NbtList::String(layout.slots.iter().map(|s| s.name.as_str().into()).collect())));
        self.save_numbers(&mut data);
        let mut custom = NbtCompound::new();
        custom.insert(HELD_KEY, data);
        components.set(CUSTOM_DATA, CustomData::try_from_compound(custom));
    }

    fn save_numbers(&self, nbt: &mut NbtCompound) {
        let mut numbers = NbtCompound::new();
        for (number, value) in self.store.layout.numbers.iter().zip(self.store.numbers()).filter(|(_, v)| *v != 0) {
            numbers.insert(number.name.as_str(), value);
        }
        if !numbers.is_empty() {
            nbt.insert("numbers", numbers);
        }
        let signal = self.store.signal.load(Ordering::Relaxed);
        if signal >= 0 {
            nbt.insert("signal", signal);
        }
    }
}

/// Under this key an item's custom data has what a block kept, beside its items.
pub(crate) const HELD_KEY: &str = "weld:kept";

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
        *self.lock.lock() = nbt.get("lock").and_then(|tag| LockCode::from_nbt_tag(tag)).unwrap_or(LockCode::NO_LOCK);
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
        // Loaded with its chunk, whose packet says what it shows.
        *self.told.lock() = layout.shows.iter().map(|s| container.items[s.slot].clone()).collect();
        let saved = nbt.compound("numbers");
        for (number, value) in layout.numbers.iter().zip(&*self.store.numbers) {
            let n = saved.as_ref().and_then(|c| c.int(&number.name)).unwrap_or(0);
            value.store(n.clamp(0, number.max), Ordering::Relaxed);
        }
        self.store.signal.store(nbt.int("signal").map_or(-1, |n| n.clamp(0, 15)), Ordering::Relaxed);
        self.store.wake();
    }

    fn save_additional(&self, nbt: &mut NbtCompound) {
        self.properties.save(nbt);
        // For a removal, which reads chunks without their blocks' positions at hand (`removal::stopped_keeping`).
        nbt.insert("block", self.kept.key.to_string());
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
        self.save_numbers(nbt);
    }

    /// The block goes: everything in it drops, as a chest's; or its item with everything in it, for one that keeps its
    /// items. The one place where that item is made, whoever breaks the block (bug F18).
    fn pre_remove_side_effects(&self, pos: BlockPos, state: BlockStateId) {
        let mut out = Vec::new();
        {
            let mut container = self.store.items.lock();
            let item = REGISTRY.items.by_block(state.get_block());
            if self.store.layout.holds && item.key != vanilla_items::AIR.key && self.is_filled(&container.items) {
                let mut components = DataComponentMap::new();
                self.contents(&container.items, &mut components);
                let mut patch = DataComponentPatch::new();
                for (key, value) in components.iter() {
                    patch.set_raw(key.clone(), value.clone());
                }
                // Two filled ones don't stack, also when they hold the same.
                patch.set(MAX_STACK_SIZE, 1);
                out.push(ItemStack::with_count_and_patch(item, 1, patch));
                self.left.store(true, Ordering::Release);
                for s in container.items.iter_mut().filter(|s| ItemStackTemplate::from_stack(s).is_ok()) {
                    *s = ItemStack::empty();
                }
            }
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
        *self.lock.lock() = components.get_or_default(LOCK, LockCode::NO_LOCK);
        if !self.store.layout.holds {
            return;
        }
        let (contents, custom) = (components.get_or_default(CONTAINER, ItemContainerContents::empty()), components.get(CUSTOM_DATA));
        let _ = components.get(MAX_STACK_SIZE);
        let found = bag::read(&self.store.layout, &contents, custom.as_ref());
        let mut container = self.store.items.lock();
        let mut leftovers = self.leftovers.lock();
        container.items = found.items;
        self.unseen.store(true, Ordering::Release);
        *leftovers = found.leftovers.into_iter().map(|(slot, stack)| Leftover { slot, at: 0, stack }).collect();
        for (value, n) in self.store.numbers.iter().zip(found.numbers) {
            value.store(n, Ordering::Relaxed);
        }
        self.store.signal.store(found.signal, Ordering::Relaxed);
        self.store.wake();
    }

    fn collect_implicit_components(&self, components: &mut DataComponentMap) {
        let container = self.store.items.lock();
        self.contents(&container.items, components);
    }

    fn container_ref(&self) -> Option<ContainerRef> {
        Some(self.store.container.clone())
    }

    /// What clients get: only the stacks it shows, by their number, so nobody can read the other slots (bug F16).
    fn get_update_tag(&self) -> Option<NbtCompound> {
        if self.store.layout.shows.is_empty() || !clients_know() {
            return None;
        }
        let mut shown = NbtCompound::new();
        for (i, stack) in self.shown().iter().enumerate().filter(|(_, s)| !s.is_empty()) {
            shown.insert(i.to_string(), stack.to_nbt_tag_ref());
        }
        let mut tag = NbtCompound::new();
        tag.insert("shown", shown);
        Some(tag)
    }

    fn as_nameable(&self) -> Option<&dyn Nameable> {
        Some(self)
    }
}

/// Whether the block's item leaves, or left, with what was in it (`keeps_items_when_broken`): its drops then don't have
/// that item too. `handed` is the block entity SteelMC hands the drops; not everyone does, so else the world's.
pub(crate) fn leaves_as_item(world: &World, pos: BlockPos, handed: Option<&dyn BlockEntity>) -> bool {
    let leaves = |e: &dyn BlockEntity| {
        e.downcast_ref::<WeldBlockEntity>().is_some_and(|e| e.left.load(Ordering::Acquire) || e.is_filled(&e.store.items.lock().items))
    };
    match handed {
        Some(entity) => leaves(entity),
        None => world.get_block_entity(pos).is_some_and(|e| leaves(&*e)),
    }
}

/// Hook (`after` on `get_block_entity` in `destroy_block_with_limit`): SteelMC empties a container there itself, before the
/// block goes. Not one whose item holds its items: that takes them along.
pub fn dont_empty(_world: &Arc<World>, entity: &mut Option<SharedBlockEntity>) {
    let holds = |e: &SharedBlockEntity| e.downcast_ref::<WeldBlockEntity>().is_some_and(|e| e.store.layout.holds);
    if entity.as_ref().is_some_and(holds) {
        *entity = None;
    }
}

// ---- What a hook gets ----

/// The block's slots and numbers, lent to one hook call (`ctx.kept()`; a screen's `MenuContext` has the same calls).
/// Changes happen at once. A name it doesn't have fails the hook.
pub struct Kept {
    layout: Arc<KeptLayout>,
    /// The block, for a block's; `None` for a screen's own container.
    store: Option<Arc<KeptStore>>,
    /// The bag, for a bag's screen: its stack is written with the last word of the hook.
    bag: Option<Arc<bag::Bag>>,
    storage: ContainerId,
    /// Shared in a `Batch`.
    guard: Rc<RefCell<ContainerLockGuard>>,
    /// Written back when the hook is done.
    numbers: Vec<Cell<i32>>,
    /// What comparators read, as the numbers (below 0: how full it is).
    signal: Cell<i32>,
    /// Whether an item really changed (a read isn't one).
    changed: Cell<bool>,
    /// Asked for by the hook (`sleep`, `sleep_for`), and the block's `wakes` when it was lent.
    sleep: Cell<Option<u32>>,
    wakes: u32,
    /// Lent to the block's own `on_block_tick`: what that changes doesn't wake it.
    working: bool,
    /// The player the hook is about, whose inventory is locked too: its container, which hand, and creative mode.
    player: Option<(ContainerId, Hand, bool)>,
    /// What it sends the viewers, once the locks are let go.
    sends: RefCell<Vec<(String, Vec<u8>)>>,
}

impl Kept {
    /// Over containers already locked; `None` when the block has gone meanwhile.
    pub(crate) fn new(layout: Arc<KeptLayout>, store: Option<Arc<KeptStore>>, storage: ContainerId, guard: ContainerLockGuard, numbers: &[i32]) -> Option<Self> {
        Self::over(layout, store, storage, Rc::new(RefCell::new(guard)), numbers)
    }

    fn over(layout: Arc<KeptLayout>, store: Option<Arc<KeptStore>>, storage: ContainerId, guard: Rc<RefCell<ContainerLockGuard>>, numbers: &[i32]) -> Option<Self> {
        if store.as_ref().is_some_and(|s| s.is_gone()) {
            return None;
        }
        let numbers = numbers.iter().map(|&n| Cell::new(n)).collect();
        let signal = Cell::new(store.as_ref().map_or(-1, |s| s.signal.load(Ordering::Relaxed)));
        let wakes = store.as_ref().map_or(0, |s| s.wakes.load(Ordering::SeqCst));
        let (changed, sleep) = (Cell::new(false), Cell::new(None));
        Some(Self { layout, store, bag: None, storage, guard, numbers, signal, changed, sleep, wakes, working: false, player: None, sends: RefCell::default() })
    }

    /// For a hook about a player: `put_held` and `give` work on their inventory, which must be locked with it.
    pub(crate) fn with_player(mut self, player: &Player, hand: Hand) -> Self {
        self.player = Some((ContainerRef::from(&player.inventory).container_id(), hand, player.has_infinite_materials()));
        self
    }

    /// For a bag's screen.
    pub(crate) fn with_bag(mut self, bag: Option<Arc<bag::Bag>>) -> Self {
        if let Some(bag) = &bag {
            self.signal.set(bag.signal());
        }
        self.bag = bag;
        self
    }

    fn purse(&self) -> Option<Purse> {
        let (id, hand, creative) = self.player?;
        Some(Purse::of(self.guard.borrow().get_typed::<PlayerInventory>(id)?, hand, creative))
    }

    fn put_purse_back(&self, purse: Purse) {
        if let Some((id, ..)) = self.player
            && let Some(inventory) = self.guard.borrow_mut().get_typed_mut::<PlayerInventory>(id)
        {
            purse.put_back(inventory);
        }
    }

    /// `put_held` or `give`: `f` on the slots and the inventory.
    fn trade(&self, f: impl FnOnce(&mut [ItemStack], &mut Purse) -> i32) -> i32 {
        let mut purse = self.purse().expect("a hook about a player");
        let moved = self.with(|c| f(c.items_mut(), &mut purse));
        if moved > 0 {
            self.put_purse_back(purse);
            self.changed.set(true);
        }
        moved
    }

    pub(crate) fn put_held(&self, slot: &str, n: i32) -> i32 {
        let to = self.layout.slot(slot);
        self.trade(|slots, purse| self.layout.put_held(slots, to, purse, n))
    }

    pub(crate) fn give(&self, slot: &str, n: i32) -> i32 {
        let from = self.layout.slot(slot);
        self.trade(|slots, purse| self.layout.give(slots, from, purse, n))
    }

    /// Locks what the block at `pos` keeps (and the player's inventory, with one) for a hook of the block; `None`
    /// when it's gone, or from inside a mod.
    pub(crate) fn lend(world: &Arc<World>, pos: BlockPos, player: Option<&Player>) -> Option<Self> {
        if super::hooks::inside_mod() {
            return None;
        }
        Self::lend_store(KeptStore::at(world, pos)?, player)
    }

    fn lend_store(store: Arc<KeptStore>, player: Option<&Player>) -> Option<Self> {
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
        let numbers: Vec<i32> = self.numbers.iter().map(Cell::get).collect();
        if let Some(bag) = &self.bag {
            bag.write(&mut self.guard.borrow_mut(), &numbers, self.signal.get());
        }
        if let Some(news) = self.settle() {
            news.tell();
        }
        numbers
    }

    /// `finish` up to letting go of the locks (in a `Batch`, the last one does).
    fn settle(self) -> Option<News> {
        let store = self.store.clone()?;
        let mut moved = false;
        for (kept, now) in store.numbers.iter().zip(&self.numbers) {
            moved |= kept.swap(now.get(), Ordering::Relaxed) != now.get();
        }
        let signalled = store.signal.swap(self.signal.get(), Ordering::Relaxed) != self.signal.get();
        let changed = self.changed.get() || signalled;
        if let Some(ticks) = self.sleep.get() {
            self.with(|c| c.downcast_mut::<KeptContainer>().expect("a block's container").fall_asleep());
            store.sleep.store(ticks, Ordering::SeqCst);
            if store.wakes.load(Ordering::SeqCst) != self.wakes {
                store.sleep.store(AWAKE, Ordering::SeqCst);
            }
        } else if !self.working && (changed || moved) {
            store.wake();
        }
        Some(News { store, changed, moved, sends: self.sends.take() })
    }

    fn with<R>(&self, f: impl FnOnce(&mut dyn Container) -> R) -> R {
        f(self.guard.borrow_mut().get_mut(self.storage).expect("locked for this call"))
    }

    /// What's in a slot; of a grid (by its own name), its first stack.
    #[must_use]
    pub fn item(&self, slot: &str) -> Held {
        let at = self.layout.slot(slot);
        Held::new(self.with(|c| self.layout.item(c.items(), at)))
    }

    /// How many items are in a slot, or in a whole grid. The other calls take a grid's name too, for all its slots.
    #[must_use]
    pub fn count(&self, slot: &str) -> i32 {
        let at = self.layout.slot(slot);
        self.with(|c| self.layout.count(c.items(), at))
    }

    /// The names of a grid's slots, "items.0" and on.
    #[must_use]
    pub fn slots(&self, group: &str) -> Vec<String> {
        self.layout.names(group).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Removes up to `n` items from a slot; returns how many were removed (they're gone).
    pub fn remove(&self, slot: &str, n: i32) -> i32 {
        let at = self.layout.slot(slot);
        let removed = self.with(|c| self.layout.remove(c.items_mut(), at, n));
        self.changed.set(self.changed.get() || removed > 0);
        removed
    }

    /// Puts up to `n` of `item` in a slot (on what's there, if it's the same item); returns how many didn't
    /// fit. The slot's `accepts` is for players and other blocks, not for the mod.
    pub fn insert(&self, slot: &str, item: &str, n: i32) -> i32 {
        let at = self.layout.slot(slot);
        let left = self.with(|c| self.layout.insert(c.items_mut(), at, item, n)).unwrap_or_else(|e| panic!("{e}"));
        self.changed.set(self.changed.get() || left < n);
        left
    }

    /// Puts an item with its values in a slot, as `insert`; returns how many didn't fit.
    pub fn insert_item(&self, slot: &str, item: super::values::Item) -> i32 {
        let at = self.layout.slot(slot);
        let stack = item.stack().unwrap_or_else(|e| panic!("{e}"));
        let n = stack.count();
        let left = self.with(|c| self.layout.insert_stack(c.items_mut(), at, stack));
        self.changed.set(self.changed.get() || left < n);
        left
    }

    /// Sets a value of the item in a slot (of a grid, of its first), at once: `ctx.set_value("wand", &charge, 100)`. Read it with
    /// `charge.get(&ctx.item("wand"))`.
    pub fn set_value<T: Serialize + DeserializeOwned>(&self, slot: &str, data: &super::values::ItemData<T>, value: T) {
        if let Some((key, bytes)) = data.bytes(&value) {
            self.put_value(slot, key, Some(&bytes));
        }
    }

    /// Removes one.
    pub fn remove_value<T: Serialize + DeserializeOwned>(&self, slot: &str, data: &super::values::ItemData<T>) {
        self.put_value(slot, data.key(), None);
    }

    fn put_value(&self, slot: &str, key: &str, value: Option<&[u8]>) {
        let at = self.layout.slot(slot);
        let changed = self.with(|c| self.layout.put_value(c.items_mut(), at, key, value)).unwrap_or_else(|e| panic!("{e}"));
        self.changed.set(self.changed.get() || changed);
    }

    /// Moves `n` items from one slot to another, all or nothing: `false` (and nothing moved) when `from` has
    /// fewer or `to` has no room for them.
    pub fn move_items(&self, from: &str, to: &str, n: i32) -> bool {
        let (from, to) = (self.layout.slot(from), self.layout.slot(to));
        let moved = self.with(|c| self.layout.move_items(c.items_mut(), from, to, n));
        self.changed.set(self.changed.get() || (moved && n > 0));
        moved
    }

    /// What the item in a slot becomes in a furnace, by the server's recipes (mods' and data packs' too): `how` is
    /// "smelting", "blasting", "smoking" or "campfire_cooking".
    #[must_use]
    pub fn cooked(&self, how: &str, slot: &str) -> Option<Cooked> {
        slots::cooked(how, &self.item(slot).stack).unwrap_or_else(|e| panic!("{e}"))
    }

    /// The kind's recipe (`Registrar::recipe_kind`) that fits what's in these slots; a grid's name is all its slots. Every full slot is used by
    /// one of its ingredients. One that needs a tool isn't found: see `recipe_with_tool`.
    #[must_use]
    pub fn recipe(&self, kind: ModRecipeKind, slots: &[&str]) -> Option<KindRecipe> {
        self.find_recipe(kind, slots, None)
    }

    /// As `recipe`, also one that needs this tool: `ctx.held()`, or a slot's `ctx.item("tool")`.
    #[must_use]
    pub fn recipe_with_tool(&self, kind: ModRecipeKind, slots: &[&str], tool: &Held) -> Option<KindRecipe> {
        self.find_recipe(kind, slots, Some(&tool.stack))
    }

    fn find_recipe(&self, kind: ModRecipeKind, slots: &[&str], tool: Option<&ItemStack>) -> Option<KindRecipe> {
        let names: Vec<String> = slots.iter().map(|s| (*s).to_owned()).collect();
        self.with(|c| self.layout.recipe(c.items(), kind.key(), &names, tool)).unwrap_or_else(|e| panic!("{e}"))
    }

    /// Makes a recipe once: takes its ingredients (an empty bucket stays) and puts its results in `to`, by their chances. All or nothing:
    /// `false` when the slots changed or `to` hasn't room for every result.
    pub fn craft(&self, recipe: &KindRecipe, to: &str) -> bool {
        let to = self.layout.slot(to);
        let done = self.with(|c| self.layout.craft(c.items_mut(), &recipe.id, &recipe.slots, to)).unwrap_or_else(|e| panic!("{e}"));
        self.changed.set(self.changed.get() || done);
        done
    }

    /// How long the item in a slot burns as fuel, in ticks; 0 when it's none.
    #[must_use]
    pub fn fuel_ticks(&self, slot: &str) -> i32 {
        slots::fuel_ticks(&self.item(slot).stack)
    }

    /// Sends `data` on `channel` to the mod's client part of every player who has the block's screen open, when the hook
    /// is done.
    pub fn send_to_viewers(&self, channel: &str, data: &[u8]) {
        if self.viewers() > 0 {
            self.sends.borrow_mut().push((channel.to_owned(), data.to_vec()));
        }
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

    /// Turns `n` items of one slot into `m` of `item` in another, both or neither: `false` (and nothing changed) when
    /// `from` has fewer than `n` or `to` has no room for `m`. The one call a machine needs per product.
    pub fn convert(&self, from: &str, n: i32, to: &str, item: &str, m: i32) -> bool {
        let (from, to) = (self.layout.slot(from), self.layout.slot(to));
        let done = self.with(|c| self.layout.convert(c.items_mut(), from, n, to, item, m)).unwrap_or_else(|e| panic!("{e}"));
        self.changed.set(self.changed.get() || (done && n + m > 0));
        done
    }

    /// No more `on_block_tick` until something else changes a slot or number, the block is used, a neighbour changes, a
    /// screen of it opens or closes, or its chunk loads again. What this very call changes doesn't count.
    pub fn sleep(&self) {
        self.sleep.set(Some(ASLEEP));
    }

    /// As `sleep`, but the next `on_block_tick` comes in `ticks` ticks at the latest: `sleep_for(20)` works once a
    /// second.
    pub fn sleep_for(&self, ticks: i32) {
        self.sleep.set(nap(ticks));
    }

    /// How many players have its screen open now.
    #[must_use]
    pub fn viewers(&self) -> i32 {
        self.store.as_ref().map_or(0, |s| i32::try_from(s.viewers.lock().len()).unwrap_or(i32::MAX))
    }

    /// What comparators read from now on, 0 to 15; `None`: how full it is, as a chest (that's also the default).
    pub fn set_signal(&self, signal: Option<i32>) {
        self.signal.set(kept_signal(signal));
    }

    /// A copy for a WebAssembly hook to work on (`put_back` after).
    pub(crate) fn copy(&self) -> SharedCopy {
        Arc::new(SyncMutex::new(KeptCopy {
            layout: Arc::clone(&self.layout),
            slots: self.with(|c| c.items().to_vec()),
            numbers: self.numbers.iter().map(Cell::get).collect(),
            signal: self.signal.get(),
            sleep: None,
            viewers: self.viewers(),
            purse: self.purse(),
            sends: Vec::new(),
        }))
    }

    /// Puts back what a WebAssembly hook changed in its `copy`.
    pub(crate) fn put_back(&self, copy: &SharedCopy) {
        let mut copy = copy.lock();
        let changed = self.with(|c| {
            let mut changed = false;
            for (i, s) in std::mem::take(&mut copy.slots).into_iter().enumerate() {
                let old = c.get_item(i);
                if !same_stack(old, &s) {
                    c.set_item(i, s);
                    changed = true;
                }
            }
            changed
        });
        self.changed.set(self.changed.get() || changed);
        for (cell, &n) in self.numbers.iter().zip(&copy.numbers) {
            cell.set(n);
        }
        self.signal.set(copy.signal);
        self.sleep.set(copy.sleep);
        if let Some(purse) = copy.purse.take() {
            self.put_purse_back(purse);
        }
        self.sends.borrow_mut().append(&mut copy.sends);
    }
}

/// What a lent block's owner still has to hear once every lock is let go.
struct News {
    store: Arc<KeptStore>,
    changed: bool,
    moved: bool,
    sends: Vec<(String, Vec<u8>)>,
}

impl News {
    fn tell(self) {
        if self.changed {
            // Unsaved, and comparators read it again.
            self.store.base.set_changed();
        } else if self.moved && let Some(world) = self.store.level.upgrade() {
            // Only unsaved: a working machine changes a number every tick.
            world.mark_chunk_dirty(ChunkPos::from_block_pos(self.store.pos));
        }
        if self.sends.is_empty() {
            return;
        }
        let viewers = self.store.viewers.lock().clone();
        let Some(world) = self.store.level.upgrade() else { return };
        world.players.iter_players(|_, p| {
            if viewers.contains(&p.gameprofile.id()) {
                for (channel, data) in &self.sends {
                    super::messages::send(p, &self.store.layout.owner, channel, data);
                }
            }
            true
        });
    }
}

/// What a WebAssembly hook works on: a copy of the slots and numbers, put back when the hook returns without failing.
/// `Kept`'s calls, with a wrong name as an `Err`.
pub(crate) struct KeptCopy {
    layout: Arc<KeptLayout>,
    slots: Vec<ItemStack>,
    numbers: Vec<i32>,
    signal: i32,
    sleep: Option<u32>,
    viewers: i32,
    /// The inventory of the player the hook is about.
    purse: Option<Purse>,
    /// What it sends the viewers, once it's done.
    sends: Vec<(String, Vec<u8>)>,
}

/// Shared between the call and the handles the package holds to it.
pub(crate) type SharedCopy = Arc<SyncMutex<KeptCopy>>;

impl KeptCopy {
    pub(crate) fn item(&self, slot: &str) -> Result<ItemStack, String> {
        Ok(self.layout.item(&self.slots, self.layout.find_slot(slot)?))
    }
    pub(crate) fn count(&self, slot: &str) -> Result<i32, String> {
        Ok(self.layout.count(&self.slots, self.layout.find_slot(slot)?))
    }
    pub(crate) fn names(&self, group: &str) -> Result<Vec<String>, String> {
        self.layout.names(group)
    }
    pub(crate) fn remove(&mut self, slot: &str, n: i32) -> Result<i32, String> {
        let at = self.layout.find_slot(slot)?;
        Ok(self.layout.remove(&mut self.slots, at, n))
    }
    pub(crate) fn insert(&mut self, slot: &str, item: &str, n: i32) -> Result<i32, String> {
        let at = self.layout.find_slot(slot)?;
        self.layout.insert(&mut self.slots, at, item, n)
    }
    pub(crate) fn insert_item(&mut self, slot: &str, item: &super::values::Item) -> Result<i32, String> {
        let at = self.layout.find_slot(slot)?;
        Ok(self.layout.insert_stack(&mut self.slots, at, item.stack()?))
    }
    pub(crate) fn put_value(&mut self, slot: &str, key: &str, value: Option<&[u8]>) -> Result<(), String> {
        let at = self.layout.find_slot(slot)?;
        self.layout.put_value(&mut self.slots, at, key, value).map(drop)
    }
    pub(crate) fn move_items(&mut self, from: &str, to: &str, n: i32) -> Result<bool, String> {
        let (from, to) = (self.layout.find_slot(from)?, self.layout.find_slot(to)?);
        Ok(self.layout.move_items(&mut self.slots, from, to, n))
    }
    pub(crate) fn convert(&mut self, from: &str, n: i32, to: &str, item: &str, m: i32) -> Result<bool, String> {
        let (from, to) = (self.layout.find_slot(from)?, self.layout.find_slot(to)?);
        self.layout.convert(&mut self.slots, from, n, to, item, m)
    }
    pub(crate) fn recipe(&self, kind: &str, names: &[String], tool: Option<&ItemStack>) -> Result<Option<KindRecipe>, String> {
        self.layout.recipe(&self.slots, kind, names, tool)
    }
    pub(crate) fn craft(&mut self, id: &str, names: &[String], to: &str) -> Result<bool, String> {
        let to = self.layout.find_slot(to)?;
        self.layout.craft(&mut self.slots, id, names, to)
    }
    pub(crate) fn put_held(&mut self, slot: &str, n: i32) -> Result<i32, String> {
        let to = self.layout.find_slot(slot)?;
        let purse = self.purse.as_mut().ok_or("put_held needs a player")?;
        Ok(self.layout.put_held(&mut self.slots, to, purse, n))
    }
    pub(crate) fn give(&mut self, slot: &str, n: i32) -> Result<i32, String> {
        let from = self.layout.find_slot(slot)?;
        let purse = self.purse.as_mut().ok_or("give needs a player")?;
        Ok(self.layout.give(&mut self.slots, from, purse, n))
    }
    pub(crate) fn send_to_viewers(&mut self, channel: String, data: Vec<u8>) -> Result<(), String> {
        if self.sends.len() >= super::package::MAX_SENDS {
            return Err(format!("send_to_viewers: more than {} messages in one call", super::package::MAX_SENDS));
        }
        if self.viewers > 0 {
            self.sends.push((channel, data));
        }
        Ok(())
    }
    pub(crate) fn data(&self, name: &str) -> Result<i32, String> {
        Ok(self.numbers[self.layout.find_number(name)?])
    }
    pub(crate) fn set_data(&mut self, name: &str, value: i32) -> Result<(), String> {
        let i = self.layout.find_number(name)?;
        self.numbers[i] = value.clamp(0, self.layout.numbers[i].max);
        Ok(())
    }
    pub(crate) fn sleep(&mut self) {
        self.sleep = Some(ASLEEP);
    }
    pub(crate) fn sleep_for(&mut self, ticks: i32) {
        self.sleep = nap(ticks);
    }
    pub(crate) const fn viewers(&self) -> i32 {
        self.viewers
    }
    pub(crate) fn set_signal(&mut self, signal: Option<i32>) {
        self.signal = kept_signal(signal);
    }
}

/// What several blocks keep, locked together for one call into a package (SteelMC's own order, so no two calls wait for
/// each other). A block listed twice is lent once: both of its hooks work on the same copy.
pub(crate) struct Batch {
    kept: Vec<Kept>,
    copies: HashMap<BlockPos, SharedCopy>,
}

impl Batch {
    /// `working`: for the blocks' own `on_block_tick`.
    pub(crate) fn lend(stores: Vec<Arc<KeptStore>>, working: bool) -> Self {
        let mut batch = Self { kept: Vec::with_capacity(stores.len()), copies: HashMap::new() };
        if stores.is_empty() || super::hooks::inside_mod() {
            return batch;
        }
        let containers: Vec<ContainerRef> = stores.iter().map(|s| s.container.clone()).collect();
        let guard = Rc::new(RefCell::new(ContainerLockGuard::lock_storage(&containers)));
        for store in stores {
            let pos = store.pos;
            if batch.copies.contains_key(&pos) {
                continue;
            }
            let (numbers, storage) = (store.numbers(), store.container.container_id());
            let Some(mut kept) = Kept::over(Arc::clone(&store.layout), Some(store), storage, Rc::clone(&guard), &numbers) else { continue };
            kept.working = working;
            batch.copies.insert(pos, kept.copy());
            batch.kept.push(kept);
        }
        batch
    }

    /// The copy for the block at `pos`; none when it's gone.
    pub(crate) fn copy(&self, pos: BlockPos) -> Option<SharedCopy> {
        self.copies.get(&pos).cloned()
    }

    /// The call is done: puts the copies back (`ran`; a failed call changes nothing), lets go of every lock, then tells
    /// the blocks.
    pub(crate) fn finish(self, ran: bool) {
        let Self { kept, copies } = self;
        let mut news = Vec::with_capacity(kept.len());
        for kept in kept {
            if ran && let Some(copy) = kept.store.as_ref().and_then(|s| copies.get(&s.pos)) {
                kept.put_back(copy);
            }
            news.extend(kept.settle());
        }
        news.into_iter().for_each(News::tell);
    }
}

fn nap(ticks: i32) -> Option<u32> {
    u32::try_from(ticks).ok().filter(|&t| t > 0)
}

fn kept_signal(signal: Option<i32>) -> i32 {
    signal.map_or(-1, |s| s.clamp(0, 15))
}

// ---- Working ----

/// What `on_block_tick` gets: the block's slots and numbers (the calls of `ctx.kept()`, straight on the context), and
/// the world. Runs every tick while the block is awake, with or without players near its screen.
pub struct BlockContext<'a> {
    world: &'a Arc<World>,
    owner: &'static str,
    pos: Pos,
    state: State,
    kept: Kept,
}

impl std::ops::Deref for BlockContext<'_> {
    type Target = Kept;
    fn deref(&self) -> &Kept {
        &self.kept
    }
}

impl BlockContext<'_> {
    /// Where the block is.
    #[must_use]
    pub const fn pos(&self) -> Pos {
        self.pos
    }

    /// Its state.
    #[must_use]
    pub const fn state(&self) -> State {
        self.state
    }

    /// The block at another position.
    #[must_use]
    pub fn block_at(&self, pos: Pos) -> State {
        State::at(self.world, pos)
    }

    /// The world, to change it (applied when the hook returns).
    #[must_use]
    pub fn world(&self) -> HookWorld<'_> {
        HookWorld { world: self.world, owner: self.owner, block: Some(self.state.id().get_block()) }
    }
}

/// The ticker of a block that keeps something: only with an `on_block_tick` or items to show.
pub(crate) fn ticker(state: BlockStateId, entity_type: BlockEntityTypeRef) -> Option<BlockEntityTicker> {
    KeptBlock::of(state.get_block()).filter(|k| k.tick.is_some() || !k.layout.shows.is_empty())?;
    (entity_type.key == type_key()).then(|| BlockEntityTicker::new(entity_type, tick))
}

thread_local! {
    /// The packages' block ticks of this world tick, in order (a world ticks on its own thread).
    static TICKED: RefCell<Vec<Ticked>> = const { RefCell::new(Vec::new()) };
}

/// A package's block that works this tick, waiting for `flush_block_ticks`.
struct Ticked {
    owner: ModRef,
    hook: u32,
    store: Arc<KeptStore>,
}

/// One block's tick, from SteelMC's list.
fn tick(world: &Arc<World>, pos: BlockPos, state: BlockStateId, entity: &dyn BlockEntity) {
    let Some(entity) = entity.downcast_ref::<WeldBlockEntity>() else { return };
    if let Some(hook) = &entity.kept.tick {
        work(world, pos, state, entity, entity.kept.owner, hook);
    }
    entity.tell_shown(world);
}

fn work(world: &Arc<World>, pos: BlockPos, state: BlockStateId, entity: &WeldBlockEntity, owner: ModRef, hook: &Hook<BlockTickHook>) {
    if owner.is_off() || !entity.store.due() {
        return;
    }
    match hook {
        Hook::Native(f) => {
            let Some(mut kept) = Kept::lend_store(Arc::clone(&entity.store), None) else { return };
            kept.working = true;
            let ctx = BlockContext { world, owner: owner.id(), pos: pos.into(), state: State { state }, kept };
            let done = owner.enter_writing("on_block_tick", Limits::from_settings(), |_| {
                super::writes::queueing_for(pos);
                f(&ctx);
                Ok(())
            });
            ctx.kept.finish();
            if let Some(((), writes)) = done {
                writes.apply(owner);
            }
        }
        Hook::Wasm(n) => TICKED.with_borrow_mut(|t| t.push(Ticked { owner, hook: *n, store: Arc::clone(&entity.store) })),
    }
}

/// One tick of the block at `pos`, as its own mod's or with a package's hook in its place, for the tests of both forms.
#[cfg(test)]
pub(crate) fn work_as(world: &Arc<World>, pos: BlockPos, package: Option<(ModRef, u32)>) {
    let entity = world.get_block_entity(pos).expect("a block entity");
    let state = world.get_block_state(pos);
    match package {
        Some((owner, hook)) => work(world, pos, state, entity.downcast_ref().expect("a kept block"), owner, &Hook::Wasm(hook)),
        None => tick(world, pos, state, &*entity),
    }
}

/// Hook (`after` the world's block entity ticks): the packages' blocks work, one call per mod with its list, mods in the
/// order of their first block (as `hooks::flush_random_ticks`).
pub fn flush_block_ticks(world: &Arc<World>, _ticked: &mut ()) {
    run_block_ticks(world);
    super::spawning::tick(world);
}

/// `flush_block_ticks`' work (also for tests, which run the tickers alone).
pub(crate) fn run_block_ticks(world: &Arc<World>) {
    let mut ticked = TICKED.with_borrow_mut(std::mem::take);
    while let Some(first) = ticked.first() {
        let owner = first.owner;
        let (mine, rest): (Vec<_>, Vec<_>) = ticked.into_iter().partition(|t| t.owner.is(owner));
        ticked = rest;
        // A block removed since is left out here (`Kept::over`).
        let batch = Batch::lend(mine.iter().map(|t| Arc::clone(&t.store)).collect(), true);
        let ticks: Vec<_> = mine
            .iter()
            .filter_map(|t| {
                let pos = Pos::from(t.store.pos);
                Some((t.hook, pos, State::at(world, pos), batch.copy(t.store.pos)?))
            })
            .collect();
        let done = if ticks.is_empty() {
            None
        } else {
            let cap = super::writes::MAX_WRITES.saturating_mul(ticks.len());
            owner.enter_writing_up_to("on_block_tick", Limits::from_settings(), cap, |live| {
                super::package::call_block_ticks(live, world, owner.id(), ticks)
            })
        };
        batch.finish(done.is_some());
        if let Some(((), writes)) = done {
            writes.apply(owner);
        }
    }
}

/// The block at `pos` was used, or a neighbour of it changed: a sleeping one works again.
pub(crate) fn wake(world: &Arc<World>, pos: BlockPos) {
    if super::writes::applying_for() != Some(pos)
        && let Some(store) = KeptStore::at(world, pos)
    {
        store.wake();
    }
}

/// What a comparator reads from the block at `pos`: its `set_signal`, else how full it is, as a chest.
pub(crate) fn analog_signal(world: &World, pos: BlockPos) -> i32 {
    let Some(shared) = world.get_block_entity(pos) else { return 0 };
    let Some(entity) = shared.downcast_ref::<WeldBlockEntity>() else { return 0 };
    let signal = entity.store.signal.load(Ordering::Relaxed);
    if signal >= 0 {
        return signal;
    }
    let container = entity.store.items.lock();
    calculate_redstone_signal_from_containers([&*container as &dyn Container])
}

/// Hook (`head` on `FullChunkRef::promote_pending_block_entities`, once per loaded chunk): blocks placed before their
/// mod gave them something to keep have no block entity. They get one, so they work without being touched first.
pub fn make_missing_entities(chunk: &FullChunkRef<'_>) -> Option<()> {
    let registered = super::registered().filter(|r| !r.kept.is_empty())?;
    // Vanilla's states come first, so a section without modded blocks costs one comparison per palette entry. A vanilla block that
    // keeps something (`keep_in`) gets its own when it's first used: there may be thousands.
    let keeps = |s: BlockStateId| s.0 >= registered.vanilla_states && registered.kept.contains_key(&s.get_block().id()) && !super::own_states::is_upper(s);
    let corner = chunk.common().pos.0;
    let mut found = Vec::new();
    for (i, section) in chunk.sections().sections.iter().enumerate() {
        let section = section.read();
        if !section.states().maybe_has(keeps) {
            continue;
        }
        let bottom = chunk.min_y() + 16 * i32::try_from(i).expect("sections fit");
        for (k, at) in (0..4096_i32).enumerate() {
            if keeps(section.states().get_at_index(k)) {
                found.push(BlockPos::new(corner.x * 16 + (at & 15), bottom + (at >> 8), corner.y * 16 + ((at >> 4) & 15)));
            }
        }
    }
    for pos in found {
        if chunk.get_block_entity(pos).is_none() {
            chunk.set_pending_block_entity(pos);
        }
    }
    None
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
