//! Saved data (design, api.md 9c): values a mod keeps across restarts, per player, per world and per server.
//!
//! ```ignore
//! let rubies = reg.player_data::<u32>("rubies");
//! reg.on_block_broken(move |ev| rubies.update(&ev.player_id(), |n| *n.get_or_insert(0) += 1));
//! reg.on_player_joined(move |ev| {
//!     let n = rubies.get(&ev.player_id()).unwrap_or(0);
//!     ev.tell_player(&format!("You have mined {n} rubies."));
//! });
//! ```
//!
//! - **Keys** are declared in `register` (once each) and stored as `<mod>:<key>`. Values are `serde_json`
//!   bytes, the same in both forms. A value that no longer decodes reads as unset (one warning) and its bytes are
//!   kept until the mod sets a new one.
//! - **Changes** go through the hook's write queue (`writes`): applied in order with its block changes when it
//!   returns, dropped if it fails or its use is cancelled. A `get` in the same call sees its own pending changes.
//!   Where no queue is open (before events, loot, chat) a change applies at once.
//! - **Players**: one map entry per (domain, player), as SteelMC splits player files by domain. Read from
//!   `<domain>/players/data/<uuid>.weld` when SteelMC loads the player file, written when it saves it, dropped
//!   once the player has left.
//! - **Worlds and servers**: in each world's `data/weld.bin`, and the domain's default world's
//!   `data/weld_server.bin`, through SteelMC's `SavedDataManager` (atomic). Read the first time they're used,
//!   written with SteelMC's command data: every five minutes and at shutdown. RAM-only worlds keep them in memory.
//! - **Entries no mod declares** (a mod taken out for a while) are kept and written back unchanged.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde::de::DeserializeOwned;
use steel_utils::saved_data::WincodeSavedDataName;
use uuid::Uuid;

use crate::player::Player;
use crate::world::World as SteelWorld;

use super::hooks::World;
use super::lock;
use super::writes::{self, Change};

/// A mod's entries in one place: full key (`<mod>:<key>`) to its bytes.
pub(crate) type Entries = BTreeMap<String, Vec<u8>>;

/// Which kind of place a key is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    Player,
    World,
    Server,
}

/// One place values live.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Slot {
    /// A player in a domain.
    Player(String, Uuid),
    /// A world, by its key (`domain:world`).
    World(String),
    /// A domain.
    Server(String),
}

/// A world's or domain's entries, and whether they changed since they were last written.
#[derive(Default)]
struct Store {
    entries: Entries,
    dirty: bool,
}

/// Declared keys, with their scope (a name may be used once per scope: they're stored apart).
static DECLARED: Mutex<BTreeMap<(String, Scope), ()>> = Mutex::new(BTreeMap::new());
static PLAYERS: Mutex<Option<HashMap<(String, Uuid), Entries>>> = Mutex::new(None);
static WORLDS: Mutex<Option<HashMap<String, Store>>> = Mutex::new(None);
static SERVERS: Mutex<Option<HashMap<String, Store>>> = Mutex::new(None);
/// Keys already warned about (an undecodable value, an undeclared key), so each warns once.
static WARNED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Player side files are written one at a time.
static PLAYER_FILES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const WORLD_FILE: &str = "weld";
const SERVER_FILE: &str = "weld_server";
const MAGIC: [u8; 4] = *b"WELD";
const VERSION: u16 = 1;

fn world_file() -> WincodeSavedDataName {
    WincodeSavedDataName::try_new(WORLD_FILE, MAGIC, VERSION).expect("a valid name")
}
fn server_file() -> WincodeSavedDataName {
    WincodeSavedDataName::try_new(SERVER_FILE, MAGIC, VERSION).expect("a valid name")
}

fn warn_once(key: &str, message: impl FnOnce() -> String) {
    if lock(&WARNED).get_or_insert_with(HashSet::new).insert(key.to_owned()) {
        log::warn!("{}", message());
    }
}

// ---- Declaring ----

