//! Dimensions that went, moved, got another name or start over (step9j.md, 9j-5). The save's content list keeps every dimension that ever
//! had a world in it, so a start knows a removed mod's from a name that never was. A start never deletes land.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use steel_utils::Identifier;

use super::{Dimension, Land, WORLDS, dimensions, one, world_name};
use crate::chunk_saver::registry::WorldStorageRegistry;
use crate::config::{ResolvedWorldsConfig, WorldsConfig};
use crate::mods::weld_api::content::{self, ContentList};
use crate::mods::weld_api::swap;
use crate::player::player_data_storage::{PlayerDataFile, decode_player_file};
use crate::worldgen::generator::registry::WorldGeneratorRegistry;

/// What the content list keeps of a dimension.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lived {
    #[serde(default)]
    pub land: String,
    #[serde(default)]
    pub min_y: i32,
    #[serde(default)]
    pub height: i32,
    /// The worlds it has land in, `minecraft:example_gems.ruby_depths`.
    #[serde(default)]
    pub worlds: BTreeSet<String>,
    /// Mixed into its seed, once an admin asked for another.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub salt: i64,
    /// Its mod is gone, and that was said and seen to.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

#[expect(clippy::trivially_copy_pass_by_ref, reason = "serde asks for it")]
const fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// Where a world is kept, unless `worlds.toml` gives it a path of its own.
fn folder(root: &Path, world: &Identifier) -> PathBuf {
    root.join(&*world.namespace).join("worlds").join(&*world.path)
}

fn has_land(root: &Path, world: &Identifier) -> bool {
    folder(root, world).join("region").is_dir()
}

/// The list, for looking only: a start says itself that it can't be read.
fn listed(root: &Path) -> BTreeMap<String, Lived> {
    ContentList::read(&root.join(content::FILE)).map(|l| l.dimensions).unwrap_or_default()
}

fn renames() -> &'static [(Identifier, Identifier)] {
    super::super::registered().map(|r| r.migrations.dimensions.as_slice()).unwrap_or_default()
}

/// Hook (`head` on `WorldsConfig::validate_and_resolve`): `worlds.toml` without the worlds of a removed mod's dimensions, and with today's
/// names for renamed ones. SteelMC would stop at an unknown generator.
pub(crate) fn resolve(config: &WorldsConfig, generators: &mut &WorldGeneratorRegistry, storages: &mut &WorldStorageRegistry) -> Option<Result<ResolvedWorldsConfig, String>> {
    let names = listed(Path::new(&config.save_path));
    let known = |name: &Identifier| names.contains_key(&name.to_string());
    // The copy names nothing that's gone, so it isn't changed again.
    let changed = without_gone(config, renames(), &known)?;
    Some(changed.and_then(|c| c.validate_and_resolve(generators, storages)))
}

/// `None`: it's fine as it is.
fn without_gone(config: &WorldsConfig, renames: &[(Identifier, Identifier)], known: &dyn Fn(&Identifier) -> bool) -> Option<Result<WorldsConfig, String>> {
    let mut out = config.clone();
    let mut changed = false;
    for (domain, d) in &mut out.domains {
        let mut left_out = BTreeSet::new();
        for w in &mut d.worlds {
            if one(&w.generator).is_some() {
                continue;
            }
            if let Some((old, new)) = renames.iter().find(|(old, _)| *old == w.generator) {
                log::warn!("Weld: worlds.toml: world \"{}\" of domain \"{domain}\" has generator = \"{old}\", which is \"{new}\" now; please change it", w.name);
                w.generator = new.clone();
                changed = true;
            } else if known(&w.generator) {
                if w.default {
                    return Some(Err(format!(
                        "Weld: world \"{}\" is the default world of domain \"{domain}\" in worlds.toml, and its dimension \"{}\" isn't on this server any more. \
                         Put its mod back, or give another world default = true. Its land is untouched.",
                        w.name, w.generator
                    )));
                }
                log::warn!(
                    "Weld: worlds.toml: world \"{}\" of domain \"{domain}\" is left out, as its dimension \"{}\" isn't on this server any more. Its land stays; \
                     take its [[domains.{domain}.worlds]] out to not see this again.",
                    w.name, w.generator
                );
                left_out.insert(w.name.clone());
                changed = true;
            }
        }
        d.worlds.retain(|w| !left_out.contains(&w.name));
        for w in &mut d.worlds {
            for target in [&mut w.nether_portal_target, &mut w.end_portal_target] {
                if let Some(to) = target.take_if(|t| left_out.contains(t)) {
                    log::warn!("Weld: portals of world \"{}\" of domain \"{domain}\" don't lead to \"{to}\" while that is left out", w.name);
                }
            }
        }
    }
    changed.then_some(Ok(out))
}

