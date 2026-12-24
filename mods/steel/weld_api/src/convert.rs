//! Removing mods from a world, step 7f-2 (design: `docs/design/removal.md` §5): each file the scan found is
//! converted once, in memory, written **beside** the original as `<file>.weld-new`, then read back from disk and
//! verified. Nothing in the world is replaced here; the swap is 7f-3.
//!
//! What the conversion does:
//! - a chunk: palette entries naming a removed block become air (the sections keep their indices), block
//!   entities at those positions go, and so do ticks for removed blocks and POIs and postprocessing entries at
//!   removed positions; heightmaps are dropped when blocks changed (SteelMC recomputes missing ones,
//!   `heightmap.rs:564`); light is kept (SteelMC doesn't relight a loaded chunk, `light.rs:59-76`);
//! - NBT (block entities, entities with their passengers, player-file slots), by the stack rule: a removed stack
//!   inside a list takes the nearest list element with it; one in no list loses its field; an item entity or
//!   item display left without its item goes whole; holder sets in kept stacks lose the removed entries, a
//!   rule left with none is dropped, and a pot's removed decoration becomes a brick (its sides keep their place);
//! - block states in entities: a falling block, block display or primed TNT goes whole; a minecart's display
//!   block and an arrow's `inBlockState` lose the field; a moving piston's `blockState` becomes air.
//!
//! Pieces the conversion doesn't edit are copied byte for byte, so verification can tell old damage from new.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{self, Cursor, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Weak;

use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_registry::item_stack::ItemStack;
use steel_registry::weld_names::{self, Done};
use steel_registry::{REGISTRY, RegistryExt as _};
use steel_utils::{ChunkPos, Identifier};

use super::removal::{self, FileKind, Names, Scan};
use super::worn;
use crate::chunk::status::ChunkStatus;
use crate::chunk_saver::{
    ChunkStorage, PersistentBlockEntity, PersistentBlockState, PersistentChunk, PersistentEntity, PersistentSection,
    SECTOR_SIZE,
};
use crate::player::player_data_storage::{PlayerDataFile, decode_player_file, encode_player_file};

/// The ending of a converted file, written beside its original.
pub const NEW: &str = "weld-new";

/// Item components whose holder sets name blocks or items.
const HOLDER_SETS: [&str; 4] = ["minecraft:can_place_on", "minecraft:can_break", "minecraft:repairable", "minecraft:tool"];

const CUSTOM_DATA: &str = "minecraft:custom_data";

/// The block states SteelMC saves in entities and block entities (removal.md §5).
const GOES_WHOLE: [&str; 2] = ["BlockState", "block_state"]; // falling block; block display, primed TNT
const LOSES_FIELD: [&str; 2] = ["DisplayState", "inBlockState"]; // minecart; arrow
const BECOMES_AIR: &str = "blockState"; // moving piston

/// A world's region folder and its bottom (block entity, tick and POI heights are absolute).
#[derive(Debug, Clone)]
pub struct WorldDir {
    pub region: PathBuf,
    pub min_y: i32,
}

