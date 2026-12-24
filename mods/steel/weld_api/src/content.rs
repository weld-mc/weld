//! The content list and the start check (design, cross-cutting §3, points 1–2).
//!
//! `weld-content.toml`, at the save root, lists every mod that ever added content to this save, with
//! its blocks (and their properties and values), its items, and what each looks like to vanilla
//! clients. It's a union: nothing is taken out when a mod is missing for one start. Before any world
//! loads, the registry is compared with it, and the start stops cleanly on anything the save could
//! contain that this server no longer has. The list is written only after the check passes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use steel_registry::weld_names::Of;
use steel_utils::Identifier;

use super::Registered;
use super::migrate::Migrations;

/// The file's name, at the save root.
pub const FILE: &str = "weld-content.toml";

/// Names from registries other than blocks and items: what kind they are (`Of::word`, "enchantment") → the names.
pub type Entries = BTreeMap<String, BTreeSet<String>>;

/// Every name in it, with its kind.
pub fn each(entries: &Entries) -> impl Iterator<Item = (&str, &str)> {
    entries.iter().flat_map(|(kind, names)| names.iter().map(move |n| (kind.as_str(), n.as_str())))
}

/// What a save may contain from mods.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentList {
    #[serde(default)]
    pub mods: BTreeMap<String, ModContent>,
    /// Every mod's dimension that ever had a world in it (`dimensions::gone`): it stays when its mod goes, as its land does.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dimensions: BTreeMap<String, super::dimensions::gone::Lived>,
}

/// One mod's content.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModContent {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    #[serde(default)]
    pub blocks: BTreeMap<String, BlockContent>,
    #[serde(default)]
    pub items: BTreeMap<String, ItemContent>,
    /// What else items can name: enchantments, attributes, sounds and the like (step9g.md).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entries: Entries,
    /// Its biomes' vanilla ones: what land of them becomes when they're taken out.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub biomes: BTreeMap<String, String>,
    /// The vanilla blocks it keeps something in (`keep_in`): the blocks stay without it, what's in them goes.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub kept_in: BTreeSet<String>,
    /// It keeps values on items or creatures (`values`): they go with it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub values: bool,
    /// Folders still holding this mod's removed content that couldn't be converted (a damaged region; removal.md
    /// §1). Its names stay listed until a removal converts them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending: Vec<String>,
}

/// A block: its properties (name → every value) and its look-alike.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockContent {
    pub looks_like: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub properties: BTreeMap<String, Vec<String>>,
    /// It keeps items or numbers (`kept`): when it stops doing that, what's in it has to be asked about.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keeps: bool,
}

/// An item and its look-alike.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemContent {
    pub looks_like: String,
}

/// What a removal would take out of a world: per mod, the blocks and items this server no longer has.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Removed {
    pub mods: BTreeMap<String, RemovedMod>,
}

/// One mod's removed content.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct RemovedMod {
    pub version: String,
    /// The whole mod is gone (not installed), rather than some of its content.
    pub missing: bool,
    pub blocks: BTreeSet<String>,
    pub items: BTreeSet<String>,
    pub entries: Entries,
    /// The content list's vanilla biome for each of its own.
    pub biomes: BTreeMap<String, String>,
    /// Blocks that are still there but keep nothing any more: what was in them goes.
    pub unkept: BTreeSet<String>,
    /// The whole mod is gone, and it kept values on items or creatures.
    pub values: bool,
    /// The content list's pending folders for this mod (removal.md §1).
    pub pending: Vec<String>,
}

