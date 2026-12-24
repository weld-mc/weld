//! Mod screens (design, client.md 8c): a mod describes a screen's layout once (`Registrar::menu`), Weld
//! registers a menu type for it, and an `on_used` hook opens it (`UseContext::open_menu`). Players with Weld
//! Client see the screen drawn from the layout; the server runs it with SteelMC's own menus.
//!
//! - **Slots** are a container of the menu's own: they hold items only while the screen is open, and
//!   everything in them goes back to the player on close. A screen that a block keeps (`.keeps`, `kept.rs`) shows
//!   the block's slots and bars instead: they stay, and everyone sees the same.
//! - **Buttons** use vanilla's button-click packet. A press waits in its menu and runs at the menu's next
//!   tick, before `on_tick`, each with its own locks (bug M3: it can only reach its own menu). A press
//!   just before closing runs before the items go back (`menu_removed`), unless the menu was closed because
//!   it's no longer valid (bug M8). At most `MAX_PENDING` wait (bug P1).
//! - **Numbers** (progress bars) are vanilla's data slots, so the wire limit is an `i16`.
//! - **Hooks** move items at once, with the containers locked, through `MenuContext` (each move is atomic, the
//!   hook as a whole isn't); world changes are queued and applied after the hook, once the containers are let go.
//! - A menu is still valid only while its mod is on (bug F1), and, for one opened from a block, while the
//!   block is there and the player within reach (bug M7).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use steel_registry::blocks::BlockRef;
use steel_registry::item_stack::ItemStack;
use steel_registry::menu_type::{MenuType, MenuTypeRef};
use steel_registry::{Registry, RegistryExt};
use steel_utils::locks::IntoShared as _;
use steel_utils::{BlockPos, Downcast as _, Identifier};
use text_components::TextComponent;
use uuid::Uuid;

use crate::inventory::container::SimpleContainer;
use crate::inventory::lock::{ContainerId, ContainerLockGuard, ContainerRef};
use crate::inventory::menu::{DataSlot, FillDirection, Menu, MenuBehavior, MenuBuilder as SteelMenuBuilder, MenuKind, Section, SectionKind, still_valid_block};
use crate::player::Player;
use crate::world::World as SteelWorld;

use super::hooks::{Held, Hook, Limits, ModRef, Pos, World};
use super::worn_screen::{Shown, WornSlot};
use super::kept::bag::Bag;
use super::kept::{Kept, KeptBlock, KeptLayout, KeptStore, Viewer, slots};

/// Button presses waiting in one menu; more are dropped (bug P1).
pub const MAX_PENDING: usize = 8;
/// A slot as the client draws it: 18 by 18 pixels, from 1 above and left of its position (positions are
/// where the item is drawn, as in vanilla's menus: the furnace's input is at 56, 17).
const SLOT_SIZE: i32 = 18;
/// The player's inventory as the client draws it: 9 by 4 slots, the hotbar 4 pixels below the rest
/// (vanilla's `addStandardInventorySlots`).
const INVENTORY_SIZE: (i32, i32) = (9 * SLOT_SIZE, 4 * SLOT_SIZE + 4);
/// A screen larger than this is refused (vanilla's largest, the creative inventory, is 195 by 136).
const MAX_SIZE: i32 = 256;
/// More than this many buttons on one screen is refused (the button id is a byte in vanilla's packet).
const MAX_BUTTONS: usize = 64;

/// Which way shift-clicked items fill the slots they go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// From the first slot on.
    Forward,
    /// From the last slot back (vanilla's furnace output fills the hotbar first).
    Backward,
}

/// Which way a progress bar fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Towards {
    Right,
    Left,
    Up,
    Down,
}

/// What a slot takes from the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accepts {
    Anything,
    Item(Identifier),
    Tag(Identifier),
    /// Nothing: a slot the player only takes from (an output).
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlotLayout {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub accepts: Accepts,
}

/// A grid of slots, `.slots(..)`: routes, `accepts` and hooks name it as one (bundle format 10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupLayout {
    pub name: String,
    /// Its slots, by place in `Layout::slots`; they're named `<name>.0` and on.
    pub first: usize,
    pub count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressLayout {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    /// The sprite drawn as it fills (a GUI sprite, as `minecraft:container/furnace/burn_progress`).
    pub sprite: Identifier,
    pub max: i32,
    pub towards: Towards,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonLayout {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub label: String,
}

/// A shift-click route: items shift-clicked in `from` go to the first of `to` that takes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteLayout {
    pub from: String,
    pub to: Vec<String>,
    pub fill: Fill,
}

/// What a client needs to draw a mod screen and predict it (the bundle writes it, 8c-2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub id: Identifier,
    pub width: i32,
    pub height: i32,
    /// A plain texture drawn under everything, as `example_gems:textures/gui/polisher.png`.
    pub background: Option<Identifier>,
    pub title: (i32, i32),
    pub slots: Vec<SlotLayout>,
    /// The grids among them, in order.
    pub groups: Vec<GroupLayout>,
    /// Where the player's inventory is drawn (its first item), if the screen shows it.
    pub player_inventory: Option<(i32, i32)>,
    pub routes: Vec<RouteLayout>,
    /// Shift-clicks between the inventory and the hotbar when no route takes the items.
    pub fallback: bool,
    pub progress: Vec<ProgressLayout>,
    pub buttons: Vec<ButtonLayout>,
}

/// The name a route uses for the player's whole inventory.
pub const PLAYER: &str = "player";

