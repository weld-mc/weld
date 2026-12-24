//! Files Weld writes into the core crate: the mods' code, the `mods` module that loads them,
//! and the core crate's `Cargo.toml` with the crates the mods need.

use anyhow::{Context, Result, bail};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use crate::config::{Mod, Server};

/// The mods' own files: `mods/<server>/<id>/src/**` becomes `<core>/src/mods/<id>/**` (`lib.rs`
/// becomes `mod.rs`, with Weld's helpers for the mod added at the end), plus the generated
/// `mods/mod.rs`.
pub fn mod_files(server: &Server, mods: &[Mod]) -> Result<BTreeMap<PathBuf, String>> {
    let mut out = BTreeMap::new();
    if let Some(m) = mods.iter().find(|m| m.manifest.register)
        && !mods.iter().any(|m| m.id() == "weld_api")
    {
        anyhow::bail!("mod `{}` has `register = true`, which needs the `weld_api` mod", m.id());
    }
    // A mode = "api" mod must build as a package too: it can only register content through `weld_mod`.
    for m in mods.iter().filter(|m| m.manifest.mode.is_some()) {
        let man = &m.manifest;
        if !m.is_api() {
            anyhow::bail!("mod `{}`: mode is {:?}; the only mode is \"api\"", m.id(), man.mode.as_deref().unwrap_or(""));
        }
        let changes_code = !(man.inject.is_empty()
            && man.field.is_empty()
            && man.widen.is_empty()
            && man.derive.is_empty()
            && man.insert.is_empty()
            && man.delegate.is_empty()
            && man.dependencies.is_empty());
        if changes_code || man.init || !man.register || man.weld_api.is_none() {
            anyhow::bail!(
                "mod `{}`: mode = \"api\" means it only registers through weld_mod (it's built as a package too): \
                 it needs `register = true` and `weld_api`, and no `init`, injections, inserts or crates",
                m.id()
            );
        }
    }
    if let Some(m) = mods.iter().find(|m| m.is_api() && m.config_file().is_some()) {
        anyhow::bail!("mod `{}`: a mode = \"api\" mod declares its settings in code (`reg.setting`), not in a config.toml", m.id());
    }
    let mods_dir = server.mods_dir();
    for m in mods {
        let dir = mods_dir.join(m.id());
        let src = m.dir.join("src");
        for entry in WalkDir::new(&src) {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry.path().strip_prefix(&src)?;
            let mut text = fs::read_to_string(entry.path()).with_context(|| format!("reading {}", entry.path().display()))?;
            if rel.extension().is_some_and(|e| e == "rs") && text.contains("weld_mod::") {
                text = with_weld_mod_import(&text);
            }
            if rel == Path::new("lib.rs") {
                out.insert(dir.join("mod.rs"), text + &helpers_for(m));
            } else {
                out.insert(dir.join(rel), text);
            }
        }
        if let Some(config) = m.config_file() {
            out.insert(dir.join("weld_config.toml"), fs::read_to_string(config)?);
        }
    }
    out.insert(mods_dir.join("mod.rs"), mods_rs(server, mods)?);
    Ok(out)
}

/// Brings the generated `weld_mod` module into scope in a mod file that uses it, so a mod's
/// `use weld_mod::prelude::*;` works woven as it does in a WebAssembly build (where `weld_mod` is a
/// crate). The line goes after the file's leading inner attributes and doc comments.
fn with_weld_mod_import(text: &str) -> String {
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("//!") || t.starts_with("#![") || t.is_empty() {
            at += line.len();
        } else {
            break;
        }
    }
    format!("{}#[allow(unused_imports)]\nuse crate::mods::weld_mod;\n{}", &text[..at], &text[at..])
}

/// Appended to each mod's `lib.rs`: its id and, if it has a `config.toml`, its settings.
fn helpers_for(m: &Mod) -> String {
    let id = m.id();
    let config = if m.config_file().is_some() {
        "\n    /// This mod's settings, from `config/weld/<id>.toml` in the server folder (made from the\n    \
         /// mod's own `config.toml` on first start). Read them once, for example in `init()`.\n    \
         pub fn config<T: ::serde::de::DeserializeOwned>() -> T {\n        \
         super::super::__weld_load_config(ID, include_str!(\"weld_config.toml\"))\n    }\n"
    } else {
        ""
    };
    format!(
        "\n\n// ---- Added by Weld ----\n\n/// Weld's helpers for this mod.\n#[allow(dead_code)]\npub mod weld {{\n    \
         /// This mod's id.\n    pub const ID: &str = \"{id}\";\n{config}}}\n"
    )
}

