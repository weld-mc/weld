//! Commands (design api.md 9d-1): a mod describes a command tree when it registers, and Weld builds it into
//! SteelMC's own command tree when the dispatcher is made, so tab completion, `/execute` and the console treat
//! it as a built-in.
//!
//! ```ignore
//! reg.command("gems")
//!     .everyone()
//!     .executes(|cmd| { cmd.reply("You've mined 3 rubies."); Ok(3) })
//!     .then(literal("reset").needs_permission()
//!         .then(argument("player", Arg::player()).executes(|cmd| {
//!             let who = cmd.player("player")?;
//!             cmd.reply(&format!("Reset {}'s rubies.", who.name));
//!             Ok(1)
//!         })))
//!     .register();
//! ```
//!
//! - A command's permission is `<mod>.command.<name>`; ops have it, others only when a group gives it, unless the
//!   mod says `.everyone()` (then allowed unless a group denies it). `.needs_permission()` on a literal gives that
//!   path its own key, `<mod>.command.<name>.<path>`, scoped as SteelMC's built-ins are: allowing the command
//!   allows it too, unless it's denied itself.
//! - Arguments are SteelMC's own parsers (vanilla's parsing, highlighting and completion), read by name.
//! - The executor's `Err` is the command's red reply; the changes it made before are kept, as in vanilla. A
//!   panic (outside release builds) or a package's trap is a mod failure.
//! - Executors are timed per call (`/execute as @e run` calls one per entity in a tick); suggestion hooks share
//!   a per-tick budget, and going over it only skips them.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use simdnbt::owned::NbtTag;
use steel_utils::nbt::to_canonical_snbt;
use steel_utils::text::DisplayResolutor;
use text_components::TextComponent;

use crate::command::brigadier::{ArgumentType, CommandNodeBuilder, CommandSyntaxError, SuggestionsBuilder};
use crate::command::execution::{
    BlockPredicate, CommandSource, GameProfileArgument, ItemPredicate, ScoreHolderWildcard, SteelArgumentType, SteelCommandContext,
    SteelCommandRuntime, SteelSuggestionContext, argument as steel_argument, literal as steel_literal, suggest_list,
};
use crate::command::registration::{CommandDispatcherBuilder, CommandRegistration, CommandRegistrationError, RegisteredCommandDispatcher};
use crate::entity::{Entity, SharedEntity};
use crate::permission::PermissionSegment;
use crate::player::Player;

use super::events::Who;
use super::events_ii::{EntityView, OnlinePlayer};
use super::hooks::{CommandRun, Held, Hook, Limits, ModRef, Pos, State, World};

// ---- What a mod builds ----

/// A command's executor: the command's result (what `/execute store` sees), or its red reply.
pub(crate) type CommandHook = Arc<dyn Fn(&CommandEvent<'_>) -> Result<i32, CommandError> + Send + Sync>;
/// A suggestion hook: every candidate for the argument (Weld keeps those matching what's typed).
pub(crate) type SuggestHook = Arc<dyn Fn(&SuggestContext) -> Vec<String> + Send + Sync>;

/// An argument's kind: `Arg::int(1, 64)`, `Arg::player()`, `Arg::block_state()`. Each is SteelMC's (vanilla's)
/// own parser; read the value with the getter its doc names.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arg(pub(crate) ArgKind);

/// Every argument kind, by its name (the name a package sends).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ArgKind {
    Bool,
    Int(i32, i32),
    Long(i64, i64),
    Float(f32, f32),
    Double(f64, f64),
    Word,
    Text,
    Rest,
    Message,
    IntRange,
    Time(i32),
    Pos,
    Vec3,
    Vec2,
    Rotation,
    Swizzle,
    Heightmap,
    EntityAnchor,
    World,
    Domain,
    Entity,
    Entities,
    Player,
    Players,
    Profiles,
    ScoreHolder,
    ScoreHolders,
    Objective,
    EntityType,
    EntityTag,
    BlockState,
    BlockTest,
    Item,
    ItemTest,
    TextComponent,
    Nbt,
    NbtPath,
    Biome,
    Structure,
    Enchantment,
    MobEffect,
    DamageType,
    Sound,
    Advancement,
    WorldClock,
    Timeline,
    TimeMarker,
    StorageKey,
    GameMode,
    SwingAnimation,
}

impl Arg {
    /// `true` or `false`. Read with `bool`.
    #[must_use]
    pub const fn bool() -> Self {
        Self(ArgKind::Bool)
    }
    /// A whole number from `min` to `max`. Read with `int`.
    #[must_use]
    pub const fn int(min: i32, max: i32) -> Self {
        Self(ArgKind::Int(min, max))
    }
    /// A 64-bit whole number. Read with `long`.
    #[must_use]
    pub const fn long(min: i64, max: i64) -> Self {
        Self(ArgKind::Long(min, max))
    }
    /// A decimal number (32-bit). Read with `float`.
    #[must_use]
    pub const fn float(min: f32, max: f32) -> Self {
        Self(ArgKind::Float(min, max))
    }
    /// A decimal number from `min` to `max`. Read with `double`.
    #[must_use]
    pub const fn double(min: f64, max: f64) -> Self {
        Self(ArgKind::Double(min, max))
    }
    /// One word (letters, digits, `_-.+`). Read with `string`.
    #[must_use]
    pub const fn word() -> Self {
        Self(ArgKind::Word)
    }
    /// One word, or a "quoted text". Read with `string`.
    #[must_use]
    pub const fn text() -> Self {
        Self(ArgKind::Text)
    }
    /// The rest of the line. Read with `string`.
    #[must_use]
    pub const fn rest() -> Self {
        Self(ArgKind::Rest)
    }
    /// The rest of the line as a chat message, with selectors (`@p`) resolved to names, as `/say`. Read with
    /// `string`.
    #[must_use]
    pub const fn message() -> Self {
        Self(ArgKind::Message)
    }
    /// A range, `1..5`, `3..` or `7`. Read with `range`.
    #[must_use]
    pub const fn int_range() -> Self {
        Self(ArgKind::IntRange)
    }
    /// A duration, `20`, `5s` or `1d`, at least `min` ticks. Read with `int` (ticks).
    #[must_use]
    pub const fn time(min: i32) -> Self {
        Self(ArgKind::Time(min))
    }
    /// A block position, `1 64 -3`, with `~` (relative) and `^` (local) resolved from where the command runs.
    /// Read with `pos`.
    #[must_use]
    pub const fn pos() -> Self {
        Self(ArgKind::Pos)
    }
    /// An exact position, `1.5 64 -3`. Read with `vec3`.
    #[must_use]
    pub const fn vec3() -> Self {
        Self(ArgKind::Vec3)
    }
    /// A column, `x z`. Read with `vec2`.
    #[must_use]
    pub const fn vec2() -> Self {
        Self(ArgKind::Vec2)
    }
    /// A rotation, `yaw pitch`. Read with `rotation`.
    #[must_use]
    pub const fn rotation() -> Self {
        Self(ArgKind::Rotation)
    }
    /// Axes, `xz`. Read with `string` (the axes in order).
    #[must_use]
    pub const fn swizzle() -> Self {
        Self(ArgKind::Swizzle)
    }
    /// A heightmap, `world_surface`. Read with `string`.
    #[must_use]
    pub const fn heightmap() -> Self {
        Self(ArgKind::Heightmap)
    }
    /// `feet` or `eyes`. Read with `string`.
    #[must_use]
    pub const fn entity_anchor() -> Self {
        Self(ArgKind::EntityAnchor)
    }
    /// A world, `minecraft:the_nether`. Read with `string` (its dimension).
    #[must_use]
    pub const fn world() -> Self {
        Self(ArgKind::World)
    }
    /// A domain (a group of worlds). Read with `string`.
    #[must_use]
    pub const fn domain() -> Self {
        Self(ArgKind::Domain)
    }
    /// One entity (a selector or a name). Read with `entity`.
    #[must_use]
    pub const fn entity() -> Self {
        Self(ArgKind::Entity)
    }
    /// Entities. Read with `entities`.
    #[must_use]
    pub const fn entities() -> Self {
        Self(ArgKind::Entities)
    }
    /// One online player. Read with `player`.
    #[must_use]
    pub const fn player() -> Self {
        Self(ArgKind::Player)
    }
    /// Online players. Read with `players`.
    #[must_use]
    pub const fn players() -> Self {
        Self(ArgKind::Players)
    }
    /// Players by name, offline ones too. Read with `profiles`.
    #[must_use]
    pub const fn profiles() -> Self {
        Self(ArgKind::Profiles)
    }
    /// One scoreboard name. Read with `names`.
    #[must_use]
    pub const fn score_holder() -> Self {
        Self(ArgKind::ScoreHolder)
    }
    /// Scoreboard names (`*` for every tracked one). Read with `names`.
    #[must_use]
    pub const fn score_holders() -> Self {
        Self(ArgKind::ScoreHolders)
    }
    /// A scoreboard objective's name. Read with `string`.
    #[must_use]
    pub const fn objective() -> Self {
        Self(ArgKind::Objective)
    }
    /// A summonable entity type, `minecraft:zombie`. Read with `string`.
    #[must_use]
    pub const fn entity_type() -> Self {
        Self(ArgKind::EntityType)
    }
    /// An entity tag name (as `/tag`). Read with `string`.
    #[must_use]
    pub const fn entity_tag() -> Self {
        Self(ArgKind::EntityTag)
    }
    /// A block state, `minecraft:oak_stairs[facing=east]`. Read with `block_state`.
    #[must_use]
    pub const fn block_state() -> Self {
        Self(ArgKind::BlockState)
    }
    /// A block test, `#minecraft:logs[axis=y]`. Read with `block_test`.
    #[must_use]
    pub const fn block_test() -> Self {
        Self(ArgKind::BlockTest)
    }
    /// An item with components, `minecraft:diamond_sword[damage=5]`. Read with `item`.
    #[must_use]
    pub const fn item() -> Self {
        Self(ArgKind::Item)
    }
    /// An item test, `#minecraft:swords[damage=0]`. Read with `item_test`.
    #[must_use]
    pub const fn item_test() -> Self {
        Self(ArgKind::ItemTest)
    }
    /// A text component (as `/tellraw`). Read with `string` (its plain text).
    #[must_use]
    pub const fn text_component() -> Self {
        Self(ArgKind::TextComponent)
    }
    /// NBT, `{Count:3b}`. Read with `string` (SNBT).
    #[must_use]
    pub const fn nbt() -> Self {
        Self(ArgKind::Nbt)
    }
    /// An NBT path, `Inventory[0].id`. Read with `string`.
    #[must_use]
    pub const fn nbt_path() -> Self {
        Self(ArgKind::NbtPath)
    }
    /// A biome or biome tag, `minecraft:plains` or `#minecraft:is_forest`. Read with `string`.
    #[must_use]
    pub const fn biome() -> Self {
        Self(ArgKind::Biome)
    }
    /// A structure or structure tag. Read with `string`.
    #[must_use]
    pub const fn structure() -> Self {
        Self(ArgKind::Structure)
    }
    /// An enchantment, `minecraft:sharpness`. Read with `string`.
    #[must_use]
    pub const fn enchantment() -> Self {
        Self(ArgKind::Enchantment)
    }
    /// A mob effect, `minecraft:speed`. Read with `string`.
    #[must_use]
    pub const fn mob_effect() -> Self {
        Self(ArgKind::MobEffect)
    }
    /// A damage type, `minecraft:fall`. Read with `string`.
    #[must_use]
    pub const fn damage_type() -> Self {
        Self(ArgKind::DamageType)
    }
    /// A sound id. Read with `string`.
    #[must_use]
    pub const fn sound() -> Self {
        Self(ArgKind::Sound)
    }
    /// An advancement id. Read with `string`.
    #[must_use]
    pub const fn advancement() -> Self {
        Self(ArgKind::Advancement)
    }
    /// A world clock id. Read with `string`.
    #[must_use]
    pub const fn world_clock() -> Self {
        Self(ArgKind::WorldClock)
    }
    /// A timeline id. Read with `string`.
    #[must_use]
    pub const fn timeline() -> Self {
        Self(ArgKind::Timeline)
    }
    /// A time marker id. Read with `string`.
    #[must_use]
    pub const fn time_marker() -> Self {
        Self(ArgKind::TimeMarker)
    }
    /// A command storage id. Read with `string`.
    #[must_use]
    pub const fn storage_key() -> Self {
        Self(ArgKind::StorageKey)
    }
    /// A game mode, `creative`. Read with `string`.
    #[must_use]
    pub const fn game_mode() -> Self {
        Self(ArgKind::GameMode)
    }
    /// A swing animation, `whack`. Read with `string`.
    #[must_use]
    pub const fn swing_animation() -> Self {
        Self(ArgKind::SwingAnimation)
    }
}