/// The worlds of a save in SteelMC's default layout, with their real `min_y` (from the dimension type; a world
/// whose type isn't known has none, and isn't converted: removal.md §2).
pub fn default_worlds(save_root: &Path) -> io::Result<Vec<WorldDir>> {
    let mut out = Vec::new();
    for region in removal::default_region_dirs(save_root)? {
        let world = region.parent().expect("a region folder is inside its world");
        let domain = world.parent().and_then(Path::parent).expect("worlds are inside a domain");
        let key = Identifier::new(file_name(domain), file_name(world));
        if let Some(d) = REGISTRY.dimension_types.by_key(&key) {
            out.push(WorldDir { region, min_y: d.min_y });
        }
    }
    Ok(out)
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A file converted and verified: its new version sits beside it as `<file>.weld-new`.
#[derive(Debug, Clone)]
pub struct Converted {
    pub original: PathBuf,
    pub new: PathBuf,
    pub kind: FileKind,
    /// What was taken out, per name.
    pub removed: BTreeMap<String, usize>,
    /// Old damage found in kept pieces (never blocking, removal.md §5 rule 5).
    pub notes: Vec<String>,
}

/// `<file>.weld-new`.
#[must_use]
pub fn new_path(original: &Path) -> PathBuf {
    let mut name = original.file_name().unwrap_or_default().to_os_string();
    name.push(".");
    name.push(NEW);
    original.with_file_name(name)
}

/// Converts and verifies every file the scan found. On any failure, every `.weld-new` written is deleted and
/// the error lists what failed; nothing in the world was changed either way.
pub fn convert_all(scan: &Scan, worlds: &[WorldDir], names: &Names) -> Result<Vec<Converted>, Vec<String>> {
    use rayon::prelude::*;
    let results: Vec<_> = scan.affected.par_iter().map(|a| (a, convert_file(&a.path, a.kind, worlds, names))).collect();
    let mut done = Vec::new();
    let mut failed = Vec::new();
    for (a, r) in results {
        match r {
            Ok(c) => done.push(c),
            Err(e) => failed.push(format!("{}: {e}", a.path.display())),
        }
    }
    if failed.is_empty() {
        return Ok(done);
    }
    for c in &done {
        let _ = fs::remove_file(&c.new);
    }
    for a in &scan.affected {
        let _ = fs::remove_file(new_path(&a.path));
    }
    Err(failed)
}

/// Converts one file to `<file>.weld-new`, then verifies it from disk. A failed verification deletes it.
pub fn convert_file(original: &Path, kind: FileKind, worlds: &[WorldDir], names: &Names) -> io::Result<Converted> {
    let bytes = fs::read(original)?;
    let (new_bytes, plan) = match kind {
        FileKind::Region => {
            let dir = original.parent().unwrap_or(Path::new(""));
            let world = worlds
                .iter()
                .find(|w| w.region == dir)
                .ok_or_else(|| io::Error::other("its world isn't configured (its min_y is unknown)"))?;
            convert_region(&bytes, names, world.min_y)?
        }
        FileKind::PlayerData => convert_player(&bytes, names)?,
        FileKind::PlayerStats => convert_stats(&bytes, names)?,
        FileKind::WeldPlayer => convert_weld_player(&bytes, names)?,
    };
    let new = new_path(original);
    write_synced(&new, &new_bytes)?;
    let written = fs::read(&new)?;
    let checked = match kind {
        FileKind::Region => {
            let world = worlds.iter().find(|w| Some(w.region.as_path()) == original.parent()).expect("found above");
            verify_region(&bytes, &written, &plan, names, world.min_y, region_coords(original))
        }
        FileKind::PlayerData => verify_player(&bytes, &written, &plan, names),
        FileKind::PlayerStats => verify_stats(&written, names),
        FileKind::WeldPlayer => verify_weld_player(&bytes, &written, &plan, names),
    };
    match checked {
        Ok(notes) => Ok(Converted { original: original.to_owned(), new, kind, removed: plan.removed, notes }),
        Err(e) => {
            let _ = fs::remove_file(&new);
            Err(io::Error::other(format!("verification failed: {e}")))
        }
    }
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = fs::File::create(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

// ---------------------------------------------------------------------------------------------------------
// The plan: what a conversion did, so verification can check the result against it.

/// What converting one file did.
#[derive(Debug, Default)]
pub struct Plan {
    pub removed: BTreeMap<String, usize>,
    /// Per chunk index (regions) or one entry (player files).
    pub pieces: BTreeMap<usize, PiecePlan>,
}

/// What converting one chunk or player file did.
#[derive(Debug, Default, Clone)]
pub struct PiecePlan {
    /// Stacks taken out (nested ones counted).
    pub stacks: usize,
    /// For each kept block entity (or inventory slot) in the new piece: its index in the original, and whether
    /// it was edited.
    pub kept_be: Vec<(usize, bool)>,
    /// The same for entities (top level; passengers go with their entity).
    pub kept_entities: Vec<(usize, bool)>,
    /// Entities (with passengers) taken out in total, at every level.
    pub entities_removed: usize,
    /// Block data changed (palette entries became air).
    pub blocks: bool,
}

// ---------------------------------------------------------------------------------------------------------
// The NBT walk: the stack rule.

/// A stack: a compound whose string `id` names an item, this server's or a removed one (`count` is optional,
/// SteelMC defaults it to 1).
fn is_stack(c: &NbtCompound, names: &Names) -> bool {
    let Some(id) = c.string("id") else { return false };
    let id = id.to_str();
    names.items.contains(id.as_ref()) || id.parse::<Identifier>().is_ok_and(|k| REGISTRY.items.by_key(&k).is_some())
}

fn is_removed_stack(c: &NbtCompound, names: &Names) -> bool {
    c.string("id").is_some_and(|id| names.items.contains(id.to_str().as_ref()))
}

/// How many stacks a tag holds, nested ones too (values at block-state keys aren't stacks).
fn count_stacks(tag: &NbtTag, names: &Names) -> usize {
    match tag {
        NbtTag::Compound(c) => count_compound(c, names),
        NbtTag::List(l) => count_list(l, names),
        _ => 0,
    }
}

fn count_compound(c: &NbtCompound, names: &Names) -> usize {
    let own = usize::from(is_stack(c, names));
    own + c
        .iter()
        .filter(|(k, _)| !is_block_state_key(&k.to_str()))
        .map(|(_, v)| count_stacks(v, names))
        .sum::<usize>()
}

fn count_list(l: &NbtList, names: &Names) -> usize {
    match l {
        NbtList::Compound(cs) => cs.iter().map(|c| count_compound(c, names)).sum(),
        NbtList::List(ls) => ls.iter().map(|l| count_list(l, names)).sum(),
        _ => 0,
    }
}

fn is_block_state_key(k: &str) -> bool {
    GOES_WHOLE.contains(&k) || LOSES_FIELD.contains(&k) || k == BECOMES_AIR
}

/// Walks NBT, taking removed content out (the stack rule), and counts what it took.
struct Cleaner<'n> {
    names: &'n Names,
    removed: BTreeMap<String, usize>,
    stacks: usize,
}

#[derive(PartialEq, Eq)]
enum Verdict {
    Keep,
    Remove,
}

impl<'n> Cleaner<'n> {
    fn new(names: &'n Names) -> Self {
        Self { names, removed: BTreeMap::new(), stacks: 0 }
    }

    /// Counts a value about to be taken out.
    fn taking(&mut self, tag: &NbtTag) {
        self.stacks += count_stacks(tag, self.names);
        if let NbtTag::Compound(c) = tag {
            removal::walk_compound(c, self.names, &mut self.removed);
        } else if let NbtTag::List(l) = tag {
            removal::walk_list(l, self.names, &mut self.removed);
        }
    }

    fn note(&mut self, name: &str) {
        *self.removed.entry(name.to_owned()).or_default() += 1;
    }

    /// Cleans a compound. `in_list`: it sits (at some depth, with no stack between) inside a list element, so
    /// a removed stack in it takes that element with it. Returns whether this compound must go, and whether it
    /// changed.
    fn compound(&mut self, c: &mut NbtCompound, in_list: bool) -> (Verdict, bool) {
        if is_removed_stack(c, self.names) {
            return (Verdict::Remove, true);
        }
        let stack = is_stack(c, self.names);
        // A kept stack is a boundary: what's inside its components belongs to it (removal.md §5).
        let in_list = in_list && !stack;
        let mut changed = false;
        if stack && let Some(NbtTag::Compound(components)) = c.get_mut("components") {
            changed |= self.holder_sets(components);
        }
        changed |= self.values_in(c);
        let mut drop = Vec::new();
        let mut bare = false;
        for (key, value) in c.iter_mut() {
            let key = key.to_str();
            if is_block_state_key(&key) {
                continue; // handled where SteelMC saves them, at the top of a piece
            }
            match value {
                NbtTag::Compound(inner) => {
                    if key == "components" {
                        changed |= self.names_in(inner);
                    }
                    let (verdict, ch) = self.compound(inner, in_list);
                    changed |= ch;
                    // Custom data that had only removed values: none at all, so the item stacks with others again.
                    if ch && key == "components" && inner.compound(CUSTOM_DATA).is_some_and(NbtCompound::is_empty) {
                        inner.remove(CUSTOM_DATA);
                        bare = inner.is_empty();
                    }
                    if verdict == Verdict::Remove {
                        if in_list {
                            return (Verdict::Remove, true);
                        }
                        drop.push(key.into_owned());
                    }
                }
                NbtTag::List(list) => changed |= self.list(list),
                _ => {}
            }
        }
        if bare {
            c.remove("components");
        }
        for key in drop {
            if let Some(tag) = c.remove(&key) {
                self.taking(&tag);
            }
        }
        (Verdict::Keep, changed)
    }

    fn list(&mut self, list: &mut NbtList) -> bool {
        match list {
            NbtList::Compound(cs) => {
                let mut changed = false;
                let mut kept = Vec::with_capacity(cs.len());
                for mut c in std::mem::take(cs) {
                    let (verdict, ch) = self.compound(&mut c, true);
                    changed |= ch;
                    if verdict == Verdict::Remove {
                        self.taking(&NbtTag::Compound(c));
                    } else {
                        kept.push(c);
                    }
                }
                *cs = kept;
                changed
            }
            NbtList::List(ls) => {
                let mut changed = false;
                for l in ls {
                    changed |= self.list(l);
                }
                changed
            }
            _ => false,
        }
    }

    /// The removed mods' values go out of custom data.
    fn values_in(&mut self, c: &mut NbtCompound) -> bool {
        let names = self.names;
        if names.values.is_empty() {
            return false;
        }
        let mut changed = false;
        for root in removal::VALUES_IN {
            let Some(NbtTag::Compound(values)) = c.get_mut(root) else { continue };
            let gone: Vec<String> = values.iter().map(|(key, _)| key.to_str().into_owned()).filter(|key| names.value(key).is_some()).collect();
            for key in &gone {
                values.remove(key);
                self.note(&names.value(key).expect("one of them"));
            }
            changed |= !gone.is_empty();
            if !gone.is_empty() && values.is_empty() {
                c.remove(root);
            }
        }
        changed
    }

    /// Removed enchantments, attributes, sounds and the like go out of a kept item's components (step9g.md).
    fn names_in(&mut self, components: &mut NbtCompound) -> bool {
        let names = self.names;
        if names.entries.is_empty() {
            return false;
        }
        // A mob in one of them may have had stacks of its own.
        let before = count_compound(components, names);
        let changed = weld_names::components(components, &mut |of, name| self.gone(names, of, name));
        self.stacks += before - count_compound(components, names);
        changed
    }

    fn gone(&mut self, names: &Names, of: weld_names::Of, name: &str) -> bool {
        let gone = names.entry(of, name);
        if gone {
            self.note(name);
        }
        gone
    }

    /// The same for what a banner or an effect cloud saves outside `components`.
    fn bare_component(&mut self, kind: Option<&Identifier>, nbt: &mut NbtCompound) -> bool {
        let names = self.names;
        let mut changed = false;
        for (field, component) in removal::bare_fields(kind) {
            let before = nbt.get(field).map_or(0, |v| count_stacks(v, names));
            let Some(value) = nbt.get_mut(field) else { continue };
            let done = weld_names::component(component, value, &mut |of, name| self.gone(names, of, name));
            if done == Done::Drop {
                nbt.remove(field);
            }
            self.stacks += before - nbt.get(field).map_or(0, |v| count_stacks(v, names));
            changed |= done != Done::Same;
        }
        changed
    }

    /// Holder sets in a kept stack's components lose removed entries; a rule left with none goes.
    fn holder_sets(&mut self, components: &mut NbtCompound) -> bool {
        let mut changed = false;
        for set in HOLDER_SETS {
            let Some(value) = components.get_mut(set) else { continue };
            match self.holder(value) {
                Holder::Same => {}
                Holder::Changed => changed = true,
                Holder::Empty => {
                    components.remove(set);
                    changed = true;
                }
            }
        }
        // Pot decorations are four sides in order: a removed one becomes a brick, the default side.
        if let Some(NbtTag::List(NbtList::String(sides))) = components.get_mut("minecraft:pot_decorations") {
            for side in sides.iter_mut() {
                let name = side.to_str().into_owned();
                if self.names.any_name(&name) {
                    self.note(&name);
                    *side = "minecraft:brick".into();
                    changed = true;
                }
            }
        }
        changed
    }

    fn holder(&mut self, tag: &mut NbtTag) -> Holder {
        match tag {
            NbtTag::String(s) => {
                let name = s.to_str().into_owned();
                if self.names.any_name(&name) {
                    self.note(&name);
                    Holder::Empty
                } else {
                    Holder::Same
                }
            }
            NbtTag::List(NbtList::String(ss)) => {
                let before = ss.len();
                let mut gone = Vec::new();
                ss.retain(|s| {
                    let name = s.to_str();
                    let keep = !self.names.any_name(&name);
                    if !keep {
                        gone.push(name.into_owned());
                    }
                    keep
                });
                for g in &gone {
                    self.note(g);
                }
                if ss.is_empty() && before > 0 {
                    Holder::Empty
                } else if gone.is_empty() {
                    Holder::Same
                } else {
                    Holder::Changed
                }
            }
            NbtTag::List(NbtList::Compound(cs)) => {
                let before = cs.len();
                let mut changed = false;
                let mut kept = Vec::with_capacity(before);
                for mut c in std::mem::take(cs) {
                    match self.holder_rule(&mut c) {
                        Holder::Empty => changed = true,
                        Holder::Changed => {
                            changed = true;
                            kept.push(c);
                        }
                        Holder::Same => kept.push(c),
                    }
                }
                *cs = kept;
                if cs.is_empty() && before > 0 {
                    Holder::Empty
                } else if changed {
                    Holder::Changed
                } else {
                    Holder::Same
                }
            }
            NbtTag::Compound(c) => self.holder_rule(c),
            _ => Holder::Same,
        }
    }

    /// A rule or predicate (`{blocks: ...}`, `{items: ...}`, `{rules: [...]}`): it goes when its own blocks or
    /// items are left empty; a list of rules inside it may end empty (a tool with no rules is still a tool).
    fn holder_rule(&mut self, c: &mut NbtCompound) -> Holder {
        let mut changed = false;
        for key in ["blocks", "items"] {
            if let Some(v) = c.get_mut(key) {
                match self.holder(v) {
                    Holder::Empty => return Holder::Empty,
                    Holder::Changed => changed = true,
                    Holder::Same => {}
                }
            }
        }
        for (key, v) in c.iter_mut() {
            let key = key.to_str();
            if key == "blocks" || key == "items" {
                continue;
            }
            if let NbtTag::List(NbtList::Compound(_)) | NbtTag::Compound(_) = v
                && self.holder(v) != Holder::Same
            {
                changed = true;
            }
        }
        if changed { Holder::Changed } else { Holder::Same }
    }
}

/// A stack on its own, for the tests of what its components lose.
#[cfg(test)]
pub(crate) fn clean_for_tests(stack: &mut NbtCompound, names: &Names) {
    let _ = Cleaner::new(names).compound(stack, false);
}

#[derive(PartialEq, Eq)]
enum Holder {
    Same,
    Changed,
    Empty,
}

fn read_nbt(bytes: &[u8]) -> Option<NbtCompound> {
    if bytes.is_empty() {
        return None;
    }
    simdnbt::owned::read_compound(&mut Cursor::new(bytes)).ok()
}

fn write_nbt(c: &NbtCompound) -> Vec<u8> {
    let mut out = Vec::new();
    c.write(&mut out);
    out
}

fn block_state_removed(c: &NbtCompound, key: &str, names: &Names) -> Option<String> {
    let name = removal::block_state_name(c.get(key)?)?;
    names.blocks.contains(&name).then_some(name)
}

/// What happened to an entity.
enum EntityOutcome {
    Kept { edited: bool },
    Gone,
}

/// Cleans an entity and its passengers. A removed mob goes alone: who rides it and stays is put into `freed`, at its own place.
fn clean_entity(e: &mut PersistentEntity, cleaner: &mut Cleaner<'_>, plan: &mut PiecePlan, freed: &mut Vec<PersistentEntity>) -> EntityOutcome {
    let names = cleaner.names;
    if names.mob(&e.entity_type) {
        plan.entities_removed += 1;
        cleaner.note(&e.entity_type.to_string());
        if let Some(nbt) = read_nbt(&e.nbt_data) {
            cleaner.taking(&NbtTag::Compound(nbt));
        }
        for mut p in std::mem::take(&mut e.passengers) {
            if let EntityOutcome::Kept { .. } = clean_entity(&mut p, cleaner, plan, freed) {
                freed.push(p);
            }
        }
        return EntityOutcome::Gone;
    }
    let mut edited = false;
    if let Some(mut nbt) = read_nbt(&e.nbt_data) {
        if GOES_WHOLE.iter().any(|k| block_state_removed(&nbt, k, names).is_some()) {
            take_entity(e, cleaner, plan); // counts its block state too
            return EntityOutcome::Gone;
        }
        let mut changed = false;
        for key in LOSES_FIELD {
            if let Some(name) = block_state_removed(&nbt, key, names) {
                cleaner.note(&name);
                nbt.remove(key);
                changed = true;
            }
        }
        let had_item = ["Item", "item"].iter().any(|k| nbt.get(k).is_some());
        let (_, ch) = cleaner.compound(&mut nbt, false);
        changed |= ch;
        changed |= cleaner.bare_component(Some(&e.entity_type), &mut nbt);
        let kind = e.entity_type.to_string();
        if had_item
            && (kind == "minecraft:item" || kind == "minecraft:item_display")
            && !["Item", "item"].iter().any(|k| nbt.get(k).is_some())
        {
            take_entity_passengers(e, cleaner, plan);
            plan.entities_removed += 1;
            return EntityOutcome::Gone;
        }
        if changed {
            e.nbt_data = write_nbt(&nbt);
            edited = true;
        }
    }
    if !names.values.is_empty()
        && let Some(mut custom) = read_nbt(&e.custom_data_nbt)
        && cleaner.values_in(&mut custom)
    {
        e.custom_data_nbt = if custom.is_empty() { Vec::new() } else { write_nbt(&custom) };
        edited = true;
    }
    let mut kept = Vec::with_capacity(e.passengers.len());
    for mut p in std::mem::take(&mut e.passengers) {
        match clean_entity(&mut p, cleaner, plan, freed) {
            EntityOutcome::Gone => edited = true,
            EntityOutcome::Kept { edited: ch } => {
                edited |= ch;
                kept.push(p);
            }
        }
    }
    e.passengers = kept;
    EntityOutcome::Kept { edited }
}

/// Counts an entity taken out whole, with its passengers.
fn take_entity(e: &PersistentEntity, cleaner: &mut Cleaner<'_>, plan: &mut PiecePlan) {
    plan.entities_removed += 1;
    if cleaner.names.mob(&e.entity_type) {
        cleaner.note(&e.entity_type.to_string());
    }
    if let Some(nbt) = read_nbt(&e.nbt_data) {
        cleaner.taking(&NbtTag::Compound(nbt));
    }
    take_entity_passengers(e, cleaner, plan);
}

fn take_entity_passengers(e: &PersistentEntity, cleaner: &mut Cleaner<'_>, plan: &mut PiecePlan) {
    for p in &e.passengers {
        take_entity(p, cleaner, plan);
    }
}

// ---------------------------------------------------------------------------------------------------------
// Chunks and region files.

/// A position in a chunk: (x 0-15, absolute y, z 0-15).
type Local = (u8, i32, u8);

/// Converts one chunk in place; `None` when nothing in it names removed content.
pub fn convert_chunk(chunk: &mut PersistentChunk<'_>, names: &Names, min_y: i32) -> Option<(PiecePlan, BTreeMap<String, usize>)> {
    let mut found = BTreeMap::new();
    removal::scan_chunk(chunk, names, &mut found);
    if found.is_empty() {
        return None;
    }
    let mut plan = PiecePlan::default();
    let mut cleaner = Cleaner::new(names);

    // Blocks: the palette entries become air; the sections keep pointing at them.
    let removed_states: HashSet<u16> = chunk
        .block_states
        .iter()
        .enumerate()
        .filter(|(_, s)| names.blocks.contains(&s.name.to_string()))
        .map(|(i, _)| u16::try_from(i).expect("a palette under 65536 entries"))
        .collect();
    let mut gone: HashSet<Local> = HashSet::new();
    if !removed_states.is_empty() {
        for (i, section) in chunk.sections.iter().enumerate() {
            let base = min_y + 16 * i32::try_from(i).expect("sections fit");
            let mut at = |k: usize, state: u16| {
                if removed_states.contains(&state) {
                    let name = chunk.block_states[state as usize].name.to_string();
                    *cleaner.removed.entry(name).or_default() += 1;
                    gone.insert(((k & 15) as u8, base + (k >> 8) as i32, ((k >> 4) & 15) as u8));
                }
            };
            match section {
                PersistentSection::Homogeneous { block_state, .. } => (0..4096).for_each(|k| at(k, *block_state)),
                PersistentSection::Heterogeneous { palette, bits_per_entry, block_data, .. } => {
                    for (k, local) in super::removal::unpack_indices(block_data, *bits_per_entry).take(4096).enumerate() {
                        if let Some(&state) = palette.get(local as usize) {
                            at(k, state);
                        }
                    }
                }
            }
        }
        for &i in &removed_states {
            chunk.block_states[i as usize] = PersistentBlockState { name: Identifier::vanilla_static("air"), properties: Vec::new() };
        }
        plan.blocks = true;
        chunk.heightmaps.clear();
    }

    // Biomes: the palette's name becomes the vanilla one it was a copy of; the sections keep pointing at it.
    for biome in &mut chunk.biomes {
        let name = biome.to_string();
        if let Some(base) = names.biomes.get(&name) {
            *biome = base.parse().unwrap_or(Identifier::vanilla_static("plains"));
            *cleaner.removed.entry(name).or_default() += 1;
        }
    }

    // Block entities: those on removed blocks go; the rest are cleaned.
    let mut kept = Vec::with_capacity(chunk.block_entities.len());
    for (i, mut be) in std::mem::take(&mut chunk.block_entities).into_iter().enumerate() {
        if gone.contains(&(be.x, i32::from(be.y), be.z)) {
            if let Some(nbt) = read_nbt(&be.nbt_data) {
                cleaner.taking(&NbtTag::Compound(nbt));
            }
            continue;
        }
        // Its block stays but stopped keeping things: the block entity goes, with what's in it.
        if let Some(nbt) = read_nbt(&be.nbt_data)
            && let Some((block, items)) = removal::stopped_keeping(&be, &nbt, names)
        {
            cleaner.taking(&NbtTag::Compound(nbt));
            *cleaner.removed.entry(format!("{block}{}", removal::ITEMS_IN)).or_default() += items;
            continue;
        }
        let edited = clean_block_entity(&mut be, &mut cleaner);
        plan.kept_be.push((i, edited));
        kept.push(be);
    }
    chunk.block_entities = kept;

    let mut kept = Vec::with_capacity(chunk.entities.len());
    for (i, mut e) in std::mem::take(&mut chunk.entities).into_iter().enumerate() {
        let mut freed = Vec::new();
        if let EntityOutcome::Kept { edited } = clean_entity(&mut e, &mut cleaner, &mut plan, &mut freed) {
            plan.kept_entities.push((i, edited));
            kept.push(e);
        }
        plan.kept_entities.extend(freed.iter().map(|_| (i, true)));
        kept.append(&mut freed);
    }
    chunk.entities = kept;

    chunk.block_ticks.retain(|t| {
        let name = t.tick_type.to_string();
        let gone = names.blocks.contains(&name);
        if gone {
            *cleaner.removed.entry(name).or_default() += 1;
        }
        !gone
    });
    if !gone.is_empty() {
        chunk.pois.retain(|p| !gone.contains(&(p.x, i32::from(p.y), p.z)));
        let base_section = min_y.div_euclid(16);
        for (i, offsets) in chunk.postprocessing.iter_mut().enumerate() {
            let section_y = (base_section + i32::try_from(i).expect("sections fit")) * 16;
            offsets.retain(|&p| !gone.contains(&((p & 15) as u8, section_y + i32::from((p >> 4) & 15), ((p >> 8) & 15) as u8)));
        }
    }
    plan.stacks = cleaner.stacks;
    Some((plan, cleaner.removed))
}

/// Cleans a block entity's NBT; whether it changed.
fn clean_block_entity(be: &mut PersistentBlockEntity, cleaner: &mut Cleaner<'_>) -> bool {
    let Some(mut nbt) = read_nbt(&be.nbt_data) else { return false };
    let mut changed = false;
    if let Some(name) = block_state_removed(&nbt, BECOMES_AIR, cleaner.names) {
        cleaner.note(&name);
        if let Some(tag) = nbt.get_mut(BECOMES_AIR) {
            *tag = NbtTag::String("minecraft:air".into()); // `insert` would add a second key, not replace it
        }
        changed = true;
    }
    changed |= cleaner.compound(&mut nbt, false).1;
    changed |= cleaner.bare_component(be.entity_type.as_ref(), &mut nbt);
    if changed {
        be.nbt_data = write_nbt(&nbt);
    }
    changed
}

/// The chunks of a region file: (table index, status, compressed bytes).
fn region_chunks(bytes: &[u8]) -> io::Result<Vec<(usize, ChunkStatus, &[u8])>> {
    let header = removal::read_header(bytes)?;
    let mut out = Vec::new();
    for (i, e) in header.entries.iter().enumerate().filter(|(_, e)| e.exists()) {
        let start = e.sector_offset as usize * SECTOR_SIZE;
        let data = bytes
            .get(start..start + e.size_bytes as usize)
            .ok_or_else(|| io::Error::other("a chunk's data is past the end of the file (damaged table)"))?;
        out.push((i, e.status, data));
    }
    Ok(out)
}

/// Converts a region file: changed chunks re-encoded, the rest copied byte for byte, packed from sector 3.
pub fn convert_region(bytes: &[u8], names: &Names, min_y: i32) -> io::Result<(Vec<u8>, Plan)> {
    let mut plan = Plan::default();
    let mut chunks = Vec::new();
    for (index, status, compressed) in region_chunks(bytes)? {
        let decoded = zstd::decode_all(compressed).ok();
        let mut chunk = decoded.as_deref().and_then(|d| wincode::deserialize::<PersistentChunk<'_>>(d).ok());
        let converted = chunk.as_mut().and_then(|c| convert_chunk(c, names, min_y));
        match (chunk, converted) {
            (Some(chunk), Some((piece, removed))) => {
                for (k, n) in removed {
                    *plan.removed.entry(k).or_default() += n;
                }
                plan.pieces.insert(index, piece);
                let data = wincode::serialize(&chunk).map_err(io::Error::other)?;
                chunks.push((index, status, zstd::encode_all(&data[..], 3)?));
            }
            // unchanged, damaged or unreadable: kept exactly as it was
            _ => chunks.push((index, status, compressed.to_vec())),
        }
    }
    Ok((removal::region_bytes(&chunks), plan))
}

/// Verifies a converted region file from its bytes on disk (removal.md §5, rules 1-5). Returns notes.
/// `r.<x>.<z>.srg` → its region coordinates ((0, 0) for a name that isn't one).
fn region_coords(file: &Path) -> (i32, i32) {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    let mut parts = name.strip_prefix("r.").and_then(|n| n.strip_suffix(".srg")).unwrap_or_default().split('.');
    let mut next = || parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (next(), next())
}

fn verify_region(old: &[u8], new: &[u8], plan: &Plan, names: &Names, min_y: i32, (rx, rz): (i32, i32)) -> Result<Vec<String>, String> {
    let old_chunks = region_chunks(old).map_err(|e| e.to_string())?;
    let new_chunks = region_chunks(new).map_err(|e| e.to_string())?;
    if old_chunks.len() != new_chunks.len() {
        return Err(format!("{} chunks became {}", old_chunks.len(), new_chunks.len()));
    }
    let mut notes = Vec::new();
    for ((index, status, old_bytes), (new_index, new_status, new_bytes)) in old_chunks.iter().zip(&new_chunks) {
        let at = |what: String| format!("chunk {index}: {what}");
        if index != new_index || status != new_status {
            return Err(at("its place or status changed".into()));
        }
        let Some(piece) = plan.pieces.get(index) else {
            // Rule 5: untouched chunks are byte for byte the same.
            if old_bytes != new_bytes {
                return Err(at("an unchanged chunk's bytes differ".into()));
            }
            continue;
        };
        let old_data = zstd::decode_all(*old_bytes).map_err(|e| at(e.to_string()))?;
        let old_chunk: PersistentChunk<'_> = wincode::deserialize(&old_data).map_err(|e| at(e.to_string()))?;
        let new_data = zstd::decode_all(*new_bytes).map_err(|e| at(format!("doesn't decompress: {e}")))?;
        let new_chunk: PersistentChunk<'_> = wincode::deserialize(&new_data).map_err(|e| at(format!("doesn't decode: {e}")))?;
        let (lx, lz) = crate::chunk_saver::RegionHeader::index_to_local(*index);
        let pos = ChunkPos::new(rx * 32 + lx as i32, rz * 32 + lz as i32);
        verify_chunk(&old_chunk, &new_chunk, piece, names, min_y, *status, pos).map_err(at)?;
        notes.extend(old_damage(&old_chunk, piece, names).into_iter().map(at));
    }
    Ok(notes)
}

fn verify_chunk(
    old: &PersistentChunk<'_>,
    new: &PersistentChunk<'_>,
    piece: &PiecePlan,
    names: &Names,
    min_y: i32,
    status: ChunkStatus,
    pos: ChunkPos,
) -> Result<(), String> {
    // Rule 1: no removed name is left.
    let mut left = BTreeMap::new();
    removal::scan_chunk(new, names, &mut left);
    if !left.is_empty() {
        return Err(format!("still names {left:?}"));
    }
    // Land of a removed biome is the vanilla one's, all other land as it was.
    let as_now = |b: &Identifier| names.biomes.get(&b.to_string()).map_or_else(|| b.to_string(), Clone::clone);
    if old.biomes.len() != new.biomes.len() || old.biomes.iter().zip(&new.biomes).any(|(o, n)| as_now(o) != n.to_string()) {
        return Err("another biome changed".into());
    }
    // Rule 2: raw counts.
    let stacks = |c: &PersistentChunk<'_>| -> usize {
        c.block_entities.iter().filter_map(|b| read_nbt(&b.nbt_data)).map(|n| count_compound(&n, names)).sum::<usize>()
            + c.entities.iter().map(|e| entity_stacks(e, names)).sum::<usize>()
    };
    let (old_stacks, new_stacks) = (stacks(old), stacks(new));
    if old_stacks != new_stacks + piece.stacks {
        return Err(format!("{old_stacks} stack(s) became {new_stacks}, but {} were taken out", piece.stacks));
    }
    let entities = |c: &PersistentChunk<'_>| c.entities.iter().map(entity_count).sum::<usize>();
    if entities(old) != entities(new) + piece.entities_removed {
        return Err(format!("{} entities became {}, but {} were taken out", entities(old), entities(new), piece.entities_removed));
    }
    if new.block_entities.len() != piece.kept_be.len() || new.entities.len() != piece.kept_entities.len() {
        return Err("the kept pieces don't match the plan".into());
    }
    // Rules 3 and 5: kept pieces.
    for (new_be, &(i, edited)) in new.block_entities.iter().zip(&piece.kept_be) {
        let old_be = &old.block_entities[i];
        if !edited {
            if old_be.nbt_data != new_be.nbt_data || (old_be.x, old_be.y, old_be.z) != (new_be.x, new_be.y, new_be.z) {
                return Err(format!("an unedited block entity at ({}, {}, {}) changed", new_be.x, new_be.y, new_be.z));
            }
            continue;
        }
        changed_stacks_decode(&old_be.nbt_data, &new_be.nbt_data, names)?;
    }
    for (new_e, &(i, edited)) in new.entities.iter().zip(&piece.kept_entities) {
        let old_e = &old.entities[i];
        if !edited {
            if wincode::serialize(old_e).ok() != wincode::serialize(new_e).ok() {
                return Err(format!("an unedited {} changed", new_e.entity_type));
            }
            continue;
        }
        entity_stacks_decode(with_uuid(old_e, new_e), new_e, names)?;
    }
    // Rule 4: the chunk loads, and each edited piece loads on its own.
    if super::load::unknown_names(new).is_empty() {
        let height = i32::try_from(new.sections.len()).map_err(|e| e.to_string())? * 16;
        let checked = super::load::check_names(new);
        let mut result = ChunkStorage::try_persistent_to_chunk(checked, pos, status, min_y, height, Weak::new());
        super::load::close_scope(&mut result);
        if let Err(e) = result {
            return Err(format!("doesn't load: {e}"));
        }
    }
    for (new_be, &(i, edited)) in new.block_entities.iter().zip(&piece.kept_be) {
        if !edited {
            continue;
        }
        let block_pos = steel_utils::BlockPos::new(pos.0.x * 16 + i32::from(new_be.x), i32::from(new_be.y), pos.0.y * 16 + i32::from(new_be.z));
        let state = state_at(new, min_y, new_be.x, i32::from(new_be.y), new_be.z);
        let old_state = state_at(old, min_y, new_be.x, i32::from(new_be.y), new_be.z);
        let loads = |be: &PersistentBlockEntity, state: Option<steel_utils::BlockStateId>| {
            state.is_some_and(|s| ChunkStorage::persistent_to_block_entity_at(be, block_pos, Weak::new(), s).is_some())
        };
        if !loads(new_be, state) && loads(&old.block_entities[i], old_state) {
            return Err(format!("the edited block entity at ({}, {}, {}) doesn't load", new_be.x, new_be.y, new_be.z));
        }
    }
    for (new_e, &(i, edited)) in new.entities.iter().zip(&piece.kept_entities) {
        if edited {
            entity_loads(with_uuid(&old.entities[i], new_e), new_e, pos)?;
        }
    }
    Ok(())
}

/// Old damage in a converted chunk's kept stacks: noted, never blocking.
fn old_damage(old: &PersistentChunk<'_>, piece: &PiecePlan, names: &Names) -> Vec<String> {
    let mut out = Vec::new();
    for &(i, edited) in &piece.kept_be {
        if edited && let Some(nbt) = read_nbt(&old.block_entities[i].nbt_data) {
            let bad = stacks_of(&nbt, names).into_iter().filter(|s| !is_removed_stack(s, names) && !decodes(s)).count();
            if bad > 0 {
                out.push(format!("{bad} stack(s) in a block entity were already unreadable (kept as they were)"));
            }
        }
    }
    out
}

/// The block state saved at a position of a chunk, if this server knows it.
fn state_at(c: &PersistentChunk<'_>, min_y: i32, x: u8, y: i32, z: u8) -> Option<steel_utils::BlockStateId> {
    let section = usize::try_from((y - min_y).div_euclid(16)).ok()?;
    let k = usize::from(x) + usize::from(z) * 16 + usize::try_from((y - min_y).rem_euclid(16)).ok()? * 256;
    let index = match c.sections.get(section)? {
        PersistentSection::Homogeneous { block_state, .. } => *block_state,
        PersistentSection::Heterogeneous { palette, bits_per_entry, block_data, .. } => {
            let local = super::removal::unpack_indices(block_data, *bits_per_entry).nth(k)?;
            *palette.get(local as usize)?
        }
    };
    let state = c.block_states.get(index as usize)?;
    REGISTRY.blocks.state_id_from_properties(&state.name, &state.properties)
}

/// The entity in the original that `new` was: the top one, or a rider of it whose mount is gone.
fn with_uuid<'e>(old: &'e PersistentEntity, new: &PersistentEntity) -> &'e PersistentEntity {
    find_uuid(old, new.uuid).unwrap_or(old)
}