impl Removed {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.mods.is_empty()
    }

    /// Every removed block key.
    pub fn blocks(&self) -> impl Iterator<Item = &str> {
        self.mods.values().flat_map(|m| m.blocks.iter().map(String::as_str))
    }

    /// Every removed item key.
    pub fn items(&self) -> impl Iterator<Item = &str> {
        self.mods.values().flat_map(|m| m.items.iter().map(String::as_str))
    }

    /// Every other removed name, with its kind.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &str)> {
        self.mods.values().flat_map(|m| each(&m.entries))
    }

    /// Every removed biome, and the vanilla one it was a copy of.
    pub fn biomes(&self) -> impl Iterator<Item = (&str, &str)> {
        let word = Of::Biome.word();
        self.mods.values().flat_map(move |m| m.entries.get(word).into_iter().flatten().map(|b| (b.as_str(), m.biomes.get(b).map_or("minecraft:plains", String::as_str))))
    }

    /// Every block that stopped keeping things.
    pub fn unkept(&self) -> impl Iterator<Item = &str> {
        self.mods.values().flat_map(|m| m.unkept.iter().map(String::as_str))
    }

    /// One line per removed mod or piece of content, as the start check has always said them.
    #[must_use]
    pub fn messages(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (id, m) in &self.mods {
            if m.missing {
                let version = if m.version.is_empty() { String::new() } else { format!(" {}", m.version) };
                let values = if m.values { ", values on items and creatures" } else { "" };
                let kept = if m.unkept.is_empty() { String::new() } else { format!(", what it kept in {}", m.unkept.iter().map(String::as_str).collect::<Vec<_>>().join(", ")) };
                let others = match each(&m.entries).count() {
                    0 => String::new(),
                    n => format!(", {n} other(s)"),
                };
                out.push(format!(
                    "mod `{id}`{version} was removed, but this world was played with it ({} block(s), {} item(s){others}{kept}{values})",
                    m.blocks.len(),
                    m.items.len()
                ));
                continue;
            }
            out.extend(m.blocks.iter().map(|k| format!("block `{k}` (mod `{id}`) was removed")));
            out.extend(m.items.iter().map(|k| format!("item `{k}` (mod `{id}`) was removed")));
            out.extend(each(&m.entries).map(|(kind, k)| format!("{kind} `{k}` (mod `{id}`) was removed")));
            out.extend(m.unkept.iter().map(|k| format!("block `{k}` (mod `{id}`) doesn't keep items any more: the block stays, what's in it goes")));
        }
        out
    }
}

/// The list's entry for a mod, made with its version if it's new.
fn mod_entry<'l>(list: &'l mut ContentList, id: &str, versions: &[(&str, &str)]) -> &'l mut ModContent {
    list.mods.entry(id.to_owned()).or_insert_with(|| ModContent {
        version: versions.iter().find(|(m, _)| *m == id).map(|(_, v)| (*v).to_owned()).unwrap_or_default(),
        ..ModContent::default()
    })
}

impl ContentList {
    /// What this server registered. A mod's content is everything in its namespace.
    #[must_use]
    pub fn current(registered: &Registered, versions: &[(&str, &str)]) -> Self {
        let mut list = Self::default();
        for look in &registered.look_alikes {
            let key = look.modded.to_string();
            let m = mod_entry(&mut list, &look.modded.namespace, versions);
            match look.kind {
                super::Kind::Block => {
                    let block = registered.blocks.iter().find(|b| b.key == look.modded).expect("a registered block");
                    let properties = block
                        .properties
                        .iter()
                        .map(|p| {
                            (p.get_name().to_owned(), p.get_possible_value_names().iter().map(|v| (*v).to_owned()).collect())
                        })
                        .collect();
                    m.blocks.insert(key, BlockContent { looks_like: look.vanilla.to_string(), properties, keeps: registered.kept.contains_key(&steel_registry::RegistryEntry::id(*block)) });
                }
                super::Kind::Item => {
                    m.items.insert(key, ItemContent { looks_like: look.vanilla.to_string() });
                }
            }
        }
        for (of, key) in &registered.entries {
            mod_entry(&mut list, &key.namespace, versions).entries.entry(of.word().to_owned()).or_default().insert(key.to_string());
        }
        for biome in &registered.biomes.made {
            mod_entry(&mut list, biome.owner, versions).biomes.insert(biome.key.to_string(), biome.base.to_string());
        }
        for kept in registered.kept.iter().filter(|(id, _)| **id < registered.vanilla_blocks).map(|(_, k)| k) {
            mod_entry(&mut list, kept.owner(), versions).kept_in.insert(kept.key().to_string());
        }
        for id in &registered.valued {
            mod_entry(&mut list, id, versions).values = true;
        }
        list
    }

