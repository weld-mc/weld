//! Removing mods from a world (design: `docs/design/removal.md`). This part (step 7f-1) is the scan: which saved
//! files hold content this server no longer has, and how much. It reads saves only; converting them is 7f-2.
//!
//! What it looks at (removal.md §2):
//! - region files: each chunk read to `PersistentChunk` (zstd, then wincode; no SteelMC decode, which refuses
//!   exactly these names): the block palette, block ticks, and the NBT of block entities and entities;
//! - player files (`players/data/<uuid>` and its `.old`), with their inventory, ender chest, ridden vehicle and
//!   ender pearls; stats files (`.toml` and `.toml_old`);
//! - command data (`worlds/<name>/data/`, `level.toml`): only reported, never converted.
//!
//! In NBT it finds item stacks (a compound whose string `id` is a removed item), block states at the keys SteelMC
//! saves them under (a bare string or an `{id, ...}` compound), and ids in the holder sets of item components
//! (`can_place_on`, `can_break`, `repairable`, `tool`, `pot_decorations`). Free text (signs, names, books) is
//! never looked at.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};

use rayon::prelude::*;
use steel_registry::weld_names::{self, Of};
use simdnbt::owned::{NbtCompound, NbtList, NbtTag};

use crate::chunk_saver::{
    CHUNK_TABLE_SIZE, FILE_HEADER_SIZE, FORMAT_VERSION, PersistentBlockEntity, PersistentChunk, PersistentEntity, REGION_MAGIC, RegionHeader,
    SECTOR_SIZE,
};
use crate::player::player_data_storage::decode_player_file;

use super::content::Removed;

/// Where SteelMC saves a block state inside an entity's or block entity's NBT (removal.md §2).
const BLOCK_STATE_KEYS: [&str; 5] = ["BlockState", "block_state", "DisplayState", "inBlockState", "blockState"];

/// Item components whose holder sets name blocks or items as plain strings (removal.md §5).
const HOLDER_SET_COMPONENTS: [&str; 5] =
    ["minecraft:can_place_on", "minecraft:can_break", "minecraft:repairable", "minecraft:tool", "minecraft:pot_decorations"];

/// The names being removed.
#[derive(Debug, Default, Clone)]
pub struct Names {
    pub blocks: HashSet<String>,
    pub items: HashSet<String>,
    /// Everything else an item can name (step9g.md).
    pub entries: HashSet<(Of, String)>,
    /// Removed biomes, and the vanilla one land of each becomes.
    pub biomes: BTreeMap<String, String>,
    /// Blocks that stay but stopped keeping things: their block entities go.
    pub unkept: HashSet<String>,
    /// Mods whose values on items and creatures go (step9k.md §9).
    pub values: HashSet<String>,
}

/// Where custom data has the mods' values.
pub(crate) const VALUES_IN: [&str; 2] = [super::values::ROOT, super::values::ENTITY];

/// The end of the name a scan counts such a block's items under: "gems:crate (items in it)".
pub(crate) const ITEMS_IN: &str = " (items in it)";

impl Names {
    #[must_use]
    pub fn of(removed: &Removed) -> Self {
        Self { values: removed.mods.iter().filter(|(_, m)| m.values).map(|(id, _)| id.clone()).collect(), blocks: removed.blocks().map(str::to_owned).collect(), items: removed.items().map(str::to_owned).collect(), unkept: removed.unkept().map(str::to_owned).collect(), biomes: removed.biomes().map(|(b, base)| (b.to_owned(), base.to_owned())).collect(), entries: removed.entries().filter_map(|(kind, n)| Some((Of::by_word(kind)?, n.to_owned()))).collect() }
    }

    /// Whether a name is a removed block or item.
    pub(crate) fn any_name(&self, name: &str) -> bool {
        self.blocks.contains(name) || self.items.contains(name)
    }

    /// What a value's key is counted as when its mod goes: "example_gems's values".
    pub(crate) fn value(&self, key: &str) -> Option<String> {
        let owner = key.split_once(':')?.0;
        self.values.contains(owner).then(|| format!("{owner}'s values"))
    }

    /// Whether a kind of entity is being removed.
    pub(crate) fn mob(&self, kind: &steel_utils::Identifier) -> bool {
        !self.entries.is_empty() && self.entry(Of::EntityType, &kind.to_string())
    }

    /// Whether a statistic's key is: under `killed` and `killed_by` it's a mob's, elsewhere a block's or an item's.
    pub(crate) fn stat(&self, table: &str, key: &str) -> bool {
        match table.strip_prefix("minecraft:").unwrap_or(table) {
            "killed" | "killed_by" => self.entry(Of::EntityType, key),
            _ => self.any_name(key),
        }
    }

    pub(crate) fn entry(&self, of: Of, name: &str) -> bool {
        !self.entries.is_empty() && self.entries.contains(&(of, name.to_owned()))
    }
}

/// What kind of saved file holds removed content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileKind {
    Region,
    PlayerData,
    PlayerStats,
    /// Weld's own beside a player's: what they wear in extra slots (step9k.md). The values mods keep there go another way.
    WeldPlayer,
}

/// A file holding removed content: how often each name occurs in it (a palette entry, a stack, a block state, a
/// tick, a stat), and for region files in how many chunks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Affected {
    pub path: PathBuf,
    pub kind: FileKind,
    pub found: BTreeMap<String, usize>,
    pub chunks: usize,
}