fn find_uuid(e: &PersistentEntity, uuid: [u8; 16]) -> Option<&PersistentEntity> {
    if e.uuid == uuid { Some(e) } else { e.passengers.iter().find_map(|p| find_uuid(p, uuid)) }
}

fn entity_count(e: &PersistentEntity) -> usize {
    1 + e.passengers.iter().map(entity_count).sum::<usize>()
}

fn entity_stacks(e: &PersistentEntity, names: &Names) -> usize {
    read_nbt(&e.nbt_data).map_or(0, |n| count_compound(&n, names)) + e.passengers.iter().map(|p| entity_stacks(p, names)).sum::<usize>()
}

/// Every stack compound in a tree, nested ones too.
fn stacks_of(c: &NbtCompound, names: &Names) -> Vec<NbtCompound> {
    let mut out = Vec::new();
    fn walk(tag: &NbtTag, names: &Names, out: &mut Vec<NbtCompound>) {
        match tag {
            NbtTag::Compound(c) => {
                if is_stack(c, names) {
                    out.push(c.clone());
                }
                for (k, v) in c.iter() {
                    if !is_block_state_key(&k.to_str()) {
                        walk(v, names, out);
                    }
                }
            }
            NbtTag::List(NbtList::Compound(cs)) => cs.iter().for_each(|c| walk(&NbtTag::Compound(c.clone()), names, out)),
            NbtTag::List(NbtList::List(ls)) => {
                for l in ls {
                    walk(&NbtTag::List(l.clone()), names, out);
                }
            }
            _ => {}
        }
    }
    walk(&NbtTag::Compound(c.clone()), names, &mut out);
    out
}