/// The kinds a package names (`arg-spec`'s `kind`), and their bounds.
const NAMES: &[(&str, ArgKind)] = &[
    ("bool", ArgKind::Bool),
    ("word", ArgKind::Word),
    ("text", ArgKind::Text),
    ("rest", ArgKind::Rest),
    ("message", ArgKind::Message),
    ("int_range", ArgKind::IntRange),
    ("pos", ArgKind::Pos),
    ("vec3", ArgKind::Vec3),
    ("vec2", ArgKind::Vec2),
    ("rotation", ArgKind::Rotation),
    ("swizzle", ArgKind::Swizzle),
    ("heightmap", ArgKind::Heightmap),
    ("entity_anchor", ArgKind::EntityAnchor),
    ("world", ArgKind::World),
    ("domain", ArgKind::Domain),
    ("entity", ArgKind::Entity),
    ("entities", ArgKind::Entities),
    ("player", ArgKind::Player),
    ("players", ArgKind::Players),
    ("profiles", ArgKind::Profiles),
    ("score_holder", ArgKind::ScoreHolder),
    ("score_holders", ArgKind::ScoreHolders),
    ("objective", ArgKind::Objective),
    ("entity_type", ArgKind::EntityType),
    ("entity_tag", ArgKind::EntityTag),
    ("block_state", ArgKind::BlockState),
    ("block_test", ArgKind::BlockTest),
    ("item", ArgKind::Item),
    ("item_test", ArgKind::ItemTest),
    ("text_component", ArgKind::TextComponent),
    ("nbt", ArgKind::Nbt),
    ("nbt_path", ArgKind::NbtPath),
    ("biome", ArgKind::Biome),
    ("structure", ArgKind::Structure),
    ("enchantment", ArgKind::Enchantment),
    ("mob_effect", ArgKind::MobEffect),
    ("damage_type", ArgKind::DamageType),
    ("sound", ArgKind::Sound),
    ("advancement", ArgKind::Advancement),
    ("world_clock", ArgKind::WorldClock),
    ("timeline", ArgKind::Timeline),
    ("time_marker", ArgKind::TimeMarker),
    ("storage_key", ArgKind::StorageKey),
    ("game_mode", ArgKind::GameMode),
    ("swing_animation", ArgKind::SwingAnimation),
];

impl ArgKind {
    /// A package's argument: its kind's name and bounds (numbers; `time`'s minimum is `min`).
    pub(crate) fn from_wire(name: &str, min: Option<f64>, max: Option<f64>) -> Option<Self> {
        #[expect(clippy::cast_possible_truncation, reason = "bounds a package sent for a 32-bit kind")]
        let kind = match name {
            "int" => Self::Int(min.map_or(i32::MIN, |m| m as i32), max.map_or(i32::MAX, |m| m as i32)),
            "long" => Self::Long(min.map_or(i64::MIN, |m| m as i64), max.map_or(i64::MAX, |m| m as i64)),
            "float" => Self::Float(min.map_or(f32::MIN, |m| m as f32), max.map_or(f32::MAX, |m| m as f32)),
            "double" => Self::Double(min.unwrap_or(f64::MIN), max.unwrap_or(f64::MAX)),
            "time" => Self::Time(min.map_or(0, |m| m as i32)),
            other => NAMES.iter().find(|(n, _)| *n == other)?.1,
        };
        Some(kind)
    }

    /// SteelMC's parser for it.
    fn steel_type(self) -> SteelArgumentType {
        match self {
            Self::Bool => ArgumentType::bool().into(),
            Self::Int(a, b) => ArgumentType::integer(a, b).into(),
            Self::Long(a, b) => ArgumentType::long(a, b).into(),
            Self::Float(a, b) => ArgumentType::float(a, b).into(),
            Self::Double(a, b) => ArgumentType::double(a, b).into(),
            Self::Word => ArgumentType::word().into(),
            Self::Text => ArgumentType::string().into(),
            Self::Rest => ArgumentType::greedy_string().into(),
            Self::Message => SteelArgumentType::message(),
            Self::IntRange => SteelArgumentType::int_range(),
            Self::Time(min) => SteelArgumentType::time(min),
            Self::Pos => SteelArgumentType::block_pos(),
            Self::Vec3 => SteelArgumentType::vec3(true),
            Self::Vec2 => SteelArgumentType::vec2(true),
            Self::Rotation => SteelArgumentType::rotation(),
            Self::Swizzle => SteelArgumentType::swizzle(),
            Self::Heightmap => SteelArgumentType::heightmap(),
            Self::EntityAnchor => SteelArgumentType::entity_anchor(),
            Self::World => SteelArgumentType::world(),
            Self::Domain => SteelArgumentType::domain(),
            Self::Entity => SteelArgumentType::entity(),
            Self::Entities => SteelArgumentType::entities(),
            Self::Player => SteelArgumentType::player(),
            Self::Players => SteelArgumentType::players(),
            Self::Profiles => SteelArgumentType::game_profile(),
            Self::ScoreHolder => SteelArgumentType::score_holder(),
            Self::ScoreHolders => SteelArgumentType::score_holders(),
            Self::Objective => SteelArgumentType::objective(),
            Self::EntityType => SteelArgumentType::summonable_entity(),
            Self::EntityTag => SteelArgumentType::entity_tag(),
            Self::BlockState => SteelArgumentType::block_state(),
            Self::BlockTest => SteelArgumentType::block_predicate(),
            Self::Item => SteelArgumentType::item_stack(),
            Self::ItemTest => SteelArgumentType::item_predicate(),
            Self::TextComponent => SteelArgumentType::component(),
            Self::Nbt => SteelArgumentType::compound_tag(),
            Self::NbtPath => SteelArgumentType::nbt_path(),
            Self::Biome => SteelArgumentType::biome_or_tag(),
            Self::Structure => SteelArgumentType::structure_or_tag_key(),
            Self::Enchantment => SteelArgumentType::enchantment(),
            Self::MobEffect => SteelArgumentType::mob_effect(),
            Self::DamageType => SteelArgumentType::damage_type(),
            Self::Sound => SteelArgumentType::sound(),
            Self::Advancement => SteelArgumentType::advancement(),
            Self::WorldClock => SteelArgumentType::world_clock(),
            Self::Timeline => SteelArgumentType::timeline(None),
            Self::TimeMarker => SteelArgumentType::time_marker(None),
            Self::StorageKey => SteelArgumentType::storage_key(),
            Self::GameMode => SteelArgumentType::game_mode(),
            Self::SwingAnimation => SteelArgumentType::swing_animation(),
        }
    }
}

/// A part of a command: `literal("reset")` (a fixed word) or `argument("player", Arg::player())`.
#[derive(Clone)]
pub struct Node(pub(crate) NodeSpec);

#[derive(Clone)]
pub(crate) enum NodeKind {
    Literal(String),
    Argument(String, ArgKind),
}

/// A node as stored: what it is, what runs there, and what follows.
#[derive(Clone)]
pub(crate) struct NodeSpec {
    pub(crate) kind: NodeKind,
    pub(crate) executes: Option<Hook<CommandHook>>,
    pub(crate) needs_permission: bool,
    pub(crate) optional: bool,
    pub(crate) suggest: Vec<String>,
    pub(crate) suggest_with: Option<Hook<SuggestHook>>,
    pub(crate) children: Vec<NodeSpec>,
}

impl NodeSpec {
    pub(crate) const fn new(kind: NodeKind) -> Self {
        Self { kind, executes: None, needs_permission: false, optional: false, suggest: Vec::new(), suggest_with: None, children: Vec::new() }
    }
}

/// A fixed word: `/gems reset`.
#[must_use]
pub fn literal(name: &str) -> Node {
    Node(NodeSpec::new(NodeKind::Literal(name.to_owned())))
}

/// A value the player types, read by `name`: `argument("player", Arg::player())`.
#[must_use]
pub fn argument(name: &str, arg: Arg) -> Node {
    Node(NodeSpec::new(NodeKind::Argument(name.to_owned(), arg.0)))
}