    /// Everything in either list; for anything in both, this server's (`now`) details win.
    #[must_use]
    pub fn union(&self, now: &Self) -> Self {
        let mut out = self.clone();
        for (id, m) in &now.mods {
            let o = out.mods.entry(id.clone()).or_default();
            if !m.version.is_empty() {
                o.version.clone_from(&m.version);
            }
            for (k, v) in &m.blocks {
                // Still set here only where items wait in a pending folder: a removal clears it (`drop_removed`).
                let kept = o.blocks.get(k).is_some_and(|b| b.keeps);
                o.blocks.insert(k.clone(), BlockContent { keeps: v.keeps || kept, ..v.clone() });
            }
            o.items.extend(m.items.iter().map(|(k, v)| (k.clone(), v.clone())));
            for (kind, names) in &m.entries {
                o.entries.entry(kind.clone()).or_default().extend(names.iter().cloned());
            }
            let valued = o.values;
            o.values |= m.values;
            let all_kept = o.kept_in.is_subset(&m.kept_in);
            o.kept_in.extend(m.kept_in.iter().cloned());
            o.biomes.extend(m.biomes.iter().map(|(k, v)| (k.clone(), v.clone())));
            // a pending removal whose names are all registered again is over (removal.md §1)
            if (m.values || !valued) && all_kept && o.blocks.iter().all(|(k, b)| m.blocks.get(k).is_some_and(|now| now.keeps || !b.keeps)) && o.items.keys().all(|k| m.items.contains_key(k)) && o.entries.iter().all(|(kind, names)| m.entries.get(kind).is_some_and(|now| names.is_subset(now))) {
                o.pending.clear();
            }
        }
        out
    }

    /// After a removal (removal.md §6.5): its names leave the list, a missing mod's entry with them. When some
    /// folders still hold them (`pending`), the names stay, with those folders noted.
    pub fn drop_removed(&mut self, removed: &[super::swap::MarkMod], pending: &[String]) {
        for m in removed {
            let Some(entry) = self.mods.get_mut(&m.id) else { continue };
            if !pending.is_empty() {
                for folder in pending {
                    if !entry.pending.contains(folder) {
                        entry.pending.push(folder.clone());
                    }
                }
                continue;
            }
            if m.missing {
                self.mods.remove(&m.id);
                continue;
            }
            for b in &m.blocks {
                entry.blocks.remove(b);
            }
            for i in &m.items {
                entry.items.remove(i);
            }
            for (kind, names) in &m.entries {
                if let Some(listed) = entry.entries.get_mut(kind) {
                    listed.retain(|n| !names.contains(n));
                }
            }
            entry.entries.retain(|_, names| !names.is_empty());
            let left = entry.entries.get(Of::Biome.word()).cloned().unwrap_or_default();
            entry.biomes.retain(|b, _| left.contains(b));
            for b in &m.unkept {
                entry.kept_in.remove(b);
                if let Some(block) = entry.blocks.get_mut(b) {
                    block.keeps = false;
                }
            }
            entry.pending.clear();
        }
    }

    /// What the save has (`self`) that this server (`now`) can't load, after `migrations` (renamed
    /// blocks, added properties with a default). Empty means the start may go on.
    #[must_use]
    pub fn problems(&self, now: &Self, migrations: &Migrations) -> Vec<String> {
        let (removed, mut out) = self.split(now, migrations);
        out.splice(0..0, removed.messages());
        out
    }

