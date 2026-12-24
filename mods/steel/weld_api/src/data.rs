//! Mods' data files (api.md 9a): `data/<namespace>/...` in Fabric's layout and vanilla 26.3's formats, read
//! once at start inside the registration window. Woven mods' files are embedded by the weave (`DATA`); packages
//! carry theirs. Vanilla's own tag files (`tags::VANILLA_DATA`, embedded by the build-script insert) are read by the same code, as the base of the tag graph.
//!
//! Tags (`tags`, 9a-1), recipes (`recipes`, 9a-2) and block loot tables with their predicates (`loot`, 9a-3). Every mistake goes to the registrar's errors with
//! the mod and the file named, so one start lists them all.

pub mod advancements;
pub mod conditions;
pub(crate) mod components;
pub(crate) mod decor;
pub(crate) mod enchantments;
pub mod entries;
pub(crate) mod features;
pub mod loot;
pub mod recipes;
pub(crate) mod structures;
pub mod tags;

use std::borrow::Cow;

use steel_registry::weld_names::Of;

use super::Registrar;

/// One data file of a mod.
pub(crate) struct DataFile {
    pub owner: &'static str,
    /// `data/<namespace>/...`.
    pub path: String,
    pub bytes: Cow<'static, [u8]>,
    /// A package built before data files were read (weld_api 0.1.12 or older): a file Weld doesn't handle is a
    /// warning, not an error, so a package that loaded before still loads (api.md 9a, bug D19).
    pub lenient: bool,
}

/// What a data file is, by its path.
#[derive(Debug, PartialEq)]
pub(crate) enum Kind {
    /// `data/<ns>/tags/<folder>/<path>.json`: the tag `<ns>:<path>` of a tagged registry.
    Tag { folder: &'static str, tag: String },
    /// `data/<ns>/recipe/<path>.json`: the recipe `<ns>:<path>`.
    Recipe { key: String },
    /// `data/<ns>/loot_table/<path>.json`: the loot table `<ns>:<path>`.
    LootTable { key: String },
    /// `data/<ns>/<enchantment, damage_type, trim_material, ..>/<path>.json`: an entry of that registry.
    Entry { of: Of, key: String },
    /// `data/<ns>/structure/<path>.nbt`: what a structure block saves.
    Template { key: String },
    /// `data/<ns>/worldgen/<feature, placed_feature, processor_list, template_pool, structure, structure_set>/<path>.json`.
    World { folder: World, key: String },
    /// `data/<ns>/advancement/<path>.json`: the advancement `<ns>:<path>`.
    Advancement { key: String },
    /// `data/<ns>/predicate/<path>.json`: the predicate `<ns>:<path>`, which loot tables and advancements may name.
    Predicate { key: String },
}

/// The folders under `worldgen/` that are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum World {
    Biome,
    Feature,
    PlacedFeature,
    ProcessorList,
    TemplatePool,
    Structure,
    StructureSet,
}

impl World {
    /// What one file is, in messages.
    pub(crate) const fn word(self) -> &'static str {
        match self {
            Self::Biome => "biome",
            Self::Feature => "feature",
            Self::PlacedFeature => "placed feature",
            Self::ProcessorList => "processor list",
            Self::TemplatePool => "template pool",
            Self::Structure => "structure",
            Self::StructureSet => "structure set",
        }
    }
}

/// The patch of weld_api from which packages' data files are read.
pub(crate) const DATA_PATCH: u32 = 13;

/// Every data file of the mods that registered, in load order: the woven mods' (`woven`), then the packages'.
pub(crate) fn files(reg: &mut Registrar<'_>, woven: &[&str]) -> Vec<DataFile> {
    let mut out: Vec<DataFile> = crate::mods::DATA
        .iter()
        .filter(|(owner, _, _)| woven.contains(owner))
        .map(|&(owner, path, bytes)| DataFile { owner, path: path.to_owned(), bytes: Cow::Borrowed(bytes), lenient: false })
        .collect();
    for p in &mut reg.out.packages {
        let lenient = p.api_patch() < DATA_PATCH;
        out.extend(std::mem::take(&mut p.data).into_iter().map(|(path, bytes)| DataFile {
            owner: p.id,
            path,
            bytes: Cow::Owned(bytes),
            lenient,
        }));
    }
    out
}