impl Node {
    /// What can follow it.
    #[must_use]
    pub fn then(mut self, child: Self) -> Self {
        self.0.children.push(child.0);
        self
    }
    /// What runs when the command ends here.
    #[must_use]
    pub fn executes(mut self, hook: impl Fn(&CommandEvent<'_>) -> Result<i32, CommandError> + Send + Sync + 'static) -> Self {
        self.0.executes = Some(Hook::Native(Arc::new(hook)));
        self
    }
    /// A literal with its own permission, `<mod>.command.<command>.<path>` (the literals from the command's
    /// name to this one): ops have it; allowing the command allows it too, unless it's denied itself.
    #[must_use]
    pub fn needs_permission(mut self) -> Self {
        self.0.needs_permission = true;
        self
    }
    /// The last argument of a path may be left out: the executor runs either way and reads it with an `opt_`
    /// getter (`cmd.opt_string("name")`).
    #[must_use]
    pub fn optional(mut self) -> Self {
        self.0.optional = true;
        self
    }
    /// Fixed completions for an argument (in place of its kind's own).
    #[must_use]
    pub fn suggest<'s>(mut self, list: impl IntoIterator<Item = &'s str>) -> Self {
        self.0.suggest.extend(list.into_iter().map(str::to_owned));
        self
    }
    /// Completions from code (homes, warps): every candidate, given who's asking; Weld keeps those that match
    /// what's typed. Not asked for the console's tab completion.
    #[must_use]
    pub fn suggest_with(mut self, hook: impl Fn(&SuggestContext) -> Vec<String> + Send + Sync + 'static) -> Self {
        self.0.suggest_with = Some(Hook::Native(Arc::new(hook)));
        self
    }
}

/// A registered command, as stored until the dispatcher is built.
#[derive(Clone)]
pub(crate) struct CommandSpec {
    pub(crate) owner: ModRef,
    pub(crate) name: String,
    pub(crate) everyone: bool,
    pub(crate) aliases: Vec<String>,
    pub(crate) root: NodeSpec,
}

/// Builds a command: `reg.command("gems").everyone().executes(..).then(..).register()`.
pub struct CommandBuilder<'r, 'a> {
    reg: &'r mut super::Registrar<'a>,
    name: String,
    everyone: bool,
    aliases: Vec<String>,
    root: NodeSpec,
}

impl<'r, 'a> CommandBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut super::Registrar<'a>, name: &str) -> Self {
        Self { reg, name: name.to_owned(), everyone: false, aliases: Vec::new(), root: NodeSpec::new(NodeKind::Literal(name.to_owned())) }
    }
    /// Allowed for everyone unless a group denies it (else: ops, and groups given `<mod>.command.<name>`).
    #[must_use]
    pub const fn everyone(mut self) -> Self {
        self.everyone = true;
        self
    }
    /// Another name for it (`/rubies` for `/gems`).
    #[must_use]
    pub fn alias(mut self, name: &str) -> Self {
        self.aliases.push(name.to_owned());
        self
    }
    /// What runs for the bare command.
    #[must_use]
    pub fn executes(mut self, hook: impl Fn(&CommandEvent<'_>) -> Result<i32, CommandError> + Send + Sync + 'static) -> Self {
        self.root.executes = Some(Hook::Native(Arc::new(hook)));
        self
    }
    /// What can follow the name.
    #[must_use]
    pub fn then(mut self, child: Node) -> Self {
        self.root.children.push(child.0);
        self
    }
    pub(crate) fn executes_hook(mut self, hook: Hook<CommandHook>) -> Self {
        self.root.executes = Some(hook);
        self
    }
    pub(crate) fn root_children(mut self, children: Vec<NodeSpec>) -> Self {
        self.root.children = children;
        self
    }
    /// Adds the command, `<mod>:<name>`; mistakes are reported when registration ends.
    pub fn register(self) {
        let Self { reg, name, everyone, aliases, root } = self;
        let mut errors = Vec::new();
        check_spec(&name, &aliases, &root, &mut errors);
        let taken: Vec<&str> = reg.commands.iter().filter(|c| c.owner.id() == reg.owner()).flat_map(|c| std::iter::once(c.name.as_str()).chain(c.aliases.iter().map(String::as_str))).collect();
        for n in std::iter::once(&name).chain(&aliases) {
            if taken.contains(&n.as_str()) {
                errors.push(format!("`{n}` is already one of this mod's commands or aliases"));
            }
        }
        if !errors.is_empty() {
            for e in errors {
                reg.error(format_args!("command \"{name}\": {e}"));
            }
            return;
        }
        let owner = ModRef::of(reg.owner());
        reg.commands.push(CommandSpec { owner, name, everyone, aliases, root });
    }
}

/// The checks SteelMC would only make when the dispatcher is built (or not at all), made at registration.
fn check_spec(name: &str, aliases: &[String], root: &NodeSpec, errors: &mut Vec<String>) {
    if PermissionSegment::parse(name.to_owned()).is_err() || name.contains(':') {
        errors.push("is not a valid command name (lowercase a-z, 0-9, `_` and `-`)".to_owned());
    }
    for a in aliases {
        if a.is_empty() || a.chars().any(char::is_whitespace) || a.contains(':') || a == name {
            errors.push(format!("alias `{a}` is not valid (one word, no `:`, not the name itself)"));
        }
    }
    let mut paths = HashMap::new();
    check_node(root, &[], true, false, &mut paths, errors);
    for (path, n) in paths {
        if n > 1 {
            errors.push(format!("{n} literals give the permission path `{path}`; one would get the other's permission"));
        }
    }
}

/// One node. `path` is the literals below the command's name down to this node (arguments skipped), as
/// SteelMC's permission paths are; `root` for the command's own node.
fn check_node(node: &NodeSpec, path: &[String], root: bool, parent_runs: bool, paths: &mut HashMap<String, usize>, errors: &mut Vec<String>) {
    let at = || if path.is_empty() { "the command".to_owned() } else { format!("`{}`", path.join(" ")) };
    match &node.kind {
        NodeKind::Literal(l) => {
            if node.needs_permission && !root {
                if PermissionSegment::parse(l.clone()).is_err() {
                    errors.push(format!("literal `{l}` can't be a permission (lowercase a-z, 0-9, `_` and `-`)"));
                }
                *paths.entry(path.join(".")).or_default() += 1;
            }
            if !node.suggest.is_empty() || node.suggest_with.is_some() || node.optional {
                errors.push(format!("literal `{l}`: suggestions and `optional` are for arguments"));
            }
        }
        NodeKind::Argument(a, kind) => {
            if node.needs_permission {
                errors.push(format!("argument `{a}`: `needs_permission` is for literals (SteelMC's permission paths skip arguments)"));
            }
            if node.optional && (!node.children.is_empty() || parent_runs || node.executes.is_none()) {
                errors.push(format!("argument `{a}`: an optional argument ends its path, has the executor, and its parent has none"));
            }
            let bad_bounds = match *kind {
                ArgKind::Int(lo, hi) => lo > hi,
                ArgKind::Long(lo, hi) => lo > hi,
                ArgKind::Float(lo, hi) => lo.is_nan() || hi.is_nan() || lo > hi,
                ArgKind::Double(lo, hi) => lo.is_nan() || hi.is_nan() || lo > hi,
                _ => false,
            };
            if bad_bounds {
                errors.push(format!("argument `{a}`: its minimum is above its maximum"));
            }
        }
    }
    if node.executes.is_none() && node.children.is_empty() {
        errors.push(format!("nothing runs at {} (no `executes` and nothing follows)", at()));
    }
    let mut names = Vec::new();
    for child in &node.children {
        let (n, mut below) = (child_name(child), path.to_vec());
        if names.contains(&n) {
            errors.push(format!("`{n}` follows {} twice", at()));
        }
        names.push(n);
        if let NodeKind::Literal(l) = &child.kind {
            below.push(l.clone());
        }
        check_node(child, &below, false, node.executes.is_some(), paths, errors);
    }
}

const fn child_name(node: &NodeSpec) -> &str {
    match &node.kind {
        NodeKind::Literal(l) | NodeKind::Argument(l, _) => l.as_str(),
    }
}

// ---- The commands, fixed when registration ends ----

static COMMANDS: OnceLock<Vec<CommandSpec>> = OnceLock::new();

/// Fixes the commands when registration ends. A second registry build (tests) keeps the first list.
pub(crate) fn freeze(commands: Vec<CommandSpec>) {
    let _ = COMMANDS.set(commands);
}

thread_local! {
    /// Set while the `tail` hook builds the dispatcher again without mods (to see who won a name).
    static NO_MODS: Cell<bool> = const { Cell::new(false) };
    /// A registration error the `arg` hook met, for the `tail` hook to return (an `arg` hook can't).
    static FAILED: RefCell<Option<CommandRegistrationError>> = const { RefCell::new(None) };
    /// A test's commands (no override: none, so SteelMC's own tests see only the built-ins).
    #[cfg(test)]
    static TEST_COMMANDS: RefCell<Option<Vec<CommandSpec>>> = const { RefCell::new(None) };
}

/// The commands to build: the frozen list (a test's own under `cfg(test)`).
fn commands() -> Vec<CommandSpec> {
    #[cfg(test)]
    return TEST_COMMANDS.with_borrow(Clone::clone).unwrap_or_default();
    #[cfg(not(test))]
    COMMANDS.get().cloned().unwrap_or_default()
}

/// Uses `commands` for this thread's dispatcher builds until the guard drops.
#[cfg(test)]
pub(crate) fn test_commands(commands: Vec<CommandSpec>) -> impl Drop {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_COMMANDS.with_borrow_mut(|t| *t = None);
        }
    }
    TEST_COMMANDS.with_borrow_mut(|t| *t = Some(commands));
    Reset
}

/// Clears `NO_MODS` when the rebuild ends, even by `?` or a panic.
struct NoMods;

impl NoMods {
    fn set() -> Self {
        NO_MODS.with(|f| f.set(true));
        Self
    }
}

impl Drop for NoMods {
    fn drop(&mut self) {
        NO_MODS.with(|f| f.set(false));
    }
}

// ---- Where SteelMC calls in (mod.toml) ----

/// Hook (`arg` on the `extend` call in `create_registered_dispatcher`): adds every mod's command to the
/// extension commands, after the built-ins (so vanilla keeps its names).
pub(crate) fn add_mod_commands(mut extension: CommandDispatcherBuilder<CommandSource>) -> CommandDispatcherBuilder<CommandSource> {
    FAILED.with_borrow_mut(|f| *f = None);
    if NO_MODS.with(Cell::get) {
        return extension;
    }
    // Weld's own `/weld` (settings) first: a mod's command of that name is the one that gives way.
    if let Some(own) = super::settings_command::registration()
        && let Err(e) = extension.register(own)
    {
        log::error!("[Weld API] `/weld` can't be added: {e}");
        FAILED.with_borrow_mut(|f| *f = Some(e));
        return extension;
    }
    for spec in commands() {
        if let Err(e) = extension.register(registration(&spec)) {
            log::error!("[Weld API] mod `{}`: command `/{}` can't be added: {e}", spec.owner.id(), spec.name);
            FAILED.with_borrow_mut(|f| *f = Some(e));
            break;
        }
    }
    extension
}

