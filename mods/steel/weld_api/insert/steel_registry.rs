//! Weld's module in steel-registry (inserted by the `weld_api` mod): the hook mods register through
//! (design, phase 2 §1). `init_vanilla_registry` calls `run_register_hook` between building the vanilla
//! registry and freezing it, so modded ids always come after vanilla ones.
//!
//! It also holds the item hooks of the load path (design, cross-cutting §3, point 5): SteelMC skips an
//! item stack whose item it doesn't know without any error, so while a chunk is decoded these note the
//! unknown item in the decode scope, and the chunk stays on disk instead.

use std::sync::OnceLock;

use simdnbt::borrow::{NbtCompound, NbtTag};
use steel_utils::Identifier;
use steel_utils::weld::decode_scope;

use crate::advancement::registry::{AdvancementHolder, AdvancementRegistry};
use crate::{REGISTRY, Registry, RegistryExt as _};

static REGISTER_HOOK: OnceLock<fn(&mut Registry)> = OnceLock::new();

/// Sets the function that registers the mods' content. Set once, before `main` (weld_api does it with
/// a constructor), so every path that builds the registry gets the mods, tests included.
pub fn set_register_hook(hook: fn(&mut Registry)) {
    let _ = REGISTER_HOOK.set(hook);
}

/// Runs the hook, if one is set. Injected right after `Registry::new_vanilla()` in
/// `init_vanilla_registry`.
pub fn run_register_hook(registry: &mut Registry) {
    if let Some(hook) = REGISTER_HOOK.get() {
        hook(registry);
    }
}

/// An advancement of a mod's. Its conditions are "impossible" to SteelMC, as vanilla's are: Weld watches them. `rewards`:
/// experience, and loot tables.
#[must_use]
pub fn advancement(
    key: Identifier,
    parent: Option<Identifier>,
    criteria: Vec<String>,
    display: Option<crate::advancement::display::DisplayInfo>,
    send_telemetry_event: bool,
    requirements: Vec<Vec<String>>,
    rewards: (i32, Vec<Identifier>),
) -> AdvancementHolder {
    use crate::advancement::criterion::{AnyCriterion, Criterion, ImpossibleInstance, ImpossibleTrigger};
    let criterion = || Box::new(Criterion::<ImpossibleInstance, ImpossibleTrigger>::default()) as Box<dyn AnyCriterion>;
    AdvancementHolder::Dynamic(std::sync::Arc::new(crate::advancement::Advancement {
        key,
        parent,
        criteria: criteria.into_iter().map(|name| (name, criterion())).collect(),
        display,
        send_telemetry_event,
        requirements: crate::advancement::AdvancementRequirement { requirements: requirements.into_iter().map(|any| any.into_iter().map(Into::into).collect()).collect() },
        rewards: crate::advancement::AdvancementRewards { experience: rewards.0, loots: rewards.1, ..Default::default() },
    }))
}

static ADVANCEMENTS: OnceLock<Vec<AdvancementHolder>> = OnceLock::new();

/// The mods' advancements, for when `/reload` goes back to vanilla's.
pub fn set_advancements(all: Vec<AdvancementHolder>) {
    let _ = ADVANCEMENTS.set(all);
}

/// Hook (`tail` on `AdvancementRegistry::reset_to_vanilla`): the mods' own again, which would be gone after a second reload.
pub fn put_back_advancements(registry: &AdvancementRegistry, _done: &mut ()) {
    if let Some(all) = ADVANCEMENTS.get() {
        registry.register_all(all);
    }
}

/// Notes `id` in the decode scope when it names an item the registry doesn't know.
fn note_item(id: Option<&str>) {
    let Some(id) = id.and_then(|s| s.parse::<Identifier>().ok()) else { return };
    if REGISTRY.items.by_key(&id).is_none() {
        decode_scope::note(|| format!("item {id}"));
    }
}

/// Hook (`head` on `ItemStack::from_nbt_tag`): notes an unknown item while a chunk is decoded.
pub fn note_item_tag<R>(tag: &mut NbtTag<'_, '_>) -> Option<R> {
    if decode_scope::is_open()
        && let Some(compound) = tag.compound()
    {
        note_item(compound.string("id").map(|s| s.to_str()).as_deref());
    }
    None
}

/// Hook (`head` on `ItemStack::from_borrowed_compound`): the same, for the other way items are loaded.
pub fn note_item_compound<R>(compound: &mut &NbtCompound<'_, '_>) -> Option<R> {
    if decode_scope::is_open() {
        note_item(compound.string("id").map(|s| s.to_str()).as_deref());
    }
    None
}

/// Notes every name in one component's value that no registry has.
fn note_names(key: &str, value: &NbtTag<'_, '_>) {
    let mut value = value.to_owned();
    crate::weld_names::component(key, &mut value, &mut |of, name| {
        if name.parse::<Identifier>().is_ok_and(|id| !of.known(&id)) {
            decode_scope::note(|| format!("{} {name}", of.word()));
        }
        false
    });
}

