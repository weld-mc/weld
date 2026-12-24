//! Weld API (SteelMC): what mods build on.
//!
//! - `steel_utils::weld` (see `insert/`): the decode scope, for save safety.
//! - `steel_registry::weld`: the registration hook. A mod with `register = true` in its `mod.toml` has a
//!   `pub fn register(reg: &mut Registrar)`; Weld calls them in load order while the registry is built,
//!   after every vanilla block and item and before the registry is frozen (design, phase 2 §1).
//!
//! ```ignore
//! pub fn register(reg: &mut Registrar) {
//!     let ore = reg.block("ruby_ore")
//!         .copy_of("minecraft:diamond_ore")      // start from a vanilla block's settings
//!         .looks_like("minecraft:redstone_ore")  // what vanilla clients are shown
//!         .strength(4.0)
//!         .mined_with(Tool::Pickaxe, Tier::Iron)  // how it's mined (tags, tier, speed)
//!         .drops(Loot::ore("example_gems:ruby"))  // what it drops (see `loot`)
//!         .register();
//!     reg.block_item(ore);
//!     reg.item("ruby").copy_of("minecraft:diamond").looks_like("minecraft:emerald").register();
//!     reg.block_behavior(ore, |block| Box::new(MyOreBehavior { block }));   // optional
//! }
//! ```
//!
//! Behaviours: a modded block behaves as a plain block (SteelMC's `DefaultBlockBehavior`: placed in its
//! default state, nothing else) unless it asks for `vanilla_behavior()` (that of the block it copies) or its
//! mod gives one with `block_behavior` (native mods); `copy_of` copies settings, not behaviour. Either way
//! it's wrapped in Weld's adapter (`adapter`), which decides its drops. A block item
//! gets vanilla's `BlockItem` (so it can be placed), an item `DefaultItemBehavior`; `item_behavior` replaces
//! either.
//!
//! Drops: only what `.drops(...)` declares (`copy_of` doesn't copy them); a block without it drops nothing,
//! with a warning at startup.
//!
//! Mistakes (an unknown `copy_of`, a name used twice, too many block states, a panic) are collected,
//! not stopped at one by one: after every mod has run, the server stops with the whole list, each
//! naming its mod.

use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, OnceLock};

use steel_registry::blocks::behavior::BlockConfig;
use steel_registry::blocks::{Block, BlockRef};
use steel_registry::data_components::vanilla_components::{ITEM_MODEL, ITEM_NAME};
use steel_registry::items::{Item, ItemRef};
use steel_registry::sound_types::SoundType;
use steel_registry::weld_names::Of;
use steel_registry::{Registry, RegistryEntry, RegistryExt, TaggedRegistryExt};
use steel_utils::Identifier;
use text_components::TextComponent;

mod block_kinds;
pub mod asking;
mod asking_model;
pub mod gear;
use gear::Gear;
use loot::{Tier, Tool};
pub mod recipe_kinds;
pub mod thrown;
mod ride;
mod recipe_model;
mod crops;
pub mod carried;
pub mod searches;
pub mod seen;
pub mod block_set;
mod set_model;
mod woodwork;
pub use woodwork::strip;
mod block_states;
mod own_states;
mod compiled;
mod seats;
pub mod bundle;
pub mod client_check;
pub mod commands;
pub(crate) use commands::{add_mod_commands, mod_commands_built};
pub mod companion;
pub mod adapter;
pub mod advancements;
pub mod attributes;
pub mod biomes;
pub mod dimensions;
mod biome_command;
pub mod content;
pub mod changes;
pub mod data;
pub mod effects;
#[cfg(test)]
mod effects_tests;
pub mod enchantment_code;
pub mod entities;
pub mod events;
pub mod features;
pub mod events_ii;
pub mod happenings;
pub mod loot_event;
pub mod hooks;
pub mod hud;
pub mod kept;
pub mod keys;
pub mod messages;
pub mod structures;
pub mod state;
pub mod load;
pub mod loot;
pub mod menus;
pub mod migrate;
pub(crate) mod mob_animation;
pub(crate) mod mob_code;
pub(crate) mod spawning;
pub(crate) mod mob_model;
pub mod mobs;
#[cfg(test)]
mod names_tests;
pub mod package;
pub mod particles;
pub mod permissions;
pub mod player_breaks;
pub mod convert;
pub mod question;
pub use seats::{bed_is_gone, player_stops_riding, seat_tick, sleeper_checked};
pub use question::{capture_cancel, console_line, console_reader};
pub mod removal;
pub mod saved;
pub mod setting;
pub mod settings;
pub mod settings_command;
pub mod settings_file;
pub mod settings_live;
pub mod sounds;
pub(crate) use settings_live::settings_reload;
pub mod swap;
pub mod world;
pub mod values;
pub mod worn;
pub mod worn_code;
mod worn_command;
pub mod worn_screen;
pub mod writes;

/// The load path's hooks (see `load`).
pub use load::{check_names, close_scope, keep_on_disk};
/// The save tools' hook (see `world`).
pub use world::run_tool;
/// The join reminder about switched-off mods (see `hooks`).
pub use hooks::{next_tick, player_joined};
/// The drops' hooks (see `loot`).
pub use loot::{destroy_block_ended, drop_block_loot, requires_correct_tool, tool_judged, unless_wrong_tool};
pub use hooks::{flush_random_ticks, no_container_inside_a_mod, no_inventory_inside_a_mod};
pub use mobs::{mob_factories, spawner_rule};
pub use mobs::flush_plays;
pub(crate) use spawning::new_chunk;
pub use kept::{block_entity_factory, dont_empty, hide_from_clients, flush_block_ticks, make_missing_entities};
pub use changes::{changed_defaults, wrap_changed_behavior};
pub(crate) use data::loot::{emitted, more_tables};
pub use loot_event::loot_generated;
pub use menus::{forget_player, mark_with_client, menu_removed};
pub use attributes::{attributes_loaded, effects_restored, end_returning, for_entity, respawn_restored};
pub use data::entries::packets;
pub(crate) use advancements::{furnace_taken, item_consumed, result_taken};
pub(crate) use advancements::{advancement_completed, advancements_flushed, advancements_loaded, advancements_saving};
pub use effects::{effect_behaviors, effects_changed, effects_loaded, effects_tick, player_effects_restored, respawning};
pub use features::{biome_allows, replaced_kind, replaced_placed};
pub(crate) use biomes::{creatures, surface_biome, ground_borders, lay_ground, surface_under};
pub(crate) use dimensions::portal::{
    build as portal_build, find_portal as portal_find, floor as portal_floor, journey as portal_journey, light as portal_light, near as portal_near, target as portal_target,
};
pub(crate) use dimensions::gone::{renamed_worlds, resolve as known_worlds};
pub(crate) use dimensions::{create as dimension_generator, kind_of as dimension_kind, validate as dimension_config, weather as dimension_weather, worlds as dimension_worlds};
pub(crate) use features::more_features;
pub(crate) use structures::{feature_gone, mods_template, processors_gone};
#[cfg(test)]
pub(crate) use features::tests::{only_vanilla, watch_blocks};
pub use keys::{tick_keys, weld_payload};
pub use events::{block_break, block_broken, block_placed, player_joined_event, player_left_event, resend_kept_block_entities};
pub use player_breaks::break_effect_viewer;
pub use writes::{set_block_ended, set_block_if_unchanged_started, set_block_started};
pub use worn::died;
pub use worn_code::worn_by_use;
pub use saved::{admission_released, chunk_loading, chunk_unloaded, command_data_saving, player_loading, player_saving};
pub use events_ii::{
    block_use, chat, entity_damage, entity_damaged, entity_died, entity_dies, entity_use, item_use, player_respawned,
    server_started, server_stopping, server_tick,
};

use crate::behavior::items::BlockItem;
use crate::behavior::{BlockBehavior, BlockBehaviorRegistry, DefaultBlockBehavior, ItemBehavior, ItemBehaviorRegistry};

/// Makes a modded block's behaviour, given the block.
pub type MakeBlockBehavior = Box<dyn FnOnce(BlockRef) -> Box<dyn BlockBehavior> + Send>;
/// Makes a modded item's behaviour, given the item.
pub type MakeItemBehavior = Box<dyn FnOnce(ItemRef) -> Box<dyn ItemBehavior> + Send>;

/// Behaviours the mods gave while registering, applied when SteelMC builds its behaviour registries
/// (after the registry is published). Each names its mod, for errors.
static PENDING_BLOCK_BEHAVIORS: Mutex<Vec<(&'static str, BlockRef, MakeBlockBehavior)>> = Mutex::new(Vec::new());
static PENDING_ITEM_BEHAVIORS: Mutex<Vec<(&'static str, ItemRef, MakeItemBehavior)>> = Mutex::new(Vec::new());

/// The highest number of block states the registry can hold: state ids are `u16`, and SteelMC adds
/// without overflow checks in release builds, so going past it would silently corrupt ids.
const MAX_STATES: u32 = u16::MAX as u32;

/// Whether a look-alike pair is a block or an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Block,
    Item,
}

/// A modded block or item and the vanilla one that clients without the mod are shown instead
/// (used by the translation step).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookAlike {
    pub kind: Kind,
    pub modded: Identifier,
    pub vanilla: Identifier,
}

/// One modded block or item, as a client needs it to register the same thing (`weld steel world
/// content` writes these out for Weld Client).
#[derive(Debug, Clone, PartialEq)]
pub struct ClientEntry {
    pub kind: Kind,
    pub id: Identifier,
    /// The vanilla block or item it starts from (for a block item: the item of its block's `copy_of`).
    pub copy_of: Identifier,
    /// What it looks like (its model and textures come from here until mods ship their own).
    pub looks_like: Identifier,
    /// The name players see.
    pub name: String,
    /// For an item: whether it's the item form of a modded block with the same id.
    pub block_item: bool,
    /// For a block: the settings the client predicts with, which may differ from `copy_of`'s.
    pub block: Option<ClientBlock>,
    /// For an item: the model it's drawn with, if the mod named one (`ItemBuilder::model`); the bundle then
    /// writes its item definition.
    pub model: Option<Identifier>,
    /// For a block: its own light, if the mod set one (`light`, `light_when`); otherwise `copy_of`'s.
    pub light: Option<settings::Light>,
    /// For an item: the components its settings changed from `copy_of`'s (`stack_size`, `food`, ...); the
    /// bundle sends their values (`bundle::patches`), which Weld Client applies on top of `copy_of`'s.
    pub components: Vec<Identifier>,
    /// For a spawn egg: its mob.
    pub egg_of: Option<Identifier>,
    /// The block an item places that isn't named after it (`ItemBuilder::places`).
    pub places: Option<Identifier>,
    /// For a block with states or a shape of its own (`own_states`): what Weld Client makes it from.
    pub own: Option<serde_json::Value>,
}

/// A block's settings the client predicts with: how long breaking takes and how players slide on it.
/// When they differ from the server's, the client "breaks" a block the server refuses (a ghost block).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClientBlock {
    pub destroy_time: f32,
    pub explosion_resistance: f32,
    pub friction: f32,
    pub requires_tool: bool,
    /// Whether it has `on_used` or keeps a screen (format 8): the client then takes a right-click on it, as on a crafting table,
    /// instead of predicting the held block's placement (and its sound) while the server runs the hook.
    pub used: bool,
    /// Whether pistons can't move it (format 9): a block that keeps something, as vanilla's with a block entity. The
    /// client works piston moves out by itself.
    pub immovable: bool,
    /// Whether its item holds what was in it (format 10): it can't go inside another such block, or a bundle.
    pub holds_items: bool,
}

/// A modded item's name, as vanilla's: its translation key (`item.<mod>.<name>`, or `block.` for a block's
/// item), with `.name()` as the text where the player's game has no translation. Chat, hovers and tooltips
/// then show the same name, from the mod's language files when it has them.
fn translated_name(kind: &str, key: &Identifier, display: &str) -> TextComponent {
    TextComponent::translated(text_components::translation::TranslatedMessage {
        key: format!("{kind}.{}.{}", key.namespace, key.path).into(),
        fallback: Some(display.to_owned().into()),
        args: None,
    })
}

/// A block a mod registered. Pass it to `block_item`, `block_tag` and (later) behaviours. If its
/// registration failed, the error is already reported and anything done with it is skipped.
#[derive(Debug, Clone, Copy)]
pub struct ModBlock(Option<usize>);

impl ModBlock {
    /// The registered block, if its registration succeeded.
    #[must_use]
    pub fn get(self) -> Option<BlockRef> {
        self.0.and_then(|i| REGISTERED.get().map(|r| r.blocks[i]))
    }
}

/// An item a mod registered.
#[derive(Debug, Clone, Copy)]
pub struct ModItem(Option<ItemRef>);

impl ModItem {
    /// The registered item, if its registration succeeded.
    #[must_use]
    pub const fn get(self) -> Option<ItemRef> {
        self.0
    }
}

/// What registration produced, kept for the rest of the run.
#[derive(Debug, Default)]
pub struct Registered {
    /// The mods whose `register` ran, in load order.
    pub mods: Vec<&'static str>,
    /// How many blocks, block states and items vanilla has: every id at or past these is modded.
    pub vanilla_blocks: usize,
    pub vanilla_states: u16,
    pub vanilla_items: usize,
    /// The modded blocks, in registration order.
    pub blocks: Vec<BlockRef>,
    /// What each modded block drops, in the same order.
    pub drops: Vec<loot::Declared>,
    /// The modded items, in registration order.
    pub items: Vec<ItemRef>,
    /// What vanilla clients are shown instead of each modded block and item.
    pub look_alikes: Vec<LookAlike>,
    /// Every modded block and item, in registration order, as a client registers them.
    pub client: Vec<ClientEntry>,
    /// The mods that keep values on items or creatures (`values`).
    pub valued: std::collections::BTreeSet<&'static str>,
    /// Renamed blocks and added properties, so old saves still load.
    pub migrations: migrate::Migrations,
    /// The sets of blocks and kinds of wood (`Registrar::block_set`, `::wood`).
    pub sets: Vec<block_set::Made>,
    /// Tools, armour and food, for their recipes and looks.
    pub gear: Vec<gear::Made>,
    /// What an axe makes of a block, by its number (`BlockBuilder::strips_to`).
    pub(crate) strips: std::collections::HashMap<usize, BlockRef>,
    /// The WebAssembly mods loaded from `mods/` (after the woven mods), in load order.
    pub packages: Vec<package::PackageInfo>,
    /// The vanilla blocks whose drops a mod changed, by block id (`changes`).
    pub changed: std::collections::HashMap<usize, loot::Declared>,
    /// The loot tables read from data files (`Rule::File`), and the blocks whose table one overrides.
    pub loot_files: data::loot::FileTables,
    /// The mods' advancements, and the conditions Weld watches (`advancements`).
    pub advancements: data::advancements::Advancements,
    /// Enchantments and damage types from data files (step9g.md).
    pub data: data::entries::FromFiles,
    /// The light of each modded block state whose block set its own (`light`, `light_when`).
    pub light: Vec<(steel_utils::BlockStateId, steel_registry::blocks::BlockLightProperties)>,
    /// One creative tab per mod with items, in load order (`Registrar::creative_tab`).
    pub tabs: Vec<Tab>,
    /// How many menu types vanilla has: every one at or past this is a mod screen.
    pub vanilla_menu_types: usize,
    /// How many block entity types there are before `weld:block`: its number, on clients too.
    pub vanilla_block_entity_types: usize,
    /// How many sounds vanilla has: the mods' follow, by number.
    pub vanilla_sound_events: usize,
    /// The mods' sounds, in registration order (`Registrar::sound`).
    pub sounds: Vec<sounds::ModSound>,
    /// Everything mods added to a registry items can name (`Of`), for the content list.
    pub entries: Vec<(Of, Identifier)>,
    /// How many particle types vanilla has, and the mods', in registration order (`Registrar::particle`).
    pub vanilla_particle_types: usize,
    pub particles: Vec<particles::ParticleKind>,
    /// How many attributes vanilla has, and what the mods add and change (`Registrar::attribute`).
    pub vanilla_attributes: usize,
    pub attributes: attributes::Attributes,
    /// How many effects and potions vanilla has, and the mods', in registration order (`Registrar::effect`, `::potion`).
    pub vanilla_effects: usize,
    pub effects: Vec<std::sync::Arc<effects::EffectDef>>,
    pub vanilla_potions: usize,
    pub potions: Vec<effects::PotionDef>,
    /// How many kinds of entity vanilla has, and the mods' mobs, in registration order (`Registrar::mob`).
    pub vanilla_entity_types: usize,
    pub mobs: Vec<std::sync::Arc<mobs::MobDef>>,
    /// The extra slots (`worn`).
    pub slots: worn::Slots,
    /// The screen that shows them, among the menus.
    pub worn_menu: Option<usize>,
    /// The mods' buildings and other structures (`structures`).
    pub structures: structures::Structures,
    /// The features mods replaced, and what biomes got and lost (`Registrar::ore`, `::generate`).
    pub features: features::Features,
    /// The mods' biomes (`Registrar::biome`), and where they are, until the generators' crate has it.
    pub biomes: biomes::Biomes,
    /// The mods' dimensions (`Registrar::dimension`).
    pub dimensions: Vec<dimensions::Dimension>,
    pub(crate) places: steel_worldgen::weld::Rows,
    /// The blocks that sound different from the block they copy.
    pub block_sounds: Vec<(Identifier, SoundType)>,
    /// The mod screens, in registration order (`Registrar::menu`).
    pub menus: Vec<std::sync::Arc<menus::MenuDef>>,
    /// The blocks that keep items or numbers, by block id (`kept`).
    pub kept: std::collections::HashMap<usize, kept::KeptBlock>,
    /// The HUD templates, in registration order (`Registrar::hud`); a `weld:hud` payload names one by index.
    pub huds: Vec<std::sync::Arc<hud::HudDef>>,
    /// The keys, in registration order (`Registrar::key`); a `weld:key` payload names one by index.
    pub keys: Vec<std::sync::Arc<keys::KeyDef>>,
    /// The handlers of messages from mods' client parts (8f-4), in registration order.
    pub messages: Vec<std::sync::Arc<messages::MessageDef>>,
    /// The handlers of what mods search for, in registration order (`Registrar::on_found`).
    pub found: Vec<std::sync::Arc<searches::FoundDef>>,
    /// The full saved-data keys of what players can carry (`Registrar::carried`).
    pub carried: Vec<&'static str>,
    /// The mods' kinds of recipes by name, with their recipes (`Registrar::recipe_kind`).
    pub(crate) recipe_kinds: std::collections::HashMap<String, recipe_kinds::Recipes>,
    /// The things that are thrown, by their items' names (`ItemBuilder::throws`).
    pub(crate) thrown: std::collections::HashMap<Identifier, thrown::ThrowDef>,
    /// The items that open in the hand, by item id (`kept::bag`).
    pub(crate) bags: std::collections::HashMap<usize, kept::bag::BagDef>,
    /// The mods' client parts (8f), in load order, checked (`client_check`).
    pub code: Vec<ClientCode>,
}

