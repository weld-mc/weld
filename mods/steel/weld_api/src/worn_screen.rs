//! The screen of the extra slots (step9k.md §4): Weld's own menu `weld:worn`, over what the player wears, opened by Weld Client's button in the
//! inventory or its key (`weld:worn`).
//!
//! - It's run by `menus::WeldMenuKind`, as mods' screens; its container is the player's store, so nothing is given back on close.
//! - Weld Client answers clicks the same way (bug K8): the bundle says which items go where, which only once, and it knows what's bound.
//! - `can_wear` is a mod's code, which can't run while the slots are locked: what was put in is asked about at the player's next tick, before
//!   it's worn, and goes back into the inventory if the mod says no.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use steel_registry::RegistryEntry as _;
use steel_registry::item_stack::ItemStack;
use steel_registry::menu_type::{MenuType, MenuTypeRef};
use steel_utils::types::GameType;
use steel_utils::{DowncastType, DowncastTypeKey, Identifier};
use text_components::TextComponent;
use uuid::Uuid;

use crate::entity::LivingEntity as _;
use crate::inventory::lock::ContainerLockGuard;
use crate::inventory::slots::{NormalSlot, Slot, SlotStorage};
use crate::player::Player;

use super::hooks::ModRef;
use super::kept::KeptLayout;
use super::menus::{self, Accepts, Fill, GroupLayout, Layout, MenuDef, ModMenu, PLAYER, RouteLayout, SlotLayout};
use super::worn::{WornStore, slots, store};
use super::{Registrar, lock, worn_code};

/// The menu's name.
pub(crate) const MENU: &str = "worn";
/// Its title.
const TITLE: &str = "Extra slots";
/// Slots in a row, as the inventory below them.
const ACROSS: usize = 9;

/// Every slot is known: the screen that shows them, after the mods' own.
pub(crate) fn add(reg: &mut Registrar<'_>) {
    let count = reg.out.slots.len();
    if count == 0 || !reg.errors.is_empty() {
        return;
    }
    let at = |i: usize| i32::try_from(i).unwrap_or(0) * 18;
    let mut layout = Layout {
        id: Identifier::new("weld", MENU),
        width: 176,
        height: 0,
        background: None,
        title: (8, 6),
        slots: Vec::new(),
        groups: Vec::new(),
        player_inventory: None,
        routes: Vec::new(),
        fallback: false,
        progress: Vec::new(),
        buttons: Vec::new(),
    };
    for def in &reg.out.slots.defs {
        layout.groups.push(GroupLayout { name: def.name.clone(), first: def.first, count: def.count });
        for n in 0..def.count {
            let i = def.first + n;
            layout.slots.push(SlotLayout { name: format!("{}.{n}", def.name), x: 8 + at(i % ACROSS), y: 18 + at(i / ACROSS), accepts: Accepts::Nothing });
        }
        layout.routes.push(RouteLayout { from: def.name.clone(), to: vec![PLAYER.to_owned()], fill: Fill::Forward });
    }
    let below = 18 + at(count.div_ceil(ACROSS)) + 14;
    layout.player_inventory = Some((8, below));
    layout.height = below + 82;
    layout.routes.push(RouteLayout { from: PLAYER.to_owned(), to: layout.groups.iter().map(|g| g.name.clone()).collect(), fill: Fill::Forward });
    let menu_type: MenuTypeRef = Box::leak(Box::new(MenuType { key: layout.id.clone(), slot_count: layout.slot_count() }));
    reg.registry.menu_types.register(menu_type);
    let kept = Arc::new(KeptLayout::of_menu(&layout));
    let owner = ModRef::of(super::weld::ID);
    reg.out.menus.push(Arc::new(MenuDef { layout, menu_type, owner, from_block: false, kept, on_button: None, on_tick: None }));
    reg.out.worn_menu = Some(reg.out.menus.len() - 1);
}

// ---- Opening ----

static ASKED: Mutex<Option<HashSet<Uuid>>> = Mutex::new(None);

/// Weld Client's button or key (`weld:worn`, without anything in it).
pub(crate) fn asked(player: &Player, payload: &[u8]) {
    if payload.is_empty() && !slots().defs.is_empty() {
        lock(&ASKED).get_or_insert_default().insert(player.gameprofile.id());
    } else {
        log::debug!("[Weld API] ignored a weld:worn from {}", player.gameprofile.name());
    }
}