/// What the scan found.
#[derive(Debug, Default)]
pub struct Scan {
    /// Files holding removed content (the ones a removal converts).
    pub affected: Vec<Affected>,
    /// Chunks and player files read.
    pub chunks: usize,
    pub player_files: usize,
    /// Files left alone, with why: another region format version, a damaged table, unreadable data.
    pub skipped: Vec<(PathBuf, String)>,
    /// Names chunks hold that this server doesn't have and the content list doesn't list either (removal.md
    /// §2: reported, never converted).
    pub other_unknown: BTreeSet<String>,
    /// Command data naming removed content: reported only.
    pub mentions: Vec<(PathBuf, BTreeSet<String>)>,
}

impl Scan {
    /// Every removed name found, with how often.
    #[must_use]
    pub fn totals(&self) -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        for a in &self.affected {
            for (name, n) in &a.found {
                *out.entry(name.clone()).or_default() += n;
            }
        }
        out
    }
}

/// The region folders of a save's worlds in SteelMC's default layout (`<save root>/<domain>/worlds/<name>/region`).
/// The start uses the server's resolved world paths instead (removal.md §2; 7f-4).
pub fn default_region_dirs(save_root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for domain in sorted_dirs(save_root)? {
        let worlds = domain.join("worlds");
        if worlds.is_dir() {
            out.extend(sorted_dirs(&worlds)?.into_iter().map(|w| w.join("region")).filter(|r| r.is_dir()));
        }
    }
    Ok(out)
}

/// Scans a save: the region folders given, and every domain's player files and command data under `save_root`.
pub fn scan(save_root: &Path, region_dirs: &[PathBuf], names: &Names) -> io::Result<Scan> {
    let mut out = Scan::default();
    let mut regions = Vec::new();
    // A world not visited yet has no region folder: nothing to scan there.
    for dir in region_dirs.iter().filter(|d| d.is_dir()) {
        let mut files: Vec<PathBuf> = fs::read_dir(dir)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "srg"))
            .collect();
        files.sort();
        regions.extend(files);
    }
    // One task per region file; results merged in file order, so the report doesn't depend on timing.
    let results: Vec<_> = regions.par_iter().map(|file| (file, scan_region(file, names))).collect();
    for (file, result) in results {
        match result {
            Ok(r) => {
                out.chunks += r.chunks;
                out.other_unknown.extend(r.other_unknown);
                if !r.found.is_empty() {
                    out.affected.push(Affected { path: file.clone(), kind: FileKind::Region, found: r.found, chunks: r.hit_chunks });
                }
            }
            Err(e) => out.skipped.push((file.clone(), e.to_string())),
        }
    }
    // `global/` isn't a domain: its player files hold only the last active domain (another format).
    for domain in sorted_dirs(save_root)?.into_iter().filter(|d| !d.ends_with("global")) {
        scan_players(&domain.join("players"), names, &mut out)?;
        scan_command_data(&domain.join("worlds"), names, &mut out)?;
    }
    Ok(out)
}

/// What one region file holds.
#[derive(Default)]
struct RegionScan {
    chunks: usize,
    hit_chunks: usize,
    found: BTreeMap<String, usize>,
    other_unknown: BTreeSet<String>,
}

fn scan_region(file: &Path, names: &Names) -> io::Result<RegionScan> {
    let bytes = fs::read(file)?;
    let header = read_header(&bytes)?;
    let mut out = RegionScan::default();
    for entry in header.entries.iter().filter(|e| e.exists()) {
        let start = entry.sector_offset as usize * SECTOR_SIZE;
        let Some(compressed) = bytes.get(start..start + entry.size_bytes as usize) else {
            return Err(io::Error::other("a chunk's data is past the end of the file (damaged table)"));
        };
        out.chunks += 1;
        // A chunk that doesn't decompress or decode is damaged: SteelMC regenerates it; nothing of ours to find.
        let Ok(data) = zstd::decode_all(compressed) else { continue };
        let Ok(chunk) = wincode::deserialize::<PersistentChunk<'_>>(&data) else { continue };
        let mut found = BTreeMap::new();
        scan_chunk(&chunk, names, &mut found);
        if !found.is_empty() {
            out.hit_chunks += 1;
            for (k, n) in found {
                *out.found.entry(k).or_default() += n;
            }
        }
        out.other_unknown.extend(super::load::unknown_names(&chunk).into_iter().filter(|n| !names.any_name(bare_name(n)) && !names.unkept.contains(bare_name(n)) && !names.entries.iter().any(|(_, e)| e == bare_name(n))));
    }
    Ok(out)
}

/// `unknown_names` describes each name ("block gems:ruby_lamp [...]", "biome x:y"); the name is its first
/// namespaced word.
fn bare_name(described: &str) -> &str {
    described.split_whitespace().find(|w| w.contains(':')).unwrap_or(described)
}

/// Finds removed names in one chunk.
pub fn scan_chunk(chunk: &PersistentChunk<'_>, names: &Names, found: &mut BTreeMap<String, usize>) {
    for state in &chunk.block_states {
        let name = state.name.to_string();
        if names.blocks.contains(&name) {
            *found.entry(name).or_default() += 1;
        }
    }
    if !names.biomes.is_empty() {
        for biome in chunk.biomes.iter().map(ToString::to_string).filter(|b| names.biomes.contains_key(b)) {
            *found.entry(biome).or_default() += 1;
        }
    }
    for tick in &chunk.block_ticks {
        let name = tick.tick_type.to_string();
        if names.blocks.contains(&name) {
            *found.entry(name).or_default() += 1;
        }
    }
    for be in &chunk.block_entities {
        if let Some(nbt) = read_nbt(&be.nbt_data) {
            walk_compound(&nbt, names, found);
            bare_component(be.entity_type.as_ref(), &nbt, names, found);
            if let Some((block, items @ 1..)) = stopped_keeping(be, &nbt, names) {
                *found.entry(format!("{block}{ITEMS_IN}")).or_default() += items;
            }
        }
    }
    for entity in &chunk.entities {
        scan_entity(entity, names, found);
    }
}