/// Hook (`head` on `DataComponentPatch::from_nbt_tag` and `DataComponentMap::from_nbt_tag`): one name in a component
/// that isn't known loses the whole item (or everything a block entity had stored), so while a chunk is decoded they
/// are noted too.
pub fn note_component_names<R>(tag: &mut NbtTag<'_, '_>) -> Option<R> {
    if decode_scope::is_open()
        && let Some(components) = tag.compound()
    {
        for key in crate::weld_names::COMPONENTS {
            if let Some(value) = components.get(key) {
                note_names(key, &value);
            }
        }
    }
    None
}

/// Hook (`head` on `BannerPatternLayers::from_nbt_tag`): the same for a placed banner, whose layers aren't in a
/// component.
pub fn note_banner_names<R>(tag: &mut NbtTag<'_, '_>) -> Option<R> {
    if decode_scope::is_open() {
        note_names("minecraft:banner_patterns", tag);
    }
    None
}

/// Light overrides of modded block states (design, client.md 8a: `light` and `light_when`), from the
/// first overridden state on. Set once, when registration ends; vanilla states never reach the table.
static LIGHT: OnceLock<(u16, Box<[Option<crate::blocks::BlockLightProperties>]>)> = OnceLock::new();

/// Sets the overrides (by state id). Only the first call counts: the registry is built once.
pub fn set_light_overrides(overrides: &[(steel_utils::BlockStateId, crate::blocks::BlockLightProperties)]) {
    let Some(first) = overrides.iter().map(|(s, _)| s.0).min() else { return };
    let last = overrides.iter().map(|(s, _)| s.0).max().unwrap_or(first);
    let mut table = vec![None; usize::from(last - first) + 1].into_boxed_slice();
    for (state, light) in overrides {
        table[usize::from(state.0 - first)] = Some(*light);
    }
    let _ = LIGHT.set((first, table));
}

/// A mod's block's shape for each of its states, in their order.
#[derive(Debug)]
pub struct OwnShapes {
    pub outline: &'static [crate::blocks::shapes::VoxelShape],
    /// Also what other blocks stand on and what the camera and suffocating go by.
    pub collision: &'static [crate::blocks::shapes::VoxelShape],
    pub occlusion: &'static [crate::blocks::shapes::VoxelShape],
}

/// Hooks (`head` on `Block`'s shape getters): a mod's block's own.
pub fn own_outline(block: &crate::blocks::Block, state: &mut u16) -> Option<crate::blocks::shapes::VoxelShape> {
    block.weld_shapes?.outline.get(usize::from(*state)).copied()
}
pub fn own_collision(block: &crate::blocks::Block, state: &mut u16) -> Option<crate::blocks::shapes::VoxelShape> {
    block.weld_shapes?.collision.get(usize::from(*state)).copied()
}
pub fn own_occlusion(block: &crate::blocks::Block, state: &mut u16) -> Option<crate::blocks::shapes::VoxelShape> {
    block.weld_shapes?.occlusion.get(usize::from(*state)).copied()
}
/// Vanilla's rare second shape to click (a cauldron's inside): none.
pub fn own_interaction(block: &crate::blocks::Block, _state: &mut u16) -> Option<crate::blocks::shapes::VoxelShape> {
    block.weld_shapes.map(|_| crate::blocks::shapes::VoxelShape::EMPTY)
}

/// Hook (`head` on `BlockRegistry::get_light_properties`): a modded state's own light.
pub fn light_override(
    _blocks: &crate::blocks::BlockRegistry,
    state: &mut steel_utils::BlockStateId,
) -> Option<crate::blocks::BlockLightProperties> {
    let (first, table) = LIGHT.get()?;
    *table.get(usize::from(state.0.checked_sub(*first)?))?
}

/// Puts a mod's enchantment in the place of the one with its name (`register` would add a second one), before the
/// freeze. Its number stays, so every tag and saved item is right.
pub fn replace_enchantment(registry: &mut Registry, new: crate::enchantment::EnchantmentRef) {
    let enchantments = &mut registry.enchantments;
    if let Some(id) = enchantments.enchantments_by_key.get(&new.key).copied() {
        enchantments.enchantments_by_id[id] = new;
    }
}

// ---- Features and processor lists from mods' data files (step9h.md) ----

