//! Extra slots players wear things in (step9k.md §3 to §5): which there are, what goes in them, and keeping it.
//!
//! - **One store** per (domain, player), whatever `Player` object the game has for them: dying, respawning and changing dimension move
//!   nothing (bug K1). It's made when their file is read, and forgotten once they've left and it's written.
//! - **Written** as `weld:worn` in the player's Weld file, just before SteelMC writes its own. A crash between the two must not double or lose
//!   an item that went from one to the other, so the last version stays beside the new one, each with a hash of SteelMC's file it belongs to
//!   (bug K14).
//! - **Leftovers**: an item without its place (a slot some mod dropped, fewer of them, 0 in the settings) is given back at the player's first
//!   tick, and one this server doesn't know waits, as it was saved (bugs K6, K7).

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use steel_registry::enchantment_effect::EnchantmentEffectComponent;
use steel_registry::item_stack::ItemStack;
use steel_registry::items::ItemRef;
use steel_registry::vanilla_game_rules::KEEP_INVENTORY;
use steel_registry::{REGISTRY, RegistryEntry as _, TaggedRegistryExt as _};
use steel_utils::locks::SyncMutex;
use steel_utils::types::GameType;
use steel_utils::{DowncastType, DowncastTypeKey, Identifier};
use text_components::TextComponent;
use uuid::Uuid;

use crate::behavior::ITEM_BEHAVIORS;
use crate::inventory::container::Container;
use crate::inventory::lock::ContainerRef;
use crate::entity::LivingEntity as _;
use crate::player::Player;
use crate::player::player_data_storage::{item_from_nbt_bytes, item_to_nbt_bytes};
use crate::player::player_inventory::Prediction;

use super::sounds::did_you_mean;
use super::worn_code::{WornBuilder, WornDef};
use super::{ItemBuilder, Registrar, lock, title_case};

/// The names every mod means the same by, in the order they're shown.
pub(crate) const AGREED: [&str; 8] = ["head", "necklace", "back", "belt", "hands", "ring", "feet", "charm"];
/// The most of one slot, and of all together (the largest screen).
pub(crate) const MOST_EACH: u32 = 8;
pub(crate) const MOST: usize = 27;
/// The name of what's worn in a player's Weld file.
pub(crate) const KEY: &str = "weld:worn";

// ---- Which there are ----

/// An extra slot as a mod asked for it.
#[derive(Debug, Clone)]
pub(crate) struct Asked {
    owner: &'static str,
    name: String,
    count: u32,
    display: Option<String>,
    icon: Option<String>,
}

/// An item's `.extra_slot(..)`: the mod, the item, the slot's name.
pub(crate) struct AskedItem {
    owner: &'static str,
    item: ItemRef,
    slot: String,
    how: WornBuilder,
}

/// An extra slot, once every mod has said what it needs.
#[derive(Debug, Clone)]
pub(crate) struct SlotDef {
    /// `ring`, or `gems:socket` for a mod's own.
    pub(crate) name: String,
    pub(crate) display: String,
    /// Its picture while empty, for a mod's own.
    pub(crate) icon: Option<Identifier>,
    pub(crate) count: usize,
    /// The first of its places in the container.
    pub(crate) first: usize,
    /// Items in this tag go in too.
    pub(crate) tag: Identifier,
}

/// Every extra slot, in order, and which items go where.
#[derive(Debug, Default)]
pub struct Slots {
    pub(crate) defs: Vec<SlotDef>,
    /// By item id: which slots, and how it's worn there.
    items: HashMap<usize, Vec<(usize, Arc<WornDef>)>>,
    /// Any of them is drawn on who wears it.
    pub(crate) drawn: bool,
}