/// The number an admin's `reset --new-seed` gave each dimension.
pub(super) fn salts(root: &Path) -> BTreeMap<String, i64> {
    listed(root).into_iter().filter(|(_, l)| l.salt != 0).map(|(name, l)| (name, l.salt)).collect()
}

/// A renamed dimension's folders get its new name, before any world opens; what's saved about them is read with [`renamed_worlds`].
pub(super) fn rename_folders(root: &Path, domains: &[String]) -> Result<(), String> {
    let mut moved = Vec::new();
    for (old, new) in renames() {
        for domain in domains {
            let [from, to] = [old, new].map(|d| Identifier::new(domain.clone(), world_name(d)));
            moved.push((from, to));
        }
    }
    move_folders(root, &moved)?;
    steel_registry::weld::rename_worlds(moved);
    Ok(())
}

fn move_folders(root: &Path, moved: &[(Identifier, Identifier)]) -> Result<(), String> {
    for (from, to) in moved {
        let [old, new] = [from, to].map(|w| folder(root, w));
        if !old.is_dir() {
            continue;
        }
        if new.exists() {
            log::warn!("Weld: {} is of the old name of the dimension in {}; it isn't used", old.display(), new.display());
            continue;
        }
        // Nobody else may have it open.
        let _lock = swap::lock(root)?;
        std::fs::rename(&old, &new).map_err(|e| format!("Weld: a dimension was renamed, but {} can't be renamed to {}: {e}", old.display(), new.display()))?;
        log::info!("[Weld API] renamed {} to {}", old.display(), new.display());
    }
    Ok(())
}

/// A world's name in a save, as it is now.
fn world_now(name: &mut String) {
    if let Some(now) = name.parse().ok().and_then(|w| steel_registry::weld::world_now(&w)) {
        *name = now.to_string();
    }
}

/// Hook (`tail` on `decode_player_file`): a player's world, bed and ender pearls in a renamed dimension.
pub(crate) fn renamed_worlds(read: &mut std::io::Result<PlayerDataFile>) {
    let Ok(file) = read else { return };
    world_now(&mut file.world);
    for pearl in &mut file.ender_pearls {
        world_now(&mut pearl.world);
    }
    if let Some(bed) = &mut file.respawn_config {
        world_now(&mut bed.dimension);
    }
}

/// Old land under a dimension of another height would be cut or have a hole below: the start stops. Another land of the same height is only
/// said.
pub(super) fn check_lands(root: &Path, worlds: &[super::InWorld]) -> Result<(), String> {
    lands_fit(root, &listed(root), &worlds.iter().map(|w| (w.world.clone(), w.dimension)).collect::<Vec<_>>())
}

fn lands_fit(root: &Path, listed: &BTreeMap<String, Lived>, worlds: &[(Identifier, &Dimension)]) -> Result<(), String> {
    for (world, d) in worlds {
        let Some(was) = listed.get(&d.key.to_string()).filter(|was| was.worlds.contains(&world.to_string()) && has_land(root, world)) else { continue };
        if (was.min_y, was.height) != (d.kind.min_y, d.kind.height) {
            return Err(format!(
                "Weld: the dimension {} has another land now ({}, was {}), of another height, and {} still has the old one. Put back the mod's version \
                 that made it, or start the dimension over with `weld steel world reset <saves folder> {}` (backed up first).",
                d.key, d.land.word(), was.land, folder(root, world).display(), d.key
            ));
        }
        if was.land != d.land.word() {
            log::warn!("Weld: the dimension {} has another land now ({}, was {}): new chunks are of it, beside the old ones", d.key, d.land.word(), was.land);
        }
    }
    Ok(())
}