/// The player's tick: opens the screen they asked for.
pub(crate) fn tick(player: &Player) {
    let wants = lock(&ASKED).as_mut().is_some_and(|a| !a.is_empty() && a.remove(&player.gameprofile.id()));
    if wants && !player.is_dead_or_dying() && player.game_mode() != GameType::Spectator {
        menus::open(ModMenu(super::registered().and_then(|r| r.worn_menu)), TextComponent::plain(TITLE), player, None);
    }
}

pub(crate) fn forget_player(id: Uuid) {
    if let Some(a) = lock(&ASKED).as_mut() {
        a.remove(&id);
    }
}

// ---- Its slots ----

/// What a screen shows, for its own slots: which item is in each place. `Slot::may_place` isn't given the locked container.
pub(crate) struct Shown {
    pub(crate) store: Arc<WornStore>,
    items: Vec<AtomicUsize>,
}

/// No item.
const NOTHING: usize = usize::MAX;

impl Shown {
    pub(crate) fn new(player: &Player) -> Arc<Self> {
        let store = store(player);
        let shown = Self { items: store.worn().iter().map(|s| AtomicUsize::new(Self::kind(s))).collect(), store };
        Arc::new(shown)
    }
    fn kind(stack: &ItemStack) -> usize {
        if stack.is_empty() { NOTHING } else { stack.item.id() }
    }
    /// At the screen's tick: mods may have changed what's worn.
    pub(crate) fn look_again(&self, worn: &[ItemStack]) {
        for (item, stack) in self.items.iter().zip(worn) {
            item.store(Self::kind(stack), Ordering::Relaxed);
        }
    }
    /// Whether it's still theirs: not after a change of domain.
    pub(crate) fn valid(&self, player: &Player) -> bool {
        Arc::ptr_eq(&self.store, &store(player)) && player.game_mode() != GameType::Spectator
    }
}

/// A slot of the screen: one item, that goes there, and not off when it's bound. As SteelMC's `ArmorSlot`.
pub(crate) struct WornSlot {
    base: NormalSlot,
    shown: Arc<Shown>,
}

// SAFETY: this Weld-owned key uniquely identifies `WornSlot` in the process.
unsafe impl DowncastType for WornSlot {
    const TYPE_KEY: DowncastTypeKey = DowncastTypeKey::new("weld:slot/worn");
}

impl WornSlot {
    pub(crate) fn new(shown: Arc<Shown>, place: usize) -> Self {
        Self { base: NormalSlot::new(shown.store.container.clone(), place), shown }
    }
}

impl Slot for WornSlot {
    fn storage(&self) -> &SlotStorage {
        self.base.storage()
    }
    fn get_item<'a>(&self, guard: &'a ContainerLockGuard) -> &'a ItemStack {
        self.base.get_item(guard)
    }
    fn get_item_mut<'a>(&self, guard: &'a mut ContainerLockGuard) -> &'a mut ItemStack {
        self.base.get_item_mut(guard)
    }
    fn set_item(&self, guard: &mut ContainerLockGuard, stack: ItemStack) {
        self.base.set_item(guard, stack);
        self.set_changed(guard);
    }
    fn may_place(&self, stack: &ItemStack) -> bool {
        let place = self.base.get_container_slot();
        slots().accepts(place, stack)
            && !(worn_code::only_one(place, stack)
                && self.shown.items.iter().enumerate().any(|(p, i)| p != place && i.load(Ordering::Relaxed) == stack.item.id()))
    }
    fn may_pickup(&self, guard: &ContainerLockGuard, player: &Player) -> bool {
        let item = self.get_item(guard);
        item.is_empty() || !worn_code::bound(player, item)
    }
    fn get_max_stack_size(&self, _guard: &ContainerLockGuard) -> i32 {
        1
    }
    fn set_changed(&self, guard: &mut ContainerLockGuard) {
        let place = self.base.get_container_slot();
        let kind = Shown::kind(self.get_item(guard));
        if self.shown.items[place].swap(kind, Ordering::Relaxed) != kind && kind != NOTHING {
            self.shown.store.by_hand(place);
        }
        self.base.set_changed(guard);
    }
    fn get_container_slot(&self) -> usize {
        self.base.get_container_slot()
    }
}

#[cfg(test)]
mod tests;