/// Reads the tag files among `files` into the registrar's tag graph (recipes are read after the late pass).
pub(crate) fn read_tags(reg: &mut Registrar<'_>, files: &[DataFile]) {
    let mods: Vec<&str> = reg.out.mods.clone();
    for f in files {
        let fail = |reg: &mut Registrar<'_>, why: String| {
            if f.lenient {
                log::warn!("[Weld API] mod `{}`: {}: {why} (skipped: the package predates data files)", f.owner, f.path);
            } else {
                reg.errors.push(format!("mod `{}`: {}: {why}", f.owner, f.path));
            }
        };
        let kind = match classify(&f.path) {
            Ok(k) => k,
            Err(why) => {
                fail(reg, why);
                continue;
            }
        };
        let Kind::Tag { folder, tag } = kind else { continue };
        let mut ctx = conditions::Ctx { mods: &mods, registry: &*reg.registry, tags_ready: false, warnings: Vec::new() };
        let read = tags::read_file(f.owner, &f.path, &f.bytes, Some(&mut ctx));
        for w in ctx.warnings {
            log::warn!("[Weld API] mod `{}`: {}: {w}", f.owner, f.path);
        }
        match read {
            Ok(Some(source)) => reg.tags.add(folder, tag, source),
            Ok(None) => log::info!("[Weld API] mod `{}`: {}: skipped, its load conditions aren't met", f.owner, f.path),
            Err(why) => fail(reg, why),
        }
    }
}

/// What a file is, from its path, or why Weld doesn't read it.
pub(crate) fn classify(path: &str) -> Result<Kind, String> {
    let Some(rest) = path.strip_prefix("data/") else { return Err("not under data/".into()) };
    let Some((ns, rest)) = rest.split_once('/') else { return Err("must be under a namespace (data/<namespace>/...)".into()) };
    if ns.is_empty() || !ns.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.')) {
        return Err(format!("\"{ns}\" is not a valid namespace (a-z, 0-9, _, - and .)"));
    }
    let (kind, inner) = rest.split_once('/').unwrap_or((rest, ""));
    match kind {
        "tags" => {
            let (folder, name) = match inner.split_once('/') {
                Some(("worldgen", more)) => {
                    let (sub, name) = more.split_once('/').unwrap_or((more, ""));
                    (format!("worldgen/{sub}"), name)
                }
                Some((folder, name)) => (folder.to_owned(), name),
                None => (inner.to_owned(), ""),
            };
            let Some(&folder) = tags::FOLDERS.iter().find(|f| **f == folder) else {
                return Err(format!("tags for `{folder}` aren't supported (the server keeps no tags there)"));
            };
            let Some(name) = name.strip_suffix(".json") else { return Err("a tag file must be a .json file".into()) };
            if name.is_empty() || !name.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/')) {
                return Err(format!("\"{name}\" is not a valid tag name (a-z, 0-9, _, -, . and /)"));
            }
            Ok(Kind::Tag { folder, tag: format!("{ns}:{name}") })
        }
        "recipe" | "loot_table" | "advancement" | "predicate" | "enchantment" | "damage_type" | "trim_material" | "trim_pattern" | "jukebox_song" | "banner_pattern" => {
            let what = kind.replace('_', " ");
            let a = if kind.starts_with(['a', 'e']) { "an" } else { "a" };
            let Some(name) = inner.strip_suffix(".json") else { return Err(format!("{a} {what} file must be a .json file")) };
            if name.is_empty() || !name.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/')) {
                return Err(format!("\"{name}\" is not a valid {what} name (a-z, 0-9, _, -, . and /)"));
            }
            let key = format!("{ns}:{name}");
            Ok(match kind {
                "recipe" => Kind::Recipe { key },
                "loot_table" => Kind::LootTable { key },
                "advancement" => Kind::Advancement { key },
                _ if let Some(of) = entries::of_folder(kind) => Kind::Entry { of, key },
                _ => Kind::Predicate { key },
            })
        }
        "worldgen" => {
            let (sub, name) = inner.split_once('/').unwrap_or((inner, ""));
            let folder = match sub {
                "biome" => World::Biome,
                "feature" => World::Feature,
                "placed_feature" => World::PlacedFeature,
                "processor_list" => World::ProcessorList,
                "template_pool" => World::TemplatePool,
                "structure" => World::Structure,
                "structure_set" => World::StructureSet,
                "configured_feature" => return Err("`worldgen/configured_feature/` is the folder's old name; in 26.3 it's `worldgen/feature/`".into()),
                _ => return Err(format!("Weld doesn't read `worldgen/{sub}` data files")),
            };
            let what = folder.word();
            let Some(name) = name.strip_suffix(".json") else { return Err(format!("a {what} file must be a .json file")) };
            if name.is_empty() || !name.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/')) {
                return Err(format!("\"{name}\" is not a valid {what} name (a-z, 0-9, _, -, . and /)"));
            }
            Ok(Kind::World { folder, key: format!("{ns}:{name}") })
        }
        "structure" => {
            let Some(name) = inner.strip_suffix(".nbt") else { return Err("a structure file must be a .nbt file, what a structure block saves (what is built where goes in `worldgen/structure/`)".into()) };
            if name.is_empty() || !name.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/')) {
                return Err(format!("\"{name}\" is not a valid structure file name (a-z, 0-9, _, -, . and /)"));
            }
            Ok(Kind::Template { key: format!("{ns}:{name}") })
        }
        "recipes" | "loot_tables" | "structures" | "advancements" => Err(format!("`{kind}/` is the folder's old name; since 1.21 it's `{}/`", kind.trim_end_matches('s'))),
        _ => Err(format!("Weld doesn't read `{kind}` data files")),
    }
}