/// Whether SteelMC decodes a stack.
fn decodes(stack: &NbtCompound) -> bool {
    let bytes = write_nbt(stack);
    let Ok(borrowed) = simdnbt::borrow::read_compound(&mut Cursor::new(bytes.as_slice())) else { return false };
    let view: simdnbt::borrow::NbtCompound<'_, '_> = (&borrowed).into();
    ItemStack::from_borrowed_compound(&view).is_some()
}

/// Rule 3: every stack in the new NBT that isn't byte for byte one of the original's (so it held something
/// removed: a cleaned holder set, a container that lost an entry) must decode.
fn changed_stacks_decode(old: &[u8], new: &[u8], names: &Names) -> Result<(), String> {
    let old: HashSet<Vec<u8>> = read_nbt(old).map(|n| stacks_of(&n, names).iter().map(write_nbt).collect()).unwrap_or_default();
    let Some(new) = read_nbt(new) else { return Err("its NBT doesn't parse".into()) };
    for s in stacks_of(&new, names) {
        if !old.contains(&write_nbt(&s)) && !decodes(&s) {
            let id = s.string("id").map(|i| i.to_str().into_owned()).unwrap_or_default();
            return Err(format!("an edited `{id}` stack doesn't decode"));
        }
    }
    Ok(())
}

