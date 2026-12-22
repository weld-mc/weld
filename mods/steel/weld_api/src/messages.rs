//! Messages between a mod's server part and its client part (client.md 8f-4): `weld:mod` both ways, a body of
//! the mod's id, the channel and the bytes. A mod sends with `ctx.send_to_client(channel, bytes)` (dropped for
//! a player without the mod's client code running) and receives with `reg.on_client_message(channel, hook)`.
//!
//! Incoming messages are read strictly, under vanilla's serverbound limit, at most [`MAX_PER_TICK`] per player
//! per tick (more are dropped, bug C8), and run in the player's tick, through the mod's one way in. A
//! `weld:code_off` (the player's part was switched off) stops both ways for that mod until the player leaves.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::{Cursor, Read as _};
use std::sync::{Arc, Mutex, OnceLock};

use steel_utils::codec::VarInt;
use steel_utils::serial::{ReadFrom as _, WriteTo as _};
use uuid::Uuid;

use crate::entity::Entity as _;
use crate::player::Player;
use crate::player::player_inventory::Prediction;
use crate::world::World as SteelWorld;

use super::events::Who;
use super::hooks::{Hook, Limits, ModRef, Pos, World};

/// Vanilla's limit for a serverbound custom payload: a larger one drops the connection. Kept both ways.
pub const MAX_BODY: usize = 32_767;
/// The longest channel name, in characters.
pub const MAX_CHANNEL: usize = 64;
/// At most this many messages from a player run each tick; more are dropped.
pub const MAX_PER_TICK: usize = 16;

pub(crate) type MessageHook = Arc<dyn Fn(&MessageContext<'_>, &[u8]) + Send + Sync>;

/// A mod's handler for messages from its client part on one channel.
pub struct MessageDef {
    pub channel: String,
    pub(crate) owner: ModRef,
    hook: Hook<MessageHook>,
}

impl fmt::Debug for MessageDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MessageDef").field("owner", &self.owner.id()).field("channel", &self.channel).finish_non_exhaustive()
    }
}

/// Whether a channel's name is one Weld accepts: 1 to [`MAX_CHANNEL`] characters, no control characters.
pub(crate) fn valid_channel(channel: &str) -> bool {
    !channel.is_empty() && channel.chars().count() <= MAX_CHANNEL && !channel.chars().any(char::is_control)
}

/// `Registrar::on_client_message` (both forms): the handler, or the error.
pub(crate) fn register(reg: &mut super::Registrar<'_>, channel: &str, hook: Hook<MessageHook>) {
    let owner = reg.owner();
    if !valid_channel(channel) {
        reg.error(format_args!("on_client_message: \"{channel}\" is not a channel name (1 to {MAX_CHANNEL} characters)"));
    } else if reg.out.messages.iter().any(|m| m.owner.id() == owner && m.channel == channel) {
        reg.error(format_args!("on_client_message: channel \"{channel}\" has two handlers"));
    } else {
        reg.out.messages.push(Arc::new(MessageDef { channel: channel.to_owned(), owner: ModRef::of(owner), hook }));
    }
}

fn defs() -> &'static [Arc<MessageDef>] {
    super::registered().map_or(&[], |r| r.messages.as_slice())
}

// ---- The wire format ----

/// A `weld:mod` body: the mod's id and the channel (each a VarInt length and UTF-8), then the bytes.
#[must_use]
pub fn body(owner: &str, channel: &str, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(owner.len() + channel.len() + data.len() + 4);
    for s in [owner, channel] {
        let _ = VarInt(i32::try_from(s.len()).unwrap_or(i32::MAX)).write(&mut out);
        out.extend(s.as_bytes());
    }
    out.extend(data);
    out
}

fn read_string(cursor: &mut Cursor<&[u8]>, max_bytes: usize) -> Option<String> {
    let len = usize::try_from(VarInt::read(cursor).ok()?.0).ok().filter(|n| *n <= max_bytes)?;
    let mut bytes = vec![0; len];
    cursor.read_exact(&mut bytes).ok()?;
    String::from_utf8(bytes).ok()
}

/// Reads a `weld:mod` body strictly (C8): at most [`MAX_BODY`] bytes, a mod id and a valid channel.
pub(crate) fn read_body(data: &[u8]) -> Option<(String, String, Vec<u8>)> {
    if data.len() > MAX_BODY {
        return None;
    }
    let mut cursor = Cursor::new(data);
    let owner = read_string(&mut cursor, 64).filter(|o| super::menus::valid_name(o))?;
    let channel = read_string(&mut cursor, MAX_CHANNEL * 4).filter(|c| valid_channel(c))?;
    let at = usize::try_from(cursor.position()).ok()?;
    Some((owner, channel, data[at..].to_vec()))
}