/// The mods' assets (`mods/<server>/<id>/assets/<id>/**`), embedded for `weld_api`'s content bundle.
/// Each mod's assets live under its own namespace, so two mods can't ship the same file.
fn assets_rs(mods: &[Mod]) -> Result<String> {
    let mut s = String::from(
        "\n/// The mods' assets, by path in the content bundle (`weld_api`).\npub const ASSETS: &[(&str, &[u8])] = &[\n",
    );
    for m in mods {
        let dir = m.dir.join("assets");
        if !dir.is_dir() {
            continue;
        }
        let dir = dir.canonicalize().with_context(|| format!("reading {}", dir.display()))?;
        for entry in WalkDir::new(&dir).sort_by_file_name() {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry.path().strip_prefix(&dir)?;
            let rel_text = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            if rel.components().next().map(|c| c.as_os_str()) != Some(std::ffi::OsStr::new(m.id())) {
                bail!(
                    "mod `{}`: asset `assets/{rel_text}` must be under `assets/{}/` (each mod ships only its own namespace)",
                    m.id(),
                    m.id()
                );
            }
            s += &format!("    ({:?}, include_bytes!({:?})),\n", format!("assets/{rel_text}"), entry.path().display().to_string());
        }
    }
    s += "];\n";
    Ok(s)
}

/// The mods' data files (`mods/<server>/<id>/data/<namespace>/**`, api.md 9a), embedded for `weld_api`, which
/// reads and checks them at start (the same code reads packages'). Any namespace: tags add to others'.
fn data_rs(mods: &[Mod]) -> Result<String> {
    let mut s = String::from(
        "\n/// The mods' data files: `(mod, path, bytes)`, in load order, each mod's sorted by path (`weld_api::data`).\n\
         pub const DATA: &[(&str, &str, &[u8])] = &[\n",
    );
    for m in mods {
        let dir = m.dir.join("data");
        if !dir.is_dir() {
            continue;
        }
        let dir = dir.canonicalize().with_context(|| format!("reading {}", dir.display()))?;
        for entry in WalkDir::new(&dir).sort_by_file_name() {
            let entry = entry?;
            if !entry.file_type().is_file() {
                continue;
            }
            let rel = entry.path().strip_prefix(&dir)?;
            let rel_text = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            if rel.components().count() < 2 {
                bail!("mod `{}`: data file `data/{rel_text}` must be under a namespace (`data/<namespace>/...`)", m.id());
            }
            s += &format!(
                "    ({:?}, {:?}, include_bytes!({:?})),\n",
                m.id(),
                format!("data/{rel_text}"),
                entry.path().display().to_string()
            );
        }
    }
    s += "];\n";
    Ok(s)
}

/// The mods' client parts (8f), built and checked now, embedded for `weld_api`'s content bundle: `(id, source
/// link, the module)`.
fn client_code_rs(mods: &[Mod]) -> Result<String> {
    let mut s = String::from(
        "\n/// The mods' client parts (`[client]` in `mod.toml`): (mod, source link, module), for the content bundle.\n\
         pub const CLIENT_CODE: &[(&str, &str, &[u8])] = &[\n",
    );
    for m in mods {
        let Some(part) = &m.manifest.client else { continue };
        let built = crate::client::build(m.id(), &m.dir, part)?;
        let path = built.path.canonicalize().with_context(|| format!("reading {}", built.path.display()))?;
        let source = part.source.as_deref().unwrap_or("");
        s += &format!("    ({:?}, {:?}, include_bytes!({:?})),\n", m.id(), source, path.display().to_string());
    }
    s += "];\n";
    Ok(s)
}