impl Layout {
    /// The slots the client builds: the screen's, then the player's 36 if it shows them (bug M2).
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.slots.len() + if self.player_inventory.is_some() { 36 } else { 0 }
    }

    /// The slots as routes and the server's menu have them: a loose slot alone, a grid as one range.
    pub(crate) fn parts(&self) -> Vec<(&str, std::ops::Range<usize>)> {
        let mut out = Vec::new();
        let mut groups = self.groups.iter().peekable();
        let mut i = 0;
        while i < self.slots.len() {
            if let Some(g) = groups.next_if(|g| g.first == i) {
                out.push((g.name.as_str(), i..i + g.count));
                i += g.count;
            } else {
                out.push((self.slots[i].name.as_str(), i..i + 1));
                i += 1;
            }
        }
        out
    }

    /// Everything wrong with the layout (bug M5 and the routes SteelMC would refuse with a panic).
    fn problems(&self, registry: &Registry) -> Vec<String> {
        let mut out = Vec::new();
        if !(1..=MAX_SIZE).contains(&self.width) || !(1..=MAX_SIZE).contains(&self.height) {
            out.push(format!("its size {}x{} is not 1 to {MAX_SIZE} each way", self.width, self.height));
            return out;
        }
        let inside = |x: i32, y: i32, w: i32, h: i32| x >= 0 && y >= 0 && x + w <= self.width && y + h <= self.height;
        let mut names = HashSet::new();
        let mut name = |n: &str, out: &mut Vec<String>| {
            if n == PLAYER || !valid_name(n) {
                out.push(format!("\"{n}\" is not a valid name (a-z, 0-9, _; not \"{PLAYER}\")"));
            } else if !names.insert(n.to_owned()) {
                out.push(format!("two parts are named \"{n}\""));
            }
        };
        // Slot squares (and the inventory's) mustn't overlap: the client couldn't tell them apart.
        let mut squares: Vec<(String, i32, i32, i32, i32)> = Vec::new();
        let parts = self.parts();
        for (n, at) in &parts {
            name(n, &mut out);
            match &self.slots[at.start].accepts {
                Accepts::Item(id) if registry.items.by_key(id).is_none() => out.push(format!("slot \"{n}\": \"{id}\" is not an item")),
                _ => {}
            }
        }
        for s in &self.slots {
            if !inside(s.x - 1, s.y - 1, SLOT_SIZE, SLOT_SIZE) {
                out.push(format!("slot \"{}\" is outside the screen", s.name));
            }
            squares.push((format!("slot \"{}\"", s.name), s.x - 1, s.y - 1, SLOT_SIZE, SLOT_SIZE));
        }
        if let Some((x, y)) = self.player_inventory {
            if !inside(x - 1, y - 1, INVENTORY_SIZE.0, INVENTORY_SIZE.1) {
                out.push("the player's inventory is outside the screen".to_owned());
            }
            squares.push(("the player's inventory".to_owned(), x - 1, y - 1, INVENTORY_SIZE.0, INVENTORY_SIZE.1));
        }
        for (i, a) in squares.iter().enumerate() {
            for b in &squares[i + 1..] {
                if a.1 < b.1 + b.3 && b.1 < a.1 + a.3 && a.2 < b.2 + b.4 && b.2 < a.2 + a.4 {
                    out.push(format!("{} and {} overlap", a.0, b.0));
                }
            }
        }
        for p in &self.progress {
            name(&p.name, &mut out);
            if p.width < 1 || p.height < 1 || !inside(p.x, p.y, p.width, p.height) {
                out.push(format!("progress \"{}\" is outside the screen", p.name));
            }
            if !(1..=i32::from(i16::MAX)).contains(&p.max) {
                out.push(format!("progress \"{}\": its max {} is not 1 to {}", p.name, p.max, i16::MAX));
            }
        }
        if self.buttons.len() > MAX_BUTTONS {
            out.push(format!("it has {} buttons, more than {MAX_BUTTONS}", self.buttons.len()));
        }
        for b in &self.buttons {
            name(&b.name, &mut out);
            if b.width < 1 || b.height < 1 || !inside(b.x, b.y, b.width, b.height) {
                out.push(format!("button \"{}\" is outside the screen", b.name));
            }
        }
        let known = |n: &str| parts.iter().any(|(p, _)| *p == n) || (n == PLAYER && self.player_inventory.is_some());
        let mut sources = HashSet::new();
        for r in &self.routes {
            for n in std::iter::once(&r.from).chain(&r.to) {
                if !known(n) {
                    out.push(format!("shift_click: \"{n}\" is not a slot{}", if n == PLAYER { " (the screen has no player_inventory)" } else { "" }));
                }
            }
            if r.to.contains(&r.from) {
                out.push(format!("shift_click: \"{}\" goes to itself", r.from));
            }
            if !sources.insert(r.from.clone()) {
                out.push(format!("shift_click: two routes from \"{}\" (list the targets in one)", r.from));
            }
        }
        if self.fallback && self.player_inventory.is_none() {
            out.push("inventory_hotbar_fallback needs a player_inventory".to_owned());
        }
        if !inside(self.title.0, self.title.1, 1, 1) {
            out.push("the title is outside the screen".to_owned());
        }
        out
    }
}

pub(crate) fn valid_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 32 && n.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'))
}

pub(crate) type ButtonHook = Arc<dyn Fn(&MenuContext<'_>, &str) + Send + Sync>;
pub(crate) type MenuTickHook = Arc<dyn Fn(&MenuContext<'_>) + Send + Sync>;

/// A registered mod screen: its layout, its menu type, and its mod's hooks.
pub struct MenuDef {
    pub layout: Layout,
    pub menu_type: MenuTypeRef,
    pub owner: ModRef,
    /// Valid only while the block it was opened from is there and the player in reach (`reach_from_block`).
    pub from_block: bool,
    /// Its slots and bars, as hooks reach them.
    pub(crate) kept: Arc<KeptLayout>,
    pub(crate) on_button: Option<Hook<ButtonHook>>,
    pub(crate) on_tick: Option<Hook<MenuTickHook>>,
}

impl std::fmt::Debug for MenuDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MenuDef").field("layout", &self.layout).field("owner", &self.owner.id()).finish_non_exhaustive()
    }
}

/// A mod screen a mod registered (`Registrar::menu`); open it with `UseContext::open_menu`.
#[derive(Debug, Clone, Copy)]
pub struct ModMenu(pub(crate) Option<usize>);

impl ModMenu {
    /// The screen's definition, once registration is done.
    #[must_use]
    pub fn def(self) -> Option<&'static Arc<MenuDef>> {
        super::registered()?.menus.get(self.0?)
    }
}

/// A mod screen being described; see `Registrar::menu`.
#[must_use = "finish the screen with .register()"]
pub struct MenuBuilder<'r, 'a> {
    pub(crate) reg: &'r mut super::Registrar<'a>,
    pub(crate) name: String,
    pub(crate) layout: Layout,
    pub(crate) from_block: bool,
    pub(crate) on_button: Option<Hook<ButtonHook>>,
    pub(crate) on_tick: Option<Hook<MenuTickHook>>,
    /// What the last `slot`, `progress` or `button` was, for the settings that follow it.
    last: Last,
    errors: Vec<String>,
}