/// A mod's client part (8f): code Weld Client runs in players' games, sent in the content bundle.
#[derive(Debug, Clone)]
pub struct ClientCode {
    pub owner: &'static str,
    /// The mod's name and version, shown when Weld Client asks the player.
    pub name: &'static str,
    pub version: &'static str,
    /// Where players can read the code (`https://...`), or empty.
    pub source: String,
    /// The module (`client.wasm`).
    pub wasm: Cow<'static, [u8]>,
}

/// A mod's creative tab, as Weld Client shows it: the mod's items, in registration order.
#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    pub owner: &'static str,
    pub icon: Identifier,
    pub name: String,
    pub items: Vec<Identifier>,
}

/// A mod's settings for its creative tab (`Registrar::creative_tab`).
#[derive(Debug, Default, Clone)]
pub struct CreativeTab {
    icon: Option<String>,
    name: Option<String>,
}

impl CreativeTab {
    /// The item drawn on the tab: one of this mod's (`"ruby"`) or any other (`"minecraft:emerald"`).
    /// Without it, the mod's first item.
    pub fn icon(&mut self, item: &str) -> &mut Self {
        self.icon = Some(item.to_owned());
        self
    }

    /// The tab's name. Without it, the mod's name (`name` in `mod.toml`).
    pub fn name(&mut self, display: &str) -> &mut Self {
        self.name = Some(display.to_owned());
        self
    }
}

impl Registered {
    /// The bundle format its content needs (`settings::bundle_format`).
    #[must_use]
    pub fn bundle_format(&self) -> u32 {
        let items = |f: fn(&ClientEntry) -> bool| self.client.iter().any(f);
        let blocks = |f: fn(&ClientBlock) -> bool| self.client.iter().any(|e| e.block.as_ref().is_some_and(f));
        settings::bundle_format(&[
            (3, items(|e| e.light.is_some() || !e.components.is_empty())),
            (4, !self.tabs.is_empty()),
            (5, !self.menus.is_empty()),
            (6, !self.huds.is_empty() || !self.keys.is_empty()),
            (7, !self.code.is_empty()),
            (8, blocks(|b| b.used)),
            (9, blocks(|b| b.immovable)),
            (10, blocks(|b| b.holds_items) || self.menus.iter().any(|m| !m.layout.groups.is_empty())),
            (11, self.kept.values().any(|k| !k.layout.shows.is_empty())),
            (12, !self.sounds.is_empty() || !self.block_sounds.is_empty()),
            (13, !self.particles.is_empty()),
            (14, !self.attributes.is_empty() || items(|e| e.components.iter().any(|c| &*c.path == "attribute_modifiers"))),
            (15, !self.effects.is_empty() || !self.potions.is_empty()),
            (16, items(|e| e.components.iter().any(|c| ["provides_trim_material", "jukebox_playable", "provides_banner_patterns"].contains(&&*c.path)))),
            (17, !self.mobs.is_empty()),
            (18, !self.slots.defs.is_empty()),
            (20, self.kept.keys().any(|id| *id < self.vanilla_blocks)),
            (20, !self.thrown.is_empty() || !self.bags.is_empty() || self.mobs.iter().any(|m| m.ride.is_some()) || self.slots.wearable().any(|(_, w)| w.spec.glides)),
            (20, self.client.iter().any(|e| e.own.is_some() || e.places.is_some() || e.kind == Kind::Block && block_kinds::is_sign(&e.copy_of))),
            (20, items(|e| e.components.iter().any(|c| ["tool", "enchantable", "repairable", "equippable", "use_remainder"].contains(&&*c.path)))),
            (19, self.client.iter().any(|e| e.kind == Kind::Block && !block_kinds::plain(&e.copy_of))),
        ])
    }

    /// Every mod's version, woven (`VERSIONS`, generated by Weld) and packages.
    #[must_use]
    pub fn versions(&self) -> Vec<(&'static str, &'static str)> {
        let mut all = super::VERSIONS.to_vec();
        all.extend(self.packages.iter().map(|p| (p.id, p.version)));
        all
    }
}

static REGISTERED: OnceLock<Registered> = OnceLock::new();

/// What registration produced; `None` until the registry has been built.
#[must_use]
pub fn registered() -> Option<&'static Registered> {
    REGISTERED.get()
}

/// The modded block info a `ModBlock` points to.
struct BlockInfo {
    block: BlockRef,
    /// Its base behaviour is that of `copy_of` (`vanilla_behavior()`).
    vanilla: bool,
    /// Its hooks (`on_used`, `on_drops`).
    hooks: hooks::BlockHooks,
    name: String,
    copy_of: BlockRef,
    looks_like: BlockRef,
    /// Its own states and shape, if it has any.
    own: Option<std::sync::Arc<own_states::Placing>>,
}