// ---- Each player ----

#[derive(Debug, Default)]
struct PlayerMessages {
    /// Mods whose client part this player's Weld Client switched off.
    off: HashSet<String>,
    /// Waiting for the player's tick: the handler's index and the bytes.
    queued: VecDeque<(usize, Vec<u8>)>,
}

fn players() -> &'static Mutex<HashMap<Uuid, PlayerMessages>> {
    static PLAYERS: OnceLock<Mutex<HashMap<Uuid, PlayerMessages>>> = OnceLock::new();
    PLAYERS.get_or_init(Mutex::default)
}

/// Whether the mod has client code running for this player: they have Weld Client (so they said yes to the
/// server's code, or they couldn't have joined) and it hasn't switched the mod's part off.
pub(crate) fn has_code(player: &Player, owner: &str) -> bool {
    super::menus::has_client(player)
        && super::registered().is_some_and(|r| r.code.iter().any(|c| c.owner == owner))
        && !super::lock(players()).get(&player.gameprofile.id()).is_some_and(|p| p.off.contains(owner))
}

/// A `weld:mod` from the player: queued for its handler, within this tick's limit.
pub(crate) fn received(player: &Player, data: &[u8]) {
    let name = || player.gameprofile.name();
    let Some((owner, channel, bytes)) = read_body(data) else {
        log::debug!("[Weld API] ignored a malformed weld:mod from {}", name());
        return;
    };
    let Some(index) = defs().iter().position(|d| d.owner.id() == owner && d.channel == channel) else {
        log::debug!("[Weld API] {} sent {owner}'s channel \"{channel}\", which has no handler", name());
        return;
    };
    let mut all = super::lock(players());
    if !all.entry(player.gameprofile.id()).or_default().queue(&owner, index, bytes) {
        log::debug!("[Weld API] dropped a weld:mod from {}: its part is off, or more than {MAX_PER_TICK} this tick", name());
    }
}

impl PlayerMessages {
    /// Queues a message for handler `index` of mod `owner`; false when it's dropped (the part is off, or the
    /// tick's limit is reached).
    fn queue(&mut self, owner: &str, index: usize, bytes: Vec<u8>) -> bool {
        if self.off.contains(owner) || self.queued.len() >= MAX_PER_TICK {
            return false;
        }
        self.queued.push_back((index, bytes));
        true
    }

    /// The mod's part was switched off: its waiting messages go, and later ones are dropped.
    fn switch_off(&mut self, owner: &str, owner_of: impl Fn(usize) -> Option<&'static str>) {
        self.queued.retain(|(i, _)| owner_of(*i).is_none_or(|o| o != owner));
        self.off.insert(owner.to_owned());
    }
}

/// A `weld:code_off` from the player: their Weld Client stopped this mod's client part.
pub(crate) fn code_off(player: &Player, data: &[u8]) {
    let Some(owner) = std::str::from_utf8(data).ok().filter(|o| super::menus::valid_name(o)) else {
        log::debug!("[Weld API] ignored a malformed weld:code_off from {}", player.gameprofile.name());
        return;
    };
    log::info!("[Weld API] {}'s game stopped {owner}'s client code", player.gameprofile.name());
    super::lock(players()).entry(player.gameprofile.id()).or_default().switch_off(owner, |i| defs().get(i).map(|d| d.owner.id()));
}

/// The player's tick: runs the waiting messages.
pub(crate) fn tick(player: &Player) {
    if defs().is_empty() {
        return;
    }
    let waiting: Vec<(usize, Vec<u8>)> = match super::lock(players()).get_mut(&player.gameprofile.id()) {
        Some(p) => p.queued.drain(..).collect(),
        None => return,
    };
    for (index, bytes) in waiting {
        if let Some(def) = defs().get(index) {
            run(def, player, &bytes);
        }
    }
}

fn run(def: &MessageDef, player: &Player, bytes: &[u8]) {
    if def.owner.is_off() {
        return;
    }
    let world = player.get_world();
    let ctx = MessageContext { player, world: &world, owner: def.owner.id() };
    let done = def.owner.enter_writing("on_client_message", Limits::from_settings(), |live| match &def.hook {
        Hook::Native(f) => {
            f(&ctx, bytes);
            Ok(())
        }
        Hook::Wasm(n) => super::package::call_client_message(live, *n, &ctx, bytes),
    });
    if let Some(((), writes)) = done {
        writes.apply(def.owner);
    }
}