#[derive(Clone, Copy)]
enum Last {
    None,
    /// The last so many slots: one, or a grid.
    Slots(usize),
    Progress,
    Button,
}

impl<'r, 'a> MenuBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut super::Registrar<'a>, name: &str) -> Self {
        let id = Identifier::new(reg.owner().to_owned(), name.to_owned());
        Self {
            reg,
            name: name.to_owned(),
            layout: Layout {
                id,
                width: 176,
                height: 166,
                background: None,
                title: (8, 6),
                slots: Vec::new(),
                groups: Vec::new(),
                player_inventory: None,
                routes: Vec::new(),
                fallback: false,
                progress: Vec::new(),
                buttons: Vec::new(),
            },
            from_block: false,
            on_button: None,
            on_tick: None,
            last: Last::None,
            errors: Vec::new(),
        }
    }

    /// The screen's size in pixels (default 176 by 166, vanilla's chest-sized screens).
    pub fn size(mut self, width: i32, height: i32) -> Self {
        self.layout.width = width;
        self.layout.height = height;
        self
    }

    /// The texture drawn under everything, as "example_gems:textures/gui/polisher.png" (the mod's `assets/`).
    pub fn background(mut self, texture: &str) -> Self {
        match texture.parse() {
            Ok(id) => self.layout.background = Some(id),
            Err(_) => self.errors.push(format!("background \"{texture}\" is not a valid id")),
        }
        self
    }

    /// Where the title is drawn (default 8, 6).
    pub fn title_at(mut self, x: i32, y: i32) -> Self {
        self.layout.title = (x, y);
        self
    }

    /// A slot, its item drawn at `x`, `y` (as vanilla's menus give positions: the 18-pixel square starts one
    /// pixel up and left). It takes anything until `accepts` or `take_only` say otherwise.
    pub fn slot(mut self, name: &str, x: i32, y: i32) -> Self {
        self.layout.slots.push(SlotLayout { name: name.to_owned(), x, y, accepts: Accepts::Anything });
        self.last = Last::Slots(1);
        self
    }

    /// A grid of slots, `columns` by `rows`, its first item drawn at `x`, `y`: `.slots("items", 8, 18, 9, 3)` is a
    /// chest's. `accepts` and `take_only` after it, shift-clicks and the hooks' calls take the grid by its name, as one;
    /// a single slot of it is "items.0" to "items.26" in hooks.
    pub fn slots(mut self, name: &str, x: i32, y: i32, columns: i32, rows: i32) -> Self {
        // Bigger ones don't fit a screen.
        if !(1..=MAX_SIZE / SLOT_SIZE).contains(&columns) || !(1..=MAX_SIZE / SLOT_SIZE).contains(&rows) {
            self.errors.push(format!("slots \"{name}\": {columns} by {rows} is not a grid that fits a screen"));
            self.last = Last::Slots(0);
            return self;
        }
        let first = self.layout.slots.len();
        for i in 0..columns * rows {
            let (x, y) = (x.saturating_add(i % columns * SLOT_SIZE), y.saturating_add(i / columns * SLOT_SIZE));
            self.layout.slots.push(SlotLayout { name: format!("{name}.{i}"), x, y, accepts: Accepts::Anything });
        }
        let count = self.layout.slots.len() - first;
        self.layout.groups.push(GroupLayout { name: name.to_owned(), first, count });
        self.last = Last::Slots(count);
        self
    }

    /// Sets what the last slot or grid accepts.
    fn last_accepts(&mut self, setting: &str, accepts: &Accepts) {
        let Last::Slots(n) = self.last else {
            self.errors.push(format!("{setting} goes right after a slot"));
            return;
        };
        for s in self.layout.slots.iter_mut().rev().take(n) {
            s.accepts = accepts.clone();
        }
    }

    /// The slot takes only this item from the player.
    pub fn accepts(mut self, item: &str) -> Self {
        match item.parse() {
            Ok(id) => self.last_accepts("accepts", &Accepts::Item(id)),
            Err(_) => self.errors.push(format!("accepts: \"{item}\" is not a valid id")),
        }
        self
    }

    /// The slot takes only items in this item tag from the player.
    pub fn accepts_tag(mut self, tag: &str) -> Self {
        match tag.parse() {
            Ok(id) => self.last_accepts("accepts_tag", &Accepts::Tag(id)),
            Err(_) => self.errors.push(format!("accepts_tag: \"{tag}\" is not a valid id")),
        }
        self
    }

    /// The slot takes only what a recipe of this kind uses.
    pub fn accepts_recipe(self, kind: super::recipe_kinds::ModRecipeKind) -> Self {
        self.accepts_tag(&kind.tag())
    }

    /// The player only takes from the slot (an output); the mod's hooks still put items in.
    pub fn take_only(mut self) -> Self {
        self.last_accepts("take_only", &Accepts::Nothing);
        self
    }

    /// The player's inventory, its first item at `x`, `y` (vanilla's screens use 8, 84; the hotbar is 4 pixels
    /// below the rest).
    /// Shift-click routes call it "player".
    pub fn player_inventory(mut self, x: i32, y: i32) -> Self {
        self.layout.player_inventory = Some((x, y));
        self
    }

    /// Shift-clicking an item in `from` (a slot, or "player") moves it to `to`. One route per `from`; to send
    /// to several, the first that takes it wins, use `shift_click_any`.
    pub fn shift_click(self, from: &str, to: &str, fill: Fill) -> Self {
        self.shift_click_any(from, &[to], fill)
    }

    /// As `shift_click`, to the first of `to` that takes the item.
    pub fn shift_click_any(mut self, from: &str, to: &[&str], fill: Fill) -> Self {
        self.layout.routes.push(RouteLayout { from: from.to_owned(), to: to.iter().map(|&t| t.to_owned()).collect(), fill });
        self
    }

    /// Shift-clicking in the player's inventory moves items between the inventory and the hotbar when no
    /// route takes them, as vanilla's screens do.
    pub fn inventory_hotbar_fallback(mut self) -> Self {
        self.layout.fallback = true;
        self
    }

    /// A progress bar: a number the mod sets (`MenuContext::set_data`), drawn as `sprite` filled in
    /// proportion to `max` (set with `.max`, default 100), left to right unless `.towards_*` says otherwise.
    pub fn progress(mut self, name: &str, x: i32, y: i32, width: i32, height: i32, sprite: &str) -> Self {
        let Ok(sprite) = sprite.parse() else {
            self.errors.push(format!("progress \"{name}\": \"{sprite}\" is not a valid id"));
            return self;
        };
        self.layout.progress.push(ProgressLayout { name: name.to_owned(), x, y, width, height, sprite, max: 100, towards: Towards::Right });
        self.last = Last::Progress;
        self
    }

    fn last_progress(&mut self, setting: &str) -> Option<&mut ProgressLayout> {
        if matches!(self.last, Last::Progress) {
            return self.layout.progress.last_mut();
        }
        self.errors.push(format!("{setting} goes right after a progress bar"));
        None
    }

    /// The progress bar's full value.
    pub fn max(mut self, max: i32) -> Self {
        if let Some(p) = self.last_progress("max") {
            p.max = max;
        }
        self
    }

    pub fn towards_right(self) -> Self {
        self.towards(Towards::Right, "towards_right")
    }

    pub fn towards_left(self) -> Self {
        self.towards(Towards::Left, "towards_left")
    }

    pub fn towards_up(self) -> Self {
        self.towards(Towards::Up, "towards_up")
    }

    pub fn towards_down(self) -> Self {
        self.towards(Towards::Down, "towards_down")
    }

    fn towards(mut self, towards: Towards, setting: &str) -> Self {
        if let Some(p) = self.last_progress(setting) {
            p.towards = towards;
        }
        self
    }

    /// A button; its presses reach `on_button` with its name.
    pub fn button(mut self, name: &str, x: i32, y: i32, width: i32, height: i32) -> Self {
        self.layout.buttons.push(ButtonLayout { name: name.to_owned(), x, y, width, height, label: String::new() });
        self.last = Last::Button;
        self
    }

    /// The button's text.
    pub fn label(mut self, text: &str) -> Self {
        if matches!(self.last, Last::Button) {
            if let Some(b) = self.layout.buttons.last_mut() {
                text.clone_into(&mut b.label);
            }
        } else {
            self.errors.push("label goes right after a button".to_owned());
        }
        self
    }

    /// The screen closes when the block it was opened from is gone or the player walks out of reach.
    pub fn reach_from_block(mut self) -> Self {
        self.from_block = true;
        self
    }

    /// Runs at the menu's next tick after a button press (before `on_tick`), with the button's name.
    pub fn on_button(mut self, hook: impl Fn(&MenuContext<'_>, &str) + Send + Sync + 'static) -> Self {
        self.on_button = Some(Hook::Native(Arc::new(hook)));
        self
    }

    /// A WebAssembly mod's hooks, by number.
    pub(crate) fn on_button_wasm(mut self, hook: u32) -> Self {
        self.on_button = Some(Hook::Wasm(hook));
        self
    }

    pub(crate) fn on_tick_wasm(mut self, hook: u32) -> Self {
        self.on_tick = Some(Hook::Wasm(hook));
        self
    }

    /// Runs every tick while the screen is open, for each player who has it open. Not for a screen a block keeps
    /// (`BlockBuilder::keeps`): two players looking would make it run twice as fast.
    pub fn on_tick(mut self, hook: impl Fn(&MenuContext<'_>) + Send + Sync + 'static) -> Self {
        self.on_tick = Some(Hook::Native(Arc::new(hook)));
        self
    }

    /// Adds the screen: checks its layout and registers its menu type, `<mod id>:<name>`.
    pub fn register(self) -> ModMenu {
        let Self { reg, name, layout, from_block, on_button, on_tick, errors, .. } = self;
        let mut problems = errors;
        if valid_name(&name) {
            if reg.registry.menu_types.by_key(&layout.id).is_some() {
                problems.push("is registered twice".to_owned());
            }
        } else {
            problems.push("is not a valid name (a-z, 0-9, _)".to_owned());
        }
        problems.extend(layout.problems(reg.registry));
        // A slot's tag may come from a mod's data file: checked once the tags are resolved.
        for (slot, at) in layout.parts() {
            // A recipe kind's tag is made after them.
            if let Accepts::Tag(t) = &layout.slots[at.start].accepts
                && !super::recipe_kinds::makes_tag(reg, t)
            {
                let error = format!("mod `{}`: menu \"{name}\": slot \"{slot}\": item tag \"{t}\" doesn't exist", reg.owner());
                reg.tags.need("item", t.to_string(), error);
            }
        }
        if !problems.is_empty() {
            for p in problems {
                reg.error(format_args!("menu \"{name}\": {p}"));
            }
            return ModMenu(None);
        }
        let menu_type: MenuTypeRef = Box::leak(Box::new(MenuType { key: layout.id.clone(), slot_count: layout.slot_count() }));
        reg.registry.menu_types.register(menu_type);
        let owner = ModRef::of(reg.owner());
        let kept = Arc::new(KeptLayout::of_menu(&layout));
        reg.out.menus.push(Arc::new(MenuDef { layout, menu_type, owner, from_block, kept, on_button, on_tick }));
        ModMenu(Some(reg.out.menus.len() - 1))
    }
}

// ---- Who has Weld Client ----

/// The players whose Weld Client answered *Ready* in the handshake: only they can be shown a mod screen
/// (bug M9: a vanilla client can't decode the menu type and is disconnected).
fn with_client() -> &'static Mutex<HashSet<Uuid>> {
    static SET: OnceLock<Mutex<HashSet<Uuid>>> = OnceLock::new();
    SET.get_or_init(Mutex::default)
}