fn mods_rs(server: &Server, mods: &[Mod]) -> Result<String> {
    let log = &server.log;
    let mut s = String::from(
        "//! Generated by Weld. Do not edit.\n\
         #![allow(missing_docs, clippy::all, clippy::pedantic, clippy::nursery)]\n\n",
    );
    for m in mods {
        s += &format!("pub mod {};\n", m.id());
    }
    let names: Vec<_> = mods
        .iter()
        .map(|m| {
            let mut n = m.display_name();
            if let Some(v) = &m.manifest.version {
                n += &format!(" {v}");
            }
            if let Some(l) = &m.manifest.license {
                n += &format!(" ({l})");
            }
            n
        })
        .collect();
    s += &format!(
        "\n/// Loader entrypoint, called at the start of `{}`.\npub fn __weld_init() {{\n    \
         {log}::info!(\"Weld: {} mod(s) loaded: {}\");\n",
        server.entry_target,
        mods.len(),
        names.join(", ").replace('"', "\\\"").replace('{', "{{").replace('}', "}}")
    );
    for m in mods.iter().filter(|m| m.manifest.init) {
        s += &format!("    {}::init();\n", m.id());
    }
    s += "}\n";
    // The mods' `register` functions, in load order, for weld_api's registration hook.
    if mods.iter().any(|m| m.id() == "weld_api") {
        s += "\n/// The mods that register content, in load order (run by `weld_api` while the registry is built).\n\
              pub const REGISTER: &[(&str, fn(&mut weld_api::Registrar<'_>))] = &[\n";
        for m in mods.iter().filter(|m| m.manifest.register) {
            s += &format!("    (\"{0}\", {0}::register),\n", m.id());
        }
        s += "];\n\n/// Every mod's version, for the content list (`weld_api`).\npub const VERSIONS: &[(&str, &str)] = &[\n";
        for m in mods {
            let version = m.manifest.version.as_deref().unwrap_or("");
            s += &format!("    ({:?}, {:?}),\n", m.id(), version);
        }
        s += "];\n\n/// Every mod's name (`name` in `mod.toml`, else its id), for its creative tab (`weld_api`).\npub const NAMES: &[(&str, &str)] = &[\n";
        for m in mods {
            let name = m.manifest.name.as_deref().unwrap_or(m.id());
            s += &format!("    ({:?}, {:?}),\n", m.id(), name);
        }
        s += "];\n\n/// The mods with a `config.toml` of their own, which can't also declare settings (`weld_api`).\npub const OWN_CONFIG: &[&str] = &[";
        for m in mods.iter().filter(|m| m.config_file().is_some()) {
            s += &format!("{:?}, ", m.id());
        }
        s += "];\n";
        s += &assets_rs(mods)?;
        s += &data_rs(mods)?;
        s += &client_code_rs(mods)?;
        s += &WELD_MOD.replace("LOG", log);
    }
    s += r#"
/// Used by `tail` injections: runs a function's body as a closure of the function's own return type.
#[doc(hidden)]
#[inline(always)]
pub fn __weld_sync<R, F: FnOnce() -> R>(f: F) -> F {
    f
}

/// Used by `tail` injections on async functions.
#[doc(hidden)]
#[inline(always)]
pub fn __weld_async<R, F: ::core::future::Future<Output = R>>(f: F) -> F {
    f
}
"#;
    if mods.iter().any(|m| m.config_file().is_some()) {
        s += &r##"
/// Reads a mod's settings from `<WELD_CONFIG_DIR or config/weld>/<id>.toml`, writing the mod's
/// defaults there first if the file is missing, and adding settings the file doesn't have yet (a newer
/// version of the mod) with their comments, so admins see them. A broken file is reported and the
/// defaults used.
pub fn __weld_load_config<T: ::serde::de::DeserializeOwned>(id: &str, defaults: &str) -> T {
    let dir = ::std::env::var_os("WELD_CONFIG_DIR")
        .map_or_else(|| ::std::path::PathBuf::from("config/weld"), ::std::path::PathBuf::from);
    let path = dir.join(format!("{id}.toml"));
    let text = match ::std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => {
            if let Err(e) = ::std::fs::create_dir_all(&dir).and_then(|()| ::std::fs::write(&path, defaults)) {
                LOG::warn!("Weld: couldn't write {}: {e}", path.display());
            }
            defaults.to_string()
        }
    };
    let text = match __weld_missing_settings(&text, defaults) {
        Some(added) => {
            let text = format!("{}\n{added}", text.trim_end());
            match ::std::fs::write(&path, &text) {
                Ok(()) => LOG::info!("Weld: added new settings to {} (at their defaults)", path.display()),
                Err(e) => LOG::warn!("Weld: couldn't add new settings to {}: {e}", path.display()),
            }
            text
        }
        None => text,
    };
    match ::toml::from_str(&text) {
        Ok(config) => config,
        Err(e) => {
            LOG::error!("Weld: {} is invalid, so mod `{id}` uses its defaults: {e}", path.display());
            ::toml::from_str(defaults).unwrap_or_else(|e| panic!("mod `{id}`'s own config.toml is invalid: {e}"))
        }
    }
}

/// The settings in `defaults` that `text` lacks, each with the comment lines above it, to append; `None`
/// when it has them all (or doesn't parse: that's reported as it is). Top-level settings only: a new
/// `[table]` is left to the mod's defaults.
fn __weld_missing_settings(text: &str, defaults: &str) -> Option<String> {
    let have: ::toml::Table = ::toml::from_str(text).ok()?;
    let mut added = String::new();
    let mut comment = String::new();
    for line in defaults.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with('[') {
            break;
        }
        if trimmed.starts_with('#') {
            comment.push_str(line);
            comment.push('\n');
            continue;
        }
        let key = trimmed.split('=').next().map(str::trim).filter(|k| !k.is_empty() && trimmed.contains('='));
        if let Some(key) = key.map(|k| k.trim_matches('"')) {
            if !have.contains_key(key) {
                added.push('\n');
                added.push_str(&comment);
                added.push_str(line);
                added.push('\n');
            }
        }
        comment.clear();
    }
    (!added.is_empty()).then(|| format!("# Added by Weld: settings this file didn't have yet, at their defaults.\n{added}"))
}