    /// The problems, split (design, removal.md §1): what a removal can take out of the world (blocks and items
    /// this server no longer has), and the rest (lost properties or values, an added property without a
    /// default), which no removal fixes.
    #[must_use]
    pub fn split(&self, now: &Self, migrations: &Migrations) -> (Removed, Vec<String>) {
        let mut removed = Removed::default();
        let mut out = Vec::new();
        // Another mod may keep something in the same block now: that takes over what it can.
        let still = |b: &&String| !now.mods.values().any(|m| m.kept_in.contains(*b));
        for (id, saved) in &self.mods {
            let Some(current) = now.mods.get(id) else {
                removed.mods.insert(
                    id.clone(),
                    RemovedMod {
                        version: saved.version.clone(),
                        missing: true,
                        blocks: saved.blocks.keys().cloned().collect(),
                        items: saved.items.keys().cloned().collect(),
                        entries: saved.entries.clone(),
                        biomes: saved.biomes.clone(),
                        unkept: saved.kept_in.iter().filter(still).cloned().collect(),
                        values: saved.values,
                        pending: saved.pending.clone(),
                    },
                );
                continue;
            };
            let mut gone = RemovedMod { version: saved.version.clone(), pending: saved.pending.clone(), biomes: saved.biomes.clone(), unkept: saved.kept_in.iter().filter(still).cloned().collect(), ..RemovedMod::default() };
            for (key, block) in &saved.blocks {
                let now_key = key.parse().map(|k: Identifier| migrations.renamed(&k).to_string()).unwrap_or_else(|_| key.clone());
                let Some(now_block) = current.blocks.get(&now_key) else {
                    gone.blocks.insert(key.clone());
                    continue;
                };
                if block.keeps && !now_block.keeps {
                    gone.unkept.insert(key.clone());
                }
                let defaults: Vec<String> = now_key
                    .parse::<Identifier>()
                    .map(|k| migrations.defaults_for(&k).map(|(p, _)| p.to_owned()).collect())
                    .unwrap_or_default();
                // A state that's gone or new loads as the usual one (`migrate::Forgiving`).
                if now_key.parse::<Identifier>().is_ok_and(|k| migrations.forgiving.iter().any(|f| f.block == k)) {
                    continue;
                }
                for (property, values) in &block.properties {
                    let Some(now_values) = now_block.properties.get(property) else {
                        out.push(format!("block `{key}` lost its property `{property}`"));
                        continue;
                    };
                    for value in values.iter().filter(|v| !now_values.contains(v)) {
                        out.push(format!("block `{key}`'s property `{property}` lost its value `{value}`"));
                    }
                }
                for property in now_block
                    .properties
                    .keys()
                    .filter(|p| !block.properties.contains_key(*p) && !defaults.contains(*p))
                {
                    out.push(format!(
                        "block `{now_key}` gained the property `{property}`: blocks saved without it can't load \
                         (its mod can give old saves a default with `migrate_property`)"
                    ));
                }
            }
            gone.items.extend(saved.items.keys().filter(|k| !current.items.contains_key(*k) && !migrations.items.iter().any(|(old, _)| old.to_string() == **k)).cloned());
            for (kind, name) in each(&saved.entries) {
                let renamed = Of::by_word(kind).is_some_and(|of| migrations.entry_renamed(of, name));
                if !renamed && !current.entries.get(kind).is_some_and(|now| now.contains(name)) {
                    gone.entries.entry(kind.to_owned()).or_default().insert(name.to_owned());
                }
            }
            if !gone.entries.is_empty() || !gone.blocks.is_empty() || !gone.items.is_empty() || !gone.unkept.is_empty() {
                removed.mods.insert(id.clone(), gone);
            }
        }
        (removed, out)
    }