/// The handshake ended with Weld Client *Ready* for this player (`steel_login::weld::player_made`).
pub fn mark_with_client(player: Uuid) {
    super::lock(with_client()).insert(player);
}

/// The player left.
pub fn forget_player(player: Uuid) {
    super::lock(with_client()).remove(&player);
}

/// Whether the player has Weld Client with this server's content.
#[must_use]
pub fn has_client(player: &Player) -> bool {
    super::lock(with_client()).contains(&player.gameprofile.id())
}

// ---- Opening ----

/// The same for a bag's own screen, opened by its item.
pub(crate) fn can_open_bag(menu: ModMenu, player: &Player) -> bool {
    let Some(def) = menu.def() else { return false };
    if def.owner.is_off() {
        return false;
    }
    if !has_client(player) {
        log::debug!("[Weld API] mod `{}`: menu {} not opened for {}: no Weld Client", def.owner.id(), def.layout.id, player.gameprofile.name());
        return false;
    }
    true
}

/// Opens a bag's screen (`can_open_bag`); `bag` finds the bag once the screen before it has closed.
pub(crate) fn open_bag(menu: ModMenu, title: TextComponent, player: &Player, bag: impl FnOnce(&Player) -> Arc<Bag> + Send + 'static) {
    let Some(def) = menu.def().cloned() else { return };
    player.open_menu(title, move |context| {
        let bag = bag(context.player);
        build_over(def, &context.player.inventory, context.container_id, None, None, None, Some(bag), context.player.gameprofile.id())
    });
}