/// Declares `<owner>:<key>` for `scope`: the full key, or why not (a bad name). The registrar refuses a key
/// declared twice in one registration; a later registration (a test's) declares again.
pub(crate) fn declare(owner: &str, key: &str, scope: Scope) -> Result<&'static str, String> {
    let ok = !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-./".contains(c));
    if !ok {
        return Err(format!("saved data key `{key}`: use lowercase letters, digits and `_-./`"));
    }
    let full = format!("{owner}:{key}");
    lock(&DECLARED).insert((full.clone(), scope), ());
    Ok(intern(full))
}

/// The full key, if `owner` declared `key` for `scope` (WebAssembly mods name keys by their short name).
pub(crate) fn declared(owner: &str, key: &str, scope: Scope) -> Option<String> {
    let full = format!("{owner}:{key}");
    if lock(&DECLARED).contains_key(&(full.clone(), scope)) {
        Some(full)
    } else {
        warn_once(&full, || format!("mod `{owner}` used saved data key `{key}` without declaring it as {scope:?} data in register"));
        None
    }
}

// ---- Reading and changing ----

fn stored(slot: &Slot, key: &str) -> Option<Vec<u8>> {
    match slot {
        Slot::Player(domain, id) => lock(&PLAYERS).as_ref()?.get(&(domain.clone(), *id))?.get(key).cloned(),
        Slot::World(name) => lock(&WORLDS).as_ref()?.get(name)?.entries.get(key).cloned(),
        Slot::Server(domain) => lock(&SERVERS).as_ref()?.get(domain)?.entries.get(key).cloned(),
    }
}

/// A key's bytes: the open call's own pending change, else what's stored.
pub(crate) fn read(slot: &Slot, key: &str) -> Option<Vec<u8>> {
    match writes::pending_data(slot, key) {
        Some(pending) => pending,
        None => stored(slot, key),
    }
}

/// Sets (`Some`) or removes (`None`) a key: queued in the open call, else at once.
pub(crate) fn write(world: &Arc<SteelWorld>, slot: Slot, key: &'static str, value: Option<Vec<u8>>) {
    if writes::is_open() {
        writes::queue(world, Change::Data { slot, key, value });
    } else {
        apply(slot, key, value);
    }
}

/// Applies one change (`writes::Writes::apply`, or `write` outside a call).
pub(crate) fn apply(slot: Slot, key: &str, value: Option<Vec<u8>>) {
    fn put(entries: &mut Entries, key: &str, value: Option<Vec<u8>>) {
        match value {
            Some(v) => {
                entries.insert(key.to_owned(), v);
            }
            None => {
                entries.remove(key);
            }
        }
    }
    match slot {
        Slot::Player(domain, id) => {
            put(lock(&PLAYERS).get_or_insert_with(HashMap::new).entry((domain, id)).or_default(), key, value);
        }
        Slot::World(name) => {
            let mut worlds = lock(&WORLDS);
            let store = worlds.get_or_insert_with(HashMap::new).entry(name).or_default();
            put(&mut store.entries, key, value);
            store.dirty = true;
        }
        Slot::Server(domain) => {
            let mut servers = lock(&SERVERS);
            let store = servers.get_or_insert_with(HashMap::new).entry(domain).or_default();
            put(&mut store.entries, key, value);
            store.dirty = true;
        }
    }
}

fn decode<T: DeserializeOwned>(key: &str, bytes: &[u8]) -> Option<T> {
    match serde_json::from_slice(bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            warn_once(key, || format!("saved data `{key}` doesn't read as its type any more ({e}): treated as unset, kept until the mod sets it"));
            None
        }
    }
}

fn encode<T: Serialize>(key: &str, value: &T) -> Option<Vec<u8>> {
    match serde_json::to_vec(value) {
        Ok(v) => Some(v),
        Err(e) => {
            log::error!("saved data `{key}` couldn't be written as JSON ({e}): not changed");
            None
        }
    }
}

// ---- Places ----