macro_rules! put {
    ($($(#[$doc:meta])* $name:ident($entry:ty) $field:ident $by_id:ident $by_key:ident;)*) => { $(
        $(#[$doc])*
        pub fn $name(registry: &mut Registry, new: &'static $entry) -> Option<&'static $entry> {
            let all = &mut registry.$field;
            let Some(id) = all.$by_key.get(&new.key).copied() else {
                all.register(new);
                return None;
            };
            let _ = new.id.set(id);
            Some(std::mem::replace(&mut all.$by_id[id], new))
        }
    )* };
}
put! {
    /// Adds a feature before the freeze, or puts it in the place (and number) of the one with its name, which it returns.
    put_feature(crate::feature::ConfiguredFeature) configured_features features_by_id features_by_key;
    /// The same for a placed feature.
    put_placed_feature(crate::feature::PlacedFeature) placed_features features_by_id features_by_key;
    /// The same for a processor list.
    put_processors(crate::structure_processor::StructureProcessorList) structure_processors lists_by_id lists_by_key;
    /// The same for a structure.
    put_structure(crate::structure::StructureData) structures structures_by_id structures_by_key;
}

// ---- Recipes from mods' data files (api.md 9a-2) ----

/// Takes a recipe out before the freeze (a mod's file disables it): `RecipeRegistry` has no remove. Its two maps
/// are rebuilt from the list, as `freeze` does; returns whether there was one.
pub fn remove_recipe(recipes: &mut crate::recipe::RecipeRegistry, key: &Identifier) -> bool {
    let Some(index) = recipes.by_key.get(key).copied() else { return false };
    recipes.recipes.remove(index);
    recipes.by_key.clear();
    recipes.by_type.clear();
    for (index, recipe) in recipes.recipes.iter().copied().enumerate() {
        recipes.by_key.insert(recipe.key().clone(), index);
        recipes.by_type.entry(recipe.recipe_type().key.clone()).or_default().push(index);
    }
    true
}

thread_local! {
    /// The registry this thread looks names up in until `REGISTRY` is published.
    static FILLING: std::cell::Cell<*const Registry> = const { std::cell::Cell::new(std::ptr::null()) };
}

/// Runs `f`, a reader of SteelMC's that looks names up in `REGISTRY`, while `registry` is still being filled: until
/// `REGISTRY` is there, this thread's look-ups go to `registry`.
pub fn while_filling<R>(registry: &Registry, f: impl FnOnce() -> R) -> R {
    struct Back(*const Registry);
    impl Drop for Back {
        fn drop(&mut self) {
            FILLING.set(self.0);
        }
    }
    let _back = Back(FILLING.replace(registry));
    f()
}

/// Hook (`after` the `get` in `RegistryLock::deref`). Once `REGISTRY` is there it's one check, which `deref` makes anyway.
#[inline]
pub fn filling(_lock: &crate::registry::RegistryLock, found: &mut Option<&Registry>) {
    if found.is_none() {
        *found = pending();
    }
}

#[cold]
fn pending<'r>() -> Option<&'r Registry> {
    // SAFETY: not null only inside `while_filling`, which borrows the registry for as long. The readers called there look an
    // entry up and keep that (a `&'static` of its own), not the registry.
    unsafe { FILLING.get().as_ref() }
}

/// Worlds that have another name now, as saves may still name them: old name, new name.
static RENAMED_WORLDS: std::sync::RwLock<Vec<(Identifier, Identifier)>> = std::sync::RwLock::new(Vec::new());

/// Set when a server reads its worlds, before it opens any.
pub fn rename_worlds(moved: Vec<(Identifier, Identifier)>) {
    *RENAMED_WORLDS.write().unwrap_or_else(std::sync::PoisonError::into_inner) = moved;
}

/// What a saved world is called now, when it's called something else.
pub fn world_now(old: &Identifier) -> Option<Identifier> {
    let moved = RENAMED_WORLDS.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    moved.iter().find(|(o, _)| o == old).map(|(_, now)| now.clone())
}

/// Hook (`tail` on `GlobalPos::from_owned_nbt`): a compass's lodestone in a renamed world.
pub fn compass_world(read: &mut Option<crate::data_components::components::GlobalPos>) {
    if let Some(now) = read.as_ref().and_then(|p| world_now(p.dimension())) {
        *read = read.take().map(|p| crate::data_components::components::GlobalPos::new(now, p.pos()));
    }
}

// ---- Signs (step9m.md 3) ----

/// The mods' signs, and whether each hangs: vanilla's block entity types have a fixed list of blocks.
static SIGNS: std::sync::RwLock<Vec<(crate::blocks::BlockRef, bool)>> = std::sync::RwLock::new(Vec::new());

/// A mod's sign, once its block is registered: it has vanilla's block entity.
pub fn add_sign(types: &mut crate::block_entity_type::BlockEntityTypeRegistry, block: crate::blocks::BlockRef, hangs: bool) {
    let id = *block.id.get().expect("the block was just registered");
    if types.blocks_with_block_entities.len() <= id {
        types.blocks_with_block_entities.resize(id + 1, false);
    }
    types.blocks_with_block_entities[id] = true;
    SIGNS.write().unwrap_or_else(std::sync::PoisonError::into_inner).push((block, hangs));
}

/// Hook (`head` on `BlockEntityType::is_valid`): vanilla's sign types accept the mods' signs.
pub fn is_sign(entity: &crate::block_entity_type::BlockEntityType, block: &mut crate::blocks::BlockRef) -> Option<bool> {
    if &*block.key.namespace == "minecraft" {
        return None;
    }
    let hangs = match &*entity.key.path {
        "sign" => false,
        "hanging_sign" => true,
        _ => return None,
    };
    let signs = SIGNS.read().unwrap_or_else(std::sync::PoisonError::into_inner);
    signs.iter().any(|(sign, h)| std::ptr::eq(*sign, *block) && *h == hangs).then_some(true)
}