/// Once the save is this server's: writes down which dimensions have land in it, and says what became of the others.
pub(crate) fn settle(root: &Path) -> Result<(), String> {
    let path = root.join(content::FILE);
    let mut list = ContentList::read(&path)?;
    let before = list.clone();
    let worlds: Vec<(Identifier, &Dimension)> =
        WORLDS.read().unwrap_or_else(std::sync::PoisonError::into_inner).iter().map(|w| (w.world.clone(), w.dimension)).collect();
    for line in update(root, &mut list.dimensions, dimensions(), &worlds, renames()) {
        log::warn!("Weld: {line}");
    }
    if list == before { Ok(()) } else { list.write(&path) }
}

fn update(root: &Path, list: &mut BTreeMap<String, Lived>, dimensions: &[Dimension], worlds: &[(Identifier, &Dimension)], renames: &[(Identifier, Identifier)]) -> Vec<String> {
    let mut said = Vec::new();
    for (old, new) in renames {
        let Some(mut was) = list.remove(&old.to_string()) else { continue };
        was.worlds = was.worlds.iter().map(|w| w.parse().ok().and_then(|w| steel_registry::weld::world_now(&w)).map_or_else(|| w.clone(), |w| w.to_string())).collect();
        list.entry(new.to_string()).or_insert(was);
    }
    for d in dimensions {
        let now: BTreeSet<String> = worlds.iter().filter(|(_, of)| std::ptr::eq(*of, d)).map(|(w, _)| w.to_string()).collect();
        let was = list.entry(d.key.to_string()).or_default();
        // A world that isn't one of its any more, while its land is still there.
        let elsewhere: Vec<Identifier> = was.worlds.difference(&now).filter_map(|w| w.parse().ok()).filter(|w| has_land(root, w)).collect();
        for w in &elsewhere {
            let to = if now.is_empty() { "nowhere".to_owned() } else { now.iter().cloned().collect::<Vec<_>>().join(", ") };
            said.push(format!("the dimension {} is in {to} now; its earlier land is still in {}, unused", d.key, folder(root, w).display()));
        }
        let worlds = now.into_iter().chain(elsewhere.iter().map(ToString::to_string)).collect();
        *was = Lived { land: d.land.word().to_owned(), min_y: d.kind.min_y, height: d.kind.height, worlds, salt: was.salt, gone: false };
    }
    for (name, was) in list.iter_mut().filter(|(name, _)| !dimensions.iter().any(|d| d.key.to_string() == **name)) {
        let with_land: Vec<Identifier> = was.worlds.iter().filter_map(|w| w.parse().ok()).filter(|w| has_land(root, w)).collect();
        if !was.gone {
            was.gone = true;
            match players_aside(root, &was.worlds) {
                Ok(None) => {}
                Ok(Some((n, to))) => said.push(format!(
                    "{n} player(s) were in {name}, which isn't on this server any more. They appear at the spawn; what they rode is gone from the world, so their files as \
                     they were are kept in {}",
                    to.display()
                )),
                Err(e) => said.push(format!("the files of the players who were in {name} couldn't be copied aside: {e}")),
            }
        }
        if !with_land.is_empty() {
            let folders: Vec<String> = with_land.iter().map(|w| folder(root, w).display().to_string()).collect();
            said.push(format!(
                "the dimension {name} isn't on this server any more. Its land stays in {} and is there again when its mod is; `weld steel world delete <saves folder> {name}` deletes it",
                folders.join(", ")
            ));
        }
    }
    said
}

