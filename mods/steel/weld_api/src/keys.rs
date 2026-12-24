//! Keys (client.md 8d): key bindings a mod registers, shown in the client's Controls screen under the mod's
//! name. Weld Client sends each key's held state when it changes (`weld:key`); the server keeps each player's
//! states, ignores events that change nothing (bug K7), lets at most one change per key through each tick
//! (bug K1), and runs the mod's `on_pressed`, `on_held` and `on_released` hooks from the player's tick.

use std::collections::{HashMap, VecDeque};
use std::{fmt, mem};
use std::io::{Cursor, Read as _};
use std::sync::{Arc, Mutex, OnceLock};

use steel_protocol::packets::common::SCustomPayload;
use steel_utils::Identifier;
use steel_utils::codec::VarInt;
use steel_utils::serial::ReadFrom as _;
use uuid::Uuid;

use crate::entity::{Entity as _, LivingEntity as _};
use crate::player::Player;
use crate::world::World as SteelWorld;

use super::events::Who;
use super::hooks::{Hook, Limits, ModRef, Pos, World};

/// How many changes per key wait for the next ticks: enough for a tap that arrived in one bunch, few enough
/// that a flood of events can't queue up hooks (bug K1).
const MAX_QUEUED: usize = 4;
/// The longest display name, in characters.
const MAX_NAME: usize = 64;
/// The longest `on_held` interval, in ticks (a minute).
const MAX_EVERY: u32 = 1200;

pub(crate) type KeyHook = Arc<dyn Fn(&KeyContext<'_>) + Send + Sync>;

/// A registered key.
pub struct KeyDef {
    pub id: Identifier,
    /// Its name in the Controls screen.
    pub name: String,
    /// Its default key, as vanilla names keys (`key.keyboard.k`); `key.keyboard.unknown` is none.
    pub default: String,
    pub(crate) owner: ModRef,
    on_pressed: Option<Hook<KeyHook>>,
    on_released: Option<Hook<KeyHook>>,
    /// Every how many ticks it runs while held, and the hook.
    on_held: Option<(u32, Hook<KeyHook>)>,
}

impl fmt::Debug for KeyDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyDef").field("id", &self.id).field("name", &self.name).field("default", &self.default).finish_non_exhaustive()
    }
}

/// A key a mod registered. If its registration failed, the error is reported when registration ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModKey(pub(crate) Option<usize>);

/// Builds a key: `reg.key("show_time").name("Show polishing time").default_key("key.keyboard.k")`.
pub struct KeyBuilder<'r, 'a> {
    reg: &'r mut super::Registrar<'a>,
    key: String,
    name: Option<String>,
    default: String,
    on_pressed: Option<Hook<KeyHook>>,
    on_released: Option<Hook<KeyHook>>,
    on_held: Option<(u32, Hook<KeyHook>)>,
}