/// What a mod's `register` gets: the registry being built, and which mod is registering.
pub struct Registrar<'a> {
    registry: &'a mut Registry,
    owner: &'static str,
    errors: Vec<String>,
    /// Asked for while registering, done once the data files are read: old names of their entries, and the enchantments
    /// code was written for.
    renames: Vec<(&'static str, Of, String, String)>,
    /// Items' old names (owner, old, new), until every item is there; `true`: the mod asked for just this, so a mistake is told.
    item_renames: Vec<(&'static str, Identifier, Identifier, bool)>,
    enchantments: Vec<(&'static str, String)>,
    /// What blocks are stripped to, and what trees they grow, until all are there (`woodwork`).
    asked_strips: Vec<(BlockRef, String)>,
    asked_trees: Vec<(Identifier, String)>,
    files_read: bool,
    out: Registered,
    infos: Vec<BlockInfo>,
    /// The extra slots, and what goes in them, until every mod has asked (`worn`).
    asked_slots: Vec<worn::Asked>,
    asked_worn: Vec<worn::AskedItem>,
    block_behaviors: Vec<(&'static str, BlockRef, MakeBlockBehavior)>,
    item_behaviors: Vec<(&'static str, ItemRef, MakeItemBehavior)>,
    /// The game events' handlers, in load order (`events`).
    events: events::Events,
    /// `blocks().each` handlers and drops changes, for the late pass (`changes`).
    late: Vec<changes::Late>,
    changes: Vec<changes::Change>,
    /// `change_loot`: the mod, the table, and what to make of it (`data::loot`).
    loot_changes: Vec<(&'static str, String, loot::Loot)>,
    /// What mobs drop by `.drops(..)`: the mod, the table's name, and what (`data::loot`).
    mob_drops: Vec<(&'static str, Identifier, loot::Loot)>,
    /// The predicate files and every loot table's name, once those are read: advancements name them.
    pub(crate) loot_names: (std::collections::HashMap<Identifier, serde_json::Value>, std::collections::HashSet<Identifier>),
    /// The mods that change drops or go through blocks, in load order (`changes::Registrar::note_order`).
    change_order: Vec<&'static str>,
    /// Blocks whose table a data file overrides, and the mod: a replacing `change_drops` conflicts (api.md 9a-3).
    loot_replaced: std::collections::HashMap<usize, &'static str>,
    /// Each package's block and item handles (`package::replay`).
    package_handles: std::collections::HashMap<&'static str, package::Handles>,
    /// Each mod's creative tab settings, if it set any (`creative_tab`).
    tabs: Vec<(&'static str, CreativeTab)>,
    /// Every tag source mods added, by file or call (`data::tags`): tags are only written by resolving it.
    tags: data::tags::Graph,
    /// The saved data keys declared so far (`<mod>:<key>`, by scope), to refuse one declared twice.
    data_keys: std::collections::HashSet<(String, saved::Scope)>,
    /// Declared permissions, by mod: a second one of the same name is a mistake.
    permission_names: std::collections::HashSet<(&'static str, String)>,
    /// The commands, in load order (api.md 9d).
    commands: Vec<commands::CommandSpec>,
    /// The mods' settings and files (step9e.md).
    pub(crate) settings: settings_file::Settings,
    /// The ores, and which biomes get or lose what (`features`).
    asked: features::Asked,
    /// The biomes, until the files are read, and whether they have been.
    asked_biomes: Vec<biomes::Asked>,
    /// The dimensions, until the biomes are in their places.
    asked_dimensions: Vec<dimensions::Asked>,
    biomes_read: bool,
    /// The buildings, and what's added to pools and sets (`structures`).
    asked_structures: structures::Asked,
    /// While it exists, a setting's `get` on this thread marks it as read at start.
    _registering: setting::Registering,
}

impl<'a> Registrar<'a> {
    fn new(registry: &'a mut Registry) -> Self {
        let out = Registered {
            vanilla_blocks: registry.blocks.len(),
            vanilla_states: registry.blocks.next_state_id,
            vanilla_items: registry.items.len(),
            vanilla_menu_types: registry.menu_types.len(),
            vanilla_block_entity_types: registry.block_entity_types.len(),
            vanilla_sound_events: registry.sound_events.len(),
            vanilla_particle_types: registry.particle_types.len(),
            vanilla_attributes: registry.attributes.len(),
            vanilla_effects: registry.mob_effects.len(),
            vanilla_potions: registry.potions.len(),
            vanilla_entity_types: registry.entity_types.len(),
            ..Registered::default()
        };
        Self {
            registry,
            owner: "",
            errors: Vec::new(),
            renames: Vec::new(),
            item_renames: Vec::new(),
            enchantments: Vec::new(),
            files_read: false,
            out,
            infos: Vec::new(),
            asked_slots: Vec::new(),
            asked_worn: Vec::new(),
            asked_strips: Vec::new(),
            asked_trees: Vec::new(),
            block_behaviors: Vec::new(),
            item_behaviors: Vec::new(),
            events: events::Events::default(),
            late: Vec::new(),
            changes: Vec::new(),
            loot_changes: Vec::new(),
            mob_drops: Vec::new(),
            loot_names: Default::default(),
            change_order: Vec::new(),
            loot_replaced: std::collections::HashMap::new(),
            package_handles: std::collections::HashMap::new(),
            tabs: Vec::new(),
            tags: data::tags::Graph::default(),
            data_keys: std::collections::HashSet::new(),
            permission_names: std::collections::HashSet::new(),
            commands: Vec::new(),
            settings: settings_file::Settings::new(),
            asked: features::Asked::default(),
            asked_biomes: Vec::new(),
            asked_dimensions: Vec::new(),
            biomes_read: false,
            asked_structures: structures::Asked::default(),
            _registering: setting::Registering::start(),
        }
    }

    /// Resolves the tag graph and writes the tags that changed (`data::tags`); `last` reports the mistakes.
    pub(crate) fn resolve_tags(&mut self, last: bool) {
        self.tags.resolve(self.registry, last, &mut self.errors);
    }

    /// Adds `entry` to a tag of `folder`'s registry, which must exist once the tags are resolved (a mod's own
    /// data file may create it).
    fn add_to_tag(&mut self, folder: &'static str, what: &str, tag: &str, entry: &Identifier) {
        let Some(id) = tag.parse::<Identifier>().ok() else {
            self.error(format_args!("{what} tag \"{tag}\" doesn't exist"));
            return;
        };
        let id = id.to_string();
        self.tags.need(folder, id.clone(), format!("mod `{}`: {what} tag \"{tag}\" doesn't exist", self.owner));
        self.tags.add(folder, id, data::tags::Source::call(self.owner, entry));
    }

    /// A name as files have it: one without a `:` is the mod's own.
    pub(crate) fn full_name(&self, name: &str) -> String {
        if name.contains(':') { name.to_owned() } else { format!("{}:{name}", self.owner) }
    }

    /// The mod whose `register` is running.
    #[must_use]
    pub const fn owner(&self) -> &'static str {
        self.owner
    }

    /// Runs before a player breaks a block: `Verdict::Cancel` stops it (see `events`).
    pub fn on_block_break(&mut self, handler: impl Fn(&events::BreakEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.events.block_break.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// Runs after a player broke a block (removed; its loot comes right after).
    pub fn on_block_broken(&mut self, handler: impl Fn(&events::BrokenEvent<'_>) + Send + Sync + 'static) {
        self.events.block_broken.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// Runs after a player placed a block.
    pub fn on_block_placed(&mut self, handler: impl Fn(&events::PlacedEvent<'_>) + Send + Sync + 'static) {
        self.events.block_placed.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// Runs once a player is fully in the world (their inventory sent: items given stay).
    pub fn on_player_joined(&mut self, handler: impl Fn(&events::JoinedEvent<'_>) + Send + Sync + 'static) {
        self.events.player_joined.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// Runs as a player leaves (their data is already saved; world changes count).
    pub fn on_player_left(&mut self, handler: impl Fn(&events::LeftEvent<'_>) + Send + Sync + 'static) {
        self.events.player_left.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// Before a living entity is hurt (players too): `Verdict::Cancel` stops the hit, `ev.set_amount` changes it
    /// (`events_ii`). Not asked for `/kill` and the void.
    pub fn on_entity_damage(&mut self, handler: impl Fn(&events_ii::DamageEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.events.entity_damage.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// After a hit landed on a living entity (the health is taken).
    pub fn on_entity_damaged(&mut self, handler: impl Fn(&events_ii::DamagedEvent<'_>) + Send + Sync + 'static) {
        self.events.entity_damaged.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// After a living entity died (players too; not a totem save).
    pub fn on_entity_death(&mut self, handler: impl Fn(&events_ii::DeathEvent<'_>) + Send + Sync + 'static) {
        self.events.entity_death.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// At the end of every server tick, with every world idle.
    pub fn on_server_tick(&mut self, handler: impl Fn(&events_ii::ServerEvent<'_>) + Send + Sync + 'static) {
        self.events.server_tick.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// Once, at the end of the first tick, before any player has joined.
    pub fn on_server_started(&mut self, handler: impl Fn(&events_ii::ServerEvent<'_>) + Send + Sync + 'static) {
        self.events.server_started.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// Once at shutdown, after players were disconnected and before their data and the worlds are saved.
    pub fn on_server_stopping(&mut self, handler: impl Fn(&events_ii::ServerEvent<'_>) + Send + Sync + 'static) {
        self.events.server_stopping.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }
    /// A player right-clicks with an item, not at a block (`events_ii`): `UseVerdict::Cancel` stops it,
    /// `Handled` says the mod did it. Also asked when using a block with an item that works on air too (an ender
    /// pearl): a protection mod cancels both.
    pub fn on_item_use(&mut self, handler: impl Fn(&events_ii::ItemUseEvent<'_>) -> events_ii::UseVerdict + Send + Sync + 'static) {
        self.events.item_use.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }
    /// A player right-clicks a block, before the block's own use and placing (a cancel stops both).
    pub fn on_block_use(&mut self, handler: impl Fn(&events_ii::BlockUseEvent<'_>) -> events_ii::UseVerdict + Send + Sync + 'static) {
        self.events.block_use.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }
    /// A player right-clicks an entity (feeding, trading, leads, saddles).
    pub fn on_entity_use(&mut self, handler: impl Fn(&events_ii::EntityUseEvent<'_>) -> events_ii::UseVerdict + Send + Sync + 'static) {
        self.events.entity_use.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }
    /// A player's chat line, before it is sent: `Verdict::Cancel` drops it. Commands (`/me`, `/msg`) aren't asked.
    /// It holds up the server's chat while it runs: keep it short.
    pub fn on_chat(&mut self, handler: impl Fn(&events_ii::ChatEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.events.chat.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }
    /// Every living player, every tick: keep it short (a slow check belongs in `on_server_tick`, once a tick).
    pub fn on_player_tick(&mut self, handler: impl Fn(&events_ii::PlayerTickEvent<'_>) + Send + Sync + 'static) {
        self.events.player_tick.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }
    /// A player is back in the world after dying (`ev.after_death()`) or leaving the End.
    pub fn on_player_respawned(&mut self, handler: impl Fn(&events_ii::RespawnEvent<'_>) + Send + Sync + 'static) {
        self.events.player_respawned.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// A player is in another dimension than a tick ago: `ev.from()`, `ev.to()`. Not for a respawn (`on_player_respawned`).
    pub fn on_dimension_changed(&mut self, handler: impl Fn(&dimensions::went::DimensionEvent<'_>) + Send + Sync + 'static) {
        self.events.dimension_changed.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// A player has completed an advancement, any mod's or vanilla's, by playing or by a command: `ev.name()`. It runs at
    /// their next tick, after its rewards.
    pub fn on_advancement(&mut self, handler: impl Fn(&advancements::AdvancementEvent<'_>) + Send + Sync + 'static) {
        self.events.advancement.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// Runs on every loot roll (block drops, chests, mobs, fishing...), and may change its items
    /// (`loot_event`). It can't change the world, and should be short.
    pub fn on_loot(&mut self, handler: impl Fn(&mut loot_event::LootEvent<'_, '_>) + Send + Sync + 'static) {
        self.events.loot.push((hooks::ModRef::of(self.owner), hooks::Hook::Native(std::sync::Arc::new(handler))));
    }

    /// Declares a permission of the mod's own, `<mod id>.<name>` (api.md 9d): no for players until a group or rule
    /// allows it (ops have it), or yes until one denies it with `.everyone()`. Ask it in hooks:
    /// `ev.allowed(&permission)`. `name`: lowercase letters, digits, `_` and `-`, dots between parts.
    pub fn permission(&mut self, name: &str) -> permissions::Permission {
        if !self.permission_names.insert((self.owner, name.to_owned())) {
            self.error(format!("permission `{name}` is declared twice"));
        }
        permissions::declare(self.owner, name).unwrap_or_else(|e| {
            self.error(e);
            permissions::never()
        })
    }

    /// A value kept per player across restarts (api.md 9c), as `serde_json`: `get`, `set`, `update`, `remove` by
    /// the player's id (`ev.player_id()`). Per domain, like SteelMC's player files. `key`: lowercase letters, digits
    /// and `_-./`, once per mod.
    pub fn player_data<T>(&mut self, key: &str) -> saved::PlayerData<T> {
        saved::PlayerData::new(self.declare_data(key, saved::Scope::Player))
    }
    /// A value kept per world (dimension) across restarts, reached through a hook's world (`ev.world()`).
    pub fn world_data<T>(&mut self, key: &str) -> saved::WorldData<T> {
        saved::WorldData::new(self.declare_data(key, saved::Scope::World))
    }
    /// A value kept for the whole server (every world of a domain), reached through a hook's world.
    pub fn server_data<T>(&mut self, key: &str) -> saved::ServerData<T> {
        saved::ServerData::new(self.declare_data(key, saved::Scope::Server))
    }
    /// A value kept per chunk, by a hook's world and any position in the chunk. Only loaded chunks have values.
    pub fn chunk_data<T>(&mut self, key: &str) -> saved::ChunkData<T> {
        saved::ChunkData::new(self.declare_data(key, saved::Scope::Chunk))
    }
    /// A value kept per block, by a hook's world and the block's position. It belongs to the block there when
    /// it's set, and goes when that block is broken or replaced by another (pistons don't carry it).
    pub fn block_data<T>(&mut self, key: &str) -> saved::BlockData<T> {
        saved::BlockData::new(self.declare_data(key, saved::Scope::Block))
    }
    /// A value kept with a creature or any other entity that's saved, a mod's or vanilla's: `get(&ev.entity())`, `set`, `update`, `remove`. It goes
    /// when the entity does. A player's stays, as `player_data` (per domain), so a key can't be both.
    pub fn entity_data<T>(&mut self, key: &str) -> saved::EntityData<T> {
        saved::EntityData::new(self.declare_data(key, saved::Scope::Entity))
    }

    /// A value kept on an item, wherever it goes: `get(&ev.held())`, `set`, `update`, `remove`. At most 2 KB; players' games get it with the
    /// item, so it's no place for secrets.
    pub fn item_data<T>(&mut self, key: &str) -> values::ItemData<T> {
        values::ItemData::new(self.declare_data(key, saved::Scope::Item))
    }

    /// Declares a saved data key: its full name, or a registration error (and a handle that does nothing harmful:
    /// its key is the mod's, unsaved by anything else).
    pub(crate) fn declare_data(&mut self, key: &str, scope: saved::Scope) -> &'static str {
        let full = format!("{}:{key}", self.owner);
        if !self.data_keys.insert((full.clone(), scope)) {
            self.error(format!("saved data key `{key}` is declared twice"));
        }
        // A player's value of either is in their file, by its name alone.
        if let saved::Scope::Player | saved::Scope::Entity = scope {
            let other = if scope == saved::Scope::Player { saved::Scope::Entity } else { saved::Scope::Player };
            if self.data_keys.contains(&(full.clone(), other)) {
                self.error(format!("saved data key `{key}` is declared as `player_data` and as `entity_data`: a player would have both"));
            }
        }
        if let saved::Scope::Item | saved::Scope::Entity = scope {
            self.out.valued.insert(self.owner);
        }
        match saved::declare(self.owner, key, scope) {
            Ok(k) => k,
            Err(e) => {
                self.error(e);
                Box::leak(full.into_boxed_str())
            }
        }
    }

    fn error(&mut self, message: impl std::fmt::Display) {
        self.errors.push(format!("mod `{}`: {message}", self.owner));
    }

    /// The key for one of this mod's names, or an error if the name isn't a valid path.
    fn own_key(&mut self, name: &str) -> Option<Identifier> {
        let valid = !name.is_empty()
            && name.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/'));
        if !valid {
            let owner = self.owner;
            self.error(format_args!(
                "\"{name}\" is not a valid name (use a-z, 0-9, _ - . /; the `{owner}:` prefix is added for you)"
            ));
            return None;
        }
        Some(Identifier::new(self.owner, name.to_owned()))
    }

    fn vanilla_block_named(&mut self, key: &str, what: &str) -> Option<BlockRef> {
        let found = key.parse::<Identifier>().ok().and_then(|id| self.registry.blocks.by_key(&id));
        match found {
            Some(b) if b.id() < self.out.vanilla_blocks => Some(b),
            _ => {
                self.error(format_args!("{what} \"{key}\" is not a vanilla block"));
                None
            }
        }
    }

    fn vanilla_item_named(&mut self, key: &str, what: &str) -> Option<ItemRef> {
        let found = key.parse::<Identifier>().ok().and_then(|id| self.registry.items.by_key(&id));
        match found {
            Some(i) if i.id() < self.out.vanilla_items => Some(i),
            _ => {
                self.error(format_args!("{what} \"{key}\" is not a vanilla item"));
                None
            }
        }
    }

    /// A vanilla block by key (e.g. "minecraft:stone"), for mods that need one while registering.
    /// Mods must not use `REGISTRY` here: it isn't published until registration ends.
    #[must_use]
    pub fn vanilla_block(&self, key: &str) -> Option<BlockRef> {
        let id = key.parse::<Identifier>().ok()?;
        self.registry.blocks.by_key(&id).filter(|b| b.id() < self.out.vanilla_blocks)
    }

    /// A vanilla item by key (e.g. "minecraft:diamond").
    #[must_use]
    pub fn vanilla_item(&self, key: &str) -> Option<ItemRef> {
        let id = key.parse::<Identifier>().ok()?;
        self.registry.items.by_key(&id).filter(|i| i.id() < self.out.vanilla_items)
    }

    /// Starts a new block, `<mod id>:<name>`. Needs `copy_of`; finish with `register()`.
    pub fn block(&mut self, name: &str) -> BlockBuilder<'_, 'a> {
        BlockBuilder {
            reg: self,
            name: name.to_owned(),
            display: None,
            copy_of: None,
            looks_like: None,
            changes: Vec::new(),
            loot: None,
            mined: None,
            vanilla: false,
            sign: false,
            hooks: hooks::HookSet::default(),
            light: None,
            sounds: None,
            keeps: kept::Keeps::default(),
            own: block_states::OwnStates::default(),
            strips_to: None,
        }
    }

    /// Starts a new item, `<mod id>:<name>`. Needs `copy_of`; finish with `register()`.
    pub fn item(&mut self, name: &str) -> ItemBuilder<'_, 'a> {
        ItemBuilder {
            reg: self,
            name: name.to_owned(),
            display: None,
            copy_of: None,
            looks_like: None,
            model: None,
            settings: settings::ItemSettings::default(),
            worn: Vec::new(),
            places: None,
            throws: None,
            keeps: None,
        }
    }

    /// Adds the item form of a block (what's held and placed). It copies the item of the block's
    /// `copy_of`, and is shown as the item of the block's look-alike.
    pub fn block_item(&mut self, block: ModBlock) -> ModItem {
        self.item_of(block, None)
    }

    /// The item of a block, and for a sign's also of the one it puts on a wall.
    pub(crate) fn item_of(&mut self, block: ModBlock, wall: Option<ModBlock>) -> ModItem {
        let Some(i) = block.0 else { return ModItem(None) };
        let wall = match wall {
            Some(ModBlock(None)) => return ModItem(None),
            Some(ModBlock(Some(wall))) => Some(self.infos[wall].block),
            None => None,
        };
        let info = &self.infos[i];
        let (block, name, vanilla, copy_of) = (info.block, info.name.clone(), info.vanilla, info.copy_of);
        let source = self.registry.items.by_block(info.copy_of);
        let shown = self.registry.items.by_block(info.looks_like);
        if self.registry.items.by_key(&block.key).is_some() {
            self.error(format_args!("\"{}\" already has an item", block.key));
            return ModItem(None);
        }
        let mut item = Item::from_block(block, translated_name("block", &block.key, &name));
        Self::copy_components(&mut item, source, shown);
        let item: ItemRef = Box::leak(Box::new(item));
        self.registry.items.register(item);
        for of in std::iter::once(block).chain(wall) {
            self.registry.items.register_block_item(of, item);
        }
        self.item_behaviors.push((self.owner, item, Box::new(move |item: ItemRef| -> Box<dyn ItemBehavior> {
            let block = item.block.expect("a block item has its block");
            if vanilla { block_kinds::item(copy_of, block, wall) } else { Box::new(BlockItem::new(block)) }
        })));
        if vanilla {
            for tag in block_kinds::tags(self.registry, copy_of).into_iter().filter_map(|t| block_kinds::for_items(self.registry, t)) {
                self.tags.add("item", format!("minecraft:{tag}"), data::tags::Source::call(self.owner, &item.key));
            }
        }
        self.out.items.push(item);
        self.out.look_alikes.push(LookAlike { kind: Kind::Item, modded: item.key.clone(), vanilla: shown.key.clone() });
        self.out.client.push(ClientEntry {
            kind: Kind::Item,
            id: item.key.clone(),
            copy_of: source.key.clone(),
            looks_like: shown.key.clone(),
            name,
            block_item: true,
            block: None,
            model: None,
            light: None,
            components: Vec::new(),
            egg_of: None,
            places: None,
            own: None,
        });
        ModItem(Some(item))
    }

    /// Copies a vanilla item's components, keeping the new item's name; the model is the look-alike's,
    /// so clients without the mod's resource pack draw something real.
    fn copy_components(item: &mut Item, source: ItemRef, shown: ItemRef) {
        let name = item.components.get_ref(ITEM_NAME).cloned();
        item.components = source.components.clone();
        item.components.set(ITEM_NAME, name);
        item.components.set(ITEM_MODEL, shown.components.get_ref(ITEM_MODEL).cloned());
    }

    /// Gives one of this mod's blocks its behaviour (what happens when it's placed, used, ticked, ...).
    /// `make` runs once, when SteelMC builds its behaviour registry.
    pub fn block_behavior(
        &mut self,
        block: ModBlock,
        make: impl FnOnce(BlockRef) -> Box<dyn BlockBehavior> + Send + 'static,
    ) {
        let Some(i) = block.0 else { return };
        let info = &self.infos[i];
        let block = info.block;
        if info.vanilla {
            self.error(format_args!("block \"{}\" has both vanilla_behavior() and block_behavior: pick one", block.key));
            return;
        }
        if self.block_behaviors.iter().any(|(_, b, _)| std::ptr::eq(*b, block)) {
            self.error(format_args!("block \"{}\" is given block_behavior twice", block.key));
            return;
        }
        self.block_behaviors.push((self.owner, block, Box::new(make)));
    }

    /// Gives one of this mod's items its behaviour (for a block item, in place of vanilla's `BlockItem`).
    pub fn item_behavior(
        &mut self,
        item: ModItem,
        make: impl FnOnce(ItemRef) -> Box<dyn ItemBehavior> + Send + 'static,
    ) {
        let Some(item) = item.0 else { return };
        self.item_behaviors.push((self.owner, item, Box::new(make)));
    }

    /// Old saves have this block without `property` (the mod added it): they load with `default`.
    pub fn migrate_property(&mut self, block: ModBlock, property: &str, default: &str) {
        let Some(i) = block.0 else { return };
        let block = self.infos[i].block;
        let Some(p) = block.properties.iter().find(|p| p.get_name() == property) else {
            self.error(format_args!("migrate_property: block \"{}\" has no property `{property}`", block.key));
            return;
        };
        let values = p.get_possible_value_names();
        if !values.contains(&default) {
            self.error(format_args!(
                "migrate_property: `{property}` of \"{}\" has no value `{default}` (it has {})",
                block.key,
                values.join(", ")
            ));
            return;
        }
        self.out.migrations.defaults.push((block.key.clone(), property.to_owned(), default.to_owned()));
    }

    /// A word of a block's own state has another name now: `reg.migrate_state(chair, "cushion", "red", "crimson")`. Without it, a
    /// word or a state that's gone loads as the usual one.
    pub fn migrate_state(&mut self, block: ModBlock, state: &str, old: &str, new: &str) {
        let Some(i) = block.0 else { return };
        let block = self.infos[i].block;
        if !block.properties.iter().any(|p| p.get_name() == state && p.get_possible_value_names().contains(&new)) {
            self.error(format_args!("migrate_state: block \"{}\" has no state `{state}` that can be `{new}`", block.key));
            return;
        }
        self.out.migrations.states.push((block.key.clone(), state.to_owned(), old.to_owned(), new.to_owned()));
    }

    /// Old saves call this `<mod id>:<old_name>`: they load it as `now`, a block (with its item), an item, a mob
    /// (with its spawn egg), an attribute, an effect, a potion, a sound or a biome.
    pub fn migrate_rename(&mut self, old_name: &str, now: impl migrate::Renamed) {
        now.rename(self, old_name);
    }

    /// The same for anything with a name in one of SteelMC's registries. `new` is a full name.
    pub(crate) fn rename_entry(&mut self, of: Of, old_name: &str, new: &str) {
        let read = if of == Of::Biome { self.biomes_read } else { self.files_read || data::entries::folder_of(of).is_none() };
        if !read {
            self.renames.push((self.owner, of, old_name.to_owned(), new.to_owned()));
            return;
        }
        // An empty handle: its registration failed, and said so.
        let Ok(new) = new.parse::<Identifier>() else { return };
        let Some(old) = self.own_key(old_name) else { return };
        if !self.out.entries.contains(&(of, new.clone())) {
            self.error(format_args!("migrate_rename: this mod has no {} \"{new}\"", of.word()));
        } else if of.second_name(self.registry, &old, &new) {
            if of == Of::EntityType {
                let egg = |mob: &Identifier| Identifier::new(mob.namespace.to_string(), format!("{}_spawn_egg", mob.path));
                self.item_renames.push((self.owner, egg(&old), egg(&new), false));
            }
            self.out.migrations.entries.push((of, old, new));
        } else {
            self.error(format_args!("migrate_rename: {} \"{old}\" is still registered, so it can't be an old name", of.word()));
        }
    }

    pub(crate) fn rename_dimension(&mut self, old_name: &str, new: &str) {
        let Ok(new) = new.parse::<Identifier>() else { return };
        let Some(old) = self.own_key(old_name) else { return };
        // It may be registered after this.
        self.out.migrations.dimensions.push((old, new));
    }

    /// Code written for an enchantment: it must be there once the files are read.
    pub(crate) fn needs_enchantment(&mut self, name: &str) {
        self.enchantments.push((self.owner, name.to_owned()));
    }

    /// What waited for the data files' entries.
    pub(crate) fn after_files(&mut self) {
        let last = self.owner;
        self.files_read = true;
        for (owner, of, old, new) in std::mem::take(&mut self.renames) {
            self.owner = owner;
            let new = if new.contains(':') { new } else { format!("{owner}:{new}") };
            self.rename_entry(of, &old, &new);
        }
        for (owner, name) in std::mem::take(&mut self.enchantments) {
            self.owner = owner;
            if name.parse::<Identifier>().ok().is_none_or(|id| self.registry.enchantments.by_key(&id).is_none()) {
                self.error(format_args!("enchantment_code: there's no enchantment \"{name}\" (its full name, \"{owner}:..\"; the enchantment itself is a file, data/{owner}/enchantment/<name>.json)"));
            }
        }
        for (owner, old, new, asked) in std::mem::take(&mut self.item_renames) {
            self.owner = owner;
            if steel_registry::weld_names::item_second_name(self.registry, &old, &new) {
                self.out.migrations.items.push((old, new));
            } else if asked {
                self.error(format_args!("migrate_rename: item \"{old}\" is still registered, so it can't be an old name"));
            }
        }
        self.owner = last;
    }

    pub(crate) fn rename_item(&mut self, old_name: &str, item: ModItem) {
        // An empty handle: its registration failed, and said so.
        let Some(item) = item.0 else { return };
        let Some(old) = self.own_key(old_name) else { return };
        self.item_renames.push((self.owner, old, item.key.clone(), true));
    }

    pub(crate) fn rename_block(&mut self, old_name: &str, block: ModBlock) {
        let Some(i) = block.0 else { return };
        let Some(old) = self.own_key(old_name) else { return };
        if self.registry.blocks.by_key(&old).is_some() {
            self.error(format_args!("migrate_rename: \"{old}\" is still a block, so it can't be an old name"));
            return;
        }
        let new = self.infos[i].block.key.clone();
        // Its item, in chests and hands, if it has one.
        self.item_renames.push((self.owner, old.clone(), new.clone(), false));
        self.out.migrations.renames.push((old, new));
    }

    /// Adds a block to a block tag (e.g. "minecraft:mineable/pickaxe"): vanilla's, the server's, or one a mod's
    /// data file creates. The block is then in every tag that includes it too.
    pub fn block_tag(&mut self, tag: &str, block: ModBlock) {
        let Some(i) = block.0 else { return };
        let key = self.infos[i].block.key.clone();
        self.add_to_tag("block", "block", tag, &key);
    }

    /// Starts a mod screen, `<mod id>:<name>` (client.md 8c): its slots, buttons and progress bars, and the
    /// hooks that run it. Finish with `register()`; open it from a block's `on_used` (`UseContext::open_menu`).
    pub fn menu(&mut self, name: &str) -> menus::MenuBuilder<'_, 'a> {
        menus::MenuBuilder::new(self, name)
    }

    /// Starts a sound, `<mod id>:<name>`, for the mod's `assets/<mod id>/sounds/<name>.ogg` (step9g.md); with `<name>_1.ogg`,
    /// `<name>_2.ogg`, .. one is picked each time. Finish with `register()`, and play it with `ctx.world().sound(pos, it)`.
    pub fn sound(&mut self, name: &str) -> sounds::SoundBuilder<'_, 'a> {
        sounds::SoundBuilder::new(self, name)
    }

    /// Starts a particle, `<mod id>:<name>`, for the mod's `assets/<mod id>/textures/particle/<name>.png` (step9g.md); with
    /// `<name>_0.png`, `<name>_1.png`, .. they're shown one after another. Finish with `register()`, and show it with
    /// `ctx.world().particles(pos, it)`.
    pub fn particle(&mut self, name: &str) -> particles::ParticleBuilder<'_, 'a> {
        particles::ParticleBuilder::new(self, name)
    }

    /// Starts an attribute, `<mod id>:<name>`, a number living entities have that mods and items can change (step9g.md):
    /// `reg.attribute("gem_luck").range(0.0, 10.0).on_players().register()`. Read it with `ctx.player().attribute(it)`.
    pub fn attribute(&mut self, name: &str) -> attributes::AttributeBuilder<'_, 'a> {
        attributes::AttributeBuilder::new(self, name)
    }

    /// Changes one of vanilla's attributes: its range (`"minecraft:max_health"` stops at 1024 without this), or what a kind
    /// of entity starts with: `reg.change_attribute("minecraft:max_health").on("minecraft:zombie", 40.0).register()`.
    pub fn change_attribute(&mut self, name: &str) -> attributes::AttributeChange<'_, 'a> {
        attributes::AttributeChange::new(self, name)
    }

    /// Starts an ore the world generates (step9h.md):
    /// `reg.ore("ruby_ore").replaces("#minecraft:stone_ore_replaceables", "ruby_ore").vein(5).per_chunk(6).between(-48, 32).register()`.
    /// It's in chunks made from then on, not in those a world already has. A file of the mod's with its name,
    /// `data/<mod id>/worldgen/placed_feature/ruby_ore.json` (or `feature/`), wins over the call.
    pub fn ore(&mut self, name: &str) -> features::OreBuilder<'_, 'a> {
        features::OreBuilder::new(self, name)
    }

    /// Lets biomes generate a placed feature, a file's (`data/<mod id>/worldgen/placed_feature/<name>.json`) or vanilla's:
    /// `reg.generate("ruby_geode", Step::LocalModifications, "#minecraft:is_overworld")`. The biomes are one's name or a
    /// `#tag`; call it again for more. Vanilla's own stay where they were for the same seed.
    pub fn generate(&mut self, feature: &str, step: features::Step, biomes: &str) {
        self.ask_generate(feature, Some(step), biomes);
    }

    /// Stops biomes from generating a placed feature: `reg.dont_generate("minecraft:ore_diamond", "#minecraft:is_overworld")`.
    /// The other features stay where they were for the same seed.
    pub fn dont_generate(&mut self, feature: &str, biomes: &str) {
        self.ask_generate(feature, None, biomes);
    }

    /// Starts a biome (step9j.md): like a vanilla one, and what differs.
    /// `reg.biome("ruby_grove").copy_of("minecraft:birch_forest").instead_of("#minecraft:is_forest", 0.1).grass(0xb04060).register()`.
    /// It's in land made from then on. `data/<mod id>/worldgen/biome/<name>.json`, in vanilla's format, says more, field by field.
    /// Its ground is the copied biome's.
    pub fn biome(&mut self, name: &str) -> biomes::BiomeBuilder<'_, 'a> {
        biomes::BiomeBuilder::new(self, name)
    }

    /// Starts a dimension (step9j.md): one of the lands the server can make, with its own hills, biomes, blocks and sky.
    /// `reg.dimension("ruby_depths").land(Land::Overworld).biome("ruby_grove", 3).biome("minecraft:dark_forest", 1).night().register()`.
    /// Its world is made at the next start, in the default domain, unless `worlds.toml` lists it (`generator = "<mod id>:<name>"`). Get
    /// there with `/weld go <mod id>:<name>` or `entity.send(..)`.
    pub fn dimension(&mut self, name: &str) -> dimensions::DimensionBuilder<'_, 'a> {
        dimensions::DimensionBuilder::new(self, name)
    }

    /// Starts a building the world generates (step9h.md), from a structure file, what a structure block saves:
    /// `reg.building("ruby_shrine").in_biomes("#minecraft:is_forest").every(24).register()` for
    /// `data/<mod id>/structure/ruby_shrine.nbt`. It's in chunks made from then on. A chest in it with a loot table is filled at
    /// first opening. For more than one part, give it jigsaw blocks and write their pools (`worldgen/template_pool/`).
    pub fn building(&mut self, name: &str) -> structures::BuildingBuilder<'_, 'a> {
        structures::BuildingBuilder::new(self, name)
    }

    /// Adds a building to one of the pools vanilla (or a mod) builds from: a new house in villages is
    /// `reg.add_to_pool("minecraft:village/plains/houses", "gem_stall", 3)`, with the weight against the others there (most have 1
    /// to 5). It needs a jigsaw block at its door. Mods' additions add up; a seed's villages change with them.
    pub fn add_to_pool(&mut self, pool: &str, building: &str, weight: u32) {
        self.ask_pool(pool, building, weight);
    }

    /// Lets a structure stand where one of a set would: `reg.add_to_set("minecraft:villages", "desert_town", 1)`.
    pub fn add_to_set(&mut self, set: &str, structure: &str, weight: u32) {
        self.ask_set(set, structure, weight);
    }

    /// Stops a structure from being built, in new chunks: `reg.dont_generate_structure("minecraft:mansion")`.
    pub fn dont_generate_structure(&mut self, structure: &str) {
        self.ask_no_structure(structure);
    }

    /// What an enchantment does in code, for a player who wears or holds it:
    /// `reg.enchantment_code("example_gems:gem_finder").on_block_broken(|ev, level| ..)`. The enchantment itself is a file,
    /// `data/<mod id>/enchantment/<name>.json` (step9g.md); vanilla's names work too.
    pub fn enchantment_code(&mut self, name: &str) -> enchantment_code::EnchantmentCode<'_, 'a> {
        enchantment_code::EnchantmentCode::new(self, name)
    }

    /// Starts an effect, `<mod id>:<name>`, as speed or poison is (step9g.md):
    /// `reg.effect("ruby_sight").beneficial().every(20, |ctx| ..).register()`, with its picture (18 by 18) in the mod's
    /// `assets/<mod id>/textures/mob_effect/<name>.png`. Give it with `ctx.player().give_effect(it, ticks, level)`.
    pub fn effect(&mut self, name: &str) -> effects::EffectBuilder<'_, 'a> {
        effects::EffectBuilder::new(self, name)
    }

    /// Starts a mob, `<mod id>:<name>` (step9i.md):
    /// `reg.mob("ruby_golem").size(1.4, 2.7).health(60.0).attack(8.0).goals(|g| g.float().melee(1.0).stroll(0.6)).register()`.
    /// `/summon` makes one.
    pub fn mob(&mut self, name: &str) -> mobs::MobBuilder<'_, 'a> {
        mobs::MobBuilder::new(self, name)
    }

    /// Adds an animal, `<mod id>:<name>`: a mob that has young and is bred with its food:
    /// `reg.animal("ruby_beetle").food("#example_gems:beetle_food").goals(|g| g.like_a_cow()).register()`.
    pub fn animal(&mut self, name: &str) -> mobs::MobBuilder<'_, 'a> {
        mobs::MobBuilder::new(self, name).kind(mobs::MobKind::Animal)
    }

    /// Starts a potion, `<mod id>:<name>`: `reg.potion("ruby_sight").effect(sight, 3600, 1).register()`. The bottle, the
    /// splash and the lingering one and the arrow come by themselves; `ctx.give(&it.bottle(), 1)` gives one.
    pub fn potion(&mut self, name: &str) -> effects::PotionBuilder<'_, 'a> {
        effects::PotionBuilder::new(self, name)
    }

    /// Starts a HUD element, `<mod id>:<name>` (client.md 8d): a bar, a line of text or an icon, placed on the
    /// screen. A hook with a player sets it for them: `ctx.hud().set(bar, 0.4)`. Weld Client draws it.
    pub fn hud(&mut self, name: &str) -> hud::HudBuilder<'_, 'a> {
        hud::HudBuilder::new(self, name)
    }

    /// Starts a command, `/<name>` (api.md 9d): its permission is `<mod id>.command.<name>` (ops only unless
    /// `.everyone()`); if vanilla or an earlier mod has the name, it's also `/<mod id>:<name>`.
    pub fn command(&mut self, name: &str) -> commands::CommandBuilder<'_, 'a> {
        commands::CommandBuilder::new(self, name)
    }

    /// Starts a key binding, `<mod id>:<name>` (client.md 8d): shown in the Controls screen under the mod's
    /// name, with hooks for when a player presses and releases it. Weld Client sends the presses.
    pub fn key(&mut self, name: &str) -> keys::KeyBuilder<'_, 'a> {
        keys::KeyBuilder::new(self, name)
    }

    /// Runs `hook` for each message the mod's client part (`[client]` in `mod.toml`, client.md 8f) sends on
    /// `channel`, in the sending player's tick. Answer with `ctx.send_to_client(..)`.
    pub fn on_client_message(&mut self, channel: &str, hook: impl Fn(&messages::MessageContext<'_>, &[u8]) + Send + Sync + 'static) {
        messages::register(self, channel, hooks::Hook::Native(std::sync::Arc::new(hook)));
    }

    /// Before a player's block is placed: `Verdict::Cancel` leaves it in their hand (`happenings`).
    pub fn on_block_place(&mut self, handler: impl Fn(&happenings::PlaceEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.happens(happenings::Kind::Place, move |h| handler(&happenings::PlaceEvent(h)));
    }
    /// Before an explosion does anything: `ev.spare(blocks)` and `ev.spare_entity(..)` keep some whole, `Verdict::Cancel` stops all of it.
    pub fn on_explosion(&mut self, handler: impl Fn(&happenings::ExplosionEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.happens(happenings::Kind::Explosion, move |h| handler(&happenings::ExplosionEvent(h)));
    }
    /// Before a creature is new in the world; `ev.reason()` says how it comes. Not asked for ones that come with a chunk.
    pub fn on_entity_spawn(&mut self, handler: impl Fn(&happenings::SpawnEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.happens(happenings::Kind::Spawn, move |h| handler(&happenings::SpawnEvent(h)));
    }
    /// Before a mob goes because nobody is near: `Verdict::Cancel` keeps it.
    pub fn on_entity_despawn(&mut self, handler: impl Fn(&happenings::DespawnEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.happens(happenings::Kind::Despawn, move |h| handler(&happenings::DespawnEvent(h)));
    }
    /// Before a player, or a mob, picks up an item, an arrow or experience. Asked again and again while they stand there.
    pub fn on_pickup(&mut self, handler: impl Fn(&happenings::PickupEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.happens(happenings::Kind::Pickup, move |h| handler(&happenings::PickupEvent(h)));
    }
    /// Before something thrown or shot hits: `Verdict::Cancel` lets it fly on through an entity; at a block it's gone, and an arrow only sticks.
    pub fn on_projectile_hit(&mut self, handler: impl Fn(&happenings::ProjectileHitEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.happens(happenings::Kind::Hit, move |h| handler(&happenings::ProjectileHitEvent(h)));
    }
    /// Before a player lies down, once a bed (or a mod's own) would let them.
    pub fn on_sleep(&mut self, handler: impl Fn(&happenings::SleepEvent<'_>) -> events::Verdict + Send + Sync + 'static) {
        self.happens(happenings::Kind::Sleep, move |h| handler(&happenings::SleepEvent(h)));
    }
    /// After a player threw an item, when the tick ends.
    pub fn on_item_dropped(&mut self, handler: impl Fn(&happenings::DroppedEvent<'_>) + Send + Sync + 'static) {
        self.happens(happenings::Kind::Dropped, move |h| {
            handler(&happenings::DroppedEvent(h));
            events::Verdict::Allow
        });
    }

    /// Told when a player has eaten or drunk something up (`ev.player()`, `ev.item()`): `if ev.item().is("example_gems:ruby_pie") { .. }`.
    pub fn on_eaten(&mut self, handler: impl Fn(&happenings::EatenEvent<'_>) + Send + Sync + 'static) {
        self.happens(happenings::Kind::Eaten, move |h| {
            handler(&happenings::EatenEvent(h));
            events::Verdict::Allow
        });
    }
    /// After a player took what a grid, a furnace or the like made, when the tick ends.
    pub fn on_crafted(&mut self, handler: impl Fn(&happenings::CraftedEvent<'_>) + Send + Sync + 'static) {
        self.happens(happenings::Kind::Crafted, move |h| {
            handler(&happenings::CraftedEvent(h));
            events::Verdict::Allow
        });
    }
    /// After a player got up, when the tick ends; `ev.slept_well()`: for the whole night.
    pub fn on_woke(&mut self, handler: impl Fn(&happenings::WokeEvent<'_>) + Send + Sync + 'static) {
        self.happens(happenings::Kind::Woke, move |h| {
            handler(&happenings::WokeEvent(h));
            events::Verdict::Allow
        });
    }
    /// Before a piston pushes or pulls. A refused pull leaves the blocks, and the arm comes back.
    pub fn on_piston(&mut self, handler: impl Fn(&happenings::PistonEvent<'_>) -> events::Verdict + Send + Sync + 'static) -> happenings::Across<'_> {
        happenings::Across { def: self.happens(happenings::Kind::Piston, move |h| handler(&happenings::PistonEvent(h))) }
    }
    /// Before water or lava flows into a block. Asked very often: `.across_chunks_only()` where that's enough.
    pub fn on_fluid_flow(&mut self, handler: impl Fn(&happenings::FlowEvent<'_>) -> events::Verdict + Send + Sync + 'static) -> happenings::Across<'_> {
        happenings::Across { def: self.happens(happenings::Kind::Flow, move |h| handler(&happenings::FlowEvent(h))) }
    }
    fn happens(&mut self, kind: happenings::Kind, handler: impl Fn(&happenings::Happening) -> events::Verdict + Send + Sync + 'static) -> &mut happenings::Def {
        happenings::add(&mut self.events, self.owner, kind, false, hooks::Hook::Native(std::sync::Arc::new(handler)))
    }

    /// Runs `hook` with what the mod's searches find, a moment after `ctx.world().find_biome(&search, "minecraft:desert", pos, &player)` or
    /// `find_structure`. One can serve many searches: `ev.what()` says which.
    pub fn on_found(&mut self, hook: impl Fn(&searches::FoundEvent<'_>) + Send + Sync + 'static) -> searches::ModSearch {
        searches::register(self, hooks::Hook::Native(std::sync::Arc::new(hook)))
    }

    /// A place on each player for a block or a creature they carry: `ctx.world().pick_up_block(pos, &held, &player)`, `entity.pick_up(&held,
    /// &player)`, `ctx.world().put_down(&held, &player, pos)`. It's kept with the player, with all that's in it, and put down where they die.
    /// `name`: as `player_data`'s.
    pub fn carried(&mut self, name: &str) -> carried::ModCarried {
        carried::register(self, name)
    }

    /// A kind of recipes of the mod's own: `let polishing = reg.recipe_kind("polishing").inputs(1..=2).number("time", 100).register();`. Its
    /// recipes are files beside vanilla's, `data/<mod>/recipe/*.json` with `"type": "<mod>:polishing"`, also from other mods. A machine asks
    /// `ctx.recipe(polishing, &["input"])` and makes it with `ctx.craft(&recipe, "output")`.
    pub fn recipe_kind(&mut self, name: &str) -> recipe_kinds::RecipeKindBuilder<'_, 'a> {
        recipe_kinds::RecipeKindBuilder { reg: self, spec: recipe_model::KindSpec::new(name) }
    }

    /// This mod's creative tab. Every mod with items gets one, named after the mod, with its first item on
    /// it; this changes those: `reg.creative_tab().icon("ruby").name("Gems");`. Weld Client shows the tab.
    pub fn creative_tab(&mut self) -> &mut CreativeTab {
        let owner = self.owner;
        let i = match self.tabs.iter().position(|(o, _)| *o == owner) {
            Some(i) => i,
            None => {
                self.tabs.push((owner, CreativeTab::default()));
                self.tabs.len() - 1
            }
        };
        &mut self.tabs[i].1
    }

    /// Makes each mod's creative tab, after every mod registered: its items are those in its namespace.
    fn build_tabs(&mut self) {
        let names: std::collections::HashMap<&str, &str> =
            super::NAMES.iter().copied().chain(self.out.packages.iter().map(|p| (p.id, p.name))).collect();
        let settings = std::mem::take(&mut self.tabs);
        for owner in self.out.mods.clone() {
            self.owner = owner;
            let items: Vec<Identifier> = self
                .out
                .client
                .iter()
                .filter(|e| e.kind == Kind::Item && e.id.namespace == owner)
                .map(|e| e.id.clone())
                .collect();
            let set = settings.iter().find(|(o, _)| *o == owner).map(|(_, t)| t);
            if items.is_empty() {
                if set.is_some() {
                    self.error("creative_tab: the mod has no items to show");
                }
                continue;
            }
            let icon = match set.and_then(|t| t.icon.as_deref()) {
                None => items[0].clone(),
                Some(key) => {
                    let full = if key.contains(':') { key.to_owned() } else { format!("{owner}:{key}") };
                    match full.parse::<Identifier>().ok().filter(|id| self.registry.items.by_key(id).is_some()) {
                        Some(id) => id,
                        None => {
                            self.error(format_args!("creative_tab: icon \"{key}\" is not an item"));
                            continue;
                        }
                    }
                }
            };
            let name = set
                .and_then(|t| t.name.clone())
                .unwrap_or_else(|| names.get(owner).copied().unwrap_or(owner).to_owned());
            self.out.tabs.push(Tab { owner, icon, name, items });
        }
    }

    /// Adds an item to an item tag (e.g. "minecraft:planks"): vanilla's, the server's, or one a mod's data file
    /// creates. The item is then in every tag that includes it too.
    pub fn item_tag(&mut self, tag: &str, item: ModItem) {
        let Some(item) = item.0 else { return };
        let key = item.key.clone();
        self.add_to_tag("item", "item", tag, &key);
    }
}

/// A block being built; see `Registrar::block`.
#[must_use = "finish the block with .register()"]
pub struct BlockBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    name: String,
    display: Option<String>,
    copy_of: Option<String>,
    looks_like: Option<String>,
    changes: Vec<Box<dyn FnOnce(&mut BlockConfig)>>,
    loot: Option<loot::Loot>,
    mined: Option<(loot::Tool, loot::Tier)>,
    vanilla: bool,
    /// One of a set's signs (`block_set`), which nothing else may copy.
    sign: bool,
    hooks: hooks::HookSet,
    light: Option<settings::Light>,
    sounds: Option<sounds::BlockSounds>,
    keeps: kept::Keeps,
    pub(crate) own: block_states::OwnStates,
    strips_to: Option<String>,
}

impl BlockBuilder<'_, '_> {
    block_states::own_states_methods!(block_states);

    /// Decides itself how it's placed: the hook gets the state it would have (`ctx.state()`, with its facing, axis and water), the
    /// side and the spot clicked, and answers the state to place, or `None` for not here. Joints and rows come after it. The players'
    /// games wait for the server's answer.
    pub fn placed_as(mut self, hook: impl Fn(&hooks::PlacingContext) -> Option<hooks::State> + Send + Sync + 'static) -> Self {
        self.hooks.placed_as = Some(hooks::Hook::Native(std::sync::Arc::new(hook)));
        self
    }

    /// Keeps this screen's slots and bars in the block (`kept`): the items stay in it when the screen closes, are saved,
    /// drop when it's broken, and everyone who looks sees the same. Using the block opens the screen, unless
    /// `on_used` answers `Handled`. One screen per block; several blocks may keep the same screen, each its own items.
    pub fn keeps(mut self, menu: menus::ModMenu) -> Self {
        self.keeps.menu(menu);
        self
    }

    /// A slot no screen shows (a pedestal's item, a buffer), for the mod's hooks (`ctx.kept()`). It takes anything until
    /// `accepts`, `accepts_tag` or `take_only` say otherwise.
    pub fn slot(mut self, name: &str) -> Self {
        self.keeps.slot(name);
        self
    }

    /// `count` slots at once, "items.0" and on; the hooks' calls also take them all by their one name. `accepts` and
    /// the like after it are for all of them.
    pub fn slots(mut self, name: &str, count: u32) -> Self {
        self.keeps.slots(name, count);
        self
    }

    /// Its item keeps what's in it, as a shulker box: broken, it drops as one item with its slots, numbers and signal,
    /// and placed again it has them back. Shulker boxes and other such blocks can't go in it, nor it in them.
    pub fn keeps_items_when_broken(mut self) -> Self {
        self.keeps.holds = true;
        self
    }

    /// Its item opens the screen in the hand too, with a right-click in the air: a backpack that can be put down. Needs `keeps` and
    /// `keeps_items_when_broken`.
    pub fn opens_in_hand(mut self) -> Self {
        self.keeps.in_hand = true;
        self
    }

    /// Shows this slot's item on the block, resting on the point `x`, `y`, `z` (in blocks from its lower north-west corner:
    /// `0.5, 1.0, 0.5` is on top, in the middle), standing and half a block big; `size`, `flat` and `spins` after it change
    /// that. Players see that slot's item, whether or not they may open the block.
    pub fn shows(mut self, slot: &str, x: f32, y: f32, z: f32) -> Self {
        self.keeps.shows(slot, x, y, z);
        self
    }

    /// How big the last `shows` is, in blocks (a block shown as an item is half that).
    pub fn size(mut self, blocks: f32) -> Self {
        self.keeps.shown("size", |s| s.size = blocks);
        self
    }

    /// The last `shows` lies down instead of standing.
    pub fn flat(mut self) -> Self {
        self.keeps.shown("flat", |s| s.flat = true);
        self
    }

    /// The last `shows` turns round slowly, as an item on the ground.
    pub fn spins(mut self) -> Self {
        self.keeps.shown("spins", |s| s.spins = true);
        self
    }

    /// The last `slot` takes only this item from players and other blocks.
    pub fn accepts(mut self, item: &str) -> Self {
        self.keeps.rule("accepts", item, menus::Accepts::Item);
        self
    }

    /// The last `slot` takes only items in this item tag from players and other blocks.
    pub fn accepts_tag(mut self, tag: &str) -> Self {
        self.keeps.rule("accepts_tag", tag, menus::Accepts::Tag);
        self
    }

    /// The last `slot` takes only what a recipe of this kind uses from players and other blocks.
    pub fn accepts_recipe(self, kind: recipe_kinds::ModRecipeKind) -> Self {
        self.accepts_tag(&kind.tag())
    }

    /// The last `slot` takes nothing from players and other blocks (an output).
    pub fn take_only(mut self) -> Self {
        self.keeps.rule("take_only", "weld:none", |_| menus::Accepts::Nothing);
        self
    }

    /// A number the block keeps, 0 to `max`, for the mod's hooks (`ctx.kept()`).
    pub fn number(mut self, name: &str, max: i32) -> Self {
        self.keeps.number(name, max);
        self
    }

    /// The vanilla block to start from: its settings, shapes, light, sounds and properties (and so its
    /// states). Not its drops (`drops`) or how it's mined (`mined_with`). Required.
    pub fn copy_of(mut self, key: &str) -> Self {
        self.copy_of = Some(key.to_owned());
        self
    }

    /// The vanilla block clients without the mod are shown. Defaults to `copy_of`.
    pub fn looks_like(mut self, key: &str) -> Self {
        self.looks_like = Some(key.to_owned());
        self
    }

    pub(crate) const fn sign(mut self) -> Self {
        self.sign = true;
        self
    }

    /// Behaves as the block it copies: the redstone lamp's lighting, diamond ore's experience, a sapling's
    /// growth. Not for blocks with a block entity (chests, furnaces): refused until modded blocks can have
    /// one. Some vanilla classes keep referring to their own block (a copied pumpkin stem grows vanilla
    /// pumpkins).
    pub fn vanilla_behavior(mut self) -> Self {
        self.vanilla = true;
        self
    }

    /// An axe makes this block of it, as of vanilla's logs: `.strips_to("stripped_ruby_log")`, one of the mod's or `minecraft:..`.
    /// What the two have in common stays: a log lies as it lay.
    pub fn strips_to(mut self, block: &str) -> Self {
        self.strips_to = Some(block.to_owned());
        self
    }

    /// Grows into a tree, as a sapling: now and then where it's light, and by bone meal. `feature` is a `minecraft:tree`
    /// (`data/<mod>/worldgen/feature/ruby_tree.json`); given more than once, it takes one of them.
    pub fn grows_tree(mut self, feature: &str) -> Self {
        self.hooks.grows.push(feature.to_owned());
        self
    }

    /// Runs when a player right-clicks it (once per hand): `Used::Handled` ends it there, `Used::Pass` lets
    /// the base behaviour (and the held item's use) run. See `hooks`.
    pub fn on_used(mut self, hook: impl Fn(&hooks::UseContext<'_>) -> hooks::Used + Send + Sync + 'static) -> Self {
        self.hooks.used = Some(hooks::Hook::Native(std::sync::Arc::new(hook)));
        self
    }

    /// Decides its drops in code, the rare case `.drops(Loot)` can't express: `Drops::Default` gives the
    /// declared drops, `Drops::items(..)` others. See `hooks`.
    pub fn on_drops(mut self, hook: impl Fn(&hooks::DropsContext<'_>) -> hooks::Drops + Send + Sync + 'static) -> Self {
        self.hooks.drops = Some(hooks::Hook::Native(std::sync::Arc::new(hook)));
        self
    }

    /// Runs after the block's state changes: placed, or changed while staying this block (as vanilla's
    /// `onPlace`). Runs after the base. A hook that changes its own block here runs again for that change.
    pub fn on_placed(mut self, hook: impl Fn(&hooks::PlacedContext<'_>) + Send + Sync + 'static) -> Self {
        self.hooks.placed = Some(hooks::Hook::Native(std::sync::Arc::new(hook)));
        self
    }

    /// Runs after a neighbouring block changes (after the base's own reaction: a lamp still lights).
    pub fn on_neighbor_changed(mut self, hook: impl Fn(&hooks::NeighborContext<'_>) + Send + Sync + 'static) -> Self {
        self.hooks.neighbor_changed = Some(hooks::Hook::Native(std::sync::Arc::new(hook)));
        self
    }

    /// Runs when a tick it asked for (`World::schedule_tick`) is due, after the base's.
    pub fn on_scheduled_tick(mut self, hook: impl Fn(&hooks::TickContext<'_>) + Send + Sync + 'static) -> Self {
        self.hooks.scheduled_tick = Some(hooks::Hook::Native(std::sync::Arc::new(hook)));
        self
    }

    /// Runs on random ticks (about every 68 seconds per block at the default tick speed), after the base's.
    /// Gives every state of the block random ticks.
    pub fn on_random_tick(mut self, hook: impl Fn(&hooks::TickContext<'_>) + Send + Sync + 'static) -> Self {
        self.hooks.random_tick = Some(hooks::Hook::Native(std::sync::Arc::new(hook)));
        self
    }

    /// The block's own work: runs every tick while it's awake, whether or not anyone looks (`BlockContext`: its slots
    /// and numbers, the world). Call `ctx.sleep()` when there's nothing to do; it wakes when something changes.
    pub fn on_block_tick(mut self, hook: impl Fn(&kept::BlockContext<'_>) + Send + Sync + 'static) -> Self {
        self.hooks.block_tick = Some(hooks::Hook::Native(std::sync::Arc::new(hook)));
        self
    }

    /// A WebAssembly mod's hooks, by number (`package.rs` replays them).
    pub(crate) fn wasm_hooks(mut self, wasm: hooks::WasmHooks) -> Self {
        self.hooks.set_wasm(wasm);
        self
    }

    /// The name players see on its item. Defaults to the name in title case ("ruby_ore" → "Ruby Ore"). The
    /// mod's `assets/<mod>/lang/*.json` wins where it has `block.<mod>.<name>` (players see it by translation
    /// key, as in vanilla); this is the text where no translation exists.
    pub fn name(mut self, display: &str) -> Self {
        self.display = Some(display.to_owned());
        self
    }

    /// Hardness and blast resistance together, as vanilla's `strength(x)` does.
    pub fn strength(self, value: f32) -> Self {
        self.configure(move |c| {
            c.destroy_time = value;
            c.explosion_resistance = value;
        })
    }

    /// How long it takes to break.
    pub fn hardness(self, value: f32) -> Self {
        self.configure(move |c| c.destroy_time = value)
    }

    /// How well it stands up to explosions.
    pub fn blast_resistance(self, value: f32) -> Self {
        self.configure(move |c| c.explosion_resistance = value)
    }

    /// How slippery it is (vanilla 0.6; ice 0.98).
    pub fn friction(self, value: f32) -> Self {
        self.configure(move |c| c.friction = value)
    }

    /// The light it gives in every state (0 to 15), instead of `copy_of`'s. `light_when` rules win over it.
    pub fn light(mut self, level: u8) -> Self {
        self.light.get_or_insert_with(settings::Light::default).base = level;
        self
    }

    /// The light it gives (0 to 15) in the states where `property` is `value`, as `light_when("lit", "true",
    /// 15)`; the last rule that matches wins, and other states give `light`'s level (none without it).
    pub fn light_when(mut self, property: &str, value: &str, level: u8) -> Self {
        self.light.get_or_insert_with(settings::Light::default).when.push((property.to_owned(), value.to_owned(), level));
        self
    }

    /// How it's mined: the tool that mines it fast and the tier it needs (`Tier::Wood`: any tool of that
    /// kind), as vanilla's `mineable/*` and `needs_*_tool` tags. Breaking it with anything else is slow,
    /// as in vanilla. Whether that drops anything is up to `drops` (the `correct_tool()` condition, which
    /// every preset includes). Without it, any tool mines it at the same speed and `correct_tool()` holds.
    pub fn mined_with(mut self, tool: loot::Tool, tier: loot::Tier) -> Self {
        self.mined = Some((tool, tier));
        self
    }

    /// Its sounds, by name or a mod's own: `.sounds(BlockSounds::new().step(chime))` changes one,
    /// `BlockSounds::of("minecraft:amethyst_block")` takes another block's.
    pub fn sounds(mut self, sounds: sounds::BlockSounds) -> Self {
        self.sounds = Some(sounds);
        self
    }

    /// Its sounds (one of `steel_registry::sound_types`; native mods only).
    pub fn sound(self, sound: SoundType) -> Self {
        self.configure(move |c| c.sound_type = sound)
    }

    /// What it drops: a preset (`Loot::itself()`, `Loot::ore(..)`, ...) or one spelled out (`Loot::new()`).
    /// The one place a block's drops are decided.
    pub fn drops(mut self, loot: loot::Loot) -> Self {
        self.loot = Some(loot);
        self
    }

    /// Any other setting, on SteelMC's `BlockConfig` (native mods only).
    pub fn configure(mut self, change: impl FnOnce(&mut BlockConfig) + 'static) -> Self {
        self.changes.push(Box::new(change));
        self
    }

    /// Adds the block. On a mistake the error is recorded (and reported once registration ends) and
    /// the returned handle is empty.
    pub fn register(mut self) -> ModBlock {
        let reg = self.reg;
        let Some(key) = reg.own_key(&self.name) else { return ModBlock(None) };
        let Some(copy_key) = self.copy_of else {
            reg.error(format_args!("block \"{key}\" needs `copy_of` (the vanilla block it starts from)"));
            return ModBlock(None);
        };
        let Some(source) = reg.vanilla_block_named(&copy_key, &format!("block \"{key}\": copy_of")) else {
            return ModBlock(None);
        };
        let looks_like = match &self.looks_like {
            None => source,
            Some(k) => match reg.vanilla_block_named(k, &format!("block \"{key}\": looks_like")) {
                Some(b) => b,
                None => return ModBlock(None),
            },
        };
        if reg.registry.blocks.by_key(&key).is_some() {
            reg.error(format_args!("block \"{key}\" is registered twice"));
            return ModBlock(None);
        }
        if let Some(why) = block_kinds::problem(reg.registry, source).filter(|_| !self.sign) {
            reg.error(format_args!("block \"{key}\" can't copy \"{copy_key}\": {why}"));
            return ModBlock(None);
        }
        if self.vanilla
            && let Some(why) = crate::behavior::block_behaviors::weld_partly_vanilla(source)
        {
            log::warn!(
                "[Weld API] block \"{key}\": vanilla_behavior() of \"{copy_key}\" is only partly vanilla, so some of it still \
                 acts on \"{copy_key}\" itself: {why}"
            );
        }
        let has_own = self.own.any() || self.hooks.placed_as.is_some();
        if has_own && self.vanilla {
            reg.error(format_args!("block \"{key}\" has states or a shape of its own and `vanilla_behavior()`: one or the other"));
            return ModBlock(None);
        }
        let own = if has_own {
            match own_states::build(reg.registry, source, self.own, self.light.as_ref()) {
                Ok(own) => Some(own),
                Err(problems) => {
                    for p in problems {
                        reg.error(format_args!("block \"{key}\": {p}"));
                    }
                    return ModBlock(None);
                }
            }
        } else {
            None
        };
        if own.is_none() && let Some(Err(why)) = self.light.as_ref().map(|l| l.check(source.properties)) {
            reg.error(format_args!("block \"{key}\": {why}"));
            return ModBlock(None);
        }
        if let Some(count) = own.as_ref().and_then(own_states::Made::many) {
            log::warn!("[Weld API] block \"{key}\" has {count} states; all mods' blocks share about 30,000");
        }
        if !self.vanilla && !own.as_ref().is_some_and(|o| o.placing.spec.grows.is_some()) && !block_kinds::tags(reg.registry, source).is_empty() && !source.properties.is_empty() {
            log::warn!("[Weld API] block \"{key}\" copies \"{copy_key}\" without `vanilla_behavior()`: it has its shape, but does nothing it does");
        }
        if self.keeps.shows_items() && !block_kinds::can_show(&source.key) {
            reg.error(format_args!("block \"{key}\" can't show items: a copy of \"{copy_key}\" can't, one of a plain block, an ore or a lamp can"));
            return ModBlock(None);
        }
        let in_hand = self.keeps.in_hand;
        let keeps = match self.keeps.plan(reg, &key, self.hooks.block_tick.is_some()) {
            Ok(keeps) => keeps,
            Err(problems) => {
                for p in problems {
                    reg.error(format_args!("block \"{key}\": {p}"));
                }
                return ModBlock(None);
            }
        };
        let states = own.as_ref().map_or_else(|| u32::from(source.state_count()), |o| u32::try_from(o.light.len()).unwrap_or(u32::MAX));
        let used = u32::from(reg.registry.blocks.next_state_id);
        if used + states > MAX_STATES {
            reg.error(format_args!(
                "block \"{key}\" needs {states} block state(s), but only {} of the {MAX_STATES} are left",
                MAX_STATES - used
            ));
            return ModBlock(None);
        }
        // The drops are `self.loot`, evaluated by the block's behaviour; the loot table key only names the
        // random sequence they draw from (no such table exists, so nothing else can drop by it).
        let table = Identifier::new(reg.owner, format!("blocks/{}", self.name));
        let mut config = copy_config(&source.config);
        config.loot_table = Some(Box::leak(Box::new(table.clone())));
        config.requires_correct_tool_for_drops = self.mined.is_some();
        for change in self.changes {
            change(&mut config);
        }
        if let Some(set) = &self.sounds {
            match sounds::of_block(reg, config.sound_type, set) {
                Ok(s) => config.sound_type = s,
                Err(why) => {
                    reg.error(format_args!("block \"{key}\": {why}"));
                    return ModBlock(None);
                }
            }
        }
        if !sounds::same(&config.sound_type, &source.config.sound_type) {
            reg.out.block_sounds.push((key.clone(), config.sound_type));
        }
        if keeps.is_some() {
            // SteelMC's pistons leave blocks with a block entity alone; the client must agree.
            config.push_reaction = steel_registry::blocks::behavior::PushReaction::Immoveable;
        }
        let display = self.display.unwrap_or_else(|| title_case(&self.name));
        let mut copied = copy_block(source, key.clone(), config);
        if let Some(own) = &own {
            own.put(&mut copied);
        }
        if self.hooks.random_tick.is_some() || !self.hooks.grows.is_empty() || own.as_ref().is_some_and(|o| o.placing.spec.grows.is_some()) {
            // Chunks only pick states marked randomly ticking (wasm.md §4).
            copied.randomly_ticking = steel_registry::blocks::StateBooleanData::TRUE;
        }
        let block: BlockRef = Box::leak(Box::new(copied));
        let first = steel_utils::BlockStateId(reg.registry.blocks.next_state_id);
        reg.registry.blocks.register(block);
        if let Some(own) = &own {
            reg.out.light.extend((first.0..).map(steel_utils::BlockStateId).zip(own.light.iter().copied()));
        } else if let Some(light) = &self.light {
            let table = light.table(&reg.registry.blocks, first, source.state_count());
            reg.out.light.extend((first.0..).map(steel_utils::BlockStateId).zip(table));
        }
        // Through the tag graph like every tag write. The `incorrect_for_*` tags are added by hand: vanilla has no
        // `needs_netherite_tool`, so a Netherite-tier block reaches them only this way (api.md 9a, bug D4b).
        if let Some((tool, tier)) = self.mined {
            let tags = [tool.mineable_tag()].into_iter().chain(tier.needs_tag()).chain(tier.incorrect_tags().iter().copied());
            for tag in tags {
                let id: Identifier = tag.parse().expect("vanilla tag names parse");
                if reg.registry.blocks.tag_keys().any(|k| *k == id) {
                    reg.tags.add("block", id.to_string(), data::tags::Source::call(reg.owner, &block.key));
                }
            }
        }
        // What rain, suffocating and a flow's direction go by in 26.3; a copy of a solid block is solid too.
        if block_kinds::solid(reg.registry, source) && own.as_ref().is_none_or(own_states::Made::solid) {
            reg.tags.add("block", "minecraft:blocks_motion_no_leaves".to_owned(), data::tags::Source::call(reg.owner, &block.key));
        }
        if self.vanilla {
            for tag in block_kinds::tags(reg.registry, source) {
                reg.tags.add("block", format!("minecraft:{tag}"), data::tags::Source::call(reg.owner, &block.key));
            }
        }
        if let Some(to) = &self.strips_to {
            reg.asked_strips.push((block, reg.full_name(to)));
        }
        for tree in &mut self.hooks.grows {
            *tree = reg.full_name(tree);
            reg.asked_trees.push((block.key.clone(), tree.clone()));
        }
        if self.sign {
            steel_registry::weld::add_sign(&mut reg.registry.block_entity_types, block, block_kinds::of(&source.key).0.contains("Hanging"));
        }
        reg.out.blocks.push(block);
        reg.out.drops.push(loot::Declared::new(self.loot, table, reg.owner));
        reg.out.look_alikes.push(LookAlike { kind: Kind::Block, modded: key.clone(), vanilla: looks_like.key.clone() });
        reg.out.client.push(ClientEntry {
            kind: Kind::Block,
            id: key,
            copy_of: source.key.clone(),
            looks_like: looks_like.key.clone(),
            name: display.clone(),
            block_item: false,
            model: None,
            block: Some(ClientBlock {
                destroy_time: block.config.destroy_time,
                explosion_resistance: block.config.explosion_resistance,
                friction: block.config.friction,
                requires_tool: block.config.requires_correct_tool_for_drops,
                used: self.hooks.used.is_some() || keeps.as_ref().is_some_and(|(_, menu)| menu.is_some()),
                immovable: keeps.is_some(),
                holds_items: keeps.as_ref().is_some_and(|(layout, _)| layout.holds),
            }),
            light: self.light,
            components: Vec::new(),
            egg_of: None,
            places: None,
            own: own.as_ref().map(|o| o.placing.json(block, self.hooks.placed_as.is_some())),
        });
        if block.properties.is_empty() || own.is_some() {
            reg.out.migrations.forgiving.push(migrate::Forgiving::of(block));
        }
        let own = own.map(|o| o.placing);
        let hooks = hooks::BlockHooks { two_high: own.as_ref().is_some_and(|o| o.spec.two_high), owner: hooks::ModRef::of(reg.owner), on: self.hooks, keeps: keeps.is_some(), holds: keeps.as_ref().is_some_and(|(layout, _)| layout.holds) };
        if let Some((layout, menu)) = keeps {
            let name = translated_name("block", &block.key, &display);
            reg.out.kept.insert(block.id(), kept::KeptBlock::new(block.key.clone(), layout, menu, in_hand, name, hooks.owner, hooks.on.block_tick.clone()));
        }
        reg.infos.push(BlockInfo { block, vanilla: self.vanilla, hooks, name: display, copy_of: source, looks_like, own });
        ModBlock(Some(reg.infos.len() - 1))
    }
}

/// An item being built; see `Registrar::item`.
#[must_use = "finish the item with .register()"]
pub struct ItemBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    name: String,
    display: Option<String>,
    copy_of: Option<String>,
    looks_like: Option<String>,
    model: Option<String>,
    settings: settings::ItemSettings,
    /// The extra slots it's worn in.
    worn: Vec<(String, worn_code::WornBuilder)>,
    /// The block it places.
    places: Option<ModBlock>,
    throws: Option<thrown::ThrowBuilder>,
    /// The screen it keeps the slots of.
    keeps: Option<menus::ModMenu>,
}

impl ItemBuilder<'_, '_> {
    gear::words::gear_words!(gear_spec);

    fn gear_spec(&mut self) -> &mut gear::GearSpec {
        &mut self.settings.gear
    }

    /// A right-click throws it: `.throws(|t| t.speed(2.0).damage(4.0).on_hit(|ev| ..))`. It flies and falls as a snowball, looks like the
    /// item, and one is used up. `player.throw(Item::new("gems:dart"))` throws one from code, any entity can. Start from `minecraft:snowball`,
    /// or from anything that has no use of its own.
    pub fn throws(mut self, how: impl FnOnce(thrown::ThrowBuilder) -> thrown::ThrowBuilder) -> Self {
        self.throws = Some(how(thrown::ThrowBuilder::default()));
        self
    }

    /// It holds an inventory, a bag: a right-click opens this screen, and what's put in its slots and bars stays in the item, wherever it
    /// goes. `on_button` works as in a block's screen. Bags stack to 1, and don't go into each other, shulker boxes or bundles.
    /// `player.open_held(hand)`, `.open_worn("back")` and `.stow(item)` work with it from code, and `held.kept()` tells what's in it. One
    /// with an `extra_slot` too is put on by a right-click while sneaking.
    pub fn keeps(mut self, menu: menus::ModMenu) -> Self {
        self.keeps = Some(menu);
        self.settings.stack_size = Some(1);
        self
    }

    /// It places this block, though it has a name of its own, as seeds do: `reg.item("tomato_seeds").copy_of("minecraft:wheat_seeds")
    /// .places(tomatoes)`. The block needs no `block_item` then.
    pub fn places(mut self, block: ModBlock) -> Self {
        self.places = Some(block);
        self
    }

    /// The vanilla item to start from (its components: stack size, food, tool, ...). Required.
    pub fn copy_of(mut self, key: &str) -> Self {
        self.copy_of = Some(key.to_owned());
        self
    }

    /// The vanilla item clients without the mod are shown. Defaults to `copy_of`.
    pub fn looks_like(mut self, key: &str) -> Self {
        self.looks_like = Some(key.to_owned());
        self
    }

    /// The name players see. Defaults to the name in title case ("ruby" → "Ruby"). The mod's
    /// `assets/<mod>/lang/*.json` wins where it has `item.<mod>.<name>` (players see it by translation key, as
    /// in vanilla); this is the text where no translation exists.
    pub fn name(mut self, display: &str) -> Self {
        self.display = Some(display.to_owned());
        self
    }

    /// The model players with Weld Client see it as (`"ore_pieces:item/piece"`, or a vanilla one like
    /// `"minecraft:item/iron_nugget"`). The bundle writes the item's definition for it, unless the mod ships
    /// `assets/<mod>/items/<name>.json` itself. Defaults to that file alone, as for any item. Lets items share
    /// a model, and gives items made in a loop (`blocks().each`) a look without a file per item.
    pub fn model(mut self, key: &str) -> Self {
        self.model = Some(key.to_owned());
        self
    }

    /// How many fit in a stack (1 to 99).
    pub fn stack_size(mut self, count: u32) -> Self {
        self.settings.stack_size = Some(i32::try_from(count).unwrap_or(i32::MAX));
        self
    }

    /// Wears out after this many uses; it then stacks to 1, as any item with durability (vanilla's rule).
    pub fn durability(mut self, uses: u32) -> Self {
        self.settings.durability = Some(i32::try_from(uses).unwrap_or(i32::MAX));
        self
    }

    /// Eaten for this much food and saturation (vanilla's bread: 5 and 0.6), as any food, unless `copy_of`
    /// is eaten its own way already.
    pub fn food(mut self, nutrition: u32, saturation: f32) -> Self {
        self.settings.food = Some((i32::try_from(nutrition).unwrap_or(i32::MAX), saturation));
        self
    }

    /// Lava and fire don't destroy it when dropped, as netherite.
    pub fn fire_resistant(mut self) -> Self {
        self.settings.fire_resistant = true;
        self
    }

    /// Changes an attribute of whoever wears or holds it: `.modifier("minecraft:max_health", Change::Add, 4.0, WornIn::Head)`.
    /// The mod's own attribute, vanilla's, or another mod's by name. As often as needed, on top of `copy_of`'s own.
    pub fn modifier(mut self, attribute: impl AsRef<str>, how: attributes::Change, amount: f64, worn_in: attributes::WornIn) -> Self {
        self.settings.modifiers.push((attribute.as_ref().to_owned(), how, amount, worn_in));
        self
    }

    /// It's an armor trim material: `.trim_material("example_gems:ruby")` for `data/example_gems/trim_material/ruby.json`,
    /// which may be `{}`, with its eight colours in `textures/palettes/trim/ruby.png` (step9g.md).
    pub fn trim_material(mut self, name: &str) -> Self {
        self.settings.trim_material = Some(name.to_owned());
        self
    }

    /// A jukebox plays it: `.plays(tune)` with a sound registered before is all it takes (Weld makes the song, as long as
    /// the `.ogg`), or name a song of `data/<mod id>/jukebox_song`.
    pub fn plays(mut self, song: impl AsRef<str>) -> Self {
        self.settings.plays = Some(song.as_ref().to_owned());
        self
    }

    /// The banner patterns it gives in a loom: a tag, `"#example_gems:pattern_item/gem"`, or one pattern of
    /// `data/<mod id>/banner_pattern` by name.
    pub fn banner_patterns(mut self, patterns: &str) -> Self {
        self.settings.banner_patterns = Some(patterns.to_owned());
        self
    }

    /// All the settings at once (a package's, collected through its interface).
    pub(crate) fn settings(mut self, settings: settings::ItemSettings) -> Self {
        self.settings = settings;
        self
    }

    /// Adds the item.
    pub fn register(mut self) -> ModItem {
        let reg = self.reg;
        let Some(key) = reg.own_key(&self.name) else { return ModItem(None) };
        let of_its_kind = self.settings.gear.like.map(|(gear, tier)| gear.vanilla(tier));
        if of_its_kind.is_some() && self.copy_of.is_some() {
            reg.error(format_args!("item \"{key}\" has both `copy_of` and `gear`: each says what it starts from"));
            return ModItem(None);
        }
        let Some(copy_key) = self.copy_of.or(of_its_kind) else {
            reg.error(format_args!("item \"{key}\" needs `copy_of` (the vanilla item it starts from)"));
            return ModItem(None);
        };
        let Some(source) = reg.vanilla_item_named(&copy_key, &format!("item \"{key}\": copy_of")) else {
            return ModItem(None);
        };
        let shown = match &self.looks_like {
            None => source,
            Some(k) => match reg.vanilla_item_named(k, &format!("item \"{key}\": looks_like")) {
                Some(i) => i,
                None => return ModItem(None),
            },
        };
        if reg.registry.items.by_key(&key).is_some() {
            reg.error(format_args!("item \"{key}\" is registered twice"));
            return ModItem(None);
        }
        let model = match self.model.map(|m| m.parse::<Identifier>().map_err(|_| m)) {
            None => None,
            Some(Ok(m)) => Some(m),
            Some(Err(m)) => {
                reg.error(format_args!("item \"{key}\": model \"{m}\" isn't a model key like \"{}:item/{}\"", key.namespace, key.path));
                return ModItem(None);
            }
        };
        let display = self.display.unwrap_or_else(|| title_case(&self.name));
        let mut item = Item::new(key.clone(), translated_name("item", &key, &display), source.craft_remainder.clone());
        Registrar::copy_components(&mut item, source, shown);
        let provides = data::decor::provides(reg, &key, &self.settings);
        let (items, vanilla_items) = (&reg.registry.items, reg.out.vanilla_items);
        let vanilla = |k: &str| k.parse::<Identifier>().ok().and_then(|k| items.by_key(&k)).filter(|i| i.id() < vanilla_items);
        let modifiers: Result<Vec<_>, String> =
            self.settings.modifiers.iter().enumerate().map(|(n, m)| attributes::item_modifier(reg, &key, n, m)).collect();
        let changed = modifiers.and_then(|m| {
            let mut changed = self.settings.apply(&mut item, m, vanilla)?;
            provides?.put(&mut item.components, &mut changed);
            Ok(changed)
        });
        let spec = std::mem::take(&mut self.settings.gear);
        let changed = changed.and_then(|mut c| gear::apply(reg, &key, &spec, &mut item, &mut c).map(|()| c));
        let components = match changed {
            Ok(c) => c,
            Err(why) => {
                reg.error(format_args!("item \"{key}\": {why}"));
                return ModItem(None);
            }
        };
        let placed = match self.places {
            None => None,
            // The block has told its own mistake.
            Some(ModBlock(None)) => return ModItem(None),
            Some(ModBlock(Some(i))) => Some(reg.infos[i].block),
        };
        if let Some(block) = placed.filter(|b| reg.registry.items.by_block(b).block.is_some_and(|has| std::ptr::eq(has, *b))) {
            reg.error(format_args!("item \"{key}\": places: \"{}\" already has an item", block.key));
            return ModItem(None);
        }
        item.block = placed;
        let item: ItemRef = Box::leak(Box::new(item));
        reg.registry.items.register(item);
        if let Some(block) = placed {
            reg.registry.items.register_block_item(block, item);
            reg.item_behaviors.push((reg.owner, item, Box::new(move |_: ItemRef| -> Box<dyn ItemBehavior> { Box::new(BlockItem::new(block)) })));
        }
        reg.out.items.push(item);
        gear::tag(reg, &spec, ModItem(Some(item)));
        if self.keeps.is_some() && (self.throws.is_some() || placed.is_some()) {
            reg.error(format_args!("item \"{key}\" both keeps a screen and is thrown or placed: a right-click does one of them"));
        }
        if let Some(throws) = self.throws {
            thrown::register(reg, item, throws);
        }
        if let Some(menu) = self.keeps {
            kept::bag::register(reg, item, menu, translated_name("item", &key, &display));
        }
        reg.wears(item, self.worn);
        reg.out.look_alikes.push(LookAlike { kind: Kind::Item, modded: key.clone(), vanilla: shown.key.clone() });
        reg.out.client.push(ClientEntry {
            kind: Kind::Item,
            id: key,
            copy_of: source.key.clone(),
            looks_like: shown.key.clone(),
            name: display,
            block_item: false,
            block: None,
            model,
            light: None,
            components,
            egg_of: None,
            places: placed.map(|b| b.key.clone()),
            own: None,
        });
        ModItem(Some(item))
    }
}

/// "ruby_ore" → "Ruby Ore".
pub(crate) fn title_case(name: &str) -> String {
    let last = name.rsplit('/').next().unwrap_or(name);
    last.split(['_', '-', '.'])
        .filter(|w| !w.is_empty())
        .map(|w| {
            let mut c = w.chars();
            c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// A copy of a block's settings. Written field by field on purpose: when SteelMC adds a field, this
/// stops compiling instead of silently leaving it out.
const fn copy_config(c: &BlockConfig) -> BlockConfig {
    BlockConfig {
        has_collision: c.has_collision,
        can_occlude: c.can_occlude,
        explosion_resistance: c.explosion_resistance,
        is_randomly_ticking: c.is_randomly_ticking,
        force_solid_off: c.force_solid_off,
        force_solid_on: c.force_solid_on,
        push_reaction: c.push_reaction,
        friction: c.friction,
        speed_factor: c.speed_factor,
        jump_factor: c.jump_factor,
        bounce_restitution: c.bounce_restitution,
        fall_distance_reduction: c.fall_distance_reduction,
        dynamic_shape: c.dynamic_shape,
        offset_type: c.offset_type,
        max_horizontal_offset: c.max_horizontal_offset,
        max_vertical_offset: c.max_vertical_offset,
        destroy_time: c.destroy_time,
        ignited_by_lava: c.ignited_by_lava,
        liquid: c.liquid,
        is_air: c.is_air,
        requires_correct_tool_for_drops: c.requires_correct_tool_for_drops,
        instrument: c.instrument,
        replaceable: c.replaceable,
        sound_type: c.sound_type,
        loot_table: c.loot_table,
    }
}

/// A new block with another block's data and its own key and config (field by field, as above).
fn copy_block(s: &Block, key: Identifier, config: BlockConfig) -> Block {
    Block {
        key,
        config,
        properties: s.properties,
        default_state_offset: s.default_state_offset,
        suffocating: s.suffocating,
        redstone_conductor: s.redstone_conductor,
        fluid_state: s.fluid_state,
        randomly_ticking: s.randomly_ticking,
        light_properties: s.light_properties,
        map_color: s.map_color,
        collision_shape: s.collision_shape,
        support_shape: s.support_shape,
        outline_shape: s.outline_shape,
        occlusion_shape: s.occlusion_shape,
        interaction_shape: s.interaction_shape,
        visual_shape: s.visual_shape,
        shape_offsets: s.shape_offsets,
        spawn_rule: s.spawn_rule,
        spawn_signal_source: s.spawn_signal_source,
        spawn_land_pathfinding: s.spawn_land_pathfinding,
        weld_shapes: None,
        id: OnceLock::new(),
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".to_owned())
}

/// Runs every mod's `register` (`super::REGISTER` is generated by Weld, in load order), then the
/// WebAssembly packages in `mods/` (see `package`), then stops the server with every mistake found, or
/// publishes what was registered.
fn register_all(registry: &mut Registry) {
    let mut reg = Registrar::new(registry);
    companion::declare(&mut reg);
    let instead = package::package_instead(&mut reg);
    let replaced = instead.as_ref().map(|p| p.id().to_owned());
    for &(id, register) in super::REGISTER {
        if replaced.as_deref() == Some(id) {
            log::warn!("[Weld API] mod `{id}`: its package is loaded instead of its woven code (WELD_PACKAGE_INSTEAD, a test setting)");
            continue;
        }
        reg.owner = id;
        reg.out.mods.push(id);
        if let Err(payload) = catch_unwind(AssertUnwindSafe(|| register(&mut reg))) {
            let message = panic_message(&*payload);
            reg.error(format_args!("`register` panicked: {message}"));
        }
    }
    #[cfg(test)]
    {
        writes::register_test_blocks(&mut reg);
        own_states::register_test_blocks(&mut reg);
    }
    #[cfg(test)]
    kept::tests::register_test_blocks(&mut reg);
    #[cfg(test)]
    changes::register_test_changes(&mut reg);
    #[cfg(test)]
    attributes::register_test_attributes(&mut reg);
    #[cfg(test)]
    effects_tests::register_test_effects(&mut reg);
    #[cfg(test)]
    mobs::tests::register_test_mobs(&mut reg);
    #[cfg(test)]
    worn::tests::register_test_slots(&mut reg);
    #[cfg(test)]
    worn_code::tests::register_test_items(&mut reg);
    #[cfg(test)]
    thrown::tests::register_test_items(&mut reg);
    #[cfg(test)]
    kept::bag::tests::register_test_items(&mut reg);
    #[cfg(test)]
    searches::tests::register_test_search(&mut reg);
    let woven: Vec<&str> = super::VERSIONS.iter().map(|(id, _)| *id).filter(|id| replaced.as_deref() != Some(*id)).collect();
    package::load_dir(&mut reg, std::path::Path::new(package::MODS_DIR), &woven, instead);
    collect_client_code(&mut reg, &woven);
    data_and_late_pass(&mut reg, &woven);
    loot::check_declared(&mut reg);
    own_states::check_names(&mut reg);
    kept::register_type(&mut reg);
    kept::bag::add_blocks(&mut reg);
    worn::apply(&mut reg);
    mobs::check_start(&mut reg);
    reg.build_tabs();
    let mistakes = reg.settings.mistakes();
    reg.errors.extend(mistakes);
    if !reg.errors.is_empty() {
        let list = reg.errors.iter().map(|e| format!("\n  - {e}")).collect::<String>();
        // The server's log is written by a task of its own, and a release build's panic ends the process before that
        // task gets to the panic's message: log the list and give it time, or the start stops without a reason.
        if !cfg!(test) {
            log::error!("Weld: the server can't start until this is fixed:{list}");
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
        panic!("Weld: registration failed:{list}");
    }
    *lock(&PENDING_BLOCK_BEHAVIORS) = block_behaviors_with_adapter(&mut reg);
    *lock(&PENDING_ITEM_BEHAVIORS) = std::mem::take(&mut reg.item_behaviors);
    events::freeze(std::mem::take(&mut reg.events));
    commands::freeze(std::mem::take(&mut reg.commands));
    std::mem::take(&mut reg.settings).publish();
    steel_registry::weld::set_light_overrides(&reg.out.light);
    steel_worldgen::weld::set(std::mem::take(&mut reg.out.structures.generators));
    steel_worldgen::weld::set_biomes(std::mem::take(&mut reg.out.places));
    steel_registry::weld::set_advancements(reg.out.advancements.all.clone());
    recipe_kinds::publish(std::mem::take(&mut reg.out.recipe_kinds));
    let _ = REGISTERED.set(reg.out);
    data::loot::check_order();
}

/// After every mod registered: the data files (api.md 9a: tags, resolved before the late pass, which reads them,
/// and after it, which may add to them), and the late pass (`changes`).
pub(crate) fn data_and_late_pass(reg: &mut Registrar<'_>, woven: &[&str]) {
    let mut files = data::files(reg, woven);
    block_set::recipes(&reg.out, &mut files);
    gear::recipes(&reg.out, &mut files);
    // Entries first: the tags name them.
    data::entries::apply(reg, &files);
    features::apply(reg, &files);
    woodwork::look_up(reg);
    // The tags name them, and which land they're in is told by tags.
    biomes::apply(reg, &files);
    data::read_tags(reg, &files);
    reg.resolve_tags(false);
    biomes::place(reg, false);
    reg.resolve_tags(false);
    // Loot files before the late pass: an override is the base every `change_drops` builds on.
    data::loot::apply(reg, &files);
    // Their chests name loot tables, and tags may name them.
    structures::apply(reg, &files);
    changes::run_late(reg);
    reg.resolve_tags(true);
    biomes::place(reg, true);
    dimensions::apply(reg);
    features::biomes(reg);
    spawning::look_up(reg);
    // Recipes last: they may name any item, and their tag ingredients and conditions need the resolved tags.
    data::recipes::apply(reg, &files);
    recipe_kinds::finish(reg);
    data::advancements::apply(reg, &files);
}

/// The client parts of the mods that registered (8f): the woven ones (`CLIENT_CODE`, built and checked by the
/// weave, checked again here: C5), then the packages' (checked when read).
pub(crate) fn collect_client_code(reg: &mut Registrar<'_>, woven: &[&str]) {
    let named = |id: &str, list: &[(&'static str, &'static str)]| list.iter().find(|(m, _)| *m == id).map(|(_, v)| *v);
    let mut code = Vec::new();
    for (id, source, wasm) in super::CLIENT_CODE.iter().filter(|(id, _, _)| woven.contains(id)) {
        if let Err(why) = client_check::check(wasm) {
            reg.errors.push(format!("mod `{id}`: {why}"));
            continue;
        }
        code.push(ClientCode {
            owner: id,
            name: named(id, super::NAMES).unwrap_or(id),
            version: named(id, super::VERSIONS).unwrap_or(""),
            source: (*source).to_owned(),
            wasm: Cow::Borrowed(wasm),
        });
    }
    for p in &mut reg.out.packages {
        if let Some((source, wasm)) = p.client.take() {
            code.push(ClientCode { owner: p.id, name: p.name, version: p.version, source, wasm: Cow::Owned(wasm) });
        }
    }
    reg.out.code = code;
}

/// Every modded block's behaviour: its base (the mod's own, `vanilla_behavior()`, or a plain block),
/// wrapped in the adapter.
fn block_behaviors_with_adapter(reg: &mut Registrar<'_>) -> Vec<(&'static str, BlockRef, MakeBlockBehavior)> {
    let mut own = std::mem::take(&mut reg.block_behaviors);
    let mut out: Vec<(&'static str, BlockRef, MakeBlockBehavior)> = Vec::new();
    for (i, info) in reg.infos.iter().enumerate() {
        let (block, source, vanilla, hooks) = (info.block, info.copy_of, info.vanilla, info.hooks.clone());
        let placing = info.own.clone().map(|placing| (placing, info.hooks.clone()));
        let owner = reg.out.drops[i].owner;
        let base: MakeBlockBehavior = match own.iter().position(|(_, b, _)| std::ptr::eq(*b, block)) {
            Some(at) => own.swap_remove(at).2,
            None if vanilla => Box::new(move |block| {
                crate::behavior::block_behaviors::weld_vanilla_behavior(source, block)
                    .unwrap_or_else(|| Box::new(DefaultBlockBehavior::new(block)))
            }),
            None => match placing {
                Some((placing, hooks)) => Box::new(move |block| Box::new(own_states::OwnBlock { block, placing, hooks })),
                None => Box::new(|block| Box::new(DefaultBlockBehavior::new(block))),
            },
        };
        out.push((owner, block, Box::new(move |block| Box::new(adapter::ModBlockBehavior::new(base(block), hooks)))));
    }
    out
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Makes each behaviour, naming the mod if one panics. Later entries win (a mod's own item behaviour
/// replaces the automatic `BlockItem`).
fn make_all<E: Copy, B>(pending: Vec<(&'static str, E, Box<dyn FnOnce(E) -> B + Send>)>, mut set: impl FnMut(E, B)) {
    for (owner, entry, make) in pending {
        match catch_unwind(AssertUnwindSafe(|| make(entry))) {
            Ok(behavior) => set(entry, behavior),
            Err(payload) => panic!("Weld: mod `{owner}`'s behaviour panicked: {}", panic_message(&*payload)),
        }
    }
}

/// Hook (`arg` on `resolve_worlds` in `Server::new_with_commands`): remembers the save root for the
/// start check.
pub fn capture_save_root(worlds: &crate::config::ResolvedWorldsConfig) -> &crate::config::ResolvedWorldsConfig {
    *lock(&content::SAVE_ROOT) = Some(worlds.save_path.clone());
    question::capture_worlds(worlds);
    worlds
}

/// Hook (`after` the same call): the start check. Before any world loads, compares the save's content
/// list with this server's content, and turns the result into SteelMC's own clean start error on any
/// problem.
pub fn start_check(
    result: &mut Result<rustc_hash::FxHashMap<steel_utils::Identifier, crate::chunk_saver::registry::WorldStorageOutput>, String>,
) {
    if result.is_err() {
        return;
    }
    let Some(root) = lock(&content::SAVE_ROOT).take() else { return };
    // The save's lock comes first, for the server's life (removal.md §1): a second server on this save stops.
    if let Err(message) = swap::hold(&root) {
        *result = Err(message);
        return;
    }
    let Ok(outputs) = result.as_ref() else { return };
    let outcome = match registered() {
        // the whole removal path (resume, the question, the removal), then the content list (see `question`)
        Some(registered) => question::start_server(&root, outputs, registered).and_then(|()| dimensions::gone::settle(&root)),
        None => Err("Weld: the registry wasn't built through Weld's hook, so the start check can't run".to_owned()),
    };
    // The bundle's component values, encoded now so a failure stops the start (not the first join).
    let outcome = outcome.and_then(|()| match bundle::patches() {
        Some(Err(why)) => Err(format!("Weld: the content bundle can't be built: {why}")),
        _ => Ok(()),
    });
    let outcome = outcome.and_then(|()| {
        let missing = registered().map(|r| bundle::missing_sprites(r, &bundle::asset_paths(r))).unwrap_or_default();
        if missing.is_empty() { Ok(()) } else { Err(format!("Weld: the content bundle can't be built: {}", missing.join("; "))) }
    });
    if let (Ok(()), Some(r)) = (&outcome, registered()) {
        let assets = bundle::assets(r);
        for why in sounds::warnings(r, &assets).into_iter().chain(particles::warnings(r, &assets)).chain(effects::warnings(r, &assets)).chain(block_set::warnings(r, &assets)).chain(gear::warnings(r, &assets)).chain(data::entries::warnings(&r.data, &steel_registry::REGISTRY, &assets)) {
            log::warn!("[Weld API] {why}");
        }
    }
    match outcome {
        Ok(()) => log::info!("[Weld API] start check passed ({})", root.join(content::FILE).display()),
        Err(message) => *result = Err(message),
    }
}

/// Hook (`head` on `ChunkStorage::resolve_block_state`): see `migrate`.
pub fn resolve_block_state(
    chunk: &mut &crate::chunk_saver::PersistentChunk<'_>,
    index: &mut u16,
) -> Option<std::io::Result<steel_utils::BlockStateId>> {
    migrate::resolve_block_state(chunk, index)
}

/// Hook (`arg` on `register_block_behaviors` in `init_behaviors`): adds the mods' block behaviours.
pub fn block_behaviors(registry: &mut BlockBehaviorRegistry) -> &mut BlockBehaviorRegistry {
    let pending = std::mem::take(&mut *lock(&PENDING_BLOCK_BEHAVIORS));
    make_all(pending, |block, behavior| registry.set_behavior(block, behavior));
    registry
}

/// Hook (`arg` on `register_item_behaviors` in `init_behaviors`): adds the mods' item behaviours.
pub fn item_behaviors(registry: &mut ItemBehaviorRegistry) -> &mut ItemBehaviorRegistry {
    let pending = std::mem::take(&mut *lock(&PENDING_ITEM_BEHAVIORS));
    make_all(pending, |item, behavior| registry.set_behavior(item, behavior));
    registry
}

/// Installs the registration hook before `main`, so every path that builds the registry runs it.
#[ctor::ctor(unsafe)]
fn install_register_hook() {
    steel_registry::weld::set_register_hook(register_all);
}

/// How much of the room for block states each mod takes: all the mods of a server share it.
pub(crate) fn states_used(r: &Registered) -> Vec<String> {
    let mut by: Vec<(&str, u32, u32)> = Vec::new();
    for block in &r.blocks {
        let owner = &*block.key.namespace;
        let states = u32::from(block.state_count());
        match by.iter_mut().find(|(o, _, _)| *o == owner) {
            Some((_, blocks, all)) => (*blocks, *all) = (*blocks + 1, *all + states),
            None => by.push((owner, 1, states)),
        }
    }
    let used = u32::from(r.vanilla_states) + by.iter().map(|(_, _, s)| s).sum::<u32>();
    let mut out: Vec<String> = by.iter().map(|(o, blocks, states)| format!("mod `{o}`: {blocks} block(s), {states} block states")).collect();
    if !out.is_empty() {
        out.push(format!("{} of {MAX_STATES} block states are left for more", MAX_STATES.saturating_sub(used)));
    }
    out
}

pub fn init() {
    settings_file::write_files();
    match registered() {
        Some(r) => log::info!(
            "[Weld API] {} mod(s) registered {} block(s) and {} item(s); {} WebAssembly mod(s) loaded from {}/",
            r.mods.len(),
            r.blocks.len(),
            r.items.len(),
            r.packages.len(),
            package::MODS_DIR
        ),
        None => log::warn!("[Weld API] the registration hook never ran (was its constructor dropped by the linker?)"),
    }
    if let Some(r) = registered() {
        for line in block_set::told(r) {
            log::info!("[Weld API] {line}");
        }
        for line in states_used(r) {
            log::info!("[Weld API] {line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use steel_registry::{REGISTRY, Registry, RegistryExt};

    use crate::bootstrap::init_globals;

    #[test]
    fn the_hook_runs_when_the_registry_is_built() {
        init_globals();
        let r = super::registered().expect("the registration hook ran");
        let expected: Vec<&str> = super::super::REGISTER.iter().map(|(id, _)| *id).collect();
        assert_eq!(r.mods, expected, "every registering mod ran, in load order");
    }

    #[test]
    fn vanilla_ids_do_not_shift() {
        init_globals();
        let r = super::registered().expect("the registration hook ran");
        let vanilla = Registry::new_vanilla();
        assert_eq!(vanilla.blocks.len(), r.vanilla_blocks);
        assert_eq!(vanilla.items.len(), r.vanilla_items);
        assert_eq!(vanilla.blocks.next_state_id, r.vanilla_states);
        for (id, block) in vanilla.blocks.iter() {
            assert_eq!(REGISTRY.blocks.id_from_key(&block.key), Some(id), "{}", block.key);
            assert_eq!(REGISTRY.blocks.get_base_state_id(block), vanilla.blocks.get_base_state_id(block));
        }
        for (id, item) in vanilla.items.iter() {
            assert_eq!(REGISTRY.items.id_from_key(&item.key), Some(id), "{}", item.key);
        }
        for block in &r.blocks {
            assert!(steel_registry::RegistryEntry::id(*block) >= r.vanilla_blocks, "{} is after vanilla", block.key);
        }
    }

    /// A Registrar over a fresh vanilla registry, as mod `t`.
    fn check(register: impl FnOnce(&mut super::Registrar)) -> Vec<String> {
        let mut registry = Registry::new_vanilla();
        let mut reg = super::Registrar::new(&mut registry);
        reg.owner = "t";
        register(&mut reg);
        reg.resolve_tags(true);
        reg.errors
    }

    #[test]
    fn a_copied_block_keeps_its_source_and_gets_the_mods_name() {
        let mut registry = Registry::new_vanilla();
        let vanilla_states = registry.blocks.next_state_id;
        let mut reg = super::Registrar::new(&mut registry);
        reg.owner = "t";
        let ore = reg
            .block("ruby_ore")
            .copy_of("minecraft:diamond_ore")
            .looks_like("minecraft:redstone_ore")
            .strength(4.0)
            .mined_with(super::loot::Tool::Pickaxe, super::loot::Tier::Iron)
            .register();
        let item = reg.block_item(ore);
        reg.resolve_tags(true);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let out = std::mem::take(&mut reg.out);
        let block = out.blocks[0];
        assert_eq!(block.key.to_string(), "t:ruby_ore");
        assert_eq!(block.config.destroy_time, 4.0);
        // its drops are its own (`.drops`), drawing from its own random sequence, not diamond ore's table
        assert_eq!(block.config.loot_table.map(ToString::to_string).as_deref(), Some("t:blocks/ruby_ore"));
        assert!(block.config.requires_correct_tool_for_drops, "mined_with sets the tool rule");
        // the client is told the same, not diamond ore's settings (or it predicts breaks the server refuses)
        let client = out.client[0].block.expect("a block's entry has its settings");
        assert_eq!((client.destroy_time, client.requires_tool), (4.0, true));
        assert_eq!(out.client[1].block, None, "its item has none");
        assert_eq!(registry.blocks.get_base_state_id(block).0, vanilla_states, "first modded state follows vanilla");
        let item = item.get().expect("item registered");
        assert_eq!(registry.items.by_block(block).key, item.key);
        assert_eq!(
            item.components.get_ref(super::ITEM_NAME),
            Some(&super::translated_name("block", &block.key, "Ruby Ore")),
            "named by its translation key, with its name as the fallback"
        );
        let text = format!("{:?}", super::translated_name("item", &block.key, "Ruby"));
        assert!(text.contains("item.t.ruby_ore") && text.contains("Ruby"), "{text}");
        assert_eq!(
            item.components.get_ref(super::ITEM_MODEL).map(ToString::to_string).as_deref(),
            Some("minecraft:redstone_ore"),
            "drawn as the look-alike's item"
        );
        assert_eq!(out.look_alikes[0].vanilla.to_string(), "minecraft:redstone_ore");
        for tag in ["minecraft:mineable/pickaxe", "minecraft:needs_iron_tool", "minecraft:incorrect_for_stone_tool", "minecraft:incorrect_for_wooden_tool"] {
            let tag: steel_utils::Identifier = tag.parse().unwrap();
            assert!(steel_registry::TaggedRegistryExt::is_in_tag(&registry.blocks, block, &tag), "{tag}");
        }
    }

    /// Item settings (client.md 8a): set on the server's item, and the client's patch is exactly what differs
    /// from `copy_of`'s components (bug A1).
    #[test]
    fn item_settings_change_the_item_and_its_patch_is_the_difference() {
        use steel_registry::data_components::vanilla_components::{CONSUMABLE, DAMAGE_RESISTANT, FOOD, MAX_DAMAGE, MAX_STACK_SIZE};
        let mut registry = Registry::new_vanilla();
        let mut reg = super::Registrar::new(&mut registry);
        reg.owner = "t";
        let pearl = reg.item("pearl").copy_of("minecraft:ender_pearl").register();
        let snack = reg.item("snack").copy_of("minecraft:emerald").stack_size(16).food(4, 0.3).fire_resistant().register();
        let blade = reg.item("blade").copy_of("minecraft:stick").durability(250).register();
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let (pearl, snack, blade) = (pearl.get().unwrap(), snack.get().unwrap(), blade.get().unwrap());
        assert_eq!(pearl.components.get(MAX_STACK_SIZE), Some(16), "copy_of's components");
        assert!(reg.out.client[0].components.is_empty(), "nothing beyond copy_of's: no patch, format 2");
        assert_eq!(snack.components.get(MAX_STACK_SIZE), Some(16));
        assert_eq!(snack.components.get(FOOD).map(|f| format!("{f:?}")), steel_registry::data_components::components::FoodProperties::new(4, 0.3, false).ok().map(|f| format!("{f:?}")));
        assert!(snack.components.has(CONSUMABLE) && snack.components.has(DAMAGE_RESISTANT), "eaten as bread, resists fire as netherite");
        let keys = |i: usize| reg.out.client[i].components.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(keys(1), ["minecraft:consumable", "minecraft:damage_resistant", "minecraft:food", "minecraft:max_stack_size"]);
        let patch = super::settings::item_patch(snack, &reg.out.client[1].components[3..], &reg.registry.data_components);
        assert_eq!(patch, Ok(vec![(MAX_STACK_SIZE.key().clone(), Some(vec![16]))]), "vanilla's network form (a VarInt)");
        assert_eq!((blade.components.get(MAX_DAMAGE), blade.components.get(MAX_STACK_SIZE)), (Some(250), Some(1)));
        assert_eq!(keys(2), ["minecraft:damage", "minecraft:max_damage", "minecraft:max_stack_size"]);
        assert_eq!(reg.out.bundle_format(), 3);
    }

    /// Creative tabs (client.md 8b): one per mod with items, named after the mod, its first item on it,
    /// unless the mod says otherwise; a wrong icon, or a tab without items, stops the server (bug T1).
    #[test]
    fn each_mod_with_items_gets_a_creative_tab() {
        let mut registry = Registry::new_vanilla();
        let mut reg = super::Registrar::new(&mut registry);
        for owner in ["t", "u", "v"] {
            reg.owner = owner;
            reg.out.mods.push(owner);
        }
        reg.owner = "t";
        let _ = reg.item("ruby").copy_of("minecraft:diamond").register();
        let lamp = reg.block("lamp").copy_of("minecraft:redstone_lamp").register();
        reg.block_item(lamp);
        reg.owner = "u";
        let _ = reg.item("shard").copy_of("minecraft:stick").register();
        reg.creative_tab().icon("minecraft:emerald").name("Shards");
        reg.build_tabs();
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let tab = |i: usize| {
            let t = &reg.out.tabs[i];
            (t.owner, t.icon.to_string(), t.name.as_str(), t.items.iter().map(ToString::to_string).collect::<Vec<_>>())
        };
        assert_eq!(reg.out.tabs.len(), 2, "v has no items: no tab");
        assert_eq!(tab(0), ("t", "t:ruby".to_owned(), "t", vec!["t:ruby".to_owned(), "t:lamp".to_owned()]), "block items too");
        assert_eq!(tab(1), ("u", "minecraft:emerald".to_owned(), "Shards", vec!["u:shard".to_owned()]));
        assert_eq!(reg.out.bundle_format(), 4);

        let mut registry = Registry::new_vanilla();
        let mut reg = super::Registrar::new(&mut registry);
        reg.out.mods.extend(["t", "u"]);
        reg.owner = "t";
        let _ = reg.item("ruby").copy_of("minecraft:diamond").register();
        reg.creative_tab().icon("sapphire");
        reg.owner = "u";
        reg.creative_tab().name("Empty");
        reg.build_tabs();
        assert_eq!(
            reg.errors,
            ["mod `t`: creative_tab: icon \"sapphire\" is not an item", "mod `u`: creative_tab: the mod has no items to show"]
        );
    }

    /// Vanilla's rules, checked at start so a mod can't lock every player out at join (bug A4).
    #[test]
    fn item_settings_vanilla_refuses_are_refused_at_start() {
        let errors = check(|reg| {
            let _ = reg.item("a").copy_of("minecraft:iron_sword").stack_size(16).register();
            let _ = reg.item("b").copy_of("minecraft:stick").durability(10).stack_size(8).register();
            let _ = reg.item("c").copy_of("minecraft:stick").stack_size(100).register();
            let _ = reg.item("d").copy_of("minecraft:stick").durability(0).register();
            let _ = reg.item("e").copy_of("minecraft:stick").food(2, f32::NAN).register();
        });
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert!(errors[0].contains("item \"t:a\": has durability and stacks to 16"), "{errors:?}");
        assert!(errors[1].contains("stacks to 8") && errors[2].contains("1 to 99") && errors[3].contains("at least 1"), "{errors:?}");
        assert!(errors[4].contains("saturation"), "{errors:?}");
    }

    /// Block light (client.md 8a): every state, or per a property; the server's light lookups see it.
    #[test]
    fn block_light_is_per_state_and_checked() {
        let mut registry = Registry::new_vanilla();
        let mut reg = super::Registrar::new(&mut registry);
        reg.owner = "t";
        let _ = reg.block("glow").copy_of("minecraft:stone").light(9).register();
        let _ = reg.block("lamp").copy_of("minecraft:redstone_lamp").light_when("lit", "true", 12).register();
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        let out = std::mem::take(&mut reg.out);
        let glow = registry.blocks.get_base_state_id(out.blocks[0]);
        let lamp = registry.blocks.get_base_state_id(out.blocks[1]);
        let light: std::collections::HashMap<u16, u8> = out.light.iter().map(|(s, l)| (s.0, l.light_emission)).collect();
        assert_eq!(light[&glow.0], 9);
        for offset in 0..2 {
            let state = steel_utils::BlockStateId(lamp.0 + offset);
            let lit = registry.blocks.get_property_str(state, "lit") == Some("true");
            assert_eq!(light[&state.0], if lit { 12 } else { 0 }, "{offset}");
        }
        assert_eq!(out.client[1].light.as_ref().map(|l| l.when.len()), Some(1), "the client gets the rules");

        let errors = check(|reg| {
            let _ = reg.block("a").copy_of("minecraft:stone").light(16).register();
            let _ = reg.block("b").copy_of("minecraft:stone").light_when("lit", "true", 3).register();
            let _ = reg.block("c").copy_of("minecraft:redstone_lamp").light_when("lit", "maybe", 3).register();
        });
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors[0].contains("0 to 15") && errors[1].contains("no property \"lit\"") && errors[2].contains("no value \"maybe\""), "{errors:?}");
    }

    #[test]
    fn without_mined_with_any_tool_is_correct() {
        let mut registry = Registry::new_vanilla();
        let mut reg = super::Registrar::new(&mut registry);
        reg.owner = "t";
        let _ = reg.block("soft_ore").copy_of("minecraft:diamond_ore").register();
        assert!(!reg.out.blocks[0].config.requires_correct_tool_for_drops, "not copied from diamond ore");
    }

    #[test]
    fn partly_vanilla_blocks_are_known_with_the_reason() {
        use crate::behavior::block_behaviors::weld_partly_vanilla as why;
        use steel_registry::vanilla_blocks as b;
        assert!(why(&b::PUMPKIN_STEM).unwrap().contains("other vanilla blocks (attached_pumpkin_stem, pumpkin)"));
        assert!(why(&b::COPPER_BLOCK).unwrap().contains("weathering table"));
        assert!(why(&b::SCAFFOLDING).unwrap().contains("scaffolding_block.rs"));
        // what the ruby mod copies acts fully as vanilla
        assert_eq!(why(&b::DIAMOND_ORE), None);
        assert_eq!(why(&b::REDSTONE_LAMP), None);
        // a mineshaft placing oak logs, or a test naming them, isn't partly vanilla
        assert_eq!(why(&b::OAK_LOG), None);
    }

    #[test]
    fn drop_and_behaviour_mistakes_are_errors() {
        use super::loot::Loot;
        let mut registry = Registry::new_vanilla();
        let mut reg = super::Registrar::new(&mut registry);
        reg.owner = "t";
        let _ = reg.block("chest").copy_of("minecraft:chest").vanilla_behavior().register();
        let both = reg.block("lamp").copy_of("minecraft:redstone_lamp").vanilla_behavior().drops(Loot::nothing()).register();
        reg.block_behavior(both, |b| Box::new(crate::behavior::DefaultBlockBehavior::new(b)));
        let _ = reg.block("gem_ore").copy_of("minecraft:stone").drops(Loot::ore("t:no_gem")).register();
        let _ = reg.block("door").copy_of("minecraft:oak_door").drops(Loot::like("t:not_vanilla")).register();
        super::loot::check_declared(&mut reg);
        let expected = [
            "\"t:chest\" can't copy \"minecraft:chest\": it needs a block entity",
            "\"t:lamp\" has both vanilla_behavior() and block_behavior",
            "\"t:gem_ore\" drops \"t:no_gem\", which is not an item",
            "\"t:gem_ore\" drops itself but has no item",
            "Loot::like \"t:not_vanilla\" is not a vanilla block",
            "\"t:door\" drops itself but has no item",
        ];
        assert_eq!(reg.errors.len(), expected.len(), "{:#?}", reg.errors);
        for (e, want) in reg.errors.iter().zip(expected) {
            assert!(e.contains(want), "{e:?} should contain {want:?}");
        }
    }

    #[test]
    fn mistakes_are_collected_and_name_the_mod() {
        let errors = check(|reg| {
            let _ = reg.block("ore").copy_of("minecraft:diamond_or").register();
            let _ = reg.block("Bad Name").copy_of("minecraft:stone").register();
            let _ = reg.block("no_source").register();
            let _ = reg.block("twice").copy_of("minecraft:stone").register();
            let _ = reg.block("twice").copy_of("minecraft:stone").register();
            let _ = reg.item("gem").copy_of("minecraft:diamond").looks_like("minecraft:stone_ore").register();
            let ok = reg.block("fine").copy_of("minecraft:stone").register();
            reg.block_tag("minecraft:no_such_tag", ok);
        });
        let expected = [
            "\"minecraft:diamond_or\" is not a vanilla block",
            "\"Bad Name\" is not a valid name",
            "needs `copy_of`",
            "\"t:twice\" is registered twice",
            "\"minecraft:stone_ore\" is not a vanilla item",
            "\"minecraft:no_such_tag\" doesn't exist",
        ];
        assert_eq!(errors.len(), expected.len(), "{errors:#?}");
        for (e, want) in errors.iter().zip(expected) {
            assert!(e.starts_with("mod `t`: ") && e.contains(want), "{e:?} should contain {want:?}");
        }
    }

    /// Bug D4b: vanilla has no `needs_netherite_tool`, so the tiers below are added by hand, through the graph.
    #[test]
    fn a_netherite_tier_block_drops_nothing_for_a_diamond_pickaxe() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = super::Registrar::new(&mut registry);
        reg.owner = "t";
        let _ = reg.block("hard").copy_of("minecraft:obsidian").mined_with(super::loot::Tool::Pickaxe, super::loot::Tier::Netherite).register();
        reg.resolve_tags(true);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        drop(reg);
        let block = registry.blocks.by_key(&"t:hard".parse().unwrap()).unwrap();
        for tool in ["wooden", "gold", "stone", "copper", "iron", "diamond"] {
            let tag: steel_utils::Identifier = format!("minecraft:incorrect_for_{tool}_tool").parse().unwrap();
            assert!(steel_registry::TaggedRegistryExt::is_in_tag(&registry.blocks, block, &tag), "{tag}");
        }
        let tag: steel_utils::Identifier = "minecraft:mineable/pickaxe".parse().unwrap();
        assert!(steel_registry::TaggedRegistryExt::is_in_tag(&registry.blocks, block, &tag));
    }

    /// Bug D5: a call may name a tag the mod's own data file creates (calls run first, tags are checked after).
    #[test]
    fn a_tag_call_may_name_a_tag_a_file_creates() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = super::Registrar::new(&mut registry);
        reg.owner = "t";
        let gem = reg.item("gem").copy_of("minecraft:diamond").register();
        reg.item_tag("c:gems/gem", gem);
        let file = super::data::tags::read_file("t", "data/c/tags/item/gems/gem.json", br#"{"values": []}"#, None).unwrap().unwrap();
        reg.tags.add("item", "c:gems/gem".into(), file);
        let menu = reg.menu("box").size(176, 166);
        let _ = menu.slot("in", 8, 8).accepts_tag("c:gems/gem").register();
        reg.resolve_tags(true);
        assert!(reg.errors.is_empty(), "{:?}", reg.errors);
        drop(reg);
        let tag: steel_utils::Identifier = "c:gems/gem".parse().unwrap();
        let gem = registry.items.by_key(&"t:gem".parse().unwrap()).unwrap();
        assert!(steel_registry::TaggedRegistryExt::is_in_tag(&registry.items, gem, &tag));
    }

    #[test]
    fn running_out_of_block_states_is_an_error_not_a_wrap() {
        let mut registry = Registry::new_vanilla();
        registry.blocks.next_state_id = u16::MAX - 1;
        let mut reg = super::Registrar::new(&mut registry);
        reg.owner = "t";
        let _ = reg.block("fits").copy_of("minecraft:stone").register();
        let _ = reg.block("too_many").copy_of("minecraft:oak_stairs").register();
        assert_eq!(reg.errors.len(), 1, "{:?}", reg.errors);
        assert!(reg.errors[0].contains("\"t:too_many\" needs 80 block state(s), but only 0"), "{:?}", reg.errors);
    }

    #[test]
    fn names_are_title_cased() {
        assert_eq!(super::title_case("ruby_ore"), "Ruby Ore");
        assert_eq!(super::title_case("gems/blue-gem"), "Blue Gem");
    }
}