fn entity_stacks_decode(old: &PersistentEntity, new: &PersistentEntity, names: &Names) -> Result<(), String> {
    changed_stacks_decode(&old.nbt_data, &new.nbt_data, names)?;
    for p in &new.passengers {
        if let Some(o) = old.passengers.iter().find(|o| o.uuid == p.uuid) {
            entity_stacks_decode(o, p, names)?;
        }
    }
    Ok(())
}

/// Rule 4 for an edited entity: it loads, unless SteelMC couldn't load the original either (a type with no
/// load factory, like a horse today: checked by rules 1-3 only).
fn entity_loads(old: &PersistentEntity, new: &PersistentEntity, pos: ChunkPos) -> Result<(), String> {
    let loads = |e: &PersistentEntity| ChunkStorage::persistent_to_entity_at_level(e, pos, &Weak::new()).is_some();
    if !loads(new) && loads(old) {
        return Err(format!("the edited {} doesn't load", new.entity_type));
    }
    for p in &new.passengers {
        if let Some(o) = old.passengers.iter().find(|o| o.uuid == p.uuid) {
            entity_loads(o, p, pos)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------
// Player files and stats.

/// Converts a player file: slots holding a removed stack go, the rest by the stack rule; the ridden vehicle
/// and ender pearls as chunk entities, but that a removed mount's other riders have nowhere else to go: the first becomes
/// what the player rides, with the others on it.
pub fn convert_player(bytes: &[u8], names: &Names) -> io::Result<(Vec<u8>, Plan)> {
    let mut file: PlayerDataFile = decode_player_file(bytes)?;
    let mut piece = PiecePlan::default();
    let mut cleaner = Cleaner::new(names);
    let mut index = 0;
    for slots in [&mut file.inventory, &mut file.ender_items] {
        let mut kept = Vec::with_capacity(slots.len());
        for mut slot in std::mem::take(slots) {
            let i = index;
            index += 1;
            let Some(mut nbt) = read_nbt(&slot.item_nbt) else {
                piece.kept_be.push((i, false));
                kept.push(slot);
                continue;
            };
            let (verdict, changed) = cleaner.compound(&mut nbt, false);
            if verdict == Verdict::Remove {
                cleaner.taking(&NbtTag::Compound(nbt));
                continue;
            }
            if changed {
                slot.item_nbt = write_nbt(&nbt);
            }
            piece.kept_be.push((i, changed));
            kept.push(slot);
        }
        *slots = kept;
    }
    if let Some(vehicle) = &mut file.root_vehicle {
        let mut freed = Vec::new();
        let gone = matches!(clean_entity(&mut vehicle.entity, &mut cleaner, &mut piece, &mut freed), EntityOutcome::Gone);
        if gone && freed.is_empty() {
            file.root_vehicle = None;
        } else {
            if gone {
                vehicle.entity = freed.remove(0);
            }
            vehicle.entity.passengers.append(&mut freed);
            if find_uuid(&vehicle.entity, vehicle.attach).is_none() {
                vehicle.attach = vehicle.entity.uuid;
            }
        }
    }
    let mut kept = Vec::with_capacity(file.ender_pearls.len());
    for mut pearl in std::mem::take(&mut file.ender_pearls) {
        let mut freed = Vec::new();
        if !matches!(clean_entity(&mut pearl.entity, &mut cleaner, &mut piece, &mut freed), EntityOutcome::Gone) {
            pearl.entity.passengers.append(&mut freed);
            kept.push(pearl);
        }
    }
    file.ender_pearls = kept;
    piece.stacks = cleaner.stacks;
    let mut plan = Plan { removed: cleaner.removed, ..Plan::default() };
    plan.pieces.insert(0, piece);
    Ok((encode_player_file(&file)?, plan))
}

/// What a player wears in extra slots (step9k.md), in every version of it.
pub fn convert_weld_player(bytes: &[u8], names: &Names) -> io::Result<(Vec<u8>, Plan)> {
    let mut entries = super::saved::decode_file(bytes)?;
    let mut piece = PiecePlan::default();
    let mut cleaner = Cleaner::new(names);
    let mut versions = entries.get(worn::KEY).map_or_else(|| Ok(Vec::new()), |b| worn::decode(b))?;
    let mut index = 0;
    for (_, placed) in &mut versions {
        placed.retain_mut(|(.., item)| {
            let i = index;
            index += 1;
            let Some(mut nbt) = read_nbt(item) else {
                piece.kept_be.push((i, false));
                return true;
            };
            let (verdict, changed) = cleaner.compound(&mut nbt, false);
            if verdict == Verdict::Remove {
                cleaner.taking(&NbtTag::Compound(nbt));
                return false;
            }
            if changed {
                *item = write_nbt(&nbt);
            }
            piece.kept_be.push((i, changed));
            true
        });
    }
    if versions.iter().all(|(_, placed)| placed.is_empty()) {
        entries.remove(worn::KEY);
    } else {
        entries.insert(worn::KEY.to_owned(), worn::encode(&versions)?);
    }
    piece.stacks = cleaner.stacks;
    let mut plan = Plan { removed: cleaner.removed, ..Plan::default() };
    plan.pieces.insert(0, piece);
    Ok((super::saved::encode_file(&entries)?, plan))
}

fn verify_weld_player(old: &[u8], new: &[u8], plan: &Plan, names: &Names) -> Result<Vec<String>, String> {
    let read = |bytes: &[u8]| -> io::Result<_> {
        let mut entries = super::saved::decode_file(bytes)?;
        let versions = entries.remove(worn::KEY).map_or_else(|| Ok(Vec::new()), |b| worn::decode(&b))?;
        Ok((entries, versions.into_iter().flat_map(|(_, placed)| placed).collect::<Vec<worn::Placed>>()))
    };
    let ((old_values, old), (new_values, new)) =
        (read(old).map_err(|e| e.to_string())?, read(new).map_err(|e| format!("doesn't decode: {e}"))?);
    let piece = &plan.pieces[&0];
    if old_values != new_values {
        return Err("what mods keep for the player changed".into());
    }
    let mut left = BTreeMap::new();
    let stacks = |all: &[worn::Placed]| all.iter().filter_map(|(.., i)| read_nbt(i)).map(|n| count_compound(&n, names)).sum::<usize>();
    new.iter().filter_map(|(.., i)| read_nbt(i)).for_each(|n| removal::walk_compound(&n, names, &mut left));
    if !left.is_empty() {
        return Err(format!("still names {left:?}"));
    }
    if stacks(&old) != stacks(&new) + piece.stacks {
        return Err(format!("{} worn stack(s) became {}, but {} were taken out", stacks(&old), stacks(&new), piece.stacks));
    }
    if new.len() != piece.kept_be.len() {
        return Err("the kept worn items don't match the plan".into());
    }
    for ((slot, n, item), &(i, edited)) in new.iter().zip(&piece.kept_be) {
        let before = &old[i];
        if (slot, n) != (&before.0, &before.1) {
            return Err(format!("the item worn as {} moved", before.0));
        }
        if edited {
            changed_stacks_decode(&before.2, item, names).map_err(|e| format!("worn as {slot}: {e}"))?;
        } else if *item != before.2 {
            return Err(format!("the unedited item worn as {slot} changed"));
        }
    }
    Ok(Vec::new())
}

fn player_entities(f: &PlayerDataFile) -> Vec<&PersistentEntity> {
    f.root_vehicle.iter().map(|v| &v.entity).chain(f.ender_pearls.iter().map(|p| &p.entity)).collect()
}

fn verify_player(old: &[u8], new: &[u8], plan: &Plan, names: &Names) -> Result<Vec<String>, String> {
    let old = decode_player_file(old).map_err(|e| e.to_string())?;
    let new = decode_player_file(new).map_err(|e| format!("doesn't decode: {e}"))?;
    let piece = &plan.pieces[&0];
    // Rule 1
    let mut left = BTreeMap::new();
    for slot in new.inventory.iter().chain(&new.ender_items) {
        if let Some(nbt) = read_nbt(&slot.item_nbt) {
            removal::walk_compound(&nbt, names, &mut left);
        }
    }
    for e in player_entities(&new) {
        removal::scan_entity(e, names, &mut left);
    }
    if !left.is_empty() {
        return Err(format!("still names {left:?}"));
    }
    // Rule 2
    let stacks = |f: &PlayerDataFile| -> usize {
        f.inventory.iter().chain(&f.ender_items).filter_map(|s| read_nbt(&s.item_nbt)).map(|n| count_compound(&n, names)).sum::<usize>()
            + player_entities(f).iter().map(|e| entity_stacks(e, names)).sum::<usize>()
    };
    if stacks(&old) != stacks(&new) + piece.stacks {
        return Err(format!("{} stack(s) became {}, but {} were taken out", stacks(&old), stacks(&new), piece.stacks));
    }
    // Rules 3 and 5, per slot
    let old_slots: Vec<_> = old.inventory.iter().chain(&old.ender_items).collect();
    let new_slots: Vec<_> = new.inventory.iter().chain(&new.ender_items).collect();
    if new_slots.len() != piece.kept_be.len() {
        return Err("the kept slots don't match the plan".into());
    }
    let mut notes = Vec::new();
    for (slot, &(i, edited)) in new_slots.iter().zip(&piece.kept_be) {
        let before = old_slots[i];
        if slot.slot != before.slot {
            return Err(format!("slot {} moved", before.slot));
        }
        if edited {
            changed_stacks_decode(&before.item_nbt, &slot.item_nbt, names).map_err(|e| format!("slot {}: {e}", slot.slot))?;
        } else if slot.item_nbt != before.item_nbt {
            return Err(format!("the unedited slot {} changed", slot.slot));
        } else if read_nbt(&slot.item_nbt).is_some_and(|n| !decodes(&n)) {
            notes.push(format!("slot {} was already unreadable (kept as it was)", slot.slot));
        }
    }
    // Rule 4 for the entities
    for e in player_entities(&new) {
        if let Some(o) = player_entities(&old).into_iter().find_map(|o| find_uuid(o, e.uuid)) {
            entity_stacks_decode(o, e, names)?;
            let pos = ChunkPos::new((e.pos[0] / 16.0).floor() as i32, (e.pos[2] / 16.0).floor() as i32);
            entity_loads(o, e, pos)?;
        }
    }
    Ok(notes)
}

/// Converts a stats file: every key naming removed content goes.
pub fn convert_stats(bytes: &[u8], names: &Names) -> io::Result<(Vec<u8>, Plan)> {
    let text = std::str::from_utf8(bytes).map_err(io::Error::other)?;
    let mut table: toml::Table = toml::from_str(text).map_err(io::Error::other)?;
    let mut plan = Plan::default();
    fn clean(at: &str, t: &mut toml::Table, names: &Names, removed: &mut BTreeMap<String, usize>) {
        t.retain(|k, _| {
            let gone = names.stat(at, k);
            if gone {
                *removed.entry(k.to_owned()).or_default() += 1;
            }
            !gone
        });
        for (k, v) in t.iter_mut() {
            if let toml::Value::Table(inner) = v {
                clean(k, inner, names, removed);
            }
        }
    }
    clean("", &mut table, names, &mut plan.removed);
    Ok((toml::to_string(&table).map_err(io::Error::other)?.into_bytes(), plan))
}

fn verify_stats(new: &[u8], names: &Names) -> Result<Vec<String>, String> {
    let text = std::str::from_utf8(new).map_err(|e| e.to_string())?;
    let table: toml::Table = toml::from_str(text).map_err(|e| format!("doesn't parse: {e}"))?;
    fn any(at: &str, t: &toml::Table, names: &Names) -> bool {
        t.iter().any(|(k, v)| names.stat(at, k) || matches!(v, toml::Value::Table(i) if any(k, i, names)))
    }
    if any("", &table, names) { Err("still names removed content".into()) } else { Ok(Vec::new()) }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
    use steel_registry::item_stack::ItemStack;
    use steel_registry::REGISTRY;
    use steel_utils::Identifier;

    use super::*;
    use crate::chunk_saver::{PersistentBlockEntity, PersistentBlockState, PersistentPoi, PersistentSection};
    use crate::mods::weld_api::removal::tests::{encode, entity, gems, gems_chunk, temp_save};
    use crate::mods::weld_api::removal::{default_region_dirs, region_bytes, scan};
    use crate::player::player_data::{PersistentEnderPearl, PersistentRootVehicle, PersistentSlot};
    use crate::test_support::{TestPlayerBuilder, fresh_test_world};

    fn compound(values: Vec<(&str, NbtTag)>) -> NbtCompound {
        NbtCompound::from_values(values.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    fn stack(id: &str, count: i32) -> NbtCompound {
        compound(vec![("id", NbtTag::String(id.into())), ("count", NbtTag::Int(count))])
    }

    fn nbt(bytes: &[u8]) -> NbtCompound {
        read_nbt(bytes).expect("NBT")
    }

    fn ids(list: &NbtList) -> Vec<String> {
        let NbtList::Compound(cs) = list else { return Vec::new() };
        cs.iter()
            .map(|c| {
                let c = c.compound("item").unwrap_or(c);
                c.string("id").map(|s| s.to_str().into_owned()).unwrap_or_default()
            })
            .collect()
    }

    /// The scan's chunk, with the ore placed in the world: at (5,1,5) under a block entity of its own and at
    /// (6,1,5) with a POI and a postprocessing entry; a real chest at (1,1,1) (with a bundle and an
    /// unreadable vanilla stack added) and a moving piston at (2,1,1); and an item entity holding a ruby.
    fn placed_chunk() -> PersistentChunk<'static> {
        let mut p = gems_chunk();
        let ore = p.block_states.iter().position(|s| s.name.to_string() == "example_gems:ruby_ore").unwrap() as u16;
        let chest = p.block_states.len() as u16;
        p.block_states.push(PersistentBlockState {
            name: Identifier::vanilla_static("chest"),
            properties: vec![("facing", "north"), ("type", "single"), ("waterlogged", "false")],
        });
        let piston = p.block_states.len() as u16;
        p.block_states.push(PersistentBlockState {
            name: Identifier::vanilla_static("moving_piston"),
            properties: vec![("facing", "north"), ("type", "normal")],
        });
        let at = |x: usize, y: usize, z: usize| x + z * 16 + y * 256;
        let mut cells = vec![0u32; 4096];
        cells[at(5, 1, 5)] = 1;
        cells[at(6, 1, 5)] = 1;
        cells[at(1, 1, 1)] = 2;
        cells[at(2, 1, 1)] = 3;
        let mut data = vec![0u64; 4096 / 32];
        for (k, v) in cells.iter().enumerate() {
            data[k / 32] |= u64::from(*v) << ((k % 32) * 2);
        }
        let biomes = match &p.sections[0] {
            PersistentSection::Homogeneous { biomes, .. } | PersistentSection::Heterogeneous { biomes, .. } => {
                wincode::deserialize(&wincode::serialize(biomes).unwrap()).unwrap()
            }
        };
        let air = match &p.sections[0] {
            PersistentSection::Homogeneous { block_state, .. } => *block_state,
            PersistentSection::Heterogeneous { .. } => unreachable!("an empty section"),
        };
        p.sections[0] = PersistentSection::Heterogeneous { palette: vec![air, ore, chest, piston], bits_per_entry: 2, block_data: data.into_boxed_slice(), biomes };
        // the chest gets a bundle holding a ruby and a diamond, and a stack SteelMC can't read (count 500)
        let mut chest_nbt = nbt(&p.block_entities[0].nbt_data);
        let Some(NbtTag::List(NbtList::Compound(items))) = chest_nbt.get_mut("Items") else { panic!() };
        let mut bundle = stack("minecraft:bundle", 1);
        bundle.insert(
            "components",
            NbtTag::Compound(compound(vec![(
                "minecraft:bundle_contents",
                NbtTag::List(NbtList::Compound(vec![stack("example_gems:ruby", 2), stack("minecraft:diamond", 1)])),
            )])),
        );
        bundle.insert("Slot", NbtTag::Byte(4));
        items.push(bundle);
        let mut bad = stack("minecraft:diamond", 500);
        bad.insert("Slot", NbtTag::Byte(5));
        items.push(bad);
        p.block_entities[0].nbt_data = write_nbt(&chest_nbt);
        // a block entity on the ore goes with it
        p.block_entities.push(PersistentBlockEntity {
            x: 5,
            y: 1,
            z: 5,
            entity_type: Some(Identifier::vanilla_static("chest")),
            nbt_data: write_nbt(&compound(vec![("Items", NbtTag::List(NbtList::Compound(vec![stack("minecraft:diamond", 1)])))])),
        });
        p.pois.push(PersistentPoi { x: 6, y: 1, z: 5, free_tickets: 1 });
        p.postprocessing = vec![vec![6 | (1 << 4) | (5 << 8), 1 | (1 << 4) | (1 << 8)]];
        p.entities.push(entity("item", &compound(vec![("Item", NbtTag::Compound(stack("example_gems:ruby", 1)))])));
        p
    }

    #[test]
    fn a_chunk_loses_exactly_the_removed_content() {
        crate::bootstrap::init_globals();
        let mut p = placed_chunk();
        let (plan, removed) = convert_chunk(&mut p, &gems(), 0).expect("it names removed content");
        // blocks: the palette entry is air, the sections are as they were
        assert!(p.block_states.iter().all(|s| s.name.to_string() != "example_gems:ruby_ore"));
        assert_eq!(removed["example_gems:ruby_ore"], 2 + 1 + 1 + 1 + 1 + 1 + 1, "2 blocks, tick, can_break, piston, falling block, arrow, passenger: {removed:?}");
        assert!(p.heightmaps.is_empty() && plan.blocks);
        assert!(p.block_ticks.is_empty());
        assert!(p.pois.is_empty());
        assert_eq!(p.postprocessing, vec![vec![1 | (1 << 4) | (1 << 8)]], "only the entry at the ore goes");
        // block entities: the one on the ore went; the chest and the piston stay
        assert_eq!(p.block_entities.len(), 2);
        let chest = nbt(&p.block_entities[0].nbt_data);
        let Some(NbtTag::List(items)) = chest.get("Items") else { panic!() };
        assert_eq!(ids(items), ["minecraft:diamond", "minecraft:shulker_box", "minecraft:iron_pickaxe", "minecraft:bundle", "minecraft:diamond"]);
        let NbtList::Compound(items) = items else { panic!() };
        let container = items[1].compound("components").unwrap().list("minecraft:container").unwrap();
        assert!(ids(&container.clone()).is_empty(), "the shulker box's ruby went");
        let can_break = items[2].compound("components").unwrap().compound("minecraft:can_break").unwrap();
        let blocks = can_break.list("blocks").unwrap();
        assert_eq!(blocks.strings().unwrap().iter().map(|s| s.to_str().into_owned()).collect::<Vec<_>>(), ["minecraft:stone"]);
        let bundle = items[3].compound("components").unwrap().list("minecraft:bundle_contents").unwrap();
        assert_eq!(ids(&bundle.clone()), ["minecraft:diamond"]);
        assert_eq!(items[4].int("count"), Some(500), "an unreadable stack is kept as it was");
        let piston = nbt(&p.block_entities[1].nbt_data);
        assert_eq!(piston.string("blockState").map(|s| s.to_str().into_owned()).as_deref(), Some("minecraft:air"));
        // entities: the falling block and the item went; the arrow, item frame and cow stay, the cow alone
        let kinds: Vec<String> = p.entities.iter().map(|e| e.entity_type.to_string()).collect();
        assert_eq!(kinds, ["minecraft:arrow", "minecraft:item_frame", "minecraft:cow"]);
        assert!(nbt(&p.entities[0].nbt_data).get("inBlockState").is_none());
        assert!(nbt(&p.entities[1].nbt_data).get("Item").is_none());
        assert!(p.entities[2].passengers.is_empty());
        assert_eq!(plan.entities_removed, 3, "the falling block, the passenger, the item");
        // nothing removed is left anywhere
        let mut left = BTreeMap::new();
        removal::scan_chunk(&p, &gems(), &mut left);
        assert!(left.is_empty(), "{left:?}");
    }

    /// Writes a region with the placed chunk and a clean one, scans it, converts it.
    fn converted_region(name: &str) -> (PathBuf, PathBuf, Result<Vec<Converted>, Vec<String>>) {
        let save = temp_save(name);
        let region = save.join("minecraft/worlds/overworld/region");
        fs::create_dir_all(&region).unwrap();
        let clean = {
            let mut c = gems_chunk();
            c.block_states.retain(|s| s.name.to_string() != "example_gems:ruby_ore");
            c.block_entities.clear();
            c.entities.clear();
            c.block_ticks.clear();
            c
        };
        let file = region.join("r.0.0.srg");
        fs::write(&file, region_bytes(&[(0, ChunkStatus::Full, encode(&placed_chunk())), (1, ChunkStatus::Full, encode(&clean))])).unwrap();
        let found = scan(&save, &default_region_dirs(&save).unwrap(), &gems()).unwrap();
        assert_eq!(found.affected.len(), 1);
        let worlds = [WorldDir { region, min_y: 0 }];
        (save, file.clone(), convert_all(&found, &worlds, &gems()))
    }

    #[test]
    fn a_region_converts_beside_its_original_and_verifies() {
        crate::bootstrap::init_globals();
        let (save, file, result) = converted_region("region");
        let before = fs::read(&file).unwrap();
        let done = result.unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].new, new_path(&file));
        assert_eq!(fs::read(&file).unwrap(), before, "the original isn't touched");
        assert!(done[0].notes.iter().any(|n| n.contains("already unreadable")), "{:?}", done[0].notes);
        // the new file: the clean chunk byte for byte, the converted one loads
        let new = fs::read(&done[0].new).unwrap();
        let old_chunks = region_chunks(&before).unwrap();
        let new_chunks = region_chunks(&new).unwrap();
        assert_eq!(old_chunks[1].2, new_chunks[1].2, "an unchanged chunk is copied byte for byte");
        let data = zstd::decode_all(new_chunks[0].2).unwrap();
        let chunk: PersistentChunk<'_> = wincode::deserialize(&data).unwrap();
        let loaded = ChunkStorage::try_persistent_to_chunk(&chunk, ChunkPos::new(0, 0), ChunkStatus::Full, 0, 16, Weak::new());
        assert!(loaded.is_ok(), "the converted chunk loads");
        // the scan finds nothing in the new file
        let mut left = BTreeMap::new();
        removal::scan_chunk(&chunk, &gems(), &mut left);
        assert!(left.is_empty());
        let _ = fs::remove_dir_all(save);
    }

    #[test]
    fn region_files_name_their_place() {
        assert_eq!(region_coords(Path::new("w/region/r.-2.5.srg")), (-2, 5));
        assert_eq!(region_coords(Path::new("w/region/other")), (0, 0));
    }

    #[test]
    fn a_failure_leaves_no_new_file() {
        crate::bootstrap::init_globals();
        let save = temp_save("failure");
        let file = removal::tests::write_gems_world(&save);
        let found = scan(&save, &default_region_dirs(&save).unwrap(), &gems()).unwrap();
        // no world configured for the region folder: its min_y is unknown, so it can't be converted
        let err = convert_all(&found, &[], &gems()).unwrap_err();
        assert!(err[0].contains("isn't configured"), "{err:?}");
        assert!(!new_path(&file).exists());
        let _ = fs::remove_dir_all(save);
    }

    /// The ruby golem is being removed.
    fn golem() -> Names {
        Names { entries: [(weld_names::Of::EntityType, "example_gems:ruby_golem".to_owned())].into(), ..Names::default() }
    }

    /// One of `kind`, told apart by its number, with riders.
    fn numbered(kind: &str, number: u8, nbt: &NbtCompound, passengers: Vec<PersistentEntity>) -> PersistentEntity {
        let entity_type = kind.parse().unwrap();
        PersistentEntity { entity_type, uuid: [number; 16], passengers, ..entity("pig", nbt) }
    }

    fn numbers(entities: &[PersistentEntity]) -> Vec<(u8, Vec<u8>)> {
        entities.iter().map(|e| (e.uuid[0], e.passengers.iter().map(|p| p.uuid[0]).collect())).collect()
    }

    /// Step 9j-1: land of a removed biome is the vanilla one it was a copy of, beside blocks of the same mod.
    #[test]
    fn a_removed_biome_becomes_its_copy() {
        crate::bootstrap::init_globals();
        let mut list = super::super::content::ContentList::current(super::super::registered().unwrap(), &[]);
        let gems = list.mods.get_mut("example_gems").unwrap();
        assert_eq!(gems.biomes.get("example_gems:ruby_grove").map(String::as_str), Some("minecraft:forest"));
        gems.biomes.insert("example_gems:gone".into(), "minecraft:birch_forest".into());
        gems.entries.get_mut("biome").unwrap().insert("example_gems:gone".into());
        let text = toml::to_string(&list).unwrap();
        assert_eq!(toml::from_str::<super::super::content::ContentList>(&text).unwrap(), list, "through the file");
        let now = super::super::content::ContentList::current(super::super::registered().unwrap(), &[]);
        let (removed, _) = list.split(&now, &Default::default());
        assert!(removed.messages().iter().any(|m| m.contains("biome `example_gems:gone`")), "{:?}", removed.messages());
        let mut names = Names::of(&removed);
        assert_eq!(names.biomes.get("example_gems:gone").map(String::as_str), Some("minecraft:birch_forest"));

        names.blocks = super::super::removal::tests::gems().blocks;
        let mut p = gems_chunk();
        let sections = p.biomes.len();
        p.biomes.push("example_gems:gone".parse().unwrap());
        p.biomes.push("example_gems:ruby_grove".parse().unwrap());
        let before = p.biomes.clone();
        let (_, counts) = convert_chunk(&mut p, &names, -64).expect("it's in there");
        assert_eq!(counts.get("example_gems:gone"), Some(&1));
        assert_eq!(p.biomes[sections..].iter().map(ToString::to_string).collect::<Vec<_>>(), ["minecraft:birch_forest", "example_gems:ruby_grove"]);
        assert_eq!(p.biomes[..sections], before[..sections]);
        assert!(p.block_states.iter().all(|s| !names.blocks.contains(&s.name.to_string())), "and its blocks");
    }

    /// Step 9i-5: a removed mob goes, alone; who rides it stays, and so does what it rode. Spawners, hives and eggs lose it.
    #[test]
    fn a_removed_mob_goes_wherever_it_is() {
        const GOLEM: &str = "example_gems:ruby_golem";
        crate::bootstrap::init_globals();
        let kind = |id: &str| NbtTag::Compound(compound(vec![("id", NbtTag::String(id.into()))]));
        let none = NbtCompound::new();
        let mut p = gems_chunk();
        p.block_ticks.clear();
        p.block_states.retain(|s| s.name.namespace == "minecraft");
        p.block_entities.clear();
        let carried = compound(vec![("item", NbtTag::Compound(stack("minecraft:diamond", 1)))]);
        p.entities = vec![
            numbered("minecraft:pig", 1, &none, vec![numbered(GOLEM, 2, &carried, vec![numbered("minecraft:cow", 3, &none, Vec::new())])]),
            numbered(GOLEM, 4, &none, vec![numbered("minecraft:sheep", 5, &none, Vec::new()), numbered(GOLEM, 6, &none, Vec::new())]),
            numbered("minecraft:pig", 7, &none, Vec::new()),
        ];
        let spawner = compound(vec![
            ("SpawnData", NbtTag::Compound(compound(vec![("entity", kind(GOLEM))]))),
            (
                "SpawnPotentials",
                NbtTag::List(NbtList::Compound(
                    [GOLEM, "minecraft:pig"].iter().map(|id| compound(vec![("data", NbtTag::Compound(compound(vec![("entity", kind(id))]))), ("weight", NbtTag::Int(1))])).collect(),
                )),
            ),
        ]);
        let bee = |id: &str| compound(vec![("entity_data", kind(id)), ("ticks_in_hive", NbtTag::Int(1)), ("min_ticks_in_hive", NbtTag::Int(2))]);
        let hive = compound(vec![("bees", NbtTag::List(NbtList::Compound(vec![bee(GOLEM), bee("minecraft:bee")])))]);
        let mut egg = stack("minecraft:pig_spawn_egg", 3);
        egg.insert("components", NbtTag::Compound(compound(vec![("minecraft:entity_data", kind(GOLEM))])));
        p.entities.push(entity("item", &compound(vec![("Item", NbtTag::Compound(egg))])));
        for (x, kind, nbt) in [(1, "mob_spawner", &spawner), (2, "beehive", &hive)] {
            p.block_entities.push(PersistentBlockEntity { x, y: 1, z: 1, entity_type: Some(Identifier::vanilla_static(kind)), nbt_data: write_nbt(nbt) });
        }
        let old = wincode::serialize(&p).unwrap();
        let old: PersistentChunk<'_> = wincode::deserialize(&old).unwrap();

        let (plan, removed) = convert_chunk(&mut p, &golem(), 0).expect("it's in there");
        assert_eq!(removed[GOLEM], 7, "three mobs, twice in the spawner, one in the hive, one in the egg");
        assert_eq!((plan.entities_removed, plan.stacks), (3, 1));
        assert_eq!(numbers(&p.entities), [(1, vec![]), (3, vec![]), (5, vec![]), (7, vec![]), (7, vec![])]);
        let spawner = nbt(&p.block_entities[0].nbt_data);
        assert!(spawner.get("SpawnData").is_none());
        assert_eq!(spawner.list("SpawnPotentials").unwrap().compounds().unwrap().len(), 1);
        assert_eq!(nbt(&p.block_entities[1].nbt_data).list("bees").unwrap().compounds().unwrap().len(), 1);
        let item = nbt(&p.entities[4].nbt_data);
        let egg = item.compound("Item").unwrap();
        assert_eq!((egg.string("id").unwrap().to_str(), egg.int("count")), ("minecraft:pig_spawn_egg".into(), Some(3)), "the egg stays, as its own again");
        verify_chunk(&old, &p, &plan, &golem(), 0, ChunkStatus::Features, ChunkPos::new(0, 0)).unwrap();
        // Another mod's removal leaves the golems alone.
        let copy = wincode::serialize(&old).unwrap();
        let mut again: PersistentChunk<'_> = wincode::deserialize(&copy).unwrap();
        assert!(convert_chunk(&mut again, &gems(), 0).is_none_or(|(plan, _)| plan.entities_removed == 0));
    }

    /// The same in a player's files: what they ride, and how many they killed.
    #[test]
    fn a_removed_mob_goes_from_players_files() {
        const GOLEM: &str = "example_gems:ruby_golem";
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("convert_riders");
        let player = TestPlayerBuilder::new(Arc::clone(&fixture.world), "Rider", 4107).build();
        let none = NbtCompound::new();
        let converted = |vehicle: PersistentEntity, attach: u8| {
            let mut data = crate::player::player_data::PersistentPlayerData::from_player(&player);
            data.root_vehicle = Some(PersistentRootVehicle { attach: [attach; 16], entity: vehicle });
            let old = encode_player_file(&PlayerDataFile::from_persistent(&data).unwrap()).unwrap();
            let (new, plan) = convert_player(&old, &golem()).unwrap();
            verify_player(&old, &new, &plan, &golem()).unwrap();
            let vehicle = decode_player_file(&new).unwrap().root_vehicle;
            vehicle.map(|v| (v.attach[0], numbers(&[v.entity]).remove(0)))
        };
        let pig = |n| numbered("minecraft:pig", n, &none, Vec::new());
        assert_eq!(converted(numbered(GOLEM, 1, &none, Vec::new()), 1), None);
        assert_eq!(converted(numbered(GOLEM, 1, &none, vec![pig(2), pig(3)]), 1), Some((2, (2, vec![3]))));
        assert_eq!(converted(numbered("minecraft:pig", 1, &none, vec![numbered(GOLEM, 2, &none, vec![pig(3)])]), 2), Some((1, (1, vec![3]))));

        let stats = "[\"minecraft:killed\"]\n\"example_gems:ruby_golem\" = 2\n\"minecraft:pig\" = 1\n[\"minecraft:used\"]\n\"example_gems:ruby_golem\" = 5\n";
        let (new, plan) = convert_stats(stats.as_bytes(), &golem()).unwrap();
        let text = String::from_utf8(new.clone()).unwrap();
        assert_eq!(plan.removed[GOLEM], 1);
        assert!(!text.contains("= 2") && text.contains("= 1") && text.contains("= 5"), "an item of that name keeps its count: {text}");
        verify_stats(&new, &golem()).unwrap();
        assert!(verify_stats(stats.as_bytes(), &golem()).is_err());
    }

    #[test]
    fn player_files_and_their_old_versions_convert() {
        crate::bootstrap::init_globals();
        let save = temp_save("convert-players");
        let fixture = fresh_test_world("convert_players");
        let player = TestPlayerBuilder::new(Arc::clone(&fixture.world), "Converter", 4106).build();
        let mut data = crate::player::player_data::PersistentPlayerData::from_player(&player);
        let ruby = REGISTRY.items.by_key(&Identifier::new("example_gems", "ruby")).unwrap();
        data.inventory.push(PersistentSlot { slot: 0, item: ItemStack::with_count(ruby, 5) });
        data.inventory.push(PersistentSlot { slot: 1, item: ItemStack::new(&steel_registry::vanilla_items::DIAMOND) });
        data.ender_items.push(PersistentSlot { slot: 0, item: ItemStack::new(ruby) });
        // a horse they ride, wearing a ruby (SteelMC can't load horses yet: checked by rules 1-3), and a pearl
        let horse = entity("horse", &compound(vec![("equipment", NbtTag::Compound(compound(vec![("body", NbtTag::Compound(stack("example_gems:ruby", 1)))])))]));
        data.root_vehicle = Some(PersistentRootVehicle { attach: horse.uuid, entity: horse });
        data.ender_pearls.push(PersistentEnderPearl { world: "minecraft:overworld".into(), entity: entity("ender_pearl", &NbtCompound::new()) });
        let bytes = encode_player_file(&PlayerDataFile::from_persistent(&data).unwrap()).unwrap();
        let dir = save.join("minecraft/players/data");
        fs::create_dir_all(&dir).unwrap();
        let uuid = player.gameprofile.id();
        fs::write(dir.join(format!("{uuid}")), &bytes).unwrap();
        fs::write(dir.join(format!("{uuid}.old")), &bytes).unwrap();
        let stats = save.join("minecraft/players/stats");
        fs::create_dir_all(&stats).unwrap();
        fs::write(stats.join(format!("{uuid}.toml")), "[\"minecraft:mined\"]\n\"example_gems:ruby_ore\" = 14\n\"minecraft:stone\" = 3\n").unwrap();

        let found = scan(&save, &[], &gems()).unwrap();
        assert_eq!(found.affected.len(), 3);
        let done = convert_all(&found, &[], &gems()).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(done.len(), 3);
        for c in &done {
            assert!(c.new.exists());
        }
        // the scan skips `.weld-new` files, and the new ones hold nothing removed
        for c in done.iter().filter(|c| c.kind == FileKind::PlayerData) {
            let file = decode_player_file(&fs::read(&c.new).unwrap()).unwrap();
            let ids: Vec<String> = file
                .inventory
                .iter()
                .chain(&file.ender_items)
                .map(|s| nbt(&s.item_nbt).string("id").unwrap().to_str().into_owned())
                .collect();
            assert_eq!(ids, ["minecraft:diamond"], "{}", c.new.display());
            let horse = &file.root_vehicle.as_ref().expect("the horse stays").entity;
            assert!(nbt(&horse.nbt_data).compound("equipment").unwrap().get("body").is_none());
            assert_eq!(file.ender_pearls.len(), 1);
        }
        let stats_new = done.iter().find(|c| c.kind == FileKind::PlayerStats).unwrap();
        let text = fs::read_to_string(&stats_new.new).unwrap();
        assert!(!text.contains("ruby_ore") && text.contains("minecraft:stone"), "{text}");
        let again = scan(&save, &[], &gems()).unwrap();
        assert_eq!(again.affected.len(), 3, "the originals still hold it; `.weld-new` files aren't scanned");
        let _ = fs::remove_dir_all(save);
    }
}