/// Whether a mod screen can open for the player: not without Weld Client, with its mod switched off, when it failed
/// to register, or from another block than the one that keeps it. `from` is the block it's opened from.
pub(crate) fn can_open(menu: ModMenu, player: &Player, from: Option<BlockRef>) -> bool {
    let Some(def) = menu.def().filter(|_| can_open_bag(menu, player)) else { return false };
    let keeps = |b: &KeptBlock| b.menu == menu.0;
    let registered = super::registered();
    if registered.is_some_and(|r| r.bags.values().any(|b| Some(b.menu) == menu.0)) && from.is_none() {
        log::warn!(
            "[Weld API] mod `{}`: menu {} not opened: an item keeps it, so it opens with `player.open_held(hand)` or `player.open_worn(slot)`",
            def.owner.id(),
            def.layout.id
        );
        return false;
    }
    let kept_somewhere = registered.is_some_and(|r| r.kept.values().any(keeps));
    if kept_somewhere && !from.and_then(KeptBlock::of).is_some_and(keeps) {
        log::warn!("[Weld API] mod `{}`: menu {} not opened: only the block that keeps it can open it", def.owner.id(), def.layout.id);
        return false;
    }
    true
}

/// Opens a mod screen for the player, if it can be (`can_open`); not from inside a mod (it locks containers).
pub(crate) fn open(menu: ModMenu, title: TextComponent, player: &Player, from: Option<(BlockPos, BlockRef)>) {
    let Some(def) = menu.def().filter(|_| can_open(menu, player, from.map(|(_, b)| b))) else { return };
    let kept = match from {
        Some((pos, block)) if KeptBlock::of(block).is_some_and(|b| b.menu == menu.0) => {
            let Some(store) = KeptStore::at(&player.get_world(), pos) else { return };
            Some(store)
        }
        _ => None,
    };
    let worn = (super::registered().is_some_and(|r| r.worn_menu == menu.0)).then(|| Shown::new(player));
    let def = Arc::clone(def);
    let inventory = Arc::clone(&player.inventory);
    let from = from.filter(|_| def.from_block || kept.is_some());
    let player_id = player.gameprofile.id();
    player.open_menu(title, move |context| build(def, &inventory, context.container_id, from, kept, worn, player_id));
}

/// The menu: the screen's slots over a container of its own, or the block's (`kept`), the player's inventory, the
/// routes, a data slot per progress bar.
pub(crate) fn build(
    def: Arc<MenuDef>,
    inventory: &steel_utils::locks::Shared<crate::player::player_inventory::PlayerInventory>,
    container_id: u8,
    from: Option<(BlockPos, BlockRef)>,
    kept: Option<Arc<KeptStore>>,
    worn: Option<Arc<Shown>>,
    player_id: Uuid,
) -> Menu {
    build_over(def, inventory, container_id, from, kept, worn, None, player_id)
}

/// `build`, or over what a bag holds.
#[expect(clippy::too_many_arguments, reason = "each is another thing a screen may be over")]
pub(crate) fn build_over(
    def: Arc<MenuDef>,
    inventory: &steel_utils::locks::Shared<crate::player::player_inventory::PlayerInventory>,
    container_id: u8,
    from: Option<(BlockPos, BlockRef)>,
    kept: Option<Arc<KeptStore>>,
    worn: Option<Arc<Shown>>,
    bag: Option<Arc<Bag>>,
    player_id: Uuid,
) -> Menu {
    let layout = &def.layout;
    // A block's container has the screen's slots first, in the same order (`KeptLayout`).
    let backing = kept.as_ref().map(|k| k.container.clone()).or_else(|| worn.as_ref().map(|w| w.store.container.clone())).or_else(|| bag.as_ref().map(|b| b.container.clone()));
    let container = backing.unwrap_or_else(|| ContainerRef::from(SimpleContainer::new(layout.slots.len()).into_shared()));
    let storage = container.container_id();
    let mut b = SteelMenuBuilder::new(def.menu_type, container_id);
    if let Some(bag) = &bag {
        // Its stack is written after a click under the menu's own locks, whether or not the screen shows the inventory.
        b.register_container(bag.home.clone());
        b.register_container(ContainerRef::from(inventory));
    }
    // A grid is one section, so shift-clicks fill it as vanilla fills a chest (bug F14: the client does the same).
    let holds = bag.is_some() || kept.as_ref().is_some_and(|k| k.layout.holds);
    let parts = layout.parts();
    let kind = |at: &std::ops::Range<usize>| match &worn {
        Some(shown) => {
            let shown = Arc::clone(shown);
            SectionKind::custom(move |_, place| Box::new(WornSlot::new(Arc::clone(&shown), place)))
        }
        None => section_kind(&layout.slots[at.start].accepts, holds),
    };
    let sections: Vec<Section> = parts.iter().map(|(_, at)| b.section_at(&container, at.clone(), kind(at))).collect();
    let player = layout.player_inventory.map(|_| b.player_inventory(inventory));
    let numbers = kept.as_ref().map(|k| k.numbers()).or_else(|| bag.as_ref().map(|b| b.numbers())).unwrap_or_default();
    let bar = |i: usize| numbers.get(i).map_or(0, |&n| i16::try_from(n).unwrap_or(i16::MAX));
    let data: Vec<DataSlot> = (0..layout.progress.len()).map(|i| b.data_slot(bar(i))).collect();
    let section = |name: &str| sections[parts.iter().position(|(n, _)| *n == name).expect("checked at registration")];
    let fill = |f: Fill| if f == Fill::Forward { FillDirection::Forward } else { FillDirection::Backward };
    let mut from_player: Option<(Vec<Section>, Fill)> = None;
    for r in &layout.routes {
        let player = player.as_ref();
        let targets: Vec<Section> = r
            .to
            .iter()
            // "player" as a target is its 36 slots as one range, as vanilla's chest and furnace: backward fills the
            // hotbar first, from the right (as M6: the client does the same).
            .flat_map(|t| if t == PLAYER { player.map(|p| vec![p.all()]).unwrap_or_default() } else { vec![section(t)] })
            .collect();
        if r.from == PLAYER {
            from_player = Some((targets, r.fill));
        } else {
            b.route(section(&r.from), targets, fill(r.fill));
        }
    }
    if let Some(p) = &player {
        let (targets, f) = from_player.unwrap_or((Vec::new(), Fill::Forward));
        if layout.fallback {
            // As vanilla's crafting table: the routes' targets first, then the other half of the inventory.
            b.route(p.main(), targets.iter().copied().chain([p.hotbar()]).collect::<Vec<_>>(), fill(f));
            b.route(p.hotbar(), targets.iter().copied().chain([p.main()]).collect::<Vec<_>>(), fill(f));
        } else if !targets.is_empty() {
            b.route([p.main(), p.hotbar()], targets, fill(f));
        }
    }
    // Everything in the screen's own slots goes back to the player on close; a block or bag keeps its (bug F2), and what's worn stays on.
    if kept.is_none() && worn.is_none() && bag.is_none() && !sections.is_empty() {
        b.drain(sections.clone());
    }
    let viewer = kept.as_ref().map(|k| Viewer::new(k, player_id));
    b.build(WeldMenuKind { def, storage, data, pending: Vec::new(), from, kept, worn, bag, _viewer: viewer })
}