/// The block of a `weld:block` that stopped keeping things, and how many items are in it.
pub(crate) fn stopped_keeping(be: &PersistentBlockEntity, nbt: &NbtCompound, names: &Names) -> Option<(String, usize)> {
    if names.unkept.is_empty() || be.entity_type.as_ref() != Some(&super::kept::type_key()) {
        return None;
    }
    let block = nbt.string("block")?.to_str().into_owned();
    let count = |entry: &NbtCompound| entry.compound("item").map_or(0, |i| usize::try_from(i.int("count").unwrap_or(1)).unwrap_or(0));
    let items = nbt.list("slots").and_then(|l| l.compounds()).map_or(0, |slots| slots.iter().map(count).sum());
    names.unkept.contains(&block).then_some((block, items))
}

pub(crate) fn scan_entity(entity: &PersistentEntity, names: &Names, found: &mut BTreeMap<String, usize>) {
    if names.mob(&entity.entity_type) {
        *found.entry(entity.entity_type.to_string()).or_default() += 1;
    }
    if let Some(nbt) = read_nbt(&entity.nbt_data) {
        walk_compound(&nbt, names, found);
        bare_component(Some(&entity.entity_type), &nbt, names, found);
    }
    if !names.values.is_empty()
        && let Some(custom) = read_nbt(&entity.custom_data_nbt)
    {
        values_in(&custom, names, found);
    }
    for passenger in &entity.passengers {
        scan_entity(passenger, names, found);
    }
}

/// What a block entity or entity saves as a component's value, but not under `components`: the fields, and which
/// component's rules each follows.
pub(crate) fn bare_fields(kind: Option<&steel_utils::Identifier>) -> &'static [(&'static str, &'static str)] {
    match kind.filter(|k| k.namespace == "minecraft").map(|k| &*k.path) {
        Some("banner") => &[("patterns", "minecraft:banner_patterns")],
        Some("area_effect_cloud") => &[("potion_contents", "minecraft:potion_contents")],
        Some("beehive") => &[("bees", "minecraft:bees")],
        Some("mob_spawner" | "spawner_minecart") => &[("SpawnData", weld_names::SPAWN_DATA), ("SpawnPotentials", weld_names::SPAWN_POTENTIALS)],
        _ => &[],
    }
}

fn bare_component(kind: Option<&steel_utils::Identifier>, nbt: &NbtCompound, names: &Names, found: &mut BTreeMap<String, usize>) {
    for (field, component) in bare_fields(kind) {
        if let Some(value) = nbt.get(field) {
            names_in_component(component, value, names, found);
        }
    }
}

/// Counts the removed names in one component. (The walk can edit, so it gets a copy; only components that can name
/// something come here.)
fn names_in_component(key: &str, value: &NbtTag, names: &Names, found: &mut BTreeMap<String, usize>) {
    if names.entries.is_empty() {
        return;
    }
    weld_names::component(key, &mut value.clone(), &mut |of, name| {
        if names.entry(of, name) {
            *found.entry(name.to_owned()).or_default() += 1;
        }
        false
    });
}

/// An NBT blob as SteelMC writes it (`NbtCompound::write`); empty or unreadable is `None`.
pub(crate) fn read_nbt(bytes: &[u8]) -> Option<NbtCompound> {
    if bytes.is_empty() {
        return None;
    }
    simdnbt::owned::read_compound(&mut Cursor::new(bytes)).ok()
}

/// Whether a compound is an item stack naming a removed item.
fn removed_stack<'n>(c: &NbtCompound, names: &'n Names) -> Option<&'n String> {
    let id = c.string("id")?.to_str();
    names.items.get(id.as_ref())
}

/// The block a saved block state names: a bare string, or an `{id, properties}` compound.
pub(crate) fn block_state_name(tag: &NbtTag) -> Option<String> {
    match tag {
        NbtTag::String(s) => Some(s.to_str().into_owned()),
        NbtTag::Compound(c) => c.string("id").map(|s| s.to_str().into_owned()),
        _ => None,
    }
}

/// Counts the removed mods' values in custom data (or any compound that has some).
fn values_in(c: &NbtCompound, names: &Names, found: &mut BTreeMap<String, usize>) {
    if names.values.is_empty() {
        return;
    }
    for values in VALUES_IN.iter().filter_map(|root| c.compound(root)) {
        for name in values.iter().filter_map(|(key, _)| names.value(&key.to_str())) {
            *found.entry(name).or_default() += 1;
        }
    }
}

pub(crate) fn walk_compound(c: &NbtCompound, names: &Names, found: &mut BTreeMap<String, usize>) {
    if let Some(item) = removed_stack(c, names) {
        // A removed stack goes whole, with whatever it holds.
        *found.entry(item.clone()).or_default() += 1;
        return;
    }
    values_in(c, names, found);
    for (key, value) in c.iter() {
        let key = key.to_str();
        if BLOCK_STATE_KEYS.contains(&key.as_ref())
            && let Some(name) = block_state_name(value)
            && names.blocks.contains(&name)
        {
            *found.entry(name).or_default() += 1;
            continue;
        }
        if key == "components"
            && let NbtTag::Compound(components) = value
        {
            for set in HOLDER_SET_COMPONENTS {
                if let Some(v) = components.get(set) {
                    holder_set_names(v, names, found);
                }
            }
            for key in weld_names::COMPONENTS {
                if let Some(v) = components.get(key) {
                    names_in_component(key, v, names, found);
                }
            }
        }
        walk_tag(value, names, found);
    }
}

