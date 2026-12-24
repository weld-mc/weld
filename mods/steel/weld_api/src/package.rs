//! WebAssembly mods (design: docs/design/wasm.md §2): `.weld` packages from the server's `mods/` folder,
//! loaded in the registration window after the woven mods.
//!
//! A package is a zip: `mod.toml`, `mod.wasm` (a WebAssembly component built for `wasm32-wasip2`; a data-only
//! package has none), `assets/<id>/...` (into the content bundle) and `data/<namespace>/...` (read by `data`,
//! api.md 9a). Anything else refuses it.
//!
//! Registration crosses the boundary as a list: the mod's `register` export calls the `registrar`
//! imports, which only record what it asked for; after `register` returns, the list is replayed into
//! the same `Registrar` woven mods use, so every check and error message is the same. (`Registrar`
//! borrows the registry, so it can't live in a wasmtime store.)

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read as _;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::Deserialize;
use wasmtime::component::{Component, HasSelf, Linker, Resource, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

use super::{ModBlock, ModItem, Registrar};

wasmtime::component::bindgen!({
    path: "src/mods/weld_api/wit",
    world: "weld-mod",
    with: {
        "weld:api/registrar.block-builder": BlockSpec,
        "weld:api/registrar.item-builder": ItemSpec,
        "weld:api/registrar.menu-builder": MenuSpec,
        "weld:api/registrar.hud-builder": HudSpec,
        "weld:api/registrar.key-builder": KeySpec,
        "weld:api/hooks.key-context": KeyCall,
        "weld:api/hooks.message-context": MessageCall,
        "weld:api/hooks.menu-context": MenuCall,
        "weld:api/hooks.effect-context": EffectCall,
        "weld:api/hooks.worn-context": WornCall,
        "weld:api/hooks.mob-context": MobCall,
        "weld:api/hooks.mob-use-context": MobUseCall,
        "weld:api/hooks.held-item": Held,
        "weld:api/hooks.block-state": BlockView,
        "weld:api/hooks.use-context": UseCall,
        "weld:api/hooks.drops-context": DropsCall,
        "weld:api/hooks.placing-context": super::hooks::PlacingContext,
        "weld:api/hooks.world": WorldCall,
        "weld:api/hooks.placed-context": PlacedCall,
        "weld:api/hooks.neighbor-context": NeighborCall,
        "weld:api/hooks.tick-context": TickCall,
        "weld:api/hooks.block-context": BlockCall,
        "weld:api/hooks.kept": KeptCall,
        "weld:api/hooks.break-event": BreakCall,
        "weld:api/hooks.broken-event": BrokenCall,
        "weld:api/hooks.placed-event": PlacedEventCall,
        "weld:api/hooks.joined-event": JoinedCall,
        "weld:api/hooks.left-event": LeftCall,
        "weld:api/hooks.loot-event": LootCall,
        "weld:api/hooks.damage-event": DamageCall,
        "weld:api/hooks.hurt-event": HurtCall,
        "weld:api/hooks.happening": HappeningCall,
        "weld:api/hooks.server-event": ServerCall,
        "weld:api/hooks.use-event": UseEventCall,
        "weld:api/hooks.chat-event": ChatCall,
        "weld:api/hooks.player-event": PlayerCall,
        "weld:api/registrar.command-builder": CommandWire,
        "weld:api/registrar.setting-builder": super::settings_file::Spec,
        "weld:api/hooks.command-event": CommandCall,
        "weld:api/hooks.suggest-context": super::commands::SuggestContext,
        "weld:api/hooks.block-test": super::commands::BlockTest,
        "weld:api/hooks.item-test": super::commands::ItemTest,
    },
});

pub use super::hooks::{Held, State as BlockView};
use super::kept::SharedCopy;

use weld::api::log::Level;

/// The folder packages are loaded from, in the server's working folder. Fixed: the registry is also built by
/// SteelMC's tests and the world tools, which don't read SteelMC's own config (wasm.md §2).
pub const MODS_DIR: &str = "mods";
/// The interface version this server implements: a mod built for `0.1.P` with `P` at most this patch runs.
pub const API_MINOR: &str = "0.1";
pub const API_PATCH: u32 = 19;

/// Limits on a package (as for the content bundle).
const MAX_FILES: usize = 4096;
const MAX_FILE_BYTES: u64 = 32 << 20;
const MAX_TOTAL_BYTES: u64 = 128 << 20;
/// A mod's memory.
const MAX_MEMORY: usize = 64 << 20;
/// How long `register` may run, in epochs (one per millisecond while packages load).
const REGISTER_DEADLINE_MS: u64 = 5000;
/// How much a mod may write to stdout or stderr in one write.
const OUTPUT_CAPACITY: usize = 64 << 10;

/// The WASI interfaces a mod may import: the ones Rust's standard library needs, linked with nothing
/// behind them (no folders, no network, no environment; waiting returns at once). Anything else
/// (files, sockets) refuses the package.
const ALLOWED_WASI: &[&str] = &[
    "wasi:io/poll",
    "wasi:io/error",
    "wasi:io/streams",
    "wasi:clocks/monotonic-clock",
    "wasi:clocks/wall-clock",
    "wasi:random/random",
    "wasi:random/insecure",
    "wasi:random/insecure-seed",
    "wasi:cli/stdout",
    "wasi:cli/stderr",
    "wasi:cli/stdin",
    "wasi:cli/environment",
    "wasi:cli/exit",
    "wasi:cli/terminal-input",
    "wasi:cli/terminal-output",
    "wasi:cli/terminal-stdin",
    "wasi:cli/terminal-stdout",
    "wasi:cli/terminal-stderr",
];

/// A package that was loaded, kept for the rest of the run.
#[derive(Debug)]
pub struct PackageInfo {
    pub id: &'static str,
    /// Its name (`name` in `mod.toml`, else its id), for its creative tab.
    pub name: &'static str,
    pub version: &'static str,
    /// The weld_api version its component imports (`0.1.P`).
    pub api_version: String,
    /// `(path in the content bundle, bytes)`, `assets/<id>/...`.
    pub assets: Vec<(String, Vec<u8>)>,
    /// Its client part (8f), checked: `(source link, client.wasm)`.
    pub client: Option<(String, Vec<u8>)>,
    /// Its data files, `(data/<namespace>/..., bytes)`, until `data::files` takes them.
    pub data: Vec<(String, Vec<u8>)>,
}

impl PackageInfo {
    /// The weld_api patch it was built for (`api_version`'s `P`).
    #[must_use]
    pub fn api_patch(&self) -> u32 {
        patch_of(&self.api_version).flatten().unwrap_or(0)
    }
}

/// `"0.1"` is `Some(None)`, `"0.1.P"` is `Some(Some(P))`; another minor is `None`.
fn patch_of(version: &str) -> Option<Option<u32>> {
    if version == API_MINOR {
        return Some(None);
    }
    version.strip_prefix(API_MINOR)?.strip_prefix('.')?.parse().ok().map(Some)
}

/// `mod.toml` of a package.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    name: Option<String>,
    version: String,
    mode: String,
    weld_api: String,
    #[serde(default)]
    requires: Vec<String>,
    license: Option<String>,
    /// For the woven form of a `mode = "api"` mod (the same `mod.toml`); a package always registers.
    #[serde(default, rename = "register")]
    _register: bool,
    /// For the woven form too: SteelMC's tests it changes on purpose.
    #[serde(default, rename = "changes_tests")]
    _changes_tests: Vec<String>,
    /// Its client part (8f): the package then holds `client.wasm`.
    client: Option<ClientManifest>,
}

/// `[client]` in a package's `mod.toml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientManifest {
    /// The crate it was built from (used by `weld mod build`; not read here).
    #[serde(rename = "crate")]
    _krate: String,
    /// Where players can read the code, shown when Weld Client asks them to run it.
    source: Option<String>,
}

/// A package read from its zip and checked, before its code runs.
#[derive(Debug)]
pub(crate) struct Package {
    file: String,
    manifest: Manifest,
    /// Its code; `None` for a data-only package.
    wasm: Option<Vec<u8>>,
    assets: Vec<(String, Vec<u8>)>,
    data: Vec<(String, Vec<u8>)>,
    /// `client.wasm`, checked (`client_check`).
    client: Option<Vec<u8>>,
}

// ---- Reading packages ----

/// Reads and checks a package's zip: layout, limits, `mod.toml`.
fn read_package(file: &str, bytes: &[u8]) -> Result<Package, String> {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("not a zip: {e}"))?;
    if zip.len() > MAX_FILES {
        return Err(format!("{} files, more than the {MAX_FILES} allowed", zip.len()));
    }
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i).map_err(|e| format!("entry {i}: {e}"))?;
        let name = entry.name().map_err(|e| format!("entry {i}: {e}"))?.into_owned();
        if name.contains('\\') || name.starts_with('/') || name.split('/').any(|p| p == ".." || p == ".") {
            return Err(format!("`{name}` is not a plain path inside the package"));
        }
        if entry.is_dir() {
            continue;
        }
        if entry.size() > MAX_FILE_BYTES {
            return Err(format!("`{name}` is {} bytes, more than the {MAX_FILE_BYTES} allowed", entry.size()));
        }
        let mut data = Vec::new();
        // Read at most one byte past the limit: the size in the zip's header can lie.
        (&mut entry).take(MAX_FILE_BYTES + 1).read_to_end(&mut data).map_err(|e| format!("`{name}`: {e}"))?;
        if data.len() as u64 > MAX_FILE_BYTES {
            return Err(format!("`{name}` is larger than the {MAX_FILE_BYTES} bytes allowed"));
        }
        total += data.len() as u64;
        if total > MAX_TOTAL_BYTES {
            return Err(format!("its files add up to more than the {MAX_TOTAL_BYTES} bytes allowed"));
        }
        if files.insert(name.clone(), data).is_some() {
            return Err(format!("`{name}` is in it twice"));
        }
    }
    let toml_bytes = files.remove("mod.toml").ok_or("it has no mod.toml")?;
    let text = String::from_utf8(toml_bytes).map_err(|_| "mod.toml is not UTF-8".to_owned())?;
    let manifest: Manifest = toml::from_str(&text).map_err(|e| format!("mod.toml: {e}"))?;
    check_manifest(&manifest)?;
    // A package without code only ships data, and must say which weld_api reads it (it imports nothing to tell).
    let wasm = files.remove("mod.wasm");
    if wasm.is_none() && patch_of(&manifest.weld_api).flatten().is_none_or(|p| p < super::data::DATA_PATCH) {
        return Err(format!(
            "it has no mod.wasm (a package without code must say weld_api = \"{API_MINOR}.{}\" or newer)",
            super::data::DATA_PATCH
        ));
    }
    if let Some(source) = manifest.client.as_ref().and_then(|c| c.source.as_deref())
        && (!source.starts_with("https://") || source.len() > 256 || source.chars().any(char::is_whitespace))
    {
        return Err("mod.toml: [client] source must be an https:// link of at most 256 characters".into());
    }
    // A client part (8f) comes with `[client]` in mod.toml, and is checked here as the build checked it.
    let client = match (&manifest.client, files.remove("client.wasm")) {
        (Some(_), Some(code)) => {
            super::client_check::check(&code)?;
            Some(code)
        }
        (None, None) => None,
        (Some(_), None) => return Err("mod.toml has [client], but the package has no client.wasm".into()),
        (None, Some(_)) => return Err("it has a client.wasm, but mod.toml has no [client]".into()),
    };
    let assets_prefix = format!("assets/{}/", manifest.id);
    let mut assets = Vec::new();
    let mut data = Vec::new();
    for (name, bytes) in files {
        if name.starts_with(&assets_prefix) {
            assets.push((name, bytes));
        } else if name.starts_with("data/") {
            // Any namespace: a mod adds to others' tags and overrides vanilla's files (`data` checks the rest).
            data.push((name, bytes));
        } else {
            return Err(format!(
                "`{name}` doesn't belong in a package (only mod.toml, mod.wasm, client.wasm, {assets_prefix}... and data/...)"
            ));
        }
    }
    Ok(Package { file: file.to_owned(), manifest, wasm, assets, data, client })
}

fn check_manifest(m: &Manifest) -> Result<(), String> {
    let valid = |s: &str| !s.is_empty() && s.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_'));
    if !valid(&m.id) {
        return Err(format!("mod.toml: id \"{}\" must be a-z, 0-9 and _", m.id));
    }
    if m.mode != "api" {
        return Err(format!("mod.toml: mode is \"{}\"; a package must be mode = \"api\"", m.mode));
    }
    match patch_of(&m.weld_api) {
        None => {
            return Err(format!(
                "mod.toml: built for weld_api {}, but this server has weld_api {API_MINOR}.{API_PATCH}",
                m.weld_api
            ));
        }
        Some(Some(p)) if p > API_PATCH => {
            return Err(format!(
                "mod.toml: built for weld_api {}, newer than this server's weld_api {API_MINOR}.{API_PATCH}",
                m.weld_api
            ));
        }
        Some(_) => {}
    }
    if let Some(bad) = m.requires.iter().find(|r| !valid(r)) {
        return Err(format!("mod.toml: requires \"{bad}\", which is not a mod id"));
    }
    let _ = (&m.name, &m.license);
    Ok(())
}

/// Checks what the component imports: `weld:api` at a version this server has, and only the allowed
/// WASI interfaces. Returns the `weld:api` version it was built for (mod.toml's if it imports none).
fn check_imports(engine: &Engine, component: &Component, manifest: &Manifest) -> Result<String, String> {
    let mut api: Option<String> = None;
    for (name, item) in component.component_type().imports(engine) {
        // A type the exports use (`use-context`): names a type, reaches nothing.
        if matches!(item.ty, wasmtime::component::types::ComponentItem::Type(_) | wasmtime::component::types::ComponentItem::Resource(_)) {
            continue;
        }
        let (iface, version) = name.split_once('@').unwrap_or((name, ""));
        if iface.starts_with("weld:api/") {
            let Some(patch) = version.strip_prefix("0.1.").and_then(|p| p.parse::<u32>().ok()) else {
                return Err(format!(
                    "its code was built for weld_api {version}, but this server has weld_api {API_MINOR}.{API_PATCH}"
                ));
            };
            if patch > API_PATCH {
                return Err(format!(
                    "its code was built for weld_api {version}, newer than this server's weld_api {API_MINOR}.{API_PATCH}"
                ));
            }
            api = Some(version.to_owned());
        } else if iface.starts_with("wasi:") {
            if !ALLOWED_WASI.contains(&iface) {
                return Err(format!(
                    "its code imports `{name}`, which mods may not use (no files, network or other system access)"
                ));
            }
        } else {
            return Err(format!("its code imports `{name}`, which this server doesn't provide"));
        }
    }
    // A mod that never calls the server imports no weld:api: mod.toml's version stands. Else the newer of the
    // two (mod.toml may name a patch: api.md 9a).
    let Some(api) = api else { return Ok(manifest.weld_api.clone()) };
    if !api.starts_with(&format!("{API_MINOR}.")) {
        return Err(format!("mod.toml says weld_api {}, but its code was built for {api}", manifest.weld_api));
    }
    let named = patch_of(&manifest.weld_api).flatten();
    Ok(match named {
        Some(p) if patch_of(&api).flatten().is_some_and(|a| p > a) => manifest.weld_api.clone(),
        _ => api,
    })
}

/// Orders packages: a package's `requires` first, then by id. Errors name the package.
fn load_order(mut packages: Vec<Package>, woven: &[&str]) -> (Vec<Package>, Vec<String>) {
    let mut errors = Vec::new();
    packages.sort_by(|a, b| a.manifest.id.cmp(&b.manifest.id));
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut unique = Vec::new();
    for p in packages {
        let id = &p.manifest.id;
        if woven.contains(&id.as_str()) {
            errors.push(format!("package {}: mod `{id}` is also built into this server; a mod is either woven or a package", p.file));
        } else if !seen.insert(id.clone()) {
            errors.push(format!("package {}: another package is also mod `{id}`", p.file));
        } else {
            unique.push(p);
        }
    }
    let ids: BTreeSet<String> = unique.iter().map(|p| p.manifest.id.clone()).collect();
    let mut ordered: Vec<Package> = Vec::new();
    let mut placed: BTreeSet<String> = BTreeSet::new();
    let mut rest = unique;
    loop {
        let before = rest.len();
        let mut still = Vec::new();
        for p in rest {
            let missing: Vec<&String> =
                p.manifest.requires.iter().filter(|r| !woven.contains(&r.as_str()) && !ids.contains(*r)).collect();
            if !missing.is_empty() {
                let list = missing.iter().map(|m| format!("`{m}`")).collect::<Vec<_>>().join(", ");
                errors.push(format!("mod `{}`: requires {list}, which this server doesn't have", p.manifest.id));
                continue;
            }
            if p.manifest.requires.iter().all(|r| woven.contains(&r.as_str()) || placed.contains(r)) {
                placed.insert(p.manifest.id.clone());
                ordered.push(p);
            } else {
                still.push(p);
            }
        }
        rest = still;
        if rest.is_empty() || rest.len() == before {
            break;
        }
    }
    for p in rest {
        errors.push(format!("mod `{}`: its `requires` go round in a circle", p.manifest.id));
    }
    (ordered, errors)
}

// ---- The host side of the interface ----

/// What `register` asked for, replayed into the `Registrar` afterwards (in order: ids follow it).
#[derive(Debug, Clone)]
enum Op {
    Block(BlockSpec),
    Item(ItemSpec),
    BlockItem(u32),
    BlockTag(String, u32),
    ItemTag(String, u32),
    MigrateProperty(u32, String, String),
    MigrateState(u32, String, String, String),
    MigrateRename(String, u32),
    MigrateItem(String, u32),
    MigrateEntry(String, String, String),
    /// The mod's creative tab (0.1.8): its icon, its name.
    TabIcon(String),
    TabName(String),
    /// A game event handler (0.1.3): which event, and the mod's handler number.
    Event(EventKind, u32),
    /// Changing another block's drops (0.1.5).
    ChangeDrops(String, super::loot::Loot),
    /// A vanilla block that keeps a screen, by number.
    KeepIn(String, u32),
    ChangeLoot(String, super::loot::Loot),
    /// A `blocks-each` handler (0.1.5): the tag, if any, and the handler number.
    Each(Option<String>, u32),
    /// A mod screen (0.1.9).
    Menu(MenuSpec),
    /// A sound (0.1.19): its name, subtitle and range.
    Sound(String, Option<String>, Option<f32>),
    /// An attribute, and a change to one of vanilla's (0.1.19).
    Attribute(String, super::attributes::AttributeSpec),
    ChangeAttribute(String, super::attributes::AttributeSpec),
    /// A set of blocks or a kind of wood (0.1.19).
    Set(super::set_model::SetSpec),
    /// An ore (0.1.19).
    Ore(String, super::features::OreSpec),
    Biome(String, super::biomes::BiomeSpec),
    Dimension(String, super::dimensions::DimensionSpec),
    Building(String, super::structures::BuildingSpec),
    AddToPool(String, String, u32),
    AddToSet(String, String, u32),
    DontGenerateStructure(String),
    /// A placed feature for biomes, in this step, or out of them (0.1.19).
    Generate(String, Option<super::features::Step>, String),
    /// An enchantment the package has code for (0.1.19).
    EnchantmentCode(String),
    /// An extra slot: its name, how many, what it's called, its picture (0.1.19).
    ExtraSlot(String, u32, Option<String>, Option<String>),
    /// A kind of recipes (0.1.19).
    RecipeKind(super::recipe_model::KindSpec),
    /// An effect with its hooks, and a potion (0.1.19).
    Effect(String, super::effects::EffectSpec, super::effects::WasmHooks),
    Potion(String, super::effects::PotionSpec),
    /// A mob, and what it drops (0.1.19).
    Mob(String, super::mobs::MobSpec, Option<super::loot::Loot>, super::mob_code::Code),
    /// A particle (0.1.19).
    Particle(String, super::particles::Look),
    /// A HUD element and a key (0.1.10).
    Hud(HudSpec),
    Key(KeySpec),
    /// A handler of messages from the mod's client part (0.1.12): the channel and the handler number.
    ClientMessage(String, u32),
    /// A handler of what searches find, and a place for what a player carries (0.1.19).
    Found(u32),
    Carried(String),
    /// A handler of one of the events of `happenings` (0.1.19).
    Happening(super::happenings::Kind, bool, u32),
    /// A saved data key (0.1.15).
    Data(super::saved::Scope, String),
    /// One of the mod's own permissions (0.1.16).
    Permission(String),
    /// A command (0.1.16).
    Command(CommandWire),
}

/// A HUD element being built by a package (the `hud-builder` resource), replayed onto `Registrar::hud`.
#[derive(Debug, Clone, Default)]
pub struct HudSpec {
    name: String,
    steps: Vec<HudStep>,
}

#[derive(Debug, Clone)]
enum HudStep {
    Bar(String),
    Text(u32),
    Icon(String),
    At(super::hud::Anchor, i32, i32),
}

/// A key being built by a package (the `key-builder` resource), replayed onto `Registrar::key`.
#[derive(Debug, Clone, Default)]
pub struct KeySpec {
    name: String,
    display: Option<String>,
    default: Option<String>,
    on_pressed: Option<u32>,
    on_released: Option<u32>,
    /// Every how many ticks, and the hook (0.1.11).
    on_held: Option<(u32, u32)>,
}

/// A command being built by a package (the `command-builder` resource, 0.1.16), replayed onto
/// `Registrar::command`: its nodes in order, 0 the command itself, each pointing at its parent.
#[derive(Debug, Clone, Default)]
pub struct CommandWire {
    name: String,
    everyone: bool,
    aliases: Vec<String>,
    nodes: Vec<WireNode>,
    /// Mistakes met while building (a node under one that doesn't exist).
    errors: Vec<String>,
}

#[derive(Debug, Clone, Default)]
struct WireNode {
    parent: usize,
    /// A literal's word, or an argument's name.
    name: String,
    /// An argument's kind and bounds; `None` for a literal.
    arg: Option<(String, Option<f64>, Option<f64>)>,
    executes: Option<u32>,
    needs_permission: bool,
    optional: bool,
    suggest: Vec<String>,
    suggest_with: Option<u32>,
}

/// A mod screen being built by a package (the `menu-builder` resource): its calls, replayed onto
/// `Registrar::menu` in order (the same builder a woven mod uses, so the same checks).
#[derive(Debug, Clone, Default)]
pub struct MenuSpec {
    name: String,
    steps: Vec<MenuStep>,
}

#[derive(Debug, Clone)]
enum MenuStep {
    Size(i32, i32),
    Background(String),
    TitleAt(i32, i32),
    Slot(String, i32, i32),
    Slots(String, i32, i32, i32, i32),
    Accepts(String),
    AcceptsTag(String),
    TakeOnly,
    PlayerInventory(i32, i32),
    ShiftClick(String, Vec<String>, bool),
    Fallback,
    Progress(String, i32, i32, i32, i32, String),
    Max(i32),
    Towards(weld::api::registrar::Towards),
    Button(String, i32, i32, i32, i32),
    Label(String),
    Reach,
    OnButton(u32),
    OnTick(u32),
}

#[derive(Debug, Clone, Copy)]
enum EventKind {
    BlockBreak,
    BlockBroken,
    BlockPlaced,
    PlayerJoined,
    PlayerLeft,
    Loot,
    EntityDamage,
    EntityDamaged,
    EntityDeath,
    ServerTick,
    ServerStarted,
    ServerStopping,
    ItemUse,
    BlockUse,
    EntityUse,
    Chat,
    PlayerTick,
    WornChanged,
    PlayerRespawned,
    DimensionChanged,
    Advancement,
}

/// A block being built by a package (the `block-builder` resource).
#[derive(Debug, Clone, Default)]
pub struct BlockSpec {
    name: String,
    copy_of: Option<String>,
    looks_like: Option<String>,
    display: Option<String>,
    settings: Vec<Setting>,
    light: Vec<LightRule>,
    drops: Option<DeclaredDrops>,
    mined: Option<(super::loot::Tool, super::loot::Tier)>,
    vanilla: bool,
    hooks: super::hooks::WasmHooks,
    /// Its own sounds (0.1.19).
    sounds: Option<super::sounds::BlockSounds>,
    /// What an axe makes of it, and the trees it grows (0.1.19).
    strips_to: Option<String>,
    grows: Vec<String>,
    /// Its own states and shape (0.1.19).
    own: super::block_states::OwnStates,
    /// What it keeps (0.1.18), in the order the package said it.
    keeps: Vec<KeepsCall>,
}

/// One `keeps`, `slot` (or rule of one) or `number` call.
#[derive(Debug, Clone)]
enum KeepsCall {
    Menu(u32),
    InHand,
    Slot(String),
    Accepts(String),
    AcceptsTag(String),
    TakeOnly,
    Slots(String, u32),
    Holds,
    Shows(String, f32, f32, f32),
    ShownSize(f32),
    ShownFlat,
    ShownSpins,
    Number(String, i32),
}

#[derive(Debug, Clone, Copy)]
enum Setting {
    Strength(f32),
    Hardness(f32),
    BlastResistance(f32),
    Friction(f32),
    RequiresTool(bool),
}

/// A block's light (0.1.7), in the order the package set it.
#[derive(Debug, Clone)]
enum LightRule {
    Every(u8),
    When(String, String, u8),
}

#[derive(Debug, Clone)]
enum DeclaredDrops {
    /// 0.1.0's `drops-like`.
    Like(String),
    /// 0.1.0's `drops-nothing`.
    Nothing,
    /// 0.1.1's `drops`, read back from its nodes.
    Loot(super::loot::Loot),
}

/// An item being built by a package (the `item-builder` resource).
#[derive(Debug, Clone, Default)]
pub struct ItemSpec {
    name: String,
    copy_of: Option<String>,
    looks_like: Option<String>,
    display: Option<String>,
    model: Option<String>,
    settings: super::settings::ItemSettings,
    worn: Vec<(String, super::worn_code::WornSpec, super::worn_code::WasmHooks)>,
    places: Option<u32>,
    throws: Option<(super::thrown::ThrowSpec, Option<u32>)>,
    keeps: Option<u32>,
}

/// A package's store data.
struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    owner: &'static str,
    ops: Vec<Op>,
    blocks: u32,
    items: u32,
    menus: u32,
    huds: u32,
    keys: u32,
    /// Its settings and file, while `register` runs.
    settings: Option<super::settings_file::ModSettings>,
    /// The settings it read while registering, by number.
    settings_read: Vec<u32>,
    /// A mistake in how the mod used the interface (not a registration mistake), reported after.
    misuse: Vec<String>,
    /// What it prints, to the log line by line.
    stdout: LogPipe,
    stderr: LogPipe,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

impl State {
    fn block_spec(&mut self, r: &Resource<BlockSpec>) -> Option<&mut BlockSpec> {
        match self.table.get_mut(r) {
            Ok(s) => Some(s),
            Err(e) => {
                self.misuse.push(format!("a block builder: {e}"));
                None
            }
        }
    }
    fn item_spec(&mut self, r: &Resource<ItemSpec>) -> Option<&mut ItemSpec> {
        match self.table.get_mut(r) {
            Ok(s) => Some(s),
            Err(e) => {
                self.misuse.push(format!("an item builder: {e}"));
                None
            }
        }
    }
}

fn own_states(own: weld::api::registrar::OwnStates) -> super::block_states::OwnStates {
    use super::block_states::{Faces, OwnStates, ShapeRule, Values};
    use weld::api::registrar as w;
    OwnStates {
        states: own
            .states
            .into_iter()
            .map(|(name, values)| {
                let values = match values {
                    w::StateValues::Words(words) => Values::Words(words),
                    w::StateValues::Number((from, to)) => Values::Number(from, to),
                    w::StateValues::Flag => Values::Flag,
                };
                (name, values)
            })
            .collect(),
        faces: match own.faces {
            w::Faces::Nowhere => Faces::Nowhere,
            w::Faces::Player => Faces::Player,
            w::Faces::All => Faces::All,
            w::Faces::Axis => Faces::Axis,
        },
        waterlogged: own.waterlogged,
        two_high: own.two_high,
        no_collision: own.no_collision,
        see_through: own.see_through,
        in_a_row: own.in_a_row,
        connects: own.connects,
        stands: own.stands,
        walls: own.walls,
        grows: own.grows,
        shapes: own.shapes.into_iter().map(|r| ShapeRule { when: r.when, also: r.also, boxes: r.boxes.into_iter().map(|(a, b, c, d, e, f)| [a, b, c, d, e, f]).collect() }).collect(),
    }
}

impl weld::api::registrar::HostBlockBuilder for State {
    fn new(&mut self, name: String) -> Resource<BlockSpec> {
        self.table.push(BlockSpec { name, ..BlockSpec::default() }).expect("the resource table has room")
    }
    fn copy_of(&mut self, r: Resource<BlockSpec>, key: String) {
        if let Some(s) = self.block_spec(&r) {
            s.copy_of = Some(key);
        }
    }
    fn looks_like(&mut self, r: Resource<BlockSpec>, key: String) {
        if let Some(s) = self.block_spec(&r) {
            s.looks_like = Some(key);
        }
    }
    fn name(&mut self, r: Resource<BlockSpec>, display: String) {
        if let Some(s) = self.block_spec(&r) {
            s.display = Some(display);
        }
    }
    fn strength(&mut self, r: Resource<BlockSpec>, value: f32) {
        if let Some(s) = self.block_spec(&r) {
            s.settings.push(Setting::Strength(value));
        }
    }
    fn hardness(&mut self, r: Resource<BlockSpec>, value: f32) {
        if let Some(s) = self.block_spec(&r) {
            s.settings.push(Setting::Hardness(value));
        }
    }
    fn blast_resistance(&mut self, r: Resource<BlockSpec>, value: f32) {
        if let Some(s) = self.block_spec(&r) {
            s.settings.push(Setting::BlastResistance(value));
        }
    }
    fn friction(&mut self, r: Resource<BlockSpec>, value: f32) {
        if let Some(s) = self.block_spec(&r) {
            s.settings.push(Setting::Friction(value));
        }
    }
    fn sounds(&mut self, r: Resource<BlockSpec>, s: weld::api::registrar::BlockSounds) {
        if let Some(spec) = self.block_spec(&r) {
            let sounds = [s.break_, s.step, s.place, s.hit, s.fall];
            spec.sounds = Some(super::sounds::BlockSounds { like: s.like, sounds, volume: s.volume, pitch: s.pitch });
        }
    }
    fn light(&mut self, r: Resource<BlockSpec>, level: u8) {
        if let Some(s) = self.block_spec(&r) {
            s.light.push(LightRule::Every(level));
        }
    }
    fn light_when(&mut self, r: Resource<BlockSpec>, property: String, value: String, level: u8) {
        if let Some(s) = self.block_spec(&r) {
            s.light.push(LightRule::When(property, value, level));
        }
    }
    fn mined_with(&mut self, r: Resource<BlockSpec>, tool: weld::api::loot::Tool, tier: weld::api::loot::Tier) {
        if let Some(s) = self.block_spec(&r) {
            s.mined = Some((wire::tool(tool), wire::tier(tier)));
        }
    }
    fn strips_to(&mut self, r: Resource<BlockSpec>, block: String) {
        if let Some(s) = self.block_spec(&r) {
            s.strips_to = Some(block);
        }
    }
    fn grows_tree(&mut self, r: Resource<BlockSpec>, feature: String) {
        if let Some(s) = self.block_spec(&r) {
            s.grows.push(feature);
        }
    }
    fn vanilla_behavior(&mut self, r: Resource<BlockSpec>) {
        if let Some(s) = self.block_spec(&r) {
            s.vanilla = true;
        }
    }
    fn drops(&mut self, r: Resource<BlockSpec>, loot: Vec<weld::api::loot::LootNode>) {
        let nodes: Vec<_> = loot.into_iter().map(wire::node).collect();
        match super::loot::Loot::from_nodes(&nodes) {
            Ok(loot) => {
                if let Some(s) = self.block_spec(&r) {
                    s.drops = Some(DeclaredDrops::Loot(loot));
                }
            }
            Err(e) => self.misuse.push(format!("a block's drops: {e}")),
        }
    }
    fn on_used(&mut self, r: Resource<BlockSpec>, hook: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.hooks.used = Some(hook);
        }
    }
    fn on_drops(&mut self, r: Resource<BlockSpec>, hook: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.hooks.drops = Some(hook);
        }
    }
    fn on_placed(&mut self, r: Resource<BlockSpec>, hook: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.hooks.placed = Some(hook);
        }
    }
    fn on_neighbor_changed(&mut self, r: Resource<BlockSpec>, hook: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.hooks.neighbor_changed = Some(hook);
        }
    }
    fn on_scheduled_tick(&mut self, r: Resource<BlockSpec>, hook: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.hooks.scheduled_tick = Some(hook);
        }
    }
    fn on_random_tick(&mut self, r: Resource<BlockSpec>, hook: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.hooks.random_tick = Some(hook);
        }
    }
    fn keeps(&mut self, r: Resource<BlockSpec>, menu: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::Menu(menu));
        }
    }
    fn slot(&mut self, r: Resource<BlockSpec>, name: String) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::Slot(name));
        }
    }
    fn accepts(&mut self, r: Resource<BlockSpec>, item: String) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::Accepts(item));
        }
    }
    fn accepts_tag(&mut self, r: Resource<BlockSpec>, tag: String) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::AcceptsTag(tag));
        }
    }
    fn take_only(&mut self, r: Resource<BlockSpec>) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::TakeOnly);
        }
    }
    fn slots(&mut self, r: Resource<BlockSpec>, name: String, count: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::Slots(name, count));
        }
    }
    fn keeps_items_when_broken(&mut self, r: Resource<BlockSpec>) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::Holds);
        }
    }
    fn opens_in_hand(&mut self, r: Resource<BlockSpec>) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::InHand);
        }
    }
    fn shows(&mut self, r: Resource<BlockSpec>, slot: String, x: f32, y: f32, z: f32) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::Shows(slot, x, y, z));
        }
    }
    fn shown_size(&mut self, r: Resource<BlockSpec>, blocks: f32) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::ShownSize(blocks));
        }
    }
    fn shown_flat(&mut self, r: Resource<BlockSpec>) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::ShownFlat);
        }
    }
    fn shown_spins(&mut self, r: Resource<BlockSpec>) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::ShownSpins);
        }
    }
    fn number(&mut self, r: Resource<BlockSpec>, name: String, max: i32) {
        if let Some(s) = self.block_spec(&r) {
            s.keeps.push(KeepsCall::Number(name, max));
        }
    }
    fn on_block_tick(&mut self, r: Resource<BlockSpec>, hook: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.hooks.block_tick = Some(hook);
        }
    }
    fn placed_as(&mut self, r: Resource<BlockSpec>, hook: u32) {
        if let Some(s) = self.block_spec(&r) {
            s.hooks.placed_as = Some(hook);
        }
    }
    fn own_states(&mut self, r: Resource<BlockSpec>, own: weld::api::registrar::OwnStates) {
        if let Some(s) = self.block_spec(&r) {
            s.own = own_states(own);
        }
    }
    fn requires_tool(&mut self, r: Resource<BlockSpec>, value: bool) {
        if let Some(s) = self.block_spec(&r) {
            s.settings.push(Setting::RequiresTool(value));
        }
    }
    fn drops_like(&mut self, r: Resource<BlockSpec>, key: String) {
        if let Some(s) = self.block_spec(&r) {
            s.drops = Some(DeclaredDrops::Like(key));
        }
    }
    fn drops_nothing(&mut self, r: Resource<BlockSpec>) {
        if let Some(s) = self.block_spec(&r) {
            s.drops = Some(DeclaredDrops::Nothing);
        }
    }
    fn register(&mut self, r: Resource<BlockSpec>) -> u32 {
        let spec = self.block_spec(&r).cloned().unwrap_or_default();
        self.ops.push(Op::Block(spec));
        self.blocks += 1;
        self.blocks - 1
    }
    fn drop(&mut self, r: Resource<BlockSpec>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl weld::api::registrar::HostItemBuilder for State {
    fn new(&mut self, name: String) -> Resource<ItemSpec> {
        self.table.push(ItemSpec { name, ..ItemSpec::default() }).expect("the resource table has room")
    }
    fn copy_of(&mut self, r: Resource<ItemSpec>, key: String) {
        if let Some(s) = self.item_spec(&r) {
            s.copy_of = Some(key);
        }
    }
    fn looks_like(&mut self, r: Resource<ItemSpec>, key: String) {
        if let Some(s) = self.item_spec(&r) {
            s.looks_like = Some(key);
        }
    }
    fn name(&mut self, r: Resource<ItemSpec>, display: String) {
        if let Some(s) = self.item_spec(&r) {
            s.display = Some(display);
        }
    }
    fn model(&mut self, r: Resource<ItemSpec>, key: String) {
        if let Some(s) = self.item_spec(&r) {
            s.model = Some(key);
        }
    }
    fn stack_size(&mut self, r: Resource<ItemSpec>, count: u32) {
        if let Some(s) = self.item_spec(&r) {
            s.settings.stack_size = Some(i32::try_from(count).unwrap_or(i32::MAX));
        }
    }
    fn durability(&mut self, r: Resource<ItemSpec>, uses: u32) {
        if let Some(s) = self.item_spec(&r) {
            s.settings.durability = Some(i32::try_from(uses).unwrap_or(i32::MAX));
        }
    }
    fn food(&mut self, r: Resource<ItemSpec>, nutrition: u32, saturation: f32) {
        if let Some(s) = self.item_spec(&r) {
            s.settings.food = Some((i32::try_from(nutrition).unwrap_or(i32::MAX), saturation));
        }
    }
    fn throws(&mut self, r: Resource<ItemSpec>, t: weld::api::registrar::ThrowParts) {
        if let Some(s) = self.item_spec(&r) {
            s.throws = Some((super::thrown::ThrowSpec { speed: t.speed, spread: t.spread, gravity: t.gravity, damage: t.damage, sound: t.sound }, t.on_hit));
        }
    }
    fn keeps(&mut self, r: Resource<ItemSpec>, menu: u32) {
        if let Some(s) = self.item_spec(&r) {
            s.keeps = Some(menu);
        }
    }
    fn places(&mut self, r: Resource<ItemSpec>, block: u32) {
        if let Some(s) = self.item_spec(&r) {
            s.places = Some(block);
        }
    }
    fn gear(&mut self, r: Resource<ItemSpec>, p: weld::api::registrar::GearParts) {
        use super::gear::{Gear, GearSpec};
        use weld::api::registrar::GearKind as G;
        let kind = |g| match g {
            G::Pickaxe => Gear::Pickaxe,
            G::Axe => Gear::Axe,
            G::Shovel => Gear::Shovel,
            G::Hoe => Gear::Hoe,
            G::Sword => Gear::Sword,
            G::Helmet => Gear::Helmet,
            G::Chestplate => Gear::Chestplate,
            G::Leggings => Gear::Leggings,
            G::Boots => Gear::Boots,
        };
        let gear = GearSpec {
            like: p.like.map(|(g, t)| (kind(g), wire::tier(t))),
            also: p.also.into_iter().map(wire::tool).collect(),
            made_of: p.made_of,
            repaired_with: p.repaired_with,
            speed: p.speed,
            attack: p.attack,
            enchantable: p.enchantable,
            protection: p.protection,
            toughness: p.toughness,
            steady: p.knockback_resistance,
            worn_texture: p.worn_texture,
            always_edible: p.always_edible,
            eaten_in: p.eaten_in,
            drunk: p.drunk,
            effects: p.effects,
            leaves: p.leaves,
        };
        if let Some(s) = self.item_spec(&r) {
            s.settings.gear = gear;
        }
    }
    fn extra_slot(&mut self, r: Resource<ItemSpec>, slot: String, p: weld::api::registrar::WornParts) {
        let modifiers = p.modifiers.into_iter().map(|(attribute, how, amount)| (attribute, hook_wire::change_how(how), amount)).collect();
        let drawn = p.drawn.into_iter().map(|d| super::worn_code::Drawn { part: wire::body_part(d.part), at: d.at.into(), scale: d.scale, turned: d.turned.into() }).collect();
        let spec = super::worn_code::WornSpec { keeps: p.keeps_on_death, only_one: p.only_one, glides: p.glides, modifiers, effects: p.effects, drawn, wings: p.wings };
        let hooks = super::worn_code::WasmHooks { every: p.on_tick, put_on: p.on_put_on, taken_off: p.on_taken_off, can_wear: p.can_wear };
        if let Some(s) = self.item_spec(&r) {
            s.worn.push((slot, spec, hooks));
        }
    }
    fn fire_resistant(&mut self, r: Resource<ItemSpec>) {
        if let Some(s) = self.item_spec(&r) {
            s.settings.fire_resistant = true;
        }
    }
    fn trim_material(&mut self, r: Resource<ItemSpec>, name: String) {
        if let Some(s) = self.item_spec(&r) {
            s.settings.trim_material = Some(name);
        }
    }
    fn plays(&mut self, r: Resource<ItemSpec>, song: String) {
        if let Some(s) = self.item_spec(&r) {
            s.settings.plays = Some(song);
        }
    }
    fn banner_patterns(&mut self, r: Resource<ItemSpec>, patterns: String) {
        if let Some(s) = self.item_spec(&r) {
            s.settings.banner_patterns = Some(patterns);
        }
    }
    fn modifier(&mut self, r: Resource<ItemSpec>, attribute: String, how: weld::api::hooks::ChangeHow, amount: f64, worn: weld::api::registrar::WornIn) {
        use super::attributes::WornIn as W;
        use weld::api::registrar::WornIn as I;
        let worn = match worn {
            I::Any => W::Any,
            I::MainHand => W::MainHand,
            I::OffHand => W::OffHand,
            I::Hand => W::Hand,
            I::Feet => W::Feet,
            I::Legs => W::Legs,
            I::Chest => W::Chest,
            I::Head => W::Head,
            I::Armor => W::Armor,
            I::Body => W::Body,
            I::Saddle => W::Saddle,
        };
        if let Some(s) = self.item_spec(&r) {
            s.settings.modifiers.push((attribute, hook_wire::change_how(how), amount, worn));
        }
    }
    fn register(&mut self, r: Resource<ItemSpec>) -> u32 {
        let spec = self.item_spec(&r).cloned().unwrap_or_default();
        self.ops.push(Op::Item(spec));
        self.items += 1;
        self.items - 1
    }
    fn drop(&mut self, r: Resource<ItemSpec>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl State {
    fn menu_step(&mut self, r: &Resource<MenuSpec>, step: MenuStep) {
        match self.table.get_mut(r) {
            Ok(s) => s.steps.push(step),
            Err(e) => self.misuse.push(format!("a menu builder: {e}")),
        }
    }
}

impl weld::api::registrar::HostMenuBuilder for State {
    fn new(&mut self, name: String) -> Resource<MenuSpec> {
        self.table.push(MenuSpec { name, steps: Vec::new() }).expect("the resource table has room")
    }
    fn size(&mut self, r: Resource<MenuSpec>, width: i32, height: i32) {
        self.menu_step(&r, MenuStep::Size(width, height));
    }
    fn background(&mut self, r: Resource<MenuSpec>, texture: String) {
        self.menu_step(&r, MenuStep::Background(texture));
    }
    fn title_at(&mut self, r: Resource<MenuSpec>, x: i32, y: i32) {
        self.menu_step(&r, MenuStep::TitleAt(x, y));
    }
    fn slot(&mut self, r: Resource<MenuSpec>, name: String, x: i32, y: i32) {
        self.menu_step(&r, MenuStep::Slot(name, x, y));
    }
    fn slots(&mut self, r: Resource<MenuSpec>, name: String, x: i32, y: i32, columns: i32, rows: i32) {
        self.menu_step(&r, MenuStep::Slots(name, x, y, columns, rows));
    }
    fn accepts(&mut self, r: Resource<MenuSpec>, item: String) {
        self.menu_step(&r, MenuStep::Accepts(item));
    }
    fn accepts_tag(&mut self, r: Resource<MenuSpec>, tag: String) {
        self.menu_step(&r, MenuStep::AcceptsTag(tag));
    }
    fn take_only(&mut self, r: Resource<MenuSpec>) {
        self.menu_step(&r, MenuStep::TakeOnly);
    }
    fn player_inventory(&mut self, r: Resource<MenuSpec>, x: i32, y: i32) {
        self.menu_step(&r, MenuStep::PlayerInventory(x, y));
    }
    fn shift_click(&mut self, r: Resource<MenuSpec>, from: String, to: Vec<String>, backward: bool) {
        self.menu_step(&r, MenuStep::ShiftClick(from, to, backward));
    }
    fn inventory_hotbar_fallback(&mut self, r: Resource<MenuSpec>) {
        self.menu_step(&r, MenuStep::Fallback);
    }
    fn progress(&mut self, r: Resource<MenuSpec>, name: String, x: i32, y: i32, width: i32, height: i32, sprite: String) {
        self.menu_step(&r, MenuStep::Progress(name, x, y, width, height, sprite));
    }
    fn max(&mut self, r: Resource<MenuSpec>, max: i32) {
        self.menu_step(&r, MenuStep::Max(max));
    }
    fn towards(&mut self, r: Resource<MenuSpec>, direction: weld::api::registrar::Towards) {
        self.menu_step(&r, MenuStep::Towards(direction));
    }
    fn button(&mut self, r: Resource<MenuSpec>, name: String, x: i32, y: i32, width: i32, height: i32) {
        self.menu_step(&r, MenuStep::Button(name, x, y, width, height));
    }
    fn label(&mut self, r: Resource<MenuSpec>, text: String) {
        self.menu_step(&r, MenuStep::Label(text));
    }
    fn reach_from_block(&mut self, r: Resource<MenuSpec>) {
        self.menu_step(&r, MenuStep::Reach);
    }
    fn on_button(&mut self, r: Resource<MenuSpec>, hook: u32) {
        self.menu_step(&r, MenuStep::OnButton(hook));
    }
    fn on_tick(&mut self, r: Resource<MenuSpec>, hook: u32) {
        self.menu_step(&r, MenuStep::OnTick(hook));
    }
    fn register(&mut self, r: Resource<MenuSpec>) -> u32 {
        let spec = self.table.get(&r).cloned().unwrap_or_default();
        self.ops.push(Op::Menu(spec));
        self.menus += 1;
        self.menus - 1
    }
    fn drop(&mut self, r: Resource<MenuSpec>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl State {
    fn hud_step(&mut self, r: &Resource<HudSpec>, step: HudStep) {
        match self.table.get_mut(r) {
            Ok(s) => s.steps.push(step),
            Err(e) => self.misuse.push(format!("a HUD builder: {e}")),
        }
    }
    fn key_step(&mut self, r: &Resource<KeySpec>, f: impl FnOnce(&mut KeySpec)) {
        match self.table.get_mut(r) {
            Ok(s) => f(s),
            Err(e) => self.misuse.push(format!("a key builder: {e}")),
        }
    }
}

impl weld::api::registrar::HostHudBuilder for State {
    fn new(&mut self, name: String) -> Resource<HudSpec> {
        self.table.push(HudSpec { name, steps: Vec::new() }).expect("the resource table has room")
    }
    fn bar(&mut self, r: Resource<HudSpec>, sprite: String) {
        self.hud_step(&r, HudStep::Bar(sprite));
    }
    fn text(&mut self, r: Resource<HudSpec>, max_chars: u32) {
        self.hud_step(&r, HudStep::Text(max_chars));
    }
    fn icon(&mut self, r: Resource<HudSpec>, sprite: String) {
        self.hud_step(&r, HudStep::Icon(sprite));
    }
    fn at(&mut self, r: Resource<HudSpec>, anchor: weld::api::registrar::Anchor, x: i32, y: i32) {
        self.hud_step(&r, HudStep::At(wire::anchor(anchor), x, y));
    }
    fn register(&mut self, r: Resource<HudSpec>) -> u32 {
        let spec = self.table.get(&r).cloned().unwrap_or_default();
        self.ops.push(Op::Hud(spec));
        self.huds += 1;
        self.huds - 1
    }
    fn drop(&mut self, r: Resource<HudSpec>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl weld::api::registrar::HostKeyBuilder for State {
    fn new(&mut self, name: String) -> Resource<KeySpec> {
        self.table.push(KeySpec { name, ..KeySpec::default() }).expect("the resource table has room")
    }
    fn name(&mut self, r: Resource<KeySpec>, display: String) {
        self.key_step(&r, |s| s.display = Some(display));
    }
    fn default_key(&mut self, r: Resource<KeySpec>, key: String) {
        self.key_step(&r, |s| s.default = Some(key));
    }
    fn on_pressed(&mut self, r: Resource<KeySpec>, hook: u32) {
        self.key_step(&r, |s| s.on_pressed = Some(hook));
    }
    fn on_released(&mut self, r: Resource<KeySpec>, hook: u32) {
        self.key_step(&r, |s| s.on_released = Some(hook));
    }
    fn on_held(&mut self, r: Resource<KeySpec>, every: u32, hook: u32) {
        self.key_step(&r, |s| s.on_held = Some((every, hook)));
    }
    fn register(&mut self, r: Resource<KeySpec>) -> u32 {
        let spec = self.table.get(&r).cloned().unwrap_or_default();
        self.ops.push(Op::Key(spec));
        self.keys += 1;
        self.keys - 1
    }
    fn drop(&mut self, r: Resource<KeySpec>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl State {
    fn command_node(&mut self, r: &Resource<CommandWire>, node: u32, f: impl FnOnce(&mut WireNode)) {
        if let Ok(c) = self.table.get_mut(r) {
            match c.nodes.get_mut(node as usize) {
                Some(n) => f(n),
                None => c.errors.push(format!("node {node} doesn't exist")),
            }
        }
    }
}

impl weld::api::registrar::HostCommandBuilder for State {
    fn new(&mut self, name: String) -> Resource<CommandWire> {
        let root = WireNode { name: name.clone(), ..WireNode::default() };
        self.table.push(CommandWire { name, nodes: vec![root], ..CommandWire::default() }).expect("the resource table has room")
    }
    fn everyone(&mut self, r: Resource<CommandWire>) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.everyone = true;
        }
    }
    fn alias(&mut self, r: Resource<CommandWire>, name: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.aliases.push(name);
        }
    }
    fn node(&mut self, r: Resource<CommandWire>, parent: u32, kind: weld::api::registrar::NodeKind) -> u32 {
        use weld::api::registrar::NodeKind as K;
        let Ok(c) = self.table.get_mut(&r) else { return 0 };
        if parent as usize >= c.nodes.len() {
            c.errors.push(format!("a node's parent {parent} doesn't exist"));
        }
        let node = match kind {
            K::Literal(name) => WireNode { parent: parent as usize, name, ..WireNode::default() },
            K::Argument((name, spec)) => WireNode { parent: parent as usize, name, arg: Some((spec.kind, spec.min, spec.max)), ..WireNode::default() },
        };
        c.nodes.push(node);
        u32::try_from(c.nodes.len() - 1).unwrap_or(u32::MAX)
    }
    fn executes(&mut self, r: Resource<CommandWire>, node: u32, hook: u32) {
        self.command_node(&r, node, |n| n.executes = Some(hook));
    }
    fn needs_permission(&mut self, r: Resource<CommandWire>, node: u32) {
        self.command_node(&r, node, |n| n.needs_permission = true);
    }
    fn optional(&mut self, r: Resource<CommandWire>, node: u32) {
        self.command_node(&r, node, |n| n.optional = true);
    }
    fn suggest(&mut self, r: Resource<CommandWire>, node: u32, list: Vec<String>) {
        self.command_node(&r, node, |n| n.suggest.extend(list));
    }
    fn suggest_with(&mut self, r: Resource<CommandWire>, node: u32, hook: u32) {
        self.command_node(&r, node, |n| n.suggest_with = Some(hook));
    }
    fn register(&mut self, r: Resource<CommandWire>) {
        let spec = self.table.get(&r).cloned().unwrap_or_default();
        self.ops.push(Op::Command(spec));
    }
    fn drop(&mut self, r: Resource<CommandWire>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

/// Builds a package's command with the woven builder: its nodes as a tree, each argument's kind by name.
fn replay_command(reg: &mut Registrar<'_>, wire: CommandWire) {
    use super::commands::{ArgKind, NodeKind, NodeSpec};
    use super::hooks::Hook;
    let mut errors = wire.errors;
    let mut specs: Vec<Option<NodeSpec>> = wire
        .nodes
        .iter()
        .map(|n| {
            let kind = match &n.arg {
                None => NodeKind::Literal(n.name.clone()),
                Some((kind, min, max)) => match ArgKind::from_wire(kind, *min, *max) {
                    Some(k) => NodeKind::Argument(n.name.clone(), k),
                    None => {
                        errors.push(format!("argument `{}`: \"{kind}\" is not an argument kind", n.name));
                        NodeKind::Argument(n.name.clone(), ArgKind::Word)
                    }
                },
            };
            Some(NodeSpec {
                kind,
                executes: n.executes.map(Hook::Wasm),
                needs_permission: n.needs_permission,
                optional: n.optional,
                suggest: n.suggest.clone(),
                suggest_with: n.suggest_with.map(Hook::Wasm),
                children: Vec::new(),
            })
        })
        .collect();
    // Children come after their parent: attach from the last node back.
    for i in (1..wire.nodes.len()).rev() {
        let parent = wire.nodes[i].parent;
        if parent >= i {
            errors.push(format!("node {i}'s parent {parent} isn't added before it"));
            continue;
        }
        if let Some(child) = specs[i].take()
            && let Some(p) = specs[parent].as_mut()
        {
            p.children.insert(0, child);
        }
    }
    if !errors.is_empty() {
        for e in errors {
            reg.error(format_args!("command \"{}\": {e}", wire.name));
        }
        return;
    }
    let Some(root) = specs[0].take() else { return };
    let mut b = reg.command(&wire.name).root_children(root.children);
    if wire.everyone {
        b = b.everyone();
    }
    for a in &wire.aliases {
        b = b.alias(a);
    }
    if let Some(h) = root.executes {
        b = b.executes_hook(h);
    }
    b.register();
}

/// Builds a package's HUD element with the woven builder.
fn replay_hud(reg: &mut Registrar<'_>, spec: HudSpec) {
    let mut b = reg.hud(&spec.name);
    for step in spec.steps {
        b = match step {
            HudStep::Bar(s) => b.bar(&s),
            HudStep::Text(n) => b.text(n),
            HudStep::Icon(s) => b.icon(&s),
            HudStep::At(a, x, y) => b.at(a, x, y),
        };
    }
    let _ = b.register();
}

/// Builds a package's key with the woven builder.
fn replay_key(reg: &mut Registrar<'_>, spec: KeySpec) {
    let mut b = reg.key(&spec.name);
    if let Some(d) = &spec.display {
        b = b.name(d);
    }
    if let Some(k) = &spec.default {
        b = b.default_key(k);
    }
    if let Some(h) = spec.on_pressed {
        b = b.on_pressed_wasm(h);
    }
    if let Some(h) = spec.on_released {
        b = b.on_released_wasm(h);
    }
    if let Some((every, h)) = spec.on_held {
        b = b.on_held_wasm(every, h);
    }
    let _ = b.register();
}

/// Builds a package's screen with the woven builder.
fn replay_menu(reg: &mut Registrar<'_>, spec: MenuSpec) -> super::menus::ModMenu {
    use super::menus::Fill;
    use weld::api::registrar::Towards;
    let mut b = reg.menu(&spec.name);
    for step in spec.steps {
        b = match step {
            MenuStep::Size(w, h) => b.size(w, h),
            MenuStep::Background(t) => b.background(&t),
            MenuStep::TitleAt(x, y) => b.title_at(x, y),
            MenuStep::Slot(n, x, y) => b.slot(&n, x, y),
            MenuStep::Slots(n, x, y, columns, rows) => b.slots(&n, x, y, columns, rows),
            MenuStep::Accepts(i) => b.accepts(&i),
            MenuStep::AcceptsTag(t) => b.accepts_tag(&t),
            MenuStep::TakeOnly => b.take_only(),
            MenuStep::PlayerInventory(x, y) => b.player_inventory(x, y),
            MenuStep::ShiftClick(from, to, backward) => {
                let to: Vec<&str> = to.iter().map(String::as_str).collect();
                b.shift_click_any(&from, &to, if backward { Fill::Backward } else { Fill::Forward })
            }
            MenuStep::Fallback => b.inventory_hotbar_fallback(),
            MenuStep::Progress(n, x, y, w, h, s) => b.progress(&n, x, y, w, h, &s),
            MenuStep::Max(m) => b.max(m),
            MenuStep::Towards(Towards::Right) => b.towards_right(),
            MenuStep::Towards(Towards::Left) => b.towards_left(),
            MenuStep::Towards(Towards::Up) => b.towards_up(),
            MenuStep::Towards(Towards::Down) => b.towards_down(),
            MenuStep::Button(n, x, y, w, h) => b.button(&n, x, y, w, h),
            MenuStep::Label(t) => b.label(&t),
            MenuStep::Reach => b.reach_from_block(),
            MenuStep::OnButton(h) => b.on_button_wasm(h),
            MenuStep::OnTick(h) => b.on_tick_wasm(h),
        };
    }
    b.register()
}

impl State {
    fn setting(&mut self, r: &Resource<super::settings_file::Spec>, f: impl FnOnce(&mut super::settings_file::Spec)) {
        match self.table.get_mut(r) {
            Ok(s) => f(s),
            Err(e) => self.misuse.push(format!("a setting builder: {e}")),
        }
    }
}

impl weld::api::registrar::HostSettingBuilder for State {
    fn new(&mut self, name: String, default: String) -> Resource<super::settings_file::Spec> {
        self.table.push(super::settings_file::Spec { name, default, ..Default::default() }).expect("the resource table has room")
    }
    fn help(&mut self, r: Resource<super::settings_file::Spec>, text: String) {
        self.setting(&r, |s| s.help = text);
    }
    fn int_range(&mut self, r: Resource<super::settings_file::Spec>, min: i64, max: i64) {
        self.setting(&r, |s| s.range = Some(super::setting::Bounds::Whole(min, max)));
    }
    fn float_range(&mut self, r: Resource<super::settings_file::Spec>, min: f64, max: f64) {
        self.setting(&r, |s| s.range = Some(super::setting::Bounds::Decimal(min, max)));
    }
    fn one_of(&mut self, r: Resource<super::settings_file::Spec>, values: Vec<String>) {
        self.setting(&r, |s| s.one_of = values);
    }
    fn synced(&mut self, r: Resource<super::settings_file::Spec>) {
        self.setting(&r, |s| s.synced = true);
    }
    fn needs_restart(&mut self, r: Resource<super::settings_file::Spec>) {
        self.setting(&r, |s| s.needs_restart = true);
    }
    fn on_change(&mut self, r: Resource<super::settings_file::Spec>, hook: u32) {
        self.setting(&r, |s| s.on_change = Some(super::hooks::Hook::Wasm(hook)));
    }
    fn register(&mut self, r: Resource<super::settings_file::Spec>) -> (u32, String) {
        let spec = self.table.get(&r).cloned().unwrap_or_default();
        let default = spec.default.clone();
        match &mut self.settings {
            Some(settings) => settings.declare(spec),
            None => {
                self.misuse.push(format!("setting `{}` is declared after `register` (in `blocks().each` or a hook); declare it in `register`", spec.name));
                (u32::MAX, default)
            }
        }
    }
    fn drop(&mut self, r: Resource<super::settings_file::Spec>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl State {
    /// The `Loot` a package sends, with `Loot::current()` at the nodes in `current`.
    fn changed_loot(&mut self, call: &str, what: &str, loot: Vec<weld::api::loot::LootNode>, current: &[u32]) -> Option<super::loot::Loot> {
        let mut nodes: Vec<_> = loot.into_iter().map(wire::node).collect();
        for &i in current {
            match nodes.get_mut(i as usize) {
                Some(n @ super::loot::Node::Pick(_)) => *n = super::loot::Node::Current,
                _ => {
                    self.misuse.push(format!("`{call}(\"{what}\")`: loot node {i} isn't a `Loot::current()` place"));
                    return None;
                }
            }
        }
        super::loot::Loot::from_nodes(&nodes).map_err(|e| self.misuse.push(format!("`{call}(\"{what}\")`: {e}"))).ok()
    }
}

impl weld::api::registrar::Host for State {
    fn attribute(
        &mut self,
        name: String,
        default: f64,
        range: Option<(f64, f64)>,
        on_players: bool,
        on_all: bool,
        on: Vec<(String, f64)>,
        text: Option<String>,
    ) -> String {
        let full = format!("{}:{name}", self.owner);
        self.ops.push(Op::Attribute(name, super::attributes::AttributeSpec { default, range, on_players, on_all, on, name: text }));
        full
    }
    fn change_attribute(&mut self, name: String, range: Option<(f64, f64)>, on: Vec<(String, f64)>) {
        self.ops.push(Op::ChangeAttribute(name, super::attributes::AttributeSpec { range, on, ..Default::default() }));
    }
    fn block_set(&mut self, name: String, p: weld::api::registrar::SetParts) -> (u32, u32) {
        let spec = super::set_model::SetSpec {
            wood: p.wood,
            name,
            copy_of: p.copy_of,
            pieces: p.pieces.into_iter().map(wire::piece).collect(),
            mined: p.mined.map(|(tool, tier)| (wire::tool(tool), wire::tier(tier))),
            strength: p.strength,
            texture: p.texture,
            side_texture: p.side_texture,
            trees: p.trees,
            recipes: p.recipes,
        };
        let first = (self.blocks, self.items);
        let count = u32::try_from(spec.pieces.len()).unwrap_or(u32::MAX);
        self.blocks += count;
        self.items += count;
        self.ops.push(Op::Set(spec));
        first
    }
    fn ore(&mut self, name: String, p: weld::api::registrar::OreParts) {
        use super::features::{OreSpec, OreSpread};
        let spread = if p.even { OreSpread::Even } else { OreSpread::Middle };
        let spec = OreSpec {
            replaces: p.replaces,
            vein: p.vein,
            per_chunk: p.per_chunk,
            one_in: p.one_in,
            between: p.between,
            spread,
            hidden: p.hidden,
            biomes: p.biomes,
        };
        self.ops.push(Op::Ore(name, spec));
    }
    fn biome(&mut self, name: String, p: weld::api::registrar::BiomeParts) -> String {
        use super::biomes::{BiomeSpec, Colored};
        use weld::api::registrar::Colored as W;
        let color = |c: W| match c {
            W::Sky => Colored::Sky,
            W::Fog => Colored::Fog,
            W::Water => Colored::Water,
            W::WaterFog => Colored::WaterFog,
            W::Grass => Colored::Grass,
            W::Leaves => Colored::Leaves,
            W::DryLeaves => Colored::DryLeaves,
        };
        let spec = BiomeSpec {
            base: p.copy_of,
            rain: p.rain,
            temperature: p.temperature,
            downfall: p.downfall,
            colors: p.colors.into_iter().map(|(c, rgb)| (color(c), rgb)).collect(),
            music: p.music,
            hum: p.hum,
            particles: p.particles,
            features: p.features.into_iter().map(|(f, step)| (f, step.map(a_step))).collect(),
            creatures: p.creatures,
            no_creatures: p.no_creatures,
            no_structures: p.no_structures,
            tags: p.tags,
            instead_of: p.instead_of,
            in_caves: p.in_caves,
            in_caves_of: p.in_caves_of,
            surface_of: p.surface_of,
            replaces: p.replaces,
            ground: p.ground,
            sea_floor: p.sea_floor,
            size: p.size,
        };
        let full = format!("{}:{name}", self.owner);
        self.ops.push(Op::Biome(name, spec));
        full
    }
    fn dimension(&mut self, name: String, p: weld::api::registrar::DimensionParts) -> String {
        use super::dimensions::{Always, DimensionSpec, Land};
        use weld::api::registrar::{Always as A, Land as L};
        let land = |l| match l {
            L::Overworld => Land::Overworld,
            L::Nether => Land::Nether,
            L::End => Land::End,
        };
        let always = |a| match a {
            A::Day => Always::Day,
            A::Night => Always::Night,
        };
        let spec = DimensionSpec {
            land: p.land.map(land),
            biomes: p.biomes,
            if_there: p.if_there,
            named: Vec::new(),
            everywhere: p.everywhere,
            size: p.size,
            replaces: p.replaces,
            sky: p.sky,
            fog: p.fog,
            light: p.light,
            always: p.always.map(always),
            no_sky: p.no_sky,
            clouds: p.clouds,
            beds: p.beds,
            anchors: p.anchors,
            water_evaporates: p.water_evaporates,
            scale: p.scale,
            no_structures: p.no_structures,
            portal: p.portal.map(|(frame, lit_with, color)| super::dimensions::Portal { frame, lit_with, color }),
        };
        let full = format!("{}:{name}", self.owner);
        self.ops.push(Op::Dimension(name, spec));
        full
    }
    fn generate(&mut self, feature: String, step: Option<weld::api::registrar::Step>, biomes: String) {
        let step = step.map(a_step);
        self.ops.push(Op::Generate(feature, step, biomes));
    }
    fn building(&mut self, name: String, p: weld::api::registrar::BuildingParts) {
        let spec = super::structures::BuildingSpec { biomes: p.biomes, every: p.every, underground: p.underground, sunk: p.sunk, processors: p.processors };
        self.ops.push(Op::Building(name, spec));
    }
    fn add_to_pool(&mut self, pool: String, building: String, weight: u32) {
        self.ops.push(Op::AddToPool(pool, building, weight));
    }
    fn add_to_set(&mut self, set: String, structure: String, weight: u32) {
        self.ops.push(Op::AddToSet(set, structure, weight));
    }
    fn dont_generate_structure(&mut self, structure: String) {
        self.ops.push(Op::DontGenerateStructure(structure));
    }
    fn enchantment_code(&mut self, name: String) {
        self.ops.push(Op::EnchantmentCode(name));
    }
    fn recipe_kind(&mut self, name: String, p: weld::api::registrar::RecipeKindParts) -> String {
        let full = format!("{}:{name}", self.owner);
        self.ops.push(Op::RecipeKind(super::recipe_model::KindSpec { name, inputs: p.inputs, results: p.results, numbers: p.numbers, in_order: p.in_order }));
        full
    }
    fn extra_slot(&mut self, name: String, p: weld::api::registrar::ExtraSlotParts) {
        self.ops.push(Op::ExtraSlot(name, p.count, p.name, p.icon));
    }
    fn effect(&mut self, name: String, e: weld::api::registrar::EffectParts) -> String {
        use super::effects::EffectKind;
        use weld::api::registrar::EffectKind as W;
        let full = format!("{}:{name}", self.owner);
        let kind = match e.kind {
            W::Beneficial => EffectKind::Beneficial,
            W::Harmful => EffectKind::Harmful,
            W::Neutral => EffectKind::Neutral,
        };
        let changes = e.changes.into_iter().map(|(attribute, how, amount)| (attribute, hook_wire::change_how(how), amount)).collect();
        let spec = super::effects::EffectSpec { kind, color: e.color, particle: e.particle, sound: e.sound, changes, name: e.text };
        let hooks = super::effects::WasmHooks { every: e.every, on_start: e.on_start, on_end: e.on_end, instant: e.instant };
        self.ops.push(Op::Effect(name, spec, hooks));
        full
    }
    fn mob(&mut self, name: String, m: weld::api::registrar::MobParts) -> String {
        use super::mobs::{Goal, MobKind, MobSounds, MobSpec, Target};
        let full = format!("{}:{name}", self.owner);
        let mut unknown = |what: &str, word: &str| {
            self.misuse.push(format!("`mob(\"{name}\")`: this server's Weld doesn't know the {what} `{word}`; it needs a newer one"));
        };
        let mut goals = Vec::new();
        for (word, n) in m.goals {
            match Goal::read(&word, n) {
                Some(goal) => goals.push(goal),
                None => unknown("goal", &word),
            }
        }
        let mut targets = Vec::new();
        for (word, whom) in m.targets {
            match Target::read(&word, whom) {
                Some(target) => targets.push(target),
                None => unknown("target", &word),
            }
        }
        let drops = m.drops.and_then(|nodes| self.changed_loot("mob", &name, nodes, &[]));
        let s = m.sounds;
        let spec = MobSpec {
            kind: match (m.monster, m.animal) {
                (true, _) => MobKind::Monster,
                (false, true) => MobKind::Animal,
                (false, false) => MobKind::Creature,
            },
            size: m.size,
            eyes: m.eyes,
            attributes: m.attributes,
            xp: m.xp,
            fire_immune: m.fire_immune,
            despawns: m.despawns,
            sounds: MobSounds { like: s.like, hurt: s.hurt, death: s.death, step: s.step, ambient: s.ambient },
            goals,
            targets,
            egg: m.egg,
            name: m.text,
            spawns: m.spawns.into_iter().map(|s| super::mobs::Spawn { biomes: s.biomes, up_to: s.up_to, every: s.every, group: s.group, new_chunks: s.new_chunks }).collect(),
            food: m.food,
            ride: m.ride.map(|r| super::mobs::RideSpec { speed: r.speed, flies: r.flies, seats: r.seats }),
        };
        let code = super::mob_code::Code {
            tick: m.on_tick.map(|(every, n)| (every, super::hooks::Hook::Wasm(n))),
            used: m.on_use.map(super::hooks::Hook::Wasm),
        };
        self.ops.push(Op::Mob(name, spec, drops, code));
        full
    }
    fn potion(&mut self, name: String, effects: Vec<(String, i32, u32)>, text: Option<String>) -> String {
        let full = format!("{}:{name}", self.owner);
        self.ops.push(Op::Potion(name, super::effects::PotionSpec { effects, name: text }));
        full
    }
    fn particle(&mut self, name: String, l: weld::api::registrar::ParticleLook) -> String {
        let full = format!("{}:{name}", self.owner);
        let look = super::particles::Look {
            size: l.size,
            lasts: l.lasts,
            gravity: l.gravity,
            glows: l.glows,
            fades: l.fades,
            tint: l.tint,
            collides: l.collides,
            always_shown: l.always_shown,
        };
        self.ops.push(Op::Particle(name, look));
        full
    }
    fn sound(&mut self, name: String, subtitle: Option<String>, range: Option<f32>) -> String {
        let full = format!("{}:{name}", self.owner);
        self.ops.push(Op::Sound(name, subtitle, range));
        full
    }
    fn setting_checked(&mut self, n: u32, value: Result<String, String>) {
        if let Some(settings) = &mut self.settings {
            settings.checked(n, value);
        }
    }
    fn setting_read(&mut self, n: u32) {
        self.settings_read.push(n);
    }
    fn block_item(&mut self, block: u32) -> u32 {
        self.ops.push(Op::BlockItem(block));
        self.items += 1;
        self.items - 1
    }
    fn block_tag(&mut self, tag: String, block: u32) {
        self.ops.push(Op::BlockTag(tag, block));
    }
    fn item_tag(&mut self, tag: String, item: u32) {
        self.ops.push(Op::ItemTag(tag, item));
    }
    fn migrate_property(&mut self, block: u32, property: String, default: String) {
        self.ops.push(Op::MigrateProperty(block, property, default));
    }
    fn migrate_state(&mut self, block: u32, state: String, old: String, new: String) {
        self.ops.push(Op::MigrateState(block, state, old, new));
    }
    fn migrate_rename(&mut self, old_name: String, block: u32) {
        self.ops.push(Op::MigrateRename(old_name, block));
    }
    fn migrate_item(&mut self, old_name: String, item: u32) {
        self.ops.push(Op::MigrateItem(old_name, item));
    }
    fn migrate_entry(&mut self, kind: String, old_name: String, name: String) {
        self.ops.push(Op::MigrateEntry(kind, old_name, name));
    }
    fn creative_tab_icon(&mut self, item: String) {
        self.ops.push(Op::TabIcon(item));
    }
    fn creative_tab_name(&mut self, name: String) {
        self.ops.push(Op::TabName(name));
    }
    fn owner(&mut self) -> String {
        self.owner.to_owned()
    }
    fn on_block_break(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::BlockBreak, hook));
    }
    fn on_block_broken(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::BlockBroken, hook));
    }
    fn on_block_placed(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::BlockPlaced, hook));
    }
    fn on_player_joined(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::PlayerJoined, hook));
    }
    fn on_player_left(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::PlayerLeft, hook));
    }
    fn on_loot(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::Loot, hook));
    }
    fn on_entity_damage(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::EntityDamage, hook));
    }
    fn on_entity_damaged(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::EntityDamaged, hook));
    }
    fn on_entity_death(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::EntityDeath, hook));
    }
    fn on_server_tick(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::ServerTick, hook));
    }
    fn on_server_started(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::ServerStarted, hook));
    }
    fn on_server_stopping(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::ServerStopping, hook));
    }
    fn on_item_use(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::ItemUse, hook));
    }
    fn on_block_use(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::BlockUse, hook));
    }
    fn on_entity_use(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::EntityUse, hook));
    }
    fn on_chat(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::Chat, hook));
    }
    fn on_player_tick(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::PlayerTick, hook));
    }
    fn on_worn_changed(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::WornChanged, hook));
    }
    fn on_player_respawned(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::PlayerRespawned, hook));
    }
    fn on_dimension_changed(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::DimensionChanged, hook));
    }
    fn on_advancement(&mut self, hook: u32) {
        self.ops.push(Op::Event(EventKind::Advancement, hook));
    }
    fn declare_data(&mut self, scope: weld::api::registrar::DataScope, key: String) {
        use weld::api::registrar::DataScope as D;
        let scope = match scope {
            D::Player => super::saved::Scope::Player,
            D::World => super::saved::Scope::World,
            D::Server => super::saved::Scope::Server,
        };
        self.ops.push(Op::Data(scope, key));
    }
    fn declare_place_data(&mut self, scope: weld::api::registrar::PlaceScope, key: String) {
        let scope = match scope {
            weld::api::registrar::PlaceScope::Chunk => super::saved::Scope::Chunk,
            weld::api::registrar::PlaceScope::Block => super::saved::Scope::Block,
        };
        self.ops.push(Op::Data(scope, key));
    }
    fn declare_entity_data(&mut self, key: String) {
        self.ops.push(Op::Data(super::saved::Scope::Entity, key));
    }
    fn declare_item_data(&mut self, key: String) {
        self.ops.push(Op::Data(super::saved::Scope::Item, key));
    }
    fn declare_permission(&mut self, name: String) {
        self.ops.push(Op::Permission(name));
    }
    fn on_client_message(&mut self, channel: String, hook: u32) {
        self.ops.push(Op::ClientMessage(channel, hook));
    }
    fn on_found(&mut self, hook: u32) {
        self.ops.push(Op::Found(hook));
    }
    fn on_happening(&mut self, kind: weld::api::hooks::Happens, across: bool, hook: u32) {
        use super::happenings::Kind as K;
        use weld::api::hooks::Happens as H;
        let kind = match kind {
            H::Place => K::Place,
            H::Explosion => K::Explosion,
            H::Spawn => K::Spawn,
            H::Despawn => K::Despawn,
            H::Pickup => K::Pickup,
            H::Dropped => K::Dropped,
            H::Crafted => K::Crafted,
            H::Hit => K::Hit,
            H::Sleep => K::Sleep,
            H::Woke => K::Woke,
            H::Piston => K::Piston,
            H::Flow => K::Flow,
            H::Eaten => K::Eaten,
        };
        self.ops.push(Op::Happening(kind, across, hook));
    }
    fn declare_carried(&mut self, name: String) {
        self.ops.push(Op::Carried(name));
    }
    fn change_drops(&mut self, block: String, loot: Vec<weld::api::loot::LootNode>, current: Vec<u32>) {
        if let Some(loot) = self.changed_loot("change_drops", &block, loot, &current) {
            self.ops.push(Op::ChangeDrops(block, loot));
        }
    }
    fn keep_in(&mut self, block: String, menu: u32) {
        self.ops.push(Op::KeepIn(block, menu));
    }
    fn change_loot(&mut self, table: String, loot: Vec<weld::api::loot::LootNode>, current: Vec<u32>) {
        if let Some(loot) = self.changed_loot("change_loot", &table, loot, &current) {
            self.ops.push(Op::ChangeLoot(table, loot));
        }
    }
    fn blocks_each(&mut self, tag: Option<String>, hook: u32) {
        self.ops.push(Op::Each(tag, hook));
    }
}

impl weld::api::loot::Host for State {}

/// The `loot` interface's types, as the model's (`loot_model.rs`).
mod wire {
    use super::super::loot::{Count, Node, NodeBonus, Tier, Tool};
    use super::weld::api::loot as w;

    pub(super) const fn body_part(p: super::weld::api::registrar::BodyPart) -> crate::mods::weld_api::worn_code::BodyPart {
        use crate::mods::weld_api::worn_code::BodyPart;
        match p {
            super::weld::api::registrar::BodyPart::Head => BodyPart::Head,
            super::weld::api::registrar::BodyPart::Torso => BodyPart::Torso,
            super::weld::api::registrar::BodyPart::RightArm => BodyPart::RightArm,
            super::weld::api::registrar::BodyPart::LeftArm => BodyPart::LeftArm,
            super::weld::api::registrar::BodyPart::RightLeg => BodyPart::RightLeg,
            super::weld::api::registrar::BodyPart::LeftLeg => BodyPart::LeftLeg,
        }
    }

    pub(super) const fn anchor(a: super::weld::api::registrar::Anchor) -> super::super::hud::Anchor {
        use super::super::hud::Anchor as A;
        use super::weld::api::registrar::Anchor as W;
        match a {
            W::TopLeft => A::TopLeft,
            W::TopCenter => A::TopCenter,
            W::TopRight => A::TopRight,
            W::CenterLeft => A::CenterLeft,
            W::Center => A::Center,
            W::CenterRight => A::CenterRight,
            W::BottomLeft => A::BottomLeft,
            W::BottomCenter => A::BottomCenter,
            W::BottomRight => A::BottomRight,
        }
    }

    pub(super) const fn tier_out(t: Tier) -> w::Tier {
        match t {
            Tier::Wood => w::Tier::Wood,
            Tier::Stone => w::Tier::Stone,
            Tier::Iron => w::Tier::Iron,
            Tier::Diamond => w::Tier::Diamond,
            Tier::Netherite => w::Tier::Netherite,
        }
    }
    pub(super) const fn piece(p: super::weld::api::registrar::Piece) -> crate::mods::weld_api::set_model::Piece {
        use super::weld::api::registrar::Piece as W;
        use crate::mods::weld_api::set_model::Piece;
        match p {
            W::Block => Piece::Block,
            W::Stairs => Piece::Stairs,
            W::Slab => Piece::Slab,
            W::Wall => Piece::Wall,
            W::Fence => Piece::Fence,
            W::FenceGate => Piece::FenceGate,
            W::Door => Piece::Door,
            W::Trapdoor => Piece::Trapdoor,
            W::Button => Piece::Button,
            W::PressurePlate => Piece::PressurePlate,
            W::Log => Piece::Log,
            W::Wood => Piece::Wood,
            W::StrippedLog => Piece::StrippedLog,
            W::StrippedWood => Piece::StrippedWood,
            W::Leaves => Piece::Leaves,
            W::Sapling => Piece::Sapling,
            W::Sign => Piece::Sign,
            W::WallSign => Piece::WallSign,
            W::HangingSign => Piece::HangingSign,
            W::WallHangingSign => Piece::WallHangingSign,
        }
    }
    pub(super) const fn tier(t: w::Tier) -> Tier {
        match t {
            w::Tier::Wood => Tier::Wood,
            w::Tier::Stone => Tier::Stone,
            w::Tier::Iron => Tier::Iron,
            w::Tier::Diamond => Tier::Diamond,
            w::Tier::Netherite => Tier::Netherite,
        }
    }

    pub(super) const fn tool(t: w::Tool) -> Tool {
        match t {
            w::Tool::Pickaxe => Tool::Pickaxe,
            w::Tool::Axe => Tool::Axe,
            w::Tool::Shovel => Tool::Shovel,
            w::Tool::Hoe => Tool::Hoe,
        }
    }

    pub(super) fn node(n: w::LootNode) -> Node {
        match n {
            w::LootNode::Loot(b) => Node::Loot { rules: b.rules, explosion_proof: b.explosion_proof },
            w::LootNode::Branches(b) => Node::Branches { arms: b.arms, otherwise: b.otherwise },
            w::LootNode::Item(d) => Node::Item {
                item: d.item,
                count: match d.count {
                    w::Count::Fixed(n) => Count::Fixed(n),
                    w::Count::Range((a, b)) => Count::Range(a, b),
                },
                bonus: match d.bonus {
                    w::Bonus::None => NodeBonus::None,
                    w::Bonus::Ore => NodeBonus::Ore,
                    w::Bonus::Uniform(m) => NodeBonus::Uniform(m),
                },
            },
            w::LootNode::Chance((p, l)) => Node::Chance(p, l),
            w::LootNode::ChanceByLevel(c) => Node::ChanceByLevel(c.enchantment, c.chances, c.then),
            w::LootNode::Pick(list) => Node::Pick(list),
            w::LootNode::Like(b) => Node::Like(b),
            w::LootNode::Nested(l) => Node::Nested(l),
            w::LootNode::CorrectTool => Node::CorrectTool,
            w::LootNode::SilkTouch => Node::SilkTouch,
            w::LootNode::Shears => Node::Shears,
            w::LootNode::Enchantment(e) => Node::Enchantment(e.id, e.min, e.max),
            w::LootNode::Tool(i) => Node::Tool(i),
            w::LootNode::ToolTag(t) => Node::ToolTag(t),
            w::LootNode::ToolTier(t) => Node::ToolTier(tier(t)),
            w::LootNode::RandomChance(p) => Node::RandomChance(p),
            w::LootNode::All(list) => Node::All(list),
            w::LootNode::Any(list) => Node::Any(list),
            w::LootNode::Not(c) => Node::Not(c),
        }
    }
}

impl weld::api::log::Host for State {
    fn log(&mut self, level: Level, message: String) {
        let owner = self.owner;
        match level {
            Level::Error => log::error!("[{owner}] {message}"),
            Level::Warn => log::warn!("[{owner}] {message}"),
            Level::Info => log::info!("[{owner}] {message}"),
            Level::Debug => log::debug!("[{owner}] {message}"),
        }
    }
}

/// A mod's stdout or stderr: each line goes to the log as it's written (stderr as warnings), at most
/// `MAX_LINES_PER_CALL` per call; the last few KiB are kept to find a panic's message.
#[derive(Clone)]
struct LogPipe(Arc<Mutex<LogBuffer>>);

struct LogBuffer {
    owner: &'static str,
    warn: bool,
    partial: Vec<u8>,
    recent: String,
    lines: u32,
}

const MAX_LINES_PER_CALL: u32 = 200;
const RECENT_BYTES: usize = 8 << 10;

impl LogPipe {
    fn new(owner: &'static str, warn: bool) -> Self {
        Self(Arc::new(Mutex::new(LogBuffer { owner, warn, partial: Vec::new(), recent: String::new(), lines: 0 })))
    }

    /// A call ended: logs a last line without its newline, and starts the next call's count.
    fn end_call(&self) {
        let mut b = super::lock(&self.0);
        if !b.partial.is_empty() {
            let line = std::mem::take(&mut b.partial);
            b.line(&line);
        }
        b.lines = 0;
    }

    /// The last lines written (cleared by `start_call`).
    fn recent(&self) -> String {
        super::lock(&self.0).recent.clone()
    }

    fn start_call(&self) {
        super::lock(&self.0).recent.clear();
    }
}

impl LogBuffer {
    fn line(&mut self, bytes: &[u8]) {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end_matches(['\r', '\n']);
        if text.trim().is_empty() {
            return; // Rust prints one before a panic message; it says nothing in a log
        }
        if self.recent.len() + text.len() > RECENT_BYTES {
            let cut = self.recent.len().saturating_sub(RECENT_BYTES / 2);
            let at = (cut..self.recent.len()).find(|i| self.recent.is_char_boundary(*i)).unwrap_or(self.recent.len());
            self.recent.drain(..at);
        }
        self.recent.push_str(text);
        self.recent.push('\n');
        self.lines += 1;
        match self.lines.cmp(&MAX_LINES_PER_CALL) {
            std::cmp::Ordering::Less if self.warn => log::warn!("[{}] {text}", self.owner),
            std::cmp::Ordering::Less => log::info!("[{}] {text}", self.owner),
            std::cmp::Ordering::Equal => log::warn!("[{}] (more output in this call is left out)", self.owner),
            std::cmp::Ordering::Greater => {}
        }
    }
}

impl wasmtime_wasi::p2::OutputStream for LogPipe {
    fn write(&mut self, bytes: bytes::Bytes) -> wasmtime_wasi::p2::StreamResult<()> {
        let mut b = super::lock(&self.0);
        b.partial.extend_from_slice(&bytes);
        while let Some(i) = b.partial.iter().position(|c| *c == b'\n') {
            let line: Vec<u8> = b.partial.drain(..=i).collect();
            b.line(&line);
        }
        Ok(())
    }
    fn flush(&mut self) -> wasmtime_wasi::p2::StreamResult<()> {
        Ok(())
    }
    fn check_write(&mut self) -> wasmtime_wasi::p2::StreamResult<usize> {
        Ok(OUTPUT_CAPACITY)
    }
}

#[wasmtime_wasi::async_trait]
impl wasmtime_wasi::p2::Pollable for LogPipe {
    async fn ready(&mut self) {}
}

impl tokio::io::AsyncWrite for LogPipe {
    fn poll_write(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>, buf: &[u8]) -> std::task::Poll<std::io::Result<usize>> {
        let mut this = self.get_mut().clone();
        let _ = wasmtime_wasi::p2::OutputStream::write(&mut this, bytes::Bytes::copy_from_slice(buf));
        std::task::Poll::Ready(Ok(buf.len()))
    }
    fn poll_flush(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: std::pin::Pin<&mut Self>, _: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

impl wasmtime_wasi::cli::IsTerminal for LogPipe {
    fn is_terminal(&self) -> bool {
        false
    }
}

impl wasmtime_wasi::cli::StdoutStream for LogPipe {
    fn p2_stream(&self) -> Box<dyn wasmtime_wasi::p2::OutputStream> {
        Box::new(self.clone())
    }
    fn async_stream(&self) -> Box<dyn tokio::io::AsyncWrite + Send + Sync> {
        Box::new(self.clone())
    }
}

/// A pollable that is always ready: a mod's sleep or wait returns at once (wasm.md §6). A mod sleeping
/// inside host code would block the thread where the epoch deadline is never checked.
struct Ready;

#[wasmtime_wasi::async_trait]
impl wasmtime_wasi::p2::Pollable for Ready {
    async fn ready(&mut self) {}
}

// ---- Running packages ----

/// The engine every package runs on.
fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut config = Config::new();
        config.epoch_interruption(true);
        // Bookkeeping for calls that wait for each other, which Weld has none of.
        config.concurrency_support(false);
        Engine::new(&config).expect("wasmtime's default settings are valid")
    })
}

/// The linker for one package: WASI with nothing behind it, waiting stubbed under the names the
/// package imports, and weld:api.
fn linker(engine: &Engine, component: &Component) -> wasmtime::Result<Linker<State>> {
    let mut linker = Linker::new(engine);
    wasmtime_wasi::p2::add_to_linker_sync(&mut linker)?;
    linker.allow_shadowing(true);
    for (name, _) in component.component_type().imports(engine) {
        if !name.starts_with("wasi:clocks/monotonic-clock@") {
            continue;
        }
        let mut clock = linker.instance(name)?;
        clock.func_wrap("subscribe-duration", |mut c: wasmtime::StoreContextMut<'_, State>, (_,): (u64,)| {
            let table = &mut c.data_mut().table;
            let ready = table.push(Ready)?;
            Ok((wasmtime_wasi::p2::subscribe(table, ready)?,))
        })?;
        clock.func_wrap("subscribe-instant", |mut c: wasmtime::StoreContextMut<'_, State>, (_,): (u64,)| {
            let table = &mut c.data_mut().table;
            let ready = table.push(Ready)?;
            Ok((wasmtime_wasi::p2::subscribe(table, ready)?,))
        })?;
    }
    WeldMod::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s)?;
    Ok(linker)
}

/// A package's running instance, kept for the server's run after `register` (its hooks call into it,
/// wasm.md §5). Reached only through its mod's lock (`hooks::ModRef`), so one call at a time.
pub(crate) struct Live {
    store: Store<State>,
    instance: wasmtime::component::Instance,
    /// The hook exports found so far, typed: finding one by name and checking its type costs more than the call.
    exports: Vec<(&'static str, Box<dyn std::any::Any + Send + Sync>)>,
    /// Which exports it has, of those that packages built for an older weld_api lack.
    has: Vec<(&'static str, bool)>,
}

impl std::fmt::Debug for Live {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Live").field("mod", &self.store.data().owner).finish_non_exhaustive()
    }
}

/// Compiles a package and runs its `register`, returning what it asked for, its weld_api version, and
/// the instance, kept running for its hooks.
fn run_register(package: &Package, owner: &'static str, settings: &mut super::settings_file::ModSettings, compiled: &mut super::compiled::Cache) -> Result<(Vec<Op>, String, Live), String> {
    let engine = engine();
    let wasm = package.wasm.as_deref().ok_or("it has no code")?;
    let component = compiled.component(engine, wasm).map_err(|e| format!("its code doesn't load: {e:#}"))?;
    let api = check_imports(engine, &component, &package.manifest)?;
    let linker = linker(engine, &component).map_err(|e| format!("linking: {e:#}"))?;
    let stdout = LogPipe::new(owner, false);
    let stderr = LogPipe::new(owner, true);
    let wasi = WasiCtxBuilder::new().stdout(stdout.clone()).stderr(stderr.clone()).build();
    let limits = StoreLimitsBuilder::new().memory_size(MAX_MEMORY).build();
    let state = State {
        wasi,
        table: ResourceTable::new(),
        limits,
        owner,
        ops: Vec::new(),
        blocks: 0,
        items: 0,
        menus: 0,
        huds: 0,
        keys: 0,
        settings: Some(settings.taken()),
        settings_read: Vec::new(),
        misuse: Vec::new(),
        stdout: stdout.clone(),
        stderr: stderr.clone(),
    };
    let mut store = Store::new(engine, state);
    store.limiter(|s| &mut s.limits);
    store.set_epoch_deadline(REGISTER_DEADLINE_MS);
    let result = (|| -> wasmtime::Result<wasmtime::component::Instance> {
        let instance = linker.instantiate(&mut store, &component)?;
        let register = instance.get_typed_func::<(), ()>(&mut store, "register")?;
        register.call(&mut store, ())?;
        Ok(instance)
    })();
    stdout.end_call();
    stderr.end_call();
    // Handed back also when `register` failed: every mistake in the file is listed.
    let state = store.data_mut();
    if let Some(back) = state.settings.take() {
        *settings = back;
    }
    for n in std::mem::take(&mut state.settings_read) {
        settings.mark_at_start(n);
    }
    let instance = match result {
        Ok(instance) => instance,
        Err(e) => return Err(format!("`register` failed: {}", failure(&e, &stderr.recent()))),
    };
    let state = store.data_mut();
    if let Some(m) = state.misuse.first() {
        return Err(format!("used the interface wrongly: {m}"));
    }
    let ops = std::mem::take(&mut state.ops);
    Ok((ops, api, Live { store, instance, exports: Vec::new(), has: Vec::new() }))
}

/// Why a call into a package failed: the mod's panic message if it printed one, or the trap.
fn failure(e: &wasmtime::Error, stderr: &str) -> String {
    if e.downcast_ref::<wasmtime::Trap>() == Some(&wasmtime::Trap::Interrupt) {
        return "it ran past its time limit (tick_limit_ms; 5 s for `register`)".to_owned();
    }
    {
        let wasi_note = if format!("{e:#}").contains("wasi:") {
            " (if it names a wasi: interface, the mod needs a newer WASI than this server's wasmtime has)"
        } else {
            ""
        };
        // Rust prints "thread '...' panicked at <file>:<line>:" and the message on the next line(s).
        let text = stderr;
        let panic = text.lines().position(|l| l.contains("panicked at")).map(|i| {
            let mut lines = text.lines().skip(i);
            let at = lines.next().unwrap_or("").split("panicked at ").nth(1).unwrap_or("").trim_end_matches(':');
            let message: Vec<&str> = lines.take_while(|l| !l.starts_with("note:")).collect();
            format!("panicked at {at}: {}", message.join(" "))
        });
        match panic {
            Some(p) => p,
            None => format!("{e:#}{wasi_note}"),
        }
    }
}

// ---- Hooks (wasm.md §4, §5) ----

/// What a WebAssembly `on_used` hook is lent (the `use-context` resource): a copy of the context, and the
/// chat lines it asks for, sent once it returns.
pub struct UseCall {
    world: Arc<crate::world::World>,
    owner: &'static str,
    player_name: String,
    player_id: String,
    hand: super::hooks::Hand,
    held: Held,
    pos: super::hooks::Pos,
    state: BlockView,
    face: super::hooks::Face,
    upper: bool,
    messages: Vec<String>,
    /// Whether the player has Weld Client (mod screens open only for them), and the screen to open after.
    has_client: bool,
    open: Option<(u32, String)>,
    /// HUD changes for the player (0.1.10), applied after.
    hud: Vec<(super::hud::ModHud, super::hud::Change)>,
    client: ClientLink,
    kept: Option<SharedCopy>,
}

/// A handle to the copy of what a block keeps (the `kept` resource): the call that lent it puts the copy back.
pub struct KeptCall(SharedCopy);

/// What a WebAssembly `on_block_tick` hook is handed.
pub struct BlockCall {
    world: Arc<crate::world::World>,
    owner: &'static str,
    pos: super::hooks::Pos,
    state: BlockView,
    kept: SharedCopy,
}

/// A hook's link to the mod's client part (0.1.12): whether it runs for the player, and the messages to send
/// it once the hook returns.
#[derive(Debug, Default)]
pub struct ClientLink {
    has_code: bool,
    sends: Vec<(String, Vec<u8>)>,
}

/// The most messages one hook may send a player's client part; more fail the hook.
pub(crate) const MAX_SENDS: usize = 64;

impl ClientLink {
    fn of(player: &crate::player::Player, owner: &str) -> Self {
        Self { has_code: super::messages::has_code(player, owner), sends: Vec::new() }
    }
    fn deliver(self, player: &crate::player::Player, owner: &str) {
        for (channel, data) in self.sends {
            super::messages::send(player, owner, &channel, &data);
        }
    }
}

impl State {
    /// A hook's `send-to-client`: kept for after the call, or the misuse noted past [`MAX_SENDS`].
    fn client_send<T: 'static>(&mut self, r: &Resource<T>, link: fn(&mut T) -> &mut ClientLink, channel: String, data: Vec<u8>) {
        let Ok(c) = self.table.get_mut(r) else { return };
        let link = link(c);
        if link.sends.len() >= MAX_SENDS {
            self.misuse.push(format!("send-to-client: more than {MAX_SENDS} messages in one hook"));
            return;
        }
        link.sends.push((channel, data));
    }
}

/// What a WebAssembly screen hook is lent (0.1.9): a copy of the slots and progress values, put back
/// when it returns (the screen's container stays locked meanwhile, so nothing else changes them).
pub struct MenuCall {
    world: Arc<crate::world::World>,
    owner: &'static str,
    block: Option<steel_registry::blocks::BlockRef>,
    player_name: String,
    player_id: String,
    pos: Option<super::hooks::Pos>,
    kept: SharedCopy,
    messages: Vec<String>,
    hud: Vec<(super::hud::ModHud, super::hud::Change)>,
    client: ClientLink,
}

/// What a WebAssembly game event handler is lent (`events.rs`): copies of what the event has, and the chat lines
/// and items for the player, delivered after the call. One type, wrapped once per event resource.
pub struct EventCall {
    world: Arc<crate::world::World>,
    owner: &'static str,
    name: String,
    id: String,
    pos: super::hooks::Pos,
    state: BlockView,
    tool: Held,
    messages: Vec<String>,
    gifts: Vec<(String, i32)>,
    hud: Vec<(super::hud::ModHud, super::hud::Change)>,
    client: ClientLink,
    /// Blocks to break as the player (`break-block-as-player`), queued when the call returns.
    breaks: Vec<super::hooks::Pos>,
    /// A screen to open (`key-context.open-menu`).
    menu: Option<(u32, String)>,
    has_client: bool,
    /// Whether a mod queued the break this event is about.
    by_mod: bool,
    /// For a respawn: after dying.
    after_death: bool,
}

impl EventCall {
    fn new(world: &Arc<crate::world::World>, owner: &'static str, player: &crate::player::Player, pos: super::hooks::Pos) -> Self {
        Self {
            world: Arc::clone(world),
            owner,
            name: player.gameprofile.name().to_owned(),
            id: player.gameprofile.id().to_string(),
            pos,
            state: BlockView::air(),
            tool: Held::new(steel_registry::item_stack::ItemStack::empty()),
            messages: Vec::new(),
            gifts: Vec::new(),
            hud: Vec::new(),
            client: ClientLink::of(player, owner),
            breaks: Vec::new(),
            menu: None,
            has_client: super::menus::has_client(player),
            by_mod: super::player_breaks::by_mod(),
            after_death: false,
        }
    }
}

pub struct BreakCall(EventCall);
pub struct BrokenCall(EventCall);
pub struct PlacedEventCall(EventCall);
pub struct JoinedCall(EventCall);
/// What a WebAssembly use handler is lent (`use-event`): the call, and what the use is about.
pub struct UseEventCall(EventCall, steel_utils::types::InteractionHand, Option<(steel_utils::BlockPos, steel_utils::Direction)>, Option<weld::api::hooks::EntityInfo>);
/// What a WebAssembly `on_chat` handler is lent: the call and the line.
pub struct ChatCall(EventCall, String);
/// What a WebAssembly `on_player_tick` or `on_player_respawned` handler is lent.
pub struct PlayerCall(EventCall);
pub struct LeftCall(EventCall);

/// The `world` resource: what `World` (`hooks.rs`) holds, for a WebAssembly hook. Its changes go to the same
/// queue as a woven hook's (`writes.rs`), open while the hook runs on this thread.
/// `None` when the context it came from was missing (a bug in Weld, already noted: the call fails).
pub struct WorldCall(Option<(Arc<crate::world::World>, &'static str, Option<steel_registry::blocks::BlockRef>)>);

impl WorldCall {
    /// For an event: `schedule_tick` schedules the block at the position.
    fn event(world: &Arc<crate::world::World>, owner: &'static str) -> Self {
        Self(Some((Arc::clone(world), owner, None)))
    }
    fn new(world: &Arc<crate::world::World>, owner: &'static str, state: BlockView) -> Self {
        Self(Some((Arc::clone(world), owner, Some(steel_registry::blocks::block_state_ext::BlockStateExt::get_block(&state.id())))))
    }
    fn view(&self) -> Option<super::hooks::World<'_>> {
        self.0.as_ref().map(|(world, owner, block)| super::hooks::World { world, owner, block: *block })
    }
}

/// What a WebAssembly `on_placed` hook is lent.
pub struct PlacedCall {
    world: Arc<crate::world::World>,
    owner: &'static str,
    pos: super::hooks::Pos,
    state: BlockView,
    old_state: BlockView,
    moved_by_piston: bool,
}

/// What a WebAssembly `on_neighbor_changed` hook is lent.
pub struct NeighborCall {
    world: Arc<crate::world::World>,
    owner: &'static str,
    pos: super::hooks::Pos,
    state: BlockView,
    from_block: String,
    kept: Option<SharedCopy>,
}

/// What a WebAssembly tick hook is lent.
pub struct TickCall {
    world: Arc<crate::world::World>,
    owner: &'static str,
    pos: super::hooks::Pos,
    state: BlockView,
    kept: Option<SharedCopy>,
}

/// What a WebAssembly `on_drops` hook is lent (the `drops-context` resource).
pub struct DropsCall {
    world: Arc<crate::world::World>,
    tool: Held,
    explosion: Option<f32>,
    pos: super::hooks::Pos,
    state: BlockView,
}

mod hook_wire {
    use super::super::hooks::{Drops, Face, Hand, Pos, Used};
    use super::weld::api::hooks as w;

    pub(super) fn particle_with(w: super::weld::api::hooks::ParticleWith) -> super::super::particles::With {
        use super::super::particles::With;
        use super::weld::api::hooks::ParticleWith as W;
        match w {
            W::Nothing => With::Nothing,
            W::Dust((rgb, size)) => With::Dust(rgb, size),
            W::DustFade((from, to, size)) => With::DustFade(from, to, size),
            W::Block(name) => With::Block(name),
            W::Item(name) => With::Item(name),
            W::Color(rgb) => With::Color(rgb),
        }
    }

    pub(super) const fn from_hand(h: w::Hand) -> Hand {
        match h {
            w::Hand::Main => Hand::Main,
            w::Hand::Off => Hand::Off,
        }
    }

    pub(super) const fn change_how(h: super::weld::api::hooks::ChangeHow) -> super::super::attributes::Change {
        use super::super::attributes::Change as C;
        use super::weld::api::hooks::ChangeHow as W;
        match h {
            W::Add => C::Add,
            W::MultiplyBase => C::MultiplyBase,
            W::MultiplyTotal => C::MultiplyTotal,
        }
    }

    pub(super) const fn sound_kind(k: super::weld::api::hooks::SoundKind) -> super::super::sounds::SoundKind {
        use super::super::sounds::SoundKind as K;
        use super::weld::api::hooks::SoundKind as W;
        match k {
            W::Master => K::Master,
            W::Music => K::Music,
            W::Records => K::Records,
            W::Weather => K::Weather,
            W::Blocks => K::Blocks,
            W::Hostile => K::Hostile,
            W::Neutral => K::Neutral,
            W::Players => K::Players,
            W::Ambient => K::Ambient,
            W::Voice => K::Voice,
            W::Ui => K::Ui,
        }
    }

    pub(super) const fn pos(p: Pos) -> w::Pos {
        w::Pos { x: p.x, y: p.y, z: p.z }
    }
    pub(super) const fn from_pos(p: w::Pos) -> Pos {
        Pos { x: p.x, y: p.y, z: p.z }
    }
    pub(super) const fn vec3(v: super::super::asking::Vec3) -> w::Vec3 {
        (v.x, v.y, v.z)
    }
    pub(super) const fn from_vec3((x, y, z): w::Vec3) -> super::super::asking::Vec3 {
        super::super::asking::Vec3::new(x, y, z)
    }
    pub(super) const fn game_mode(m: super::super::asking::GameMode) -> w::GameMode {
        use super::super::asking::GameMode as G;
        match m {
            G::Survival => w::GameMode::Survival,
            G::Creative => w::GameMode::Creative,
            G::Adventure => w::GameMode::Adventure,
            G::Spectator => w::GameMode::Spectator,
        }
    }
    pub(super) const fn from_game_mode(m: w::GameMode) -> super::super::asking::GameMode {
        use super::super::asking::GameMode as G;
        match m {
            w::GameMode::Survival => G::Survival,
            w::GameMode::Creative => G::Creative,
            w::GameMode::Adventure => G::Adventure,
            w::GameMode::Spectator => G::Spectator,
        }
    }
    pub(super) const fn face(f: Face) -> w::Face {
        match f {
            Face::Down => w::Face::Down,
            Face::Up => w::Face::Up,
            Face::North => w::Face::North,
            Face::South => w::Face::South,
            Face::West => w::Face::West,
            Face::East => w::Face::East,
        }
    }
    pub(super) const fn hand(h: Hand) -> w::Hand {
        match h {
            Hand::Main => w::Hand::Main,
            Hand::Off => w::Hand::Off,
        }
    }
    pub(super) const fn used(u: w::Used) -> Used {
        match u {
            w::Used::Handled => Used::Handled,
            w::Used::Pass => Used::Pass,
        }
    }
    pub(super) fn drops(d: w::Drops) -> Drops {
        match d {
            w::Drops::Default => Drops::Default,
            w::Drops::Items(list) => Drops::Items(list),
        }
    }
}

impl State {
    /// A resource the host lent: wasmtime checks the guest's handles, so a missing one is a bug in Weld, not
    /// the mod; it's noted (the call fails) instead of panicking, which would stop a release server.
    fn lent<T: 'static>(&mut self, r: &Resource<T>) -> Option<&T> {
        match self.table.get(r) {
            Ok(v) => Some(v),
            Err(e) => {
                self.misuse.push(format!("a hook's context: {e}"));
                None
            }
        }
    }
    fn lend<T: Send + 'static>(&mut self, v: T) -> Resource<T> {
        self.table.push(v).expect("the resource table has room")
    }
}

impl weld::api::hooks::Host for State {
    fn state_numbered(&mut self, number: u32) -> Resource<BlockView> {
        self.lend(BlockView::numbered(number))
    }
    fn state_about(&mut self, number: u32) -> (String, Vec<(String, String)>) {
        BlockView::numbered(number).about()
    }
    fn state_of(&mut self, block: String) -> Option<Resource<BlockView>> {
        let state = BlockView::of(&block)?;
        Some(self.lend(state))
    }
    fn player_data(&mut self, player_id: String, key: String) -> Option<Vec<u8>> {
        super::saved::wasm_player(self.owner, &player_id, &key)
    }
    fn find_entity(&mut self, id: String) -> Option<weld::api::hooks::EntityInfo> {
        super::entities::find(&id).map(|e| entity_info(super::events_ii::EntityView::shared(e)))
    }
    fn entity_held(&mut self, id: String, hand: weld::api::hooks::Hand) -> Option<Resource<Held>> {
        let held = super::events_ii::EntityView::shared(super::entities::find(&id)?).held(hook_wire::from_hand(hand))?;
        Some(self.lend(held))
    }
    fn entity_worn(&mut self, id: String, slot: Option<String>) -> Vec<(String, u32, Resource<Held>)> {
        let Some(entity) = super::entities::find(&id) else { return Vec::new() };
        let Some(player) = entity.as_player() else { return Vec::new() };
        let worn = super::worn_code::worn_by(player, slot.as_deref());
        worn.into_iter().map(|(place, item)| { let (slot, n) = super::worn_code::slot_at(place); (slot.to_owned(), n, self.lend(item)) }).collect()
    }
    fn entity_attribute(&mut self, id: String, attribute: String) -> Option<f64> {
        super::events_ii::EntityView::shared(super::entities::find(&id)?).attribute(attribute)
    }
    fn entity_enchantment(&mut self, id: String, enchantment: String) -> u32 {
        super::entities::find(&id).map_or(0, |e| super::events_ii::EntityView::shared(e).enchantment(&enchantment))
    }
    fn entity_effect(&mut self, id: String, effect: String) -> Option<(u32, i32)> {
        super::events_ii::EntityView::shared(super::entities::find(&id)?).effect(effect).map(|e| (e.level, e.ticks))
    }
    fn has_advancement(&mut self, player_id: String, advancement: String) -> bool {
        super::entities::find(&player_id).is_some_and(|e| super::events_ii::EntityView::shared(e).has_advancement(&advancement))
    }
    fn entity_is_baby(&mut self, id: String) -> bool {
        super::entities::find(&id).is_some_and(|e| super::events_ii::EntityView::shared(e).is_baby())
    }
    fn entity_order(&mut self, id: String) -> Option<weld::api::hooks::MobOrder> {
        use super::mobs::Order;
        use weld::api::hooks::MobOrder as W;
        super::mob_code::order(super::entities::find(&id)?.as_ref()).map(|o| match o {
            Order::Waiting => W::Waiting,
            Order::Walking => W::Walking,
            Order::Arrived => W::Arrived,
            Order::NoWay => W::NoWay,
            Order::TookTooLong => W::TookTooLong,
        })
    }
    fn entity_sits_on(&mut self, id: String) -> Option<weld::api::hooks::Pos> {
        super::seats::sitting_on(super::entities::find(&id)?.as_ref()).map(|p| hook_wire::pos(p.into()))
    }
    fn entity_now(&mut self, id: String) -> Option<weld::api::hooks::EntityState> {
        let e = super::events_ii::EntityView::shared(super::entities::find(&id)?);
        let v = hook_wire::vec3;
        Some(weld::api::hooks::EntityState {
            at: v(e.exact_pos()),
            eyes: v(e.eye_pos()),
            looking: v(e.looking()),
            velocity: v(e.velocity()),
            yaw: e.yaw(),
            pitch: e.pitch(),
            sneaking: e.is_sneaking(),
            sprinting: e.is_sprinting(),
            on_ground: e.is_on_ground(),
            on_fire: e.is_on_fire(),
            stays: e.stays(),
            custom_name: e.custom_name(),
        })
    }
    fn player_now(&mut self, id: String) -> Option<weld::api::hooks::PlayerState> {
        let e = super::entities::find(&id)?;
        let mode = hook_wire::game_mode(e.as_player()?.game_mode().into());
        let (food, saturation) = super::asking::fed(e.as_ref()).unwrap_or_default();
        Some(weld::api::hooks::PlayerState { mode, food, saturation, xp_level: super::asking::xp_level(e.as_ref()).unwrap_or(0) })
    }
    fn entity_looks_at(&mut self, id: String, range: f64) -> Option<weld::api::hooks::SeenThing> {
        use super::asking::LookedAt;
        use weld::api::hooks::SeenThing as W;
        Some(match super::asking::looks_at(super::entities::find(&id)?.as_ref(), range)? {
            LookedAt::Block { pos, face } => W::Block((hook_wire::pos(pos), hook_wire::face(face))),
            LookedAt::Entity(e) => W::Entity(entity_info(e)),
        })
    }
    fn count_items(&mut self, player_id: String, item: String) -> u32 {
        super::entities::find(&player_id).map_or(0, |e| super::asking::count_items(e.as_ref(), &item))
    }
    fn entity_sleeps(&mut self, id: String) -> bool {
        super::entities::find(&id).is_some_and(|e| e.as_living_entity().is_some_and(crate::entity::LivingEntity::is_sleeping))
    }
    fn entity_rides(&mut self, id: String) -> Option<weld::api::hooks::EntityInfo> {
        super::events_ii::EntityView::shared(super::entities::find(&id)?).riding().map(entity_info)
    }
    fn entity_riders(&mut self, id: String) -> Vec<weld::api::hooks::EntityInfo> {
        super::entities::find(&id).map_or_else(Vec::new, |e| super::events_ii::EntityView::shared(e).riders().into_iter().map(entity_info).collect())
    }
    fn entity_target(&mut self, id: String) -> Option<weld::api::hooks::EntityInfo> {
        super::mob_code::target(super::entities::find(&id)?.as_ref()).map(|e| entity_info(super::events_ii::EntityView::shared(e)))
    }
    fn entity_data(&mut self, id: String, key: String) -> Option<Vec<u8>> {
        super::saved::wasm_entity(self.owner, &id, &key)
    }
    fn set_entity_data(&mut self, id: String, key: String, value: Option<Vec<u8>>) {
        super::saved::wasm_set_entity(self.owner, &id, &key, value);
    }
    fn pick_up_entity(&mut self, id: String, name: String, player_id: String) {
        let (Some(entity), Some(player), Some(key)) = (super::entities::find(&id), super::entities::find(&player_id), carried_key(self.owner, &name)) else { return };
        super::events_ii::EntityView::shared(entity).pick_up(&key, &super::events_ii::EntityView::shared(player));
    }
    fn carried(&mut self, player_id: String, name: String) -> Option<String> {
        super::carried::what(super::entities::find(&player_id)?.as_ref(), carried_key(self.owner, &name)?.key)
    }
    fn change_entity(&mut self, id: String, what: weld::api::hooks::EntityChange) {
        use super::asking::More;
        use super::dimensions::To;
        use super::entities::Ask;
        use weld::api::hooks::EntityChange as W;
        let Some(entity) = super::entities::find(&id) else { return };
        let what = match what {
            W::GiveEffect((effect, ticks, level)) => Ask::Effect { effect, ticks, level },
            W::EndEffect(effect) => Ask::EndEffect(effect),
            W::Heal(amount) => Ask::Heal(amount),
            W::Young(young) => Ask::Young(young),
            W::Play((animation, start)) => Ask::Play { animation, start },
            W::WalkTo((to, speed)) => Ask::WalkTo { to: hook_wire::from_pos(to), speed },
            W::LookAt(id) => Ask::LookAt(id),
            W::LookAtPos(pos) => Ask::LookAtPos(hook_wire::from_pos(pos)),
            W::Attack(id) => Ask::Attack(id),
            W::Stop => Ask::Stop,
            W::Send((dimension, pos)) => Ask::Send { dimension, to: To::Pos(hook_wire::from_pos(pos).into()) },
            W::SendToGround((dimension, x, z)) => Ask::Send { dimension, to: To::Ground(x, z) },
            W::Give(item) => Ask::Give(super::values::wasm_item(self.owner, item.name, item.count, item.values)),
            W::Throw((item, at)) => Ask::Throw(super::values::wasm_item(self.owner, item.name, item.count, item.values), at),
            W::Ride(on) => Ask::More(More::Ride(on)),
            W::OpenHeld(hand) => Ask::More(More::OpenHeld(hook_wire::from_hand(hand))),
            W::OpenWorn(slot) => Ask::More(More::OpenWorn(slot)),
            W::Stow(item) => Ask::Stow(super::values::wasm_item(self.owner, item.name, item.count, item.values)),
            W::WearOut((hand, n)) => Ask::WearOut { hand: hook_wire::from_hand(hand), n },
            W::WearHeld((hand, slot)) => Ask::WearHeld { hand: hook_wire::from_hand(hand), slot },
            W::WearNew((slot, item)) => Ask::WearNew { slot, item: super::values::wasm_item(self.owner, item.name, item.count, item.values) },
            W::TakeOff((slot, n, destroy)) => Ask::TakeOff { slot, n, destroy },
            W::Sit((pos, height)) => Ask::Sit(hook_wire::from_pos(pos), height),
            W::Sleep(pos) => Ask::Sleep(hook_wire::from_pos(pos)),
            W::StandUp => Ask::StandUp,
            W::Respawn(pos) => Ask::Respawn(hook_wire::from_pos(pos)),
            W::Push(by) => Ask::More(More::Push(hook_wire::from_vec3(by))),
            W::Burn(ticks) => Ask::More(More::Burn(ticks)),
            W::Name(name) => Ask::More(More::Name(name)),
            W::Remove => Ask::More(More::Remove),
            W::Stays(stays) => Ask::More(More::Stays(stays)),
            W::PlayAs(mode) => Ask::More(More::Mode(hook_wire::from_game_mode(mode))),
            W::Feed((food, saturation)) => Ask::More(More::Feed(food, saturation)),
            W::GiveXp(points) => Ask::More(More::Xp(points)),
            W::TakeItems((item, n)) => Ask::More(More::Take(item, n)),
            W::Hurt((kind, amount, by)) => Ask::Hurt { kind, amount, by },
            W::Change((attribute, name, how, amount, lasting)) => {
                Ask::Attribute { attribute, name, to: Some((hook_wire::change_how(how), amount)), lasting }
            }
            W::Unchange((attribute, name)) => Ask::Attribute { attribute, name, to: None, lasting: true },
            W::Advancement((name, part, give)) => Ask::Advancement { name, part, give },
        };
        super::entities::ask(entity.as_ref(), what);
    }
    fn message_to(&mut self, player_id: String, message: String, above_hotbar: bool) {
        if let Some(player) = player_id.parse().ok().and_then(|id| super::saved::find_player(&id)) {
            super::entities::tell(player.as_ref(), &message, above_hotbar);
        }
    }
    fn play_sound_to(&mut self, player_id: String, sound: String) {
        if let Some(player) = player_id.parse().ok().and_then(|id| super::saved::find_player(&id)) {
            super::sounds::play_to(&player, self.owner, &sound);
        }
    }
    fn player_allowed(&mut self, player_id: String, name: String) -> Option<bool> {
        super::permissions::wasm_player(self.owner, &player_id, &name)
    }
    fn set_player_data(&mut self, player_id: String, key: String, value: Option<Vec<u8>>) {
        super::saved::wasm_set_player(self.owner, &player_id, &key, value);
    }
}

impl weld::api::hooks::HostWorld for State {
    fn block_at(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos) -> Resource<BlockView> {
        let state = self.lent(&r).and_then(WorldCall::view).map_or_else(BlockView::air, |w| w.block_at(hook_wire::from_pos(pos)));
        self.lend(state)
    }
    fn set_block(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, state: Resource<BlockView>) {
        let Some(state) = self.lent(&state).copied() else { return };
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.set_block(hook_wire::from_pos(pos), state);
        }
    }
    fn schedule_tick(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, delay: i32) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.schedule_tick(hook_wire::from_pos(pos), delay);
        }
    }
    fn sky(&mut self, r: Resource<WorldCall>) -> weld::api::hooks::Sky {
        let none = weld::api::hooks::Sky { time: 0, day: 0, age: 0, is_day: false, raining: false, thundering: false };
        self.lent(&r).and_then(WorldCall::view).map_or(none, |w| weld::api::hooks::Sky {
            time: w.time(),
            day: w.day(),
            age: w.age(),
            is_day: w.is_day(),
            raining: w.is_raining(),
            thundering: w.is_thundering(),
        })
    }
    fn light(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos) -> (u8, u8, bool) {
        let pos = hook_wire::from_pos(pos);
        self.lent(&r).and_then(WorldCall::view).map_or((0, 0, false), |w| (w.light(pos), w.block_light(pos), w.sees_sky(pos)))
    }
    fn biome(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos) -> Option<String> {
        self.lent(&r).and_then(WorldCall::view)?.biome(hook_wire::from_pos(pos))
    }
    fn ground(&mut self, r: Resource<WorldCall>, x: i32, z: i32) -> Option<i32> {
        self.lent(&r).and_then(WorldCall::view)?.ground(x, z)
    }
    fn is_loaded(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos) -> bool {
        self.lent(&r).and_then(WorldCall::view).is_some_and(|w| w.is_loaded(hook_wire::from_pos(pos)))
    }
    fn dimension(&mut self, r: Resource<WorldCall>) -> String {
        self.lent(&r).and_then(WorldCall::view).map(|w| w.dimension()).unwrap_or_default()
    }
    fn entities_near(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, blocks: f64, kind: Option<String>) -> Vec<weld::api::hooks::EntityInfo> {
        let Some(w) = self.lent(&r).and_then(WorldCall::view) else { return Vec::new() };
        let mut near = w.entities_near(hook_wire::from_pos(pos), blocks);
        if let Some(kind) = kind {
            near = near.of(kind);
        }
        near.list().into_iter().map(entity_info).collect()
    }
    fn explode(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, what: weld::api::hooks::Blast) {
        let by = what.by.and_then(|id| super::entities::find(&id)).map(super::events_ii::EntityView::shared);
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            let mut blast = w.explosion(hook_wire::from_pos(pos), what.power);
            if what.fire {
                blast = blast.fire();
            }
            if what.spares_blocks {
                blast = blast.spares_blocks();
            }
            if let Some(by) = &by {
                blast = blast.by(by);
            }
            blast.explode();
        }
    }
    fn grow(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.grow(hook_wire::from_pos(pos));
        }
    }
    fn set_time(&mut self, r: Resource<WorldCall>, time: i32) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.set_time(time);
        }
    }
    fn set_raining(&mut self, r: Resource<WorldCall>, raining: bool) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.set_raining(raining);
        }
    }
    fn set_thundering(&mut self, r: Resource<WorldCall>, thundering: bool) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.set_thundering(thundering);
        }
    }
    fn find_biome(&mut self, r: Resource<WorldCall>, hook: u32, biome: String, from: weld::api::hooks::Pos, player_id: String) -> bool {
        let (Some(search), Some(player)) = (super::searches::wasm_number(self.owner, hook), super::entities::find(&player_id)) else { return false };
        let player = super::events_ii::EntityView::shared(player);
        self.lent(&r).and_then(WorldCall::view).is_some_and(|w| w.find_biome(&search, &biome, hook_wire::from_pos(from), &player))
    }
    fn find_structure(&mut self, r: Resource<WorldCall>, hook: u32, structure: String, from: weld::api::hooks::Pos, player_id: String) -> bool {
        let (Some(search), Some(player)) = (super::searches::wasm_number(self.owner, hook), super::entities::find(&player_id)) else { return false };
        let player = super::events_ii::EntityView::shared(player);
        self.lent(&r).and_then(WorldCall::view).is_some_and(|w| w.find_structure(&search, &structure, hook_wire::from_pos(from), &player))
    }
    fn loot_table(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos) -> Option<String> {
        self.lent(&r).and_then(WorldCall::view)?.loot_table(hook_wire::from_pos(pos))
    }
    fn give_loot(&mut self, r: Resource<WorldCall>, table: String, pos: weld::api::hooks::Pos, player_id: String) {
        let Some(player) = super::entities::find(&player_id).map(super::events_ii::EntityView::shared) else { return };
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.give_loot(&table, hook_wire::from_pos(pos), &player);
        }
    }
    fn pick_up_block(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, name: String, player_id: String) {
        let (Some(key), Some(player)) = (carried_key(self.owner, &name), super::entities::find(&player_id)) else { return };
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.pick_up_block(hook_wire::from_pos(pos), &key, &super::events_ii::EntityView::shared(player));
        }
    }
    fn put_down(&mut self, r: Resource<WorldCall>, name: String, player_id: String, pos: weld::api::hooks::Pos) {
        let (Some(key), Some(player)) = (carried_key(self.owner, &name), super::entities::find(&player_id)) else { return };
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.put_down(&key, &super::events_ii::EntityView::shared(player), hook_wire::from_pos(pos));
        }
    }
    fn spawn(&mut self, r: Resource<WorldCall>, kind: String, pos: weld::api::hooks::Pos) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.spawn(kind, hook_wire::from_pos(pos));
        }
    }
    fn drop_item(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, item: weld::api::hooks::NewItem) {
        let item = super::values::wasm_item(self.owner, item.name, item.count, item.values);
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.drop_item(hook_wire::from_pos(pos), item);
        }
    }
    fn drop_loot(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, table: String) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.drop_loot(hook_wire::from_pos(pos), &table);
        }
    }
    fn drop_items(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, items: Vec<(String, i32)>) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.drop_items(hook_wire::from_pos(pos), items.iter().map(|(k, n)| (k.as_str(), *n)));
        }
    }
    fn move_items(&mut self, r: Resource<WorldCall>, from: weld::api::hooks::Pos, to: weld::api::hooks::Pos, item: Option<String>, n: i32) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.move_items(hook_wire::from_pos(from), hook_wire::from_pos(to), item.as_deref(), n);
        }
    }
    fn number(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, name: String) -> Option<i32> {
        self.lent(&r).and_then(WorldCall::view)?.number(hook_wire::from_pos(pos), &name)
    }
    fn play_sound(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, sound: String, kind: weld::api::hooks::SoundKind, volume: f32, pitch: f32) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.sound(hook_wire::from_pos(pos), sound).kind(hook_wire::sound_kind(kind)).volume(volume).pitch(pitch).play();
        }
    }
    fn send_particles(
        &mut self,
        r: Resource<WorldCall>,
        pos: weld::api::hooks::Pos,
        (x, y, z): (f64, f64, f64),
        name: String,
        with: weld::api::hooks::ParticleWith,
        count: u32,
        spread: f32,
        speed: f32,
    ) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            let particle = super::particles::Particle { name, with: hook_wire::particle_with(with) };
            w.particles(hook_wire::from_pos(pos), particle).at(x, y, z).count(count).spread(spread).speed(speed).send();
        }
    }
    fn move_number(&mut self, r: Resource<WorldCall>, from: weld::api::hooks::Pos, to: weld::api::hooks::Pos, name: String, n: i32) {
        if let Some(w) = self.lent(&r).and_then(WorldCall::view) {
            w.move_number(hook_wire::from_pos(from), hook_wire::from_pos(to), &name, n);
        }
    }
    fn data(&mut self, r: Resource<WorldCall>, key: String) -> Option<Vec<u8>> {
        let (world, owner, _) = self.lent(&r)?.0.as_ref()?;
        super::saved::wasm_place(owner, world, &key, super::saved::Scope::World)
    }
    fn set_data(&mut self, r: Resource<WorldCall>, key: String, value: Option<Vec<u8>>) {
        if let Some((world, owner, _)) = self.lent(&r).and_then(|w| w.0.as_ref()) {
            super::saved::wasm_set_place(owner, world, &key, super::saved::Scope::World, value);
        }
    }
    fn server_data(&mut self, r: Resource<WorldCall>, key: String) -> Option<Vec<u8>> {
        let (world, owner, _) = self.lent(&r)?.0.as_ref()?;
        super::saved::wasm_place(owner, world, &key, super::saved::Scope::Server)
    }
    fn set_server_data(&mut self, r: Resource<WorldCall>, key: String, value: Option<Vec<u8>>) {
        if let Some((world, owner, _)) = self.lent(&r).and_then(|w| w.0.as_ref()) {
            super::saved::wasm_set_place(owner, world, &key, super::saved::Scope::Server, value);
        }
    }
    fn chunk_data(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, key: String) -> Option<Vec<u8>> {
        let (world, owner, _) = self.lent(&r)?.0.as_ref()?;
        super::saved::wasm_at(owner, world, hook_wire::from_pos(pos), &key, super::saved::Scope::Chunk)
    }
    fn set_chunk_data(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, key: String, value: Option<Vec<u8>>) {
        if let Some((world, owner, _)) = self.lent(&r).and_then(|w| w.0.as_ref()) {
            super::saved::wasm_set_at(owner, world, hook_wire::from_pos(pos), &key, super::saved::Scope::Chunk, value);
        }
    }
    fn block_data(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, key: String) -> Option<Vec<u8>> {
        let (world, owner, _) = self.lent(&r)?.0.as_ref()?;
        super::saved::wasm_at(owner, world, hook_wire::from_pos(pos), &key, super::saved::Scope::Block)
    }
    fn set_block_data(&mut self, r: Resource<WorldCall>, pos: weld::api::hooks::Pos, key: String, value: Option<Vec<u8>>) {
        if let Some((world, owner, _)) = self.lent(&r).and_then(|w| w.0.as_ref()) {
            super::saved::wasm_set_at(owner, world, hook_wire::from_pos(pos), &key, super::saved::Scope::Block, value);
        }
    }
    fn drop(&mut self, r: Resource<WorldCall>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

/// The `world` method every writing context has: a new `world` resource for the hook's block.
macro_rules! lend_world {
    ($self:ident, $r:ident) => {{
        let world = $self.lent(&$r).map(|c| WorldCall::new(&c.world, c.owner, c.state));
        $self.lend(WorldCall(world.and_then(|w| w.0)))
    }};
}

impl weld::api::hooks::HostPlacedContext for State {
    fn pos(&mut self, r: Resource<PlacedCall>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.pos))
    }
    fn state(&mut self, r: Resource<PlacedCall>) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| c.state);
        self.lend(state)
    }
    fn old_state(&mut self, r: Resource<PlacedCall>) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| c.old_state);
        self.lend(state)
    }
    fn moved_by_piston(&mut self, r: Resource<PlacedCall>) -> bool {
        self.lent(&r).is_some_and(|c| c.moved_by_piston)
    }
    fn block_at(&mut self, r: Resource<PlacedCall>, pos: weld::api::hooks::Pos) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| BlockView::at(&c.world, hook_wire::from_pos(pos)));
        self.lend(state)
    }
    fn world(&mut self, r: Resource<PlacedCall>) -> Resource<WorldCall> {
        lend_world!(self, r)
    }
    fn drop(&mut self, _r: Resource<PlacedCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

impl weld::api::hooks::HostNeighborContext for State {
    fn pos(&mut self, r: Resource<NeighborCall>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.pos))
    }
    fn state(&mut self, r: Resource<NeighborCall>) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| c.state);
        self.lend(state)
    }
    fn from_block(&mut self, r: Resource<NeighborCall>) -> String {
        self.lent(&r).map(|c| c.from_block.clone()).unwrap_or_default()
    }
    fn block_at(&mut self, r: Resource<NeighborCall>, pos: weld::api::hooks::Pos) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| BlockView::at(&c.world, hook_wire::from_pos(pos)));
        self.lend(state)
    }
    fn world(&mut self, r: Resource<NeighborCall>) -> Resource<WorldCall> {
        lend_world!(self, r)
    }
    fn kept(&mut self, r: Resource<NeighborCall>) -> Option<Resource<KeptCall>> {
        let kept = self.lent(&r)?.kept.clone()?;
        Some(self.lend(KeptCall(kept)))
    }
    fn drop(&mut self, _r: Resource<NeighborCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

impl weld::api::hooks::HostTickContext for State {
    fn pos(&mut self, r: Resource<TickCall>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.pos))
    }
    fn state(&mut self, r: Resource<TickCall>) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| c.state);
        self.lend(state)
    }
    fn block_at(&mut self, r: Resource<TickCall>, pos: weld::api::hooks::Pos) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| BlockView::at(&c.world, hook_wire::from_pos(pos)));
        self.lend(state)
    }
    fn world(&mut self, r: Resource<TickCall>) -> Resource<WorldCall> {
        lend_world!(self, r)
    }
    fn kept(&mut self, r: Resource<TickCall>) -> Option<Resource<KeptCall>> {
        let kept = self.lent(&r)?.kept.clone()?;
        Some(self.lend(KeptCall(kept)))
    }
    /// Only owned contexts are dropped by the guest (a batch's, `call_random_ticks`); a lent one is taken back
    /// by `call_hook`.
    fn drop(&mut self, r: Resource<TickCall>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl weld::api::hooks::HostHeldItem for State {
    fn item(&mut self, r: Resource<Held>) -> String {
        self.lent(&r).map(Held::item).unwrap_or_default()
    }
    fn is_empty(&mut self, r: Resource<Held>) -> bool {
        self.lent(&r).is_none_or(Held::is_empty)
    }
    fn count(&mut self, r: Resource<Held>) -> i32 {
        self.lent(&r).map_or(0, Held::count)
    }
    fn enchantment(&mut self, r: Resource<Held>, id: String) -> i32 {
        self.lent(&r).map_or(0, |h| h.enchantment(&id))
    }
    fn in_tag(&mut self, r: Resource<Held>, tag: String) -> bool {
        self.lent(&r).is_some_and(|h| h.in_tag(&tag))
    }
    fn kept(&mut self, r: Resource<Held>) -> Vec<(String, Resource<Held>)> {
        let inside = self.lent(&r).map(Held::kept).unwrap_or_default();
        inside.into_iter().map(|(slot, held)| (slot, self.lend(held))).collect()
    }
    fn data(&mut self, r: Resource<Held>, key: String) -> Option<Vec<u8>> {
        super::values::wasm_get(self.owner, self.lent(&r)?, &key)
    }
    fn set_data(&mut self, r: Resource<Held>, key: String, value: Option<Vec<u8>>) {
        if let Some(held) = self.lent(&r).cloned() {
            super::values::wasm_set(self.owner, &held, &key, value);
        }
    }
    fn drop(&mut self, r: Resource<Held>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl weld::api::hooks::HostBlockState for State {
    fn block(&mut self, r: Resource<BlockView>) -> String {
        self.lent(&r).map(BlockView::block).unwrap_or_default()
    }
    fn property(&mut self, r: Resource<BlockView>, name: String) -> Option<String> {
        self.lent(&r).and_then(|b| b.property(&name))
    }
    fn with_property(&mut self, r: Resource<BlockView>, name: String, value: String) -> Option<Resource<BlockView>> {
        let state = self.lent(&r)?.with(&name, &value)?;
        Some(self.lend(state))
    }
    fn in_tag(&mut self, r: Resource<BlockView>, tag: String) -> bool {
        self.lent(&r).is_some_and(|b| b.in_tag(&tag))
    }
    fn number(&mut self, r: Resource<BlockView>) -> u32 {
        self.lent(&r).map_or(0, |b| b.number())
    }
    fn drop(&mut self, r: Resource<BlockView>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl weld::api::hooks::HostBlockContext for State {
    fn pos(&mut self, r: Resource<BlockCall>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.pos))
    }
    fn state(&mut self, r: Resource<BlockCall>) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| c.state);
        self.lend(state)
    }
    fn block_at(&mut self, r: Resource<BlockCall>, pos: weld::api::hooks::Pos) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| BlockView::at(&c.world, hook_wire::from_pos(pos)));
        self.lend(state)
    }
    fn world(&mut self, r: Resource<BlockCall>) -> Resource<WorldCall> {
        // The changes that follow are this block's: they don't wake it (`writes::applying_for`).
        if let Some(c) = self.lent(&r) {
            super::writes::queueing_for(c.pos.into());
        }
        lend_world!(self, r)
    }
    fn kept(&mut self, r: Resource<BlockCall>) -> Resource<KeptCall> {
        let kept = self.lent(&r).map(|c| Arc::clone(&c.kept)).expect("a context the server lent");
        self.lend(KeptCall(kept))
    }
    /// Owned by the guest, as a batch's `tick-context`.
    fn drop(&mut self, r: Resource<BlockCall>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl State {
    /// Runs `f` on a copy of what a block or screen keeps; a wrong name or item is noted, and fails the hook.
    fn on_kept<R>(&mut self, kept: Option<SharedCopy>, otherwise: R, f: impl FnOnce(&mut super::kept::KeptCopy) -> Result<R, String>) -> R {
        let Some(kept) = kept else { return otherwise };
        let result = f(&mut kept.lock());
        result.unwrap_or_else(|e| {
            self.misuse.push(e);
            otherwise
        })
    }
}

/// The calls by slot and number that `kept` and `menu-context` share.
macro_rules! kept_calls {
    ($ty:ident, $kept:expr) => {
        fn item(&mut self, r: Resource<$ty>, slot: String) -> Resource<Held> {
            let kept = self.lent(&r).map($kept);
            let stack = self.on_kept(kept, steel_registry::item_stack::ItemStack::empty(), |k| k.item(&slot));
            self.lend(Held::new(stack))
        }
        fn count(&mut self, r: Resource<$ty>, slot: String) -> i32 {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, 0, |k| k.count(&slot))
        }
        fn remove(&mut self, r: Resource<$ty>, slot: String, n: i32) -> i32 {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, 0, |k| k.remove(&slot, n))
        }
        fn insert(&mut self, r: Resource<$ty>, slot: String, item: String, n: i32) -> i32 {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, n, |k| k.insert(&slot, &item, n))
        }
        fn insert_item(&mut self, r: Resource<$ty>, slot: String, item: weld::api::hooks::NewItem) -> i32 {
            let item = super::values::wasm_item(self.owner, item.name, item.count, item.values);
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, item.count, |k| k.insert_item(&slot, &item))
        }
        fn set_item_data(&mut self, r: Resource<$ty>, slot: String, key: String, value: Option<Vec<u8>>) {
            let Some(key) = super::values::full_key(self.owner, &key) else { return };
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, (), |k| k.put_value(&slot, &key, value.as_deref()));
        }
        fn move_items(&mut self, r: Resource<$ty>, from: String, to: String, n: i32) -> bool {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, false, |k| k.move_items(&from, &to, n))
        }
        fn convert(&mut self, r: Resource<$ty>, from: String, n: i32, to: String, item: String, m: i32) -> bool {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, false, |k| k.convert(&from, n, &to, &item, m))
        }
        fn recipe(&mut self, r: Resource<$ty>, kind: String, slots: Vec<String>, tool: Option<Resource<Held>>) -> Option<weld::api::hooks::KindRecipe> {
            let tool = tool.and_then(|t| self.lent(&t).map(|h| h.stack.clone()));
            let kept = self.lent(&r).map($kept);
            let found = self.on_kept(kept, None, |k| k.recipe(&kind, &slots, tool.as_ref()))?;
            Some(weld::api::hooks::KindRecipe {
                id: found.id,
                numbers: found.numbers,
                results: found.results.into_iter().map(|r| weld::api::hooks::KindResult { item: r.item, count: r.count, chance: r.chance }).collect(),
                experience: found.experience,
                container: found.container,
            })
        }
        fn craft(&mut self, r: Resource<$ty>, id: String, slots: Vec<String>, to: String) -> bool {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, false, |k| k.craft(&id, &slots, &to))
        }
        fn data(&mut self, r: Resource<$ty>, name: String) -> i32 {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, 0, |k| k.data(&name))
        }
        fn set_data(&mut self, r: Resource<$ty>, name: String, value: i32) {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, (), |k| k.set_data(&name, value));
        }
        fn slots(&mut self, r: Resource<$ty>, group: String) -> Vec<String> {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, Vec::new(), |k| k.names(&group))
        }
        fn cooked(&mut self, r: Resource<$ty>, how: String, slot: String) -> Option<weld::api::hooks::Cooked> {
            let kept = self.lent(&r).map($kept);
            let made = self.on_kept(kept, None, |k| super::kept::slots::cooked(&how, &k.item(&slot)?));
            made.map(|c| weld::api::hooks::Cooked { item: c.item, count: c.count, ticks: c.ticks })
        }
        fn fuel_ticks(&mut self, r: Resource<$ty>, slot: String) -> i32 {
            let kept = self.lent(&r).map($kept);
            self.on_kept(kept, 0, |k| Ok(super::kept::slots::fuel_ticks(&k.item(&slot)?)))
        }
    };
}

/// The calls between a player and what `use-context` and `menu-context` are about; `None` for a block that keeps nothing.
macro_rules! trade_calls {
    ($ty:ident, $kept:expr) => {
        fn put_held(&mut self, r: Resource<$ty>, slot: String, n: i32) -> i32 {
            let kept = self.lent(&r).and_then($kept);
            if kept.is_none() {
                self.misuse.push("put_held is for a block that keeps something".to_owned());
            }
            self.on_kept(kept, 0, |k| k.put_held(&slot, n))
        }
        fn give(&mut self, r: Resource<$ty>, slot: String, n: i32) -> i32 {
            let kept = self.lent(&r).and_then($kept);
            if kept.is_none() {
                self.misuse.push("give is for a block that keeps something".to_owned());
            }
            self.on_kept(kept, 0, |k| k.give(&slot, n))
        }
    };
}

impl weld::api::hooks::HostKept for State {
    kept_calls!(KeptCall, |c| Arc::clone(&c.0));
    fn send_to_viewers(&mut self, r: Resource<KeptCall>, channel: String, data: Vec<u8>) {
        let kept = self.lent(&r).map(|c| Arc::clone(&c.0));
        self.on_kept(kept, (), |k| k.send_to_viewers(channel, data));
    }
    fn sleep(&mut self, r: Resource<KeptCall>) {
        if let Some(c) = self.lent(&r) {
            c.0.lock().sleep();
        }
    }
    fn sleep_for(&mut self, r: Resource<KeptCall>, ticks: i32) {
        if let Some(c) = self.lent(&r) {
            c.0.lock().sleep_for(ticks);
        }
    }
    fn viewers(&mut self, r: Resource<KeptCall>) -> i32 {
        self.lent(&r).map_or(0, |c| c.0.lock().viewers())
    }
    fn set_signal(&mut self, r: Resource<KeptCall>, signal: Option<i32>) {
        if let Some(c) = self.lent(&r) {
            c.0.lock().set_signal(signal);
        }
    }
    fn drop(&mut self, r: Resource<KeptCall>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl weld::api::hooks::HostUseContext for State {
    trade_calls!(UseCall, |c| c.kept.clone());
    fn kept(&mut self, r: Resource<UseCall>) -> Option<Resource<KeptCall>> {
        let kept = self.lent(&r)?.kept.clone()?;
        Some(self.lend(KeptCall(kept)))
    }
    fn player_id(&mut self, r: Resource<UseCall>) -> String {
        self.lent(&r).map(|c| c.player_id.clone()).unwrap_or_default()
    }
    fn player_name(&mut self, r: Resource<UseCall>) -> String {
        self.lent(&r).map(|c| c.player_name.clone()).unwrap_or_default()
    }
    fn hand(&mut self, r: Resource<UseCall>) -> weld::api::hooks::Hand {
        hook_wire::hand(self.lent(&r).map_or(super::hooks::Hand::Main, |c| c.hand))
    }
    fn held(&mut self, r: Resource<UseCall>) -> Resource<Held> {
        let held = self.lent(&r).map(|c| c.held.clone());
        self.lend(held.unwrap_or_else(|| Held::new(steel_registry::item_stack::ItemStack::empty())))
    }
    fn pos(&mut self, r: Resource<UseCall>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.pos))
    }
    fn state(&mut self, r: Resource<UseCall>) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| c.state);
        self.lend(state)
    }
    fn clicked_upper(&mut self, r: Resource<UseCall>) -> bool {
        self.lent(&r).is_some_and(|c| c.upper)
    }
    fn face(&mut self, r: Resource<UseCall>) -> weld::api::hooks::Face {
        hook_wire::face(self.lent(&r).map_or(super::hooks::Face::Up, |c| c.face))
    }
    fn block_at(&mut self, r: Resource<UseCall>, pos: weld::api::hooks::Pos) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| BlockView::at(&c.world, hook_wire::from_pos(pos)));
        self.lend(state)
    }
    fn tell_player(&mut self, r: Resource<UseCall>, message: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.messages.push(message);
        }
    }
    fn world(&mut self, r: Resource<UseCall>) -> Resource<WorldCall> {
        lend_world!(self, r)
    }
    fn set_hud(&mut self, r: Resource<UseCall>, hud: u32, value: weld::api::hooks::HudValue) {
        if let Some(change) = self.hud_change(hud, value)
            && let Ok(c) = self.table.get_mut(&r)
        {
            c.hud.push(change);
        }
    }
    fn send_to_client(&mut self, r: Resource<UseCall>, channel: String, data: Vec<u8>) {
        self.client_send(&r, |c| &mut c.client, channel, data);
    }
    fn has_client_code(&mut self, r: Resource<UseCall>) -> bool {
        self.lent(&r).is_some_and(|c| c.client.has_code)
    }
    fn open_menu(&mut self, r: Resource<UseCall>, menu: u32, title: String) -> bool {
        let owner = self.owner;
        let Ok(c) = self.table.get_mut(&r) else { return false };
        if !c.has_client || super::menus::of_mod(owner, menu).def().is_none() {
            return false;
        }
        c.open = Some((menu, title));
        true
    }
    fn drop(&mut self, r: Resource<UseCall>) -> wasmtime::Result<()> {
        // Lent for the call; Weld deletes it after (`call_used`).
        let _ = r;
        Ok(())
    }
}

impl weld::api::hooks::HostPlacingContext for State {
    fn pos(&mut self, r: Resource<super::hooks::PlacingContext>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.pos))
    }
    fn state(&mut self, r: Resource<super::hooks::PlacingContext>) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| c.state);
        self.lend(state)
    }
    fn face(&mut self, r: Resource<super::hooks::PlacingContext>) -> weld::api::hooks::Face {
        hook_wire::face(self.lent(&r).map_or(super::hooks::Face::Up, |c| c.face))
    }
    fn spot(&mut self, r: Resource<super::hooks::PlacingContext>) -> (f64, f64, f64) {
        self.lent(&r).map_or((0.0, 0.0, 0.0), |c| c.spot.into())
    }
    fn sneaking(&mut self, r: Resource<super::hooks::PlacingContext>) -> bool {
        self.lent(&r).is_some_and(|c| c.sneaking)
    }
    fn player_id(&mut self, r: Resource<super::hooks::PlacingContext>) -> Option<String> {
        self.lent(&r).and_then(|c| c.player.clone())
    }
    fn block_at(&mut self, r: Resource<super::hooks::PlacingContext>, pos: weld::api::hooks::Pos) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| BlockView::at(&c.world, hook_wire::from_pos(pos)));
        self.lend(state)
    }
    fn drop(&mut self, r: Resource<super::hooks::PlacingContext>) -> wasmtime::Result<()> {
        let _ = r;
        Ok(())
    }
}

impl weld::api::hooks::HostDropsContext for State {
    fn tool(&mut self, r: Resource<DropsCall>) -> Resource<Held> {
        let held = self.lent(&r).map(|c| c.tool.clone());
        self.lend(held.unwrap_or_else(|| Held::new(steel_registry::item_stack::ItemStack::empty())))
    }
    fn explosion(&mut self, r: Resource<DropsCall>) -> Option<f32> {
        self.lent(&r).and_then(|c| c.explosion)
    }
    fn pos(&mut self, r: Resource<DropsCall>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.pos))
    }
    fn state(&mut self, r: Resource<DropsCall>) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| c.state);
        self.lend(state)
    }
    fn block_at(&mut self, r: Resource<DropsCall>, pos: weld::api::hooks::Pos) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| BlockView::at(&c.world, hook_wire::from_pos(pos)));
        self.lend(state)
    }
    fn drop(&mut self, r: Resource<DropsCall>) -> wasmtime::Result<()> {
        let _ = r;
        Ok(())
    }
}

impl Live {
    /// The next call is stopped (a trap) after `left`: what's left of the mod's limit in this tick (`hooks`).
    pub(crate) fn set_deadline(&mut self, left: std::time::Duration) {
        // The epoch advances every millisecond (`start_ticker`); at least one, so a call can start.
        self.store.set_epoch_deadline(u64::try_from(left.as_millis()).unwrap_or(u64::MAX).max(1));
    }

    fn has(&mut self, export: &'static str) -> bool {
        if let Some((_, has)) = self.has.iter().find(|(name, _)| *name == export) {
            return *has;
        }
        let has = self.instance.get_func(&mut self.store, export).is_some();
        self.has.push((export, has));
        has
    }
}

/// Calls a package's `call-used`/`call-drops` export with a lent context: sets the call's deadline, runs
/// it, takes the context back. `Err` is a failure (`hooks::ModRef::enter` switches the mod off).
fn call_hook<C, P, W>(live: Option<&mut Live>, export: &'static str, ctx: C, params: impl FnOnce(Resource<C>) -> P) -> Result<(W, C), String>
where
    C: Send + 'static,
    P: wasmtime::component::ComponentNamedList + wasmtime::component::Lower + Send + Sync + 'static,
    W: wasmtime::component::ComponentNamedList + wasmtime::component::Lift + Send + Sync + 'static,
{
    let live = live.ok_or("it has no running WebAssembly instance")?;
    let lent = live.store.data_mut().lend(ctx);
    let borrowed = Resource::new_borrow(lent.rep());
    let result = call_export(live, export, params(borrowed));
    let ctx = live.store.data_mut().table.delete(lent).map_err(|e| format!("taking its context back: {e}"))?;
    result.map(|w| (w, ctx))
}

/// Calls one of a package's exports. `Err` is a failure, as `call_hook`'s.
fn call_export<P, W>(live: &mut Live, export: &'static str, params: P) -> Result<W, String>
where
    P: wasmtime::component::ComponentNamedList + wasmtime::component::Lower + Send + Sync + 'static,
    W: wasmtime::component::ComponentNamedList + wasmtime::component::Lift + Send + Sync + 'static,
{
    let found = live.exports.iter().find(|(name, _)| *name == export).and_then(|(_, f)| f.downcast_ref::<wasmtime::component::TypedFunc<P, W>>());
    let func = match found {
        Some(func) => *func,
        None => {
            let func = live
                .instance
                .get_typed_func::<P, W>(&mut live.store, export)
                .map_err(|e| format!("it registered a hook but its code has no `{export}` ({e:#})"))?;
            live.exports.push((export, Box::new(func)));
            func
        }
    };
    let state = live.store.data();
    state.stdout.start_call();
    state.stderr.start_call();
    let result = func.call(&mut live.store, params);
    let state = live.store.data_mut();
    state.stdout.end_call();
    state.stderr.end_call();
    if !state.ops.is_empty() {
        state.ops.clear();
        return Err("it called the registrar from a hook, after registration ended".to_owned());
    }
    if let Some(m) = state.misuse.pop() {
        return Err(m);
    }
    result.map_err(|e| failure(&e, &live.store.data().stderr.recent()))
}

/// New values for a WebAssembly mod's settings: each one's number, JSON text, and whether to take it over (else it's
/// only checked). As the mod read them, or why not; if it refuses one, none is taken over.
pub(crate) fn call_apply_settings(live: Option<&mut Live>, values: Vec<(u32, String, bool)>) -> Result<Vec<Result<String, String>>, String> {
    let live = live.ok_or("it has no running WebAssembly instance")?;
    let sent = values.len();
    let (read,): (Vec<Result<String, String>>,) = call_export(live, "apply-settings", (values,))?;
    if read.len() == sent { Ok(read) } else { Err(format!("it answered {} of {sent} new settings", read.len())) }
}

/// Puts a finished hook's copy of what its block keeps back.
fn put_back(kept: Option<&super::kept::Kept>, copy: Option<&SharedCopy>) {
    if let (Some(kept), Some(copy)) = (kept, copy) {
        kept.put_back(copy);
    }
}

/// A WebAssembly mod's `on_used` hook number `n`.
pub(crate) fn call_used(live: Option<&mut Live>, n: u32, ctx: &super::hooks::UseContext<'_>) -> Result<super::hooks::Used, String> {
    let call = UseCall {
        world: Arc::clone(ctx.world),
        owner: ctx.owner,
        player_name: ctx.player_name(),
        player_id: ctx.player_id(),
        hand: ctx.hand,
        held: ctx.held.clone(),
        pos: ctx.pos,
        state: ctx.state,
        face: ctx.face,
        upper: ctx.clicked_upper(),
        messages: Vec::new(),
        has_client: super::menus::has_client(ctx.player),
        open: None,
        hud: Vec::new(),
        client: ClientLink::of(ctx.player, ctx.owner),
        kept: ctx.kept().map(super::kept::Kept::copy),
    };
    let ((used,), call): ((weld::api::hooks::Used,), UseCall) = call_hook(live, "call-used", call, |c| (n, c))?;
    put_back(ctx.kept(), call.kept.as_ref());
    for m in &call.messages {
        ctx.tell_player(m);
    }
    if let Some((menu, title)) = &call.open {
        ctx.open_menu(super::menus::of_mod(ctx.owner, *menu), title);
    }
    for (h, change) in call.hud {
        ctx.hud().apply(h, change);
    }
    call.client.deliver(ctx.player, ctx.owner);
    Ok(hook_wire::used(used))
}

/// A WebAssembly mod's screen hook number `n`: `on_button` with the button's name, or `on_tick`.
pub(crate) fn call_menu(live: Option<&mut Live>, n: u32, button: Option<&str>, ctx: &super::menus::MenuContext<'_>) -> Result<(), String> {
    let def = ctx.def();
    let call = MenuCall {
        world: Arc::clone(ctx.world_arc()),
        owner: def.owner.id(),
        block: ctx.from_block(),
        player_name: ctx.player_name(),
        player_id: ctx.player_id(),
        pos: ctx.pos(),
        kept: ctx.kept().copy(),
        messages: Vec::new(),
        hud: Vec::new(),
        client: ClientLink::of(ctx.player_ref(), def.owner.id()),
    };
    let ((), call): ((), MenuCall) = match button {
        Some(b) => call_hook(live, "call-menu-button", call, |c| (n, b.to_owned(), c))?,
        None => call_hook(live, "call-menu-tick", call, |c| (n, c))?,
    };
    ctx.kept().put_back(&call.kept);
    for m in &call.messages {
        ctx.tell_player(m);
    }
    for (h, change) in call.hud {
        ctx.hud().apply(h, change);
    }
    call.client.deliver(ctx.player_ref(), def.owner.id());
    Ok(())
}

impl weld::api::hooks::HostMenuContext for State {
    fn player_id(&mut self, r: Resource<MenuCall>) -> String {
        self.lent(&r).map(|c| c.player_id.clone()).unwrap_or_default()
    }
    fn player_name(&mut self, r: Resource<MenuCall>) -> String {
        self.lent(&r).map(|c| c.player_name.clone()).unwrap_or_default()
    }
    fn set_hud(&mut self, r: Resource<MenuCall>, hud: u32, value: weld::api::hooks::HudValue) {
        if let Some(change) = self.hud_change(hud, value)
            && let Ok(c) = self.table.get_mut(&r)
        {
            c.hud.push(change);
        }
    }
    fn send_to_client(&mut self, r: Resource<MenuCall>, channel: String, data: Vec<u8>) {
        self.client_send(&r, |c| &mut c.client, channel, data);
    }
    fn has_client_code(&mut self, r: Resource<MenuCall>) -> bool {
        self.lent(&r).is_some_and(|c| c.client.has_code)
    }
    fn tell_player(&mut self, r: Resource<MenuCall>, message: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.messages.push(message);
        }
    }
    fn pos(&mut self, r: Resource<MenuCall>) -> Option<weld::api::hooks::Pos> {
        self.lent(&r).and_then(|c| c.pos).map(hook_wire::pos)
    }
    fn world(&mut self, r: Resource<MenuCall>) -> Resource<WorldCall> {
        let world = self.lent(&r).map(|c| (Arc::clone(&c.world), c.owner, c.block));
        self.lend(WorldCall(world))
    }
    kept_calls!(MenuCall, |c| Arc::clone(&c.kept));
    trade_calls!(MenuCall, |c| Some(Arc::clone(&c.kept)));
    fn drop(&mut self, r: Resource<MenuCall>) -> wasmtime::Result<()> {
        // Lent for the call; Weld deletes it after (`call_menu`).
        let _ = r;
        Ok(())
    }
}

/// A WebAssembly mod's `placed_as` hook number `n`.
pub(crate) fn call_placed_as(mut live: Option<&mut Live>, n: u32, ctx: super::hooks::PlacingContext) -> Result<Option<BlockView>, String> {
    let ((state,), _): ((Option<Resource<BlockView>>,), super::hooks::PlacingContext) = call_hook(live.as_deref_mut(), "call-placed-as", ctx, |c| (n, c))?;
    let (Some(state), Some(live)) = (state, live) else { return Ok(None) };
    live.store.data_mut().table.delete(state).map(Some).map_err(|e| format!("taking its state: {e}"))
}

/// A WebAssembly mod's `on_drops` hook number `n`.
pub(crate) fn call_drops(live: Option<&mut Live>, n: u32, ctx: &super::hooks::DropsContext<'_>) -> Result<super::hooks::Drops, String> {
    let call = DropsCall { world: Arc::clone(ctx.world), tool: ctx.tool.clone(), explosion: ctx.explosion, pos: ctx.pos, state: ctx.state };
    let ((drops,), _): ((weld::api::hooks::Drops,), DropsCall) = call_hook(live, "call-drops", call, |c| (n, c))?;
    Ok(hook_wire::drops(drops))
}

/// A WebAssembly mod's `on_placed` hook number `n`.
pub(crate) fn call_placed(live: Option<&mut Live>, n: u32, ctx: &super::hooks::PlacedContext<'_>) -> Result<(), String> {
    let call = PlacedCall {
        world: Arc::clone(ctx.world),
        owner: ctx.owner,
        pos: ctx.pos,
        state: ctx.state,
        old_state: ctx.old_state,
        moved_by_piston: ctx.moved_by_piston,
    };
    let ((), _): ((), PlacedCall) = call_hook(live, "call-placed", call, |c| (n, c))?;
    Ok(())
}

/// A WebAssembly mod's `on_neighbor_changed` hook number `n`.
pub(crate) fn call_neighbor_changed(live: Option<&mut Live>, n: u32, ctx: &super::hooks::NeighborContext<'_>) -> Result<(), String> {
    let call = NeighborCall { world: Arc::clone(ctx.world), owner: ctx.owner, pos: ctx.pos, state: ctx.state, from_block: ctx.from_block(), kept: ctx.kept().map(super::kept::Kept::copy) };
    let ((), call): ((), NeighborCall) = call_hook(live, "call-neighbor-changed", call, |c| (n, c))?;
    put_back(ctx.kept(), call.kept.as_ref());
    Ok(())
}

/// A WebAssembly mod's `on_scheduled_tick` (or, `random`, `on_random_tick`) hook number `n`.
pub(crate) fn call_tick(live: Option<&mut Live>, random: bool, n: u32, ctx: &super::hooks::TickContext<'_>) -> Result<(), String> {
    let kept = ctx.kept().map(super::kept::Kept::copy);
    call_ticks(live, random, vec![(n, tick_call(ctx, kept.clone()))])?;
    put_back(ctx.kept(), kept.as_ref());
    Ok(())
}

fn tick_call(ctx: &super::hooks::TickContext<'_>, kept: Option<SharedCopy>) -> TickCall {
    TickCall { world: Arc::clone(ctx.world), owner: ctx.owner, pos: ctx.pos, state: ctx.state, kept }
}

/// A world tick's random ticks on one package's blocks, in one call (`hooks::run_random_ticks`).
pub(crate) fn call_random_ticks(live: Option<&mut Live>, ticks: &[(u32, super::hooks::TickContext<'_>, Option<SharedCopy>)]) -> Result<(), String> {
    call_ticks(live, true, ticks.iter().map(|(n, ctx, kept)| (*n, tick_call(ctx, kept.clone()))).collect())
}

/// Ticks in one call. The contexts are handed over owned; the guest drops each after its hook. A package built before 0.1.19 has no
/// `call-ticks` and gets them bare, one built before 0.1.3 one by one.
fn call_ticks(live: Option<&mut Live>, random: bool, ticks: Vec<(u32, TickCall)>) -> Result<(), String> {
    let live = live.ok_or("it has no running WebAssembly instance")?;
    if live.has("call-ticks") {
        let state = live.store.data_mut();
        let list: Vec<_> = ticks
            .into_iter()
            .map(|(hook, c)| weld::api::hooks::Tick { hook, random, at: hook_wire::pos(c.pos), state: c.state.number(), ctx: state.lend(c) })
            .collect();
        return call_export(live, "call-ticks", (list,));
    }
    if random && live.has("call-random-ticks") {
        let state = live.store.data_mut();
        let list: Vec<_> = ticks.into_iter().map(|(n, c)| (n, state.lend(c))).collect();
        return call_export(live, "call-random-ticks", (list,));
    }
    for (n, call) in ticks {
        let ((), _): ((), TickCall) = call_hook(Some(&mut *live), "call-tick", call, |c| (n, random, c))?;
    }
    Ok(())
}

/// A world tick's `on_block_tick`s of one package's blocks, in one call (`kept::run_block_ticks`): each hook's number, its
/// block, and the copy of what that keeps. The guest drops each context after its hook.
pub(crate) fn call_block_ticks(
    live: Option<&mut Live>,
    world: &Arc<crate::world::World>,
    owner: &'static str,
    ticks: Vec<(u32, super::hooks::Pos, BlockView, SharedCopy)>,
) -> Result<(), String> {
    let live = live.ok_or("it has no running WebAssembly instance")?;
    let more = live.has("call-working-blocks");
    let state = live.store.data_mut();
    let lent = ticks.into_iter().map(|(n, pos, block, kept)| (n, pos, block, state.lend(BlockCall { world: Arc::clone(world), owner, pos, state: block, kept })));
    if more {
        let list: Vec<_> = lent.map(|(hook, pos, block, ctx)| weld::api::hooks::BlockTick { hook, at: hook_wire::pos(pos), state: block.number(), ctx }).collect();
        return call_export(live, "call-working-blocks", (list,));
    }
    let list: Vec<(u32, Resource<BlockCall>)> = lent.map(|(n, _, _, ctx)| (n, ctx)).collect();
    call_export(live, "call-block-ticks", (list,))
}

/// The event resources' methods: each is a wrapper around `EventCall`.
macro_rules! event_host {
    ($trait:ident, $ty:ident { $($extra:tt)* }) => {
        impl weld::api::hooks::$trait for State {
            fn player_name(&mut self, r: Resource<$ty>) -> String {
                self.lent(&r).map(|c| c.0.name.clone()).unwrap_or_default()
            }
            fn player_id(&mut self, r: Resource<$ty>) -> String {
                self.lent(&r).map(|c| c.0.id.clone()).unwrap_or_default()
            }
            fn pos(&mut self, r: Resource<$ty>) -> weld::api::hooks::Pos {
                hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.0.pos))
            }
            fn drop(&mut self, _r: Resource<$ty>) -> wasmtime::Result<()> {
                // Lent for the call; Weld deletes it after (`call_event`).
                Ok(())
            }
            $($extra)*
        }
    };
}

macro_rules! event_state {
    ($ty:ident) => {
        fn state(&mut self, r: Resource<$ty>) -> Resource<BlockView> {
            let state = self.lent(&r).map_or_else(BlockView::air, |c| c.0.state);
            self.lend(state)
        }
    };
}
macro_rules! event_tool {
    ($ty:ident) => {
        fn tool(&mut self, r: Resource<$ty>) -> Resource<Held> {
            let held = self.lent(&r).map(|c| c.0.tool.clone());
            self.lend(held.unwrap_or_else(|| Held::new(steel_registry::item_stack::ItemStack::empty())))
        }
    };
}
macro_rules! event_tell {
    ($ty:ident) => {
        fn tell_player(&mut self, r: Resource<$ty>, message: String) {
            if let Ok(c) = self.table.get_mut(&r) {
                c.0.messages.push(message);
            }
        }
    };
}
macro_rules! event_hud {
    ($ty:ident) => {
        fn set_hud(&mut self, r: Resource<$ty>, hud: u32, value: weld::api::hooks::HudValue) {
            if let Some(change) = self.hud_change(hud, value)
                && let Ok(c) = self.table.get_mut(&r)
            {
                c.0.hud.push(change);
            }
        }
    };
}
macro_rules! event_client {
    ($ty:ident) => {
        fn send_to_client(&mut self, r: Resource<$ty>, channel: String, data: Vec<u8>) {
            self.client_send(&r, |c| &mut c.0.client, channel, data);
        }
        fn has_client_code(&mut self, r: Resource<$ty>) -> bool {
            self.lent(&r).is_some_and(|c| c.0.client.has_code)
        }
    };
}
macro_rules! event_breaks {
    ($ty:ident) => {
        fn break_block_as_player(&mut self, r: Resource<$ty>, pos: weld::api::hooks::Pos) {
            if let Ok(c) = self.table.get_mut(&r) {
                c.0.breaks.push(hook_wire::from_pos(pos).into());
            }
        }
    };
}
macro_rules! event_by_mod {
    ($ty:ident) => {
        fn by_mod(&mut self, r: Resource<$ty>) -> bool {
            self.lent(&r).is_some_and(|c| c.0.by_mod)
        }
    };
}
macro_rules! event_give {
    ($ty:ident) => {
        fn give(&mut self, r: Resource<$ty>, item: String, count: i32) {
            if let Ok(c) = self.table.get_mut(&r) {
                c.0.gifts.push((item, count));
            }
        }
    };
}
macro_rules! event_world {
    ($ty:ident) => {
        fn world(&mut self, r: Resource<$ty>) -> Resource<WorldCall> {
            let world = self.lent(&r).map(|c| WorldCall::event(&c.0.world, c.0.owner));
            self.lend(WorldCall(world.and_then(|w| w.0)))
        }
    };
}

event_host!(HostBreakEvent, BreakCall {
    event_state!(BreakCall);
    event_tool!(BreakCall);
    event_tell!(BreakCall);
    event_hud!(BreakCall);
    event_breaks!(BreakCall);
    event_by_mod!(BreakCall);
});
event_host!(HostBrokenEvent, BrokenCall {
    event_state!(BrokenCall);
    event_tool!(BrokenCall);
    event_tell!(BrokenCall);
    event_world!(BrokenCall);
    event_hud!(BrokenCall);
    event_client!(BrokenCall);
    event_breaks!(BrokenCall);
    event_by_mod!(BrokenCall);
});
event_host!(HostPlacedEvent, PlacedEventCall {
    event_state!(PlacedEventCall);
    event_tell!(PlacedEventCall);
    event_world!(PlacedEventCall);
    event_hud!(PlacedEventCall);
    event_client!(PlacedEventCall);
    event_breaks!(PlacedEventCall);
});
event_host!(HostJoinedEvent, JoinedCall {
    event_tell!(JoinedCall);
    event_hud!(JoinedCall);
    event_world!(JoinedCall);
    event_client!(JoinedCall);
    event_give!(JoinedCall);
    event_breaks!(JoinedCall);
});
event_host!(HostUseEvent, UseEventCall {
    event_tell!(UseEventCall);
    event_hud!(UseEventCall);
    event_give!(UseEventCall);
    event_world!(UseEventCall);
    event_breaks!(UseEventCall);
    fn hand(&mut self, r: Resource<UseEventCall>) -> weld::api::hooks::Hand {
        match self.lent(&r).map(|c| c.1) {
            Some(steel_utils::types::InteractionHand::OffHand) => weld::api::hooks::Hand::Off,
            _ => weld::api::hooks::Hand::Main,
        }
    }
    fn held(&mut self, r: Resource<UseEventCall>) -> Resource<Held> {
        let held = self.lent(&r).map(|c| c.0.tool.clone());
        self.lend(held.unwrap_or_else(|| Held::new(steel_registry::item_stack::ItemStack::empty())))
    }
    fn block(&mut self, r: Resource<UseEventCall>) -> Option<weld::api::hooks::Pos> {
        self.lent(&r).and_then(|c| c.2).map(|(pos, _)| hook_wire::pos(pos.into()))
    }
    fn face(&mut self, r: Resource<UseEventCall>) -> Option<weld::api::hooks::Face> {
        self.lent(&r).and_then(|c| c.2).map(|(_, face)| hook_wire::face(face.into()))
    }
    fn state(&mut self, r: Resource<UseEventCall>) -> Option<Resource<BlockView>> {
        let state = self.lent(&r).and_then(|c| c.2.map(|_| c.0.state))?;
        Some(self.lend(state))
    }
    fn open_menu(&mut self, r: Resource<UseEventCall>, menu: u32, title: String) -> bool {
        let owner = self.owner;
        let Ok(c) = self.table.get_mut(&r) else { return false };
        if !c.0.has_client || super::menus::of_mod(owner, menu).def().is_none() {
            return false;
        }
        c.0.menu = Some((menu, title));
        true
    }
    fn entity(&mut self, r: Resource<UseEventCall>) -> Option<weld::api::hooks::EntityInfo> {
        self.lent(&r).and_then(|c| c.3.clone())
    }
});
event_host!(HostChatEvent, ChatCall {
    event_tell!(ChatCall);
    fn message(&mut self, r: Resource<ChatCall>) -> String {
        self.lent(&r).map(|c| c.1.clone()).unwrap_or_default()
    }
});
event_host!(HostPlayerEvent, PlayerCall {
    event_tell!(PlayerCall);
    event_hud!(PlayerCall);
    event_give!(PlayerCall);
    event_world!(PlayerCall);
    event_breaks!(PlayerCall);
    event_client!(PlayerCall);
    fn after_death(&mut self, r: Resource<PlayerCall>) -> bool {
        self.lent(&r).is_some_and(|c| c.0.after_death)
    }
});
event_host!(HostLeftEvent, LeftCall { event_world!(LeftCall); });

/// Hands on what a package's handler asked for the player: chat lines and HUD changes at once, items and breaks
/// to the event (`asked`), which does them once the mod has returned.
fn deliver(player: &crate::player::Player, owner: &'static str, call: EventCall, asked: &super::events::Asked) {
    for m in &call.messages {
        #[cfg(test)]
        super::entities::note(player, m);
        player.send_packet(steel_protocol::packets::game::CSystemChat { content: text_components::TextComponent::plain(m.clone()), overlay: false });
    }
    for (item, count) in &call.gifts {
        asked.give(item, *count);
    }
    for (h, change) in call.hud {
        super::hud::Hud { player }.apply(h, change);
    }
    call.client.deliver(player, owner);
    for pos in call.breaks {
        asked.break_block(player, pos.into());
    }
    if let Some((menu, title)) = call.menu {
        asked.open_menu(player, super::menus::of_mod(owner, menu), &title);
    }
}

impl State {
    /// A package's `set-hud`: its element and the change, or the misuse noted (the hook fails).
    fn hud_change(&mut self, hud: u32, value: weld::api::hooks::HudValue) -> Option<(super::hud::ModHud, super::hud::Change)> {
        use super::hud::Change;
        use weld::api::hooks::HudValue;
        let change = match value {
            HudValue::Hide => Change::Hide,
            HudValue::Bar(v) => Change::Bar(v),
            HudValue::Text(t) => Change::Text(t),
            HudValue::Show => Change::Show,
        };
        let Some(h) = super::hud::of_mod(self.owner, hud) else {
            self.misuse.push(format!("set-hud: the mod has no HUD element {hud}"));
            return None;
        };
        if let Some(why) = super::hud::misfit(h, &change) {
            self.misuse.push(why);
            return None;
        }
        Some((h, change))
    }
}

/// What a WebAssembly key hook is lent (0.1.10): a copy of who pressed it, and what it asks for them.
pub struct KeyCall(EventCall);

event_host!(HostKeyContext, KeyCall {
    fn open_menu(&mut self, r: Resource<KeyCall>, menu: u32, title: String) -> bool {
        let owner = self.owner;
        let Ok(c) = self.table.get_mut(&r) else { return false };
        if !c.0.has_client || super::menus::of_mod(owner, menu).def().is_none() {
            return false;
        }
        c.0.menu = Some((menu, title));
        true
    }
    event_tell!(KeyCall);
    event_world!(KeyCall);
    event_hud!(KeyCall);
    event_client!(KeyCall);
    fn give(&mut self, r: Resource<KeyCall>, item: String, count: i32) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.0.gifts.push((item, count));
        }
    }
});

/// What a WebAssembly `on-client-message` hook is lent (0.1.12): a copy of who sent it, and what it asks for
/// them.
pub struct MessageCall(EventCall);

event_host!(HostMessageContext, MessageCall {
    event_tell!(MessageCall);
    event_world!(MessageCall);
    event_hud!(MessageCall);
    event_client!(MessageCall);
    fn give(&mut self, r: Resource<MessageCall>, item: String, count: i32) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.0.gifts.push((item, count));
        }
    }
});

/// A WebAssembly mod's `on-client-message` handler number `n`, with the message's bytes.
pub(crate) fn call_client_message(live: Option<&mut Live>, n: u32, ctx: &super::messages::MessageContext<'_>, bytes: &[u8]) -> Result<(), String> {
    let call = EventCall::new(ctx.world, ctx.owner, ctx.player, ctx.pos());
    let ((), MessageCall(call)): ((), MessageCall) = call_hook(live, "call-client-message", MessageCall(call), |c| (n, bytes.to_vec(), c))?;
    deliver(ctx.player, ctx.owner, call, &ctx.asked);
    Ok(())
}

/// A WebAssembly mod's `on-found` handler number `n`.
pub(crate) fn call_found(live: Option<&mut Live>, n: u32, ev: &super::searches::FoundEvent<'_>) -> Result<(), String> {
    let call = EventCall::new(ev.ctx.world, ev.ctx.owner, ev.ctx.player, ev.ctx.pos());
    let found = ev.found.map(|(pos, name)| (hook_wire::pos(*pos), name.clone()));
    let ((), MessageCall(call)): ((), MessageCall) = call_hook(live, "call-found", MessageCall(call), |c| (n, ev.what.to_owned(), found, c))?;
    deliver(ev.ctx.player, ev.ctx.owner, call, &ev.ctx.asked);
    Ok(())
}

/// What a WebAssembly handler of `happenings` is lent: copies, and what it spares.
pub struct HappeningCall {
    world: Arc<crate::world::World>,
    owner: &'static str,
    pos: super::hooks::Pos,
    from: super::hooks::Pos,
    who: Option<weld::api::hooks::EntityInfo>,
    other: Option<weld::api::hooks::EntityInfo>,
    by: Option<weld::api::hooks::EntityInfo>,
    item: Held,
    state: BlockView,
    blocks: Vec<super::hooks::Pos>,
    entities: Vec<weld::api::hooks::EntityInfo>,
    face: Option<super::hooks::Face>,
    number: f64,
    word: &'static str,
    on: bool,
    by_mod: bool,
    spared: Vec<super::hooks::Pos>,
    spares_all: bool,
    spared_entities: Vec<String>,
}

impl weld::api::hooks::HostHappening for State {
    fn world(&mut self, r: Resource<HappeningCall>) -> Resource<WorldCall> {
        let world = self.lent(&r).map(|c| WorldCall::event(&c.world, c.owner));
        self.lend(WorldCall(world.and_then(|w| w.0)))
    }
    fn pos(&mut self, r: Resource<HappeningCall>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.pos))
    }
    fn from_pos(&mut self, r: Resource<HappeningCall>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.from))
    }
    fn who(&mut self, r: Resource<HappeningCall>) -> Option<weld::api::hooks::EntityInfo> {
        self.lent(&r).and_then(|c| c.who.clone())
    }
    fn other(&mut self, r: Resource<HappeningCall>) -> Option<weld::api::hooks::EntityInfo> {
        self.lent(&r).and_then(|c| c.other.clone())
    }
    fn by(&mut self, r: Resource<HappeningCall>) -> Option<weld::api::hooks::EntityInfo> {
        self.lent(&r).and_then(|c| c.by.clone())
    }
    fn item(&mut self, r: Resource<HappeningCall>) -> Resource<Held> {
        let item = self.lent(&r).map(|c| c.item.clone());
        self.lend(item.unwrap_or_else(|| Held::new(steel_registry::item_stack::ItemStack::empty())))
    }
    fn state(&mut self, r: Resource<HappeningCall>) -> Resource<BlockView> {
        let state = self.lent(&r).map_or_else(BlockView::air, |c| c.state);
        self.lend(state)
    }
    fn blocks(&mut self, r: Resource<HappeningCall>) -> Vec<weld::api::hooks::Pos> {
        self.lent(&r).map(|c| c.blocks.iter().map(|p| hook_wire::pos(*p)).collect()).unwrap_or_default()
    }
    fn entities(&mut self, r: Resource<HappeningCall>) -> Vec<weld::api::hooks::EntityInfo> {
        self.lent(&r).map(|c| c.entities.clone()).unwrap_or_default()
    }
    fn face(&mut self, r: Resource<HappeningCall>) -> Option<weld::api::hooks::Face> {
        self.lent(&r).and_then(|c| c.face).map(hook_wire::face)
    }
    fn number(&mut self, r: Resource<HappeningCall>) -> f64 {
        self.lent(&r).map_or(0.0, |c| c.number)
    }
    fn word(&mut self, r: Resource<HappeningCall>) -> String {
        self.lent(&r).map(|c| c.word.to_owned()).unwrap_or_default()
    }
    fn on(&mut self, r: Resource<HappeningCall>) -> bool {
        self.lent(&r).is_some_and(|c| c.on)
    }
    fn by_mod(&mut self, r: Resource<HappeningCall>) -> bool {
        self.lent(&r).is_some_and(|c| c.by_mod)
    }
    fn spare(&mut self, r: Resource<HappeningCall>, blocks: Vec<weld::api::hooks::Pos>) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.spared.extend(blocks.into_iter().map(|p| super::hooks::Pos { x: p.x, y: p.y, z: p.z }));
        }
    }
    fn spare_all_blocks(&mut self, r: Resource<HappeningCall>) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.spares_all = true;
        }
    }
    fn spare_entity(&mut self, r: Resource<HappeningCall>, id: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.spared_entities.push(id);
        }
    }
    fn drop(&mut self, _r: Resource<HappeningCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

/// A WebAssembly mod's handler number `n` of one of the events of `happenings`.
pub(crate) fn call_happening(live: Option<&mut Live>, n: u32, ev: &super::happenings::Happening) -> Result<super::events::Verdict, String> {
    use super::events_ii::EntityView;
    let info = |e: &Option<crate::entity::SharedEntity>| e.as_deref().map(|e| entity_info(EntityView::inside(e)));
    let explodes = ev.kind == super::happenings::Kind::Explosion;
    let call = HappeningCall {
        world: Arc::clone(&ev.world),
        owner: ev.owner.get(),
        pos: ev.pos.into(),
        from: ev.from.into(),
        who: info(&ev.who),
        other: info(&ev.other),
        by: info(&ev.by),
        item: Held::new(ev.item.clone()),
        state: BlockView { state: ev.state },
        blocks: ev.blocks.iter().map(|p| (*p).into()).collect(),
        entities: if explodes { ev.entities().into_iter().map(|e| entity_info(EntityView::shared(e))).collect() } else { Vec::new() },
        face: ev.face.map(Into::into),
        number: ev.number,
        word: ev.word,
        on: ev.on,
        by_mod: ev.by_mod,
        spared: Vec::new(),
        spares_all: false,
        spared_entities: Vec::new(),
    };
    let ((verdict,), call): ((weld::api::hooks::Verdict,), HappeningCall) = call_hook(live, "call-happening", call, |c| (n, c))?;
    let mut spared = ev.spared.borrow_mut();
    spared.extend(call.spared.into_iter().map(steel_utils::BlockPos::from));
    if call.spares_all {
        spared.extend(&ev.blocks);
    }
    ev.spared_entities.borrow_mut().extend(call.spared_entities.iter().filter_map(|id| id.parse::<uuid::Uuid>().ok()));
    Ok(match verdict {
        weld::api::hooks::Verdict::Allow => super::events::Verdict::Allow,
        weld::api::hooks::Verdict::Cancel => super::events::Verdict::Cancel,
    })
}

/// A package's place for what a player carries, by its short name.
fn carried_key(owner: &str, name: &str) -> Option<super::carried::ModCarried> {
    let key = super::saved::declared(owner, &super::carried::key(name), super::saved::Scope::Player)?;
    Some(super::carried::ModCarried { key: super::saved::intern(key) })
}

/// A WebAssembly mod's key hook number `n` (pressed or released).
pub(crate) fn call_key(live: Option<&mut Live>, n: u32, ctx: &super::keys::KeyContext<'_>) -> Result<(), String> {
    let call = EventCall::new(ctx.world, ctx.owner, ctx.player, ctx.pos());
    let ((), KeyCall(call)): ((), KeyCall) = call_hook(live, "call-key", KeyCall(call), |c| (n, c))?;
    deliver(ctx.player, ctx.owner, call, &ctx.asked);
    Ok(())
}

/// A WebAssembly mod's `on_block_break` handler number `n`.
pub(crate) fn call_block_break(live: Option<&mut Live>, n: u32, ev: &super::events::BreakEvent<'_>) -> Result<super::events::Verdict, String> {
    // A before event can't change the world: its call has no `world`, so no owner is needed.
    let mut call = EventCall::new(&ev.player.get_world(), "", ev.player, ev.pos.into());
    call.state = BlockView { state: ev.state };
    call.tool = ev.tool().clone();
    let ((verdict,), BreakCall(call)): ((weld::api::hooks::Verdict,), BreakCall) = call_hook(live, "call-block-break", BreakCall(call), |c| (n, c))?;
    deliver(ev.player, "", call, &ev.asked);
    Ok(match verdict {
        weld::api::hooks::Verdict::Allow => super::events::Verdict::Allow,
        weld::api::hooks::Verdict::Cancel => super::events::Verdict::Cancel,
    })
}

/// A WebAssembly mod's `on_block_broken` handler number `n`.
pub(crate) fn call_block_broken(live: Option<&mut Live>, n: u32, ev: &super::events::BrokenEvent<'_>) -> Result<(), String> {
    let mut call = EventCall::new(ev.world, ev.owner, ev.player, ev.pos.into());
    call.state = BlockView { state: ev.state };
    call.tool = ev.tool().clone();
    let ((), BrokenCall(call)): ((), BrokenCall) = call_hook(live, "call-block-broken", BrokenCall(call), |c| (n, c))?;
    deliver(ev.player, ev.owner, call, &ev.asked);
    Ok(())
}

/// A WebAssembly mod's `on_block_placed` handler number `n`.
pub(crate) fn call_block_placed(live: Option<&mut Live>, n: u32, ev: &super::events::PlacedEvent<'_>) -> Result<(), String> {
    let mut call = EventCall::new(ev.world, ev.owner, ev.player, ev.pos.into());
    call.state = BlockView { state: ev.state };
    let ((), PlacedEventCall(call)): ((), PlacedEventCall) = call_hook(live, "call-block-placed", PlacedEventCall(call), |c| (n, c))?;
    deliver(ev.player, ev.owner, call, &ev.asked);
    Ok(())
}

/// A WebAssembly mod's `on_player_joined` handler number `n`.
pub(crate) fn call_player_joined(live: Option<&mut Live>, n: u32, ev: &super::events::JoinedEvent<'_>) -> Result<(), String> {
    let call = EventCall::new(ev.world, ev.owner, ev.player, ev.pos());
    let ((), JoinedCall(call)): ((), JoinedCall) = call_hook(live, "call-player-joined", JoinedCall(call), |c| (n, c))?;
    deliver(ev.player, ev.owner, call, &ev.asked);
    Ok(())
}

// ---- Step 9b's events (events_ii) ----

fn entity_info(e: super::events_ii::EntityView<'_>) -> weld::api::hooks::EntityInfo {
    weld::api::hooks::EntityInfo {
        kind: e.kind(),
        uuid: e.uuid(),
        pos: hook_wire::pos(e.pos()),
        health: e.health(),
        player_name: e.player_name(),
        main_hand: e.main_hand(),
        off_hand: e.off_hand(),
    }
}

/// What a WebAssembly `on_entity_damage` handler is lent: copies, and the amount it sets.
pub struct DamageCall {
    entity: weld::api::hooks::EntityInfo,
    damage_type: String,
    amount: f32,
    attacker: Option<weld::api::hooks::EntityInfo>,
    direct: Option<weld::api::hooks::EntityInfo>,
    tells: Vec<(String, String)>,
}

/// What a WebAssembly `on_entity_damaged` or `on_entity_death` handler is lent.
pub struct HurtCall {
    entity: weld::api::hooks::EntityInfo,
    damage_type: String,
    amount: f32,
    attacker: Option<weld::api::hooks::EntityInfo>,
    direct: Option<weld::api::hooks::EntityInfo>,
    tells: Vec<(String, String)>,
    world: Arc<crate::world::World>,
    owner: &'static str,
}

/// What an effect's hook in a package is lent (0.1.19).
pub struct EffectCall {
    entity: weld::api::hooks::EntityInfo,
    world: Arc<crate::world::World>,
    owner: &'static str,
    effect: String,
    level: u32,
    ticks: i32,
}

impl weld::api::hooks::HostEffectContext for State {
    fn entity(&mut self, r: Resource<EffectCall>) -> weld::api::hooks::EntityInfo {
        self.lent(&r).map(|c| c.entity.clone()).unwrap_or_else(no_entity)
    }
    fn level(&mut self, r: Resource<EffectCall>) -> u32 {
        self.lent(&r).map_or(1, |c| c.level)
    }
    fn ticks_left(&mut self, r: Resource<EffectCall>) -> i32 {
        self.lent(&r).map_or(0, |c| c.ticks)
    }
    fn end(&mut self, r: Resource<EffectCall>) {
        let Some((id, effect)) = self.lent(&r).map(|c| (c.entity.uuid.clone(), c.effect.clone())) else { return };
        if let Some(entity) = super::entities::find(&id) {
            super::entities::ask(entity.as_ref(), super::entities::Ask::EndEffect(effect));
        }
    }
    fn world(&mut self, r: Resource<EffectCall>) -> Resource<WorldCall> {
        let world = self.lent(&r).map(|c| WorldCall::event(&c.world, c.owner));
        self.lend(WorldCall(world.and_then(|w| w.0)))
    }
    fn drop(&mut self, _r: Resource<EffectCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

/// A WebAssembly mod's effect hook number `n`.
pub(crate) fn call_effect(live: Option<&mut Live>, n: u32, ctx: &super::effects::EffectContext<'_>) -> Result<(), String> {
    let (world, owner, effect) = ctx.parts();
    let call = EffectCall { entity: entity_info(ctx.entity()), world: Arc::clone(world), owner, effect: effect.to_string(), level: ctx.level(), ticks: ctx.ticks_left() };
    let ((), _call): ((), EffectCall) = call_hook(live, "call-effect", call, |c| (n, c))?;
    Ok(())
}

/// What a hook of something worn in a package is lent (0.1.19).
pub struct WornCall {
    player: weld::api::hooks::EntityInfo,
    world: Arc<crate::world::World>,
    owner: &'static str,
    place: usize,
    item: Held,
    on: bool,
}

impl WornCall {
    fn new(ctx: &super::worn_code::WornContext<'_>) -> Self {
        let (world, owner, place) = ctx.parts();
        Self { player: entity_info(ctx.player()), world: Arc::clone(world), owner, place, item: ctx.item().clone(), on: ctx.is_on() }
    }
}

impl weld::api::hooks::HostWornContext for State {
    fn player(&mut self, r: Resource<WornCall>) -> weld::api::hooks::EntityInfo {
        self.lent(&r).map(|c| c.player.clone()).unwrap_or_else(no_entity)
    }
    fn slot(&mut self, r: Resource<WornCall>) -> String {
        self.lent(&r).map(|c| super::worn_code::slot_at(c.place).0.to_owned()).unwrap_or_default()
    }
    fn number(&mut self, r: Resource<WornCall>) -> u32 {
        self.lent(&r).map_or(0, |c| super::worn_code::slot_at(c.place).1)
    }
    fn item(&mut self, r: Resource<WornCall>) -> Resource<Held> {
        let item = self.lent(&r).map(|c| c.item.clone());
        self.lend(item.unwrap_or_else(|| Held::new(steel_registry::item_stack::ItemStack::empty())))
    }
    fn is_on(&mut self, r: Resource<WornCall>) -> bool {
        self.lent(&r).is_some_and(|c| c.on)
    }
    fn wear_out(&mut self, r: Resource<WornCall>, n: i32) {
        let Some((id, place)) = self.lent(&r).filter(|c| c.on).map(|c| (c.player.uuid.clone(), c.place)) else { return };
        if let Some(entity) = super::entities::find(&id)
            && let Some(player) = entity.as_player()
        {
            super::worn_code::ask_wear_out(player, place, n);
        }
    }
    fn world(&mut self, r: Resource<WornCall>) -> Resource<WorldCall> {
        let world = self.lent(&r).map(|c| WorldCall::event(&c.world, c.owner));
        self.lend(WorldCall(world.and_then(|w| w.0)))
    }
    fn drop(&mut self, _r: Resource<WornCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

/// A WebAssembly mod's hook number `n` of something worn, or its `on_worn_changed`.
pub(crate) fn call_worn(live: Option<&mut Live>, n: u32, ctx: &super::worn_code::WornContext<'_>) -> Result<(), String> {
    let ((), _call): ((), WornCall) = call_hook(live, "call-worn", WornCall::new(ctx), |c| (n, c))?;
    Ok(())
}

/// A WebAssembly mod's `can_wear` number `n`.
pub(crate) fn call_can_wear(live: Option<&mut Live>, n: u32, ctx: &super::worn_code::WornContext<'_>) -> Result<bool, String> {
    let ((may,), _call): ((bool,), WornCall) = call_hook(live, "call-can-wear", WornCall::new(ctx), |c| (n, c))?;
    Ok(may)
}

/// What a mob's `on_tick` in a package is lent (0.1.19).
pub struct MobCall {
    me: weld::api::hooks::EntityInfo,
    world: Arc<crate::world::World>,
    owner: &'static str,
}

/// What a mob's `on_use` in a package is lent (0.1.19).
pub struct MobUseCall {
    mob: MobCall,
    player: weld::api::hooks::EntityInfo,
    held: Held,
    taken: i32,
}

impl MobCall {
    fn new(me: super::events_ii::EntityView<'_>, (world, owner): (&Arc<crate::world::World>, &'static str)) -> Self {
        Self { me: entity_info(me), world: Arc::clone(world), owner }
    }
}

impl weld::api::hooks::HostMobContext for State {
    fn me(&mut self, r: Resource<MobCall>) -> weld::api::hooks::EntityInfo {
        self.lent(&r).map(|c| c.me.clone()).unwrap_or_else(no_entity)
    }
    fn world(&mut self, r: Resource<MobCall>) -> Resource<WorldCall> {
        let world = self.lent(&r).map(|c| WorldCall::event(&c.world, c.owner));
        self.lend(WorldCall(world.and_then(|w| w.0)))
    }
    fn drop(&mut self, _r: Resource<MobCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

impl weld::api::hooks::HostMobUseContext for State {
    fn me(&mut self, r: Resource<MobUseCall>) -> weld::api::hooks::EntityInfo {
        self.lent(&r).map(|c| c.mob.me.clone()).unwrap_or_else(no_entity)
    }
    fn player(&mut self, r: Resource<MobUseCall>) -> weld::api::hooks::EntityInfo {
        self.lent(&r).map(|c| c.player.clone()).unwrap_or_else(no_entity)
    }
    fn held(&mut self, r: Resource<MobUseCall>) -> Resource<Held> {
        let held = self.lent(&r).map(|c| c.held.clone());
        self.lend(held.unwrap_or_else(|| Held::new(steel_registry::item_stack::ItemStack::empty())))
    }
    fn take_held(&mut self, r: Resource<MobUseCall>, n: i32) -> i32 {
        let Ok(call) = self.table.get_mut(&r) else { return 0 };
        let n = n.clamp(0, call.held.count() - call.taken);
        call.taken += n;
        n
    }
    fn world(&mut self, r: Resource<MobUseCall>) -> Resource<WorldCall> {
        let world = self.lent(&r).map(|c| WorldCall::event(&c.mob.world, c.mob.owner));
        self.lend(WorldCall(world.and_then(|w| w.0)))
    }
    fn drop(&mut self, _r: Resource<MobUseCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

/// A WebAssembly mod's mob's `on_tick` number `n`.
pub(crate) fn call_mob_tick(live: Option<&mut Live>, n: u32, ctx: &super::mobs::MobContext<'_>) -> Result<(), String> {
    let ((), _call): ((), MobCall) = call_hook(live, "call-mob-tick", MobCall::new(ctx.me(), ctx.parts()), |c| (n, c))?;
    Ok(())
}

/// A WebAssembly mod's mob's `on_use` number `n`: whether it did something.
pub(crate) fn call_mob_use(live: Option<&mut Live>, n: u32, ctx: &super::mobs::MobUseContext<'_>) -> Result<bool, String> {
    let call = MobUseCall { mob: MobCall::new(ctx.me(), ctx.parts()), player: entity_info(ctx.player()), held: ctx.held().clone(), taken: 0 };
    let ((did,), call): ((bool,), MobUseCall) = call_hook(live, "call-mob-use", call, |c| (n, c))?;
    ctx.take_held(call.taken);
    Ok(did)
}

/// What a WebAssembly server event handler is lent.
pub struct ServerCall {
    server: Arc<crate::server::Server>,
    owner: &'static str,
    tick: u64,
    tells: Vec<(String, String)>,
}

impl weld::api::hooks::HostDamageEvent for State {
    fn entity(&mut self, r: Resource<DamageCall>) -> weld::api::hooks::EntityInfo {
        self.lent(&r).map(|c| c.entity.clone()).unwrap_or_else(no_entity)
    }
    fn damage_type(&mut self, r: Resource<DamageCall>) -> String {
        self.lent(&r).map(|c| c.damage_type.clone()).unwrap_or_default()
    }
    fn amount(&mut self, r: Resource<DamageCall>) -> f32 {
        self.lent(&r).map_or(0.0, |c| c.amount)
    }
    fn set_amount(&mut self, r: Resource<DamageCall>, amount: f32) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.amount = if amount.is_nan() { 0.0 } else { amount.max(0.0) };
        }
    }
    fn attacker(&mut self, r: Resource<DamageCall>) -> Option<weld::api::hooks::EntityInfo> {
        self.lent(&r).and_then(|c| c.attacker.clone())
    }
    fn direct(&mut self, r: Resource<DamageCall>) -> Option<weld::api::hooks::EntityInfo> {
        self.lent(&r).and_then(|c| c.direct.clone())
    }
    fn tell(&mut self, r: Resource<DamageCall>, player_id: String, message: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.tells.push((player_id, message));
        }
    }
    fn drop(&mut self, _r: Resource<DamageCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

impl weld::api::hooks::HostHurtEvent for State {
    fn entity(&mut self, r: Resource<HurtCall>) -> weld::api::hooks::EntityInfo {
        self.lent(&r).map(|c| c.entity.clone()).unwrap_or_else(no_entity)
    }
    fn damage_type(&mut self, r: Resource<HurtCall>) -> String {
        self.lent(&r).map(|c| c.damage_type.clone()).unwrap_or_default()
    }
    fn amount(&mut self, r: Resource<HurtCall>) -> f32 {
        self.lent(&r).map_or(0.0, |c| c.amount)
    }
    fn attacker(&mut self, r: Resource<HurtCall>) -> Option<weld::api::hooks::EntityInfo> {
        self.lent(&r).and_then(|c| c.attacker.clone())
    }
    fn direct(&mut self, r: Resource<HurtCall>) -> Option<weld::api::hooks::EntityInfo> {
        self.lent(&r).and_then(|c| c.direct.clone())
    }
    fn tell(&mut self, r: Resource<HurtCall>, player_id: String, message: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.tells.push((player_id, message));
        }
    }
    fn world(&mut self, r: Resource<HurtCall>) -> Resource<WorldCall> {
        let world = self.lent(&r).map(|c| WorldCall::event(&c.world, c.owner));
        self.lend(WorldCall(world.and_then(|w| w.0)))
    }
    fn drop(&mut self, _r: Resource<HurtCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

impl weld::api::hooks::HostServerEvent for State {
    fn tick(&mut self, r: Resource<ServerCall>) -> u64 {
        self.lent(&r).map_or(0, |c| c.tick)
    }
    fn world(&mut self, r: Resource<ServerCall>, dimension: String) -> Option<Resource<WorldCall>> {
        let world = self.lent(&r).and_then(|c| super::dimensions::find(&c.server, &dimension, None).map(|w| WorldCall::event(&w, c.owner)))?;
        Some(self.lend(world))
    }
    fn players(&mut self, r: Resource<ServerCall>) -> Vec<weld::api::hooks::OnlinePlayer> {
        let Some(c) = self.lent(&r) else { return Vec::new() };
        let ev = super::events_ii::ServerEvent { server: &c.server, owner: c.owner, tick: c.tick };
        ev.players()
            .into_iter()
            .map(|p| weld::api::hooks::OnlinePlayer { name: p.name, id: p.id, dimension: p.dimension, pos: hook_wire::pos(p.pos) })
            .collect()
    }
    fn tell(&mut self, r: Resource<ServerCall>, player_id: String, message: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.tells.push((player_id, message));
        }
    }
    fn drop(&mut self, _r: Resource<ServerCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

fn no_entity() -> weld::api::hooks::EntityInfo {
    weld::api::hooks::EntityInfo { kind: String::new(), uuid: String::new(), pos: hook_wire::pos(super::hooks::Pos { x: 0, y: 0, z: 0 }), health: None, player_name: None, main_hand: String::new(), off_hand: String::new() }
}

/// A WebAssembly mod's use handler number `n` (item, block or entity use: one list in the mod). Messages and
/// HUD changes are sent now; gifts and breaks go back to the event, applied unless a mod cancels.
pub(crate) fn call_use(live: Option<&mut Live>, n: u32, ev: &super::events_ii::UseEvent<'_>) -> Result<super::events_ii::UseVerdict, String> {
    let mut call = EventCall::new(ev.world, ev.owner, ev.player, ev.pos());
    call.tool = ev.held.clone();
    if let Some((_, _, state)) = ev.block {
        call.state = BlockView { state };
    }
    let block = ev.block.map(|(pos, face, _)| (pos, face));
    let entity = ev.entity().map(entity_info);
    let ((verdict,), UseEventCall(call, ..)): ((weld::api::hooks::UseVerdict,), UseEventCall) =
        call_hook(live, "call-use", UseEventCall(call, ev.hand, block, entity), |c| (n, c))?;
    deliver(ev.player, ev.owner, call, &ev.asked);
    Ok(match verdict {
        weld::api::hooks::UseVerdict::Pass => super::events_ii::UseVerdict::Pass,
        weld::api::hooks::UseVerdict::Cancel => super::events_ii::UseVerdict::Cancel,
        weld::api::hooks::UseVerdict::Handled => super::events_ii::UseVerdict::Handled,
    })
}

/// A WebAssembly mod's `on_chat` handler number `n`.
pub(crate) fn call_chat(live: Option<&mut Live>, n: u32, ev: &super::events_ii::ChatEvent<'_>) -> Result<super::events::Verdict, String> {
    let call = EventCall::new(&ev.player.get_world(), "", ev.player, ev.pos());
    let ((verdict,), ChatCall(call, _)): ((weld::api::hooks::Verdict,), ChatCall) =
        call_hook(live, "call-chat", ChatCall(call, ev.message.to_owned()), |c| (n, c))?;
    // A chat event gives nothing and breaks nothing.
    deliver(ev.player, "", call, &super::events::Asked::default());
    Ok(match verdict {
        weld::api::hooks::Verdict::Allow => super::events::Verdict::Allow,
        weld::api::hooks::Verdict::Cancel => super::events::Verdict::Cancel,
    })
}

/// A WebAssembly mod's `on_player_tick` (or, `respawn`, `on_player_respawned`) handler number `n`.
pub(crate) fn call_player_event(live: Option<&mut Live>, n: u32, ev: &super::events_ii::PlayerEvent<'_>, respawn: bool) -> Result<(), String> {
    let mut call = EventCall::new(ev.world, ev.owner, ev.player, ev.pos());
    call.after_death = ev.after_death();
    let export = if respawn { "call-player-respawned" } else { "call-player-tick" };
    let ((), PlayerCall(call)): ((), PlayerCall) = call_hook(live, export, PlayerCall(call), |c| (n, c))?;
    deliver(ev.player, ev.owner, call, &ev.asked);
    Ok(())
}

/// A WebAssembly mod's `on_dimension_changed` handler number `n`.
pub(crate) fn call_dimension_changed(live: Option<&mut Live>, n: u32, ev: &super::dimensions::went::DimensionEvent<'_>) -> Result<(), String> {
    let call = EventCall::new(ev.on.world, ev.on.owner, ev.on.player, ev.on.pos());
    let names = (ev.from().to_owned(), ev.to().to_owned());
    let ((), PlayerCall(call)): ((), PlayerCall) = call_hook(live, "call-dimension-changed", PlayerCall(call), |c| (n, c, names.0, names.1))?;
    deliver(ev.on.player, ev.on.owner, call, &ev.on.asked);
    Ok(())
}

/// A WebAssembly mod's `on_advancement` handler number `n`.
pub(crate) fn call_advancement(live: Option<&mut Live>, n: u32, ev: &super::advancements::AdvancementEvent<'_>) -> Result<(), String> {
    let call = EventCall::new(ev.world, ev.owner, ev.player, ev.pos());
    let ((), PlayerCall(call)): ((), PlayerCall) = call_hook(live, "call-advancement", PlayerCall(call), |c| (n, c, ev.name().to_owned()))?;
    deliver(ev.player, ev.owner, call, &ev.asked);
    Ok(())
}

/// A WebAssembly mod's `on_entity_damage` handler number `n`: its verdict, and the amount it set.
pub(crate) fn call_entity_damage(live: Option<&mut Live>, n: u32, ev: &super::events_ii::DamageEvent<'_>) -> Result<super::events::Verdict, String> {
    let call = DamageCall {
        entity: entity_info(ev.entity()),
        damage_type: ev.damage_type(),
        amount: ev.amount(),
        attacker: ev.attacker().map(entity_info),
        direct: ev.direct().map(entity_info),
        tells: Vec::new(),
    };
    let ((verdict,), call): ((weld::api::hooks::Verdict,), DamageCall) = call_hook(live, "call-entity-damage", call, |c| (n, c))?;
    ev.set_amount(call.amount);
    for (id, m) in &call.tells {
        ev.tell(id, m);
    }
    Ok(match verdict {
        weld::api::hooks::Verdict::Allow => super::events::Verdict::Allow,
        weld::api::hooks::Verdict::Cancel => super::events::Verdict::Cancel,
    })
}

/// A WebAssembly mod's `on_entity_damaged` (or, `death`, `on_entity_death`) handler number `n`.
pub(crate) fn call_entity_hurt(live: Option<&mut Live>, n: u32, ev: &super::events_ii::HurtEvent<'_>, death: bool) -> Result<(), String> {
    let call = HurtCall {
        entity: entity_info(ev.entity()),
        damage_type: ev.damage_type(),
        amount: ev.amount(),
        attacker: ev.attacker().map(entity_info),
        direct: ev.direct().map(entity_info),
        tells: Vec::new(),
        world: Arc::clone(&ev.world),
        owner: ev.owner,
    };
    let export = if death { "call-entity-death" } else { "call-entity-damaged" };
    let ((), call): ((), HurtCall) = call_hook(live, export, call, |c| (n, c))?;
    for (id, m) in &call.tells {
        ev.tell(id, m);
    }
    Ok(())
}

/// What a WebAssembly command executor is lent (api.md 9d): a copy of the source and the arguments, resolved
/// before the call; replies are sent after it.
pub struct CommandCall {
    owner: &'static str,
    player: Option<(String, String)>,
    source: crate::command::execution::CommandSource,
    world: Arc<crate::world::World>,
    server: Arc<crate::server::Server>,
    pos: super::hooks::Pos,
    args: super::commands::CommandArgs,
    replies: Vec<super::commands::Reply>,
}

/// A WebAssembly mod's command executor number `n`: its result, or its red reply (`Ok(Err)`); a trap is `Err`.
pub(crate) fn call_command(live: Option<&mut Live>, n: u32, ev: &super::commands::CommandEvent<'_>) -> Result<Result<i32, super::commands::CommandError>, String> {
    let call = CommandCall {
        owner: ev.owner,
        player: ev.player_id().zip(ev.player_name()),
        source: ev.source.clone(),
        world: Arc::clone(ev.source.world()),
        server: Arc::clone(ev.source.server()),
        pos: ev.source_pos(),
        args: ev.args.clone(),
        replies: Vec::new(),
    };
    let ((result,), call): ((Result<i32, String>,), CommandCall) = call_hook(live, "call-command", call, |c| (n, c))?;
    ev.add_replies(call.replies);
    Ok(result.map_err(super::commands::CommandError))
}

/// A WebAssembly mod's suggestion hook number `n`.
pub(crate) fn call_suggest(live: Option<&mut Live>, n: u32, ctx: &super::commands::SuggestContext) -> Result<Vec<String>, String> {
    let ((list,), _): ((Vec<String>,), super::commands::SuggestContext) = call_hook(live, "call-suggest", ctx.clone(), |c| (n, c))?;
    Ok(list)
}

/// A getter's answer as WIT has it.
fn got<T>(r: Result<Option<T>, super::commands::CommandError>) -> Result<Option<T>, String> {
    r.map_err(|e| e.0)
}

const GONE: &str = "the command's context is gone";

impl weld::api::hooks::HostCommandEvent for State {
    fn allowed(&mut self, r: Resource<CommandCall>, name: String) -> Option<bool> {
        let owner = self.owner;
        self.lent(&r).map_or(Some(false), |c| super::permissions::wasm_source(owner, &c.source, &name))
    }
    fn player_id(&mut self, r: Resource<CommandCall>) -> Option<String> {
        self.lent(&r).and_then(|c| c.player.as_ref().map(|p| p.0.clone()))
    }
    fn player_name(&mut self, r: Resource<CommandCall>) -> Option<String> {
        self.lent(&r).and_then(|c| c.player.as_ref().map(|p| p.1.clone()))
    }
    fn source_world(&mut self, r: Resource<CommandCall>) -> Resource<WorldCall> {
        let world = self.lent(&r).map(|c| WorldCall::event(&c.world, c.owner));
        self.lend(world.unwrap_or(WorldCall(None)))
    }
    fn dimension(&mut self, r: Resource<CommandCall>) -> String {
        self.lent(&r).map(|c| super::dimensions::name_of(&c.world)).unwrap_or_default()
    }
    fn source_pos(&mut self, r: Resource<CommandCall>) -> weld::api::hooks::Pos {
        hook_wire::pos(self.lent(&r).map_or(super::hooks::Pos { x: 0, y: 0, z: 0 }, |c| c.pos))
    }
    fn world(&mut self, r: Resource<CommandCall>, dimension: String) -> Option<Resource<WorldCall>> {
        let world =
            self.lent(&r).and_then(|c| super::dimensions::find(&c.server, &dimension, Some(c.world.domain())).map(|w| WorldCall::event(&w, c.owner)))?;
        Some(self.lend(world))
    }
    fn online_players(&mut self, r: Resource<CommandCall>) -> Vec<weld::api::hooks::OnlinePlayer> {
        let Some(c) = self.lent(&r) else { return Vec::new() };
        c.server.get_players().iter().map(|p| online_wire(super::commands::online(p))).collect()
    }
    fn tell(&mut self, r: Resource<CommandCall>, player_id: String, message: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.replies.push(super::commands::Reply::Tell(player_id, message));
        }
    }
    fn reply(&mut self, r: Resource<CommandCall>, text: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.replies.push(super::commands::Reply::Sender(text, false));
        }
    }
    fn reply_admins(&mut self, r: Resource<CommandCall>, text: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.replies.push(super::commands::Reply::Sender(text, true));
        }
    }
    fn has(&mut self, r: Resource<CommandCall>, name: String) -> bool {
        self.lent(&r).is_some_and(|c| c.args.has(&name))
    }
    fn get_bool(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<bool>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_bool(&name)))
    }
    fn get_int(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<i32>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_int(&name)))
    }
    fn get_long(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<i64>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_long(&name)))
    }
    fn get_float(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<f32>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_float(&name)))
    }
    fn get_double(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<f64>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_double(&name)))
    }
    fn get_string(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<String>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_string(&name)))
    }
    fn get_range(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<(Option<i32>, Option<i32>)>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_range(&name)))
    }
    fn get_pos(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<weld::api::hooks::Pos>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_pos(&name)).map(|p| p.map(hook_wire::pos)))
    }
    fn get_vec3(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<(f64, f64, f64)>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_vec3(&name)))
    }
    fn get_vec2(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<(f64, f64)>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_vec2(&name)))
    }
    fn get_rotation(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<(f32, f32)>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_rotation(&name)))
    }
    fn get_players(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<Vec<weld::api::hooks::OnlinePlayer>>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_players(&name)).map(|v| v.map(|v| v.into_iter().map(online_wire).collect())))
    }
    fn get_entities(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<Vec<weld::api::hooks::EntityInfo>>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_entities(&name)).map(|v| v.map(|v| v.into_iter().map(entity_info).collect())))
    }
    fn get_profiles(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<Vec<weld::api::hooks::Profile>>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| {
            got(c.args.opt_profiles(&name)).map(|v| v.map(|v| v.into_iter().map(|p| weld::api::hooks::Profile { name: p.name, id: p.id }).collect()))
        })
    }
    fn get_names(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<Vec<String>>, String> {
        self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_names(&name)))
    }
    fn get_block_state(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<Resource<BlockView>>, String> {
        let v = self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_block_state(&name)))?;
        Ok(v.map(|s| self.lend(s)))
    }
    fn get_block_test(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<Resource<super::commands::BlockTest>>, String> {
        let v = self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_block_test(&name)))?;
        Ok(v.map(|t| self.lend(t)))
    }
    fn get_item(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<Resource<Held>>, String> {
        let v = self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_item(&name)))?;
        Ok(v.map(|h| self.lend(h)))
    }
    fn get_item_test(&mut self, r: Resource<CommandCall>, name: String) -> Result<Option<Resource<super::commands::ItemTest>>, String> {
        let v = self.lent(&r).map_or(Err(GONE.to_owned()), |c| got(c.args.opt_item_test(&name)))?;
        Ok(v.map(|t| self.lend(t)))
    }
    fn drop(&mut self, _r: Resource<CommandCall>) -> wasmtime::Result<()> {
        Ok(())
    }
}

fn online_wire(p: super::events_ii::OnlinePlayer) -> weld::api::hooks::OnlinePlayer {
    weld::api::hooks::OnlinePlayer { name: p.name, id: p.id, dimension: p.dimension, pos: hook_wire::pos(p.pos) }
}

impl weld::api::hooks::HostSuggestContext for State {
    fn player_id(&mut self, r: Resource<super::commands::SuggestContext>) -> String {
        self.lent(&r).map(super::commands::SuggestContext::player_id).unwrap_or_default()
    }
    fn player_name(&mut self, r: Resource<super::commands::SuggestContext>) -> String {
        self.lent(&r).map(super::commands::SuggestContext::player_name).unwrap_or_default()
    }
    fn input(&mut self, r: Resource<super::commands::SuggestContext>) -> String {
        self.lent(&r).map(super::commands::SuggestContext::input).unwrap_or_default()
    }
    fn typed(&mut self, r: Resource<super::commands::SuggestContext>) -> String {
        self.lent(&r).map(super::commands::SuggestContext::typed).unwrap_or_default()
    }
    fn drop(&mut self, _r: Resource<super::commands::SuggestContext>) -> wasmtime::Result<()> {
        Ok(())
    }
}

impl weld::api::hooks::HostBlockTest for State {
    fn matches(&mut self, r: Resource<super::commands::BlockTest>, w: Resource<WorldCall>, pos: weld::api::hooks::Pos) -> bool {
        let Some(test) = self.lent(&r).cloned() else { return false };
        self.lent(&w).and_then(WorldCall::view).is_some_and(|world| test.matches(&world, hook_wire::from_pos(pos)))
    }
    fn matches_state(&mut self, r: Resource<super::commands::BlockTest>, state: Resource<BlockView>) -> bool {
        let Some(test) = self.lent(&r).cloned() else { return false };
        self.lent(&state).is_some_and(|s| test.matches_state(*s))
    }
    fn drop(&mut self, r: Resource<super::commands::BlockTest>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

impl weld::api::hooks::HostItemTest for State {
    fn matches(&mut self, r: Resource<super::commands::ItemTest>, item: Resource<Held>) -> bool {
        let Some(test) = self.lent(&r).cloned() else { return false };
        self.lent(&item).is_some_and(|h| test.matches(h))
    }
    fn drop(&mut self, r: Resource<super::commands::ItemTest>) -> wasmtime::Result<()> {
        self.table.delete(r)?;
        Ok(())
    }
}

/// A WebAssembly mod's server event handler number `n`: `which` is 0 tick, 1 started, 2 stopping.
pub(crate) fn call_server_event(live: Option<&mut Live>, n: u32, ev: &super::events_ii::ServerEvent<'_>, which: u8) -> Result<(), String> {
    let call = ServerCall { server: Arc::clone(ev.server), owner: ev.owner, tick: ev.tick, tells: Vec::new() };
    let export = match which {
        0 => "call-server-tick",
        1 => "call-server-started",
        2 => "call-server-stopping",
        _ => "call-setting-changed",
    };
    let ((), call): ((), ServerCall) = call_hook(live, export, call, |c| (n, c))?;
    for (id, m) in &call.tells {
        ev.tell(id, m);
    }
    Ok(())
}

/// A WebAssembly mod's `on_player_left` handler number `n`. Nothing is delivered: the player is leaving.
pub(crate) fn call_player_left(live: Option<&mut Live>, n: u32, ev: &super::events::LeftEvent<'_>) -> Result<(), String> {
    let call = EventCall::new(ev.world, ev.owner, ev.player, ev.pos());
    let ((), _): ((), LeftCall) = call_hook(live, "call-player-left", LeftCall(call), |c| (n, c))?;
    Ok(())
}

/// What a WebAssembly `on_loot` handler is lent: a copy of the roll's items (written back after the call), and
/// a random source seeded from the roll's (a resource can't hold the roll's own).
pub struct LootCall {
    table: String,
    owner: &'static str,
    items: Vec<steel_registry::item_stack::ItemStack>,
    rng: steel_utils::random::RandomSource,
    fortune: i32,
}

impl weld::api::hooks::HostLootEvent for State {
    fn table(&mut self, r: Resource<LootCall>) -> String {
        self.lent(&r).map(|c| c.table.clone()).unwrap_or_default()
    }
    fn items(&mut self, r: Resource<LootCall>) -> Vec<(String, i32)> {
        self.lent(&r)
            .map(|c| c.items.iter().filter(|s| !s.is_empty()).map(|s| (s.item.key.to_string(), s.count())).collect())
            .unwrap_or_default()
    }
    fn add(&mut self, r: Resource<LootCall>, item: String, count: i32) {
        if let Ok(c) = self.table.get_mut(&r) {
            let owner = c.owner;
            c.items.extend(super::hooks::stacks(owner, vec![(item, count)]));
        }
    }
    fn remove(&mut self, r: Resource<LootCall>, item: String) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.items.retain(|s| s.is_empty() || s.item.key.to_string() != item);
        }
    }
    fn set_count(&mut self, r: Resource<LootCall>, item: String, count: i32) {
        if let Ok(c) = self.table.get_mut(&r) {
            for s in c.items.iter_mut().filter(|s| s.item.key.to_string() == item) {
                s.set_count(count.max(0));
            }
            c.items.retain(|s| s.count() > 0 || s.is_empty());
        }
    }
    fn clear(&mut self, r: Resource<LootCall>) {
        if let Ok(c) = self.table.get_mut(&r) {
            c.items.clear();
        }
    }
    fn chance(&mut self, r: Resource<LootCall>, p: f32) -> bool {
        use steel_utils::random::Random as _;
        self.table.get_mut(&r).is_ok_and(|c| c.rng.next_f32() < p)
    }
    fn between(&mut self, r: Resource<LootCall>, min: i32, max: i32) -> i32 {
        use steel_utils::random::Random as _;
        match self.table.get_mut(&r) {
            Ok(c) if max > min => c.rng.next_i32_between(min, max),
            _ => min,
        }
    }
    fn fortune(&mut self, r: Resource<LootCall>) -> i32 {
        self.lent(&r).map_or(0, |c| c.fortune)
    }
    fn drop(&mut self, _r: Resource<LootCall>) -> wasmtime::Result<()> {
        // Lent for the call; Weld deletes it after (`call_hook`).
        Ok(())
    }
}

/// A WebAssembly mod's `on_loot` handler number `n`: the items come back changed.
pub(crate) fn call_loot(live: Option<&mut Live>, n: u32, ev: &mut super::loot_event::LootEvent<'_, '_>) -> Result<(), String> {
    let call = LootCall {
        table: ev.table(),
        owner: ev.owner(),
        items: ev.stacks().clone(),
        rng: steel_utils::random::RandomSource::Legacy(steel_utils::random::legacy_random::LegacyRandom::from_seed(ev.seed())),
        fortune: ev.fortune(),
    };
    let ((), call): ((), LootCall) = call_hook(live, "call-loot", call, |c| (n, c))?;
    *ev.stacks() = call.items;
    Ok(())
}

/// Replays a package's registration into the `Registrar`, as if a woven mod had made the same calls.
/// A package's block, item and screen handles, by number: kept from `register` to the late pass, where its `each`
/// handlers go on numbering.
#[derive(Default)]
pub(crate) struct Handles {
    blocks: Vec<ModBlock>,
    items: Vec<ModItem>,
    menus: Vec<super::menus::ModMenu>,
}

fn replay(reg: &mut Registrar<'_>, ops: Vec<Op>) {
    let Handles { mut blocks, mut items, mut menus } = reg.package_handles.remove(reg.owner).unwrap_or_default();
    let block = |reg: &mut Registrar<'_>, blocks: &[ModBlock], h: u32| -> ModBlock {
        blocks.get(h as usize).copied().unwrap_or_else(|| {
            reg.error(format_args!("used block handle {h}, which it never registered"));
            ModBlock(None)
        })
    };
    let item = |reg: &mut Registrar<'_>, items: &[ModItem], h: u32| -> ModItem {
        items.get(h as usize).copied().unwrap_or_else(|| {
            reg.error(format_args!("used item handle {h}, which it never registered"));
            ModItem(None)
        })
    };
    for op in ops {
        match op {
            Op::Block(spec) => {
                let mut b = reg.block(&spec.name);
                if let Some(k) = &spec.copy_of {
                    b = b.copy_of(k);
                }
                if let Some(k) = &spec.looks_like {
                    b = b.looks_like(k);
                }
                if let Some(d) = &spec.display {
                    b = b.name(d);
                }
                for s in spec.settings {
                    b = match s {
                        Setting::Strength(v) => b.strength(v),
                        Setting::Hardness(v) => b.hardness(v),
                        Setting::BlastResistance(v) => b.blast_resistance(v),
                        Setting::Friction(v) => b.friction(v),
                        // The 0.1 interface's flag, until it gets `mined-with` (6d).
                        Setting::RequiresTool(v) => b.configure(move |c| c.requires_correct_tool_for_drops = v),
                    };
                }
                for rule in spec.light {
                    b = match rule {
                        LightRule::Every(level) => b.light(level),
                        LightRule::When(p, v, level) => b.light_when(&p, &v, level),
                    };
                }
                if let Some((tool, tier)) = spec.mined {
                    b = b.mined_with(tool, tier);
                }
                if let Some(sounds) = spec.sounds {
                    b = b.sounds(sounds);
                }
                if spec.vanilla {
                    b = b.vanilla_behavior();
                }
                b.own = spec.own;
                if let Some(to) = &spec.strips_to {
                    b = b.strips_to(to);
                }
                for tree in &spec.grows {
                    b = b.grows_tree(tree);
                }
                b = b.wasm_hooks(spec.hooks);
                for call in spec.keeps {
                    b = match call {
                        // A screen that failed to register has reported that itself.
                        KeepsCall::Menu(n) => b.keeps(menus.get(n as usize).copied().unwrap_or(super::menus::ModMenu(None))),
                        KeepsCall::Slot(name) => b.slot(&name),
                        KeepsCall::Accepts(item) => b.accepts(&item),
                        KeepsCall::AcceptsTag(tag) => b.accepts_tag(&tag),
                        KeepsCall::TakeOnly => b.take_only(),
                        KeepsCall::Slots(name, count) => b.slots(&name, count),
                        KeepsCall::Holds => b.keeps_items_when_broken(),
                        KeepsCall::InHand => b.opens_in_hand(),
                        KeepsCall::Shows(slot, x, y, z) => b.shows(&slot, x, y, z),
                        KeepsCall::ShownSize(blocks) => b.size(blocks),
                        KeepsCall::ShownFlat => b.flat(),
                        KeepsCall::ShownSpins => b.spins(),
                        KeepsCall::Number(name, max) => b.number(&name, max),
                    };
                }
                b = match spec.drops {
                    Some(DeclaredDrops::Like(k)) => b.drops(super::loot::Loot::like(&k)),
                    Some(DeclaredDrops::Nothing) => b.drops(super::loot::Loot::nothing()),
                    Some(DeclaredDrops::Loot(loot)) => b.drops(loot),
                    None => b,
                };
                blocks.push(b.register());
            }
            Op::Item(spec) => {
                let mut b = reg.item(&spec.name);
                if let Some(k) = &spec.copy_of {
                    b = b.copy_of(k);
                }
                if let Some(k) = &spec.looks_like {
                    b = b.looks_like(k);
                }
                if let Some(d) = &spec.display {
                    b = b.name(d);
                }
                if let Some(m) = &spec.model {
                    b = b.model(m);
                }
                b = b.settings(spec.settings);
                if let Some(h) = spec.places {
                    b = b.places(blocks.get(h as usize).copied().unwrap_or(ModBlock(None)));
                }
                if let Some((how, on_hit)) = spec.throws {
                    b = b.throws(|_| super::thrown::ThrowBuilder::package(how, on_hit));
                }
                if let Some(h) = spec.keeps {
                    b = b.keeps(menus.get(h as usize).copied().unwrap_or(super::menus::ModMenu(None)));
                }
                for (slot, worn, hooks) in spec.worn {
                    b = b.extra_slot(&slot, |_| super::worn_code::WornBuilder::package(worn, hooks));
                }
                items.push(b.register());
            }
            Op::BlockItem(h) => {
                let b = block(reg, &blocks, h);
                items.push(reg.block_item(b));
            }
            Op::BlockTag(tag, h) => {
                let b = block(reg, &blocks, h);
                reg.block_tag(&tag, b);
            }
            Op::ItemTag(tag, h) => {
                let i = item(reg, &items, h);
                reg.item_tag(&tag, i);
            }
            Op::MigrateProperty(h, property, default) => {
                let b = block(reg, &blocks, h);
                reg.migrate_property(b, &property, &default);
            }
            Op::MigrateState(h, state, old, new) => {
                let b = block(reg, &blocks, h);
                reg.migrate_state(b, &state, &old, &new);
            }
            Op::MigrateRename(old, h) => {
                let b = block(reg, &blocks, h);
                reg.migrate_rename(&old, b);
            }
            Op::MigrateItem(old, h) => {
                let i = item(reg, &items, h);
                reg.migrate_rename(&old, i);
            }
            Op::MigrateEntry(kind, old, name) if kind == "dimension" => reg.rename_dimension(&old, &name),
            Op::MigrateEntry(kind, old, name) => match steel_registry::weld_names::Of::by_word(&kind) {
                Some(of) => reg.rename_entry(of, &old, &name),
                None => reg.error(format_args!("migrate_rename: this server can't rename a \"{kind}\"")),
            },
            Op::TabIcon(item) => {
                reg.creative_tab().icon(&item);
            }
            Op::TabName(name) => {
                reg.creative_tab().name(&name);
            }
            Op::Event(kind, n) => {
                use super::hooks::{Hook, ModRef};
                let owner = ModRef::of(reg.owner);
                let e = &mut reg.events;
                match kind {
                    EventKind::BlockBreak => e.block_break.push((owner, Hook::Wasm(n))),
                    EventKind::BlockBroken => e.block_broken.push((owner, Hook::Wasm(n))),
                    EventKind::BlockPlaced => e.block_placed.push((owner, Hook::Wasm(n))),
                    EventKind::PlayerJoined => e.player_joined.push((owner, Hook::Wasm(n))),
                    EventKind::PlayerLeft => e.player_left.push((owner, Hook::Wasm(n))),
                    EventKind::Loot => e.loot.push((owner, Hook::Wasm(n))),
                    EventKind::EntityDamage => e.entity_damage.push((owner, Hook::Wasm(n))),
                    EventKind::EntityDamaged => e.entity_damaged.push((owner, Hook::Wasm(n))),
                    EventKind::EntityDeath => e.entity_death.push((owner, Hook::Wasm(n))),
                    EventKind::ServerTick => e.server_tick.push((owner, Hook::Wasm(n))),
                    EventKind::ServerStarted => e.server_started.push((owner, Hook::Wasm(n))),
                    EventKind::ServerStopping => e.server_stopping.push((owner, Hook::Wasm(n))),
                    EventKind::ItemUse => e.item_use.push((owner, Hook::Wasm(n))),
                    EventKind::BlockUse => e.block_use.push((owner, Hook::Wasm(n))),
                    EventKind::EntityUse => e.entity_use.push((owner, Hook::Wasm(n))),
                    EventKind::Chat => e.chat.push((owner, Hook::Wasm(n))),
                    EventKind::PlayerTick => e.player_tick.push((owner, Hook::Wasm(n))),
                    EventKind::WornChanged => e.worn_changed.push((owner, Hook::Wasm(n))),
                    EventKind::PlayerRespawned => e.player_respawned.push((owner, Hook::Wasm(n))),
                    EventKind::DimensionChanged => e.dimension_changed.push((owner, Hook::Wasm(n))),
                    EventKind::Advancement => e.advancement.push((owner, Hook::Wasm(n))),
                }
            }
            Op::ChangeDrops(block, loot) => reg.change_drops(block, loot),
            Op::KeepIn(block, n) => reg.keep_in(&block, menus.get(n as usize).copied().unwrap_or(super::menus::ModMenu(None))),
            Op::ChangeLoot(table, loot) => reg.change_loot(&table, loot),
            Op::Menu(spec) => menus.push(replay_menu(reg, spec)),
            Op::Sound(name, subtitle, range) => {
                let mut b = reg.sound(&name);
                if let Some(text) = &subtitle {
                    b = b.subtitle(text);
                }
                if let Some(blocks) = range {
                    b = b.range(blocks);
                }
                let _ = b.register();
            }
            Op::Attribute(name, spec) => {
                let _ = reg.attribute(&name).spec(spec).register();
            }
            Op::ChangeAttribute(name, spec) => reg.change_attribute(&name).spec(spec).register(),
            Op::Set(spec) => {
                let set = super::block_set::register(reg, spec);
                blocks.extend(set.handles().iter().map(|(b, _)| *b));
                items.extend(set.handles().iter().map(|(_, i)| *i));
            }
            Op::Ore(name, spec) => reg.ore(&name).spec(spec).register(),
            Op::Biome(name, spec) => {
                let _ = reg.biome(&name).spec(spec).register();
            }
            Op::Dimension(name, spec) => {
                let _ = reg.dimension(&name).spec(spec).register();
            }
            Op::Building(name, spec) => reg.building(&name).spec(spec).register(),
            Op::AddToPool(pool, building, weight) => reg.add_to_pool(&pool, &building, weight),
            Op::AddToSet(set, structure, weight) => reg.add_to_set(&set, &structure, weight),
            Op::DontGenerateStructure(structure) => reg.dont_generate_structure(&structure),
            Op::Generate(feature, step, biomes) => reg.ask_generate(&feature, step, &biomes),
            Op::EnchantmentCode(name) => reg.needs_enchantment(&name),
            Op::RecipeKind(spec) => {
                super::recipe_kinds::add(reg, spec);
            }
            Op::ExtraSlot(name, count, display, icon) => {
                let mut b = reg.extra_slot(&name).count(count);
                if let Some(d) = &display {
                    b = b.name(d);
                }
                if let Some(i) = &icon {
                    b = b.icon(i);
                }
                b.register();
            }
            Op::Effect(name, spec, hooks) => {
                let _ = reg.effect(&name).package(spec, hooks).register();
            }
            Op::Potion(name, spec) => {
                let _ = reg.potion(&name).spec(spec).register();
            }
            Op::Mob(name, spec, drops, code) => {
                let _ = reg.mob(&name).package(spec, drops, code).register();
            }
            Op::Particle(name, look) => {
                let _ = reg.particle(&name).look(look).register();
            }
            Op::Hud(spec) => replay_hud(reg, spec),
            Op::Key(spec) => replay_key(reg, spec),
            Op::Command(spec) => replay_command(reg, spec),
            Op::ClientMessage(channel, n) => super::messages::register(reg, &channel, super::hooks::Hook::Wasm(n)),
            Op::Found(n) => {
                super::searches::register(reg, super::hooks::Hook::Wasm(n));
            }
            Op::Happening(kind, across, n) => {
                super::happenings::add(&mut reg.events, reg.owner, kind, across, super::hooks::Hook::Wasm(n));
            }
            Op::Carried(name) => {
                super::carried::register(reg, &name);
            }
            Op::Data(scope, key) => {
                reg.declare_data(&key, scope);
            }
            Op::Permission(name) => {
                reg.permission(&name);
            }
            Op::Each(tag, n) => {
                let owner = reg.owner;
                reg.note_order();
                reg.late.push(super::changes::Late { owner, tag, run: super::changes::LateRun::Wasm(n) });
            }
        }
    }
    let owner = reg.owner;
    reg.package_handles.insert(owner, Handles { blocks, items, menus });
}

/// Runs a package's `blocks-each` handler number `n` on one block, in the late pass (`changes.rs`), and
/// replays what it registered.
pub(crate) fn run_each(reg: &mut Registrar<'_>, n: u32, block: &super::changes::OtherBlock) {
    let owner = super::hooks::ModRef::of(reg.owner);
    let record = weld::api::registrar::OtherBlock { key: block.key(), tier: block.tier().map(wire::tier_out) };
    let ops = owner.enter("blocks().each", super::hooks::Limits::from_settings(), |live| {
        let live = live.ok_or("it has no instance")?;
        let func = live
            .instance
            .get_typed_func::<(u32, weld::api::registrar::OtherBlock), ()>(&mut live.store, "call-each")
            .map_err(|e| format!("it registered `blocks().each` but its code has no `call-each` ({e:#})"))?;
        let state = live.store.data();
        state.stdout.start_call();
        state.stderr.start_call();
        let called = func.call(&mut live.store, (n, record));
        let state = live.store.data_mut();
        state.stdout.end_call();
        state.stderr.end_call();
        called.map_err(|e| failure(&e, &state.stderr.recent()))?;
        if let Some(m) = state.misuse.first() {
            return Err(format!("used the interface wrongly: {m}"));
        }
        Ok((std::mem::take(&mut state.ops), std::mem::take(&mut state.settings_read)))
    });
    match ops {
        Some((ops, read)) => {
            for n in read {
                reg.settings.of(reg.owner).mark_at_start(n);
            }
            replay(reg, ops);
        }
        None => reg.error(format_args!("`blocks().each` failed on \"{}\" (the reason is logged above)", block.key())),
    }
}

/// Advances the engine's epoch every millisecond from the first package on, for the server's run, so
/// deadlines are counted in ms: `register`'s here, the hooks' later (they set their own before each call).
fn start_ticker() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        // One epoch per millisecond of real time: a sleep often takes longer than asked (on Windows, about a
        // fifth longer), so the epochs follow the clock instead of counting sleeps.
        let ticker = std::thread::Builder::new().name("weld-epoch".into()).spawn(|| {
            let start = std::time::Instant::now();
            let mut epochs: u128 = 0;
            loop {
                std::thread::sleep(Duration::from_millis(1));
                let now = start.elapsed().as_millis();
                while epochs < now {
                    engine().increment_epoch();
                    epochs += 1;
                }
            }
        });
        if let Err(e) = ticker {
            log::error!("[Weld API] couldn't start the WebAssembly clock ({e}): mods' time limits won't hold");
        }
    });
}

/// Loads one already-read package: runs its `register` and replays it into `reg` as mod `id`.
fn load_one(reg: &mut Registrar<'_>, package: Package, compiled: &mut super::compiled::Cache) {
    let owner: &'static str = Box::leak(package.manifest.id.clone().into_boxed_str());
    reg.owner = owner;
    reg.out.mods.push(owner);
    // A data-only package registers nothing: its files are read with the other mods' (`data`).
    let ran = match &package.wasm {
        Some(_) => run_register(&package, owner, reg.settings.of(owner), compiled).map(|(ops, api, live)| (Some((ops, live)), api)),
        None => Ok((None, package.manifest.weld_api.clone())),
    };
    match ran {
        Ok((code, api_version)) => {
            reg.out.packages.push(PackageInfo {
                id: owner,
                name: Box::leak(package.manifest.name.clone().unwrap_or_else(|| owner.to_owned()).into_boxed_str()),
                version: Box::leak(package.manifest.version.into_boxed_str()),
                api_version,
                assets: package.assets,
                client: package.client.map(|code| {
                    let source = package.manifest.client.and_then(|c| c.source).unwrap_or_default();
                    (source, code)
                }),
                data: package.data,
            });
            // After its files are known: an item may name one of its trim materials.
            if let Some((ops, live)) = code {
                replay(reg, ops);
                super::hooks::ModRef::of(owner).keep_instance(live);
            }
        }
        Err(e) => reg.error(format_args!("(package {}) {e}", package.file)),
    }
}

/// `WELD_PACKAGE_INSTEAD`, a test setting (`weld steel test` sets it): the path of a `mode = "api"` mod's
/// package, loaded instead of the woven code with its id, so the same tests run against both forms.
pub(crate) fn package_instead(reg: &mut Registrar<'_>) -> Option<Package> {
    let path = std::path::PathBuf::from(std::env::var_os("WELD_PACKAGE_INSTEAD")?);
    let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| read_package(&file, &bytes)) {
        Ok(p) => Some(p),
        Err(e) => {
            reg.errors.push(format!("WELD_PACKAGE_INSTEAD {}: {e}", path.display()));
            None
        }
    }
}

impl Package {
    pub(crate) fn id(&self) -> &str {
        &self.manifest.id
    }
}

/// Loads every package in `dir`, after the woven mods (`woven`: their ids). Errors go into `reg`.
pub(crate) fn load_dir(reg: &mut Registrar<'_>, dir: &Path, woven: &[&str], instead: Option<Package>) {
    let mut packages: Vec<Package> = instead.into_iter().collect();
    let Ok(entries) = std::fs::read_dir(dir) else {
        load_packages(reg, packages, woven);
        return;
    };
    let mut files: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "weld"))
        .collect();
    files.sort();
    for path in files {
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let read = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| read_package(&file, &bytes));
        match read {
            Ok(p) => packages.push(p),
            Err(e) => reg.errors.push(format!("package {file}: {e}")),
        }
    }
    load_packages(reg, packages, woven);
}

fn load_packages(reg: &mut Registrar<'_>, packages: Vec<Package>, woven: &[&str]) {
    let mut compiled = super::compiled::Cache::of_server();
    if packages.is_empty() {
        return compiled.clean();
    }
    let (ordered, errors) = load_order(packages, woven);
    reg.errors.extend(errors);
    start_ticker();
    for p in ordered {
        load_one(reg, p, &mut compiled);
    }
    compiled.clean();
}

/// A step of a chunk's making, from a package.
fn a_step(s: weld::api::registrar::Step) -> super::features::Step {
    use super::features::Step;
    use weld::api::registrar::Step as W;
    match s {
        W::RawGeneration => Step::RawGeneration,
        W::Lakes => Step::Lakes,
        W::LocalModifications => Step::LocalModifications,
        W::UndergroundStructures => Step::UndergroundStructures,
        W::SurfaceStructures => Step::SurfaceStructures,
        W::Strongholds => Step::Strongholds,
        W::UndergroundOres => Step::UndergroundOres,
        W::UndergroundDecoration => Step::UndergroundDecoration,
        W::FluidSprings => Step::FluidSprings,
        W::VegetalDecoration => Step::VegetalDecoration,
        W::TopLayerModification => Step::TopLayerModification,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use steel_registry::Registry;

    use super::*;
    use crate::mods::weld_api::loot::{Loot, Tier, Tool, correct_tool};

    /// A zip from `(name, bytes)` pairs.
    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write as _;
        let mut out = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut out);
        for (name, data) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        out.into_inner()
    }

    const TOML: &[u8] = b"id = \"t\"\nversion = \"1.0.0\"\nmode = \"api\"\nweld_api = \"0.1\"\n";

    fn read(files: &[(&str, &[u8])]) -> Result<Package, String> {
        read_package("t.weld", &zip_of(files))
    }

    #[test]
    fn a_package_is_read_and_its_layout_checked() {
        let p = read(&[("mod.toml", TOML), ("mod.wasm", b"\0asm"), ("assets/t/lang/en_us.json", b"{}"), ("data/t/x.json", b"{}")])
            .expect("a well-formed package");
        assert_eq!(p.manifest.id, "t");
        assert_eq!((p.assets.len(), p.data.len()), (1, 1), "assets and data kept");
        for (files, want) in [
            (vec![("mod.wasm", &b""[..])], "no mod.toml"),
            (vec![("mod.toml", TOML)], "no mod.wasm"),
            (vec![("mod.toml", TOML), ("mod.wasm", b""), ("assets/other/x.png", b"")], "doesn't belong"),
            (vec![("mod.toml", TOML), ("mod.wasm", b""), ("lib.dll", b"")], "doesn't belong"),
            (vec![("mod.toml", TOML), ("mod.wasm", b""), ("assets/t/../../x", b"")], "not a plain path"),
            (vec![("mod.toml", &b"id = \"T\"\nversion = \"1\"\nmode = \"api\"\nweld_api = \"0.1\"\n"[..]), ("mod.wasm", b"")], "must be a-z"),
            (vec![("mod.toml", &b"id = \"t\"\nversion = \"1\"\nmode = \"woven\"\nweld_api = \"0.1\"\n"[..]), ("mod.wasm", b"")], "mode = \"api\""),
            (vec![("mod.toml", &b"id = \"t\"\nversion = \"1\"\nmode = \"api\"\nweld_api = \"0.2\"\n"[..]), ("mod.wasm", b"")], "built for weld_api 0.2"),
            (vec![("mod.toml", &b"id = \"t\"\nversion = \"1\"\nmode = \"api\"\nweld_api = \"0.1\"\nsurprise = 1\n"[..]), ("mod.wasm", b"")], "unknown field"),
        ] {
            let err = read(&files).err().unwrap_or_else(|| panic!("{files:?} should be refused"));
            assert!(err.contains(want), "{err:?} should contain {want:?}");
        }
        assert!(read_package("x.weld", b"not a zip").unwrap_err().contains("not a zip"));
    }

    /// api.md 9a (bug D8): data in any namespace; a package without code must name the patch that reads its data;
    /// a newer patch than the server's is refused by name; a patch in mod.toml goes with older code.
    #[test]
    fn data_files_data_only_packages_and_patches_in_mod_toml() {
        let toml = |v: &str| format!("id = \"t\"\nversion = \"1.0.0\"\nmode = \"api\"\nweld_api = \"{v}\"\n");
        let p = read(&[("mod.toml", toml("0.1.13").as_bytes()), ("data/c/tags/item/gems.json", b"{}"), ("data/minecraft/tags/block/logs.json", b"{}")])
            .expect("a data-only package");
        assert!(p.wasm.is_none() && p.data.len() == 2);
        let err = read(&[("mod.toml", toml("0.1").as_bytes()), ("data/c/tags/item/gems.json", b"{}")]).unwrap_err();
        assert!(err.contains("no mod.wasm") && err.contains("weld_api = \"0.1.13\""), "{err}");
        let err = read(&[("mod.toml", toml("0.1.99").as_bytes()), ("mod.wasm", b"")]).unwrap_err();
        assert!(err.contains("built for weld_api 0.1.99, newer than this server's"), "{err}");
        let err = read(&[("mod.toml", toml("0.2.1").as_bytes()), ("mod.wasm", b"")]).unwrap_err();
        assert!(err.contains("built for weld_api 0.2.1"), "{err}");
        assert_eq!(patch_of("0.1"), Some(None));
        assert_eq!(patch_of("0.1.13"), Some(Some(13)));
        assert_eq!(patch_of("0.10.1"), None, "0.10 is not 0.1");
    }

    #[test]
    fn a_file_larger_than_it_claims_is_refused() {
        // The size check reads at most one byte past the limit, whatever the header says.
        let big = vec![0u8; (MAX_FILE_BYTES + 1) as usize];
        let err = read(&[("mod.toml", TOML), ("mod.wasm", &big)]).unwrap_err();
        assert!(err.contains("more than") || err.contains("larger than"), "{err}");
    }

    fn package(id: &str, requires: &[&str]) -> Package {
        let manifest = Manifest {
            id: id.into(),
            name: None,
            version: "1".into(),
            mode: "api".into(),
            weld_api: "0.1".into(),
            requires: requires.iter().map(|s| (*s).to_owned()).collect(),
            license: None,
            _register: false,
            _changes_tests: Vec::new(),
            client: None,
        };
        Package { file: format!("{id}.weld"), manifest, wasm: Some(Vec::new()), assets: Vec::new(), data: Vec::new(), client: None }
    }

    #[test]
    fn packages_load_requires_first_then_by_id() {
        let (order, errors) =
            load_order(vec![package("c", &["a"]), package("b", &[]), package("a", &["woven_one"])], &["woven_one"]);
        assert!(errors.is_empty(), "{errors:?}");
        let ids: Vec<_> = order.iter().map(|p| p.manifest.id.as_str()).collect();
        assert_eq!(ids, ["a", "b", "c"]);
        let (order, errors) = load_order(vec![package("z", &[]), package("a", &["z"])], &[]);
        assert!(errors.is_empty());
        assert_eq!(order.iter().map(|p| p.manifest.id.as_str()).collect::<Vec<_>>(), ["z", "a"]);
    }

    #[test]
    fn package_order_mistakes_are_reported() {
        let (order, errors) = load_order(
            vec![
                package("x", &["missing"]),
                package("woven_one", &[]),
                package("d", &[]),
                package("d", &[]),
                package("p", &["q"]),
                package("q", &["p"]),
            ],
            &["woven_one"],
        );
        assert_eq!(order.iter().map(|p| p.manifest.id.as_str()).collect::<Vec<_>>(), ["d"]);
        let all = errors.join("\n");
        for want in ["requires `missing`", "also built into this server", "another package is also mod `d`", "go round in a circle"] {
            assert!(all.contains(want), "{all}\nshould contain {want:?}");
        }
    }

    #[test]
    fn replay_registers_like_a_woven_mod() {
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.owner = "t";
        let spec = BlockSpec {
            name: "ruby_block".into(),
            copy_of: Some("minecraft:diamond_block".into()),
            looks_like: Some("minecraft:redstone_block".into()),
            display: None,
            settings: vec![Setting::Strength(3.0)],
            light: Vec::new(),
            drops: Some(DeclaredDrops::Loot(Loot::ore("minecraft:diamond"))),
            mined: Some((Tool::Pickaxe, Tier::Iron)),
            vanilla: false,
            hooks: crate::mods::weld_api::hooks::WasmHooks::default(),
            sounds: None,
            strips_to: None,
            grows: Vec::new(),
            own: Default::default(),
            keeps: Vec::new(),
        };
        replay(&mut reg, vec![Op::Block(spec), Op::BlockItem(0), Op::BlockTag("minecraft:mineable/pickaxe".into(), 0), Op::BlockItem(7)]);
        assert_eq!(reg.errors.len(), 1, "{:?}", reg.errors);
        assert!(reg.errors[0].contains("block handle 7"), "{:?}", reg.errors);
        assert_eq!(reg.out.blocks[0].key.to_string(), "t:ruby_block");
        assert_eq!(reg.out.blocks[0].config.destroy_time, 3.0);
        assert_eq!(reg.out.items[0].key.to_string(), "t:ruby_block");
        assert!(reg.out.blocks[0].config.requires_correct_tool_for_drops, "mined_with");
        assert_eq!(reg.out.drops[0].loot, Loot::ore("minecraft:diamond"));
    }

    /// The test packages `weld steel test` builds (`tests/packages/`), when it set `WELD_TEST_PACKAGES`.
    /// The tests that load packages run one at a time: a mod's running instance is kept per mod id for the
    /// process, and the old `hello_wasm` builds (0.1.0, 0.1.2) share the id, so a hook called while another test
    /// loads one would land in the wrong instance (and switch the mod off for every later test).
    /// hello_wasm, loaded as at a start; false where the test packages aren't built.
    pub(crate) fn load_test_package(reg: &mut Registrar<'_>) -> bool {
        let Some(bytes) = test_package("hello_wasm.weld") else { return false };
        load_packages(reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        true
    }

    pub(crate) fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn test_package(name: &str) -> Option<Vec<u8>> {
        let Some(dir) = std::env::var_os("WELD_TEST_PACKAGES") else {
            eprintln!("WELD_TEST_PACKAGES isn't set (run through `weld steel test`): skipping");
            return None;
        };
        Some(std::fs::read(Path::new(&dir).join(name)).unwrap_or_else(|e| panic!("reading test package {name}: {e}")))
    }

    /// From the cache a package is the same one: it registers, and its code runs (step10.md, 10-1).
    #[test]
    fn a_package_from_the_cache_runs() {
        use crate::mods::weld_api::compiled::Cache;
        use crate::mods::weld_api::hooks::{Limits, ModRef};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        let dir = std::env::temp_dir().join(format!("weld-compiled-package-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut blocks = Vec::new();
        for start in 0..2 {
            let mut registry = Registry::new_vanilla();
            let mut reg = Registrar::new(&mut registry);
            let mut cache = Cache::at(Some(dir.clone()));
            let began = std::time::Instant::now();
            load_one(&mut reg, read_package("hello_wasm.weld", &bytes).unwrap(), &mut cache);
            println!("start {start}: {} ms", began.elapsed().as_millis());
            cache.clean();
            assert!(reg.errors.is_empty(), "{:?}", reg.errors);
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
            let read = ModRef::of("hello_wasm").enter("test", Limits::from_settings(), |live| call_apply_settings(live, Vec::new()));
            assert_eq!(read, Some(Vec::new()));
            blocks.push(registry.blocks.iter().count());
        }
        assert_eq!(blocks[0], blocks[1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_built_package_registers_its_blocks_and_items() {
        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        let package = read_package("hello_wasm.weld", &bytes).expect("the test package reads");
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![package], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let keys: Vec<_> = reg.out.client.iter().map(|c| c.id.to_string()).collect();
        assert_eq!(keys, ["hello_wasm:glow_bug_spawn_egg", "hello_wasm:glow_block", "hello_wasm:glow_block", "hello_wasm:glow_dust", "hello_wasm:glow_chain", "hello_wasm:glow_chain", "hello_wasm:mill", "hello_wasm:clock", "hello_wasm:broken", "hello_wasm:crate", "hello_wasm:crate", "hello_wasm:depot", "hello_wasm:pedestal", "hello_wasm:tin_isles_portal", "hello_wasm:band", "hello_wasm:dial", "hello_wasm:wire", "hello_wasm:bench", "hello_wasm:tin_bricks", "hello_wasm:tin_bricks", "hello_wasm:tin_brick_stairs", "hello_wasm:tin_brick_stairs", "hello_wasm:tin_brick_wall", "hello_wasm:tin_brick_wall", "hello_wasm:tin_log", "hello_wasm:tin_log", "hello_wasm:tin_wood", "hello_wasm:tin_wood", "hello_wasm:stripped_tin_log", "hello_wasm:stripped_tin_log", "hello_wasm:stripped_tin_wood", "hello_wasm:stripped_tin_wood", "hello_wasm:tin_planks", "hello_wasm:tin_planks", "hello_wasm:tin_stairs", "hello_wasm:tin_stairs", "hello_wasm:tin_slab", "hello_wasm:tin_slab", "hello_wasm:tin_fence", "hello_wasm:tin_fence", "hello_wasm:tin_fence_gate", "hello_wasm:tin_fence_gate", "hello_wasm:tin_door", "hello_wasm:tin_door", "hello_wasm:tin_trapdoor", "hello_wasm:tin_trapdoor", "hello_wasm:tin_pressure_plate", "hello_wasm:tin_pressure_plate", "hello_wasm:tin_leaves", "hello_wasm:tin_leaves", "hello_wasm:tin_sapling", "hello_wasm:tin_sapling", "hello_wasm:tin_sign", "hello_wasm:tin_wall_sign", "hello_wasm:tin_sign", "hello_wasm:tin_hanging_sign", "hello_wasm:tin_wall_hanging_sign", "hello_wasm:tin_hanging_sign", "hello_wasm:tin_beam", "hello_wasm:tin_post", "hello_wasm:tin_pickaxe", "hello_wasm:tin_boots", "hello_wasm:tin_tea", "hello_wasm:tin_sprout", "hello_wasm:tin_seeds", "hello_wasm:tin_dart", "hello_wasm:tin_wings", "hello_wasm:tin_pouch"]);
        // its bags: an item, and a block that opens in the hand
        crate::mods::weld_api::kept::bag::add_blocks(&mut reg);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let mut bags: Vec<_> = reg.out.bags.values().map(|b| (b.own.as_ref().map(|k| k.path.to_string()), reg.out.menus[b.menu].layout.id.path.to_string())).collect();
        bags.sort();
        assert_eq!(bags, [(None, "crate".to_owned()), (Some("tin_pouch".to_owned()), "tin_pouch".to_owned())]);
        assert_eq!(reg.out.client.iter().find(|c| c.id.path == "tin_seeds").unwrap().places.as_ref().map(ToString::to_string).as_deref(), Some("hello_wasm:tin_sprout"));
        assert_eq!(reg.out.mods, ["hello_wasm"]);
        // its sound and particle, and the block that uses the sound (0.1.19)
        let ring = crate::mods::weld_api::sounds::ModSound { id: steel_utils::Identifier::new_static("hello_wasm", "ring"), subtitle: Some("Glow rings".to_owned()), range: Some(12.0) };
        assert_eq!(reg.out.sounds, [ring]);
        // its attribute, with an older name that still finds it
        use steel_registry::weld_names::Of;
        let shine = steel_utils::Identifier::new_static("hello_wasm", "shine");
        assert_eq!(reg.out.attributes.made.iter().map(|a| (&a.id, a.default, a.range)).collect::<Vec<_>>(), [(&shine, 1.0, (0.0, 5.0))]);
        assert!(reg.out.entries.contains(&(Of::Attribute, shine.clone())));
        let old = steel_utils::Identifier::new_static("hello_wasm", "old_shine");
        assert_eq!(steel_registry::RegistryExt::by_key(&reg.registry.attributes, &old).map(|a| &a.key), Some(&shine));
        let name = |n| steel_utils::Identifier::new_static("hello_wasm", n);
        assert_eq!(reg.out.migrations.entries, [(Of::Attribute, old, shine.clone()), (Of::Effect, name("old_dizzy"), name("dizzy")), (Of::EntityType, name("old_bug"), name("glow_bug"))]);
        // Items wait until all of them are there; the mob's egg goes along.
        reg.after_files();
        let mut items = reg.out.migrations.items.clone();
        items.sort();
        // A set's old name goes for each of its pieces.
        let (tin, items): (Vec<_>, Vec<_>) = items.into_iter().partition(|(_, new)| new.path.contains("tin_"));
        assert!(tin.len() == 16 && tin.contains(&(name("stripped_old_tin_log"), name("stripped_tin_log"))), "{tin:?}");
        assert_eq!(items, [(name("old_bug_spawn_egg"), name("glow_bug_spawn_egg")), (name("old_dust"), name("glow_dust"))]);
        // its effects and potion
        use crate::mods::weld_api::effects::{EffectKind, PotionDef};
        let effects: Vec<_> = reg.out.effects.iter().map(|e| (&e.id, e.name.as_str(), e.kind, e.color, e.is_instant())).collect();
        assert_eq!(effects, [(&name("dizzy"), "Dizzy", EffectKind::Harmful, 0x00_80_40, false), (&name("jolt"), "A Jolt", EffectKind::Neutral, 0xFF_FF_FF, true)]);
        let change = &reg.out.effects[0].changes[0];
        assert_eq!((&change.0, change.3), (&shine, 1.5));
        let registered = steel_registry::RegistryExt::by_key(&reg.registry.mob_effects, &name("dizzy")).unwrap();
        assert_eq!(registered.sound_on_added.map(|s| s.key.to_string()).as_deref(), Some("hello_wasm:ring"));
        assert!(matches!(registered.particle, steel_registry::mob_effect::MobEffectParticle::Simple(p) if p.key.path == "happy_villager"));
        assert_eq!(reg.out.potions, [PotionDef { id: name("odd"), called: "hello_wasm.odd", name: "Oddness".to_owned(), effects: vec![(name("dizzy"), 100, 2), (name("jolt"), 1, 3)] }]);
        // its mob, with the drops its code says
        let bug = reg.out.mobs.iter().find(|m| m.id == name("glow_bug")).unwrap();
        assert_eq!((bug.name.as_str(), bug.kind, bug.goals.len()), ("Glow Bug", crate::mods::weld_api::mobs::MobKind::Monster, 4));
        let health = bug.entity_type.default_attributes.iter().find(|(a, _)| *a == "max_health").map(|(_, v)| *v);
        assert_eq!((health, bug.entity_type.dimensions.width), (Some(6.0), 0.5));
        let everywhere = crate::mods::weld_api::mobs::Spawn { biomes: vec!["#minecraft:is_forest".to_owned(), "minecraft:plains".to_owned()], up_to: Some(3), every: Some(30), group: (1, 2), new_chunks: None };
        assert_eq!(bug.spawns, [everywhere]);
        // and its animal
        let moth = reg.out.mobs.iter().find(|m| m.id == name("glow_moth")).unwrap();
        assert_eq!((moth.kind, moth.goals.len(), &moth.food[..]), (crate::mods::weld_api::mobs::MobKind::Animal, 8, &["minecraft:sugar".to_owned(), "#minecraft:cow_food".to_owned()][..]));
        assert!(reg.mob_drops.iter().any(|(owner, table, _)| (*owner, table) == ("hello_wasm", &name("entities/glow_bug"))));
        assert!(reg.out.client.iter().any(|e| e.id == name("glow_bug_spawn_egg") && e.egg_of == Some(name("glow_bug"))));
        let (glow_block, sounds) = &reg.out.block_sounds[0];
        assert_eq!((glow_block.to_string().as_str(), sounds.step_sound.key.to_string().as_str()), ("hello_wasm:glow_block", "hello_wasm:ring"));
        assert_eq!((sounds.break_sound.key.to_string().as_str(), sounds.pitch), ("minecraft:block.amethyst_block.break", 0.5));
        let look = crate::mods::weld_api::particles::Look { gravity: -0.1, glows: true, tint: 0x12_34_56, ..Default::default() };
        assert_eq!(reg.out.particles, [crate::mods::weld_api::particles::ParticleKind { id: steel_utils::Identifier::new_static("hello_wasm", "glint"), look }]);
        let info = &reg.out.packages[0];
        assert_eq!((info.id, info.version, info.api_version.as_str()), ("hello_wasm", "0.1.0", "0.1.19"));
        // the same `Loot` a woven mod would build (tests/packages/hello_wasm), sent as nodes
        let glow = Loot::new().when(correct_tool(), |l| l.item("hello_wasm:glow_dust").count(2..=4).fortune_uniform(1));
        assert_eq!(reg.out.drops[0].loot, glow);
        assert!(reg.out.blocks[0].config.requires_correct_tool_for_drops, "mined_with");
        assert!(info.assets.iter().any(|(p, _)| p == "assets/hello_wasm/lang/en_us.json"));
        // its client part (8f), checked when read, then collected for the content bundle
        assert!(info.client.as_ref().is_some_and(|(source, code)| source.starts_with("https://") && code.starts_with(b"\0asm")));
        super::super::collect_client_code(&mut reg, &[]);
        let code: Vec<_> = reg.out.code.iter().map(|c| (c.owner, c.name, c.version)).collect();
        assert_eq!(code, [("hello_wasm", "Hello WASM", "0.1.0")]);
        assert!(reg.out.packages[0].client.is_none(), "moved into `code`");
    }

    /// Settings from a package (step9e.md): the file's values reach its code, reads while registering are marked in
    /// `register` and in `each` (bug E6), and every mistake is listed (bug E19).
    #[test]
    fn a_packages_settings_come_from_its_file() {
        use crate::mods::weld_api::settings_file::Settings;
        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        let dir = std::env::temp_dir().join(format!("weld-package-settings-{}", std::process::id()));
        let load = |text: &str| {
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("hello_wasm.toml"), text).unwrap();
            let mut registry = Registry::new_vanilla();
            let mut reg = Registrar::new(&mut registry);
            reg.settings = Settings::in_dir(Some(dir.clone()));
            load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
            super::super::changes::run_late(&mut reg);
            let mistakes = reg.settings.mistakes();
            reg.errors.extend(mistakes);
            (std::mem::take(&mut reg.settings), std::mem::take(&mut reg.errors))
        };
        // 8 for a float, a struct with a field missing
        let (mut settings, errors) = load("greeting = \"Hi\"\nlimits = { most = 7 }\nwave.reach = 8\n");
        assert!(errors.is_empty(), "{errors:?}");
        let got: Vec<_> = settings.of("hello_wasm").declared.iter().map(|d| (d.spec.name.as_str(), d.value.as_str(), d.at_start)).collect();
        assert_eq!(got, [
            ("wave.reach", "8.0", false),
            ("greeting", "\"Hi\"", false),
            ("start", "3", true),
            ("late", "true", true),
            ("limits", "{\"most\":7,\"name\":\"x\"}", false),
        ]);
        let (_, errors) = load("greeting = \"Yo\"\nstart = 1.5\nlimits = { most = 10 }\n");
        assert_eq!(errors.len(), 3, "{errors:#?}");
        for (e, want) in errors.iter().zip(["line 1: `greeting` is \"Yo\"", "line 2: `start` is 1.5, which is refused", "line 3: `limits` is"]) {
            assert!(e.starts_with("mod `hello_wasm`: ") && e.contains(want), "{e}");
        }
        assert!(errors[2].contains("most is at most 9"), "{errors:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 9e-2, bugs E7 and E9: a package's settings change while it runs, all or none, and its own code reads the new ones.
    #[test]
    fn a_packages_settings_change_while_it_runs() {
        use crate::mods::weld_api::commands::tests::{Test, notes};
        use crate::mods::weld_api::settings_file::Settings;
        use crate::mods::weld_api::settings_live::tests::live_here;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let dir = std::env::temp_dir().join(format!("weld-package-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("hello_wasm.toml");
        std::fs::write(&file, "").unwrap();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.settings = Settings::in_dir(Some(dir.clone()));
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let mods = std::mem::take(&mut reg.settings).finished();
        let synced: Vec<_> = mods[0].declared.iter().filter(|d| d.spec.synced).map(|d| d.spec.name.as_str()).collect();
        assert_eq!(synced, ["greeting"]);
        let (_, _here) = live_here(mods);
        let commands = std::mem::take(&mut reg.commands);
        drop(reg);
        let t = Test::new("wasm_live", commands, &[]).unwrap();
        let run = |command: &str| {
            let (mut execution, mut stop) = t.start(&t.console(), command).unwrap();
            let start = std::time::Instant::now();
            while matches!(stop, crate::command::execution::ExecutionStop::Suspended) {
                assert!(start.elapsed().as_secs() < 10, "{command} never ended");
                let _in = t.runtime.enter();
                crate::mods::weld_api::settings_live::tick(&t.server);
                std::thread::sleep(std::time::Duration::from_millis(2));
                stop = execution.poll_suspension();
            }
            notes()
        };
        assert_eq!(run("weld config hello_wasm greeting set Hi"), ["hello_wasm: `greeting` is now \"Hi\" (was \"Hello\")"]);
        assert_eq!(run("weld config hello_wasm start set 4"), ["hello_wasm: `start` will be 4 from the next start (now 3)"]);
        assert_eq!(run("hello_settings"), ["Hi 2.5 x5 2"], "its on_change ran once");
        assert!(run("weld config hello_wasm limits set { most = 10 }")[0].contains("most is at most 9"));
        // one good, one the mod refuses: neither
        std::fs::write(&file, "greeting = \"Hi\"\nstart = 4\nwave.reach = 3\nlimits = { most = 10 }\n").unwrap();
        let reload = |lines: usize| {
            let _ = t.start(&t.console(), "reload").unwrap();
            let start = std::time::Instant::now();
            let mut said = Vec::new();
            while said.len() < lines && start.elapsed().as_secs() < 10 {
                t.runtime.block_on(async {
                    crate::mods::weld_api::settings_live::tick(&t.server);
                    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                });
                said.extend(notes());
            }
            said
        };
        assert!(reload(2)[0].contains("line 4: `limits` is"));
        assert_eq!(run("hello_settings"), ["Hi 2.5 x5 2"]);
        std::fs::write(&file, "greeting = \"Hi\"\nstart = 4\nwave.reach = 3\nlimits = { most = 7 }\n").unwrap();
        assert_eq!(reload(2), ["hello_wasm: `wave.reach` is now 3.0 (was 2.5)", "hello_wasm: `limits` is now { most = 7, name = \"x\" } (was { most = 5, name = \"x\" })"]);
        assert_eq!(run("hello_settings"), ["Hi 3 x7 2"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_client_part_must_match_its_mod_toml_and_pass_the_checks() {
        let zip = |files: &[(&str, &[u8])]| {
            let mut out = std::io::Cursor::new(Vec::new());
            let mut w = zip::ZipWriter::new(&mut out);
            for (name, data) in files {
                w.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
                std::io::Write::write_all(&mut w, data).unwrap();
            }
            w.finish().unwrap();
            out.into_inner()
        };
        let toml = "id = \"c\"\nversion = \"1\"\nmode = \"api\"\nweld_api = \"0.1\"\n";
        let with_client = format!("{toml}[client]\ncrate = \"client\"\n");
        let error = |files: &[(&str, &[u8])]| read_package("c.weld", &zip(files)).unwrap_err();
        assert!(error(&[("mod.toml", with_client.as_bytes()), ("mod.wasm", b"")]).contains("no client.wasm"));
        assert!(error(&[("mod.toml", toml.as_bytes()), ("mod.wasm", b""), ("client.wasm", b"\0asm")]).contains("no [client]"));
        assert!(error(&[("mod.toml", with_client.as_bytes()), ("mod.wasm", b""), ("client.wasm", b"junk")]).contains("valid"));
        let bad_source = format!("{toml}[client]\ncrate = \"client\"\nsource = \"http://x\"\n");
        let empty_module = b"\0asm\x01\0\0\0";
        assert!(error(&[("mod.toml", bad_source.as_bytes()), ("mod.wasm", b""), ("client.wasm", empty_module)]).contains("https://"));
        let with_client_ok = format!("{toml}[client]\ncrate = \"client\"\nsource = \"https://x\"\n");
        assert!(error(&[("mod.toml", with_client_ok.as_bytes()), ("mod.wasm", b""), ("client.wasm", empty_module)]).contains("exactly one"));
    }

    #[test]
    fn a_packages_command_runs_in_its_instance_with_its_suggestions() {
        use crate::mods::weld_api::commands::tests::{PLAIN, Test, notes};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let commands = std::mem::take(&mut reg.commands);
        assert_eq!(commands.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["hello_settings", "hello"]);
        let t = Test::new("wasm_command", commands, &[]).unwrap();
        let ann = t.join(PLAIN, "Ann");
        t.run(&t.player(&ann), "hello").unwrap();
        t.run(&t.player(&ann), "hello Bob").unwrap();
        t.run(&t.console(), "hello block 0 64 0").unwrap();
        let said = notes();
        assert_eq!(said[..2], ["Hello, world!", "Hello, Bob!"]);
        assert!(said[2].starts_with("0 64 0 is minecraft:"), "{said:?}");
        let mut offered = t.suggestions(&t.player(&ann), "hello ");
        offered.sort();
        assert_eq!(offered, ["Ann", "block", "dizzy", "loud", "shine", "world"]);
        // its own permission (9d-2), through the command and by the player's id: unset is no, ops and the console yes
        super::super::saved::test_world(&t.fixture.world);
        let op = t.join_op();
        for source in [t.player(&ann), t.player(&op), t.console()] {
            t.run(&source, "hello loud").unwrap();
        }
        assert_eq!(notes(), ["red: You may not shout (by id: false).", "HELLO! (by id: true)", "HELLO! (by id: true)"]);
        // its settings (9e), read in a hook
        t.run(&t.console(), "hello_settings").unwrap();
        assert_eq!(notes(), ["Hello 2.5 x5 0"]);
        assert!(t.run(&t.console(), "hello block 0 64").is_err(), "a bad position is SteelMC's own reply");
    }

    #[test]
    fn a_packages_effect_hook_runs_in_its_instance() {
        use crate::entity::LivingEntity as _;
        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        // `jolt` hurts whoever has it by its level
        let (fixture, pig) = crate::mods::weld_api::effects_tests::pig("wasm_effect");
        crate::mods::weld_api::saved::test_world(&fixture.world);
        crate::mods::weld_api::effects::run_instant(&reg.out.effects[1], pig.as_ref(), 3);
        assert_eq!(pig.get_health(), 7.0);
    }

    /// A mob's code in a package: `on_use` takes from the hand and keeps a value with the mob, which `on_tick` reads (9i-4).
    #[test]
    fn a_packages_mob_hooks_run_in_its_instance() {
        use steel_registry::item_stack::ItemStack;
        use steel_registry::vanilla_items;
        use steel_utils::Downcast as _;
        use steel_utils::types::InteractionHand;

        use crate::mods::weld_api::hooks::ModRef;
        use crate::mods::weld_api::mob_code;
        use crate::mods::weld_api::mobs::{ModMobEntity, Order, tests::mob};
        use crate::test_support::{TestPlayerBuilder, fresh_test_world, insert_ready_full_chunk};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let bug = reg.out.mobs.iter().find(|m| &*m.id.path == "glow_bug").unwrap();
        let owner = ModRef::of("hello_wasm");
        let fixture = fresh_test_world("wasm_mob");
        crate::mods::weld_api::saved::test_world(&fixture.world);
        insert_ready_full_chunk(&fixture.world, steel_utils::ChunkPos::new(0, 0));
        // The package's code, with a mob this server really has.
        let servant = mob(&fixture.world, "test_servant", 8.0);
        let it = servant.downcast_ref::<ModMobEntity>().unwrap();
        let player = TestPlayerBuilder::new(Arc::clone(&fixture.world), "Feeder", 4402).build();
        let click = || mob_code::used(it, owner, &bug.code, &player, InteractionHand::MainHand);
        assert!(!click(), "an empty hand");
        player.inventory.lock().set_item_in_hand(InteractionHand::MainHand, ItemStack::with_count(&vanilla_items::GLOWSTONE_DUST, 5));
        assert!(click() && click());
        assert_eq!(player.inventory.lock().get_item_in_hand(InteractionHand::MainHand).count(), 1);
        servant.as_living_entity().unwrap().set_health(10.0);
        for _ in 0..20 {
            mob_code::ticked(it, owner, &bug.code);
            servant.advance_tick_count();
        }
        // Healed by the four it ate, and sent somewhere.
        assert_eq!(servant.as_living_entity().unwrap().get_health(), 14.0);
        assert_eq!(mob_code::order(servant.as_ref()), Some(Order::Waiting));
        // The budget: 5 µs for a package's `on_tick` (step9i.md). It's printed; a busy machine is no failure.
        let other = mob(&fixture.world, "test_servant", 12.0);
        let it = other.downcast_ref::<ModMobEntity>().unwrap();
        let start = std::time::Instant::now();
        for _ in 0..20 * 5_000 {
            mob_code::ticked(it, owner, &bug.code);
            other.advance_tick_count();
        }
        println!("a package's on_tick: {:.2} µs", start.elapsed().as_secs_f64() * 1e6 / 5_000.0);
    }

    #[test]
    fn a_packages_on_drops_hook_runs_in_its_instance() {
        use steel_registry::item_stack::ItemStack;
        use steel_registry::vanilla_items;

        use crate::behavior::{BlockLootContext, DefaultBlockBehavior};
        use crate::mods::weld_api::adapter::ModBlockBehavior;
        use crate::mods::weld_api::hooks::{BlockHooks, Hook, HookSet, ModRef};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        // hello_wasm's glow block registers on_drops as its hook number 0; run it as the adapter would
        let glowstone = &steel_registry::vanilla_blocks::GLOWSTONE;
        let hooks = BlockHooks { owner: ModRef::of("hello_wasm"), on: HookSet { drops: Some(Hook::Wasm(0)), ..HookSet::default() }, keeps: false, holds: false, two_high: false };
        let adapter = ModBlockBehavior::new(Box::new(DefaultBlockBehavior::new(glowstone)), hooks);
        let fixture = crate::test_support::fresh_test_world("wasm_on_drops");
        let drops_with = |tool: &ItemStack| {
            let context = BlockLootContext::new(&fixture.world, steel_utils::BlockPos::new(0, 64, 0)).with_tool(tool);
            let items = adapter.get_drops(glowstone.default_state(), &context).unwrap();
            items.iter().map(|i| (i.item.key.to_string(), i.count())).collect::<Vec<_>>()
        };
        let shears = drops_with(&ItemStack::new(&vanilla_items::SHEARS));
        assert_eq!(shears, [("minecraft:glowstone_dust".to_owned(), 9)], "the hook decided");
        // Drops::Default: the declared drops (glowstone itself has none declared here)
        assert_eq!(drops_with(&ItemStack::new(&vanilla_items::IRON_PICKAXE)), []);
        assert!(!ModRef::of("hello_wasm").is_off());
    }

    #[test]
    fn a_packages_reacting_hooks_change_the_world_in_order() {
        use steel_registry::blocks::block_state_ext::BlockStateExt as _;
        use steel_registry::vanilla_blocks::{REDSTONE_BLOCK, REDSTONE_LAMP};
        use steel_utils::types::UpdateFlags;
        use steel_utils::{BlockPos, ChunkPos};

        use crate::behavior::DefaultBlockBehavior;
        use crate::mods::weld_api::adapter::ModBlockBehavior;
        use crate::mods::weld_api::hooks::{BlockHooks, Hook, HookSet, ModRef};
        use crate::world::LevelReader as _;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        // hello_wasm's glow chain lamp's hooks (each its kind's number 0), run as the adapter would, here around a
        // vanilla redstone lamp (the package's own blocks are only in its test registry).
        let on = HookSet {
            placed: Some(Hook::Wasm(0)),
            neighbor_changed: Some(Hook::Wasm(0)),
            scheduled_tick: Some(Hook::Wasm(0)),
            random_tick: Some(Hook::Wasm(0)),
            ..HookSet::default()
        };
        let adapter = ModBlockBehavior::new(Box::new(DefaultBlockBehavior::new(&REDSTONE_LAMP)), BlockHooks { owner: ModRef::of("hello_wasm"), on, keeps: false, holds: false, two_high: false });
        let fixture = crate::test_support::fresh_test_world("wasm_reacting");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let pos = BlockPos::new(3, 64, 3);
        let lamp = REDSTONE_LAMP.default_state();
        assert!(world.set_block(pos, lamp, UpdateFlags::UPDATE_NONE));
        assert!(world.set_block(BlockPos::new(4, 64, 3), REDSTONE_BLOCK.default_state(), UpdateFlags::UPDATE_NONE));
        // A neighbour changed: the hook asks for a tick (the change applies when it returns).
        adapter.handle_neighbor_changed(lamp, world, pos, &REDSTONE_BLOCK, false);
        assert!(world.has_scheduled_block_tick(pos, &REDSTONE_LAMP), "on_neighbor_changed's schedule_tick");
        // The tick: the hook lights it (`State::with`, `set_block`).
        adapter.tick(lamp, world, pos);
        assert_eq!(world.get_block_state(pos).get_property_str("lit"), Some("true"), "on_scheduled_tick lit it");
        // A random tick of the lit lamp drops glowstone dust above it.
        adapter.random_tick(world.get_block_state(pos), world, pos);
        crate::mods::weld_api::hooks::run_random_ticks(world);
        let dropped = crate::test_support::dropped_items(world, BlockPos::new(3, 65, 3).get_center());
        assert!(!dropped.is_empty(), "on_random_tick's drop_items");
        let seen: Vec<_> = crate::mods::weld_api::particles::SEEN.take().into_iter().map(|(p, at, n, ..)| (p.particle_type().key.to_string(), at, n)).collect();
        let above = |y: f64| glam::DVec3::new(3.5, 64.0 + y, 3.5);
        assert_eq!(seen, [("minecraft:heart".to_owned(), above(1.25), 1), ("minecraft:dust".to_owned(), above(0.5), 3), ("minecraft:block".to_owned(), above(0.5), 1)]);
        let heard = crate::mods::weld_api::sounds::HEARD.take();
        assert_eq!(heard, [("minecraft:block.bell.use".to_owned(), Some(pos), steel_protocol::packets::game::SoundSource::Records as i32, 0.5, 2.0)]);
        // A lamp placed next to the redstone block lights at once (placing it changes no neighbour of its own).
        let placed = BlockPos::new(5, 64, 3);
        assert!(world.set_block(placed, lamp, UpdateFlags::UPDATE_NONE));
        adapter.on_place(lamp, world, placed, steel_registry::vanilla_blocks::AIR.default_state(), false);
        assert_eq!(world.get_block_state(placed).get_property_str("lit"), Some("true"), "on_placed lit it");
        assert!(!ModRef::of("hello_wasm").is_off());
    }

    /// step9f.md, bug F9: blocks that work are the same in both forms, tick for tick. The woven ones are Weld's own test
    /// blocks; the package's run on blocks of the same kind, with hello_wasm's hooks (0 its mill's, 1 its clock's).
    #[test]
    fn a_packages_blocks_work_as_woven_ones_do() {
        use steel_registry::blocks::block_state_ext::BlockStateExt as _;
        use steel_registry::item_stack::ItemStack;
        use steel_registry::{REGISTRY, RegistryExt as _, vanilla_blocks, vanilla_items};
        use steel_utils::types::UpdateFlags;
        use steel_utils::{BlockPos, ChunkPos, Identifier};

        use crate::behavior::DefaultBlockBehavior;
        use crate::inventory::container::Container as _;
        use crate::mods::weld_api::adapter::ModBlockBehavior;
        use crate::mods::weld_api::hooks::{BlockHooks, Hook, HookSet, ModRef, run_random_ticks};
        use crate::mods::weld_api::kept::{KeptStore, analog_signal, run_block_ticks, work_as};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        crate::behavior::init_behaviors();
        crate::block_entity::init_block_entities();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        // Its mill asks for a recipe of its own kind first (there are none here).
        crate::mods::weld_api::recipe_kinds::publish_too(&reg.out.recipe_kinds);
        let owner = ModRef::of("hello_wasm");
        let fixture = crate::test_support::fresh_test_world("wasm_block_ticks");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let put = |pos: BlockPos, name: &'static str| {
            let block = REGISTRY.blocks.by_key(&Identifier::new_static("weld_test_kept", name)).expect("a test block");
            assert!(world.set_block(pos, block.default_state(), UpdateFlags::UPDATE_ALL));
        };
        let (woven, packaged) = (BlockPos::new(2, 64, 2), BlockPos::new(10, 64, 2));
        let (woven_clock, clock) = (BlockPos::new(2, 64, 10), BlockPos::new(10, 64, 10));
        for (pos, name) in [(woven, "mill"), (packaged, "mill"), (woven_clock, "clock"), (clock, "clock")] {
            put(pos, name);
        }
        let store = |pos| KeptStore::at(world, pos).expect("a block entity");
        for i in 0..200 {
            if i % 37 == 5 {
                for pos in [woven, packaged] {
                    store(pos).items().lock().set_item(0, ItemStack::with_count(&vanilla_items::STONE, 2 + i % 11));
                }
            }
            work_as(world, woven, None);
            work_as(world, woven_clock, None);
            work_as(world, packaged, Some((owner, 0)));
            work_as(world, clock, Some((owner, 1)));
            run_block_ticks(world);
            let seen = |pos| {
                let store = store(pos);
                let items = store.items().lock();
                (store.numbers(), items.get_item(0).count(), items.get_item(1).count())
            };
            assert_eq!(seen(woven), seen(packaged), "tick {i}");
            let above = |pos: BlockPos| world.get_block_state(pos.offset(0, 1, 0)).get_block().key.clone();
            assert_eq!(above(woven_clock), above(clock), "tick {i}");
        }
        assert!(store(packaged).numbers()[0] > 10, "it did work");

        // Its other hooks reach what it keeps: hello_wasm's second of each kind are the mill's.
        let on = HookSet { neighbor_changed: Some(Hook::Wasm(1)), random_tick: Some(Hook::Wasm(1)), ..HookSet::default() };
        let adapter = ModBlockBehavior::new(Box::new(DefaultBlockBehavior::new(&vanilla_blocks::STONE)), BlockHooks { owner, on, keeps: true, holds: false, two_high: false });
        let state = world.get_block_state(packaged);
        store(packaged).items().lock().set_item(0, ItemStack::empty());
        adapter.handle_neighbor_changed(state, world, packaged, &vanilla_blocks::STONE, false);
        assert_eq!(store(packaged).items().lock().get_item(0).count(), 1);
        let before = store(packaged).numbers()[1];
        // Picked twice in one world tick: both count.
        adapter.random_tick(state, world, packaged);
        adapter.random_tick(state, world, packaged);
        run_random_ticks(world);
        assert_eq!((store(packaged).numbers()[1], analog_signal(world, packaged)), (before + 2, 7));

        // A block removed between its tick and the batch is left out; a wrong name fails the hook, as woven.
        store(packaged).wake();
        work_as(world, packaged, Some((owner, 0)));
        assert!(world.set_block(packaged, vanilla_blocks::AIR.default_state(), UpdateFlags::UPDATE_ALL));
        run_block_ticks(world);
        assert!(!owner.is_off());
        store(woven).wake();
        work_as(world, woven, Some((owner, 2)));
        run_block_ticks(world);
        assert!(owner.is_off(), "`broken` asked for a number it doesn't have");
        owner.switch_on_again();
    }

    /// Step 9f-4's calls, woven and as a package, on the same block side by side.
    #[test]
    fn a_packages_blocks_give_take_and_pull_as_woven_ones() {
        use steel_registry::item_stack::ItemStack;
        use steel_registry::{REGISTRY, RegistryExt as _, vanilla_blocks, vanilla_items};
        use steel_utils::types::{InteractionHand, UpdateFlags};
        use steel_utils::{BlockPos, ChunkPos, Direction, Identifier};

        use crate::behavior::{BLOCK_BEHAVIORS, BlockHitResult, DefaultBlockBehavior, InventoryAccess};
        use crate::inventory::container::Container as _;
        use crate::mods::weld_api::adapter::ModBlockBehavior;
        use crate::mods::weld_api::hooks::{BlockHooks, Hook, HookSet, ModRef};
        use crate::mods::weld_api::kept::{KeptStore, run_block_ticks, work_as};
        use crate::mods::weld_api::menus;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        crate::behavior::init_behaviors();
        crate::block_entity::init_block_entities();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        // Registered the same.
        let woven = crate::mods::weld_api::registered().expect("registered");
        let layout = |menus: &[Arc<menus::MenuDef>], id: &str| menus.iter().map(|m| m.layout.clone()).find(|l| l.id.to_string() == id).expect("a screen");
        let (mine, theirs) = (layout(&woven.menus, "weld_test_kept:crate"), layout(&reg.out.menus, "hello_wasm:crate"));
        assert_eq!((&mine.slots, &mine.groups, &mine.routes), (&theirs.slots, &theirs.groups, &theirs.routes));
        let held_in = |r: &super::super::Registered, id: &str| r.client.iter().find(|c| c.id.to_string() == id).and_then(|c| c.block).expect("a block").holds_items;
        assert!(held_in(woven, "weld_test_kept:crate") && held_in(&reg.out, "hello_wasm:crate"));

        let shows = |r: &super::super::Registered, id: &str| r.kept.values().find(|k| k.key().to_string() == id).expect("a block").layout.shows.clone();
        assert_eq!(shows(woven, "weld_test_kept:pedestal"), shows(&reg.out, "hello_wasm:pedestal"));
        assert_eq!(shows(woven, "weld_test_kept:pedestal").len(), 2);

        let owner = ModRef::of("hello_wasm");
        let fixture = crate::test_support::fresh_test_world("wasm_kept_trade");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let depot = REGISTRY.blocks.by_key(&Identifier::new_static("weld_test_kept", "depot")).expect("a test block");
        let state = depot.default_state();
        let (a, b) = (BlockPos::new(2, 64, 2), BlockPos::new(10, 64, 2));
        for pos in [a, b, a.above(), b.above()] {
            assert!(world.set_block(pos, state, UpdateFlags::UPDATE_ALL));
        }
        // hello_wasm's second `on_used` and fourth `on_block_tick` are the depot's.
        let on = HookSet { used: Some(Hook::Wasm(1)), ..HookSet::default() };
        let packaged = ModBlockBehavior::new(Box::new(DefaultBlockBehavior::new(&vanilla_blocks::STONE)), BlockHooks { owner, on, keeps: true, holds: false, two_high: false });
        let player = |name: &'static str, id| crate::test_support::TestPlayerBuilder::new(Arc::clone(world), name, id).build();
        let (one, two) = (player("Woven", 1), player("Packaged", 2));
        world.players.insert(Arc::clone(&one));
        world.players.insert(Arc::clone(&two));
        super::super::saved::test_world(world);
        let store = |pos| KeptStore::at(world, pos).expect("a block entity");
        let look = |pos: BlockPos, p: &crate::player::Player| {
            let store = store(pos);
            let items = store.items().lock();
            let inside: Vec<_> = (0..6).map(|i| (items.get_item(i).item.key.clone(), items.get_item(i).count(), items.get_item(i).components_patch().clone())).collect();
            drop(items);
            let inv = p.inventory.lock();
            let carried: Vec<_> = (0..41).map(|i| (inv.get_item(i).item.key.clone(), inv.get_item(i).count())).collect();
            (inside, store.numbers(), carried)
        };
        let mut sword = ItemStack::new(&vanilla_items::DIAMOND_SWORD);
        sword.set_enchantments(&[(Identifier::vanilla_static("sharpness"), 3)], false);
        let hands = [
            sword,
            ItemStack::new(&vanilla_items::STICK),
            ItemStack::with_count(&vanilla_items::IRON_ORE, 20),
            ItemStack::with_count(&vanilla_items::IRON_ORE, 3),
            ItemStack::new(&vanilla_items::STICK),
            ItemStack::with_count(&vanilla_items::COAL, 64),
            ItemStack::empty(),
        ];
        for (n, stack) in hands.into_iter().enumerate() {
            for (pos, p) in [(a, &one), (b, &two)] {
                p.inventory.lock().set_selected_item(stack.clone());
                let hit = BlockHitResult { location: pos.get_center(), direction: Direction::Up, block_pos: pos, miss: false, inside: false, world_border_hit: false };
                let mut inv = InventoryAccess::new(Arc::clone(&p.inventory), InteractionHand::MainHand);
                if pos == a {
                    BLOCK_BEHAVIORS.get_behavior(depot).use_item_on(state, world, pos, p, InteractionHand::MainHand, &hit, &mut inv);
                } else {
                    packaged.use_item_on(state, world, pos, p, InteractionHand::MainHand, &hit, &mut inv);
                }
            }
            assert_eq!(look(a, &one), look(b, &two), "click {n}");
        }
        assert!(!owner.is_off());
        assert!(store(b).numbers()[0] > 0, "it did count");
        let clicks = crate::mods::weld_api::sounds::HEARD.take();
        assert_eq!(clicks.len(), 14, "each click, for its player: {clicks:?}");
        assert!(clicks.iter().all(|(name, at, ..)| name == "minecraft:ui.button.click" && at.is_none()));
        // Values on items: the same in both, under each mod's own name.
        for (expected, in_hand) in [(Some("1"), "0"), (Some("2"), "10"), (Some("3"), "20"), (None, "30")] {
            for (pos, p, name) in [(a, &one, "weld_test_kept:charge"), (b, &two, "hello_wasm:charge")] {
                p.inventory.lock().set_selected_item(ItemStack::with_count(&vanilla_items::FEATHER, 5));
                let hit = BlockHitResult { location: pos.get_center(), direction: Direction::Up, block_pos: pos, miss: false, inside: false, world_border_hit: false };
                let mut inv = InventoryAccess::new(Arc::clone(&p.inventory), InteractionHand::MainHand);
                if pos == a {
                    BLOCK_BEHAVIORS.get_behavior(depot).use_item_on(state, world, pos, p, InteractionHand::MainHand, &hit, &mut inv);
                } else {
                    packaged.use_item_on(state, world, pos, p, InteractionHand::MainHand, &hit, &mut inv);
                }
                let value = |stack: &ItemStack| super::super::values::of(stack, name).map(|v| String::from_utf8(v).unwrap());
                assert_eq!(value(store(pos).items().lock().get_item(5)).as_deref(), expected, "{name}");
                assert_eq!(value(p.inventory.lock().get_selected_item()).as_deref(), Some(in_hand), "{name}");
            }
        }
        for p in [&one, &two] {
            p.inventory.lock().set_selected_item(ItemStack::empty());
        }
        assert_eq!(look(a, &one), look(b, &two), "and nothing is left of them");
        // Pulling from the one above, at its own pace.
        for pos in [a, b] {
            store(pos.above()).items().lock().set_item(4, ItemStack::with_count(&vanilla_items::COAL, 32));
        }
        for tick in 0..14 {
            work_as(world, a, None);
            work_as(world, b, Some((owner, 3)));
            run_block_ticks(world);
            assert_eq!(look(a, &one), look(b, &two), "tick {tick}");
        }
        assert_eq!(store(b.above()).items().lock().get_item(4).count(), 32 - 4 * 3, "every fourth tick, three");

        // A button that takes from the hand.
        let def = reg.out.menus.iter().find(|m| m.layout.id.path == "crate").map(Arc::clone).expect("the crate's screen");
        let mut menu = menus::build(def, &two.inventory, 1, None, None, None, two.gameprofile.id());
        two.inventory.lock().set_selected_item(ItemStack::with_count(&vanilla_items::COAL, 40));
        assert!(menu.click_menu_button(0, &two));
        menu.on_tick(&two);
        assert!(two.inventory.lock().get_selected_item().is_empty(), "in the screen now");
        assert!(!owner.is_off());
    }

    /// A package's bag (9m-1): the button's hook changes the stack in the hand, and what it stows goes into another bag.
    #[test]
    fn a_packages_bag_is_written_after_its_hooks() {
        use steel_registry::item_stack::ItemStack;
        use steel_registry::vanilla_items::DIAMOND;

        use crate::mods::weld_api::entities::said_to;
        use crate::mods::weld_api::kept::bag::{self, Bag, Place};
        use crate::mods::weld_api::menus;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        let (t, player) = crate::mods::weld_api::asking::tests::field("wasm_bag");
        crate::mods::weld_api::saved::test_world(&t.world);
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let def: &'static bag::BagDef = Box::leak(Box::new(reg.out.bags.values().find(|b| b.own.is_some()).unwrap().clone()));
        let item = *reg.out.items.iter().find(|i| i.key.path == "tin_pouch").unwrap();
        {
            use crate::inventory::container::Container as _;
            let mut inventory = player.inventory.lock();
            inventory.items_mut().fill(ItemStack::empty());
            inventory.set_selected_slot(0);
            inventory.items_mut()[0] = ItemStack::with_count(item, 1);
            inventory.items_mut()[1] = ItemStack::with_count(&DIAMOND, 9);
            inventory.items_mut()[2] = bag::tests::new("pouch");
        }
        let menu = Arc::clone(&reg.out.menus[def.menu]);
        let held = Bag::new(def, item, &player, Place::Inventory(0));
        let mut menu = menus::build_over(menu, &player.inventory, 1, None, None, None, Some(held), player.gameprofile.id());
        menu.clicked(crate::inventory::click::Click::QuickMove { slot: 9 + 27 + 1 }, &player);
        let _ = said_to(&player);
        assert!(menu.still_valid(&player) && menu.click_menu_button(0, &player));
        menu.on_tick(&player);
        crate::mods::weld_api::happenings::settle();
        let at = |slot: usize| {
            use crate::inventory::container::Container as _;
            player.inventory.lock().items()[slot].clone()
        };
        let there = at(0).get(steel_registry::data_components::vanilla_components::CONTAINER).unwrap().items().iter().flatten().map(|t| t.count()).sum::<i32>();
        assert_eq!((there, said_to(&player)), (8, vec!["8 left, with 0 in it".to_owned()]));
        assert_eq!(bag::tests::held_by(&at(2)), 2, "stowed in the woven mod's pouch");
        drop(t);
    }

    /// A package's screen (8c-3): registered with the woven builder, its button and tick hooks run in the
    /// package on a copy of the slots that's put back after (`call_menu`).
    #[test]
    fn a_packages_screen_runs_its_hooks_in_the_package() {
        use steel_registry::item_stack::ItemStack;
        use steel_registry::vanilla_items::DIAMOND;

        use crate::inventory::container::Container as _;
        use crate::mods::weld_api::hooks::ModRef;
        use crate::mods::weld_api::menus;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        crate::behavior::init_behaviors();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let def = Arc::clone(&reg.out.menus[0]);
        assert_eq!(def.layout.id.to_string(), "hello_wasm:polisher");
        assert_eq!(def.menu_type.slot_count, 2 + 36);
        let fixture = crate::test_support::fresh_test_world("wasm_menu");
        let player = crate::test_support::TestPlayerBuilder::new(Arc::clone(&fixture.world), "Polisher", 1).build();
        let mut menu = menus::build(def, &player.inventory, 1, None, None, None, player.gameprofile.id());
        menus::test_put(&menu, 0, ItemStack::with_count(&DIAMOND, 3));
        assert!(menu.click_menu_button(0, &player));
        menu.on_tick(&player);
        assert_eq!(menus::test_data(&menu, 0), 59, "on_button set it to its max 60, then on_tick took one");
        menu.removed(&player);
        let inv = player.inventory.lock();
        let emeralds: i32 = (0..36).map(|i| inv.get_item(i)).filter(|s| s.item.key.to_string() == "minecraft:emerald").map(ItemStack::count).sum();
        assert_eq!(emeralds, 3, "polished in the package, put back, returned on close");
        assert!(!ModRef::of("hello_wasm").is_off());
    }

    /// A package's key hooks run in the package (8d-4): pressing gives an emerald and sets its HUD bar, which
    /// fits the element (a misfit would fail the hook and switch the mod off).
    #[test]
    fn a_packages_key_runs_its_hooks_in_the_package() {
        use steel_registry::item_stack::ItemStack;

        use crate::inventory::container::Container as _;
        use crate::mods::weld_api::hooks::ModRef;
        use crate::mods::weld_api::{hud, keys};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        crate::behavior::init_behaviors();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let key = Arc::clone(&reg.out.keys[0]);
        assert_eq!((key.id.to_string().as_str(), key.name.as_str(), key.default.as_str()), ("hello_wasm:wave", "Wave", "key.keyboard.g"));
        assert_eq!(reg.out.huds[0].layout.id.to_string(), "hello_wasm:wave_bar");
        *crate::mods::weld_api::lock(&hud::TEST_DEFS) = Some(Box::leak(std::mem::take(&mut reg.out.huds).into_boxed_slice()));
        let fixture = crate::test_support::fresh_test_world("wasm_key");
        let player = crate::test_support::TestPlayerBuilder::new(Arc::clone(&fixture.world), "Waver", 1).build();
        keys::run_def(&key, &player, keys::Event::Pressed);
        keys::run_def(&key, &player, keys::Event::Released);
        *crate::mods::weld_api::lock(&hud::TEST_DEFS) = None;
        let inv = player.inventory.lock();
        let emeralds: i32 = (0..36).map(|i| inv.get_item(i)).filter(|s| s.item.key.to_string() == "minecraft:emerald").map(ItemStack::count).sum();
        assert_eq!(emeralds, 1, "given in the package's on_pressed");
        assert!(!ModRef::of("hello_wasm").is_off(), "set and hide fit the bar");
    }

    /// A world tick's random ticks on a package's blocks run in one call at the flush, each seeing its block as it
    /// is then; one whose block changed since the pick is skipped (events.md, "Batched random ticks").
    #[test]
    fn a_packages_random_ticks_run_batched_at_the_flush() {
        use steel_registry::blocks::block_state_ext::BlockStateExt as _;
        use steel_registry::vanilla_blocks::{REDSTONE_LAMP, STONE};
        use steel_utils::types::UpdateFlags;
        use steel_utils::{BlockPos, ChunkPos};

        use crate::behavior::DefaultBlockBehavior;
        use crate::mods::weld_api::adapter::ModBlockBehavior;
        use crate::mods::weld_api::hooks::{BlockHooks, Hook, HookSet, ModRef, run_random_ticks};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        let on = HookSet { random_tick: Some(Hook::Wasm(0)), ..HookSet::default() };
        let adapter = ModBlockBehavior::new(Box::new(DefaultBlockBehavior::new(&REDSTONE_LAMP)), BlockHooks { owner: ModRef::of("hello_wasm"), on, keeps: false, holds: false, two_high: false });
        let fixture = crate::test_support::fresh_test_world("wasm_batched");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        // Three lit lamps; each sheds dust above it on a random tick.
        let lit = REDSTONE_LAMP.default_state().set_value(&steel_registry::blocks::properties::BlockStateProperties::LIT, true);
        let xs = [1, 5, 9];
        for x in xs {
            assert!(world.set_block(BlockPos::new(x, 64, 1), lit, UpdateFlags::UPDATE_NONE));
            adapter.random_tick(lit, world, BlockPos::new(x, 64, 1));
        }
        let dust = |x: i32| crate::test_support::dropped_items(world, BlockPos::new(x, 65, 1).get_center());
        assert!(xs.iter().all(|&x| dust(x).is_empty()), "nothing runs before the flush");
        // The third is replaced before the flush: skipped.
        assert!(world.set_block(BlockPos::new(9, 64, 1), STONE.default_state(), UpdateFlags::UPDATE_NONE));
        run_random_ticks(world);
        assert!(!dust(1).is_empty() && !dust(5).is_empty(), "both lamps' hooks ran");
        assert!(dust(9).is_empty(), "the replaced one was skipped");
        // The list is empty again: a second flush runs nothing.
        let before = dust(1).len();
        run_random_ticks(world);
        assert_eq!(dust(1).len(), before);
        assert!(!ModRef::of("hello_wasm").is_off());
    }

    /// What a random tick on a package's block costs, batched 1, 10 or 100 a world tick, with 1 and 3 threads
    /// (3 worlds) on the same mod (events.md part B, measurement 1 and "Batched random ticks"). Run at `opt-level = 3`, as the server ships:
    /// weld-dev's `opt-level = 1` makes wasmtime's calls about half as fast again. With `--ignored --nocapture`
    /// and `--config 'profile.weld-bench.inherits="weld-dev"' --config profile.weld-bench.opt-level=3
    /// --profile weld-bench`, which keeps weld-dev's build.
    #[test]
    #[ignore = "a measurement: run at opt-level 3 (see its comment)"]
    fn measure_a_random_tick_hook_call() {
        use std::time::Instant;

        use steel_registry::vanilla_blocks::REDSTONE_LAMP;
        use steel_utils::types::UpdateFlags;
        use steel_utils::{BlockPos, ChunkPos};

        use crate::behavior::DefaultBlockBehavior;
        use crate::mods::weld_api::adapter::ModBlockBehavior;
        use crate::mods::weld_api::hooks::{BlockHooks, Hook, HookSet, ModRef};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        let block = |hook: Hook<_>| {
            let on = HookSet { random_tick: Some(hook), ..HookSet::default() };
            Arc::new(ModBlockBehavior::new(Box::new(DefaultBlockBehavior::new(&REDSTONE_LAMP)), BlockHooks { owner: ModRef::of("hello_wasm"), on, keeps: false, holds: false, two_high: false }))
        };
        // The package's hook reads the state and a property (two calls back into the server); the native one is
        // empty, so it shows what the lock, the timing and the re-read cost on their own.
        let empty: crate::mods::weld_api::hooks::TickHook = Arc::new(|_| {});
        let kinds = [("WebAssembly", block(Hook::Wasm(0))), ("native, empty", block(Hook::Native(empty)))];
        let fixture = crate::test_support::fresh_test_world("wasm_measure");
        let world = Arc::clone(&fixture.world);
        crate::test_support::insert_ready_full_chunk(&world, ChunkPos::new(0, 0));
        let pos = BlockPos::new(1, 64, 1);
        let lamp = REDSTONE_LAMP.default_state();
        assert!(world.set_block(pos, lamp, UpdateFlags::UPDATE_NONE));
        // Random ticks in world ticks of `batch` picks each (the package's are batched, the native one's run at once).
        const TICKS: u32 = 20_000;
        let runs = kinds.iter().flat_map(|k| [1, 10, 100].into_iter().flat_map(move |b| [(k, b, 1), (k, b, 3)]));
        for ((kind, adapter), batch, threads) in runs {
            let start = Instant::now();
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    let (adapter, world) = (Arc::clone(adapter), Arc::clone(&world));
                    std::thread::spawn(move || {
                        for _ in 0..TICKS / batch {
                            for _ in 0..batch {
                                adapter.random_tick(lamp, &world, pos);
                            }
                            crate::mods::weld_api::hooks::run_random_ticks(&world);
                        }
                    })
                })
                .collect();
            for h in handles {
                h.join().unwrap();
            }
            let each = start.elapsed().as_secs_f64() * 1e6 / f64::from(TICKS);
            println!("weld: {kind}, {batch} a world tick, {threads} thread(s): {each:.2} µs per random tick, as each thread sees it");
        }
        assert!(!ModRef::of("hello_wasm").is_off());
    }

    /// What each part of a call into a package costs (step10.md §2), as `hooks::tests::call_parts_timing`.
    #[test]
    #[ignore = "a measurement"]
    fn package_parts_timing() {
        use crate::mods::weld_api::hooks::{Limits, ModRef, Pos, State as BlockView};
        use steel_registry::vanilla_blocks::REDSTONE_LAMP;

        let _serial = one_at_a_time();
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        if !load_test_package(&mut reg) {
            return;
        }
        let owner = ModRef::of("hello_wasm");
        let fixture = crate::test_support::fresh_test_world("wasm_parts");
        let world = &fixture.world;
        // Each part many times inside one call into the mod; the limit is only looked at after.
        let time = |what: &str, n: u32, f: &mut dyn FnMut(&mut Live)| {
            let limits = Limits { budget: Duration::from_secs(60), limit: Duration::from_secs(60), ticks: 1000 };
            let mut runs: Vec<f64> = (0..7)
                .map(|_| {
                    owner
                        .enter("measure", limits, |live| {
                            let live = live.unwrap();
                            let start = std::time::Instant::now();
                            (0..n).for_each(|_| f(live));
                            Ok(start.elapsed().as_nanos() as f64 / f64::from(n))
                        })
                        .unwrap()
                })
                .collect();
            runs.sort_by(f64::total_cmp);
            println!("package part: {what}: {:.1} ns", runs[3]);
        };
        let tick = |block: steel_registry::blocks::BlockRef| TickCall {
            world: Arc::clone(world),
            owner: "hello_wasm",
            pos: Pos { x: 1, y: 64, z: 1 },
            state: BlockView { state: block.default_state() },
            kept: None,
        };
        time("a context lent and taken back", 1_000_000, &mut |live| {
            let state = live.store.data_mut();
            let lent = state.lend(tick(&REDSTONE_LAMP));
            state.table.delete(lent).unwrap();
        });
        time("the log's two pipes", 1_000_000, &mut |live| {
            let state = live.store.data();
            state.stdout.start_call();
            state.stderr.start_call();
            state.stdout.end_call();
            state.stderr.end_call();
        });
        time("the deadline", 1_000_000, &mut |live| live.set_deadline(Duration::from_secs(60)));
        time("the smallest call", 100_000, &mut |live| drop(call_apply_settings(Some(live), Vec::new()).unwrap()));
        // It asks for the state and one of its properties, and gives the state back: three crossings.
        time("call-tick, a handler that reads a property", 50_000, &mut |live| {
            let ((), _): ((), TickCall) = call_hook(Some(live), "call-tick", tick(&REDSTONE_LAMP), |c| (0u32, true, c)).unwrap();
        });
    }

    #[test]
    fn a_hook_that_never_returns_is_stopped_at_the_limit() {
        use steel_registry::item_stack::ItemStack;
        use steel_registry::vanilla_items;

        use crate::behavior::BlockLootContext;
        use crate::mods::weld_api::hooks::ModRef;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("failing_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("failing_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let owner = ModRef::of("failing_wasm");
        assert!(owner.has_instance());
        // loop_block's on_drops loops forever: its behaviour as the server builds it from the registration
        let (_, block, make) = super::super::block_behaviors_with_adapter(&mut reg)
            .into_iter()
            .find(|(_, b, _)| b.key.to_string() == "failing_wasm:loop_block")
            .expect("loop_block registered");
        let adapter = make(block);
        // (the test registry isn't the global one, so the hook is given stone's state; it doesn't read it)
        let stone = &steel_registry::vanilla_blocks::STONE;
        let fixture = crate::test_support::fresh_test_world("wasm_loop");
        let tool = ItemStack::new(&vanilla_items::IRON_PICKAXE);
        let context = BlockLootContext::new(&fixture.world, steel_utils::BlockPos::new(0, 64, 0)).with_tool(&tool);
        let started = std::time::Instant::now();
        let drops = adapter.get_drops(stone.default_state(), &context);
        let took = started.elapsed();
        // Stopped at tick_limit_ms (1 s by default), not after: the block falls back to its own drops.
        // (the epochs follow the clock, so not much past it: a sleep-counting clock gave ~1.2 s on Windows)
        assert!(took >= Duration::from_millis(900) && took < Duration::from_millis(1150), "{took:?}");
        assert!(drops.is_some(), "the base drops, as for a mod that is switched off");
        assert!(owner.is_off(), "the mod failed and is switched off");
        assert!(!owner.has_instance(), "its instance is dropped");
    }

    /// Parity (6e): a `mode = "api"` mod built as a package registers exactly what its woven form did: the same
    /// blocks and items, in the same order, with the same names, looks and block settings (so the same bundle).
    #[test]
    fn the_ruby_mod_registers_the_same_content_in_both_forms() {
        let _serial = one_at_a_time();
        let Some(bytes) = test_package("example_gems.weld") else { return };
        crate::bootstrap::init_globals();
        let woven: Vec<_> = crate::mods::weld_api::registered()
            .expect("woven registration ran")
            .client
            .iter()
            .filter(|e| e.id.namespace == "example_gems")
            .cloned()
            .collect();
        assert!(woven.len() >= 5, "the woven ruby mod registered its content: {woven:?}");
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("example_gems.weld", &bytes).unwrap()], &["weld_api"]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!(reg.out.client, woven, "the package's content list is the woven one's");
        assert_eq!(reg.out.migrations.renames.len(), 1, "the rename replayed");
        assert_eq!(reg.out.migrations.defaults.len(), 1, "the new property's default replayed");
    }

    /// Ore Pieces as packages (with Example Gems, whose ruby ore it gives a piece too): the same pieces, models
    /// and changed ores as woven.
    #[test]
    fn ore_pieces_does_the_same_in_both_forms() {
        let _serial = one_at_a_time();
        let (Some(gems), Some(pieces)) = (test_package("example_gems.weld"), test_package("ore_pieces.weld")) else { return };
        crate::bootstrap::init_globals();
        let woven = crate::mods::weld_api::registered().expect("woven registration ran");
        let ours = |client: &[super::super::ClientEntry]| client.iter().filter(|e| e.id.namespace == "ore_pieces").cloned().collect::<Vec<_>>();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        let packages = vec![read_package("example_gems.weld", &gems).unwrap(), read_package("ore_pieces.weld", &pieces).unwrap()];
        load_packages(&mut reg, packages, &["weld_api"]);
        super::super::data_and_late_pass(&mut reg, &["weld_api"]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!(ours(&reg.out.client), ours(&woven.client), "the same pieces, in the same order, with the same models");
        let changed = |m: &std::collections::HashMap<usize, super::super::loot::Declared>| {
            let mut ids: Vec<usize> = m.keys().copied().collect();
            ids.sort_unstable();
            ids
        };
        // the woven registration also has Weld's own test changes (two deepslate ores, both ores here too)
        assert_eq!(changed(&reg.out.changed), changed(&woven.changed), "the same vanilla ores changed");
    }

    #[test]
    fn a_package_built_for_0_1_0_still_loads() {
        // tests/packages/old: hello_wasm as it was built at v0.2.1, against weld_api 0.1.0
        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm_0.1.0.weld") else { return };
        let package = read_package("hello_wasm_0.1.0.weld", &bytes).expect("the old package reads");
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![package], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!(reg.out.packages[0].api_version, "0.1.0");
        assert_eq!(reg.out.blocks[0].key.to_string(), "hello_wasm:glow_block");
    }

    /// hello_wasm's game event handlers (each its event's number 0): glowstone can't be broken, a broken sea
    /// lantern leaves dust, joining gives bread, leaving leaves dust.
    #[test]
    fn a_packages_event_handlers_run() {
        use steel_registry::vanilla_blocks::{GLOWSTONE, SEA_LANTERN, STONE};
        use steel_utils::{BlockPos, ChunkPos};

        use crate::inventory::container::Container as _;
        use crate::mods::weld_api::events::Events;
        use crate::mods::weld_api::hooks::{Hook, ModRef};
        use crate::test_support::TestPlayerBuilder;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!(reg.events.block_break.len(), 1, "the package registered its handlers");
        let owner = ModRef::of("hello_wasm");
        let events = Events {
            block_break: vec![(owner, Hook::Wasm(0))],
            block_broken: vec![(owner, Hook::Wasm(0))],
            block_placed: vec![(owner, Hook::Wasm(0))],
            player_joined: vec![(owner, Hook::Wasm(0))],
            player_left: vec![(owner, Hook::Wasm(0))],
            ..Events::default()
        };
        let fixture = crate::test_support::fresh_test_world("wasm_events");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let player = TestPlayerBuilder::new(Arc::clone(world), "EventTester", 4104).build();
        let pos = BlockPos::new(2, 64, 2);
        assert!(!events.block_break(&player, pos, GLOWSTONE.default_state()), "glowstone is kept");
        assert!(events.block_break(&player, pos, STONE.default_state()));
        events.block_broken(&player, world, pos, SEA_LANTERN.default_state());
        assert!(!crate::test_support::dropped_items(world, pos.get_center()).is_empty(), "the broken sea lantern's dust");
        events.block_placed(&player, world, pos, SEA_LANTERN.default_state());
        events.player_joined(&player, world);
        let bread: i32 = player.inventory.lock().items().iter().filter(|s| s.item().key.path == "bread").map(|s| s.count).sum();
        assert_eq!(bread, 1, "joining gives a loaf");
        events.player_left(&player, world);
        assert!(!owner.is_off());
    }

    /// hello_wasm's step 9b handlers, as WebAssembly: a broken sea lantern breaks the one on it as the player
    /// (its own handler runs again for that break, without a deadlock, and doesn't queue more), a glowstone use is
    /// cancelled and its gift dropped, a chat line is filtered, a respawn kit is given, a fall does no harm.
    #[test]
    fn a_packages_saved_data_reaches_the_server() {
        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let events = std::mem::take(&mut reg.events);
        let fixture = crate::test_support::fresh_test_world("wasm_saved_9c");
        let world = &fixture.world;
        let player = crate::test_support::TestPlayerBuilder::new(Arc::clone(world), "Saver", 4106).build();
        world.players.insert(Arc::clone(&player));
        super::super::saved::test_world(world);
        events.player_joined(&player, world);
        events.player_joined(&player, world);
        use super::super::saved::{Slot, read};
        let me = Slot::Player(world.domain().to_owned(), player.gameprofile.id());
        assert_eq!(read(&me, "hello_wasm:visits").as_deref(), Some(&b"2"[..]), "JSON, as a native mod writes it");
        assert_eq!(read(&Slot::World(world.key.to_string()), "hello_wasm:joins").as_deref(), Some(&b"2"[..]));
        // Block data: a placed sea lantern is marked, and the mark goes with it.
        super::super::saved::tests::in_use(world);
        let lantern = steel_registry::vanilla_blocks::SEA_LANTERN.default_state();
        let at = steel_utils::BlockPos::new(4, 64, 4);
        world.set_block(at, lantern, steel_utils::types::UpdateFlags::UPDATE_ALL);
        events.block_placed(&player, world, at, lantern);
        let mark = Slot::Block(world.key.to_string(), 4, 64, 4);
        assert_eq!(read(&mark, "hello_wasm:marked").as_deref(), Some(&b"true"[..]));
        world.set_block(at, steel_registry::vanilla_blocks::AIR.default_state(), steel_utils::types::UpdateFlags::UPDATE_ALL);
        assert_eq!(read(&mark, "hello_wasm:marked"), None);
        super::super::saved::forget_player(player.gameprofile.id());
    }

    /// 9h-4: a package's advancement files, and its code that gives, asks, takes and hears of them.
    #[test]
    fn a_packages_advancements_work() {
        use crate::inventory::container::Container as _;
        use crate::mods::weld_api::advancements::tests::{done, ticks};
        use crate::mods::weld_api::commands::tests::Test;
        use crate::mods::weld_api::data;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        let files = data::files(&mut reg, &[]);
        reg.errors.clear();
        data::advancements::apply(&mut reg, &files);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!(reg.out.advancements.all.iter().map(|a| a.key().to_string()).collect::<Vec<_>>(), ["hello_wasm:medal"]);
        assert_eq!(reg.out.advancements.listeners.len(), 1, "only the one playing can meet");

        let events = std::mem::take(&mut reg.events);
        drop(reg);
        let t = Test::new("wasm_advancements", Vec::new(), &[]).unwrap();
        crate::test_support::insert_ready_full_chunk(&t.fixture.world, steel_utils::ChunkPos::new(0, 0));
        let player = t.join(4106, "Medallist");
        crate::mods::weld_api::saved::test_world(&t.fixture.world);
        let _events = crate::mods::weld_api::events::set_test_events(events);
        crate::mods::weld_api::events_ii::EntityView::player(&player).award("minecraft:story/root");
        ticks(&player, 6);
        assert!(!done(&player, "minecraft:story/root"), "taken again by its code");
        assert!(done(&player, "minecraft:story/mine_stone") && done(&player, "minecraft:story/smelt_iron"));
        let cookies: i32 = player.inventory.lock().items().iter().filter(|s| s.item().key.path == "cookie").map(|s| s.count).sum();
        assert_eq!(cookies, 3, "told of each once");
        crate::mods::weld_api::advancements::leave(&player);
    }

    #[test]
    fn a_packages_features_are_generated() {
        use steel_registry::RegistryExt as _;
        use steel_utils::Identifier;

        use crate::mods::weld_api::{biomes, data, features};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        let files = data::files(&mut reg, &[]);
        features::apply(&mut reg, &files);
        biomes::apply(&mut reg, &files);
        reg.resolve_tags(false);
        biomes::place(&mut reg, false);
        reg.resolve_tags(false);
        biomes::place(&mut reg, true);
        crate::mods::weld_api::dimensions::apply(&mut reg);
        features::biomes(&mut reg);
        assert!(reg.errors.iter().all(|e| !e.contains("generate") && !e.contains("worldgen")), "{:?}", reg.errors);
        let plains = reg.registry.biomes.id_from_key(&Identifier::vanilla_static("plains")).unwrap();
        let allowed = |name: &str| reg.out.features.allowed(plains, &name.parse().unwrap());
        assert_eq!((allowed("hello_wasm:tin"), allowed("hello_wasm:lamp_post"), allowed("minecraft:ore_dirt")), (Some(true), Some(true), Some(false)));

        // Its dimension (step 9j-4), as its calls say.
        let isles = reg.out.dimensions.first().expect("the package's dimension");
        assert_eq!((isles.key.to_string().as_str(), isles.land), ("hello_wasm:tin_isles", crate::mods::weld_api::dimensions::Land::End));
        assert!(isles.kind.water_evaporates && isles.kind.respawn_anchor_works && isles.kind.coordinate_scale == 2.0 && isles.kind.ambient_light == 0.2);
        assert_eq!(isles.kind.timelines, Some("hello_wasm:tin_isles"), "always day");
        assert!(isles.ground.is_some());
        assert_eq!(isles.portal.as_ref().map(|p| p.block.key.to_string()).as_deref(), Some("hello_wasm:tin_isles_portal"));
        // Its biome (step 9j), said in calls, a file and a rename.
        assert!(reg.errors.iter().all(|e| !e.contains("biome")), "{:?}", reg.errors);
        let meadow = reg.registry.biomes.by_key(&"hello_wasm:tin_meadow".parse().unwrap()).expect("the package's biome");
        let effects = &meadow.effects;
        assert_eq!((meadow.temperature, meadow.downfall, effects.fog_color, effects.water_color), (0.0, 0.9, 0x44_55_66, 0x11_22_33));
        assert!(reg.registry.biomes.by_key(&"hello_wasm:old_meadow".parse().unwrap()).is_some_and(|b| std::ptr::eq(b, meadow)));
        assert!(meadow.features[features::Step::VegetalDecoration as usize].iter().any(|f| f.path == "lamp_post"));
        assert!(!meadow.features.iter().flatten().any(|f| f.path == "ore_coal_upper"));
        assert_eq!(reg.out.places.overworld.biomes().count(), 1);
        assert!(format!("{:?}", reg.out.biomes.made[0]).contains("ground: Some(Ground"), "its own ground");

        reg.errors.clear();
        crate::mods::weld_api::structures::apply(&mut reg, &files);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let made = &reg.out.structures.generators;
        let of = |set: &str| made.sets.as_ref().unwrap().iter().find(|(k, _)| k.to_string() == set).map(|(_, s)| s.structures.iter().map(|e| e.structure.to_string()).collect::<Vec<_>>());
        assert_eq!(of("hello_wasm:hut").as_deref(), Some(&["hello_wasm:hut".to_owned()][..]));
        assert_eq!(of("minecraft:swamp_huts").as_deref(), Some(&["hello_wasm:hut".to_owned()][..]), "in the place of the witch's");
        assert!(made.pools.iter().any(|p| p.key.path == "village/plains/houses"));
        let tin = reg.registry.placed_features.by_key(&"hello_wasm:tin".parse().unwrap()).expect("the ore");
        let text = format!("{:?}", tin.data);
        assert!(text.contains("RarityFilter { chance: 2 }") && text.contains("Uniform"), "{text}");
    }

    #[test]
    fn a_packages_enchantment_and_its_code_work() {
        use steel_registry::equipment::EquipmentSlot;
        use steel_registry::item_stack::ItemStack;
        use steel_registry::{RegistryExt as _, vanilla_items};
        use steel_utils::Identifier;

        use crate::entity::LivingEntity as _;
        use crate::inventory::equipment::EntityEquipment as _;
        use crate::mods::weld_api::data;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        let files = data::files(&mut reg, &[]);
        data::entries::apply(&mut reg, &files);
        reg.resolve_tags(true);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let echo = |n| reg.registry.enchantments.by_key(&Identifier::new_static("hello_wasm", n));
        let found = echo("echo").expect("from the package's data file");
        assert_eq!((found.max_level, found.effects.damage.len()), (2, 1));
        assert!(echo("old_echo").is_some_and(|old| std::ptr::eq(old, found)), "its old name");
        // without the file, the code has nothing to work for
        let mut registry = Registry::new_vanilla();
        let mut bare = Registrar::new(&mut registry);
        load_packages(&mut bare, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        data::entries::apply(&mut bare, &[]);
        assert!(bare.errors.iter().any(|e| e.contains("there's no enchantment \"hello_wasm:echo\"")), "{:?}", bare.errors);

        // and code for one of vanilla's: a health point for each level of unbreaking
        let events = std::mem::take(&mut reg.events);
        let fixture = crate::test_support::fresh_test_world("wasm_enchantment");
        crate::mods::weld_api::saved::test_world(&fixture.world);
        crate::test_support::insert_ready_full_chunk(&fixture.world, steel_utils::ChunkPos::new(0, 0));
        let player = crate::test_support::TestPlayerBuilder::new(Arc::clone(&fixture.world), "Enchanter", 4502).uuid(uuid::Uuid::from_u128(4502)).build();
        fixture.world.players.insert(Arc::clone(&player));
        player.set_health(10.0);
        let broken = || events.block_broken(&player, &fixture.world, steel_utils::BlockPos::new(2, 64, 2), steel_registry::vanilla_blocks::STONE.default_state());
        broken();
        assert!((player.get_health() - 10.0).abs() < 1e-4);
        let mut pick = ItemStack::new(&vanilla_items::DIAMOND_PICKAXE);
        pick.upgrade_enchantment(Identifier::vanilla_static("unbreaking"), 3);
        player.inventory.lock().set(EquipmentSlot::MainHand, pick);
        broken();
        assert!((player.get_health() - 13.0).abs() < 1e-4, "{}", player.get_health());
    }

    #[test]
    fn a_packages_9b_handlers_run() {
        use steel_registry::blocks::block_state_ext::BlockStateExt as _;
        use steel_registry::vanilla_blocks::{GLOWSTONE, SEA_LANTERN, STONE};
        use steel_utils::types::{GameType, InteractionHand, UpdateFlags};
        use steel_utils::{BlockPos, ChunkPos, Direction};

        use crate::entity::LivingEntity as _;
        use crate::inventory::container::Container as _;
        use crate::mods::weld_api::events::set_test_events;
        use crate::mods::weld_api::events_ii::UseVerdict;
        use crate::test_support::TestPlayerBuilder;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let events = std::mem::take(&mut reg.events);
        assert_eq!((events.block_use.len(), events.chat.len(), events.player_respawned.len(), events.entity_damage.len()), (1, 1, 1, 1));
        let fixture = crate::test_support::fresh_test_world("wasm_events_9b");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let player = TestPlayerBuilder::new(Arc::clone(world), "EventTester", 4105).build();
        player.set_game_mode(GameType::Survival);
        player.set_client_loaded(true);
        let bread = || -> i32 { player.inventory.lock().items().iter().filter(|s| s.item().key.path == "bread").map(|s| s.count).sum() };

        let (low, high) = (BlockPos::new(2, 64, 2), BlockPos::new(2, 65, 2));
        for pos in [low, high] {
            world.set_block(pos, SEA_LANTERN.default_state(), UpdateFlags::UPDATE_ALL);
        }
        let use_on = Some((low, Direction::Up, GLOWSTONE.default_state()));
        assert_eq!(events.use_event(&events.block_use, "on_block_use", &player, world, InteractionHand::MainHand, use_on, None), UseVerdict::Cancel);
        assert_eq!(bread(), 0, "a cancelled use's gift is dropped");
        assert!(events.chat_event(&player, "hello"));
        assert!(!events.chat_event(&player, "a secret"));

        let events = set_test_events(events);
        let ev = crate::mods::weld_api::events::events().unwrap();
        world.set_block(low, STONE.default_state(), UpdateFlags::UPDATE_ALL);
        ev.block_broken(&player, world, low, SEA_LANTERN.default_state());
        assert!(!world.get_block_state(high).is_air(), "queued, not yet broken");
        crate::mods::weld_api::events_ii::player_tick(&player);
        assert!(world.get_block_state(high).is_air(), "the stacked lantern broke at the player's tick");
        crate::mods::weld_api::events_ii::player_tick(&player);

        #[derive(Debug)]
        enum Kind {
            Death,
        }
        crate::mods::weld_api::events_ii::player_respawned(&(), &(), &(), &(), &(), &Kind::Death, &&player, &mut ());
        assert_eq!(bread(), 1, "the respawn kit");
        // In another dimension than a tick ago (step 9j-6).
        crate::mods::weld_api::dimensions::went::changed(&player, world, &steel_utils::Identifier::vanilla_static("the_nether"));
        let maps: i32 = (0..36).map(|n| player.inventory.lock().get_item(n).clone()).filter(|s| s.is(&steel_registry::vanilla_items::MAP)).map(|s| s.count).sum();
        assert_eq!(maps, 2, "a map from on_dimension_changed");
        // Values on items, and wear (step 9k-1).
        {
            world.players.insert(Arc::clone(&player));
            super::super::saved::test_world(world);
            use steel_registry::item_stack::ItemStack;
            use steel_registry::vanilla_items::{CLOCK, COMPASS, SHEARS};

            use crate::entity::Entity as _;
            let value = |stack: &ItemStack| super::super::values::of(stack, "hello_wasm:charge").map(|v| String::from_utf8(v).unwrap());
            player.inventory.lock().set_selected_item(ItemStack::with_count(&CLOCK, 2));
            player.inventory.lock().set_offhand_item(ItemStack::new(&SHEARS));
            for n in ["1", "2"] {
                assert_eq!(ev.use_event(&ev.item_use, "on_item_use", &player, world, InteractionHand::MainHand, None, None), UseVerdict::Pass);
                assert_eq!(value(player.inventory.lock().get_selected_item()).as_deref(), Some(n));
            }
            assert_eq!(player.inventory.lock().get_offhand_item().get_damage_value(), 6, "worn twice by three");
            let compasses: Vec<_> = (0..36).map(|n| player.inventory.lock().get_item(n).clone()).filter(|s| s.is(&COMPASS)).filter_map(|s| value(&s)).collect();
            assert_eq!(compasses, ["100", "200"], "each its own value, so they don't stack");
            let sticks = crate::test_support::dropped_items(world, player.position());
            assert_eq!(sticks.len(), 2, "dropped at the player");
        }
        let health = player.get_health();
        let fall = crate::entity::damage::DamageSource::environment(&steel_registry::vanilla_damage_types::FALL);
        player.hurt_server(world, &fall, 6.0);
        assert!((player.get_health() - health).abs() < 1e-4, "no fall damage");
        drop(events);
    }

    /// hello_wasm's `on_loot` (its loot handler 0): gravel also drops a glowstone dust; stacks it doesn't touch
    /// come back as they were.
    #[test]
    fn a_packages_loot_handler_changes_the_roll() {
        use steel_registry::item_stack::ItemStack;
        use steel_registry::vanilla_items;
        use steel_utils::Identifier;
        use steel_utils::random::RandomSource;
        use steel_utils::random::legacy_random::LegacyRandom;

        use crate::loot::LootContext;
        use crate::mods::weld_api::hooks::{Hook, ModRef};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!(reg.events.loot.len(), 1);
        let _handlers = crate::mods::weld_api::events::set_test_loot(vec![(ModRef::of("hello_wasm"), Hook::Wasm(0))]);
        let mut sword = ItemStack::new(&vanilla_items::DIAMOND_SWORD);
        sword.set_enchantments(&[(Identifier::vanilla("sharpness".to_owned()), 3)], false);
        let mut items = vec![sword.clone()];
        let mut rng = RandomSource::Legacy(LegacyRandom::from_seed(1));
        let mut ctx = LootContext::new(&mut rng);
        crate::mods::weld_api::loot_event::fire(&Identifier::vanilla("blocks/gravel".to_owned()), &mut items, &mut ctx);
        assert_eq!(items.len(), 2, "{items:?}");
        assert_eq!(items[0], sword, "the untouched sword keeps its enchantment");
        assert_eq!(items[1].item.key.to_string(), "minecraft:glowstone_dust");
        assert!(!ModRef::of("hello_wasm").is_off());
    }

    /// hello_wasm's `blocks().each` (step 7d): in the late pass it registers an item (numbered after its
    /// `register` items), tags it, and changes emerald ore's drops to keep them and add the item.
    #[test]
    fn a_packages_each_changes_another_blocks_drops() {
        use steel_registry::RegistryEntry as _;
        use steel_registry::vanilla_blocks::EMERALD_ORE;

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm.weld", &bytes).unwrap()], &[]);
        let items_before = reg.out.items.len();
        super::super::changes::run_late(&mut reg);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!(reg.out.items.len(), items_before + 1, "the shard");
        assert_eq!(reg.out.items.last().unwrap().key.to_string(), "hello_wasm:emerald_shard");
        let changed = reg.out.changed.get(&EMERALD_ORE.id()).expect("emerald ore's drops changed");
        assert!(!changed.loot().uses_current(), "current() was replaced by the drops so far");
        let (mut items, mut blocks, mut itself) = (Vec::new(), Vec::new(), false);
        changed.loot().names(&mut items, &mut blocks, &mut itself);
        assert_eq!(items, ["hello_wasm:emerald_shard"]);
        assert_eq!(blocks, ["minecraft:emerald_ore"], "vanilla's own drops, kept");
        assert!(!crate::mods::weld_api::hooks::ModRef::of("hello_wasm").is_off());
    }

    #[test]
    fn a_package_built_for_0_1_2_runs_its_random_ticks_one_by_one() {
        // tests/packages/old: hello_wasm as it was built at v0.2.5, against weld_api 0.1.2: no `call-random-ticks`,
        // so the flush runs each through `call-tick`.
        use steel_registry::blocks::block_state_ext::BlockStateExt as _;
        use steel_registry::blocks::properties::BlockStateProperties;
        use steel_registry::vanilla_blocks::REDSTONE_LAMP;
        use steel_utils::types::UpdateFlags;
        use steel_utils::{BlockPos, ChunkPos};

        use crate::behavior::DefaultBlockBehavior;
        use crate::mods::weld_api::adapter::ModBlockBehavior;
        use crate::mods::weld_api::hooks::{BlockHooks, Hook, HookSet, ModRef, run_random_ticks};

        let _serial = one_at_a_time();
        let Some(bytes) = test_package("hello_wasm_0.1.2.weld") else { return };
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        load_packages(&mut reg, vec![read_package("hello_wasm_0.1.2.weld", &bytes).unwrap()], &[]);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        assert_eq!(reg.out.packages[0].api_version, "0.1.2");
        let on = HookSet { random_tick: Some(Hook::Wasm(0)), ..HookSet::default() };
        let adapter = ModBlockBehavior::new(Box::new(DefaultBlockBehavior::new(&REDSTONE_LAMP)), BlockHooks { owner: ModRef::of("hello_wasm"), on, keeps: false, holds: false, two_high: false });
        let fixture = crate::test_support::fresh_test_world("wasm_batched_old");
        let world = &fixture.world;
        crate::test_support::insert_ready_full_chunk(world, ChunkPos::new(0, 0));
        let lit = REDSTONE_LAMP.default_state().set_value(&BlockStateProperties::LIT, true);
        for x in [2, 6] {
            assert!(world.set_block(BlockPos::new(x, 64, 2), lit, UpdateFlags::UPDATE_NONE));
            adapter.random_tick(lit, world, BlockPos::new(x, 64, 2));
        }
        run_random_ticks(world);
        for x in [2, 6] {
            assert!(!crate::test_support::dropped_items(world, BlockPos::new(x, 65, 2).get_center()).is_empty(), "lamp at x {x}");
        }
        assert!(!ModRef::of("hello_wasm").is_off());
    }

    #[test]
    fn a_package_that_panics_or_waits_is_handled() {
        let _serial = one_at_a_time();
        let Some(bytes) = test_package("bad_wasm.weld") else { return };
        let package = read_package("bad_wasm.weld", &bytes).expect("the test package reads");
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        let started = std::time::Instant::now();
        load_packages(&mut reg, vec![package], &[]);
        // It sleeps for 10 s before panicking: waiting returns at once, the panic names the mod.
        assert!(started.elapsed() < Duration::from_secs(5), "the sleep was not stubbed");
        assert_eq!(reg.errors.len(), 1, "{:?}", reg.errors);
        assert!(reg.errors[0].starts_with("mod `bad_wasm`: (package bad_wasm.weld) `register` failed:"), "{:?}", reg.errors);
        assert!(reg.errors[0].contains("on purpose"), "{:?}", reg.errors);
        assert!(!super::super::hooks::ModRef::of("bad_wasm").has_instance(), "a failed register keeps nothing");
    }
}