impl Slots {
    /// Every item with a place its mod named, by id: the slot, and how it's worn.
    pub(crate) fn wearable(&self) -> impl Iterator<Item = (usize, &Arc<WornDef>)> {
        let mut ids: Vec<&usize> = self.items.keys().collect();
        ids.sort_unstable();
        ids.into_iter().flat_map(|id| self.items[id].iter().map(|(def, how)| (*def, how)))
    }
    pub(crate) fn len(&self) -> usize {
        self.defs.last().map_or(0, |d| d.first + d.count)
    }
    /// The place of a slot's nth.
    pub(crate) fn place(&self, name: &str, n: u32) -> Option<usize> {
        let def = self.defs.iter().find(|d| d.name == name)?;
        let n = usize::try_from(n).ok().filter(|n| *n < def.count)?;
        Some(def.first + n)
    }
    /// The slot a place belongs to, and which of it.
    pub(crate) fn at(&self, place: usize) -> Option<(usize, u32)> {
        let i = self.defs.iter().position(|d| (d.first..d.first + d.count).contains(&place))?;
        Some((i, u32::try_from(place - self.defs[i].first).unwrap_or(0)))
    }
    /// How an item is worn in a slot, if its mod said so.
    pub(crate) fn parts(&self, def: usize, item: ItemRef) -> Option<&Arc<WornDef>> {
        self.items.get(&item.id())?.iter().find(|(d, _)| *d == def).map(|(_, p)| p)
    }
    /// The places of the slots an item was made for, in the order its mod named them.
    pub(crate) fn made_for(&self, item: ItemRef) -> Vec<usize> {
        let of = |(def, _): &(usize, _)| self.defs[*def].first..self.defs[*def].first + self.defs[*def].count;
        self.items.get(&item.id()).into_iter().flatten().flat_map(of).collect()
    }
    /// Whether an item goes in a place: its mod said so, or it's in the slot's tag.
    pub(crate) fn accepts(&self, place: usize, stack: &ItemStack) -> bool {
        let Some((def, _)) = self.at(place) else { return false };
        !stack.is_empty() && (self.parts(def, stack.item).is_some() || REGISTRY.items.is_in_tag(stack.item, &self.defs[def].tag))
    }
}

/// The server's slots; none before the mods have registered.
pub(crate) fn slots() -> &'static Slots {
    static NONE: std::sync::LazyLock<Slots> = std::sync::LazyLock::new(Slots::default);
    super::registered().map_or(&NONE, |r| &r.slots)
}

/// A slot being added: `reg.extra_slot("ring").count(2).register()`.
#[must_use = "a slot is added by `.register()`"]
pub struct SlotBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    asked: Asked,
}

impl SlotBuilder<'_, '_> {
    /// How many of them a player has (1 to 8). The largest number any mod asks for counts, and the server's owner can change it.
    pub const fn count(mut self, n: u32) -> Self {
        self.asked.count = n;
        self
    }
    /// What it's called on the screen, for a slot of the mod's own. Defaults to its name in title case.
    pub fn name(mut self, display: &str) -> Self {
        self.asked.display = Some(display.to_owned());
        self
    }
    /// Its picture while empty, for a slot of the mod's own: `"example_gems:gui/socket"` for `textures/gui/socket.png`.
    pub fn icon(mut self, picture: &str) -> Self {
        self.asked.icon = Some(picture.to_owned());
        self
    }
    /// Adds the slot.
    pub fn register(self) {
        self.reg.asked_slots.push(self.asked);
    }
}

impl<'a> Registrar<'a> {
    /// An extra slot players wear things in: `reg.extra_slot("ring").count(2).register()`. Eight names mean the same to every mod: `head`,
    /// `necklace`, `back`, `belt`, `hands`, `ring`, `feet` and `charm`; an item that goes in one (`ItemBuilder::extra_slot`) adds it by itself, so
    /// this is for more than one of them, or for a slot of the mod's own (`"socket"`, `example_gems:socket` for others).
    pub fn extra_slot(&mut self, name: &str) -> SlotBuilder<'_, 'a> {
        let asked = Asked { owner: self.owner, name: name.to_owned(), count: 1, display: None, icon: None };
        SlotBuilder { reg: self, asked }
    }

    pub(crate) fn wears(&mut self, item: ItemRef, worn: Vec<(String, WornBuilder)>) {
        let owner = self.owner;
        self.asked_worn.extend(worn.into_iter().map(|(slot, how)| AskedItem { owner, item, slot, how }));
    }
}