#[cfg(test)]
mod weld_config_tests {
    #[test]
    fn missing_settings_are_added_with_their_comments() {
        let defaults = "# Refuse players.\nrequire = true\n\n# What happens.\n# Two lines.\non_failure = \"stop\"\nlimit = 20\n[table]\nx = 1\n";
        let added = super::__weld_missing_settings("require = false\nlimit = 5\n", defaults).unwrap();
        assert_eq!(added, "# Added by Weld: settings this file didn't have yet, at their defaults.\n\n# What happens.\n# Two lines.\non_failure = \"stop\"\n");
        assert!(::toml::from_str::<::toml::Table>(&format!("require = false\nlimit = 5\n\n{added}")).is_ok());
        assert_eq!(super::__weld_missing_settings("require = false\non_failure = \"x\"\nlimit = 1\n", defaults), None);
        assert_eq!(super::__weld_missing_settings("not toml [", defaults), None);
    }
}
"##
        .replace("LOG", log);
    }
    Ok(s)
}

/// The native form of the `weld-mod` crate (crates/weld-mod): the same names, backed by `weld_api`.
const WELD_MOD: &str = r#"
/// What mods are written against (the `weld-mod` crate, woven form): the same names as the crate a
/// WebAssembly mod uses, backed by `weld_api` directly. Weld adds `use crate::mods::weld_mod;` to each
/// mod file that uses it.
pub mod weld_mod {
    pub use super::weld_api::values::Item;
    pub use super::weld_api::{BlockBuilder, CreativeTab, ItemBuilder, ModBlock, ModItem, Registrar};

    /// Mod screens: their builder, handle and what their hooks get (`Registrar::menu`).
    pub mod menus {
        pub use super::super::weld_api::menus::{Fill, MenuBuilder, MenuContext, ModMenu};
    }

    /// HUD elements: their builder, handle, anchors, and a player's HUD (`Registrar::hud`, `ctx.hud()`).
    pub mod hud {
        pub use super::super::weld_api::hud::{Anchor, Hud, HudBuilder, ModHud};
    }

    /// Sounds: their builder and handle, a block's, and one about to be played (`Registrar::sound`).
    pub mod sounds {
        pub use super::super::weld_api::sounds::{BlockSounds, Sound, SoundBuilder, SoundKind, WorldSound};
    }

    /// Things that are thrown: how (`ItemBuilder::throws`).
    pub mod thrown {
        pub use super::super::weld_api::thrown::ThrowBuilder;
    }

    /// Tools, armour and food: which, and a set of them (`ItemBuilder::gear`, `Registrar::gear_set`).
    pub mod gear {
        pub use super::super::weld_api::gear::{Gear, GearSet};
    }

    /// Attributes: their builders and handle, how a change works and where an item is worn (`Registrar::attribute`).
    pub mod attributes {
        pub use super::super::weld_api::attributes::{AttributeBuilder, AttributeChange, Change, ModAttribute, WornIn};
    }

    /// What the world generates: an ore's and a building's builder, and when in a chunk's making something is placed (`Registrar::ore`, `::generate`).
    pub mod features {
        pub use super::super::weld_api::features::{OreBuilder, OreSpread, Step};
        pub use super::super::weld_api::structures::BuildingBuilder;
    }

