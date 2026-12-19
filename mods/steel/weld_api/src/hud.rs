//! HUD elements (client.md 8d): templates a mod registers (a bar, a line of text, an icon, each placed on the
//! screen), whose values the server sets per player. Weld Client draws them; the server keeps each player's
//! values, sends only changes (`weld:hud`), and sends the visible ones again when the player joins (bug H5).

use std::collections::HashMap;
use std::fmt;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, OnceLock};

use steel_protocol::packet_traits::ClientPacket;
use steel_protocol::utils::ConnectionProtocol;
use steel_registry::packets::play::C_CUSTOM_PAYLOAD;
use steel_utils::Identifier;
use steel_utils::codec::VarInt;
use steel_utils::serial::WriteTo;
use uuid::Uuid;

use crate::player::Player;

use super::hooks::ModRef;

/// The longest text a template may hold, in characters.
pub const MAX_TEXT: u32 = 256;
/// How far from its anchor an element may be placed, in GUI pixels.
const MAX_OFFSET: i32 = 4096;

/// Where on the screen an element is placed from: `x` and `y` are its offset from that point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Anchor {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl Anchor {
    /// Its name in the bundle.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::TopLeft => "top_left",
            Self::TopCenter => "top_center",
            Self::TopRight => "top_right",
            Self::CenterLeft => "center_left",
            Self::Center => "center",
            Self::CenterRight => "center_right",
            Self::BottomLeft => "bottom_left",
            Self::BottomCenter => "bottom_center",
            Self::BottomRight => "bottom_right",
        }
    }
}

/// What a template draws.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HudKind {
    /// A GUI sprite drawn from the left as far as its value (0 to 1).
    Bar { sprite: Identifier },
    /// A line of text, up to `max_chars` characters.
    Text { max_chars: u32 },
    /// A GUI sprite, shown or hidden.
    Icon { sprite: Identifier },
}

/// A registered template.
#[derive(Debug, Clone)]
pub struct HudLayout {
    pub id: Identifier,
    pub kind: HudKind,
    pub anchor: Anchor,
    pub x: i32,
    pub y: i32,
}

/// A template and its mod (a switched-off mod's elements are hidden and stay so).
pub struct HudDef {
    pub layout: HudLayout,
    pub(crate) owner: ModRef,
}

impl fmt::Debug for HudDef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HudDef").field("layout", &self.layout).field("owner", &self.owner.id()).finish()
    }
}

/// A HUD element a mod registered. If its registration failed, the error is reported when registration ends
/// and setting it does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModHud(pub(crate) Option<usize>);

/// Builds a template: one of `bar`, `text` or `icon`, then `at`.
pub struct HudBuilder<'r, 'a> {
    reg: &'r mut super::Registrar<'a>,
    name: String,
    kind: Option<HudKind>,
    anchor: Anchor,
    x: i32,
    y: i32,
    errors: Vec<String>,
}