/// Hook (`tail` on `create_registered_dispatcher`): returns the `arg` hook's error, and warns about names a mod
/// lost to vanilla or to an earlier mod (it's still reachable as `/<mod>:<name>`).
pub(crate) fn mod_commands_built(result: &mut Result<RegisteredCommandDispatcher<CommandSource>, CommandRegistrationError>) {
    let failed = FAILED.with_borrow_mut(Option::take);
    if NO_MODS.with(Cell::get) {
        return;
    }
    if let Some(e) = failed {
        *result = Err(e);
        return;
    }
    let specs = commands();
    // The mods' own permissions (`permissions`), so `/perms` suggests them as it does the commands'.
    if let Ok(built) = result {
        #[cfg(test)]
        let known = |id: &str| specs.iter().any(|s| s.owner.id() == id); // SteelMC's own tests see only the built-ins'
        #[cfg(not(test))]
        let known = |_: &str| true;
        built.permissions.extend(super::permissions::keys(known));
    }
    if specs.is_empty() {
        return;
    }
    if result.is_err() {
        let mods: Vec<&str> = specs.iter().map(|s| s.owner.id()).collect();
        log::error!("[Weld API] building the commands failed; these mods add commands: {}", mods.join(", "));
        return;
    }
    let mut vanilla = {
        let _flag = NoMods::set();
        match crate::command::create_registered_dispatcher(crate::command::CommandRegistry::new()) {
            Ok(built) => root_names(&built),
            Err(_) => return,
        }
    };
    if super::settings_command::registration().is_some() {
        vanilla.push(super::settings_command::NAME.to_owned());
    }
    for (owner, name, lost_to) in collisions(&specs, &vanilla) {
        log::warn!("[Weld API] mod `{owner}`: `/{name}` is taken by {lost_to}, so this one is `/{owner}:{name}`");
    }
}

/// The dispatcher's root literals.
fn root_names(built: &RegisteredCommandDispatcher<CommandSource>) -> Vec<String> {
    let d = &built.dispatcher;
    d.children(d.root()).map(|ids| ids.iter().filter_map(|id| d.node(*id).map(|n| n.name().to_owned())).collect()).unwrap_or_default()
}

/// Each name a mod lost: the mod, the name, and who has it (vanilla, or the earlier mod in load order).
fn collisions(specs: &[CommandSpec], vanilla: &[String]) -> Vec<(&'static str, String, String)> {
    let mut claimed: HashMap<&str, &'static str> = HashMap::new();
    let mut lost = Vec::new();
    for s in specs {
        for n in std::iter::once(&s.name).chain(&s.aliases) {
            if vanilla.contains(n) {
                lost.push((s.owner.id(), n.clone(), "a built-in command".to_owned()));
            } else if let Some(first) = claimed.get(n.as_str()) {
                lost.push((s.owner.id(), n.clone(), format!("mod `{first}`")));
            } else {
                claimed.insert(n, s.owner.id());
            }
        }
    }
    lost
}

// ---- Building SteelMC's registration ----

/// One mod command as SteelMC's registration: its id `<mod>:<name>`, aliases, default access, and a permission
/// path for each `needs_permission` literal.
fn registration(spec: &CommandSpec) -> CommandRegistration<CommandSource> {
    let id = steel_utils::Identifier::new(spec.owner.id().to_owned(), spec.name.clone());
    let root = spec.root.clone();
    let owner = spec.owner;
    let label = format!("/{}", spec.name);
    let mut paths = Vec::new();
    permission_paths(&spec.root, &[], &mut paths);
    let mut reg = CommandRegistration::new(id, move |_| build(owner, &root, &label, &mut Vec::new()));
    for a in &spec.aliases {
        reg = reg.alias(a.clone());
    }
    if spec.everyone {
        reg = reg.default_access();
    }
    for p in paths {
        reg = reg.subcommand_permission(p);
    }
    reg
}

/// The literal paths below the command's name that have their own permission (`needs_permission`).
fn permission_paths(node: &NodeSpec, path: &[String], out: &mut Vec<Vec<String>>) {
    for child in &node.children {
        let mut below = path.to_vec();
        if let NodeKind::Literal(l) = &child.kind {
            below.push(l.clone());
            if child.needs_permission {
                out.push(below.clone());
            }
        }
        permission_paths(child, &below, out);
    }
}

/// A node and its children as SteelMC's builder. `args` are the arguments on the path so far.
fn build(owner: ModRef, node: &NodeSpec, label: &str, args: &mut Vec<(String, ArgKind)>) -> CommandNodeBuilder<CommandSource, SteelCommandRuntime> {
    let mut out = match &node.kind {
        NodeKind::Literal(l) => steel_literal(l.clone()),
        NodeKind::Argument(a, kind) => {
            args.push((a.clone(), *kind));
            let mut b = steel_argument(a.clone(), kind.steel_type());
            if !node.suggest.is_empty() || node.suggest_with.is_some() {
                let fixed = node.suggest.clone();
                let with = node.suggest_with.clone();
                let hook_name = format!("suggestions for {label} <{a}>");
                b = b.suggests(move |ctx: &SteelSuggestionContext<'_, CommandSource>, builder: &mut SuggestionsBuilder<'_>| {
                    suggest(owner, &hook_name, &fixed, with.as_ref(), ctx.source(), builder);
                });
            }
            b
        }
    };
    if let Some(hook) = &node.executes {
        out = out.executes(executor(owner, hook.clone(), label, args.clone(), Vec::new()));
    }
    for child in &node.children {
        // An optional argument: its parent runs the same executor, without it.
        if child.optional
            && let (Some(hook), NodeKind::Argument(name, _)) = (&child.executes, &child.kind)
        {
            out = out.executes(executor(owner, hook.clone(), label, args.clone(), vec![name.clone()]));
        }
        let mut child_args = args.clone();
        out = out.then(build(owner, child, label, &mut child_args));
    }
    out
}

/// An executor: `absent` names the optional argument this path leaves out.
fn executor(
    owner: ModRef,
    hook: Hook<CommandHook>,
    label: &str,
    args: Vec<(String, ArgKind)>,
    absent: Vec<String>,
) -> impl Fn(&SteelCommandContext<CommandSource>) -> Result<i32, CommandSyntaxError> + Send + Sync + 'static {
    let label = label.to_owned();
    move |ctx| run(owner, &hook, &label, &args, &absent, ctx)
}

/// A red reply.
pub(crate) fn red(text: impl Into<String>) -> CommandSyntaxError {
    CommandSyntaxError::dynamic(TextComponent::plain(text.into()))
}

/// Runs a mod's executor: its arguments first (a bad one is SteelMC's own red reply), then the hook through the
/// hook runner; its replies and changes after.
fn run(
    owner: ModRef,
    hook: &Hook<CommandHook>,
    label: &str,
    args: &[(String, ArgKind)],
    absent: &[String],
    ctx: &SteelCommandContext<CommandSource>,
) -> Result<i32, CommandSyntaxError> {
    let source = ctx.source();
    let mut values = Vec::with_capacity(args.len());
    for (name, kind) in args {
        values.push((name.clone(), resolve(ctx, source, name, *kind)?));
    }
    let args = CommandArgs { owner: owner.id(), values, absent: absent.to_vec() };
    let ev = CommandEvent { source, owner: owner.id(), args, replies: RefCell::new(Vec::new()) };
    let outcome = owner.enter_command(label, Limits::from_settings(), |live| match hook {
        Hook::Native(f) => Ok(f(&ev)),
        Hook::Wasm(n) => super::package::call_command(live, *n, &ev),
    });
    let answer = match outcome {
        CommandRun::Ran(result, writes) => {
            writes.apply(owner);
            ev.send_replies();
            result.map_err(|e| e.0)
        }
        CommandRun::TooManyChanges(cap) => Err(format!("The command made too many changes (over {cap}), so none were made.")),
        CommandRun::NotRun if owner.is_off() => Err(format!("Mod `{}` is switched off after a failure (see the server log).", owner.id())),
        CommandRun::NotRun => Err("A mod's command can't run from inside another mod's code.".to_owned()),
        CommandRun::Failed => Err(format!("The command failed ({}).", owner.id())),
    };
    #[cfg(test)]
    if let Err(e) = &answer {
        tests::note(&format!("red: {e}"));
    }
    answer.map_err(red)
}

fn seen(entities: Vec<SharedEntity>) -> Vec<(SharedEntity, super::events_ii::Hands)> {
    entities
        .into_iter()
        .map(|e| {
            let hands = EntityView::of(e.as_ref()).hands().clone();
            (e, hands)
        })
        .collect()
}