    /// Asking the world and entities (`World::entities_near`, `EntityView::looks_at`): places with fractions, game modes, explosions.
    pub mod asking {
        pub use super::super::weld_api::asking::{Explosion, GameMode, LookedAt, Nearby, Vec3};
        pub use super::super::weld_api::carried::ModCarried;
        pub use super::super::weld_api::searches::{FoundEvent, ModSearch};
    }
    /// Kinds of recipes of a mod's own (`Registrar::recipe_kind`): their builder and handle, and a recipe that was found.
    pub mod recipe_kinds {
        pub use super::super::weld_api::recipe_kinds::{KindRecipe, ModRecipeKind, RecipeKindBuilder, RecipeResult};
    }
    /// Sets of blocks and kinds of wood (`Registrar::block_set`, `::wood`): their builders, handle and pieces.
    pub mod block_set {
        pub use super::super::weld_api::block_set::{ModBlockSet, Piece, SetBuilder, WoodBuilder};
    }

    /// Biomes: their builder and handle (`Registrar::biome`).
    pub mod biomes {
        pub use super::super::weld_api::biomes::{BiomeBuilder, ModBiome};
    }

    /// Dimensions: the builder, the handle and the shapes of land (`Registrar::dimension`).
    pub mod dimensions {
        pub use super::super::weld_api::dimensions::{DimensionBuilder, Land, ModDimension, Portal};
    }

    /// Enchantments' behaviour (`Registrar::enchantment_code`); the enchantments themselves are data files.
    pub mod enchantments {
        pub use super::super::weld_api::enchantment_code::EnchantmentCode;
    }

    /// Entries of data files that got another name (`Registrar::migrate_rename`).
    pub mod migrate {
        pub use super::super::weld_api::migrate::Entry;
    }

    /// Effects and potions: their builders and handles, and what an effect's hooks get (`Registrar::effect`, `::potion`).
    pub mod effects {
        pub use super::super::weld_api::effects::{EffectBuilder, EffectContext, EffectKind, ModEffect, ModPotion, PotionBuilder};
    }

    /// Extra slots to wear things in: their builder, how an item is worn, and what its hooks get (`Registrar::extra_slot`, `ItemBuilder::extra_slot`).
    pub mod worn {
        pub use super::super::weld_api::worn::SlotBuilder;
        pub use super::super::weld_api::worn_code::{BodyPart, Worn, WornBuilder, WornContext};
    }

    /// Mobs: their builder and handle, and what one is, does and sounds like (`Registrar::mob`).
    pub mod mobs {
        pub use super::super::weld_api::mobs::{Goals, MobBuilder, MobContext, MobKind, MobSounds, MobUseContext, ModMob, Order, Spawn, Targets};
    }

    /// Particles: their builder and handle, vanilla's, and some about to be shown (`Registrar::particle`).
    pub mod particles {
        pub use super::super::weld_api::particles::{ModParticle, Particle, ParticleBuilder, WorldParticles};
    }

    /// Keys: their builder, handle and what their hooks get (`Registrar::key`).
    pub mod keys {
        pub use super::super::weld_api::keys::{KeyBuilder, KeyContext, ModKey};
    }

    /// Declared drops: the same file the `weld-mod` crate includes (`weld_api/src/loot_model.rs`).
    pub mod loot {
        pub use super::super::weld_api::loot::model::*;
    }

    /// Block hooks: what they get and answer, and the `World` they change.
    pub mod hooks {
        pub use super::super::weld_api::hooks::{
            Drops, DropsContext, Face, Hand, Held, NeighborContext, PlacedContext, PlacingContext, Pos, State, TickContext, UseContext, Used, World,
        };
    }

    /// Game events: a player breaking and placing blocks, joining and leaving (`Registrar::on_block_break` and
    /// the others).
    pub mod events {
        pub use super::super::weld_api::events::{BreakEvent, BrokenEvent, JoinedEvent, LeftEvent, PlacedEvent, Verdict};
        pub use super::super::weld_api::loot_event::{LootEvent, LootItem};
    }

    /// Step 9b's events: damage and death of any living entity, the server's tick, start and stop.
    pub mod events_ii {
        pub use super::super::weld_api::events_ii::{
            BlockUseEvent, ChatEvent, DamageEvent, DamagedEvent, DeathEvent, EntityUseEvent, EntityView, HurtEvent, ItemUseEvent, OnlinePlayer,
            PlayerEvent, PlayerTickEvent, RespawnEvent, ServerEvent, UseEvent, UseVerdict,
        };
        pub use super::super::weld_api::entities::EffectLeft;
        pub use super::super::weld_api::advancements::AdvancementEvent;
        pub use super::super::weld_api::dimensions::went::DimensionEvent;
    }