impl<'r, 'a> KeyBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut super::Registrar<'a>, key: &str) -> Self {
        Self { reg, key: key.to_owned(), name: None, default: "key.keyboard.unknown".to_owned(), on_pressed: None, on_released: None, on_held: None }
    }

    /// Its name in the Controls screen (else made from its id: `show_time` is "Show time").
    pub fn name(mut self, name: &str) -> Self {
        self.name = Some(name.to_owned());
        self
    }

    /// The key it's on until the player changes it, as vanilla names keys: `key.keyboard.k`,
    /// `key.keyboard.left.shift`, `key.mouse.middle`. None until set.
    pub fn default_key(mut self, key: &str) -> Self {
        key.clone_into(&mut self.default);
        self
    }

    /// Runs when the player presses the key (outside screens: opening a screen releases every key).
    pub fn on_pressed(mut self, hook: impl Fn(&KeyContext<'_>) + Send + Sync + 'static) -> Self {
        self.on_pressed = Some(Hook::Native(Arc::new(hook)));
        self
    }

    /// Runs when the player lets go of the key, or it's let go for them (a screen opened, they died or left).
    pub fn on_released(mut self, hook: impl Fn(&KeyContext<'_>) + Send + Sync + 'static) -> Self {
        self.on_released = Some(Hook::Native(Arc::new(hook)));
        self
    }

    /// Runs every `every` ticks while the player holds the key (first `every` ticks after `on_pressed`); for
    /// what should follow the player, as a reading that updates. 1 is every tick, 20 once a second.
    pub fn on_held(mut self, every: u32, hook: impl Fn(&KeyContext<'_>) + Send + Sync + 'static) -> Self {
        self.on_held = Some((every, Hook::Native(Arc::new(hook))));
        self
    }

    pub(crate) fn on_held_wasm(mut self, every: u32, hook: u32) -> Self {
        self.on_held = Some((every, Hook::Wasm(hook)));
        self
    }

    pub(crate) fn on_pressed_wasm(mut self, hook: u32) -> Self {
        self.on_pressed = Some(Hook::Wasm(hook));
        self
    }

    pub(crate) fn on_released_wasm(mut self, hook: u32) -> Self {
        self.on_released = Some(Hook::Wasm(hook));
        self
    }

    /// Adds the key, `<mod id>:<name>`.
    pub fn register(self) -> ModKey {
        let Self { reg, key, name, default, on_pressed, on_released, on_held } = self;
        let id = Identifier::new(reg.owner().to_owned(), key.clone());
        let mut errors = Vec::new();
        if !super::menus::valid_name(&key) {
            errors.push("is not a valid name (a-z, 0-9, _)".to_owned());
        } else if reg.out.keys.iter().any(|k| k.id == id) {
            errors.push("is registered twice".to_owned());
        }
        let name = name.unwrap_or_else(|| display_name(&key));
        if name.trim().is_empty() || name.chars().count() > MAX_NAME {
            errors.push(format!("name: \"{name}\" is not 1 to {MAX_NAME} characters"));
        }
        if let Some((every, _)) = &on_held
            && !(1..=MAX_EVERY).contains(every)
        {
            errors.push(format!("on_held: every {every} ticks is not 1 to {MAX_EVERY}"));
        }
        if !valid_key(&default) {
            errors.push(format!("default_key: \"{default}\" is not a key name (as `key.keyboard.k`)"));
        }
        if !errors.is_empty() {
            for e in errors {
                reg.error(format_args!("key \"{key}\": {e}"));
            }
            return ModKey(None);
        }
        let owner = ModRef::of(reg.owner());
        reg.out.keys.push(Arc::new(KeyDef { id, name, default, owner, on_pressed, on_released, on_held }));
        ModKey(Some(reg.out.keys.len() - 1))
    }
}

/// `show_time` is "Show time".
fn display_name(key: &str) -> String {
    let spaced = key.replace('_', " ");
    let mut chars = spaced.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Whether vanilla knows the key name (its `InputConstants` names; bug K5: an unknown one would throw at the
/// client's start).
pub(crate) fn valid_key(name: &str) -> bool {
    const NAMED: &[&str] = &[
        "unknown", "space", "apostrophe", "comma", "minus", "period", "slash", "semicolon", "equal", "left.bracket",
        "backslash", "right.bracket", "grave.accent", "world.1", "world.2", "escape", "enter", "tab", "backspace",
        "insert", "delete", "right", "left", "down", "up", "page.up", "page.down", "home", "end", "caps.lock",
        "scroll.lock", "num.lock", "print.screen", "pause", "keypad.decimal", "keypad.divide", "keypad.multiply",
        "keypad.subtract", "keypad.add", "keypad.enter", "keypad.equal", "left.shift", "left.control", "left.alt",
        "left.win", "right.shift", "right.control", "right.alt", "right.win", "menu",
    ];
    if let Some(k) = name.strip_prefix("key.keyboard.") {
        let single = k.len() == 1 && k.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        let function = k.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=25).contains(&n));
        let keypad = k.strip_prefix("keypad.").is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()));
        single || function || keypad || NAMED.contains(&k)
    } else if let Some(k) = name.strip_prefix("key.mouse.") {
        matches!(k, "left" | "right" | "middle") || k.parse::<u8>().is_ok_and(|n| (4..=8).contains(&n))
    } else {
        false
    }
}

// ---- What key hooks get ----

/// What a key's hooks get: the player who pressed it.
pub struct KeyContext<'a> {
    pub(crate) player: &'a Player,
    pub(crate) world: &'a Arc<SteelWorld>,
    pub(crate) owner: &'static str,
    pub(crate) asked: super::events::Asked,
}