#[cfg(test)]
thread_local! {
    /// Worlds whose players tests look up (there's no server in a test).
    static TEST_WORLDS: std::cell::RefCell<Vec<Arc<SteelWorld>>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Makes `world`'s players findable by id in this test thread.
#[cfg(test)]
pub(crate) fn test_world(world: &Arc<SteelWorld>) {
    TEST_WORLDS.with_borrow_mut(|w| w.push(Arc::clone(world)));
}

/// An online player, by id.
fn find_player(id: &Uuid) -> Option<Arc<Player>> {
    #[cfg(test)]
    if let Some(p) = TEST_WORLDS.with_borrow(|ws| ws.iter().find_map(|w| w.players.get_by_uuid(id))) {
        return Some(p);
    }
    let server = super::hooks::server()?;
    server.worlds.values().find_map(|w| w.players.get_by_uuid(id))
}

/// The player's slot and world, if they're online.
fn player_slot(player_id: &str) -> Option<(Slot, Arc<SteelWorld>)> {
    let id: Uuid = player_id.parse().ok()?;
    let player = find_player(&id)?;
    let world = player.get_world();
    Some((Slot::Player(world.domain().to_owned(), id), world))
}

/// A world's slot, read from its file the first time.
fn world_slot(world: &SteelWorld) -> Slot {
    let name = world.key.to_string();
    let loaded = lock(&WORLDS).as_ref().is_some_and(|w| w.contains_key(&name));
    if !loaded {
        let entries = load_entries(&world.saved_data, world_file(), &name);
        lock(&WORLDS).get_or_insert_with(HashMap::new).entry(name.clone()).or_insert(Store { entries, dirty: false });
    }
    Slot::World(name)
}

/// The domain's default world: where its server data is kept (as SteelMC keeps its scoreboard).
fn domain_home(world: &Arc<SteelWorld>) -> Arc<SteelWorld> {
    super::hooks::server()
        .and_then(|s| s.worlds.default_world(world.domain()).cloned())
        .unwrap_or_else(|| Arc::clone(world))
}

/// A domain's slot, read from its file the first time.
fn server_slot(world: &Arc<SteelWorld>) -> Slot {
    let domain = world.domain().to_owned();
    let loaded = lock(&SERVERS).as_ref().is_some_and(|s| s.contains_key(&domain));
    if !loaded {
        let home = domain_home(world);
        let entries = load_entries(&home.saved_data, server_file(), &domain);
        lock(&SERVERS).get_or_insert_with(HashMap::new).entry(domain.clone()).or_insert(Store { entries, dirty: false });
    }
    Slot::Server(domain)
}

fn load_entries(data: &steel_utils::saved_data::SavedDataManager, name: WincodeSavedDataName, what: &str) -> Entries {
    match data.sync_load_wincode::<Vec<(String, Vec<u8>)>>(name) {
        Ok(found) => found.unwrap_or_default().into_iter().collect(),
        Err(e) => {
            log::error!("Weld: couldn't read the saved mod data of {what} ({e}); it starts empty and the file is left as it is until it changes");
            Entries::new()
        }
    }
}

// ---- The handles mods use ----

macro_rules! handle {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        pub struct $name<T> {
            key: &'static str,
            _value: PhantomData<fn() -> T>,
        }
        impl<T> Clone for $name<T> {
            fn clone(&self) -> Self {
                *self
            }
        }
        impl<T> Copy for $name<T> {}
        impl<T> $name<T> {
            pub(crate) const fn new(key: &'static str) -> Self {
                Self { key, _value: PhantomData }
            }
        }
    };
}

handle!(PlayerData, "A value kept per player (`Registrar::player_data`), by the player's id.");
handle!(WorldData, "A value kept per world (`Registrar::world_data`).");
handle!(ServerData, "A value kept for the whole server (per domain: `Registrar::server_data`).");

impl<T: Serialize + DeserializeOwned> PlayerData<T> {
    /// The player's value; `None` when unset or the player isn't online.
    #[must_use]
    pub fn get(&self, player_id: &str) -> Option<T> {
        let (slot, _) = player_slot(player_id)?;
        decode(self.key, &read(&slot, self.key)?)
    }
    /// Sets the player's value; nothing if they aren't online.
    pub fn set(&self, player_id: &str, value: T) {
        if let Some((slot, world)) = player_slot(player_id)
            && let Some(bytes) = encode(self.key, &value)
        {
            write(&world, slot, self.key, Some(bytes));
        }
    }
    /// Removes the player's value.
    pub fn remove(&self, player_id: &str) {
        if let Some((slot, world)) = player_slot(player_id) {
            write(&world, slot, self.key, None);
        }
    }
    /// Reads, changes and keeps the player's value (`None` when unset; leave it `None` to remove it).
    pub fn update<R>(&self, player_id: &str, f: impl FnOnce(&mut Option<T>) -> R) -> Option<R> {
        let (slot, world) = player_slot(player_id)?;
        Some(update(&world, slot, self.key, f))
    }
}