/// `holds`: the block's item holds its items, so shulker boxes and the like stay out (bug F13).
fn section_kind(accepts: &Accepts, holds: bool) -> SectionKind {
    match accepts.clone() {
        Accepts::Anything if !holds => SectionKind::Normal,
        Accepts::Nothing => SectionKind::take_only(),
        rule => SectionKind::restricted(move |_, stack: &ItemStack| slots::accepts(&rule, stack) && (!holds || slots::may_nest(stack))),
    }
}

// ---- The running menu ----

/// A mod screen's server side.
pub struct WeldMenuKind {
    def: Arc<MenuDef>,
    /// The container behind the screen's slots, by slot index.
    storage: ContainerId,
    data: Vec<DataSlot>,
    /// Button presses waiting for the next tick, by button index (bug M3: they live in their own menu).
    pending: Vec<usize>,
    from: Option<(BlockPos, BlockRef)>,
    /// The block that keeps the screen's slots and bars, if one does.
    kept: Option<Arc<KeptStore>>,
    /// For the screen of the extra slots: what the player wears.
    worn: Option<Arc<Shown>>,
    /// The bag it shows the inside of.
    bag: Option<Arc<Bag>>,
    /// Counts this screen as one looking at the block, while it's open.
    _viewer: Option<Viewer>,
}

// SAFETY: this Weld-owned key uniquely identifies `WeldMenuKind` in the process.
unsafe impl steel_utils::DowncastType for WeldMenuKind {
    const TYPE_KEY: steel_utils::DowncastTypeKey = steel_utils::DowncastTypeKey::new("weld:menu");
}

impl WeldMenuKind {
    /// Runs the waiting presses, then (on a tick) `on_tick`, each through the mod's one way in. **No container may be
    /// locked here**: each call takes its own locks, and lets go before anything else happens (step9f.md, "Locks").
    fn run(&mut self, behavior: &mut MenuBehavior, player: &Player, tick: bool) {
        let pending = std::mem::take(&mut self.pending);
        let def = Arc::clone(&self.def);
        for button in pending {
            let Some(hook) = &def.on_button else { break };
            let name = &def.layout.buttons[button].name;
            self.call("on_button", behavior, player, |live, ctx| match hook {
                Hook::Native(f) => {
                    f(ctx, name);
                    Ok(())
                }
                Hook::Wasm(n) => super::package::call_menu(live, *n, Some(name), ctx),
            });
        }
        if tick && let Some(hook) = &def.on_tick {
            self.call("on_menu_tick", behavior, player, |live, ctx| match hook {
                Hook::Native(f) => {
                    f(ctx);
                    Ok(())
                }
                Hook::Wasm(n) => super::package::call_menu(live, *n, None, ctx),
            });
        }
    }

    /// Calls one menu hook, if the menu is still valid: an earlier press may have removed the block.
    fn call(
        &self,
        hook: &str,
        behavior: &mut MenuBehavior,
        player: &Player,
        f: impl FnOnce(Option<&mut super::package::Live>, &MenuContext<'_>) -> Result<(), String>,
    ) {
        if !self.valid(player) {
            return;
        }
        let Ok(mut guard) = behavior.lock_all_containers_with(ContainerRef::from(&player.inventory)) else { return };
        if self.bag.as_ref().is_some_and(|b| !b.look(&mut guard)) {
            return;
        }
        let (layout, numbers) = match (&self.kept, &self.bag) {
            (Some(store), _) => (Arc::clone(&store.layout), store.numbers()),
            (None, Some(bag)) => (Arc::clone(bag.layout()), bag.numbers()),
            (None, None) => (Arc::clone(&self.def.kept), self.data.iter().map(|d| i32::from(d.get(behavior))).collect()),
        };
        let Some(kept) = Kept::new(layout, self.kept.clone(), self.storage, guard, &numbers) else { return };
        let kept = kept.with_player(player, super::hooks::Hand::Main).with_bag(self.bag.clone());
        let world = player.get_world();
        let ctx = MenuContext { player, world: &world, def: &self.def, from: self.from, kept };
        let done = self.def.owner.enter_writing(hook, Limits::from_settings(), |live| f(live, &ctx));
        let numbers = ctx.kept.finish();
        self.show(behavior, &numbers);
        if let Some(((), writes)) = done {
            writes.apply(self.def.owner);
        }
    }

    /// The bars' values as the client has them.
    #[cfg(test)]
    pub(crate) fn bars(&self, behavior: &MenuBehavior) -> Vec<i16> {
        self.data.iter().map(|d| d.get(behavior)).collect()
    }

    /// Puts the bars' values in the menu's data slots, which the client is sent.
    fn show(&self, behavior: &mut MenuBehavior, numbers: &[i32]) {
        for (slot, &n) in self.data.iter().zip(numbers) {
            if i32::from(slot.get(behavior)) != n {
                slot.set(behavior, i16::try_from(n).unwrap_or(i16::MAX));
            }
        }
    }

    /// Whether the menu may still act (and stay open): its mod is on, and its block there and in reach. For a block
    /// that keeps it, that very block entity, not a new block in its place (bug F5).
    fn valid(&self, player: &Player) -> bool {
        !self.def.owner.is_off()
            && self.worn.as_ref().is_none_or(|w| w.valid(player))
            && self.bag.as_ref().is_none_or(|b| b.valid(player))
            && match &self.kept {
                Some(store) => store.container.still_valid(player),
                None => self.from.is_none_or(|(pos, block)| still_valid_block(&player.get_world(), pos, block, player)),
            }
    }
}

impl MenuKind for WeldMenuKind {
    fn click_menu_button(&mut self, _behavior: &mut MenuBehavior, button_id: i32, player: &Player) -> bool {
        let Some(button) = usize::try_from(button_id).ok().filter(|&b| b < self.def.layout.buttons.len()) else {
            return false;
        };
        if self.pending.len() >= MAX_PENDING {
            log::debug!("[Weld API] {}: a button press from {} dropped (too many waiting)", self.def.layout.id, player.gameprofile.name());
            return false;
        }
        self.pending.push(button);
        true
    }