fn walk_tag(tag: &NbtTag, names: &Names, found: &mut BTreeMap<String, usize>) {
    match tag {
        NbtTag::Compound(c) => walk_compound(c, names, found),
        NbtTag::List(l) => walk_list(l, names, found),
        _ => {}
    }
}

pub(crate) fn walk_list(list: &NbtList, names: &Names, found: &mut BTreeMap<String, usize>) {
    match list {
        NbtList::Compound(cs) => cs.iter().for_each(|c| walk_compound(c, names, found)),
        NbtList::List(ls) => ls.iter().for_each(|l| walk_list(l, names, found)),
        _ => {}
    }
}

/// Every string inside a holder-set component that names a removed block or item.
fn holder_set_names(tag: &NbtTag, names: &Names, found: &mut BTreeMap<String, usize>) {
    match tag {
        NbtTag::String(s) => {
            let s = s.to_str();
            if names.any_name(&s) {
                *found.entry(s.into_owned()).or_default() += 1;
            }
        }
        NbtTag::Compound(c) => c.values().for_each(|v| holder_set_names(v, names, found)),
        NbtTag::List(NbtList::String(ss)) => {
            for s in ss {
                let s = s.to_str();
                if names.any_name(&s) {
                    *found.entry(s.into_owned()).or_default() += 1;
                }
            }
        }
        NbtTag::List(NbtList::Compound(cs)) => cs.iter().for_each(|c| c.values().for_each(|v| holder_set_names(v, names, found))),
        _ => {}
    }
}

/// A domain's player data and stats files, with SteelMC's previous versions (`.old`, `.toml_old`).
fn scan_players(players: &Path, names: &Names, out: &mut Scan) -> io::Result<()> {
    let data = players.join("data");
    if data.is_dir() {
        for file in sorted_files(&data)? {
            if file.extension().is_some_and(|e| e == "tmp" || e == super::convert::NEW) {
                continue; // SteelMC deletes `.tmp` unused (file_storage.rs:466-476); `.weld-new` is a removal's
            }
            if file.extension().is_some_and(|e| e == "weld") {
                match scan_weld_player(&file, names) {
                    Ok(found) if !found.is_empty() => {
                        out.affected.push(Affected { path: file, kind: FileKind::WeldPlayer, found, chunks: 0 });
                    }
                    Ok(_) => {}
                    Err(e) => out.skipped.push((file, e.to_string())),
                }
                continue;
            }
            if file.file_name().is_some_and(|n| n.to_string_lossy().contains(".weld")) {
                continue; // one Weld was writing, or an old one it couldn't read
            }
            out.player_files += 1;
            match scan_player_file(&file, names) {
                Ok(found) if !found.is_empty() => {
                    out.affected.push(Affected { path: file, kind: FileKind::PlayerData, found, chunks: 0 });
                }
                Ok(_) => {}
                Err(e) => out.skipped.push((file, e.to_string())),
            }
        }
    }
    let stats = players.join("stats");
    if stats.is_dir() {
        for file in sorted_files(&stats)? {
            let ext = file.extension().and_then(|e| e.to_str()).unwrap_or_default();
            if ext != "toml" && ext != "toml_old" {
                continue;
            }
            match scan_stats_file(&file, names) {
                Ok(found) if !found.is_empty() => {
                    out.affected.push(Affected { path: file, kind: FileKind::PlayerStats, found, chunks: 0 });
                }
                Ok(_) => {}
                Err(e) => out.skipped.push((file, e.to_string())),
            }
        }
    }
    Ok(())
}

fn scan_player_file(file: &Path, names: &Names) -> io::Result<BTreeMap<String, usize>> {
    let player = decode_player_file(&fs::read(file)?)?;
    let mut found = BTreeMap::new();
    for slot in player.inventory.iter().chain(&player.ender_items) {
        if let Some(nbt) = read_nbt(&slot.item_nbt) {
            walk_compound(&nbt, names, &mut found);
        }
    }
    if let Some(vehicle) = &player.root_vehicle {
        scan_entity(&vehicle.entity, names, &mut found);
    }
    for pearl in &player.ender_pearls {
        scan_entity(&pearl.entity, names, &mut found);
    }
    Ok(found)
}

fn scan_weld_player(file: &Path, names: &Names) -> io::Result<BTreeMap<String, usize>> {
    let mut found = BTreeMap::new();
    let entries = super::saved::decode_file(&fs::read(file)?)?;
    let versions = entries.get(super::worn::KEY).map_or_else(|| Ok(Vec::new()), |b| super::worn::decode(b))?;
    for nbt in versions.iter().flat_map(|(_, worn)| worn).filter_map(|(.., item)| read_nbt(item)) {
        walk_compound(&nbt, names, &mut found);
    }
    Ok(found)
}