/// An argument as the hook reads it: resolved before the call, so both forms see the same.
fn resolve(ctx: &SteelCommandContext<CommandSource>, source: &CommandSource, name: &str, kind: ArgKind) -> Result<Value, CommandSyntaxError> {
    let id = |key: &steel_utils::Identifier| Value::Text(key.to_string());
    let value = match kind {
        ArgKind::Bool => Value::Bool(ctx.boolean(name)?),
        ArgKind::Int(..) => Value::Int(ctx.integer(name)?),
        ArgKind::Time(_) => Value::Int(ctx.time(name)?),
        ArgKind::Long(..) => Value::Long(ctx.long(name)?),
        ArgKind::Float(..) => Value::Float(ctx.float(name)?),
        ArgKind::Double(..) => Value::Double(ctx.double(name)?),
        ArgKind::Word | ArgKind::Text | ArgKind::Rest | ArgKind::EntityTag => Value::Text(ctx.string(name)?.to_owned()),
        ArgKind::Message => Value::Text(ctx.message(name)?.resolve_component(source)?.to_plain(&DisplayResolutor)),
        ArgKind::IntRange => {
            let r = ctx.int_range(name)?;
            Value::Range(r.minimum, r.maximum)
        }
        ArgKind::Pos => Value::Pos(ctx.coordinates(name)?.block_pos(source).into()),
        ArgKind::Vec3 => {
            let p = ctx.coordinates(name)?.position(source);
            Value::Vec3([p.x, p.y, p.z])
        }
        ArgKind::Vec2 => {
            let p = ctx.coordinates(name)?.position(source);
            Value::Vec2([p.x, p.z])
        }
        ArgKind::Rotation => {
            let (yaw, pitch) = ctx.coordinates(name)?.rotation(source);
            Value::Rotation([yaw, pitch])
        }
        ArgKind::Swizzle => {
            let a = ctx.swizzle(name)?;
            Value::Text([(a.x(), 'x'), (a.y(), 'y'), (a.z(), 'z')].iter().filter(|(on, _)| *on).map(|(_, c)| *c).collect())
        }
        ArgKind::Heightmap => Value::Text(snake(&format!("{:?}", ctx.heightmap(name)?))),
        ArgKind::EntityAnchor => Value::Text(snake(&format!("{:?}", ctx.entity_anchor(name)?))),
        ArgKind::SwingAnimation => Value::Text(snake(&format!("{:?}", ctx.swing_animation(name)?))),
        ArgKind::GameMode => Value::Text(ctx.game_mode(name)?.name().to_owned()),
        ArgKind::World => Value::Text(super::dimensions::name_of(&*ctx.world_argument(name)?.resolve(source)?)),
        ArgKind::Domain | ArgKind::Objective => {
            Value::Text(if kind == ArgKind::Domain { ctx.domain(name)? } else { ctx.objective_name(name)? }.to_owned())
        }
        ArgKind::Entity => Value::Entities(seen(vec![ctx.entity(name)?])),
        ArgKind::Entities => Value::Entities(seen(ctx.entities(name)?)),
        ArgKind::Player => {
            let p = ctx.player(name)?;
            Value::Players(vec![online(&p)])
        }
        ArgKind::Players => Value::Players(ctx.players(name)?.iter().map(|p| online(p)).collect()),
        ArgKind::Profiles => Value::Profiles(profiles(ctx.game_profile_argument(name)?, source)?),
        ArgKind::ScoreHolder => Value::Names(vec![ctx.score_holder(name)?.name().to_owned()]),
        ArgKind::ScoreHolders => Value::Names(ctx.score_holders(name, ScoreHolderWildcard::Tracked)?.iter().map(|h| h.name().to_owned()).collect()),
        ArgKind::EntityType => id(&ctx.entity_type(name)?.key),
        ArgKind::BlockState => Value::Block(State { state: ctx.block_input(name)?.state() }),
        ArgKind::BlockTest => Value::BlockTest(Arc::new(ctx.block_predicate(name)?.clone())),
        ArgKind::Item => Value::Item(Held::new(ctx.item_stack(name)?.clone())),
        ArgKind::ItemTest => Value::ItemTest(Arc::new(ctx.item_predicate(name)?.clone())),
        ArgKind::TextComponent => Value::Text(ctx.text_component(name)?.to_plain(&DisplayResolutor)),
        ArgKind::Nbt => Value::Text(to_canonical_snbt(&NbtTag::Compound(ctx.compound_tag(name)?.clone())).unwrap_or_default()),
        ArgKind::NbtPath => Value::Text(ctx.nbt_path(name)?.as_str().to_owned()),
        ArgKind::Biome => Value::Text(match ctx.biome_or_tag(name)? {
            crate::command::execution::BiomeOrTag::Biome(b) => b.key.to_string(),
            crate::command::execution::BiomeOrTag::Tag(t) => format!("#{t}"),
        }),
        ArgKind::Structure => Value::Text(ctx.structure_or_tag_key(name)?.as_printable()),
        ArgKind::Enchantment => id(&ctx.enchantment(name)?.key),
        ArgKind::MobEffect => id(&ctx.mob_effect(name)?.key),
        ArgKind::DamageType => id(&ctx.damage_type(name)?.key),
        ArgKind::Sound | ArgKind::StorageKey | ArgKind::TimeMarker => id(ctx.identifier(name)?),
        ArgKind::Advancement => id(&ctx.advancement(name)?),
        ArgKind::WorldClock => id(&ctx.world_clock(name)?.key),
        ArgKind::Timeline => id(&ctx.timeline(name)?.key),
    };
    Ok(value)
}

/// `MotionBlockingNoLeaves` is `motion_blocking_no_leaves`, as vanilla spells the argument.
fn snake(camel: &str) -> String {
    let mut out = String::new();
    for (i, c) in camel.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

pub(crate) fn online(p: &Player) -> OnlinePlayer {
    OnlinePlayer { name: Who(p).name(), id: Who(p).id(), dimension: super::dimensions::name_of(&p.get_world()), pos: p.block_position().into() }
}

/// Players by name or id: selected online players, or the one typed (with its id when they're online; SteelMC
/// looks offline profiles up asynchronously, which a command's call can't wait for).
fn profiles(arg: &GameProfileArgument, source: &CommandSource) -> Result<Vec<Profile>, CommandSyntaxError> {
    match arg {
        GameProfileArgument::Selector(selector) => Ok(selector.find_players(source)?.iter().map(|p| Profile { name: Who(p).name(), id: Some(Who(p).id()) }).collect()),
        GameProfileArgument::Direct(text) => {
            let found = source.server().get_players().into_iter().find(|p| Who(p).name().eq_ignore_ascii_case(text) || Who(p).id() == text.as_ref());
            Ok(vec![match found {
                Some(p) => Profile { name: Who(&p).name(), id: Some(Who(&p).id()) },
                None => Profile { name: text.to_string(), id: None },
            }])
        }
    }
}

/// Suggestions for an argument: the fixed list, then the hook's (not for the console: its completion runs on
/// another thread, while worlds tick).
fn suggest(owner: ModRef, hook_name: &str, fixed: &[String], with: Option<&Hook<SuggestHook>>, source: &CommandSource, builder: &mut SuggestionsBuilder<'_>) {
    let mut all: Vec<String> = fixed.to_vec();
    if let (Some(hook), Some(player)) = (with, source.player()) {
        let ctx = SuggestContext { player_id: Who(player).id(), player_name: Who(player).name(), input: builder.input().to_owned(), typed: builder.remaining().to_owned() };
        let got = owner.enter_suggest(hook_name, Limits::from_settings(), |live| match hook {
            Hook::Native(f) => Ok(f(&ctx)),
            Hook::Wasm(n) => super::package::call_suggest(live, *n, &ctx),
        });
        all.extend(got.unwrap_or_default().into_iter().take(MAX_SUGGESTIONS));
    }
    suggest_list(builder, all);
}

/// At most this many suggestions from one hook call.
pub(crate) const MAX_SUGGESTIONS: usize = 1000;

// ---- What a command's hooks get ----

/// An argument's value, resolved before the hook runs.
#[derive(Clone)]
pub(crate) enum Value {
    Bool(bool),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Text(String),
    Range(Option<i32>, Option<i32>),
    Pos(Pos),
    Vec3([f64; 3]),
    Vec2([f64; 2]),
    Rotation([f32; 2]),
    Players(Vec<OnlinePlayer>),
    /// Each with what it holds, read before the mod is entered (`EntityView::of`).
    Entities(Vec<(SharedEntity, super::events_ii::Hands)>),
    Profiles(Vec<Profile>),
    Names(Vec<String>),
    Block(State),
    BlockTest(Arc<BlockPredicate>),
    Item(Held),
    ItemTest(Arc<ItemPredicate>),
}

impl Value {
    /// What a getter says the value is, for its error.
    const fn shape(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Long(_) => "long",
            Self::Float(_) => "float",
            Self::Double(_) => "double",
            Self::Text(_) => "string",
            Self::Range(..) => "range",
            Self::Pos(_) => "pos",
            Self::Vec3(_) => "vec3",
            Self::Vec2(_) => "vec2",
            Self::Rotation(_) => "rotation",
            Self::Players(_) => "players",
            Self::Entities(_) => "entities",
            Self::Profiles(_) => "profiles",
            Self::Names(_) => "names",
            Self::Block(_) => "block_state",
            Self::BlockTest(_) => "block_test",
            Self::Item(_) => "item",
            Self::ItemTest(_) => "item_test",
        }
    }
}

/// A player named in a command (`Arg::profiles`); `id` is known when they're online.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// A UUID.
    pub id: Option<String>,
}

/// A command's red reply: `Err(cmd.fail("No such home."))`, or `?` on a getter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError(pub(crate) String);

impl CommandError {
    /// The reply's text.
    #[must_use]
    pub fn new(text: &str) -> Self {
        Self(text.to_owned())
    }
    /// The reply's text.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.0
    }
}

impl From<&str> for CommandError {
    fn from(text: &str) -> Self {
        Self::new(text)
    }
}

impl From<String> for CommandError {
    fn from(text: String) -> Self {
        Self(text)
    }
}

/// A block test from a command (`Arg::block_test`).
#[derive(Clone)]
pub struct BlockTest(pub(crate) Arc<BlockPredicate>);

impl BlockTest {
    /// Whether the block at `pos` in `world` passes (its state, and its block entity's data if the test names
    /// any).
    #[must_use]
    pub fn matches(&self, world: &World<'_>, pos: Pos) -> bool {
        self.0.matches(world.world, pos.into())
    }
    /// Whether a state passes (a test with block-entity data never does here).
    #[must_use]
    pub fn matches_state(&self, state: State) -> bool {
        self.0.matches_state(state.id())
    }
}

/// An item test from a command (`Arg::item_test`).
#[derive(Clone)]
pub struct ItemTest(pub(crate) Arc<ItemPredicate>);

impl ItemTest {
    /// Whether an item passes.
    #[must_use]
    pub fn matches(&self, item: &Held) -> bool {
        self.0.matches(&item.stack)
    }
}

/// Text sent after the hook returns.
pub(crate) enum Reply {
    Sender(String, bool),
    Tell(String, String),
}

/// What a command's executor gets: who ran it, where, and replies; its arguments are read through it too
/// (`cmd.int("count")`, see `CommandArgs`).
pub struct CommandEvent<'a> {
    pub(crate) source: &'a CommandSource,
    pub(crate) owner: &'static str,
    pub(crate) args: CommandArgs,
    replies: RefCell<Vec<Reply>>,
}

impl std::ops::Deref for CommandEvent<'_> {
    type Target = CommandArgs;
    fn deref(&self) -> &CommandArgs {
        &self.args
    }
}

/// A command's arguments, by name: `cmd.int("count")?`, `cmd.opt_string("name")?`. A getter's `Err` is a red
/// reply (`?` returns it): an argument the command doesn't have, or one read with the wrong getter (a mod bug,
/// also logged).
#[derive(Clone)]
pub struct CommandArgs {
    pub(crate) owner: &'static str,
    pub(crate) values: Vec<(String, Value)>,
    /// The optional argument this path leaves out (reading it gives `None`, not an error).
    pub(crate) absent: Vec<String>,
}