impl<'r, 'a> HudBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut super::Registrar<'a>, name: &str) -> Self {
        Self { reg, name: name.to_owned(), kind: None, anchor: Anchor::TopLeft, x: 0, y: 0, errors: Vec::new() }
    }

    fn kind(mut self, kind: Result<HudKind, String>) -> Self {
        match kind {
            Ok(_) if self.kind.is_some() => self.errors.push("is a bar, a text or an icon, not two of them".to_owned()),
            Ok(k) => self.kind = Some(k),
            Err(e) => self.errors.push(e),
        }
        self
    }

    /// A bar: the GUI sprite (`assets/<mod>/textures/gui/sprites/<path>.png`, as "example_gems:hud/polish_bar"),
    /// drawn from the left as far as its value.
    pub fn bar(self, sprite: &str) -> Self {
        let kind = sprite.parse().map(|sprite| HudKind::Bar { sprite }).map_err(|_| format!("bar: \"{sprite}\" is not a sprite name"));
        self.kind(kind)
    }

    /// A line of text, up to `max_chars` characters (longer text is cut).
    pub fn text(self, max_chars: u32) -> Self {
        let kind = if (1..=MAX_TEXT).contains(&max_chars) {
            Ok(HudKind::Text { max_chars })
        } else {
            Err(format!("text: {max_chars} characters is not 1 to {MAX_TEXT}"))
        };
        self.kind(kind)
    }

    /// An icon: a GUI sprite, shown or hidden.
    pub fn icon(self, sprite: &str) -> Self {
        let kind = sprite.parse().map(|sprite| HudKind::Icon { sprite }).map_err(|_| format!("icon: \"{sprite}\" is not a sprite name"));
        self.kind(kind)
    }

    /// Where it's drawn: `x`, `y` GUI pixels from the anchor (top left until set).
    pub fn at(mut self, anchor: Anchor, x: i32, y: i32) -> Self {
        if x.abs() > MAX_OFFSET || y.abs() > MAX_OFFSET {
            self.errors.push(format!("at: {x}, {y} is more than {MAX_OFFSET} pixels from its anchor"));
        }
        (self.anchor, self.x, self.y) = (anchor, x, y);
        self
    }

    /// Adds the template, `<mod id>:<name>`.
    pub fn register(self) -> ModHud {
        let Self { reg, name, kind, anchor, x, y, mut errors } = self;
        let id = Identifier::new(reg.owner().to_owned(), name.clone());
        if !super::menus::valid_name(&name) {
            errors.push("is not a valid name (a-z, 0-9, _)".to_owned());
        } else if reg.out.huds.iter().any(|h| h.layout.id == id) {
            errors.push("is registered twice".to_owned());
        }
        if kind.is_none() && errors.is_empty() {
            errors.push("needs `bar`, `text` or `icon`".to_owned());
        }
        let (Some(kind), true) = (kind, errors.is_empty()) else {
            for e in errors {
                reg.error(format_args!("hud \"{name}\": {e}"));
            }
            return ModHud(None);
        };
        let owner = ModRef::of(reg.owner());
        reg.out.huds.push(Arc::new(HudDef { layout: HudLayout { id, kind, anchor, x, y }, owner }));
        ModHud(Some(reg.out.huds.len() - 1))
    }
}

// ---- Values, per player ----

/// A visible element's value.
#[derive(Debug, Clone, PartialEq)]
enum Value {
    Bar(f32),
    Text(String),
    Shown,
}

/// Each player's visible elements, by template index (absent: hidden). Kept after they leave, so a relog
/// shows them again (bug H5); a server restart forgets them.
fn values() -> &'static Mutex<HashMap<Uuid, HashMap<usize, Value>>> {
    static VALUES: OnceLock<Mutex<HashMap<Uuid, HashMap<usize, Value>>>> = OnceLock::new();
    VALUES.get_or_init(Mutex::default)
}

/// For tests without the server's registration: the templates `defs` gives.
#[cfg(test)]
pub(crate) static TEST_DEFS: Mutex<Option<&'static [Arc<HudDef>]>> = Mutex::new(None);

fn defs() -> &'static [Arc<HudDef>] {
    #[cfg(test)]
    if let Some(d) = *super::lock(&TEST_DEFS) {
        return d;
    }
    super::registered().map_or(&[], |r| r.huds.as_slice())
}

/// The `weld:hud` payload: the template's index, then 0 hide, 1 a bar's value (f32), 2 a text, 3 show.
fn payload(index: usize, value: Option<&Value>) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = VarInt(i32::try_from(index).unwrap_or(i32::MAX)).write(&mut out);
    match value {
        None => out.push(0),
        Some(Value::Bar(v)) => {
            out.push(1);
            out.extend(v.to_be_bytes());
        }
        Some(Value::Text(t)) => {
            out.push(2);
            let _ = VarInt(i32::try_from(t.len()).unwrap_or(i32::MAX)).write(&mut out);
            out.extend(t.as_bytes());
        }
        Some(Value::Shown) => out.push(3),
    }
    out
}

/// A play-phase `weld:` custom payload, written as vanilla reads it (no length before the payload, unlike
/// SteelMC's `CCustomPayload`).
struct WeldPayload(Vec<u8>);

impl WriteTo for WeldPayload {
    fn write(&self, writer: &mut impl Write) -> io::Result<()> {
        writer.write_all(&self.0)
    }
}

impl ClientPacket for WeldPayload {
    fn get_id(&self, protocol: ConnectionProtocol) -> Option<i32> {
        (protocol == ConnectionProtocol::Play).then_some(C_CUSTOM_PAYLOAD)
    }
}

fn send(player: &Player, index: usize, value: Option<&Value>) {
    send_weld(player, "hud", &payload(index, value));
}

/// Sends a play-phase `weld:<channel>` payload.
pub(crate) fn send_weld(player: &Player, channel: &str, payload: &[u8]) {
    player.send_packet(WeldPayload(super::companion::custom_payload(channel, payload)));
}