    /// More events: placing, explosions, creatures that come and go, picking up, dropping, crafting, sleeping, pistons, fluids.
    pub mod happenings {
        pub use super::super::weld_api::happenings::{
            Across, CraftedEvent, DespawnEvent, DroppedEvent, EatenEvent, ExplosionEvent, FlowEvent, PickupEvent,
            PistonEvent, PlaceEvent, ProjectileHitEvent, SleepEvent, SpawnEvent, WokeEvent,
        };
    }

    /// Commands (api.md 9d): `reg.command("gems").executes(..).then(literal("reset")..).register()`.
    pub mod commands {
        pub use super::super::weld_api::commands::{
            Arg, BlockTest, CommandArgs, CommandBuilder, CommandError, CommandEvent, ItemTest, Node, Profile, SuggestContext, argument, literal,
        };
    }

    /// A mod's own permissions (api.md 9d-2): `reg.permission("vein_mine")`, then `ev.allowed(&vein)`.
    pub mod permissions {
        pub use super::super::weld_api::permissions::Permission;
    }

    /// A mod's settings (step9e.md): `reg.setting("sense_radius", 8).range(1, 16).register()`, then `radius.get()`.
    pub mod settings {
        pub use super::super::weld_api::settings_file::{Setting, SettingBuilder};
    }

    /// The names a mod uses.
    pub mod prelude {
        pub use super::commands::{Arg, CommandError, CommandEvent, SuggestContext, argument, literal};
        pub use super::events::Verdict;
        pub use super::attributes::{Change, ModAttribute, WornIn};
        pub use super::effects::{EffectContext, ModEffect, ModPotion};
        pub use super::worn::{BodyPart, Worn, WornBuilder, WornContext};
        pub use super::mobs::{MobKind, MobSounds, ModMob, Spawn};
        pub use super::dimensions::{Land, ModDimension, Portal};
        pub use super::asking::{FoundEvent, GameMode, LookedAt, ModCarried, ModSearch, Vec3};
        pub use super::block_set::{ModBlockSet, Piece};
        pub use super::gear::{Gear, GearSet};
        pub use super::recipe_kinds::{KindRecipe, ModRecipeKind};
        pub use super::features::Step;
        pub use super::events_ii::{EntityView, UseVerdict};
        pub use super::hooks::{Drops, Face, Hand, Held, Pos, State, Used};
        pub use super::loot::{Loot, Tier, Tool};
        pub use super::hud::{Anchor, ModHud};
        pub use super::particles::{ModParticle, Particle};
        pub use super::sounds::{BlockSounds, Sound, SoundKind};
        pub use super::keys::{KeyContext, ModKey};
        pub use super::menus::{Fill, MenuContext, ModMenu};
        pub use super::permissions::Permission;
        pub use super::settings::Setting;
        pub use super::saved::{BlockData, ChunkData, ItemData, EntityData, PlayerData, ServerData, WorldData};
        pub use super::state::ModState;
        pub use super::{BlockBuilder, Item, ItemBuilder, ModBlock, ModItem, Registrar};
    }

    /// Saved data: values kept per player, world and server across restarts (`Registrar::player_data`).
    pub mod saved {
        pub use super::super::weld_api::saved::{BlockData, ChunkData, EntityData, PlayerData, ServerData, WorldData};
        pub use super::super::weld_api::values::ItemData;
    }

    /// A mod's own state (`weld_api::state`).
    pub mod state {
        pub use super::super::weld_api::state::ModState;
    }

    /// Messages to the server log.
    pub mod log {
        pub fn error(message: &str) {
            LOG::error!("{message}");
        }
        pub fn warn(message: &str) {
            LOG::warn!("{message}");
        }
        pub fn info(message: &str) {
            LOG::info!("{message}");
        }
        pub fn debug(message: &str) {
            LOG::debug!("{message}");
        }
    }

    /// Exports a WebAssembly mod's `register`; woven, Weld calls `register` directly, so this is empty.
    macro_rules! __weld_export {
        ($register:path) => {};
    }
    #[allow(unused_imports)]
    pub(crate) use __weld_export as export;
}
"#;