impl<T: Serialize + DeserializeOwned> WorldData<T> {
    /// The world's value.
    #[must_use]
    pub fn get(&self, world: &World<'_>) -> Option<T> {
        decode(self.key, &read(&world_slot(world.world), self.key)?)
    }
    /// Sets the world's value.
    pub fn set(&self, world: &World<'_>, value: T) {
        if let Some(bytes) = encode(self.key, &value) {
            write(world.world, world_slot(world.world), self.key, Some(bytes));
        }
    }
    /// Removes the world's value.
    pub fn remove(&self, world: &World<'_>) {
        write(world.world, world_slot(world.world), self.key, None);
    }
    /// Reads, changes and keeps the world's value.
    pub fn update<R>(&self, world: &World<'_>, f: impl FnOnce(&mut Option<T>) -> R) -> R {
        update(world.world, world_slot(world.world), self.key, f)
    }
}

impl<T: Serialize + DeserializeOwned> ServerData<T> {
    /// The server's value (the domain of `world`).
    #[must_use]
    pub fn get(&self, world: &World<'_>) -> Option<T> {
        decode(self.key, &read(&server_slot(world.world), self.key)?)
    }
    /// Sets the server's value.
    pub fn set(&self, world: &World<'_>, value: T) {
        if let Some(bytes) = encode(self.key, &value) {
            write(world.world, server_slot(world.world), self.key, Some(bytes));
        }
    }
    /// Removes the server's value.
    pub fn remove(&self, world: &World<'_>) {
        write(world.world, server_slot(world.world), self.key, None);
    }
    /// Reads, changes and keeps the server's value.
    pub fn update<R>(&self, world: &World<'_>, f: impl FnOnce(&mut Option<T>) -> R) -> R {
        update(world.world, server_slot(world.world), self.key, f)
    }
}

fn update<T: Serialize + DeserializeOwned, R>(world: &Arc<SteelWorld>, slot: Slot, key: &'static str, f: impl FnOnce(&mut Option<T>) -> R) -> R {
    let old = read(&slot, key);
    let mut value = old.as_deref().and_then(|b| decode(key, b));
    let undecodable = old.is_some() && value.is_none();
    let out = f(&mut value);
    match value {
        Some(v) => {
            if let Some(bytes) = encode(key, &v) {
                write(world, slot, key, Some(bytes));
            }
        }
        // An undecodable value left unset by `f` is kept (it's only replaced by a real `set`).
        None if !undecodable && old.is_some() => write(world, slot, key, None),
        None => {}
    }
    out
}

// ---- WebAssembly: by short key and bytes ----

/// A player's bytes for a WebAssembly mod.
pub(crate) fn wasm_player(owner: &str, player_id: &str, key: &str) -> Option<Vec<u8>> {
    let full = declared(owner, key, Scope::Player)?;
    read(&player_slot(player_id)?.0, &full)
}

/// Sets a player's bytes for a WebAssembly mod.
pub(crate) fn wasm_set_player(owner: &str, player_id: &str, key: &str, value: Option<Vec<u8>>) {
    if let Some(full) = declared(owner, key, Scope::Player)
        && let Some((slot, world)) = player_slot(player_id)
    {
        write(&world, slot, intern(full), value);
    }
}

/// A world's or the server's bytes for a WebAssembly mod.
pub(crate) fn wasm_place(owner: &str, world: &Arc<SteelWorld>, key: &str, scope: Scope) -> Option<Vec<u8>> {
    let full = declared(owner, key, scope)?;
    let slot = if scope == Scope::Server { server_slot(world) } else { world_slot(world) };
    read(&slot, &full)
}