macro_rules! getters {
    ($($(#[$doc:meta])* $get:ident, $opt:ident, $shape:ident($($bind:pat),*) => $ret:ty = $out:expr;)*) => {
        $(
            $(#[$doc])*
            pub fn $get(&self, name: &str) -> Result<$ret, CommandError> {
                self.$opt(name)?.ok_or_else(|| self.missing(name))
            }
            /// The same, for an optional argument: `None` when it was left out.
            pub fn $opt(&self, name: &str) -> Result<Option<$ret>, CommandError> {
                match self.value(name, stringify!($get))? {
                    None => Ok(None),
                    Some(Value::$shape($($bind),*)) => Ok(Some($out)),
                    Some(other) => Err(self.wrong(name, stringify!($get), other.shape())),
                }
            }
        )*
    };
}

impl CommandEvent<'_> {
    /// The player who ran it, or as whom (`/execute as`); `None` for the console or a non-player entity.
    #[must_use]
    pub fn player_id(&self) -> Option<String> {
        self.source.player().map(|p| Who(p).id())
    }
    /// That player as an entity, to read and change (`EntityView::heal`, `change`, ..).
    #[must_use]
    pub fn source_player(&self) -> Option<EntityView<'_>> {
        self.source.player().map(|p| EntityView::player(p))
    }
    /// That player's name.
    #[must_use]
    pub fn player_name(&self) -> Option<String> {
        self.source.player().map(|p| Who(p).name())
    }
    /// Whether whoever started the command has a permission (`Registrar::permission`): under `/execute as`, the
    /// one who typed it, not the target. The console may do everything.
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows_source(self.source)
    }
    /// The world it runs in (the player's, or as `/execute in` set it).
    #[must_use]
    pub const fn source_world(&self) -> World<'_> {
        World { world: self.source.world(), owner: self.owner, block: None }
    }
    /// The world's dimension, `"minecraft:overworld"`.
    #[must_use]
    pub fn dimension(&self) -> String {
        super::dimensions::name_of(self.source.world())
    }
    /// Where it runs (the block), as `~ ~ ~` means.
    #[must_use]
    pub fn source_pos(&self) -> Pos {
        let p = self.source.position();
        steel_utils::BlockPos::new(p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32).into()
    }
    /// A world by its dimension, to read and change it (applied when the hook returns).
    #[must_use]
    pub fn world(&self, dimension: &str) -> Option<World<'_>> {
        let world = super::dimensions::find(self.source.server(), dimension, Some(self.source.world().domain()))?;
        self.source.server().worlds.get(&world.key).map(|world| World { world, owner: self.owner, block: None })
    }
    /// The players online.
    #[must_use]
    pub fn online_players(&self) -> Vec<OnlinePlayer> {
        self.source.server().get_players().iter().map(|p| online(p)).collect()
    }
    /// Sends a player (by id) a chat message, when the hook returns.
    pub fn tell(&self, player_id: &str, message: &str) {
        self.replies.borrow_mut().push(Reply::Tell(player_id.to_owned(), message.to_owned()));
    }
    /// Replies to whoever ran it (the console gets a log line), when the hook returns.
    pub fn reply(&self, text: &str) {
        self.replies.borrow_mut().push(Reply::Sender(text.to_owned(), false));
    }
    /// Replies, and tells the other ops (vanilla's grey "[Name: ...]"), as `/gamemode` does.
    pub fn reply_admins(&self, text: &str) {
        self.replies.borrow_mut().push(Reply::Sender(text.to_owned(), true));
    }
    /// A red reply to return: `return Err(cmd.fail("No such home."))`.
    #[must_use]
    pub fn fail(&self, text: &str) -> CommandError {
        CommandError::new(text)
    }
    /// Sends the replies and tells, after the hook returned.
    fn send_replies(&self) {
        for r in self.replies.take() {
            match r {
                Reply::Sender(text, admins) => {
                    #[cfg(test)]
                    tests::note(&text);
                    self.source.send_success(&TextComponent::plain(text), admins);
                }
                Reply::Tell(id, text) => {
                    if let Some(p) = self.source.server().get_players().iter().find(|p| Who(p).id() == id) {
                        Who(p).tell(&text);
                    }
                }
            }
        }
    }

    /// The replies and tells a package queued, added after its call, in order.
    pub(crate) fn add_replies(&self, list: Vec<Reply>) {
        self.replies.borrow_mut().extend(list);
    }
}

impl CommandArgs {
    /// Whether an argument was given (an optional one may be left out).
    #[must_use]
    pub fn has(&self, name: &str) -> bool {
        self.values.iter().any(|(n, _)| n == name)
    }

    getters! {
        /// A `bool` argument.
        bool, opt_bool, Bool(v) => bool = *v;
        /// An `int` or `time` argument (`time` in ticks).
        int, opt_int, Int(v) => i32 = *v;
        /// A `long` argument.
        long, opt_long, Long(v) => i64 = *v;
        /// A `float` argument.
        float, opt_float, Float(v) => f32 = *v;
        /// A `double` argument.
        double, opt_double, Double(v) => f64 = *v;
        /// A text argument: `word`, `text`, `rest`, `message`, and every kind read as text (ids, `world`'s
        /// dimension, `nbt` as SNBT; see `Arg`).
        string, opt_string, Text(v) => String = v.clone();
        /// An `int_range` argument: its lower and upper bounds (`None`: open).
        range, opt_range, Range(a, b) => (Option<i32>, Option<i32>) = (*a, *b);
        /// A `pos` argument.
        pos, opt_pos, Pos(v) => Pos = *v;
        /// A `vec3` argument: x, y, z.
        vec3, opt_vec3, Vec3(v) => (f64, f64, f64) = (v[0], v[1], v[2]);
        /// A `vec2` argument: x, z.
        vec2, opt_vec2, Vec2(v) => (f64, f64) = (v[0], v[1]);
        /// A `rotation` argument: yaw, pitch.
        rotation, opt_rotation, Rotation(v) => (f32, f32) = (v[0], v[1]);
        /// A `players` argument (at least one).
        players, opt_players, Players(v) => Vec<OnlinePlayer> = v.clone();
        /// A `profiles` argument.
        profiles, opt_profiles, Profiles(v) => Vec<Profile> = v.clone();
        /// A `score_holder` or `score_holders` argument.
        names, opt_names, Names(v) => Vec<String> = v.clone();
        /// A `block_state` argument.
        block_state, opt_block_state, Block(v) => State = *v;
        /// A `block_test` argument.
        block_test, opt_block_test, BlockTest(v) => BlockTest = BlockTest(Arc::clone(v));
        /// An `item` argument (with its components; count 1).
        item, opt_item, Item(v) => Held = v.clone();
        /// An `item_test` argument.
        item_test, opt_item_test, ItemTest(v) => ItemTest = ItemTest(Arc::clone(v));
    }

    /// A `player` argument.
    pub fn player(&self, name: &str) -> Result<OnlinePlayer, CommandError> {
        self.opt_player(name)?.ok_or_else(|| self.missing(name))
    }
    /// The same, for an optional argument.
    pub fn opt_player(&self, name: &str) -> Result<Option<OnlinePlayer>, CommandError> {
        Ok(self.opt_players(name)?.and_then(|mut v| (!v.is_empty()).then(|| v.swap_remove(0))))
    }
    /// An `entity` or `entities` argument.
    pub fn entities(&self, name: &str) -> Result<Vec<EntityView<'_>>, CommandError> {
        self.opt_entities(name)?.ok_or_else(|| self.missing(name))
    }
    /// The same, for an optional argument.
    pub fn opt_entities(&self, name: &str) -> Result<Option<Vec<EntityView<'_>>>, CommandError> {
        match self.value(name, "entities")? {
            None => Ok(None),
            Some(Value::Entities(v)) => Ok(Some(v.iter().map(|(e, hands)| EntityView { seen: super::events_ii::Seen::Lent(e.as_ref()), hands: hands.clone().into() }).collect())),
            Some(other) => Err(self.wrong(name, "entities", other.shape())),
        }
    }
    /// An `entity` argument.
    pub fn entity(&self, name: &str) -> Result<EntityView<'_>, CommandError> {
        self.entities(name)?.into_iter().next().ok_or_else(|| self.missing(name))
    }

    /// The value, `None` when this path doesn't have it given (optional), or the mod's mistake: no such argument.
    fn value(&self, name: &str, getter: &str) -> Result<Option<&Value>, CommandError> {
        if let Some((_, v)) = self.values.iter().find(|(n, _)| n == name) {
            return Ok(Some(v));
        }
        if self.absent.iter().any(|n| n == name) {
            return Ok(None);
        }
        log::error!("[Weld API] mod `{}`: `{getter}(\"{name}\")` names no argument of this command (a mod bug)", self.owner);
        Err(CommandError(format!("The command has no argument `{name}` (a bug in mod `{}`).", self.owner)))
    }

    fn missing(&self, name: &str) -> CommandError {
        CommandError(format!("Missing argument `{name}`."))
    }

    fn wrong(&self, name: &str, getter: &str, shape: &str) -> CommandError {
        log::error!("[Weld API] mod `{}`: argument `{name}` is read with `{getter}`, but it's read with `{shape}` (a mod bug)", self.owner);
        CommandError(format!("The command read argument `{name}` wrongly (a bug in mod `{}`).", self.owner))
    }
}

/// What a suggestion hook gets: who's asking and what's typed.
#[derive(Debug, Clone)]
pub struct SuggestContext {
    pub(crate) player_id: String,
    pub(crate) player_name: String,
    pub(crate) input: String,
    pub(crate) typed: String,
}