    fn on_tick(&mut self, behavior: &mut MenuBehavior, guard: &mut ContainerLockGuard, player: &Player) {
        if !self.pending.is_empty() || self.def.on_tick.is_some() {
            guard.run_unlocked(|| self.run(behavior, player, true));
        }
        // The block's bars move without this menu: another player's press, the block's own work.
        if let Some(store) = &self.kept {
            self.show(behavior, &store.numbers());
        }
        if let Some(bag) = &self.bag {
            self.show(behavior, &bag.numbers());
        }
        if let Some(shown) = &self.worn
            && let Some(worn) = guard.get(self.storage)
        {
            shown.look_again(worn.items());
        }
    }

    fn still_valid(&self, _behavior: &MenuBehavior, player: &Player) -> bool {
        self.valid(player)
    }

    fn slots_changed(&mut self, _behavior: &mut MenuBehavior, guard: &mut ContainerLockGuard, _player: &Player) {
        if let Some(bag) = &self.bag {
            bag.clicked(guard);
        }
    }
}

/// Hook (`head` on `Menu::removed`): a mod screen closing runs its waiting button presses first, before its
/// items go back to the player (bug M8): only if it's still valid and the player is neither dead nor gone
/// (then its items are dropped or returned as SteelMC does for any menu, and the presses with them).
pub fn menu_removed(menu: &mut Menu, player: &mut &Player) -> Option<()> {
    let player: &Player = player;
    let kind = menu.kind_mut().downcast_mut::<WeldMenuKind>()?;
    if kind.pending.is_empty() {
        return None;
    }
    if !kind.valid(player) || !player.returns_menu_items_to_inventory() {
        kind.pending.clear();
        return None;
    }
    // The presses move to a copy of the menu's handles: running them needs the menu's behaviour mutably.
    let mut runner = WeldMenuKind {
        def: Arc::clone(&kind.def),
        storage: kind.storage,
        data: kind.data.clone(),
        pending: std::mem::take(&mut kind.pending),
        from: kind.from,
        kept: kind.kept.clone(),
        worn: kind.worn.clone(),
        bag: kind.bag.clone(),
        _viewer: None,
    };
    runner.run(menu.behavior_mut(), player, false);
    None
}

// ---- What menu hooks get ----

/// What `on_button` and `on_tick` get: the screen's slots and numbers, the player, the world.
pub struct MenuContext<'a> {
    player: &'a Player,
    world: &'a Arc<SteelWorld>,
    def: &'a Arc<MenuDef>,
    from: Option<(BlockPos, BlockRef)>,
    kept: Kept,
}