/// A stats file: any key naming removed content (`"example_gems:ruby_ore" = 14` under `minecraft:mined`).
fn scan_stats_file(file: &Path, names: &Names) -> io::Result<BTreeMap<String, usize>> {
    let text = fs::read_to_string(file)?;
    let table: toml::Table = toml::from_str(&text).map_err(io::Error::other)?;
    let mut found = BTreeMap::new();
    fn walk(at: &str, t: &toml::Table, names: &Names, found: &mut BTreeMap<String, usize>) {
        for (k, v) in t {
            if names.stat(at, k) {
                *found.entry(k.clone()).or_default() += 1;
            }
            if let toml::Value::Table(inner) = v {
                walk(k, inner, names, found);
            }
        }
    }
    walk("", &table, names, &mut found);
    Ok(found)
}

/// Command data (scoreboards, command storage, maps) under each world's `data/`, and `level.toml`: reported when
/// a file mentions a removed name (as text: a scoreboard criterion like `minecraft.mined:gems.ruby_ore` is matched
/// as `gems.ruby_ore` too). Never converted.
fn scan_command_data(worlds: &Path, names: &Names, out: &mut Scan) -> io::Result<()> {
    if !worlds.is_dir() {
        return Ok(());
    }
    for world in sorted_dirs(worlds)? {
        let mut files = vec![world.join("level.toml")];
        if world.join("data").is_dir() {
            files.extend(walk_files(&world.join("data"))?);
        }
        for file in files.into_iter().filter(|f| f.is_file()) {
            let bytes = fs::read(&file)?;
            let mentioned: BTreeSet<String> = names
                .blocks
                .iter()
                .chain(&names.items)
                .chain(names.entries.iter().map(|(_, n)| n))
                .filter(|n| contains(&bytes, n.as_bytes()) || contains(&bytes, n.replacen(':', ".", 1).as_bytes()))
                .cloned()
                .collect();
            if !mentioned.is_empty() {
                out.mentions.push((file, mentioned));
            }
        }
    }
    Ok(())
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// A region file's header, checked: the magic, SteelMC's current format version (removal.md §5: another version
/// is skipped, SteelMC replaces it), and a table whose entries don't overlap.
pub(crate) fn read_header(bytes: &[u8]) -> io::Result<RegionHeader> {
    if bytes.len() < FILE_HEADER_SIZE + CHUNK_TABLE_SIZE || bytes[..4] != REGION_MAGIC {
        return Err(io::Error::other("not a SteelMC region file"));
    }
    let version = u16::from_le_bytes([bytes[4], bytes[5]]);
    if version != FORMAT_VERSION {
        return Err(io::Error::other(format!("region format version {version}, not {FORMAT_VERSION}: SteelMC replaces it")));
    }
    let header = RegionHeader::from_bytes(&bytes[FILE_HEADER_SIZE..FILE_HEADER_SIZE + CHUNK_TABLE_SIZE])
        .map_err(|i| io::Error::other(format!("chunk table entry {i} is invalid")))?;
    let mut used: Vec<(u32, u32)> = header.entries.iter().filter(|e| e.exists()).map(|e| (e.sector_offset, e.sector_count())).collect();
    used.sort_unstable();
    if used.windows(2).any(|w| w[0].0 + w[0].1 > w[1].0) {
        return Err(io::Error::other("its chunk table has overlapping entries (damaged)"));
    }
    Ok(header)
}

fn sorted_dirs(dir: &Path) -> io::Result<Vec<PathBuf>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut out: Vec<PathBuf> = fs::read_dir(dir)?.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    out.sort();
    Ok(out)
}

fn sorted_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)?.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_file()).collect();
    out.sort();
    Ok(out)
}

fn walk_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            out.extend(walk_files(&path)?);
        } else {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

/// SteelMC's section packing (`chunk_saver/bit_pack.rs`, private there): power-of-two widths, no entry
/// spanning two words, little-endian within a word.
pub(crate) fn unpack_indices(data: &[u64], bits: u8) -> impl Iterator<Item = u32> + '_ {
    let bits = usize::from(bits.max(1));
    let mask = (1u64 << bits) - 1;
    let per_word = 64 / bits;
    data.iter().flat_map(move |&word| (0..per_word).map(move |j| ((word >> (j * bits)) & mask) as u32))
}