impl ItemBuilder<'_, '_> {
    /// It's worn in an extra slot: `.extra_slot("ring", |w| w.modifier("minecraft:max_health", Change::Add, 4.0))`. A right-click puts it on. One of the eight agreed names (see `Registrar::extra_slot`), one
    /// of the mod's own, or another mod's as `"gems:socket"`.
    pub fn extra_slot(mut self, slot: &str, how: impl FnOnce(WornBuilder) -> WornBuilder) -> Self {
        self.worn.push((slot.to_owned(), how(WornBuilder::default())));
        self
    }
}

/// The full name of a slot as a mod wrote it: an agreed one, or `<mod>:<name>`.
fn full_name(owner: &str, name: &str) -> String {
    if AGREED.contains(&name) || name.contains(':') { name.to_owned() } else { format!("{owner}:{name}") }
}

/// Every mod has registered: which slots there are.
pub(crate) fn apply(reg: &mut Registrar<'_>) {
    let (asked, items) = (std::mem::take(&mut reg.asked_slots), std::mem::take(&mut reg.asked_worn));
    // Name, count, display, icon; the agreed ones first.
    let mut agreed: [u32; 8] = [0; 8];
    let mut own: Vec<(Identifier, u32, String, Option<Identifier>)> = Vec::new();
    for a in asked {
        reg.owner = a.owner;
        if !(1..=MOST_EACH).contains(&a.count) {
            reg.error(format_args!("extra slot \"{}\": count({}) must be 1 to {MOST_EACH}", a.name, a.count));
            continue;
        }
        if let Some(i) = AGREED.iter().position(|n| *n == a.name) {
            if a.display.is_some() || a.icon.is_some() {
                reg.error(format_args!("extra slot \"{}\" is every mod's: it has a name and a picture already", a.name));
            }
            agreed[i] = agreed[i].max(a.count);
            continue;
        }
        let Some(key) = reg.own_key(&a.name) else { continue };
        if own.iter().any(|(k, ..)| *k == key) {
            reg.error(format_args!("extra slot \"{key}\" is registered twice"));
            continue;
        }
        let icon = match a.icon.as_ref().map(|i| i.parse::<Identifier>()) {
            None => None,
            Some(Ok(i)) => Some(i),
            Some(Err(_)) => {
                reg.error(format_args!("extra slot \"{key}\": the icon \"{}\" isn't a picture like \"{}:gui/{}\"", a.icon.unwrap_or_default(), key.namespace, key.path));
                None
            }
        };
        own.push((key, a.count, a.display.unwrap_or_else(|| title_case(&a.name)), icon));
    }
    let mut goes: Vec<(ItemRef, String, Arc<WornDef>)> = Vec::new();
    for i in items {
        reg.owner = i.owner;
        let name = full_name(i.owner, &i.slot);
        if let Some(n) = AGREED.iter().position(|a| *a == name) {
            agreed[n] = agreed[n].max(1);
        } else if !own.iter().any(|(k, ..)| k.to_string() == name) {
            let known: Vec<Identifier> = own.iter().map(|(k, ..)| k.clone()).collect();
            let near = AGREED.iter().find(|a| super::settings_file::distance(a, &i.slot) <= 2).map_or_else(|| did_you_mean(&name, known.iter()), |a| format!("; did you mean \"{a}\"?"));
            reg.error(format_args!(
                "item \"{}\": there's no extra slot \"{}\"{near} (the agreed ones: {}; one of your own: `reg.extra_slot(\"{}\").register()`)",
                i.item.key,
                i.slot,
                AGREED.join(", "),
                i.slot.rsplit(':').next().unwrap_or_default()
            ));
            continue;
        }
        if goes.iter().any(|(item, n, _)| std::ptr::eq(*item, i.item) && *n == name) {
            reg.error(format_args!("item \"{}\": extra_slot(\"{}\") is there twice", i.item.key, i.slot));
            continue;
        }
        let how = super::worn_code::resolve(reg, i.item, &i.slot, i.how);
        goes.push((i.item, name, Arc::new(how)));
    }
    let agreed = AGREED.iter().zip(agreed).filter(|(_, n)| *n > 0);
    let wanted = agreed
        .map(|(name, n)| (((*name).to_owned(), n, title_case(name), None), Identifier::new("weld", format!("worn/{name}"))))
        .chain(own.into_iter().map(|(k, n, display, icon)| ((k.to_string(), n, display, icon), Identifier::new(k.namespace.clone(), format!("worn/{}", k.path)))));
    let mut slots = Slots::default();
    for ((name, n, display, icon), tag) in wanted.collect::<Vec<_>>() {
        let count = allowed(reg, &name, n) as usize;
        if count > 0 {
            slots.defs.push(SlotDef { first: slots.len(), name, display, icon, count, tag });
        }
    }
    if slots.len() > MOST {
        let each: Vec<String> = slots.defs.iter().map(|d| format!("{} {}", d.count, d.name)).collect();
        reg.errors.push(format!(
            "the mods add {} extra slots ({}); at most {MOST} fit on the screen. Take some away under [extra_slots] in config/weld/weld_api.toml",
            slots.len(),
            each.join(", ")
        ));
    }
    for (item, name, how) in goes {
        // Not there when the server's owner took it away.
        if let Some(def) = slots.defs.iter().position(|d| d.name == name) {
            slots.drawn |= how.spec.is_drawn();
            slots.items.entry(item.id()).or_default().push((def, how));
        }
    }
    reg.out.slots = slots;
    super::worn_screen::add(reg);
}