/// Sets one element for a player, sending it only if it changed. Players without Weld Client get nothing.
fn change(player: &Player, hud: ModHud, value: Option<Value>) {
    let Some(i) = hud.0 else { return };
    if !super::menus::has_client(player) || defs().get(i).is_none_or(|d| d.owner.is_off()) {
        return;
    }
    let changed = update(&mut super::lock(values()), player.gameprofile.id(), i, value.as_ref());
    if changed {
        send(player, i, value.as_ref());
    }
}

/// Records a player's new value for an element; whether it changed (only a change is sent, bug K1's HUD twin).
fn update(all: &mut HashMap<Uuid, HashMap<usize, Value>>, player: Uuid, i: usize, value: Option<&Value>) -> bool {
    let mine = all.entry(player).or_default();
    match value {
        Some(v) => mine.insert(i, v.clone()).as_ref() != Some(v),
        None => mine.remove(&i).is_some(),
    }
}

/// Sends a joining player their visible elements (`player_joined_event`).
pub(crate) fn resend(player: &Player) {
    if !super::menus::has_client(player) {
        return;
    }
    let visible: Vec<(usize, Value)> =
        super::lock(values()).get(&player.gameprofile.id()).map(|m| m.iter().map(|(i, v)| (*i, v.clone())).collect()).unwrap_or_default();
    for (i, v) in visible {
        if defs().get(i).is_some_and(|d| !d.owner.is_off()) {
            send(player, i, Some(&v));
        }
    }
}

/// A player's HUD, from a hook that has one (`ctx.hud()`).
pub struct Hud<'a> {
    pub(crate) player: &'a Player,
}

impl Hud<'_> {
    fn def(hud: ModHud) -> Option<&'static HudDef> {
        hud.0.and_then(|i| defs().get(i)).map(AsRef::as_ref)
    }

    /// Shows a bar filled to `value` (0 to 1).
    pub fn set(&self, hud: ModHud, value: f32) {
        if let Some(d) = Self::def(hud) {
            assert!(matches!(d.layout.kind, HudKind::Bar { .. }), "hud {} is not a bar", d.layout.id);
            let value = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
            change(self.player, hud, Some(Value::Bar(value)));
        }
    }

    /// Shows a text, cut to the template's length.
    pub fn set_text(&self, hud: ModHud, text: &str) {
        if let Some(d) = Self::def(hud) {
            let HudKind::Text { max_chars } = d.layout.kind else { panic!("hud {} is not a text", d.layout.id) };
            change(self.player, hud, Some(Value::Text(text.chars().take(max_chars as usize).collect())));
        }
    }

    /// Shows an icon.
    pub fn show(&self, hud: ModHud) {
        if let Some(d) = Self::def(hud) {
            assert!(matches!(d.layout.kind, HudKind::Icon { .. }), "hud {}: `show` is for icons (set a bar or text)", d.layout.id);
            change(self.player, hud, Some(Value::Shown));
        }
    }

    /// Hides an element.
    pub fn hide(&self, hud: ModHud) {
        change(self.player, hud, None);
    }
}

/// A change a package asked for (`set-hud`), checked when asked and applied when its hook returns.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Change {
    Hide,
    Bar(f32),
    Text(String),
    Show,
}

/// A mod's `n`th HUD element (a package's numbers count its own).
pub(crate) fn of_mod(owner: &str, n: u32) -> Option<ModHud> {
    defs().iter().enumerate().filter(|(_, d)| d.owner.id() == owner).nth(n as usize).map(|(i, _)| ModHud(Some(i)))
}

/// Why a change doesn't fit the element, if it doesn't (the hook fails, as a wrong kind does for woven mods).
pub(crate) fn misfit(hud: ModHud, change: &Change) -> Option<String> {
    let d = hud.0.and_then(|i| defs().get(i))?;
    let fits = match (&d.layout.kind, change) {
        (_, Change::Hide) | (HudKind::Bar { .. }, Change::Bar(_)) | (HudKind::Text { .. }, Change::Text(_)) | (HudKind::Icon { .. }, Change::Show) => true,
        _ => false,
    };
    (!fits).then(|| format!("hud {}: that value is for another kind of element", d.layout.id))
}

impl Hud<'_> {
    /// Applies a package's change (already checked with `misfit`).
    pub(crate) fn apply(&self, hud: ModHud, change: Change) {
        match change {
            Change::Hide => self.hide(hud),
            Change::Bar(v) => self.set(hud, v),
            Change::Text(t) => self.set_text(hud, &t),
            Change::Show => self.show(hud),
        }
    }
}

#[cfg(test)]
mod tests;