/// The player left.
pub(crate) fn forget_player(player: &Player) {
    super::lock(players()).remove(&player.gameprofile.id());
}

// ---- What mods use ----

/// `ctx.send_to_client`: sends `data` to the mod's client part, on `channel`; dropped (with a debug line) for a
/// player whose game doesn't run it, or if the message is too large or the channel bad.
pub(crate) fn send(player: &Player, owner: &str, channel: &str, data: &[u8]) {
    let body = body(owner, channel, data);
    if !valid_channel(channel) || body.len() > MAX_BODY {
        log::debug!("[Weld API] {owner}: a message on \"{channel}\" of {} bytes isn't sent (too large, or a bad channel)", data.len());
    } else if has_code(player, owner) {
        super::hud::send_weld(player, "mod", &body);
    } else {
        log::debug!("[Weld API] {owner}: {} runs no client code for it; \"{channel}\" isn't sent", player.gameprofile.name());
    }
}

/// What `on_client_message` hooks get: the player whose client part sent it.
pub struct MessageContext<'a> {
    pub(crate) player: &'a Player,
    pub(crate) world: &'a Arc<SteelWorld>,
    pub(crate) owner: &'static str,
}

impl MessageContext<'_> {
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
    /// Gives the player `count` of an item; what doesn't fit drops at their feet.
    pub fn give(&self, item: &str, count: i32) {
        for stack in super::hooks::stacks(self.owner, vec![(item.to_owned(), count)]) {
            self.player.add_item_or_drop(stack, Prediction::ServerOnly);
        }
    }
    /// The player's world, to change it (applied when the hook returns).
    #[must_use]
    pub const fn world(&self) -> World<'_> {
        World { world: self.world, owner: self.owner, block: None }
    }
}

#[cfg(test)]
mod tests {
    use steel_registry::Registry;

    use super::{MAX_BODY, MAX_PER_TICK, PlayerMessages, body, read_body, valid_channel};

    #[test]
    fn handlers_register_once_per_channel() {
        let mut registry = Registry::new_vanilla();
        let mut reg = crate::mods::weld_api::Registrar::new(&mut registry);
        reg.owner = "gems";
        reg.on_client_message("polished", |_, _| {});
        reg.on_client_message("polished", |_, _| {});
        reg.on_client_message("", |_, _| {});
        reg.owner = "other";
        reg.on_client_message("polished", |_, _| {});
        assert_eq!(reg.out.messages.len(), 2, "one per mod and channel");
        assert_eq!(reg.errors.len(), 2, "{:?}", reg.errors);
        assert!(reg.errors[0].contains("two handlers") && reg.errors[1].contains("not a channel name"), "{:?}", reg.errors);
    }

    #[test]
    fn a_player_gets_at_most_16_a_tick_and_none_once_their_part_is_off() {
        let mut p = PlayerMessages::default();
        for i in 0..MAX_PER_TICK {
            assert!(p.queue("gems", i % 2, vec![]));
        }
        assert!(!p.queue("gems", 0, vec![]), "the 17th is dropped");
        // handler 0 is gems', 1 is other's
        p.switch_off("gems", |i| Some(if i == 0 { "gems" } else { "other" }));
        assert!(p.queued.iter().all(|(i, _)| *i == 1), "gems' waiting messages went");
        assert!(!p.queue("gems", 0, vec![]), "gems' part is off");
        assert!(p.queue("other", 1, vec![]), "another mod's still arrive");
    }

    #[test]
    fn a_body_reads_back_and_bad_ones_are_refused() {
        let b = body("example_gems", "polished", &[1, 2, 3]);
        assert_eq!(read_body(&b), Some(("example_gems".into(), "polished".into(), vec![1, 2, 3])));
        assert_eq!(read_body(&body("example_gems", "", &[])), None, "an empty channel");
        assert_eq!(read_body(&body("Example Gems", "x", &[])), None, "not a mod id");
        assert_eq!(read_body(&body("gems", &"c".repeat(65), &[])), None, "a channel too long");
        assert_eq!(read_body(&body("gems", "x", &vec![0; MAX_BODY])), None, "over vanilla's limit");
        assert_eq!(read_body(&[0x05, b'g']), None, "cut short");
        assert!(valid_channel("polished") && !valid_channel("a\nb"));
    }
}