/// Sets a world's or the server's bytes for a WebAssembly mod.
pub(crate) fn wasm_set_place(owner: &str, world: &Arc<SteelWorld>, key: &str, scope: Scope, value: Option<Vec<u8>>) {
    if let Some(full) = declared(owner, key, scope) {
        let slot = if scope == Scope::Server { server_slot(world) } else { world_slot(world) };
        write(world, slot, intern(full), value);
    }
}

/// The declared key's `'static` copy (declared keys are leaked once, at `declare`).
fn intern(full: String) -> &'static str {
    static INTERNED: Mutex<BTreeMap<String, &'static str>> = Mutex::new(BTreeMap::new());
    let mut map = lock(&INTERNED);
    if let Some(k) = map.get(&full) {
        return k;
    }
    let k: &'static str = Box::leak(full.clone().into_boxed_str());
    map.insert(full, k);
    k
}

// ---- Files ----

/// A player's side file, beside SteelMC's (`<domain>/players/data/<uuid>.weld`).
fn player_file(players_dir: &Path, id: Uuid) -> PathBuf {
    players_dir.join("data").join(format!("{id}.weld"))
}

/// Writes a file through a synced temporary file and a rename, so a crash leaves the old or the new one.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("weld.tmp");
    {
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&temp, path)
}

pub(crate) fn encode_file(entries: &Entries) -> io::Result<Vec<u8>> {
    let list: Vec<(String, Vec<u8>)> = entries.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let payload = wincode::serialize(&list).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut bytes = Vec::with_capacity(6 + payload.len());
    bytes.extend_from_slice(&MAGIC);
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    bytes.extend_from_slice(&payload);
    Ok(bytes)
}