    /// Reads the list; a missing file is an empty list.
    pub fn read(path: &Path) -> Result<Self, String> {
        match fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{} can't be read: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{} can't be read: {e}", path.display())),
        }
    }

    /// Writes the list (through a temporary file, so a crash can't leave half a list).
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let text = format!(
            "# Written by Weld: every mod content this save may contain. Don't edit it by hand unless\n\
             # you know the world has none of an entry's content left (back the save up first).\n\n{}",
            toml::to_string_pretty(self).map_err(|e| e.to_string())?
        );
        // A new server's save folder doesn't exist yet when the list is first written.
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        }
        // synced, then renamed (removal.md §6: a crash leaves the old list or the new one)
        super::swap::write_atomic(path, text.as_bytes()).map_err(|e| format!("can't write {}: {e}", path.display()))
    }
}

/// The start's message when the world can't be loaded with these mods.
#[must_use]
pub fn stop_message(problems: &[String], path: &Path) -> String {
    let mut message = String::from("Weld: this world can't be loaded with these mods:\n");
    for p in problems {
        let _ = writeln!(message, "  - {p}");
    }
    let _ = write!(
        message,
        "Re-add what's missing. A lost property or value can't be removed from a world; a missing mod's blocks and \
         items can, at the start (missing_mods in config/weld/weld_api.toml). The list is {}.",
        path.display()
    );
    message
}

/// Compares the save at `save_root` with this server's content; on success, writes the updated list.
pub fn check(save_root: &Path, registered: &Registered, versions: &[(&str, &str)]) -> Result<(), String> {
    let path = save_root.join(FILE);
    let saved = ContentList::read(&path)?;
    let now = ContentList::current(registered, versions);
    let problems = saved.problems(&now, &registered.migrations);
    if !problems.is_empty() {
        return Err(stop_message(&problems, &path));
    }
    let merged = saved.union(&now);
    if merged != saved {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| format!("can't create {}: {e}", dir.display()))?;
        }
        merged.write(&path)?;
    }
    Ok(())
}

/// The save root, captured when the server resolves its worlds (see the hooks in `weld_api`).
pub(super) static SAVE_ROOT: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(test)]
mod tests {
    use super::{BlockContent, ContentList, ItemContent, Migrations, ModContent};