/// A region file holding these chunks (`(index in the table, status, compressed data)`), packed from sector 3 as
/// SteelMC lays them out. Used to write converted regions (7f-2) and test saves.
pub(crate) fn region_bytes(chunks: &[(usize, crate::chunk::status::ChunkStatus, Vec<u8>)]) -> Vec<u8> {
    use crate::chunk_saver::{ChunkEntry, FIRST_DATA_SECTOR};
    let mut header = RegionHeader::new();
    let mut data = Vec::new();
    let mut sector = FIRST_DATA_SECTOR;
    for (index, status, bytes) in chunks {
        header.entries[*index] = ChunkEntry::new(sector, u32::try_from(bytes.len()).expect("a chunk under 4 GB"), *status);
        let padded = bytes.len().div_ceil(SECTOR_SIZE) * SECTOR_SIZE;
        data.extend_from_slice(bytes);
        data.resize(data.len() + padded - bytes.len(), 0);
        sector += u32::try_from(padded / SECTOR_SIZE).expect("sectors fit");
    }
    let mut out = vec![0; FILE_HEADER_SIZE];
    out[..4].copy_from_slice(&REGION_MAGIC);
    out[4..6].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
    out.extend_from_slice(&header.to_bytes());
    out.resize(FIRST_DATA_SECTOR as usize * SECTOR_SIZE, 0);
    out.extend_from_slice(&data);
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Weak};

    use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
    use steel_registry::item_stack::ItemStack;
    use steel_registry::{REGISTRY, RegistryExt as _};
    use steel_utils::{ChunkPos, Identifier};

    use super::*;
    use crate::chunk::Chunk;
    use crate::chunk::section::{ChunkSection, Sections};
    use crate::chunk::status::ChunkStatus;
    use crate::chunk_saver::{ChunkStorage, PersistentBlockEntity, PersistentBlockState, PersistentTick};
    use crate::player::player_data::PersistentSlot;
    use crate::player::player_data_storage::{PlayerDataFile, encode_player_file};
    use crate::test_support::{TestPlayerBuilder, fresh_test_world};

    /// The removed names the tests use: Example Gems' ruby ore and ruby (registered in the test server, so
    /// SteelMC's own code can save them).
    pub(crate) fn gems() -> Names {
        Names {
            blocks: ["example_gems:ruby_ore".to_owned()].into(),
            items: ["example_gems:ruby".to_owned()].into(),
            ..Names::default()
        }
    }

    pub(crate) fn temp_save(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("weld-removal-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn compound(values: Vec<(&str, NbtTag)>) -> NbtCompound {
        NbtCompound::from_values(values.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    fn stack(id: &str, count: i32) -> NbtCompound {
        compound(vec![("id", NbtTag::String(id.into())), ("count", NbtTag::Int(count))])
    }

    fn bytes(c: &NbtCompound) -> Vec<u8> {
        let mut out = Vec::new();
        c.write(&mut out);
        out
    }

    pub(crate) fn entity(kind: &str, nbt: &NbtCompound) -> PersistentEntity {
        PersistentEntity {
            entity_type: Identifier::vanilla(kind.to_owned()),
            uuid: [7; 16],
            pos: [1.5, 65.0, 1.5],
            motion: [0.0; 3],
            rotation: [0.0; 2],
            fall_distance: 0.0,
            remaining_fire_ticks: 0,
            ticks_frozen: 0,
            is_in_powder_snow: false,
            was_in_powder_snow: false,
            has_visual_fire: false,
            on_ground: true,
            no_gravity: false,
            invulnerable: false,
            air_supply: 300,
            portal_cooldown: 0,
            custom_name_nbt: Vec::new(),
            custom_name_visible: false,
            silent: false,
            glowing: false,
            tags: Vec::new(),
            custom_data_nbt: Vec::new(),
            nbt_data: bytes(nbt),
            passengers: Vec::new(),
        }
    }

    /// A chunk holding the removed ore and ruby in every place the scan looks (removal.md §2), with a vanilla
    /// stack beside each.
    pub(crate) fn gems_chunk() -> PersistentChunk<'static> {
        let chunk = Chunk::new(
            Sections::from_owned(vec![ChunkSection::new_empty()].into_boxed_slice()),
            ChunkPos::new(0, 0),
            0,
            16,
            Weak::new(),
        );
        let mut p = ChunkStorage::prepare_chunk_save(&chunk, ChunkStatus::Features, &[], true).unwrap().persistent;
        p.block_states.push(PersistentBlockState { name: Identifier::new("example_gems", "ruby_ore"), properties: Vec::new() });
        p.block_ticks.push(PersistentTick { x: 1, y: 2, z: 1, delay: 5, priority: 0, tick_type: Identifier::new("example_gems", "ruby_ore") });
        // a chest: a ruby, diamonds, a shulker box holding a ruby, a pickaxe whose can_break names the ore
        let shulker = compound(vec![
            ("id", NbtTag::String("minecraft:shulker_box".into())),
            ("count", NbtTag::Int(1)),
            (
                "components",
                NbtTag::Compound(compound(vec![(
                    "minecraft:container",
                    NbtTag::List(NbtList::Compound(vec![compound(vec![
                        ("slot", NbtTag::Int(0)),
                        ("item", NbtTag::Compound(stack("example_gems:ruby", 1))),
                    ])])),
                )])),
            ),
        ]);
        let pickaxe = compound(vec![
            ("id", NbtTag::String("minecraft:iron_pickaxe".into())),
            ("count", NbtTag::Int(1)),
            (
                "components",
                NbtTag::Compound(compound(vec![(
                    "minecraft:can_break",
                    NbtTag::Compound(compound(vec![(
                        "blocks",
                        NbtTag::List(NbtList::String(vec!["example_gems:ruby_ore".into(), "minecraft:stone".into()])),
                    )])),
                )])),
            ),
        ]);
        let slot = |n: i8, mut s: NbtCompound| {
            s.insert("Slot", NbtTag::Byte(n));
            s
        };
        let chest = compound(vec![(
            "Items",
            NbtTag::List(NbtList::Compound(vec![
                slot(0, stack("example_gems:ruby", 3)),
                slot(1, stack("minecraft:diamond", 2)),
                slot(2, shulker),
                slot(3, pickaxe),
            ])),
        )]);
        p.block_entities.push(PersistentBlockEntity { x: 1, y: 1, z: 1, entity_type: Some(Identifier::vanilla_static("chest")), nbt_data: bytes(&chest) });
        let piston = compound(vec![("blockState", NbtTag::Compound(compound(vec![("id", NbtTag::String("example_gems:ruby_ore".into()))])))]);
        p.block_entities.push(PersistentBlockEntity { x: 2, y: 1, z: 1, entity_type: Some(Identifier::vanilla_static("piston")), nbt_data: bytes(&piston) });
        // entities: a falling ore (a bare string), an arrow in it, an item frame with a ruby, and a cow carrying
        // a falling ore as a passenger
        p.entities.push(entity("falling_block", &compound(vec![("BlockState", NbtTag::String("example_gems:ruby_ore".into()))])));
        p.entities.push(entity("arrow", &compound(vec![("inBlockState", NbtTag::Compound(compound(vec![("id", NbtTag::String("example_gems:ruby_ore".into()))])))])));
        p.entities.push(entity("item_frame", &compound(vec![("Item", NbtTag::Compound(stack("example_gems:ruby", 1)))])));
        let mut cow = entity("cow", &NbtCompound::new());
        cow.passengers.push(entity("falling_block", &compound(vec![("BlockState", NbtTag::String("example_gems:ruby_ore".into()))])));
        p.entities.push(cow);
        p
    }

    pub(crate) fn encode(p: &PersistentChunk<'_>) -> Vec<u8> {
        zstd::encode_all(&wincode::serialize(p).unwrap()[..], 3).unwrap()
    }

    /// A save with one world: region r.0.0 holding the gems chunk and a clean chunk.
    pub(crate) fn write_gems_world(save: &Path) -> PathBuf {
        let region = save.join("minecraft/worlds/overworld/region");
        fs::create_dir_all(&region).unwrap();
        let clean = Chunk::new(
            Sections::from_owned(vec![ChunkSection::new_empty()].into_boxed_slice()),
            ChunkPos::new(1, 0),
            0,
            16,
            Weak::new(),
        );
        let clean = ChunkStorage::prepare_chunk_save(&clean, ChunkStatus::Features, &[], true).unwrap().persistent;
        let file = region.join("r.0.0.srg");
        fs::write(&file, region_bytes(&[(0, ChunkStatus::Full, encode(&gems_chunk())), (1, ChunkStatus::Full, encode(&clean))])).unwrap();
        file
    }

    #[test]
    fn the_scan_finds_removed_content_in_every_place_of_a_chunk() {
        crate::bootstrap::init_globals();
        let save = temp_save("chunk");
        let file = write_gems_world(&save);
        let scan = scan(&save, &default_region_dirs(&save).unwrap(), &gems()).unwrap();
        assert_eq!(scan.chunks, 2);
        assert!(scan.skipped.is_empty(), "{:?}", scan.skipped);
        assert_eq!(scan.affected.len(), 1);
        let a = &scan.affected[0];
        assert_eq!((a.path.as_path(), a.kind, a.chunks), (file.as_path(), FileKind::Region, 1));
        // the ore: palette, tick, can_break, piston, falling block, arrow, the passenger's falling block
        assert_eq!(a.found["example_gems:ruby_ore"], 7, "{:?}", a.found);
        // the ruby: in the chest, in the shulker in the chest, in the item frame
        assert_eq!(a.found["example_gems:ruby"], 3, "{:?}", a.found);
        assert!(scan.other_unknown.is_empty(), "{:?}", scan.other_unknown);
        let _ = fs::remove_dir_all(save);
    }

    #[test]
    fn other_region_versions_and_damaged_tables_are_skipped() {
        crate::bootstrap::init_globals();
        let save = temp_save("skipped");
        let file = write_gems_world(&save);
        let mut bytes = fs::read(&file).unwrap();
        bytes[4..6].copy_from_slice(&(FORMAT_VERSION - 1).to_le_bytes());
        fs::write(&file, &bytes).unwrap();
        let s = scan(&save, &default_region_dirs(&save).unwrap(), &gems()).unwrap();
        assert!(s.affected.is_empty());
        assert!(s.skipped[0].1.contains("format version"), "{:?}", s.skipped);

        // two table entries pointing at the same sectors
        let mut bytes = region_bytes(&[(0, ChunkStatus::Full, encode(&gems_chunk()))]);
        let entry = bytes[FILE_HEADER_SIZE..FILE_HEADER_SIZE + 8].to_vec();
        bytes[FILE_HEADER_SIZE + 8..FILE_HEADER_SIZE + 16].copy_from_slice(&entry);
        fs::write(&file, &bytes).unwrap();
        let s = scan(&save, &default_region_dirs(&save).unwrap(), &gems()).unwrap();
        assert!(s.skipped[0].1.contains("overlapping"), "{:?}", s.skipped);
        let _ = fs::remove_dir_all(save);
    }

    #[test]
    fn names_the_content_list_doesnt_know_are_reported_apart() {
        crate::bootstrap::init_globals();
        let save = temp_save("other");
        let region = save.join("minecraft/worlds/overworld/region");
        fs::create_dir_all(&region).unwrap();
        let mut p = gems_chunk();
        p.block_states.push(PersistentBlockState { name: Identifier::new("never_was", "block"), properties: Vec::new() });
        fs::write(region.join("r.0.0.srg"), region_bytes(&[(0, ChunkStatus::Full, encode(&p))])).unwrap();
        let mut dirs = default_region_dirs(&save).unwrap();
        dirs.push(save.join("minecraft/worlds/the_end/region")); // a world nobody visited: no folder yet
        let s = scan(&save, &dirs, &gems()).unwrap();
        assert_eq!(s.other_unknown.iter().map(|n| bare_name(n)).collect::<Vec<_>>(), ["never_was:block"]);
        let _ = fs::remove_dir_all(save);
    }

    #[test]
    fn the_scan_reads_player_files_their_old_versions_and_stats() {
        crate::bootstrap::init_globals();
        let save = temp_save("players");
        let fixture = fresh_test_world("removal_players");
        let player = TestPlayerBuilder::new(Arc::clone(&fixture.world), "Remover", 4105).build();
        let mut data = crate::player::player_data::PersistentPlayerData::from_player(&player);
        let ruby = REGISTRY.items.by_key(&Identifier::new("example_gems", "ruby")).unwrap();
        data.inventory.push(PersistentSlot { slot: 0, item: ItemStack::with_count(ruby, 5) });
        data.inventory.push(PersistentSlot { slot: 1, item: ItemStack::new(&steel_registry::vanilla_items::DIAMOND) });
        data.ender_items.push(PersistentSlot { slot: 0, item: ItemStack::new(ruby) });
        let uuid = player.gameprofile.id();
        // as SteelMC saves it (file_storage.rs:62-70), and its previous version as `.old`
        let file = encode_player_file(&PlayerDataFile::from_persistent(&data).unwrap()).unwrap();
        let players = save.join("minecraft/players");
        fs::create_dir_all(players.join("data")).unwrap();
        fs::create_dir_all(players.join("stats")).unwrap();
        fs::write(players.join(format!("data/{uuid}")), &file).unwrap();
        fs::write(players.join(format!("data/{uuid}.old")), &file).unwrap();
        let stats = save.join(format!("minecraft/players/stats/{uuid}.toml"));
        fs::write(&stats, "[\"minecraft:mined\"]\n\"example_gems:ruby_ore\" = 14\n\"minecraft:stone\" = 3\n").unwrap();

        let s = scan(&save, &[], &gems()).unwrap();
        let data_file = save.join(format!("minecraft/players/data/{uuid}"));
        let kinds: Vec<_> = s.affected.iter().map(|a| (a.path.file_name().unwrap().to_string_lossy().into_owned(), a.kind)).collect();
        assert!(kinds.contains(&(format!("{uuid}"), FileKind::PlayerData)), "{kinds:?}");
        assert!(kinds.contains(&(format!("{uuid}.old"), FileKind::PlayerData)), "the previous version too: {kinds:?}");
        assert!(kinds.contains(&(format!("{uuid}.toml"), FileKind::PlayerStats)), "{kinds:?}");
        let main = s.affected.iter().find(|a| a.path == data_file).unwrap();
        assert_eq!(main.found["example_gems:ruby"], 2, "inventory and ender chest: {:?}", main.found);
        let _ = fs::remove_dir_all(save);
    }

    #[test]
    fn command_data_naming_removed_content_is_reported() {
        crate::bootstrap::init_globals();
        let save = temp_save("command");
        let data = save.join("minecraft/worlds/overworld/data");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("scoreboard.dat"), b"criteria minecraft.mined:example_gems.ruby_ore").unwrap();
        let s = scan(&save, &[], &gems()).unwrap();
        assert_eq!(s.mentions.len(), 1);
        assert!(s.mentions[0].1.contains("example_gems:ruby_ore"));
        assert!(s.affected.is_empty(), "reported, not converted");
        let _ = fs::remove_dir_all(save);
    }

    #[test]
    fn world_check_reports_where_removed_content_is() {
        crate::bootstrap::init_globals();
        let save = temp_save("report");
        write_gems_world(&save);
        let mut removed = super::super::content::Removed::default();
        removed.mods.insert(
            "example_gems".into(),
            super::super::content::RemovedMod {
                version: "0.1.0".into(),
                missing: true,
                blocks: ["example_gems:ruby_ore".to_owned()].into(),
                items: ["example_gems:ruby".to_owned()].into(),
                ..super::super::content::RemovedMod::default()
            },
        );
        let found = scan(&save, &default_region_dirs(&save).unwrap(), &Names::of(&removed)).unwrap();
        let text = super::super::world::removal_report(&(removed.clone(), Vec::new(), Some(found)));
        assert!(text.contains("mod `example_gems` 0.1.0 was removed"), "{text}");
        assert!(text.contains("r.0.0.srg (1 chunk(s)): example_gems:ruby x3, example_gems:ruby_ore x7"), "{text}");
        assert!(text.contains("scanned 2 chunk(s)"), "{text}");
        // a lost property: said first, and nothing scanned
        let text = super::super::world::removal_report(&(removed, vec!["block `x:y` lost the property `lit`".into()], None));
        assert!(text.starts_with("This server can't load the world, and no removal fixes it:"), "{text}");
        assert!(!text.contains("scanned"), "{text}");
        let _ = fs::remove_dir_all(save);
    }

    /// The scan's speed on a real save (removal.md: 20,000 chunks in under 10 s). Read only. Run with
    /// `WELD_SCAN_SAVE=<saves folder>` and `--ignored --nocapture`.
    #[test]
    #[ignore = "needs a save: set WELD_SCAN_SAVE"]
    fn scan_timing() {
        crate::bootstrap::init_globals();
        let save = PathBuf::from(std::env::var("WELD_SCAN_SAVE").expect("WELD_SCAN_SAVE"));
        let started = std::time::Instant::now();
        let s = scan(&save, &default_region_dirs(&save).unwrap(), &gems()).unwrap();
        let took = started.elapsed();
        println!(
            "scanned {} chunk(s) and {} player file(s) in {took:.2?} ({:.0} chunks/s); {} affected file(s), {} skipped",
            s.chunks,
            s.player_files,
            s.chunks as f64 / took.as_secs_f64(),
            s.affected.len(),
            s.skipped.len()
        );
        for (file, why) in &s.skipped {
            println!("  skipped {}: {why}", file.display());
        }
        for a in &s.affected {
            println!("  {} {:?}: {:?}", a.path.display(), a.kind, a.found);
        }
    }
}