pub(crate) fn decode_file(bytes: &[u8]) -> io::Result<Entries> {
    let bad = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    if bytes.len() < 6 || bytes[..4] != MAGIC {
        return Err(bad("not a Weld data file"));
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != VERSION {
        return Err(bad(&format!("Weld data version {version}, this Weld reads {VERSION}")));
    }
    let list: Vec<(String, Vec<u8>)> = wincode::deserialize(&bytes[6..]).map_err(|e| bad(&e.to_string()))?;
    Ok(list.into_iter().collect())
}

/// Reads a player's side file into the map, replacing what's there (a stale entry from a failed join).
pub(crate) async fn load_player(players_dir: &Path, domain: &str, id: Uuid) {
    let path = player_file(players_dir, id);
    let entries = match tokio::fs::read(&path).await {
        Ok(bytes) => match decode_file(&bytes) {
            Ok(e) => e,
            Err(e) => {
                log::error!("Weld: couldn't read {} ({e}); this player's mod data starts empty and the file is kept as {}.bad", path.display(), path.display());
                let _ = tokio::fs::rename(&path, path.with_extension("weld.bad")).await;
                Entries::new()
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => Entries::new(),
        Err(e) => {
            log::error!("Weld: couldn't read {} ({e}); this player's mod data starts empty", path.display());
            Entries::new()
        }
    };
    lock(&PLAYERS).get_or_insert_with(HashMap::new).insert((domain.to_owned(), id), entries);
}

/// Writes a player's side file from the map (atomically: a temporary file, then a rename). An empty entry
/// removes the file; a player Weld never loaded is left alone.
pub(crate) async fn save_player(players_dir: &Path, domain: &str, id: Uuid) -> io::Result<()> {
    let Some(entries) = lock(&PLAYERS).as_ref().and_then(|p| p.get(&(domain.to_owned(), id)).cloned()) else {
        return Ok(());
    };
    let path = player_file(players_dir, id);
    let _one = PLAYER_FILES.lock().await;
    if entries.is_empty() {
        return match tokio::fs::remove_file(&path).await {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let bytes = encode_file(&entries)?;
    tokio::task::spawn_blocking(move || write_atomic(&path, &bytes)).await.map_err(io::Error::other)?
}

/// Forgets a player who has left (every domain's entry: they're saved by then).
pub(crate) fn forget_player(id: Uuid) {
    if let Some(p) = lock(&PLAYERS).as_mut() {
        p.retain(|(_, pid), _| *pid != id);
    }
}

/// Writes every changed world's and domain's entries.
pub(crate) async fn save_places(worlds: impl Iterator<Item = &Arc<SteelWorld>>, home: impl Fn(&str) -> Option<Arc<SteelWorld>>) {
    let worlds: Vec<Arc<SteelWorld>> = worlds.cloned().collect();
    for world in &worlds {
        let name = world.key.to_string();
        let Some(entries) = take_dirty(&WORLDS, &name) else { continue };
        if let Err(e) = world.saved_data.save_wincode(world_file(), &entries.into_iter().collect::<Vec<_>>()).await {
            log::error!("Weld: couldn't save the mod data of world {name}: {e}");
            mark_dirty(&WORLDS, &name);
        }
    }
    let domains: BTreeMap<String, ()> = worlds.iter().map(|w| (w.domain().to_owned(), ())).collect();
    for domain in domains.keys() {
        let Some(entries) = take_dirty(&SERVERS, domain) else { continue };
        let Some(home) = home(domain) else { continue };
        if let Err(e) = home.saved_data.save_wincode(server_file(), &entries.into_iter().collect::<Vec<_>>()).await {
            log::error!("Weld: couldn't save the server mod data of domain {domain}: {e}");
            mark_dirty(&SERVERS, domain);
        }
    }
}

fn take_dirty(map: &Mutex<Option<HashMap<String, Store>>>, name: &str) -> Option<Entries> {
    let mut map = lock(map);
    let store = map.as_mut()?.get_mut(name).filter(|s| s.dirty)?;
    store.dirty = false;
    Some(store.entries.clone())
}

fn mark_dirty(map: &Mutex<Option<HashMap<String, Store>>>, name: &str) {
    if let Some(s) = lock(map).as_mut().and_then(|m| m.get_mut(name)) {
        s.dirty = true;
    }
}

// ---- Where SteelMC calls in (mod.toml) ----

/// `async`, before the `player_data_file` call in `FilePlayerDataStorage::load_domain_player_data`: reads the
/// player's side file too (`dir` is the domain's player folder).
pub async fn player_loading<S, R>(_storage: &S, domain: &&str, uuid: &Uuid, dir: &&PathBuf, _id: &Uuid) -> Option<R> {
    load_player(dir, domain, *uuid).await;
    None
}

/// `async`, before the `write_atomic_player_data` call in `FilePlayerDataStorage::save_domain_player_data`:
/// writes the player's side file first (if SteelMC's write then fails, the side file is one save ahead: design,
/// "Crashes").
pub async fn player_saving<S, D, B, R>(_storage: &S, domain: &&str, uuid: &Uuid, _data: &&D, dir: &&PathBuf, _id: &Uuid, _bytes: &B) -> Option<R> {
    if let Err(e) = save_player(dir, domain, *uuid).await {
        log::error!("Weld: couldn't save the mod data of player {uuid} in domain {domain}: {e}");
    }
    None
}

/// Head of `Server::release_player_admission`: a player who has left (their saves done) is forgotten.
pub fn admission_released<S, K: std::fmt::Debug>(_server: &S, uuid: &mut Uuid, state: &mut K) -> Option<()> {
    if format!("{state:?}") == "Disconnecting" {
        forget_player(*uuid);
    }
    None
}

/// `async` head of `Server::save_command_data` (the five-minute autosave, and shutdown): saves world and
/// server data beside SteelMC's command data.
pub async fn command_data_saving<R>(server: &crate::server::Server) -> Option<R> {
    save_places(server.worlds.values(), |d| server.worlds.default_world(d).cloned()).await;
    None
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use uuid::Uuid;

    use super::super::hooks::{ModRef, World};
    use super::{PlayerData, ServerData, Slot, WorldData, decode_file, encode_file, forget_player, load_player, read, save_places, save_player};
    use crate::test_support::{TestPlayerBuilder, fresh_test_world};

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("weld-saved-{name}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn block_on<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(f)
    }

    /// A player in `world`, findable by id.
    fn online(world: &Arc<crate::world::World>, name: &str, id: i32) -> Arc<crate::player::Player> {
        let p = TestPlayerBuilder::new(Arc::clone(world), name, id).build();
        world.players.insert(Arc::clone(&p));
        super::test_world(world);
        p
    }

    #[test]
    fn a_player_value_survives_a_save_and_a_load() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("weld_saved_player");
        let p = online(&fixture.world, "Saver", 5101);
        let (id, domain) = (p.gameprofile.id(), fixture.world.domain().to_owned());
        let rubies: PlayerData<u32> = PlayerData::new("t:rubies");
        rubies.set(&id.to_string(), 3);
        assert_eq!(rubies.update(&id.to_string(), |n| *n.get_or_insert(0) += 2), Some(()));
        let players = dir("player");
        block_on(save_player(&players, &domain, id)).unwrap();
        assert!(players.join(format!("data/{id}.weld")).is_file());
        forget_player(id);
        assert_eq!(rubies.get(&id.to_string()), None);
        block_on(load_player(&players, &domain, id));
        assert_eq!(rubies.get(&id.to_string()), Some(5));
    }

    #[test]
    fn each_domain_keeps_its_own_entry_and_a_load_replaces_a_stale_one() {
        let id = Uuid::new_v4();
        let (a, b) = (dir("domain-a"), dir("domain-b"));
        super::apply(Slot::Player("a".into(), id), "t:n", Some(b"1".to_vec()));
        super::apply(Slot::Player("b".into(), id), "t:n", Some(b"2".to_vec()));
        block_on(save_player(&a, "a", id)).unwrap();
        block_on(save_player(&b, "b", id)).unwrap();
        // A failed join left a stale entry: the next load reads the file instead.
        super::apply(Slot::Player("a".into(), id), "t:n", Some(b"9".to_vec()));
        block_on(load_player(&a, "a", id));
        assert_eq!(read(&Slot::Player("a".into(), id), "t:n").as_deref(), Some(&b"1"[..]));
        assert_eq!(read(&Slot::Player("b".into(), id), "t:n").as_deref(), Some(&b"2"[..]));
        forget_player(id);
        assert_eq!(read(&Slot::Player("b".into(), id), "t:n"), None);
    }

    #[test]
    fn no_data_writes_no_file_and_emptied_data_removes_it() {
        let id = Uuid::new_v4();
        let players = dir("none");
        block_on(save_player(&players, "d", id)).unwrap(); // never loaded: nothing
        block_on(load_player(&players, "d", id)); // no file: an empty entry
        block_on(save_player(&players, "d", id)).unwrap();
        assert!(!players.join(format!("data/{id}.weld")).exists());
        super::apply(Slot::Player("d".into(), id), "t:n", Some(b"1".to_vec()));
        block_on(save_player(&players, "d", id)).unwrap();
        assert!(players.join(format!("data/{id}.weld")).exists());
        super::apply(Slot::Player("d".into(), id), "t:n", None);
        block_on(save_player(&players, "d", id)).unwrap();
        assert!(!players.join(format!("data/{id}.weld")).exists());
        forget_player(id);
    }

    #[test]
    fn entries_of_a_missing_mod_are_written_back_unchanged() {
        let id = Uuid::new_v4();
        let players = dir("missing");
        std::fs::create_dir_all(players.join("data")).unwrap();
        let mut file = super::Entries::new();
        file.insert("gone_mod:thing".into(), b"[1,2,3]".to_vec());
        std::fs::write(players.join(format!("data/{id}.weld")), encode_file(&file).unwrap()).unwrap();
        block_on(load_player(&players, "d", id));
        super::apply(Slot::Player("d".into(), id), "here:n", Some(b"4".to_vec()));
        block_on(save_player(&players, "d", id)).unwrap();
        let back = decode_file(&std::fs::read(players.join(format!("data/{id}.weld"))).unwrap()).unwrap();
        assert_eq!(back.get("gone_mod:thing").map(Vec::as_slice), Some(&b"[1,2,3]"[..]));
        assert_eq!(back.get("here:n").map(Vec::as_slice), Some(&b"4"[..]));
        forget_player(id);
    }

    #[test]
    fn a_value_that_no_longer_decodes_reads_as_unset_and_is_kept_until_set() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("weld_saved_bad");
        let p = online(&fixture.world, "Changer", 5102);
        let id = p.gameprofile.id();
        let slot = Slot::Player(fixture.world.domain().to_owned(), id);
        super::apply(slot.clone(), "t:typed", Some(br#""a string""#.to_vec()));
        let as_number: PlayerData<u32> = PlayerData::new("t:typed");
        assert_eq!(as_number.get(&id.to_string()), None);
        as_number.update(&id.to_string(), |n| assert!(n.is_none()));
        assert_eq!(read(&slot, "t:typed").as_deref(), Some(&br#""a string""#[..]), "kept");
        as_number.set(&id.to_string(), 7);
        assert_eq!(as_number.get(&id.to_string()), Some(7));
        forget_player(id);
    }

    #[test]
    fn changes_wait_for_the_call_and_a_failed_call_drops_them() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("weld_saved_queue");
        let p = online(&fixture.world, "Queuer", 5103);
        let id = p.gameprofile.id().to_string();
        let n: PlayerData<u32> = PlayerData::new("t:queued");
        // Outside a call: at once.
        n.set(&id, 1);
        assert_eq!(n.get(&id), Some(1));
        // In a call: the call sees its own change, nothing else does until it's applied.
        super::super::writes::open(super::super::writes::MAX_WRITES);
        n.set(&id, 2);
        assert_eq!(n.get(&id), Some(2));
        assert_eq!(super::stored(&Slot::Player(fixture.world.domain().to_owned(), p.gameprofile.id()), "t:queued").as_deref(), Some(&b"1"[..]));
        let writes = super::super::writes::close().unwrap();
        drop(writes); // the call failed
        assert_eq!(n.get(&id), Some(1));
        super::super::writes::open(super::super::writes::MAX_WRITES);
        n.set(&id, 3);
        super::super::writes::close().unwrap().apply(ModRef::of("t"));
        assert_eq!(n.get(&id), Some(3));
        forget_player(p.gameprofile.id());
    }

    #[test]
    fn world_and_server_data_files_read_back_and_a_change_is_saved_once() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("weld_saved_world");
        let view = World { world: &fixture.world, owner: "t", block: None };
        let beacons: WorldData<Vec<i32>> = WorldData::new("t:beacons");
        let stones: ServerData<String> = ServerData::new("t:stones_world_test");
        beacons.set(&view, vec![1, 2]);
        stones.set(&view, "north".into());
        let name = fixture.world.key.to_string();
        let entries = super::take_dirty(&super::WORLDS, &name).expect("changed");
        assert!(super::take_dirty(&super::WORLDS, &name).is_none(), "written once until it changes again");
        // The file SteelMC's saved data writes for it, read back.
        let data = steel_utils::saved_data::SavedDataManager::new(Some(&dir("world")));
        block_on(data.save_wincode(super::world_file(), &entries.into_iter().collect::<Vec<_>>())).unwrap();
        let back = super::load_entries(&data, super::world_file(), "test");
        assert_eq!(back.get("t:beacons").map(Vec::as_slice), Some(&b"[1,2]"[..]));
        assert_eq!(stones.get(&view).as_deref(), Some("north"));
    }

    #[test]
    fn a_ram_only_world_keeps_its_data_in_memory() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("weld_saved_ram");
        let view = World { world: &fixture.world, owner: "t", block: None };
        let n: WorldData<u8> = WorldData::new("t:ram");
        n.set(&view, 5);
        block_on(save_places([&fixture.world].into_iter(), |_| None));
        assert_eq!(n.get(&view), Some(5));
    }

    #[test]
    fn a_key_declared_twice_is_a_registration_error() {
        let mut registry = steel_registry::Registry::new_vanilla();
        let mut reg = super::super::Registrar::new(&mut registry);
        reg.owner = "twice";
        let _a = reg.player_data::<u32>("n");
        let _b = reg.world_data::<u32>("n"); // another scope: allowed
        let _c = reg.player_data::<u32>("n");
        let _d = reg.player_data::<u32>("Bad Key");
        assert_eq!(reg.errors.len(), 2, "{:?}", reg.errors);
    }
}