impl SuggestContext {
    /// The asking player's id (a UUID).
    #[must_use]
    pub fn player_id(&self) -> String {
        self.player_id.clone()
    }
    /// The asking player's name.
    #[must_use]
    pub fn player_name(&self) -> String {
        self.player_name.clone()
    }
    /// Whether the asking player has a permission (`Registrar::permission`).
    #[must_use]
    pub fn allowed(&self, permission: &super::permissions::Permission) -> bool {
        permission.allows(&self.player_id)
    }
    /// The whole command typed so far, without the `/` (`gems reset St`): the earlier arguments are in it.
    #[must_use]
    pub fn input(&self) -> String {
        self.input.clone()
    }
    /// What's typed of this argument so far (`St`).
    #[must_use]
    pub fn typed(&self) -> String {
        self.typed.clone()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use steel_registry::Registry;
    use uuid::Uuid;

    use super::super::Registrar;
    use super::super::hooks::{ModRef, Pos, State};
    use super::{Arg, CommandSpec, argument, collisions, literal, test_commands};
    use crate::command::execution::{CommandExecutionContext, CommandResultCallback, CommandSource, ExecutionStop};
    use crate::command::sender::CommandSender;
    use crate::config::{ResolvedDomainConfig, RuntimeConfig};
    use crate::entity::next_entity_id;
    use crate::permission::{OP_GROUP, PermissionKey, PermissionSet, PermissionSubjectIndex, PermissionSubjectState};
    use crate::player::{Player, ResetReason};
    use crate::server::{Server, test_server_with_worlds_and_config};
    use crate::test_support::{TestPlayerBuilder, TestWorld, fresh_test_world};

    thread_local! {
        /// What commands replied in this thread's test: a reply's text, or `red: <text>`.
        static NOTES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn note(text: &str) {
        NOTES.with_borrow_mut(|n| n.push(text.to_owned()));
    }

    pub(crate) fn notes() -> Vec<String> {
        NOTES.with_borrow_mut(std::mem::take)
    }

    /// The commands mod `owner` registers, and its registration errors.
    fn specs(owner: &'static str, register: impl FnOnce(&mut Registrar)) -> (Vec<CommandSpec>, Vec<String>) {
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.owner = owner;
        register(&mut reg);
        (std::mem::take(&mut reg.commands), std::mem::take(&mut reg.errors))
    }

    /// A player's permissions: their groups, and keys allowed and denied for them.
    pub(crate) struct Who {
        id: u128,
        groups: &'static [&'static str],
        allow: &'static [&'static str],
        deny: &'static [&'static str],
    }

    pub(crate) const PLAIN: u128 = 1;
    const OP: u128 = 2;

    pub(crate) struct Test {
        pub(crate) server: Arc<Server>,
        pub(crate) fixture: TestWorld,
        pub(crate) runtime: tokio::runtime::Runtime,
    }

    impl Test {
        /// A server with `commands` (the dispatcher is built here, so the override is dropped after) and
        /// `who`'s permissions; `PLAIN` and `OP` are always there.
        pub(crate) fn new(name: &'static str, commands: Vec<CommandSpec>, who: &[Who]) -> Result<Self, String> {
            crate::bootstrap::init_globals();
            let _commands = test_commands(commands);
            let mut index = PermissionSubjectIndex::new();
            let base = [Who { id: PLAIN, groups: &[], allow: &[], deny: &[] }, Who { id: OP, groups: &[OP_GROUP], allow: &[], deny: &[] }];
            for w in base.iter().chain(who) {
                let mut set = PermissionSet::new();
                for k in w.allow {
                    set.allow(PermissionKey::parse(*k).expect("a valid key"));
                }
                for k in w.deny {
                    set.deny(PermissionKey::parse(*k).expect("a valid key"));
                }
                index.set(Uuid::from_u128(w.id), PermissionSubjectState::new(w.groups.iter().map(|g| (*g).to_owned()).collect(), set));
            }
            let fixture = fresh_test_world(name);
            let world = &fixture.world;
            let domain = ResolvedDomainConfig { name: world.domain().to_owned(), default_world: world.key.clone(), worlds: vec![world.key.clone()] };
            let config = Arc::new(RuntimeConfig {
                max_players: 8,
                view_distance: 2,
                simulation_distance: 2,
                online_mode: false,
                encryption: false,
                compression: None,
                packet_workers: Some(1),
                chunk_generation_threads: Some(1),
                chunk_encoding_threads: Some(1),
                ..RuntimeConfig::default()
            });
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a test runtime");
            let server = runtime.block_on(test_server_with_worlds_and_config(
                domain.name.clone(),
                std::slice::from_ref(&domain),
                std::slice::from_ref(world),
                index,
                config,
            ))?;
            Ok(Self { server, fixture, runtime })
        }

        pub(crate) fn join(&self, id: u128, name: &'static str) -> Arc<Player> {
            let world = Arc::clone(&self.fixture.world);
            let player = TestPlayerBuilder::new(Arc::clone(&world), name, next_entity_id()).uuid(Uuid::from_u128(id)).server(&self.server).build();
            assert!(self.server.online_players.insert(Arc::clone(&player)));
            assert!(world.add_player(Arc::clone(&player), ResetReason::InitialJoin));
            // as an admission does: the player's own copy of their permissions, which hooks outside commands read
            let state = self.server.player_permission_state(player.gameprofile.id()).unwrap_or_default();
            let effective = self.server.command_permission_snapshot(player.gameprofile.id());
            player.set_permission_state(state.groups().to_vec(), state.overrides().clone(), Default::default(), effective, Default::default());
            player
        }

        /// The op, for tests outside this module.
        pub(crate) fn join_op(&self) -> Arc<Player> {
            self.join(OP, "Op")
        }

        pub(crate) fn console(&self) -> CommandSource {
            CommandSource::new(CommandSender::Console, Arc::clone(&self.server))
        }

        pub(crate) fn player(&self, player: &Arc<Player>) -> CommandSource {
            CommandSource::new(CommandSender::Player(Arc::clone(player)), Arc::clone(&self.server))
        }

        /// Parses and runs `command`; `Err` when it doesn't parse (unknown, or not allowed).
        pub(crate) fn run(&self, source: &CommandSource, command: &str) -> Result<(), String> {
            let (_, stop) = self.start(source, command)?;
            assert!(matches!(stop, ExecutionStop::Completed));
            Ok(())
        }

        /// As `run`, for a command that may wait for something: it's polled by whoever gets it.
        pub(crate) fn start(&self, source: &CommandSource, command: &str) -> Result<(CommandExecutionContext<CommandSource>, ExecutionStop), String> {
            let _in = self.runtime.enter();
            let chain = {
                let d = self.server.command_dispatcher.read();
                let parse = d.parse(command, source.clone());
                d.context_chain(parse)
            };
            let chain = chain.map_err(|e| e.to_string())?;
            let mut execution = CommandExecutionContext::for_source(source);
            execution.queue_initial_command(chain, source.clone(), CommandResultCallback::empty());
            let stop = execution.run();
            Ok((execution, stop))
        }

        pub(crate) fn suggestions(&self, source: &CommandSource, input: &str) -> Vec<String> {
            let d = self.server.command_dispatcher.read();
            let parse = d.parse(input, source.clone());
            let got = d.completion_suggestions(&parse).expect("suggestions");
            got.list().iter().map(|s| s.text().to_owned()).collect()
        }
    }

    #[test]
    fn a_mods_command_is_in_the_tree_and_runs_for_players_and_the_console() {
        let (commands, errors) = specs("cmd_tree", |reg| {
            reg.command("gems")
                .everyone()
                .alias("rubies")
                .executes(|cmd| {
                    cmd.reply(&format!("hi {}", cmd.player_name().unwrap_or_else(|| "console".to_owned())));
                    Ok(1)
                })
                .register();
        });
        assert!(errors.is_empty(), "{errors:?}");
        let t = Test::new("cmd_tree", commands, &[]).unwrap();
        let alice = t.join(PLAIN, "Alice");
        t.run(&t.player(&alice), "gems").unwrap();
        t.run(&t.console(), "gems").unwrap();
        t.run(&t.player(&alice), "rubies").unwrap();
        assert!(t.run(&t.player(&alice), "cmd_tree:gems").is_err(), "`/<mod>:<name>` only when the name is taken");
        assert_eq!(notes(), ["hi Alice", "hi console", "hi Alice"]);
    }

    #[test]
    fn commands_are_for_ops_unless_everyone_and_a_deny_takes_everyone_away() {
        let (commands, _) = specs("cmd_access", |reg| {
            reg.command("secret").executes(|cmd| Ok(i32::from(cmd.player_id().is_some()))).register();
            reg.command("open").everyone().executes(|_| Ok(1)).register();
        });
        const DENIED: u128 = 3;
        let t = Test::new("cmd_access", commands, &[Who { id: DENIED, groups: &[], allow: &[], deny: &["cmd_access.command.open"] }]).unwrap();
        let (plain, op, denied) = (t.join(PLAIN, "Plain"), t.join(OP, "Op"), t.join(DENIED, "Denied"));
        assert!(t.run(&t.player(&plain), "secret").is_err(), "not everyone: ops only");
        assert!(t.run(&t.player(&op), "secret").is_ok());
        assert!(t.run(&t.player(&plain), "open").is_ok());
        assert!(t.run(&t.player(&denied), "open").is_err(), "a deny wins over `everyone`");
        assert!(t.run(&t.console(), "secret").is_ok(), "the console may do everything");
    }

    #[test]
    fn a_needs_permission_path_takes_its_own_key_or_the_commands() {
        let hits = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&hits);
        let (commands, errors) = specs("cmd_paths", move |reg| {
            reg.command("gems")
                .everyone()
                .executes(|_| Ok(1))
                .then(literal("reset").needs_permission().then(argument("player", Arg::player()).executes(move |cmd| {
                    let who = cmd.player("player")?;
                    counted.fetch_add(1, Ordering::SeqCst);
                    cmd.reply(&format!("reset {}", who.name));
                    Ok(1)
                })))
                .register();
        });
        assert!(errors.is_empty(), "{errors:?}");
        const CHILD: u128 = 3;
        const PARENT: u128 = 4;
        const PARENT_NOT_CHILD: u128 = 5;
        let t = Test::new(
            "cmd_paths",
            commands,
            &[
                Who { id: CHILD, groups: &[], allow: &["cmd_paths.command.gems.reset"], deny: &[] },
                Who { id: PARENT, groups: &[], allow: &["cmd_paths.command.gems"], deny: &[] },
                Who { id: PARENT_NOT_CHILD, groups: &[], allow: &["cmd_paths.command.gems"], deny: &["cmd_paths.command.gems.reset"] },
            ],
        )
        .unwrap();
        let plain = t.join(PLAIN, "Plain");
        let (child, parent, not_child) = (t.join(CHILD, "Child"), t.join(PARENT, "Parent"), t.join(PARENT_NOT_CHILD, "Nope"));
        assert!(t.run(&t.player(&plain), "gems").is_ok());
        assert!(t.run(&t.player(&plain), "gems reset Plain").is_err(), "everyone has /gems, not /gems reset");
        assert!(t.run(&t.player(&child), "gems reset Plain").is_ok());
        assert!(t.run(&t.player(&parent), "gems reset Plain").is_ok(), "the command's key covers its paths");
        assert!(t.run(&t.player(&not_child), "gems reset Plain").is_err(), "unless the path is denied");
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        // a bad name is SteelMC's red reply before the hook runs, and the mod stays on
        assert!(t.run(&t.player(&child), "gems reset Nobody").is_ok());
        assert_eq!(hits.load(Ordering::SeqCst), 2);
        assert!(!ModRef::of("cmd_paths").is_off());
    }

    /// api.md 9d-2: a mod's own permission, in a command, by a hook's player and by id.
    #[test]
    fn a_mods_own_permission_has_its_default_and_the_worlds_rules() {
        use super::super::events::BrokenEvent;
        use crate::permission::PermissionRuleContext;

        let held = Arc::new(std::sync::Mutex::new(None));
        let keep = Arc::clone(&held);
        let (commands, errors) = specs("perm_own", |reg| {
            let open = reg.permission("vein_mine").everyone();
            let closed = reg.permission("admin.reload");
            *keep.lock().unwrap() = Some((open, closed));
            reg.command("can").everyone().executes(move |cmd| {
                cmd.reply(&format!("{} {}", cmd.allowed(&open), cmd.allowed(&closed)));
                Ok(1)
            }).register();
        });
        assert!(errors.is_empty(), "{errors:?}");
        let (open, closed) = held.lock().unwrap().unwrap();
        const DENIED: u128 = 3;
        const GIVEN: u128 = 4;
        const NOT_HERE: u128 = 5;
        const ELSEWHERE: u128 = 6;
        let t = Test::new("perm_own", commands, &[
            Who { id: DENIED, groups: &[], allow: &[], deny: &["perm_own.vein_mine"] },
            Who { id: GIVEN, groups: &[], allow: &["perm_own.admin.*"], deny: &[] },
        ]).unwrap();
        let world = &t.fixture.world;
        // a deny that holds in this world only, and one for another world
        for (id, key) in [(NOT_HERE, world.key.clone()), (ELSEWHERE, steel_utils::Identifier::new("other", "place"))] {
            let mut set = PermissionSet::new();
            set.deny_in(PermissionKey::parse("perm_own.vein_mine").unwrap(), PermissionRuleContext::World(key));
            t.server.player_permission_states.write().set(Uuid::from_u128(id), PermissionSubjectState::new(Vec::new(), set));
        }
        super::super::saved::test_world(world);
        let want = [(PLAIN, true, false), (OP, true, true), (DENIED, false, false), (GIVEN, true, true), (NOT_HERE, false, false), (ELSEWHERE, true, false)];
        for (id, vein, reload) in want {
            let player = t.join(id, "Asker");
            t.run(&t.player(&player), "can").unwrap();
            assert_eq!(notes(), [format!("{vein} {reload}")], "player {id}, in a command");
            let ev = BrokenEvent { player: &player, world, owner: "perm_own", pos: steel_utils::BlockPos::new(0, 64, 0), state: steel_utils::BlockStateId(0), tool: super::super::hooks::Held::new(steel_registry::item_stack::ItemStack::empty()), asked: Default::default() };
            assert_eq!((ev.allowed(&open), ev.allowed(&closed)), (vein, reload), "player {id}, in an event");
            assert_eq!((open.allows(&ev.player_id()), closed.allows(&ev.player_id())), (vein, reload), "player {id}, by id");
        }
        t.run(&t.console(), "can").unwrap();
        assert_eq!(notes(), ["true true"], "the console may do everything");
        // `/execute as` lends no rights: the op typed it, so the op's hold, not the target's
        let op = t.server.get_players().into_iter().find(|p| p.gameprofile.id() == Uuid::from_u128(OP)).unwrap();
        t.run(&t.player(&op), "execute as 00000000-0000-0000-0000-000000000003 run can").unwrap();
        assert_eq!(notes(), ["true true"]);
        assert!(!open.allows("not a uuid"));
        assert!(t.server.permission_rule_suggestions().contains(&"perm_own.vein_mine".to_owned()), "/perms suggests it");
    }

    #[test]
    fn a_bad_permission_name_is_a_registration_error() {
        let (_, errors) = specs("perm_bad", |reg| {
            for name in ["Vein", "", "a..b", "a.*", "command.gems", "twice", "twice"] {
                let _ = reg.permission(name);
            }
        });
        assert_eq!(errors.len(), 6, "{errors:?}");
        assert!(errors[4].contains("own permissions") && errors[5].contains("declared twice"), "{errors:?}");
    }

    #[test]
    fn an_err_is_a_red_reply_not_a_failure() {
        let (commands, _) = specs("cmd_err", |reg| {
            reg.command("home").everyone().executes(|cmd| Err(cmd.fail("No such home."))).register();
        });
        let t = Test::new("cmd_err", commands, &[]).unwrap();
        let alice = t.join(PLAIN, "Alice");
        t.run(&t.player(&alice), "home").unwrap();
        t.run(&t.player(&alice), "home").unwrap();
        assert_eq!(notes(), ["red: No such home.", "red: No such home."]);
        assert!(!ModRef::of("cmd_err").is_off());
    }

    #[test]
    fn execute_as_gives_the_target_and_keeps_the_initiators_rights() {
        let (commands, _) = specs("cmd_as", |reg| {
            reg.command("whoami")
                .executes(|cmd| {
                    cmd.reply(&cmd.player_name().unwrap_or_else(|| "nobody".to_owned()));
                    Ok(1)
                })
                .register();
        });
        let t = Test::new("cmd_as", commands, &[]).unwrap();
        let (plain, op) = (t.join(PLAIN, "Plain"), t.join(OP, "Op"));
        t.run(&t.player(&op), "execute as Plain run whoami").unwrap();
        t.run(&t.console(), "whoami").unwrap();
        assert_eq!(notes(), ["Plain", "nobody"], "the target, and the console has no player");
        assert!(t.run(&t.player(&plain), "whoami").is_err(), "Plain can't, though an op made Plain run it");
    }

    #[test]
    fn too_many_changes_are_a_red_reply_and_none_are_made() {
        let (commands, _) = specs("cmd_cap", |reg| {
            reg.command("fill_all")
                .executes(|cmd| {
                    let world = cmd.source_world();
                    let stone = State::of("minecraft:stone").unwrap();
                    for i in 0..=super::super::writes::MAX_WRITES {
                        world.set_block(Pos { x: i as i32 % 64, y: 64 + (i / 4096) as i32, z: (i as i32 / 64) % 64 }, stone);
                    }
                    Ok(1)
                })
                .register();
        });
        let t = Test::new("cmd_cap", commands, &[]).unwrap();
        t.run(&t.console(), "fill_all").unwrap();
        assert_eq!(notes(), [format!("red: The command made too many changes (over {}), so none were made.", super::super::writes::MAX_WRITES)]);
        assert!(!ModRef::of("cmd_cap").is_off());
    }

    #[test]
    fn a_panic_is_a_failure_and_a_switched_off_mods_command_says_so() {
        let hits = Arc::new(AtomicU32::new(0));
        let counted = Arc::clone(&hits);
        let (commands, _) = specs("cmd_panic", move |reg| {
            reg.command("boom")
                .executes(move |_| {
                    counted.fetch_add(1, Ordering::SeqCst);
                    panic!("on purpose")
                })
                .register();
        });
        let t = Test::new("cmd_panic", commands, &[]).unwrap();
        t.run(&t.console(), "boom").unwrap();
        assert!(ModRef::of("cmd_panic").is_off());
        t.run(&t.console(), "boom").unwrap();
        assert_eq!(hits.load(Ordering::SeqCst), 1, "not called once switched off");
        assert_eq!(notes(), ["red: The command failed (cmd_panic).", "red: Mod `cmd_panic` is switched off after a failure (see the server log)."]);
    }

    #[test]
    fn suggestions_see_who_asks_and_are_filtered_by_what_is_typed() {
        let (commands, errors) = specs("cmd_suggest", |reg| {
            reg.command("fruit")
                .everyone()
                .then(argument("kind", Arg::word()).optional().suggest_with(|s| vec!["apple".to_owned(), s.player_name()]).executes(|_| Ok(1)))
                .then(literal("fixed").then(argument("n", Arg::word()).suggest(["one", "two"]).executes(|_| Ok(1))))
                .register();
        });
        assert!(errors.is_empty(), "{errors:?}");
        let t = Test::new("cmd_suggest", commands, &[]).unwrap();
        let ann = t.join(PLAIN, "Ann");
        let mut all = t.suggestions(&t.player(&ann), "fruit ");
        all.sort();
        assert_eq!(all, ["Ann", "apple", "fixed"]);
        assert_eq!(t.suggestions(&t.player(&ann), "fruit ap"), ["apple"]);
        assert!(!t.suggestions(&t.console(), "fruit ").contains(&"apple".to_owned()), "never run for the console");
        assert_eq!(t.suggestions(&t.player(&ann), "fruit fixed t"), ["two"]);
        assert!(t.run(&t.player(&ann), "fruit").is_ok(), "the argument is optional");
    }

    #[test]
    fn two_mods_with_one_name_are_both_reachable() {
        let (mut commands, _) = specs("cmd_home_a", |reg| {
            reg.command("home").everyone().executes(|cmd| {
                cmd.reply("a");
                Ok(1)
            }).register();
        });
        commands.extend(specs("cmd_home_b", |reg| {
            reg.command("home").everyone().executes(|cmd| {
                cmd.reply("b");
                Ok(1)
            }).register();
        }).0);
        let t = Test::new("cmd_home", commands, &[]).unwrap();
        for c in ["home", "cmd_home_a:home", "cmd_home_b:home"] {
            t.run(&t.console(), c).unwrap();
        }
        assert_eq!(notes(), ["a", "a", "b"]);
    }

    #[test]
    fn collisions_name_who_has_the_name() {
        let (mut commands, _) = specs("cmd_col_a", |reg| {
            reg.command("list").executes(|_| Ok(1)).register();
            reg.command("home").alias("h").executes(|_| Ok(1)).register();
        });
        commands.extend(specs("cmd_col_b", |reg| reg.command("h").executes(|_| Ok(1)).register()).0);
        let lost = collisions(&commands, &["list".to_owned()]);
        assert_eq!(
            lost,
            [("cmd_col_a", "list".to_owned(), "a built-in command".to_owned()), ("cmd_col_b", "h".to_owned(), "mod `cmd_col_a`".to_owned())]
        );
    }

    #[test]
    fn a_bad_spec_is_refused_with_its_name_and_a_build_error_stops_the_server() {
        let (commands, errors) = specs("cmd_bad", |reg| {
            reg.command("Bad Name").executes(|_| Ok(1)).register();
            reg.command("lonely").then(literal("leaf")).register();
            reg.command("opt").then(literal("x").optional().executes(|_| Ok(1))).register();
        });
        assert!(commands.is_empty());
        assert_eq!(errors.len(), 3, "{errors:?}");
        assert!(errors.iter().all(|e| e.starts_with("mod `cmd_bad`")), "{errors:?}");
        // the same command twice slips past one mod's checks (as two mods' lists merged wrongly would); SteelMC
        // refuses it and the server doesn't start
        let (one, _) = specs("cmd_twice", |reg| reg.command("twice").executes(|_| Ok(1)).register());
        let two = [one.clone(), one].concat();
        assert!(Test::new("cmd_twice", two, &[]).is_err());
    }
}