/// How many the server's owner allows (Weld's own settings).
fn allowed(reg: &mut Registrar<'_>, name: &str, wanted: u32) -> u32 {
    let late = std::mem::replace(&mut reg.settings.late, false);
    reg.owner = super::weld::ID;
    let key: String = name.chars().map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() { c } else { '_' }).collect();
    let setting = reg
        .setting(&format!("extra_slots.{key}"), wanted)
        .range(0, MOST_EACH)
        .help(&format!("How many \"{name}\" slots players have to wear things in; 0 for none. What was in one that's gone is given back."))
        .needs_restart()
        .register();
    let n = setting.get();
    reg.settings.late = late;
    n
}

// ---- What a player wears ----

/// What a player wears, by place.
pub struct WornContainer {
    items: Vec<ItemStack>,
    /// Someone may have changed an item (SteelMC asks for `items_mut` to look, too).
    touched: Arc<AtomicBool>,
}

// SAFETY: this Weld-owned key uniquely identifies `WornContainer` in the process.
unsafe impl DowncastType for WornContainer {
    const TYPE_KEY: DowncastTypeKey = DowncastTypeKey::new("weld:container/worn");
}

impl Container for WornContainer {
    fn items(&self) -> &[ItemStack] {
        &self.items
    }
    fn items_mut(&mut self) -> &mut [ItemStack] {
        self.touched.store(true, Ordering::Release);
        &mut self.items
    }
    fn set_changed(&mut self) {}
    fn get_max_stack_size(&self) -> i32 {
        1
    }
    fn can_place_item(&self, slot: usize, stack: &ItemStack) -> bool {
        slots().accepts(slot, stack)
    }
}

/// An item without its place: the slot's name, which of it, and the item as it was saved.
pub(crate) type Placed = (String, u32, Vec<u8>);
/// What was worn when SteelMC's player file had this hash.
pub(crate) type Version = (u64, Vec<Placed>);

/// One player's in one domain.
pub struct WornStore {
    pub(crate) container: ContainerRef,
    items: Arc<SyncMutex<WornContainer>>,
    pub(crate) touched: Arc<AtomicBool>,
    leftovers: Mutex<Vec<Placed>>,
    /// Places (as bits) someone put something in on the screen, which its mod wasn't asked about yet.
    by_hand: AtomicU32,
    /// As they are in the file.
    versions: Mutex<Vec<Version>>,
}

static STORES: Mutex<Option<HashMap<(String, Uuid), Arc<WornStore>>>> = Mutex::new(None);
/// Someone may have leftovers this server knows.
static UNSETTLED: AtomicBool = AtomicBool::new(false);
/// Goes up when a store is made or forgotten, so whoever holds one knows to ask again.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

