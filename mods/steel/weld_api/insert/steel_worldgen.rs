//! Weld's module in steel-worldgen (inserted by the `weld_api` mod): mods' structures (step9h.md, 9h-3).
//!
//! Pools, templates and structure sets aren't registries: each world's generator asks two functions for vanilla's. Hooks
//! here give it the mods' too. `weld_api` lays them ready, as this crate can't see it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{PoisonError, RwLock};

use steel_registry::template_pool::{TemplateData, TemplatePoolData};
use steel_utils::Identifier;

use crate::structure::generator::StructureGeneratorAssets;
use crate::structure::placement::{StructureSet, convert_structure_set};

/// What mods add and change.
#[derive(Debug, Default)]
pub struct Structures {
    /// New pools, and vanilla's as mods changed them.
    pub pools: Vec<TemplatePoolData>,
    /// Their structure files' sizes and jigsaw blocks.
    pub templates: Vec<(Identifier, TemplateData)>,
    /// All sets, vanilla's first, where a mod changed any.
    pub sets: Option<Vec<(Identifier, StructureSet)>>,
}

static MODS: RwLock<Option<&'static Structures>> = RwLock::new(None);

/// Only vanilla's: for SteelMC's tests that compare with a vanilla server.
static ONLY_VANILLA: AtomicBool = AtomicBool::new(false);

/// Lays the mods' structures ready, for every world made from then on. Called when the mods are registered.
pub fn set(structures: Structures) {
    *MODS.write().unwrap_or_else(PoisonError::into_inner) = Some(Box::leak(Box::new(structures)));
}

/// What was set, unless a test wants vanilla's only.
pub fn get() -> Option<&'static Structures> {
    if ONLY_VANILLA.load(Ordering::Relaxed) { None } else { *MODS.read().unwrap_or_else(PoisonError::into_inner) }
}

/// For tests that compare with a vanilla server, from now on.
pub fn only_vanilla(yes: bool) {
    ONLY_VANILLA.store(yes, Ordering::Relaxed);
}

/// Vanilla's sets, whatever mods changed.
pub fn vanilla_sets() -> Vec<(Identifier, StructureSet)> {
    steel_registry::vanilla_structure_sets::vanilla_structure_sets().into_iter().map(convert_structure_set).collect()
}

/// The names of an asset bundle's pools and templates, for tests.
pub fn names(assets: &StructureGeneratorAssets) -> (Vec<Identifier>, Vec<Identifier>) {
    (assets.template_pools.keys().cloned().collect(), assets.templates.keys().cloned().collect())
}

/// Hook (`tail` on `StructureGeneratorAssets::vanilla`).
pub fn more_assets(assets: &mut StructureGeneratorAssets) {
    let Some(mods) = get() else { return };
    assets.template_pools.extend(mods.pools.iter().map(|p| (p.key.clone(), p.clone())));
    assets.templates.extend(mods.templates.iter().cloned());
}

/// Hook (`tail` on `load_vanilla_structure_sets`).
pub fn more_sets(sets: &mut Vec<(Identifier, StructureSet)>) {
    if let Some(all) = get().and_then(|m| m.sets.as_ref()) {
        sets.clone_from(all);
    }
}