/// Copies the files of players who are in one of `worlds`: how many, and where to.
fn players_aside(root: &Path, worlds: &BTreeSet<String>) -> std::io::Result<Option<(usize, PathBuf)>> {
    let domains: BTreeSet<&str> = worlds.iter().filter_map(|w| w.split_once(':').map(|(d, _)| d)).collect();
    let mut found = Vec::new();
    for domain in domains {
        let Ok(files) = std::fs::read_dir(root.join(domain).join("players").join("data")) else { continue };
        for file in files.filter_map(Result::ok).map(|f| f.path()).filter(|f| f.is_file()) {
            // One that can't be read isn't this start's to judge.
            let there = std::fs::read(&file).ok().and_then(|b| decode_player_file(&b).ok());
            if there.is_some_and(|p| worlds.contains(&p.world)) {
                found.push(file);
            }
        }
    }
    if found.is_empty() {
        return Ok(None);
    }
    let backup = swap::fresh_backup(root, "weld-players");
    for file in &found {
        let to = backup.join(swap::backup_name(root, file));
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::copy(file, &to)?;
    }
    Ok(Some((found.len(), backup)))
}

/// `weld steel world delete|reset <saves folder> <dimension>`: moves its land to the backups. After `reset` it starts over, with the same hills or
/// (`new_seed`) others. Returns what to say.
pub(crate) fn clear(root: &Path, name: &str, reset: bool, new_seed: Option<i64>) -> Result<String, String> {
    let _lock = swap::lock(root)?;
    let key: Identifier = name.parse().map_err(|_| format!("\"{name}\" isn't a dimension's full name, like example_gems:ruby_depths"))?;
    let path = root.join(content::FILE);
    let mut list = ContentList::read(&path)?;
    let known = list.dimensions.get(&key.to_string());
    if known.is_none() && one(&key).is_none() {
        let names: Vec<&str> = list.dimensions.keys().map(String::as_str).collect();
        let has = if names.is_empty() { "none".to_owned() } else { names.join(", ") };
        return Err(format!("this save knows no mod's dimension \"{key}\" (it has {has})"));
    }
    if !reset && one(&key).is_some() {
        return Err(format!("the dimension {key} is on this server, which would make it again: take its mod out first, or use `reset`"));
    }
    let worlds: Vec<Identifier> = known.map(|k| k.worlds.iter().filter_map(|w| w.parse().ok()).collect()).unwrap_or_default();
    let folders: Vec<PathBuf> = worlds.iter().map(|w| folder(root, w)).filter(|f| f.is_dir()).collect();
    if folders.is_empty() && !worlds.is_empty() && known.is_some_and(|k| !k.gone) {
        return Err(format!("the land of {key} isn't in {} (worlds.toml may give it a path of its own); nothing was changed", folder(root, &worlds[0]).display()));
    }
    let backup = swap::fresh_backup(root, "weld-dimension");
    for (n, from) in folders.iter().enumerate() {
        let to = backup.join(swap::backup_name(root, from));
        let moved = to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::rename(from, &to));
        moved.map_err(|e| format!("{} can't be moved to {}: {e} ({n} other folder(s) were moved)", from.display(), to.display()))?;
        // Content of removed mods that waited in it isn't in the save any more.
        let rel = from.strip_prefix(root).unwrap_or(from).to_string_lossy().replace('\\', "/");
        for m in list.mods.values_mut() {
            m.pending.retain(|p| *p != rel && !p.starts_with(&format!("{rel}/")));
        }
    }
    if reset {
        if let Some(seed) = new_seed {
            list.dimensions.entry(key.to_string()).or_default().salt = seed;
        }
    } else {
        list.dimensions.remove(&key.to_string());
    }
    list.write(&path)?;
    let hills = if new_seed.is_some() { "with other hills" } else { "with the same hills" };
    let next = if reset { format!(" It starts over {hills} at the next start.") } else { String::new() };
    Ok(match folders.len() {
        0 => format!("{key} had no land.{next}"),
        _ => format!("Moved the land of {key} to {}; delete that folder to free the space.{next}", backup.display()),
    })
}

impl Land {
    /// In the content list and in messages.
    pub(super) const fn word(self) -> &'static str {
        match self {
            Self::Overworld => "overworld",
            Self::Nether => "nether",
            Self::End => "end",
        }
    }
}

#[cfg(test)]
mod tests;