impl std::fmt::Debug for WornStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("WornStore")
    }
}

impl WornStore {
    fn new(slots: &Slots, worn: &[Placed], versions: Vec<Version>) -> Self {
        let mut items = vec![ItemStack::empty(); slots.len()];
        let mut leftovers = Vec::new();
        for (name, n, bytes) in worn {
            let stack = item_from_nbt_bytes(bytes).ok().filter(|s| !s.is_empty());
            match (slots.place(name, *n).filter(|p| items[*p].is_empty()), stack) {
                (Some(place), Some(stack)) => items[place] = stack,
                _ => leftovers.push((name.clone(), *n, bytes.clone())),
            }
        }
        if !leftovers.is_empty() {
            UNSETTLED.store(true, Ordering::Release);
        }
        let touched = Arc::new(AtomicBool::new(true));
        let items = Arc::new(SyncMutex::new(WornContainer { items, touched: Arc::clone(&touched) }));
        Self { container: ContainerRef::from(&items), items, touched, leftovers: Mutex::new(leftovers), by_hand: AtomicU32::new(0), versions: Mutex::new(versions) }
    }

    /// What's in the slots, by place.
    pub(crate) fn worn(&self) -> Vec<ItemStack> {
        self.items.lock().items.clone()
    }
    /// The same, unless someone has them locked.
    pub(crate) fn try_worn(&self) -> Option<Vec<ItemStack>> {
        self.items.try_lock().map(|c| c.items.clone())
    }
    /// What's in a place.
    pub(crate) fn at(&self, place: usize) -> ItemStack {
        self.items.lock().items.get(place).cloned().unwrap_or_else(ItemStack::empty)
    }
    /// Changes what's in a place (one the server's slots have).
    pub(crate) fn change<R>(&self, place: usize, f: impl FnOnce(&mut ItemStack) -> R) -> R {
        f(&mut self.items.lock().items_mut()[place])
    }
    /// Something was put in a place on the screen.
    pub(crate) fn by_hand(&self, place: usize) {
        self.by_hand.fetch_or(1 << place, Ordering::AcqRel);
    }
    /// The places that got something on the screen since the last time.
    pub(crate) fn take_by_hand(&self) -> Vec<usize> {
        let bits = if self.by_hand.load(Ordering::Acquire) == 0 { 0 } else { self.by_hand.swap(0, Ordering::AcqRel) };
        (0..MOST).filter(|p| bits & (1 << p) != 0).collect()
    }
    /// Puts one of a stack in the first free of these places; what's left of it.
    pub(crate) fn put(&self, places: &[usize], mut stack: ItemStack) -> Option<ItemStack> {
        let mut worn = self.items.lock();
        if let Some(place) = places.iter().find(|p| worn.items[**p].is_empty()) {
            worn.items_mut()[*place] = stack.split(1);
        }
        (!stack.is_empty()).then_some(stack)
    }

    /// Everything as it's saved, leftovers too.
    fn save(&self, slots: &Slots) -> io::Result<Vec<Placed>> {
        let mut out = Vec::new();
        for (place, stack) in self.items.lock().items.iter().enumerate().filter(|(_, s)| !s.is_empty()) {
            let Some((def, n)) = slots.at(place) else { continue };
            out.push((slots.defs[def].name.clone(), n, item_to_nbt_bytes(stack)?));
        }
        out.extend(lock(&self.leftovers).iter().cloned());
        Ok(out)
    }

    /// The leftovers this server knows, out of the store.
    fn known_leftovers(&self) -> Vec<ItemStack> {
        let mut known = Vec::new();
        lock(&self.leftovers).retain(|(.., bytes)| match item_from_nbt_bytes(bytes) {
            Ok(stack) if !stack.is_empty() => {
                known.push(stack);
                false
            }
            _ => true,
        });
        known
    }
}