    /// A new server's first start: the save folder doesn't exist yet (SteelMC's server tests start this way).
    #[test]
    fn the_list_is_written_into_a_save_folder_that_doesnt_exist_yet() {
        let root = std::env::temp_dir().join(format!("weld-content-new-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let path = root.join("saves").join("weld-content.toml");
        gems(&[]).write(&path).unwrap();
        assert_eq!(ContentList::read(&path).unwrap(), gems(&[]));
        let _ = std::fs::remove_dir_all(&root);
    }

    fn gems(properties: &[(&str, &[&str])]) -> ContentList {
        let mut m = ModContent { version: "0.1.0".into(), ..ModContent::default() };
        m.blocks.insert(
            "gems:ruby_ore".into(),
            BlockContent {
                looks_like: "minecraft:redstone_ore".into(),
                properties: properties.iter().map(|(p, v)| ((*p).into(), v.iter().map(|s| (*s).into()).collect())).collect(),
                keeps: false,
            },
        );
        m.items.insert("gems:ruby".into(), ItemContent { looks_like: "minecraft:emerald".into() });
        let mut list = ContentList::default();
        list.mods.insert("gems".into(), m);
        list
    }

    #[test]
    fn the_same_content_has_no_problems_and_round_trips() {
        let list = gems(&[("lit", &["true", "false"])]);
        assert!(list.problems(&list, &Migrations::default()).is_empty());
        let dir = std::env::temp_dir().join(format!("weld-content-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(super::FILE);
        list.write(&path).unwrap();
        assert_eq!(ContentList::read(&path).unwrap(), list);
        assert_eq!(ContentList::read(&dir.join("missing.toml")).unwrap(), ContentList::default());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// removal.md §1: only missing blocks and items can be removed from a world; a lost property can't.
    #[test]
    fn the_problems_split_into_removable_and_not() {
        let saved = gems(&[("lit", &["true", "false"])]);
        let (removed, other) = saved.split(&ContentList::default(), &Migrations::default());
        assert!(other.is_empty());
        let m = &removed.mods["gems"];
        assert!(m.missing);
        assert_eq!((removed.blocks().collect::<Vec<_>>(), removed.items().collect::<Vec<_>>()), (vec!["gems:ruby_ore"], vec!["gems:ruby"]));

        let mut no_item = saved.clone();
        no_item.mods.get_mut("gems").unwrap().items.clear();
        let (removed, other) = saved.split(&no_item, &Migrations::default());
        assert!(other.is_empty() && !removed.mods["gems"].missing);
        assert_eq!(removed.items().collect::<Vec<_>>(), ["gems:ruby"]);
        assert_eq!(removed.blocks().count(), 0);

        let (removed, other) = saved.split(&gems(&[("lit", &["true"])]), &Migrations::default());
        assert!(removed.is_empty(), "a lost value isn't a removal");
        assert_eq!(other.len(), 1);
    }

    /// step9f.md, "Data lifecycle": a block that stops keeping things is asked about, once.
    #[test]
    fn a_block_that_stops_keeping_items_is_a_removal_of_whats_in_it() {
        let now = gems(&[]);
        let mut saved = now.clone();
        saved.mods.get_mut("gems").unwrap().blocks.get_mut("gems:ruby_ore").unwrap().keeps = true;
        assert!(now.split(&saved, &Migrations::default()).0.is_empty(), "starting to keep things is fine");
        let (removed, other) = saved.split(&now, &Migrations::default());
        assert!(other.is_empty());
        assert_eq!((removed.unkept().collect::<Vec<_>>(), removed.blocks().count(), removed.items().count()), (vec!["gems:ruby_ore"], 0, 0));
        assert!(removed.messages()[0].contains("doesn't keep items any more"));

        let mark = [super::super::swap::MarkMod {
            id: "gems".into(),
            missing: false,
            blocks: Vec::new(),
            items: Vec::new(),
            entries: Default::default(),
            unkept: vec!["gems:ruby_ore".into()],
        }];
        let folder = ["minecraft/worlds/old".to_owned()];
        let mut waiting = saved.clone();
        waiting.drop_removed(&mark, &folder);
        let waiting = waiting.union(&now);
        assert_eq!((waiting.split(&now, &Migrations::default()).0.unkept().count(), &waiting.mods["gems"].pending[..]), (1, &folder[..]));
        saved.drop_removed(&mark, &[]);
        assert_eq!(saved, now, "asked once");
    }

    /// step9m.md §4: the block is vanilla's, so nothing else tells that a mod's items are in it.
    #[test]
    fn what_a_mod_kept_in_a_vanilla_block_is_asked_about() {
        let mut saved = gems(&[]);
        saved.mods.get_mut("gems").unwrap().kept_in.insert("minecraft:bookshelf".into());
        let unkept = |now: &ContentList| saved.split(now, &Migrations::default()).0.unkept().map(str::to_owned).collect::<Vec<_>>();
        assert!(unkept(&saved).is_empty());
        assert_eq!(unkept(&gems(&[])), ["minecraft:bookshelf"], "the mod keeps nothing in it any more");
        assert_eq!(unkept(&ContentList::default()), ["minecraft:bookshelf"], "the mod is gone");
        assert!(saved.problems(&ContentList::default(), &Migrations::default())[0].contains("what it kept in minecraft:bookshelf"));
        let other = ContentList { mods: [("other".to_owned(), ModContent { kept_in: ["minecraft:bookshelf".to_owned()].into(), ..ModContent::default() })].into(), ..ContentList::default() };
        assert!(unkept(&other).is_empty(), "another mod took it over");

        let text = toml::to_string(&saved).unwrap();
        assert_eq!(toml::from_str::<ContentList>(&text).unwrap(), saved);
        let mark = [super::super::swap::MarkMod { id: "gems".into(), missing: false, blocks: Vec::new(), items: Vec::new(), entries: Default::default(), unkept: vec!["minecraft:bookshelf".into()] }];
        saved.drop_removed(&mark, &[]);
        assert_eq!(saved, gems(&[]), "asked once");
    }

    #[test]
    fn removals_and_added_properties_are_problems() {
        let saved = gems(&[("lit", &["true", "false"])]);
        assert_eq!(saved.problems(&ContentList::default(), &Migrations::default()).len(), 1, "a removed mod is one problem");
        assert!(saved.problems(&ContentList::default(), &Migrations::default())[0].contains("mod `gems` 0.1.0 was removed"));

        let mut no_item = saved.clone();
        no_item.mods.get_mut("gems").unwrap().items.clear();
        assert_eq!(saved.problems(&no_item, &Migrations::default()), ["item `gems:ruby` (mod `gems`) was removed"]);

        let fewer_values = gems(&[("lit", &["true"])]);
        assert_eq!(saved.problems(&fewer_values, &Migrations::default()), ["block `gems:ruby_ore`'s property `lit` lost its value `false`"]);

        let no_property = gems(&[]);
        assert_eq!(saved.problems(&no_property, &Migrations::default()), ["block `gems:ruby_ore` lost its property `lit`"]);

        let added = gems(&[("lit", &["true", "false"]), ("facing", &["north"])]);
        let problems = saved.problems(&added, &Migrations::default());
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("gained the property `facing`"));
    }

    #[test]
    fn migrations_cover_a_rename_and_an_added_property() {
        let saved = gems(&[]);
        let mut now = gems(&[("lit", &["true", "false"])]);
        let m = now.mods.get_mut("gems").unwrap();
        let ore = m.blocks.remove("gems:ruby_ore").unwrap();
        m.blocks.insert("gems:ruby_lamp".into(), ore);
        assert_eq!(saved.problems(&now, &Migrations::default()).len(), 1, "without migrations: the block was removed");

        let rename_only = Migrations { renames: vec![("gems:ruby_ore".parse().unwrap(), "gems:ruby_lamp".parse().unwrap())], ..Migrations::default() };
        let p = saved.problems(&now, &rename_only);
        assert!(p.len() == 1 && p[0].contains("`gems:ruby_lamp` gained the property `lit`"), "{p:?}");

        let both = Migrations {
            defaults: vec![("gems:ruby_lamp".parse().unwrap(), "lit".into(), "false".into())],
            ..rename_only
        };
        assert!(saved.problems(&now, &both).is_empty());
    }

    #[test]
    fn adding_content_is_fine_and_the_list_is_a_union() {
        let saved = gems(&[]);
        let mut more = saved.clone();
        more.mods.get_mut("gems").unwrap().items.insert("gems:sapphire".into(), ItemContent { looks_like: "minecraft:diamond".into() });
        more.mods.insert("other".into(), ModContent::default());
        assert!(saved.problems(&more, &Migrations::default()).is_empty(), "added content is fine");

        // a mod missing for one start isn't forgotten
        let merged = more.union(&ContentList::default());
        assert!(merged.mods.contains_key("gems") && merged.mods.contains_key("other"));
        assert!(!merged.problems(&ContentList::default(), &Migrations::default()).is_empty());
    }

    #[test]
    fn the_check_writes_the_list_only_when_it_passes() {
        let dir = std::env::temp_dir().join(format!("weld-content-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let registered = super::super::Registered::default();
        super::check(&dir, &registered, &[]).expect("an empty save and no mods pass");
        assert!(!dir.join(super::FILE).exists(), "nothing to record, nothing written");

        std::fs::create_dir_all(&dir).unwrap();
        gems(&[]).write(&dir.join(super::FILE)).unwrap();
        let before = std::fs::read(dir.join(super::FILE)).unwrap();
        let err = super::check(&dir, &registered, &[]).unwrap_err();
        assert!(err.contains("mod `gems` 0.1.0 was removed"), "{err}");
        assert_eq!(std::fs::read(dir.join(super::FILE)).unwrap(), before, "a failed check leaves the list as it was");
        let _ = std::fs::remove_dir_all(dir);
    }
}