impl MenuContext<'_> {
    /// The player as an entity, to read and change: `ctx.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
    #[must_use]
    pub fn player(&self) -> super::events_ii::EntityView<'_> {
        super::events_ii::EntityView::player(self.player)
    }
    /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
    pub fn play_sound(&self, sound: impl AsRef<str>) {
        super::sounds::play_to(self.player, self.def.owner.id(), sound.as_ref());
    }
    /// Sends `data` to the mod's client part in this player's game, on `channel` (client.md 8f); dropped
    /// for a player whose game doesn't run it (`has_client_code`).
    pub fn send_to_client(&self, channel: &str, data: &[u8]) {
        super::messages::send(self.player, self.def.owner.id(), channel, data);
    }
    /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
    /// switched off. Without it the mod still works, without its client extras.
    #[must_use]
    pub fn has_client_code(&self) -> bool {
        super::messages::has_code(self.player, self.def.owner.id())
    }
    /// The player's HUD: the mod's elements (`Registrar::hud`).
    #[must_use]
    pub fn hud(&self) -> super::hud::Hud<'_> {
        super::hud::Hud { player: self.player }
    }

    /// The player's name.
    #[must_use]
    pub fn player_name(&self) -> String {
        self.player.gameprofile.name().to_owned()
    }
    /// The player's id (a UUID).
    #[must_use]
    pub fn player_id(&self) -> String {
        self.player.gameprofile.id().to_string()
    }
    /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows_player(self.player)
    }

    /// Sends the player a line in chat.
    pub fn tell_player(&self, message: &str) {
        self.player.send_packet(steel_protocol::packets::game::CSystemChat { content: TextComponent::plain(message.to_owned()), overlay: false });
    }

    /// Where the block the screen was opened from is (`reach_from_block` screens, and those a block keeps).
    #[must_use]
    pub fn pos(&self) -> Option<Pos> {
        self.from.map(|(pos, _)| pos.into())
    }

    /// The world, to change it (applied when the hook returns).
    #[must_use]
    pub fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.def.owner.id(), block: self.from.map(|(_, b)| b) }
    }

    /// The slots and numbers: the block's for a screen a block keeps, else the screen's own.
    pub(crate) const fn kept(&self) -> &Kept {
        &self.kept
    }

    /// What's in a slot.
    #[must_use]
    pub fn item(&self, slot: &str) -> Held {
        self.kept.item(slot)
    }

    /// How many items are in a slot.
    #[must_use]
    pub fn count(&self, slot: &str) -> i32 {
        self.kept.count(slot)
    }

    /// Removes up to `n` items from a slot; returns how many were removed (they're gone).
    pub fn remove(&self, slot: &str, n: i32) -> i32 {
        self.kept.remove(slot, n)
    }

    /// Puts an item with its values in a slot; returns how many didn't fit.
    pub fn insert_item(&self, slot: &str, item: super::values::Item) -> i32 {
        self.kept.insert_item(slot, item)
    }

    /// Sets a value of the item in a slot, at once; read it with `charge.get(&ctx.item("wand"))`.
    pub fn set_value<T: serde::Serialize + serde::de::DeserializeOwned>(&self, slot: &str, data: &super::values::ItemData<T>, value: T) {
        self.kept.set_value(slot, data, value);
    }

    /// Removes one.
    pub fn remove_value<T: serde::Serialize + serde::de::DeserializeOwned>(&self, slot: &str, data: &super::values::ItemData<T>) {
        self.kept.remove_value(slot, data);
    }

    /// Puts up to `n` of `item` in a slot (on what's there, if it's the same item); returns how many didn't
    /// fit. The slot's `accepts` is for the player, not for the mod.
    pub fn insert(&self, slot: &str, item: &str, n: i32) -> i32 {
        self.kept.insert(slot, item, n)
    }

    /// Moves `n` items from one slot to another, all or nothing: `false` (and nothing moved) when `from` has
    /// fewer or `to` has no room for them.
    pub fn move_items(&self, from: &str, to: &str, n: i32) -> bool {
        self.kept.move_items(from, to, n)
    }

    /// Turns `n` items of one slot into `m` of `item` in another, both or neither: `false` (and nothing changed) when
    /// `from` has fewer than `n` or `to` has no room for `m`.
    pub fn convert(&self, from: &str, n: i32, to: &str, item: &str, m: i32) -> bool {
        self.kept.convert(from, n, to, item, m)
    }

    /// Moves up to `n` of the items in the player's main hand into a slot, as they are (enchantments and all), as far as
    /// the slot accepts them; returns how many moved. In creative mode the hand keeps them.
    pub fn put_held(&self, slot: &str, n: i32) -> i32 {
        self.kept.put_held(slot, n)
    }

    /// Moves up to `n` items from a slot to the player, as they are, as far as they fit; returns how many moved.
    pub fn give(&self, slot: &str, n: i32) -> i32 {
        self.kept.give(slot, n)
    }

    /// The names of a grid's slots, "items.0" and on. The other calls take the grid's own name too.
    #[must_use]
    pub fn slots(&self, group: &str) -> Vec<String> {
        self.kept.slots(group)
    }

    /// What the item in a slot becomes in a furnace, by the server's recipes: `how` is "smelting", "blasting", "smoking"
    /// or "campfire_cooking".
    #[must_use]
    pub fn cooked(&self, how: &str, slot: &str) -> Option<slots::Cooked> {
        self.kept.cooked(how, slot)
    }

    /// The kind's recipe (`Registrar::recipe_kind`) that fits what's in these slots; a grid's name is all its slots. Every full slot is used by
    /// one of its ingredients. One that needs a tool isn't found: see `recipe_with_tool`.
    #[must_use]
    pub fn recipe(&self, kind: super::recipe_kinds::ModRecipeKind, slots: &[&str]) -> Option<super::recipe_kinds::KindRecipe> {
        self.kept.recipe(kind, slots)
    }

    /// As `recipe`, also one that needs this tool: `ctx.held()`, or a slot's `ctx.item("tool")`.
    #[must_use]
    pub fn recipe_with_tool(&self, kind: super::recipe_kinds::ModRecipeKind, slots: &[&str], tool: &Held) -> Option<super::recipe_kinds::KindRecipe> {
        self.kept.recipe_with_tool(kind, slots, tool)
    }

    /// Makes a recipe once: takes its ingredients (an empty bucket stays) and puts its results in `to`, by their chances. All or nothing:
    /// `false` when the slots changed or `to` hasn't room for every result.
    pub fn craft(&self, recipe: &super::recipe_kinds::KindRecipe, to: &str) -> bool {
        self.kept.craft(recipe, to)
    }

    /// How long the item in a slot burns as fuel, in ticks; 0 when it's none.
    #[must_use]
    pub fn fuel_ticks(&self, slot: &str) -> i32 {
        self.kept.fuel_ticks(slot)
    }

    /// A progress bar's value.
    #[must_use]
    pub fn data(&self, name: &str) -> i32 {
        self.kept.data(name)
    }

    /// Sets a progress bar's value (kept within 0 and its max); the client sees it this tick.
    pub fn set_data(&self, name: &str, value: i32) {
        self.kept.set_data(name, value);
    }

    pub(crate) fn def(&self) -> &Arc<MenuDef> {
        self.def
    }

    pub(crate) const fn player_ref(&self) -> &Player {
        self.player
    }

    pub(crate) fn world_arc(&self) -> &Arc<SteelWorld> {
        self.world
    }

    pub(crate) fn from_block(&self) -> Option<BlockRef> {
        self.from.map(|(_, b)| b)
    }
}

/// A WebAssembly mod's screen number `n` (as its `register` returned it): its `n`-th screen.
pub(crate) fn of_mod(owner: &str, n: u32) -> ModMenu {
    let Some(registered) = super::registered() else { return ModMenu(None) };
    let i = registered.menus.iter().enumerate().filter(|(_, d)| d.owner.id() == owner).nth(n as usize).map(|(i, _)| i);
    ModMenu(i)
}

/// A progress bar's value in an open menu, for tests elsewhere.
#[cfg(test)]
pub(crate) fn test_data(menu: &Menu, bar: usize) -> i32 {
    use steel_utils::Downcast as _;
    let kind = menu.kind().downcast_ref::<WeldMenuKind>().expect("a Weld menu");
    i32::from(kind.data[bar].get(menu.behavior()))
}

/// Puts a stack in a menu's screen slot, for tests elsewhere.
#[cfg(test)]
pub(crate) fn test_put(menu: &Menu, slot: usize, stack: ItemStack) {
    use steel_utils::Downcast as _;
    let storage = menu.kind().downcast_ref::<WeldMenuKind>().expect("a Weld menu").storage;
    let mut guard = menu.behavior().lock_all_containers().unwrap();
    guard.get_mut(storage).unwrap().set_item(slot, stack);
}

#[cfg(test)]
mod tests;