/// A player's store in a domain; an empty one if none was read (players kept in memory).
fn store_in(domain: &str, id: Uuid) -> Arc<WornStore> {
    let mut stores = lock(&STORES);
    let stores = stores.get_or_insert_with(HashMap::new);
    let new = || {
        GENERATION.fetch_add(1, Ordering::AcqRel);
        Arc::new(WornStore::new(slots(), &[], Vec::new()))
    };
    Arc::clone(stores.entry((domain.to_owned(), id)).or_insert_with(new))
}

/// What a player wears where they are.
pub(crate) fn store(player: &Player) -> Arc<WornStore> {
    store_in(player.get_world().domain(), player.gameprofile.id())
}

// ---- Files ----

/// FNV-1a, which stays the same whatever Rust the server is built with.
fn hash(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3))
}

/// The hash of SteelMC's player file on the disk, or of its previous one, which it falls back to.
fn hash_on_disk(players_dir: &Path, id: Uuid) -> Option<u64> {
    let file = players_dir.join("data").join(id.to_string());
    std::fs::read(&file).or_else(|_| std::fs::read(file.with_extension("old"))).ok().map(|b| hash(&b))
}

pub(crate) fn decode(bytes: &[u8]) -> io::Result<Vec<Version>> {
    wincode::deserialize(bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("what's worn: {e}")))
}

pub(crate) fn encode(versions: &[Version]) -> io::Result<Vec<u8>> {
    wincode::serialize(&versions.to_vec()).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))
}

/// Their Weld file was read: `bytes` is its `KEY`. Takes the version that belongs to SteelMC's file.
pub(crate) fn loaded(players_dir: &Path, domain: &str, id: Uuid, bytes: Option<&[u8]>) -> io::Result<()> {
    let versions = bytes.map_or_else(|| Ok(Vec::new()), decode)?;
    let on_disk = if versions.len() > 1 { hash_on_disk(players_dir, id) } else { None };
    let worn = versions.iter().find(|(h, _)| Some(*h) == on_disk).or(versions.last()).map(|(_, w)| w.clone()).unwrap_or_default();
    let store = WornStore::new(slots(), &worn, versions);
    lock(&STORES).get_or_insert_with(HashMap::new).insert((domain.to_owned(), id), Arc::new(store));
    GENERATION.fetch_add(1, Ordering::AcqRel);
    Ok(())
}

/// What `KEY` gets in the file: what's worn now, for the file SteelMC is about to write, and what was for the one that's there. None if both are
/// nothing.
pub(crate) fn saving(players_dir: &Path, domain: &str, id: Uuid, next: &[u8]) -> io::Result<Vec<Version>> {
    let Some(store) = lock(&STORES).as_ref().and_then(|s| s.get(&(domain.to_owned(), id)).cloned()) else { return Ok(Vec::new()) };
    let now: Version = (hash(next), store.save(slots())?);
    let mut before = lock(&store.versions).clone();
    if now.1.is_empty() && before.iter().all(|(_, w)| w.is_empty()) {
        return Ok(Vec::new());
    }
    let Some(on_disk) = hash_on_disk(players_dir, id).filter(|h| *h != now.0) else { return Ok(vec![now]) };
    let was = before.iter().position(|(h, _)| *h == on_disk).map(|i| before.swap_remove(i)).or_else(|| before.pop());
    let was: Version = (on_disk, was.map(|(_, w)| w).unwrap_or_default());
    Ok(if was.1.is_empty() && now.1.is_empty() { Vec::new() } else { vec![was, now] })
}

/// The file is written with these.
pub(crate) fn saved(domain: &str, id: Uuid, versions: Vec<Version>) {
    if let Some(store) = lock(&STORES).as_ref().and_then(|s| s.get(&(domain.to_owned(), id))) {
        *lock(&store.versions) = versions;
    }
}

/// They've left the server, and `filed` says which domains' are in a file. (Players kept in memory keep theirs there.)
pub(crate) fn forget(id: Uuid, filed: impl Fn(&str) -> bool) {
    if let Some(s) = lock(&STORES).as_mut() {
        s.retain(|(domain, pid), _| *pid != id || !filed(domain));
        GENERATION.fetch_add(1, Ordering::AcqRel);
    }
}

// ---- Joining and dying ----