/// The `weld-dev` build profile: for working on mods, where build time matters more than server speed (a
/// woven rebuild in about 40 s instead of 12 min, measured 2026-12-12; it plays fine for testing). Use it with
/// `weld <server> cargo build --profile weld-dev`; the program lands in `target/weld-dev/`.
const WELD_DEV_PROFILE: &str = "
# Added by Weld: for working on mods (build time over server speed). `cargo build --profile weld-dev`.
[profile.weld-dev]
inherits = \"release\"
lto = false
codegen-units = 256
incremental = true
opt-level = 1
";

/// The workspace `Cargo.toml` with the `weld-dev` profile, or `None` if upstream already has one.
pub fn workspace_cargo_toml(upstream: &Path) -> Result<Option<String>> {
    let text = fs::read_to_string(upstream.join("Cargo.toml"))?;
    let doc: toml_edit::DocumentMut = text.parse().context("reading the workspace Cargo.toml")?;
    if doc.get("profile").and_then(|p| p.get("weld-dev")).is_some() {
        return Ok(None);
    }
    Ok(Some(format!("{}\n{}", text.trim_end(), WELD_DEV_PROFILE)))
}

/// The core crate's `Cargo.toml` with the crates the mods need, or `None` if nothing changes.
/// Crates the core already has are left as they are.
pub fn core_cargo_toml(upstream: &Path, server: &Server, mods: &[Mod]) -> Result<Option<(String, Vec<String>)>> {
    let mut wanted: BTreeMap<String, (toml::Value, String)> = BTreeMap::new();
    for m in mods {
        for (name, value) in &m.manifest.dependencies {
            match wanted.get(name) {
                Some((v, other)) if v != value => {
                    bail!("mods `{other}` and `{}` need different versions of crate `{name}`", m.id())
                }
                Some(_) => {}
                None => {
                    wanted.insert(name.clone(), (value.clone(), m.id().to_string()));
                }
            }
        }
    }
    let needs_config = mods.iter().any(|m| m.config_file().is_some());

    let path = upstream.join(&server.core_crate).join("Cargo.toml");
    let mut doc: toml_edit::DocumentMut = fs::read_to_string(&path)?.parse().with_context(|| format!("reading {}", path.display()))?;
    let workspace: toml_edit::DocumentMut = fs::read_to_string(upstream.join("Cargo.toml"))?.parse()?;
    let in_workspace = |name: &str| workspace.get("workspace").and_then(|w| w.get("dependencies")).and_then(|d| d.get(name)).is_some();
    let deps = doc.entry("dependencies").or_insert(toml_edit::table()).as_table_mut().context("[dependencies] isn't a table")?;
    let mut added = Vec::new();
    if needs_config {
        for (name, version) in [("serde", "1"), ("toml", "0.8")] {
            if !deps.contains_key(name) && !wanted.contains_key(name) {
                let value = if in_workspace(name) {
                    let mut t = toml_edit::InlineTable::new();
                    t.insert("workspace", true.into());
                    toml_edit::Value::InlineTable(t)
                } else {
                    version.into()
                };
                deps.insert(name, toml_edit::Item::Value(value));
                added.push(format!("{name} (for mod settings)"));
            }
        }
    }
    for (name, (value, by)) in wanted {
        if deps.contains_key(&name) {
            continue;
        }
        deps.insert(&name, toml_edit::Item::Value(to_edit_value(&value)));
        added.push(format!("{name} (for mod `{by}`)"));
    }
    Ok(if added.is_empty() { None } else { Some((doc.to_string(), added)) })
}