impl KeyContext<'_> {
    /// The player as an entity, to read and change: `ctx.player().heal(2.0)`, `.give_effect(..)`, `.change(..)`.
    #[must_use]
    pub fn player(&self) -> super::events_ii::EntityView<'_> {
        super::events_ii::EntityView::player(self.player)
    }
    /// Plays a sound only this player hears: the mod's own (`Registrar::sound`) or a name.
    pub fn play_sound(&self, sound: impl AsRef<str>) {
        super::sounds::play_to(self.player, self.owner, sound.as_ref());
    }
    /// Sends `data` to the mod's client part in this player's game, on `channel` (client.md 8f); dropped
    /// for a player whose game doesn't run it (`has_client_code`).
    pub fn send_to_client(&self, channel: &str, data: &[u8]) {
        super::messages::send(self.player, self.owner, channel, data);
    }
    /// Whether the mod's client code runs in this player's game: they have Weld Client and it hasn't been
    /// switched off. Without it the mod still works, without its client extras.
    #[must_use]
    pub fn has_client_code(&self) -> bool {
        super::messages::has_code(self.player, self.owner)
    }
    /// The player's HUD: the mod's elements (`Registrar::hud`).
    #[must_use]
    pub fn hud(&self) -> super::hud::Hud<'_> {
        super::hud::Hud { player: self.player }
    }
    /// The player's name.
    #[must_use]
    pub fn player_name(&self) -> String {
        Who(self.player).name()
    }
    /// The player's id (a UUID).
    #[must_use]
    pub fn player_id(&self) -> String {
        Who(self.player).id()
    }
    /// Whether the player has a permission (`Registrar::permission`), in the world they're in.
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows_player(self.player)
    }
    /// Where the player is.
    #[must_use]
    pub fn pos(&self) -> Pos {
        self.player.block_position().into()
    }
    /// Sends the player a chat message.
    pub fn tell_player(&self, message: &str) {
        Who(self.player).tell(message);
    }
    /// Gives the player `count` of an item (`"minecraft:bread"`); what doesn't fit drops at their feet.
    pub fn give(&self, item: &str, count: i32) {
        self.asked.give(item, count);
    }
    /// Opens one of the mod's screens for the player when the hook returns, in place of one that's open. `false` when it can't open: the player
    /// has no Weld Client, the screen didn't register, or a block keeps it.
    pub fn open_menu(&self, menu: super::menus::ModMenu, title: &str) -> bool {
        self.asked.open_menu(self.player, menu, title)
    }
    /// The player's world, to change it (applied when the hook returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
}

// ---- Each player's keys ----

/// A key's state for one player: whether it's held (as hooks last saw it), and the changes still to run.
#[derive(Debug, Default)]
struct KeyState {
    held: bool,
    queued: VecDeque<bool>,
    /// Ticks since it was pressed, while held (`on_held`).
    ticks: u32,
}

/// What happened to a key this tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Event {
    Pressed,
    Released,
    /// Still held, this many ticks after its press.
    Held(u32),
}

impl KeyState {
    /// A new state from the client: ignored if it changes nothing (K7); with the queue full, the newest
    /// state still wins, so a release is never lost (K6).
    fn push(&mut self, pressed: bool) {
        if self.queued.back().copied().unwrap_or(self.held) == pressed {
            return;
        }
        if self.queued.len() < MAX_QUEUED {
            self.queued.push_back(pressed);
        } else {
            // The queue alternates, so the one before the last is already `pressed`.
            self.queued.pop_back();
        }
    }

    /// The next change to run, if any.
    fn next(&mut self) -> Option<bool> {
        let pressed = self.queued.pop_front()?;
        self.held = pressed;
        self.ticks = 0;
        Some(pressed)
    }

    /// Lets go: the hooks see a release if it was held.
    fn release(&mut self) -> bool {
        self.queued.clear();
        mem::take(&mut self.held)
    }
}

type Players = HashMap<Uuid, HashMap<usize, KeyState>>;

fn players() -> &'static Mutex<Players> {
    static PLAYERS: OnceLock<Mutex<Players>> = OnceLock::new();
    PLAYERS.get_or_init(Mutex::default)
}

fn defs() -> &'static [Arc<KeyDef>] {
    super::registered().map_or(&[], |r| r.keys.as_slice())
}

/// Reads a `weld:key` payload strictly (K2): the key's index (VarInt), then 1 pressed or 0 released.
fn read_key(data: &[u8]) -> Option<(usize, bool)> {
    let mut cursor = Cursor::new(data);
    let index = usize::try_from(VarInt::read(&mut cursor).ok()?.0).ok()?;
    let mut flag = [0];
    cursor.read_exact(&mut flag).ok()?;
    let pressed = match flag[0] {
        0 => false,
        1 => true,
        _ => return None,
    };
    (usize::try_from(cursor.position()).ok()? == data.len()).then_some((index, pressed))
}

