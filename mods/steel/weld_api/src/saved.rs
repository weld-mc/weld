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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use serde::de::DeserializeOwned;
use steel_utils::saved_data::WincodeSavedDataName;
use uuid::Uuid;

use crate::player::Player;
use crate::world::World as SteelWorld;

use super::hooks::World;
use super::lock;
use super::worn;
use super::writes::{self, Change};

/// A mod's entries in one place: full key (`<mod>:<key>`) to its bytes.
pub(crate) type Entries = BTreeMap<String, Vec<u8>>;

/// Which kind of place a key is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    Player,
    World,
    Server,
    Chunk,
    Block,
    Entity,
    Item,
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
    /// A chunk of a world: the world's key, the chunk's x and z.
    Chunk(String, i32, i32),
    /// A block position of a world.
    Block(String, i32, i32, i32),
    /// One of the mods' mobs, which has them itself.
    Entity(Uuid),
}

/// A world's or domain's entries, and whether they changed since they were last written.
#[derive(Default)]
struct Store {
    entries: Entries,
    dirty: bool,
}

/// A player's entries in a domain, and whether they're in a file: with players kept in memory they stay here when the player leaves.
#[derive(Default)]
struct OfPlayer {
    entries: Entries,
    filed: bool,
}

/// Declared keys, with their scope (a name may be used once per scope: they're stored apart).
static DECLARED: Mutex<BTreeMap<(String, Scope), ()>> = Mutex::new(BTreeMap::new());
static PLAYERS: Mutex<Option<HashMap<(String, Uuid), OfPlayer>>> = Mutex::new(None);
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

pub(crate) fn warn_once(key: &str, message: impl FnOnce() -> String) {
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
    if matches!(scope, Scope::Chunk | Scope::Block) {
        USES_REGIONS.store(true, Ordering::Relaxed);
    }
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

pub(crate) fn stored(slot: &Slot, key: &str) -> Option<Vec<u8>> {
    match slot {
        Slot::Player(domain, id) => lock(&PLAYERS).as_ref()?.get(&(domain.clone(), *id))?.entries.get(key).cloned(),
        Slot::World(name) => lock(&WORLDS).as_ref()?.get(name)?.entries.get(key).cloned(),
        Slot::Server(domain) => lock(&SERVERS).as_ref()?.get(domain)?.entries.get(key).cloned(),
        Slot::Chunk(world, x, z) => region_read(world, *x, *z, |c| c.entries.get(key).cloned()),
        Slot::Block(world, x, y, z) => region_read(world, *x >> 4, *z >> 4, |c| c.blocks.get(&(*x, *y, *z))?.1.get(key).cloned()),
        Slot::Entity(id) => super::values::of_entity(find_world(|w| w.get_entity_by_uuid(id))?.as_ref(), key),
    }
}

/// A key's bytes: the open call's own pending change, else what's stored.
pub(crate) fn read(slot: &Slot, key: &str) -> Option<Vec<u8>> {
    match writes::pending_data(slot, key) {
        Some(pending) => pending,
        None => stored(slot, key),
    }
}

/// A key's bytes, where a block's are only its block's (`read` otherwise).
fn read_in(world: &SteelWorld, slot: &Slot, key: &str) -> Option<Vec<u8>> {
    match slot {
        Slot::Block(_, x, y, z) => block_read(world, *x, *y, *z, key),
        _ => read(slot, key),
    }
}

/// Sets (`Some`) or removes (`None`) a key: queued in the open call, else at once.
pub(crate) fn write(world: &Arc<SteelWorld>, slot: Slot, key: &'static str, value: Option<Vec<u8>>) {
    if let Slot::Chunk(w, x, z) | Slot::Block(w, x, _, z) = &slot {
        let (cx, cz) = if matches!(slot, Slot::Block(..)) { (*x >> 4, *z >> 4) } else { (*x, *z) };
        if !chunk_in_use(w, cx, cz) {
            warn_once(&format!("{key}@unloaded"), || format!("saved data `{key}`: a change for chunk {cx} {cz}, which isn't loaded, is skipped (data follows loaded chunks)"));
            return;
        }
    }
    if writes::is_open() {
        writes::queue(world, Change::Data { slot, key, value });
    } else {
        apply(Some(world), slot, key, value);
    }
}

/// Applies one change (`writes::Writes::apply`, or `write` outside a call). A block's entry records the block
/// there now (`world`), so it goes with that block.
pub(crate) fn apply(world: Option<&Arc<SteelWorld>>, slot: Slot, key: &str, value: Option<Vec<u8>>) {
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
            put(&mut lock(&PLAYERS).get_or_insert_with(HashMap::new).entry((domain, id)).or_default().entries, key, value);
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
        Slot::Entity(id) => {
            if let Some(entity) = find_world(|w| w.get_entity_by_uuid(&id)) {
                super::values::put_entity(entity.as_ref(), key, value.as_deref());
            }
        }
        Slot::Chunk(w, x, z) => region_change(&w, x, z, |c| put(&mut c.entries, key, value)),
        Slot::Block(w, x, y, z) => {
            let Some(block) = world.map(|w| block_key(w, x, y, z)) else { return };
            if value.is_some() {
                ANY_BLOCKS.store(true, Ordering::Relaxed);
            }
            region_change(&w, x >> 4, z >> 4, |c| {
                let entry = c.blocks.entry((x, y, z)).or_insert_with(|| (block.clone(), Entries::new()));
                if entry.0 != block {
                    *entry = (block, Entries::new()); // another block is there now: the old one's entries went with it
                }
                put(&mut entry.1, key, value);
                if entry.1.is_empty() {
                    c.blocks.remove(&(x, y, z));
                }
            });
        }
    }
}

pub(crate) fn decode<T: DeserializeOwned>(key: &str, bytes: &[u8]) -> Option<T> {
    match serde_json::from_slice(bytes) {
        Ok(v) => Some(v),
        Err(e) => {
            warn_once(key, || format!("saved data `{key}` doesn't read as its type any more ({e}): treated as unset, kept until the mod sets it"));
            None
        }
    }
}

