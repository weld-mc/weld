//! A mod's own permissions (design api.md 9d-2): `reg.permission("vein_mine")` declares `<mod>.vein_mine`, which
//! admins allow or deny in SteelMC's groups or for one player (`/perms`, `groups.toml`), and hooks ask.
//!
//! ```ignore
//! let vein = reg.permission("vein_mine").everyone();
//! reg.on_block_broken(move |ev| if ev.allowed(&vein) { ... });
//! ```
//!
//! - Unset (no group or rule names it) means no, unless the mod says `.everyone()`; ops have everything.
//! - SteelMC's rules may hold for one world or domain only: the player's current world counts.
//! - A command asks for whoever started it (`cmd.allowed(..)`): `/execute as` lends no rights, and the console
//!   may do everything.

use std::collections::BTreeMap;
use std::sync::Mutex;

use uuid::Uuid;

use crate::command::execution::CommandSource;
use crate::command::execution::CommandPermissionSource as _;
use crate::permission::{PermissionContext, PermissionExpr, PermissionKey, PermissionSegment, PermissionState};
use crate::player::Player;

/// Every declared permission, by mod and short name.
static DECLARED: Mutex<BTreeMap<(&'static str, String), &'static PermissionExpr>> = Mutex::new(BTreeMap::new());

/// A permission a mod declared (`Registrar::permission`); ask it with a hook's `allowed`, or `allows` by id.
#[derive(Debug, Clone, Copy)]
pub struct Permission {
    expr: &'static PermissionExpr,
    everyone: bool,
}

impl Permission {
    /// Allowed for everyone unless a group or rule denies it (else: ops, and groups given it).
    #[must_use]
    pub const fn everyone(mut self) -> Self {
        self.everyone = true;
        self
    }
    /// Whether a player, by id, has it: for a player who isn't the hook's own (an attacker, `online_players`).
    /// Offline ones are answered from their groups and rules.
    #[must_use]
    pub fn allows(&self, player_id: &str) -> bool {
        self.answer(by_id(self.expr, player_id))
    }
    /// The default when nothing sets it.
    const fn answer(self, state: Option<bool>) -> bool {
        match state {
            Some(b) => b,
            None => self.everyone,
        }
    }
    pub(crate) fn allows_player(&self, player: &Player) -> bool {
        self.answer(set(player.permission_state(self.expr)))
    }
    pub(crate) fn allows_source(&self, source: &CommandSource) -> bool {
        self.answer(set(source.permission_state(self.expr)))
    }
}

/// Allowed or denied; `None` when nothing sets it.
fn set(state: Option<PermissionState>) -> Option<bool> {
    state.map(|s| s == PermissionState::Allow)
}

fn by_id(expr: &PermissionExpr, player_id: &str) -> Option<bool> {
    let Ok(id) = player_id.parse::<Uuid>() else { return Some(false) };
    if let Some(player) = super::saved::find_player(&id) {
        return set(player.permission_state(expr));
    }
    // Not in a world (leaving, or offline): what their groups and own rules say, outside any world.
    let server = super::hooks::server()?;
    set(server.command_permission_snapshot(id).resolve_in(expr, &PermissionContext::global()))
}

/// Declares `<owner>.<name>`; `Err` says what's wrong with the name.
pub(crate) fn declare(owner: &'static str, name: &str) -> Result<Permission, String> {
    let bad = || format!("permission \"{name}\": use lowercase letters, digits, _ and -, in parts split by dots (`{owner}.` is added for you)");
    let segments: Vec<_> = [owner].into_iter().chain(name.split('.')).map(|s| PermissionSegment::parse(s.to_owned())).collect::<Result<_, _>>().map_err(|_| bad())?;
    if name.split('.').next() == Some("command") {
        return Err(format!("permission \"{name}\": `{owner}.command` is for the mod's commands, which have their own permissions"));
    }
    let key = PermissionKey::from_segments(segments).map_err(|_| bad())?;
    // Leaked once per declared name: asked from any thread for the rest of the run.
    let expr = *super::lock(&DECLARED).entry((owner, name.to_owned())).or_insert_with(|| Box::leak(Box::new(PermissionExpr::key(key))));
    Ok(Permission { expr, everyone: false })
}

/// What a failed declaration hands back: the server stops when registration ends, so it's never asked.
pub(crate) fn never() -> Permission {
    static NEVER: std::sync::OnceLock<PermissionExpr> = std::sync::OnceLock::new();
    let expr = NEVER.get_or_init(|| PermissionExpr::Any(Vec::new()));
    Permission { expr, everyone: false }
}

/// The declared permissions' full keys, of the mods `of` picks, for `/perms`' suggestions.
pub(crate) fn keys(of: impl Fn(&str) -> bool) -> Vec<PermissionKey> {
    let declared = super::lock(&DECLARED);
    declared.iter().filter(|((owner, _), _)| of(owner)).filter_map(|(_, e)| if let PermissionExpr::Key(k) = e { Some(k.clone()) } else { None }).collect()
}

// ---- WebAssembly mods: by the short name; the guest applies its default when unset ----

fn named(owner: &str, name: &str) -> Option<&'static PermissionExpr> {
    let found = super::lock(&DECLARED).iter().find(|((o, n), _)| *o == owner && n == name).map(|(_, e)| *e);
    if found.is_none() {
        super::saved::warn_once(&format!("{owner}.{name}"), || format!("mod `{owner}` asked for permission `{name}` without declaring it in register: refused"));
    }
    found
}

pub(crate) fn wasm_player(owner: &str, player_id: &str, name: &str) -> Option<bool> {
    named(owner, name).map_or(Some(false), |e| by_id(e, player_id))
}

pub(crate) fn wasm_source(owner: &str, source: &CommandSource, name: &str) -> Option<bool> {
    named(owner, name).map_or(Some(false), |e| set(source.permission_state(e)))
}