fn to_edit_value(v: &toml::Value) -> toml_edit::Value {
    match v {
        toml::Value::String(s) => s.as_str().into(),
        toml::Value::Integer(i) => (*i).into(),
        toml::Value::Float(f) => (*f).into(),
        toml::Value::Boolean(b) => (*b).into(),
        toml::Value::Datetime(d) => d.to_string().into(),
        toml::Value::Array(a) => toml_edit::Value::Array(a.iter().map(to_edit_value).collect()),
        toml::Value::Table(t) => {
            let mut inline = toml_edit::InlineTable::new();
            for (k, v) in t {
                inline.insert(k, to_edit_value(v));
            }
            toml_edit::Value::InlineTable(inline)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_weld_mod_import_goes_after_inner_attributes_and_docs() {
        let text = "//! A mod.\n#![allow(dead_code)]\n\nuse weld_mod::prelude::*;\n";
        let out = with_weld_mod_import(text);
        assert_eq!(
            out,
            "//! A mod.\n#![allow(dead_code)]\n\n#[allow(unused_imports)]\nuse crate::mods::weld_mod;\nuse weld_mod::prelude::*;\n"
        );
        assert!(with_weld_mod_import("fn a() {}").starts_with("#[allow(unused_imports)]\nuse crate::mods::weld_mod;\nfn a"));
    }

    fn temp_mod(id: &str, files: &[&str]) -> Mod {
        let dir = std::env::temp_dir().join(format!("weld-assets-test-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for f in files {
            let path = dir.join(f);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"x").unwrap();
        }
        let manifest = toml::from_str(&format!("id = \"{id}\"")).unwrap();
        Mod { manifest, dir }
    }

    /// A woven mod's client part (8f) is built, checked and embedded by path (hello_wasm's client crate, built
    /// for real: about half a minute the first time).
    #[test]
    fn client_parts_are_built_and_embedded() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/packages/hello_wasm");
        let manifest = toml::from_str("id = \"hello\"\n[client]\ncrate = \"client\"\nsource = \"https://example.com\"").unwrap();
        let out = client_code_rs(&[Mod { manifest, dir }]).unwrap();
        assert!(out.contains("(\"hello\", \"https://example.com\", include_bytes!("), "{out}");
        assert!(out.contains("hello_wasm_client.wasm"), "{out}");

        let none = client_code_rs(&[temp_mod("plain", &[])]).unwrap();
        assert!(none.contains("CLIENT_CODE: &[(&str, &str, &[u8])] = &[\n];"), "{none}");
    }

    #[test]
    fn assets_are_embedded_sorted_and_only_from_a_mods_own_namespace() {
        let m = temp_mod("gems", &["assets/gems/textures/b.png", "assets/gems/lang/en_us.json"]);
        let out = assets_rs(std::slice::from_ref(&m)).unwrap();
        let lang = out.find("\"assets/gems/lang/en_us.json\", include_bytes!(").unwrap();
        let png = out.find("\"assets/gems/textures/b.png\", include_bytes!(").unwrap();
        assert!(lang < png, "sorted by path:\n{out}");

        let bad = temp_mod("rubies", &["assets/minecraft/textures/stone.png"]);
        let err = assets_rs(std::slice::from_ref(&bad)).unwrap_err().to_string();
        assert!(err.contains("must be under `assets/rubies/`"), "{err}");
        let _ = fs::remove_dir_all(&m.dir);
        let _ = fs::remove_dir_all(&bad.dir);
    }

    #[test]
    fn data_files_are_embedded_in_any_namespace_but_under_one() {
        let m = temp_mod("datagems", &["data/c/tags/item/gems.json", "data/datagems/recipe/a.json"]);
        let out = data_rs(std::slice::from_ref(&m)).unwrap();
        let c = out.find("(\"datagems\", \"data/c/tags/item/gems.json\", include_bytes!(").unwrap();
        let own = out.find("(\"datagems\", \"data/datagems/recipe/a.json\", include_bytes!(").unwrap();
        assert!(c < own, "sorted by path:\n{out}");
        let bad = temp_mod("loose", &["data/pack.mcmeta"]);
        let err = data_rs(std::slice::from_ref(&bad)).unwrap_err().to_string();
        assert!(err.contains("must be under a namespace"), "{err}");
        let _ = fs::remove_dir_all(&m.dir);
        let _ = fs::remove_dir_all(&bad.dir);
    }

    #[test]
    fn the_weld_dev_profile_is_added_once() {
        let dir = std::env::temp_dir().join(format!("weld-dev-profile-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Cargo.toml"), "[workspace]\nmembers = []\n\n[profile.release]\nlto = \"thin\"\n").unwrap();
        let out = workspace_cargo_toml(&dir).unwrap().expect("the profile is added");
        let doc: toml::Table = toml::from_str(&out).unwrap();
        let dev = &doc["profile"]["weld-dev"];
        assert_eq!(dev["inherits"].as_str(), Some("release"));
        assert_eq!(dev["lto"].as_bool(), Some(false));
        assert_eq!(doc["profile"]["release"]["lto"].as_str(), Some("thin"), "the rest is kept");
        fs::write(dir.join("Cargo.toml"), &out).unwrap();
        assert!(workspace_cargo_toml(&dir).unwrap().is_none(), "not added twice");
        let _ = fs::remove_dir_all(&dir);
    }
}