pub(crate) fn encode<T: Serialize>(key: &str, value: &T) -> Option<Vec<u8>> {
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
pub(crate) fn find_player(id: &Uuid) -> Option<Arc<Player>> {
    #[cfg(test)]
    if let Some(p) = TEST_WORLDS.with_borrow(|ws| ws.iter().find_map(|w| w.players.get_by_uuid(id))) {
        return Some(p);
    }
    let server = super::hooks::server()?;
    server.worlds.values().find_map(|w| w.players.get_by_uuid(id))
}

/// What `f` finds first in the server's worlds.
pub(crate) fn find_world<T>(f: impl Fn(&Arc<SteelWorld>) -> Option<T>) -> Option<T> {
    #[cfg(test)]
    if let Some(found) = TEST_WORLDS.with_borrow(|ws| ws.iter().find_map(&f)) {
        return Some(found);
    }
    super::hooks::server()?.worlds.values().find_map(f)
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

// ---- Chunks and blocks, by region (9c-2) ----

/// A block position, as stored.
type BlockAt = (i32, i32, i32);

/// A chunk's entries, and its blocks' (with the block each belongs to).
#[derive(Default, Clone)]
struct ChunkEntry {
    entries: Entries,
    blocks: BTreeMap<BlockAt, (String, Entries)>,
}

impl ChunkEntry {
    fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.blocks.is_empty()
    }
}

/// A region's (32×32 chunks) entries, the chunks of it in use, and whether they changed since they were written
/// (`changes` counts each change, so a write knows if it's still current).
#[derive(Default)]
struct Region {
    chunks: BTreeMap<(i32, i32), ChunkEntry>,
    in_use: HashSet<(i32, i32)>,
    dirty: bool,
    changes: u64,
}

/// A world's key and a region's position.
type RegionAt = (String, i32, i32);

static REGIONS: Mutex<Option<HashMap<RegionAt, Region>>> = Mutex::new(None);
/// Whether any mod declared chunk or block data: without, chunk loads cost one check.
static USES_REGIONS: AtomicBool = AtomicBool::new(false);
/// Whether any block entry was ever set: without, `set_block` costs one check.
static ANY_BLOCKS: AtomicBool = AtomicBool::new(false);
/// Region side files are written one at a time.
static REGION_FILES: Mutex<()> = Mutex::new(());

fn region_at(world: &str, cx: i32, cz: i32) -> RegionAt {
    (world.to_owned(), cx >> 5, cz >> 5)
}

fn chunk_in_use(world: &str, cx: i32, cz: i32) -> bool {
    lock(&REGIONS).as_ref().and_then(|r| r.get(&region_at(world, cx, cz))).is_some_and(|r| r.in_use.contains(&(cx, cz)))
}

fn region_read<R>(world: &str, cx: i32, cz: i32, f: impl FnOnce(&ChunkEntry) -> Option<R>) -> Option<R> {
    f(lock(&REGIONS).as_ref()?.get(&region_at(world, cx, cz))?.chunks.get(&(cx, cz))?)
}

/// Changes a loaded chunk's entries (nothing for a chunk not in use: it unloaded since the change was queued).
fn region_change(world: &str, cx: i32, cz: i32, f: impl FnOnce(&mut ChunkEntry)) {
    let mut regions = lock(&REGIONS);
    let Some(region) = regions.as_mut().and_then(|r| r.get_mut(&region_at(world, cx, cz))) else { return };
    if !region.in_use.contains(&(cx, cz)) {
        return;
    }
    let chunk = region.chunks.entry((cx, cz)).or_default();
    f(chunk);
    if chunk.is_empty() {
        region.chunks.remove(&(cx, cz));
    }
    region.dirty = true;
    region.changes += 1;
}

/// The key of the block at a position (`minecraft:air` where there's none).
fn block_key(world: &SteelWorld, x: i32, y: i32, z: i32) -> String {
    use steel_registry::blocks::block_state_ext::BlockStateExt as _;
    world.get_block_state(steel_utils::BlockPos::new(x, y, z)).get_block().key.to_string()
}

/// A block entry's bytes, if it belongs to the block there now.
fn block_read(world: &SteelWorld, x: i32, y: i32, z: i32, key: &str) -> Option<Vec<u8>> {
    let slot = Slot::Block(world.key.to_string(), x, y, z);
    if let Some(pending) = writes::pending_data(&slot, key) {
        return pending;
    }
    let (block, bytes) = region_read(&slot_world(&slot), x >> 4, z >> 4, |c| {
        let (block, entries) = c.blocks.get(&(x, y, z))?;
        Some((block.clone(), entries.get(key)?.clone()))
    })?;
    (block == block_key(world, x, y, z)).then_some(bytes)
}

fn slot_world(slot: &Slot) -> String {
    match slot {
        Slot::Chunk(w, ..) | Slot::Block(w, ..) | Slot::World(w) => w.clone(),
        Slot::Player(d, _) | Slot::Server(d) => d.clone(),
        Slot::Entity(id) => id.to_string(),
    }
}

/// Where a world's region side files go (`<world>/weld/`); `None` for a RAM-only world.
fn region_dir(world: &SteelWorld) -> Option<PathBuf> {
    world.level_data.read().path.as_deref()?.parent().map(|p| p.join("weld"))
}

fn region_file(dir: &Path, rx: i32, rz: i32) -> PathBuf {
    dir.join(format!("r.{rx}.{rz}.weld"))
}

/// A region side file's contents, as stored: per chunk, its entries and its blocks'.
type RegionFile = Vec<((i32, i32), Vec<(String, Vec<u8>)>, Vec<(BlockAt, String, Vec<(String, Vec<u8>)>)>)>;

fn encode_region(chunks: &BTreeMap<(i32, i32), ChunkEntry>) -> io::Result<Vec<u8>> {
    let list: RegionFile = chunks
        .iter()
        .map(|(at, c)| {
            let blocks = c.blocks.iter().map(|(p, (b, e))| (*p, b.clone(), e.clone().into_iter().collect())).collect();
            (*at, c.entries.clone().into_iter().collect(), blocks)
        })
        .collect();
    let payload = wincode::serialize(&list).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let mut bytes = Vec::with_capacity(6 + payload.len());
    bytes.extend_from_slice(&MAGIC);
    bytes.extend_from_slice(&VERSION.to_le_bytes());
    bytes.extend_from_slice(&payload);
    Ok(bytes)
}

fn decode_region(bytes: &[u8]) -> io::Result<BTreeMap<(i32, i32), ChunkEntry>> {
    let bad = |why: String| io::Error::new(io::ErrorKind::InvalidData, why);
    if bytes.len() < 6 || bytes[..4] != MAGIC || u16::from_le_bytes([bytes[4], bytes[5]]) != VERSION {
        return Err(bad("not a Weld region data file of this version".into()));
    }
    let list: RegionFile = wincode::deserialize(&bytes[6..]).map_err(|e| bad(e.to_string()))?;
    Ok(list
        .into_iter()
        .map(|(at, entries, blocks)| {
            let blocks = blocks.into_iter().map(|(p, b, e)| (p, (b, e.into_iter().collect()))).collect();
            (at, ChunkEntry { entries: entries.into_iter().collect(), blocks })
        })
        .collect())
}

async fn read_region(dir: PathBuf, rx: i32, rz: i32) -> BTreeMap<(i32, i32), ChunkEntry> {
    let path = region_file(&dir, rx, rz);
    match tokio::fs::read(&path).await {
        Ok(bytes) => decode_region(&bytes).unwrap_or_else(|e| {
            log::error!("Weld: couldn't read {} ({e}); its mod data starts empty and the file is kept as .bad", path.display());
            let _ = std::fs::rename(&path, path.with_extension("weld.bad"));
            BTreeMap::new()
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
        Err(e) => {
            log::error!("Weld: couldn't read {} ({e}); its mod data starts empty", path.display());
            BTreeMap::new()
        }
    }
}

/// A chunk starts loading: its region's entries are read (once per region) and the chunk counts as in use until
/// it's finalized.
pub(crate) async fn chunk_started(world: &Arc<SteelWorld>, cx: i32, cz: i32) {
    if !USES_REGIONS.load(Ordering::Relaxed) {
        return;
    }
    let name = world.key.to_string();
    let at = region_at(&name, cx, cz);
    loop {
        {
            let mut regions = lock(&REGIONS);
            if let Some(region) = regions.get_or_insert_with(HashMap::new).get_mut(&at) {
                region.in_use.insert((cx, cz));
                return;
            }
        }
        // Not in memory: read it (written before it was dropped, so the file is current), then use it unless
        // another chunk of the region got there first.
        let chunks = match region_dir(world) {
            Some(dir) => read_region(dir, at.1, at.2).await,
            None => BTreeMap::new(),
        };
        lock(&REGIONS).get_or_insert_with(HashMap::new).entry(at.clone()).or_insert_with(|| Region { chunks, ..Region::default() });
    }
}

/// A chunk is gone (`on_entity_chunk_unload_finalized`): it no longer counts as in use.
pub(crate) fn chunk_finalized(world: &str, cx: i32, cz: i32) {
    if let Some(region) = lock(&REGIONS).as_mut().and_then(|r| r.get_mut(&region_at(world, cx, cz))) {
        region.in_use.remove(&(cx, cz));
    }
}

/// All that's kept for the block at a place, by full key.
pub(crate) fn of_block(world: &SteelWorld, pos: steel_utils::BlockPos) -> Entries {
    let (x, y, z) = (pos.x(), pos.y(), pos.z());
    region_read(&world.key.to_string(), x >> 4, z >> 4, |c| Some(c.blocks.get(&(x, y, z))?.1.clone())).unwrap_or_default()
}

/// A block is about to change: entries of the block there go if it becomes another block.
pub(crate) fn block_changing(world: &SteelWorld, pos: steel_utils::BlockPos, new_block: &str) {
    if !ANY_BLOCKS.load(Ordering::Relaxed) {
        return;
    }
    let (x, y, z) = (pos.x(), pos.y(), pos.z());
    let name = world.key.to_string();
    let mut regions = lock(&REGIONS);
    let Some(region) = regions.as_mut().and_then(|r| r.get_mut(&region_at(&name, x >> 4, z >> 4))) else { return };
    let Some(chunk) = region.chunks.get_mut(&(x >> 4, z >> 4)) else { return };
    if chunk.blocks.get(&(x, y, z)).is_some_and(|(b, _)| b != new_block) {
        chunk.blocks.remove(&(x, y, z));
        if chunk.is_empty() {
            region.chunks.remove(&(x >> 4, z >> 4));
        }
        region.dirty = true;
        region.changes += 1;
    }
}

/// Writes every changed region of the worlds (temp, sync, rename) and drops the ones no chunk uses any more.
/// RAM-only worlds keep theirs.
pub(crate) async fn save_regions(worlds: &[Arc<SteelWorld>]) {
    for world in worlds {
        let Some(dir) = region_dir(world) else { continue };
        let name = world.key.to_string();
        let todo: Vec<(RegionAt, u64, Option<Vec<u8>>, bool)> = {
            let regions = lock(&REGIONS);
            let Some(regions) = regions.as_ref() else { return };
            regions
                .iter()
                .filter(|(at, r)| at.0 == name && (r.dirty || r.in_use.is_empty()))
                .map(|(at, r)| {
                    let bytes = if r.dirty && !r.chunks.is_empty() { encode_region(&r.chunks).ok() } else { None };
                    (at.clone(), r.changes, bytes, r.dirty)
                })
                .collect()
        };
        for (at, changes, bytes, dirty) in todo {
            let path = region_file(&dir, at.1, at.2);
            let written = if dirty {
                let r = tokio::task::spawn_blocking(move || {
                    let _one = lock(&REGION_FILES);
                    match bytes {
                        Some(b) => write_atomic(&path, &b),
                        None => match std::fs::remove_file(&path) {
                            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
                            _ => Ok(()),
                        },
                    }
                })
                .await
                .map_err(io::Error::other)
                .and_then(|r| r);
                if let Err(e) = &r {
                    log::error!("Weld: couldn't save the mod data of region {} {} in world {name}: {e}", at.1, at.2);
                }
                r.is_ok()
            } else {
                true
            };
            let mut regions = lock(&REGIONS);
            let Some(map) = regions.as_mut() else { continue };
            if let Some(r) = map.get_mut(&at)
                && r.changes == changes
                && written
            {
                r.dirty = false;
                if r.in_use.is_empty() {
                    map.remove(&at);
                }
            }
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
pub(crate) use handle;

handle!(PlayerData, "A value kept per player (`Registrar::player_data`), by the player's id.");
handle!(WorldData, "A value kept per world (`Registrar::world_data`).");
handle!(ServerData, "A value kept for the whole server (per domain: `Registrar::server_data`).");
handle!(ChunkData, "A value kept per chunk (`Registrar::chunk_data`), by any position in it.");
handle!(BlockData, "A value kept per block (`Registrar::block_data`): it goes when the block there changes.");
handle!(EntityData, "A value kept with a creature or any other entity (`Registrar::entity_data`): it goes when the entity does; a player's stays, per domain.");

fn chunk_slot(world: &SteelWorld, pos: super::hooks::Pos) -> Slot {
    Slot::Chunk(world.key.to_string(), pos.x >> 4, pos.z >> 4)
}

fn block_slot(world: &SteelWorld, pos: super::hooks::Pos) -> Slot {
    Slot::Block(world.key.to_string(), pos.x, pos.y, pos.z)
}

/// The same four methods for a value at a position: `$slot` names the place.
macro_rules! at_pos {
    ($name:ident, $slot:ident, $what:literal) => {
        impl<T: Serialize + DeserializeOwned> $name<T> {
            #[doc = concat!("The ", $what, "'s value; `None` when unset or its chunk isn't loaded.")]
            #[must_use]
            pub fn get(&self, world: &World<'_>, pos: super::hooks::Pos) -> Option<T> {
                decode(self.key, &read_in(world.world, &$slot(world.world, pos), self.key)?)
            }
            #[doc = concat!("Sets the ", $what, "'s value (skipped, with a warning, where the chunk isn't loaded).")]
            pub fn set(&self, world: &World<'_>, pos: super::hooks::Pos, value: T) {
                if let Some(bytes) = encode(self.key, &value) {
                    write(world.world, $slot(world.world, pos), self.key, Some(bytes));
                }
            }
            #[doc = concat!("Removes the ", $what, "'s value.")]
            pub fn remove(&self, world: &World<'_>, pos: super::hooks::Pos) {
                write(world.world, $slot(world.world, pos), self.key, None);
            }
            #[doc = concat!("Reads, changes and keeps the ", $what, "'s value.")]
            pub fn update<R>(&self, world: &World<'_>, pos: super::hooks::Pos, f: impl FnOnce(&mut Option<T>) -> R) -> R {
                update(world.world, $slot(world.world, pos), self.key, f)
            }
        }
    };
}

at_pos!(ChunkData, chunk_slot, "chunk");
at_pos!(BlockData, block_slot, "block");

/// An entity's slot and its world: a player's is their own, beside their `player_data`.
fn entity_slot(entity: &dyn crate::entity::Entity) -> Option<(Slot, Arc<SteelWorld>)> {
    let world = entity.level()?;
    let slot = if entity.as_player().is_some() { Slot::Player(world.domain().to_owned(), entity.uuid()) } else { Slot::Entity(entity.uuid()) };
    Some((slot, world))
}

/// Its bytes: the entity at hand is asked itself, as one that just died isn't found by its id.
fn entity_read(entity: &dyn crate::entity::Entity, key: &str) -> Option<Vec<u8>> {
    match entity_slot(entity)?.0 {
        slot @ Slot::Entity(_) => writes::pending_data(&slot, key).unwrap_or_else(|| super::values::of_entity(entity, key)),
        slot => read(&slot, key),
    }
}

impl<T: Serialize + DeserializeOwned> EntityData<T> {
    /// The entity's value; `None` when unset.
    #[must_use]
    pub fn get(&self, entity: &super::events_ii::EntityView<'_>) -> Option<T> {
        decode(self.key, &entity_read(entity.entity(), self.key)?)
    }
    fn put(&self, entity: &super::events_ii::EntityView<'_>, value: Option<Vec<u8>>) {
        if let Some((slot, world)) = entity_slot(entity.entity()) {
            write(&world, slot, self.key, value);
        }
    }
    /// Sets the entity's value.
    pub fn set(&self, entity: &super::events_ii::EntityView<'_>, value: T) {
        if let Some(bytes) = encode(self.key, &value) {
            self.put(entity, Some(bytes));
        }
    }
    /// Removes the entity's value.
    pub fn remove(&self, entity: &super::events_ii::EntityView<'_>) {
        self.put(entity, None);
    }
    /// Reads, changes and keeps the entity's value (`None` when unset; leave it `None` to remove it).
    pub fn update<R>(&self, entity: &super::events_ii::EntityView<'_>, f: impl FnOnce(&mut Option<T>) -> R) -> R {
        let (out, change) = changed(self.key, entity_read(entity.entity(), self.key), f);
        if let Some(value) = change {
            self.put(entity, value);
        }
        out
    }
}

/// A package's value of an entity.
pub(crate) fn wasm_entity(owner: &str, id: &str, key: &str) -> Option<Vec<u8>> {
    entity_read(super::entities::find(id)?.as_ref(), &declared(owner, key, Scope::Entity)?)
}

/// Sets (`Some`) or removes (`None`) it.
pub(crate) fn wasm_set_entity(owner: &str, id: &str, key: &str, value: Option<Vec<u8>>) {
    if let Some(full) = declared(owner, key, Scope::Entity)
        && let Some(entity) = super::entities::find(id)
        && let Some((slot, world)) = entity_slot(entity.as_ref())
    {
        write(&world, slot, intern(full), value);
    }
}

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
    let (out, change) = changed(key, read_in(world, &slot, key), f);
    if let Some(value) = change {
        write(world, slot, key, value);
    }
    out
}

/// `f` on the decoded value, then the change to keep: `Some(Some)` to set, `Some(None)` to remove, `None` to leave it.
pub(crate) fn changed<T: Serialize + DeserializeOwned, R>(key: &str, old: Option<Vec<u8>>, f: impl FnOnce(&mut Option<T>) -> R) -> (R, Option<Option<Vec<u8>>>) {
    let mut value = old.as_deref().and_then(|b| decode(key, b));
    let undecodable = old.is_some() && value.is_none();
    let out = f(&mut value);
    let change = match value {
        Some(v) => encode(key, &v).map(Some),
        // An undecodable value left unset by `f` is kept (it's only replaced by a real `set`).
        None if !undecodable && old.is_some() => Some(None),
        None => None,
    };
    (out, change)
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

/// A chunk's or block's bytes for a WebAssembly mod.
pub(crate) fn wasm_at(owner: &str, world: &Arc<SteelWorld>, pos: super::hooks::Pos, key: &str, scope: Scope) -> Option<Vec<u8>> {
    let full = declared(owner, key, scope)?;
    let slot = if scope == Scope::Block { block_slot(world, pos) } else { chunk_slot(world, pos) };
    read_in(world, &slot, &full)
}

/// Sets a chunk's or block's bytes for a WebAssembly mod.
pub(crate) fn wasm_set_at(owner: &str, world: &Arc<SteelWorld>, pos: super::hooks::Pos, key: &str, scope: Scope, value: Option<Vec<u8>>) {
    if let Some(full) = declared(owner, key, scope) {
        let slot = if scope == Scope::Block { block_slot(world, pos) } else { chunk_slot(world, pos) };
        write(world, slot, intern(full), value);
    }
}

/// Sets a world's or the server's bytes for a WebAssembly mod.
pub(crate) fn wasm_set_place(owner: &str, world: &Arc<SteelWorld>, key: &str, scope: Scope, value: Option<Vec<u8>>) {
    if let Some(full) = declared(owner, key, scope) {
        let slot = if scope == Scope::Server { server_slot(world) } else { world_slot(world) };
        write(world, slot, intern(full), value);
    }
}

/// The declared key's `'static` copy (declared keys are leaked once, at `declare`).
pub(crate) fn intern(full: String) -> &'static str {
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

/// Reads a player's side file into the map, replacing what's there (a stale entry from a failed join). A file that can't be read is an error,
/// which refuses the join, and stays where it is: taken for empty, the next save would delete all of it (bug K12). Only a missing one is empty.
pub(crate) async fn load_player(players_dir: &Path, domain: &str, id: Uuid) -> io::Result<()> {
    let path = player_file(players_dir, id);
    let read = match tokio::fs::read(&path).await {
        Ok(bytes) => decode_file(&bytes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Entries::new()),
        Err(e) => Err(e),
    };
    let read = read.and_then(|mut entries| {
        let worn = entries.remove(worn::KEY);
        worn::loaded(players_dir, domain, id, worn.as_deref())?;
        Ok(entries)
    });
    match read {
        Ok(entries) => {
            lock(&PLAYERS).get_or_insert_with(HashMap::new).insert((domain.to_owned(), id), OfPlayer { entries, filed: true });
            Ok(())
        }
        Err(e) => {
            log::error!(
                "Weld: couldn't read {} ({e}). It has what mods keep for this player and what they wear, so they can't join until it's readable, or moved \
                 away (then all of that is gone)",
                path.display()
            );
            Err(e)
        }
    }
}

/// Writes a player's side file from the map (atomically: a temporary file, then a rename), beside SteelMC's, which gets `next`. An empty entry
/// removes the file; a player Weld never loaded is left alone.
pub(crate) async fn save_player_with(players_dir: &Path, domain: &str, id: Uuid, next: &[u8]) -> io::Result<()> {
    let Some(mut entries) = lock(&PLAYERS).as_ref().and_then(|p| p.get(&(domain.to_owned(), id)).map(|p| p.entries.clone())) else {
        return Ok(());
    };
    let path = player_file(players_dir, id);
    let _one = PLAYER_FILES.lock().await;
    let worn = worn::saving(players_dir, domain, id, next)?;
    if !worn.is_empty() {
        entries.insert(worn::KEY.to_owned(), worn::encode(&worn)?);
    }
    if entries.is_empty() {
        match tokio::fs::remove_file(&path).await {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    } else {
        let bytes = encode_file(&entries)?;
        tokio::task::spawn_blocking(move || write_atomic(&path, &bytes)).await.map_err(io::Error::other)??;
    }
    worn::saved(domain, id, worn);
    if let Some(p) = lock(&PLAYERS).as_mut().and_then(|p| p.get_mut(&(domain.to_owned(), id))) {
        p.filed = true;
    }
    Ok(())
}

#[cfg(test)]
pub(crate) async fn save_player(players_dir: &Path, domain: &str, id: Uuid) -> io::Result<()> {
    save_player_with(players_dir, domain, id, b"SteelMC's").await
}

/// Forgets a player who has left (every domain's entry that's in a file: they're saved by then).
pub(crate) fn forget_player(id: Uuid) {
    // One without an entry at all is kept in memory too: a file that's read, or found missing, makes one.
    let mut filed = HashSet::new();
    if let Some(p) = lock(&PLAYERS).as_mut() {
        filed.extend(p.iter().filter(|((_, pid), of)| *pid == id && of.filed).map(|((domain, _), _)| domain.clone()));
        p.retain(|(_, pid), of| *pid != id || !of.filed);
    }
    worn::forget(id, |domain| filed.contains(domain));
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
/// player's side file too (`dir` is the domain's player folder). If it can't, the load fails as with SteelMC's own.
pub async fn player_loading<S, D>(_storage: &S, domain: &&str, uuid: &Uuid, dir: &&PathBuf, _id: &Uuid) -> Option<io::Result<Option<D>>> {
    load_player(dir, domain, *uuid).await.err().map(Err)
}

/// `async`, before the `write_atomic_player_data` call in `FilePlayerDataStorage::save_domain_player_data`:
/// writes the player's side file first. If that fails SteelMC's isn't written either: an item may have gone from one to the other.
pub async fn player_saving<S, D>(_storage: &S, domain: &&str, uuid: &Uuid, _data: &&D, dir: &&PathBuf, _id: &Uuid, bytes: &&Vec<u8>) -> Option<io::Result<()>> {
    let done = save_player_with(dir, domain, *uuid, bytes).await;
    done.err().map(|e| Err(io::Error::new(e.kind(), format!("Weld couldn't save what mods keep for the player, so neither is written: {e}"))))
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
    save_regions(&server.worlds.values().cloned().collect::<Vec<_>>()).await;
    None
}

/// `async` head of `ChunkHolder::apply_empty_step`, which every chunk goes through (generated or loaded): reads
/// its region's entries and counts it as in use.
pub async fn chunk_loading<S, C, H, P, R>(
    holder: &mut Arc<crate::chunk::chunk_holder::ChunkHolder>,
    _step: &mut S,
    context: &mut Arc<crate::worldgen::generator::context::WorldGenContext>,
    _cache: &mut C,
    _storage: &mut H,
    _pool: &mut P,
) -> Option<R> {
    let pos = holder.get_pos();
    chunk_started(&context.world(), pos.0.x, pos.0.y).await;
    None
}

/// Head of `World::on_entity_chunk_unload_finalized`: the chunk is gone.
pub fn chunk_unloaded(world: &SteelWorld, pos: &mut steel_utils::ChunkPos) -> Option<()> {
    if USES_REGIONS.load(Ordering::Relaxed) {
        chunk_finalized(&world.key.to_string(), pos.0.x, pos.0.y);
    }
    None
}

// ---- Offline: what the files hold, and deleting a mod's data (9c-3) ----
//
// For the start check (before any world loads, under the save's lock) and the world tools: nothing is in memory
// yet, so the files are the whole truth.

/// What a Weld data file holds, by where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FileOf {
    Player,
    World,
    Server,
    Region,
    /// SteelMC's own file of a player's advancements, a mod's among them.
    Advancements,
}

/// Every player's advancements, in each domain.
fn advancement_files(root: &Path) -> Vec<PathBuf> {
    let folders = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().filter_map(Result::ok).map(|e| e.path()).collect::<Vec<_>>();
    let mut found: Vec<PathBuf> = folders(root).iter().flat_map(|domain| folders(&domain.join("players").join("advancements"))).collect();
    found.retain(|f| f.extension().is_some_and(|e| e == "json"));
    found.sort();
    found
}

/// Every Weld data file of a save: each domain's player side files, and in each world folder (a region folder's
/// parent) `data/weld.bin`, `data/weld_server.bin` and `weld/r.*.weld`.
pub(crate) fn data_files(root: &Path, worlds: &[PathBuf]) -> Vec<(PathBuf, FileOf)> {
    fn weld_files(dir: &Path) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "weld"))
            .collect();
        found.sort();
        found
    }
    let mut out = Vec::new();
    let mut domains: Vec<PathBuf> =
        std::fs::read_dir(root).into_iter().flatten().filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    domains.sort();
    for domain in domains {
        out.extend(weld_files(&domain.join("players").join("data")).into_iter().map(|f| (f, FileOf::Player)));
    }
    let mut seen = HashSet::new();
    for world in worlds {
        if !seen.insert(std::path::absolute(world).unwrap_or_else(|_| world.clone())) {
            continue;
        }
        for (name, kind) in [(WORLD_FILE, FileOf::World), (SERVER_FILE, FileOf::Server)] {
            let file = world.join("data").join(format!("{name}.bin"));
            if file.is_file() {
                out.push((file, kind));
            }
        }
        out.extend(weld_files(&world.join("weld")).into_iter().map(|f| (f, FileOf::Region)));
    }
    out
}

/// The mod a full key belongs to (`<mod>:<key>`).
fn owner_of(key: &str) -> &str {
    key.split_once(':').map_or(key, |(owner, _)| owner)
}

/// Each entry of a file: its key, its scope and its size.
fn file_entries(bytes: &[u8], kind: FileOf) -> io::Result<Vec<(String, Scope, usize)>> {
    let scope = match kind {
        // Not Weld's data: only `forget` goes through these.
        FileOf::Advancements => return Ok(Vec::new()),
        FileOf::Player => Scope::Player,
        FileOf::World => Scope::World,
        FileOf::Server => Scope::Server,
        FileOf::Region => {
            let mut out = Vec::new();
            for chunk in decode_region(bytes)?.into_values() {
                out.extend(chunk.entries.into_iter().map(|(k, v)| (k, Scope::Chunk, v.len())));
                for (_, entries) in chunk.blocks.into_values() {
                    out.extend(entries.into_iter().map(|(k, v)| (k, Scope::Block, v.len())));
                }
            }
            return Ok(out);
        }
    };
    Ok(decode_file(bytes)?.into_iter().map(|(k, v)| (k, scope, v.len())).collect())
}

/// A file's bytes without the entries of `mods`: `None` when nothing goes, `Some(None)` when nothing is left.
fn file_without(bytes: &[u8], kind: FileOf, mods: &std::collections::BTreeSet<String>) -> io::Result<Option<(usize, Option<Vec<u8>>)>> {
    let mut gone = 0;
    if kind == FileOf::Advancements {
        let mut all: serde_json::Map<String, serde_json::Value> = serde_json::from_slice(bytes)?;
        if let Some(entries) = all.get_mut("entries").and_then(serde_json::Value::as_object_mut) {
            let before = entries.len();
            entries.retain(|k, _| !mods.contains(owner_of(k)));
            gone = before - entries.len();
        }
        return Ok(if gone == 0 { None } else { Some((gone, Some(serde_json::to_vec_pretty(&all)?))) });
    }
    let mut keep = |entries: &mut Entries| {
        let before = entries.len();
        entries.retain(|k, _| !mods.contains(owner_of(k)));
        gone += before - entries.len();
        gone += super::attributes::forget_changes(entries, mods);
    };
    if kind == FileOf::Region {
        let mut chunks = decode_region(bytes)?;
        for chunk in chunks.values_mut() {
            keep(&mut chunk.entries);
            for (_, entries) in chunk.blocks.values_mut() {
                keep(entries);
            }
            chunk.blocks.retain(|_, (_, e)| !e.is_empty());
        }
        chunks.retain(|_, c| !c.is_empty());
        if gone == 0 {
            return Ok(None);
        }
        return Ok(Some((gone, (!chunks.is_empty()).then(|| encode_region(&chunks)).transpose()?)));
    }
    let mut entries = decode_file(bytes)?;
    keep(&mut entries);
    if gone == 0 {
        return Ok(None);
    }
    Ok(Some((gone, (!entries.is_empty()).then(|| encode_file(&entries)).transpose()?)))
}

/// One key's use across a save.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct KeyUse {
    /// Its values' bytes.
    pub bytes: usize,
    /// How many places (players, worlds, chunks, blocks) hold a value.
    pub places: usize,
}

/// What a save's Weld data files hold, per key and scope, and the files that couldn't be read.
#[derive(Debug, Default)]
pub(crate) struct Usage {
    pub keys: BTreeMap<(String, Scope), KeyUse>,
    pub unreadable: Vec<(PathBuf, String)>,
}

/// Reads every Weld data file of a save (see [`data_files`]).
pub(crate) fn usage(root: &Path, worlds: &[PathBuf]) -> Usage {
    let mut out = Usage::default();
    for (file, kind) in data_files(root, worlds) {
        match std::fs::read(&file).and_then(|b| file_entries(&b, kind)) {
            Ok(entries) => {
                for (key, scope, bytes) in entries {
                    let used = out.keys.entry((key, scope)).or_default();
                    used.bytes += bytes;
                    used.places += 1;
                }
            }
            Err(e) => out.unreadable.push((file, e.to_string())),
        }
    }
    out
}

/// Whether an installed mod declared this key for this scope (registration has run).
pub(crate) fn is_declared(key: &str, scope: Scope) -> bool {
    lock(&DECLARED).contains_key(&(key.to_owned(), scope))
}

/// What [`forget`] did.
#[derive(Debug, Default)]
pub(crate) struct Forgot {
    /// Files changed (rewritten, or deleted once empty).
    pub files: usize,
    /// Entries deleted.
    pub entries: usize,
    /// Where the originals were copied first; `None` when nothing changed.
    pub backup: Option<PathBuf>,
    /// Files that couldn't be read, left as they are.
    pub unreadable: Vec<(PathBuf, String)>,
}

/// Deletes every entry of these mods from a save's Weld data files. The files that change are copied to a new
/// `backups/weld-forgot-<time>` folder first, then each is replaced through a temporary file (or deleted once
/// empty). Interrupted, it's simply run again: what's left is found and deleted.
pub(crate) fn forget(root: &Path, worlds: &[PathBuf], mods: &std::collections::BTreeSet<String>) -> Result<Forgot, String> {
    let mut out = Forgot::default();
    let mut changes = Vec::new();
    let advancements = advancement_files(root).into_iter().map(|f| (f, FileOf::Advancements));
    for (file, kind) in data_files(root, worlds).into_iter().chain(advancements) {
        match std::fs::read(&file).and_then(|b| file_without(&b, kind, mods)) {
            Ok(Some((gone, bytes))) => {
                out.entries += gone;
                changes.push((file, bytes));
            }
            Ok(None) => {}
            Err(e) => out.unreadable.push((file, e.to_string())),
        }
    }
    if changes.is_empty() {
        return Ok(out);
    }
    let backup = super::swap::fresh_backup(root, "weld-forgot");
    for (file, _) in &changes {
        let to = backup.join(super::swap::backup_name(root, file));
        let copied = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::copy(file, &to));
        copied.map_err(|e| format!("Weld: couldn't back up {} ({e}); no saved data was deleted", file.display()))?;
    }
    for (file, bytes) in &changes {
        let done = match bytes {
            Some(bytes) => write_atomic(file, bytes),
            None => std::fs::remove_file(file),
        };
        done.map_err(|e| {
            format!("Weld: couldn't change {} ({e}); run it again to finish (backup: {})", file.display(), backup.display())
        })?;
    }
    out.files = changes.len();
    out.backup = Some(backup);
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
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

    /// Weld data files of every kind under a save root's `minecraft` domain and `overworld` world, each holding
    /// an entry of `example_gems` and one of `other`.
    pub(crate) fn write_data(root: &std::path::Path) {
        let both = |what: &str| -> super::Entries {
            [(format!("example_gems:{what}"), vec![1, 2, 3]), (format!("other:{what}"), vec![4])].into_iter().collect()
        };
        let world = root.join("minecraft/worlds/overworld");
        let player = root.join("minecraft/players/data").join(format!("{}.weld", Uuid::nil()));
        for (file, what) in [(player, "mined"), (world.join("data/weld.bin"), "joins"), (world.join("data/weld_server.bin"), "total")] {
            super::write_atomic(&file, &encode_file(&both(what)).unwrap()).unwrap();
        }
        let mut chunks = std::collections::BTreeMap::new();
        // a chunk with only Example Gems' data (left empty by a forget), and one with both
        let only: super::Entries = [("example_gems:claim".to_owned(), vec![9])].into_iter().collect();
        chunks.insert((0, 0), super::ChunkEntry { entries: only.clone(), blocks: [((1, 2, 3), ("example_gems:ruby_polisher".to_owned(), only))].into() });
        chunks.insert((1, 0), super::ChunkEntry { entries: both("claim"), blocks: std::collections::BTreeMap::new() });
        super::write_atomic(&world.join("weld/r.0.0.weld"), &super::encode_region(&chunks).unwrap()).unwrap();
        // a region with only Example Gems' data: deleted by a forget
        let mut gems = std::collections::BTreeMap::new();
        gems.insert((40, 0), super::ChunkEntry { entries: [("example_gems:claim".to_owned(), vec![9])].into(), ..Default::default() });
        super::write_atomic(&world.join("weld/r.1.0.weld"), &super::encode_region(&gems).unwrap()).unwrap();
    }

    /// The world folders [`write_data`] uses.
    pub(crate) fn data_worlds(root: &std::path::Path) -> Vec<PathBuf> {
        vec![root.join("minecraft/worlds/overworld")]
    }

    /// Every (key, scope) in a save's Weld data files.
    pub(crate) fn keys_in(root: &std::path::Path) -> Vec<(String, super::Scope)> {
        let used = super::usage(root, &data_worlds(root));
        assert!(used.unreadable.is_empty(), "{:?}", used.unreadable);
        used.keys.into_keys().collect()
    }

    #[test]
    fn the_files_are_listed_and_counted_per_key_and_scope() {
        use super::Scope;
        let root = dir("usage");
        write_data(&root);
        let used = super::usage(&root, &data_worlds(&root));
        let get = |k: &str, s| used.keys.get(&(k.to_owned(), s)).copied().unwrap_or_default();
        assert_eq!(get("example_gems:mined", Scope::Player), super::KeyUse { bytes: 3, places: 1 });
        assert_eq!(get("other:joins", Scope::World), super::KeyUse { bytes: 1, places: 1 });
        assert_eq!(get("example_gems:total", Scope::Server), super::KeyUse { bytes: 3, places: 1 });
        assert_eq!(get("example_gems:claim", Scope::Chunk), super::KeyUse { bytes: 3 + 1 + 1, places: 3 });
        assert_eq!(get("example_gems:claim", Scope::Block), super::KeyUse { bytes: 1, places: 1 });
        // temporary and set-aside files aren't data
        std::fs::write(root.join("minecraft/players/data/x.weld.tmp"), b"junk").unwrap();
        std::fs::write(root.join("minecraft/players/data/y.weld.bad"), b"junk").unwrap();
        assert!(super::usage(&root, &data_worlds(&root)).unreadable.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn forget_deletes_one_mods_entries_everywhere_after_a_backup() {
        let root = dir("forget").join("saves");
        write_data(&root);
        let player = root.join("minecraft/players/data").join(format!("{}.weld", Uuid::nil()));
        let original = std::fs::read(&player).unwrap();
        let forgot = super::forget(&root, &data_worlds(&root), &["example_gems".to_owned()].into()).unwrap();
        assert_eq!((forgot.files, forgot.entries), (5, 7), "{forgot:?}");
        assert!(keys_in(&root).iter().all(|(k, _)| k.starts_with("other:")), "{:?}", keys_in(&root));
        assert_eq!(keys_in(&root).len(), 4, "the other mod's entries are all kept");
        assert!(!root.join("minecraft/worlds/overworld/weld/r.1.0.weld").exists(), "an emptied region file goes");
        let backup = forgot.backup.unwrap();
        assert!(backup.starts_with(root.parent().unwrap().join("backups")), "{}", backup.display());
        assert_eq!(std::fs::read(backup.join("minecraft/players/data").join(format!("{}.weld", Uuid::nil()))).unwrap(), original);
        assert!(backup.join("minecraft/worlds/overworld/weld/r.1.0.weld").exists());
        // run again: nothing left, no new backup
        let again = super::forget(&root, &data_worlds(&root), &["example_gems".to_owned()].into()).unwrap();
        assert_eq!((again.files, again.entries, again.backup.is_none()), (0, 0, true));
        // an unreadable file is left as it is and reported
        std::fs::write(root.join("minecraft/players/data/bad.weld"), b"not weld").unwrap();
        let other = super::forget(&root, &data_worlds(&root), &["other".to_owned()].into()).unwrap();
        assert_eq!(other.unreadable.len(), 1);
        assert_eq!(std::fs::read(root.join("minecraft/players/data/bad.weld")).unwrap(), b"not weld");
        let _ = std::fs::remove_dir_all(root.parent().unwrap());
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
        block_on(load_player(&players, &domain, id)).unwrap();
        assert_eq!(rubies.get(&id.to_string()), Some(5));
    }

    #[test]
    fn each_domain_keeps_its_own_entry_and_a_load_replaces_a_stale_one() {
        let id = Uuid::new_v4();
        let (a, b) = (dir("domain-a"), dir("domain-b"));
        super::apply(None, Slot::Player("a".into(), id), "t:n", Some(b"1".to_vec()));
        super::apply(None, Slot::Player("b".into(), id), "t:n", Some(b"2".to_vec()));
        block_on(save_player(&a, "a", id)).unwrap();
        block_on(save_player(&b, "b", id)).unwrap();
        // A failed join left a stale entry: the next load reads the file instead.
        super::apply(None, Slot::Player("a".into(), id), "t:n", Some(b"9".to_vec()));
        block_on(load_player(&a, "a", id)).unwrap();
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
        block_on(load_player(&players, "d", id)).unwrap(); // no file: an empty entry
        block_on(save_player(&players, "d", id)).unwrap();
        assert!(!players.join(format!("data/{id}.weld")).exists());
        super::apply(None, Slot::Player("d".into(), id), "t:n", Some(b"1".to_vec()));
        block_on(save_player(&players, "d", id)).unwrap();
        assert!(players.join(format!("data/{id}.weld")).exists());
        super::apply(None, Slot::Player("d".into(), id), "t:n", None);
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
        block_on(load_player(&players, "d", id)).unwrap();
        super::apply(None, Slot::Player("d".into(), id), "here:n", Some(b"4".to_vec()));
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
        super::apply(None, slot.clone(), "t:typed", Some(br#""a string""#.to_vec()));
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

    pub(crate) fn in_use(world: &Arc<crate::world::World>) {
        crate::test_support::insert_ready_full_chunk(world, steel_utils::ChunkPos::new(0, 0));
        started(world);
    }

    /// The chunk at 0, 0 has its data, as after its load.
    pub(crate) fn started(world: &Arc<crate::world::World>) {
        super::USES_REGIONS.store(true, std::sync::atomic::Ordering::Relaxed);
        block_on(super::chunk_started(world, 0, 0));
    }

    #[test]
    fn a_block_value_goes_with_its_block() {
        use steel_registry::vanilla_blocks::{AIR, STONE};
        use steel_utils::types::UpdateFlags;
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("weld_saved_block");
        in_use(&fixture.world);
        let world = &fixture.world;
        let view = World { world, owner: "t", block: None };
        let at = super::super::hooks::Pos { x: 3, y: 64, z: 3 };
        world.set_block(steel_utils::BlockPos::new(3, 64, 3), STONE.default_state(), UpdateFlags::UPDATE_ALL);
        let progress: super::BlockData<u16> = super::BlockData::new("t:progress");
        progress.set(&view, at, 40);
        assert_eq!(progress.get(&view, at), Some(40));
        world.set_block(steel_utils::BlockPos::new(3, 64, 3), AIR.default_state(), UpdateFlags::UPDATE_ALL);
        world.set_block(steel_utils::BlockPos::new(3, 64, 3), STONE.default_state(), UpdateFlags::UPDATE_ALL);
        assert_eq!(progress.get(&view, at), None, "broken and placed again: a new block");
        // A chunk value stays, as does a block value set where nothing changes.
        let claim: super::ChunkData<String> = super::ChunkData::new("t:claim");
        claim.set(&view, at, "mine".into());
        assert_eq!(claim.get(&view, super::super::hooks::Pos { x: 15, y: 0, z: 0 }).as_deref(), Some("mine"));
    }

    #[test]
    fn placing_and_setting_in_one_call_keeps_the_value() {
        use steel_registry::vanilla_blocks::GLOWSTONE;
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("weld_saved_place_set");
        in_use(&fixture.world);
        let world = &fixture.world;
        let view = World { world, owner: "t", block: None };
        let at = super::super::hooks::Pos { x: 1, y: 70, z: 1 };
        let progress: super::BlockData<u16> = super::BlockData::new("t:placed_progress");
        super::super::writes::open(super::super::writes::MAX_WRITES);
        super::super::writes::queue(world, super::super::writes::Change::Block { pos: at.into(), state: GLOWSTONE.default_state() });
        progress.set(&view, at, 1);
        super::super::writes::close().unwrap().apply(ModRef::of("t"));
        assert_eq!(progress.get(&view, at), Some(1));
    }

    #[test]
    fn a_chunk_counts_once_however_often_it_loads_and_others_are_refused() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("weld_saved_count");
        in_use(&fixture.world);
        let name = fixture.world.key.to_string();
        block_on(super::chunk_started(&fixture.world, 0, 0)); // a level change or a revival
        assert!(super::chunk_in_use(&name, 0, 0));
        super::chunk_finalized(&name, 0, 0);
        assert!(!super::chunk_in_use(&name, 0, 0), "one finalize ends it");
        let view = World { world: &fixture.world, owner: "t", block: None };
        let claim: super::ChunkData<u8> = super::ChunkData::new("t:far");
        claim.set(&view, super::super::hooks::Pos { x: 0, y: 0, z: 0 }, 1);
        assert_eq!(claim.get(&view, super::super::hooks::Pos { x: 0, y: 0, z: 0 }), None, "not loaded: skipped");
    }

    #[test]
    fn region_files_read_back_and_a_ram_world_keeps_its_regions() {
        crate::bootstrap::init_globals();
        let mut chunks = std::collections::BTreeMap::new();
        let mut chunk = super::ChunkEntry::default();
        chunk.entries.insert("t:claim".into(), b"\"mine\"".to_vec());
        chunk.blocks.insert((1, 2, 3), ("minecraft:stone".into(), [("t:p".to_owned(), b"7".to_vec())].into_iter().collect()));
        chunks.insert((0, 0), chunk);
        let d = dir("region");
        std::fs::write(super::region_file(&d, 0, 0), super::encode_region(&chunks).unwrap()).unwrap();
        let back = block_on(super::read_region(d, 0, 0));
        assert_eq!(back[&(0, 0)].entries["t:claim"], b"\"mine\"");
        assert_eq!(back[&(0, 0)].blocks[&(1, 2, 3)].0, "minecraft:stone");
        // A RAM-only world: nothing written, nothing dropped, even with no chunk in use.
        let fixture = fresh_test_world("weld_saved_ram_region");
        in_use(&fixture.world);
        let view = World { world: &fixture.world, owner: "t", block: None };
        let claim: super::ChunkData<u8> = super::ChunkData::new("t:ram_claim");
        claim.set(&view, super::super::hooks::Pos { x: 0, y: 0, z: 0 }, 9);
        super::chunk_finalized(&fixture.world.key.to_string(), 0, 0);
        block_on(super::save_regions(&[Arc::clone(&fixture.world)]));
        block_on(super::chunk_started(&fixture.world, 0, 0));
        assert_eq!(claim.get(&view, super::super::hooks::Pos { x: 0, y: 0, z: 0 }), Some(9));
    }
}