/// At the player's tick: what no longer has a slot goes back to them. Not while loading, which fills the inventory afterwards.
pub(crate) fn tick(player: &Player) {
    if !UNSETTLED.load(Ordering::Acquire) || player.is_dead_or_dying() {
        return;
    }
    let known = store(player).known_leftovers();
    if !known.is_empty() {
        let mut line = TextComponent::plain("This server no longer has a slot for some of what you wore. You have it back:");
        for stack in &known {
            line.children.push(TextComponent::plain(" "));
            line.children.push(ITEM_BEHAVIORS.display_name(stack));
        }
        for stack in known {
            player.add_item_or_drop(stack, Prediction::ServerOnly);
        }
        player.send_message(&line);
    }
    // What's left, everyone's, are items this server doesn't know.
    let waiting = |s: &Arc<WornStore>| lock(&s.leftovers).iter().any(|(.., b)| item_from_nbt_bytes(b).is_ok_and(|i| !i.is_empty()));
    let stores: Vec<Arc<WornStore>> = lock(&STORES).iter().flat_map(HashMap::values).cloned().collect();
    UNSETTLED.store(stores.iter().any(waiting), Ordering::Release);
}

/// Hook (`before` the statistics in `Player::die`), where the inventory has dropped: what they wear drops too, as armour does.
pub fn died<S, R>(player: &Player, _source: &S) -> Option<R> {
    if !player.get_world().get_game_rule(&KEEP_INVENTORY) {
        super::carried::died(player);
    }
    if slots().defs.is_empty() || player.game_mode() == GameType::Spectator || player.get_world().get_game_rule(&KEEP_INVENTORY) {
        return None;
    }
    let store = store(player);
    let before = store.worn();
    let mut drops = Vec::new();
    for (place, stack) in store.items.lock().items_mut().iter_mut().enumerate().filter(|(_, s)| !s.is_empty()) {
        let stays = slots().at(place).and_then(|(def, _)| slots().parts(def, stack.item)).is_some_and(|p| p.spec.keeps);
        if !stays {
            drops.push(std::mem::take(stack));
        }
    }
    for stack in drops.into_iter().filter(|s| !s.has_enchantment_effect(EnchantmentEffectComponent::PreventEquipmentDrop)) {
        let _ = player.spawn_dropped_item(stack, true, false);
    }
    super::worn_code::dropped(player, before, &store);
    None
}

// ---- Admins ----

/// What `/weld worn` says: a line per slot, empty ones too.
pub(crate) fn lines(player: &Player) -> Vec<TextComponent> {
    let (slots, store) = (slots(), store(player));
    let worn = store.worn();
    let mut out = Vec::new();
    for def in &slots.defs {
        for n in 0..def.count {
            let stack = &worn[def.first + n];
            let which = if def.count > 1 { format!("{} {}: ", def.display, n + 1) } else { format!("{}: ", def.display) };
            let mut line = TextComponent::plain(which);
            line.children.push(if stack.is_empty() { TextComponent::plain("nothing") } else { ITEM_BEHAVIORS.display_name(stack) });
            out.push(line);
        }
    }
    let unknown = lock(&store.leftovers).len();
    if unknown > 0 {
        out.push(TextComponent::plain(format!("and {unknown} this server doesn't know (kept, for when their mod is back)")));
    }
    out
}

/// Empties a player's slots, or those of one name: how many items went. What's in them is gone.
pub(crate) fn clear(player: &Player, slot: Option<&str>) -> Result<usize, String> {
    let (slots, store) = (slots(), store(player));
    let which = match slot {
        None => 0..slots.len(),
        Some(name) => {
            let def = slots.defs.iter().find(|d| d.name == name).ok_or_else(|| {
                let all: Vec<&str> = slots.defs.iter().map(|d| d.name.as_str()).collect();
                format!("There's no extra slot \"{name}\"; there are: {}", all.join(", "))
            })?;
            def.first..def.first + def.count
        }
    };
    let mut n = 0;
    for stack in store.items.lock().items_mut()[which].iter_mut().filter(|s| !s.is_empty()) {
        *stack = ItemStack::empty();
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
pub(crate) mod tests;