#[cfg(test)]
mod tests {
    use steel_registry::{REGISTRY, Registry, RegistryExt, TaggedRegistryExt};
    use steel_utils::Identifier;

    use super::*;

    fn id(s: &str) -> Identifier {
        s.parse().unwrap()
    }

    /// The server as built: Example Gems' tag files and weld_api's copy of Fabric's conventional tags, resolved.
    #[test]
    fn the_mods_files_reach_the_tags_that_include_theirs() {
        crate::bootstrap::init_globals();
        let ore = REGISTRY.blocks.by_key(&id("example_gems:ruby_ore")).expect("Example Gems is woven");
        for tag in ["c:ores/ruby", "c:ores", "c:ores_in_ground/stone"] {
            assert!(REGISTRY.blocks.is_in_tag(ore, &id(tag)), "{tag}");
        }
        let ruby = REGISTRY.items.by_key(&id("example_gems:ruby")).unwrap();
        assert!(REGISTRY.items.is_in_tag(ruby, &id("c:gems")), "c:gems includes #c:gems/ruby");
        // Fabric's includes over the server's flat lists: vanilla's ores are still there, and newer entries come in.
        assert!(REGISTRY.blocks.is_in_tag(&steel_registry::vanilla_blocks::IRON_ORE, &id("c:ores")));
        assert!(REGISTRY.blocks.is_in_tag(&steel_registry::vanilla_blocks::POPLAR_FENCE, &id("c:fences")));
    }

    /// Bug D19: an old package's data file Weld doesn't read is a warning, so the package still loads.
    #[test]
    fn an_old_packages_unread_file_is_a_warning_a_new_ones_an_error() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        let file = |lenient| DataFile { owner: "t", path: "data/t/dialog/a.json".into(), bytes: Cow::Borrowed(b"{}"), lenient };
        read_tags(&mut reg, &[file(true)]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        read_tags(&mut reg, &[file(false)]);
        assert_eq!(reg.errors, ["mod `t`: data/t/dialog/a.json: Weld doesn't read `dialog` data files"]);
    }

    #[test]
    fn paths_say_what_a_file_is_or_why_it_is_refused() {
        let tag = |folder: &'static str, tag: &str| Ok(Kind::Tag { folder, tag: tag.to_owned() });
        assert_eq!(classify("data/c/tags/item/gems.json"), tag("item", "c:gems"));
        assert_eq!(classify("data/minecraft/tags/block/mineable/pickaxe.json"), tag("block", "minecraft:mineable/pickaxe"));
        assert_eq!(classify("data/gems/tags/worldgen/biome/has_shrine.json"), tag("worldgen/biome", "gems:has_shrine"));
        assert_eq!(classify("data/gems/recipe/tools/ruby_pick.json"), Ok(Kind::Recipe { key: "gems:tools/ruby_pick".into() }));
        assert_eq!(classify("data/gems/loot_table/blocks/ore.json"), Ok(Kind::LootTable { key: "gems:blocks/ore".into() }));
        assert_eq!(classify("data/gems/enchantment/a/b.json"), Ok(Kind::Entry { of: Of::Enchantment, key: "gems:a/b".into() }));
        assert_eq!(classify("data/gems/advancement/a/b.json"), Ok(Kind::Advancement { key: "gems:a/b".into() }));
        assert_eq!(classify("data/gems/predicate/rare.json"), Ok(Kind::Predicate { key: "gems:rare".into() }));
        for (path, want) in [
            ("data/c/tags/game_event/x.json", "aren't supported"),
            ("data/c/tags/worldgen/feature/x.json", "aren't supported"),
            ("data/c/tags/item/x.txt", ".json"),
            ("data/C/tags/item/x.json", "not a valid namespace"),
            ("data/c/tags/item/X.json", "not a valid tag name"),
            ("data/gems/loot_table/A.json", "not a valid loot table name"),
            ("data/gems/recipe/A.json", "not a valid recipe name"),
            ("data/gems/recipes/a.json", "old name"),
            ("data/gems/dialog/a.json", "doesn't read `dialog`"),
            ("data/gems/advancements/a.json", "old name"),
            ("data/pack.mcmeta", "under a namespace"),
        ] {
            let err = classify(path).expect_err(path);
            assert!(err.contains(want), "{path}: {err}");
        }
    }
}