/// `head` of `Player::handle_custom_payload`: Weld's own channels; everything else goes on to SteelMC (K3).
pub fn weld_payload(player: &Player, packet: &mut SCustomPayload) -> Option<()> {
    if packet.identifier.namespace != "weld" {
        return None;
    }
    if !super::menus::has_client(player) {
        log::debug!("[Weld API] dropped weld:{} from {}, who has no Weld Client", packet.identifier.path, player.gameprofile.name());
        return Some(());
    }
    match &*packet.identifier.path {
        "key" => match read_key(&packet.payload.0) {
            Some((index, pressed)) if index < defs().len() => {
                if !player.is_dead_or_dying() {
                    received(&mut super::lock(players()), player.gameprofile.id(), index, pressed);
                }
            }
            _ => log::debug!("[Weld API] ignored a malformed weld:key from {}", player.gameprofile.name()),
        },
        "mod" => super::messages::received(player, &packet.payload.0),
        "worn" => super::worn_screen::asked(player, &packet.payload.0),
        "code_off" => super::messages::code_off(player, &packet.payload.0),
        other => log::debug!("[Weld API] ignored weld:{other} from {}", player.gameprofile.name()),
    }
    Some(())
}

fn received(all: &mut Players, player: Uuid, index: usize, pressed: bool) {
    all.entry(player).or_default().entry(index).or_default().push(pressed);
}

/// What to run this tick: one change per key, else a held key's tick; all held keys released while the
/// player is dead.
fn changes(all: &mut Players, player: Uuid, dead: bool) -> Vec<(usize, Event)> {
    let Some(keys) = all.get_mut(&player) else { return Vec::new() };
    let mut out: Vec<(usize, Event)> = if dead {
        keys.iter_mut().filter_map(|(i, k)| k.release().then_some((*i, Event::Released))).collect()
    } else {
        keys.iter_mut()
            .filter_map(|(i, k)| match k.next() {
                Some(true) => Some((*i, Event::Pressed)),
                Some(false) => Some((*i, Event::Released)),
                None if k.held => {
                    k.ticks = k.ticks.saturating_add(1);
                    Some((*i, Event::Held(k.ticks)))
                }
                None => None,
            })
            .collect()
    };
    keys.retain(|_, k| k.held || !k.queued.is_empty());
    if keys.is_empty() {
        all.remove(&player);
    }
    out.sort_unstable();
    out
}

/// Runs a key's hook for what happened, through its mod's one way in.
fn run(player: &Player, index: usize, event: Event) {
    if let Some(def) = defs().get(index) {
        run_def(def, player, event);
    }
}

pub(crate) fn run_def(def: &KeyDef, player: &Player, event: Event) {
    let (hook, name) = match event {
        Event::Pressed => (def.on_pressed.as_ref(), "on_pressed"),
        Event::Released => (def.on_released.as_ref(), "on_released"),
        Event::Held(ticks) => (def.on_held.as_ref().filter(|(every, _)| ticks % every == 0).map(|(_, h)| h), "on_held"),
    };
    let Some(hook) = hook else { return };
    if def.owner.is_off() {
        return;
    }
    let world = player.get_world();
    let ctx = KeyContext { player, world: &world, owner: def.owner.id(), asked: super::events::Asked::default() };
    let done = def.owner.enter_writing(name, Limits::from_settings(), |live| match hook {
        Hook::Native(f) => {
            f(&ctx);
            Ok(())
        }
        Hook::Wasm(n) => super::package::call_key(live, *n, &ctx),
    });
    if let Some(((), writes)) = done {
        writes.apply(def.owner);
        ctx.asked.deliver(player, def.owner.id());
    }
}

/// The player's tick (after `tick_ack_block_changes`): runs the waiting key changes.
pub fn tick_keys(player: &Player, _: &mut ()) {
    // Queued breaks and `on_player_tick` (9b), and messages from client parts (8f-4), run in the same place.
    super::events_ii::player_tick(player);
    super::messages::tick(player);
    super::worn_screen::tick(player);
    if defs().is_empty() {
        return;
    }
    let changes = changes(&mut super::lock(players()), player.gameprofile.id(), player.is_dead_or_dying());
    for (index, event) in changes {
        run(player, index, event);
    }
}

/// The player left: every held key is released (K6), then forgotten.
pub(crate) fn forget_player(player: &Player) {
    super::worn_screen::forget_player(player.gameprofile.id());
    super::seen::forget_player(player.gameprofile.id());
    let held: Vec<usize> = super::lock(players())
        .remove(&player.gameprofile.id())
        .map(|keys| keys.into_iter().filter(|(_, k)| k.held).map(|(i, _)| i).collect())
        .unwrap_or_default();
    for index in held {
        run(player, index, Event::Released);
    }
}

#[cfg(test)]
mod tests;
