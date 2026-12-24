//! Migrations (design, cross-cutting §3, point 3): old saves keep loading after a mod renames a block or
//! adds a property to one.
//!
//! A mod declares them in `register`:
//!
//! ```ignore
//! let lamp = reg.block("ruby_lamp").copy_of("minecraft:redstone_lamp").register();
//! reg.migrate_property(lamp, "lit", "false");   // saved before it had `lit`: load as lit=false
//! reg.migrate_rename("old_lamp", lamp);         // saved as `<mod>:old_lamp`: load as this block
//! ```
//!
//! A `head` hook on SteelMC's `ChunkStorage::resolve_block_state` answers for saved states that need one,
//! before SteelMC's own lookup (which would refuse them). The start check accepts a renamed block and
//! an added property only when a migration covers it. Saves aren't rewritten up front: a chunk is
//! saved in the new form the next time it changes.

use std::collections::HashSet;
use std::io;
use std::sync::OnceLock;

use steel_registry::REGISTRY;
use steel_registry::weld_names::Of;
use steel_utils::{BlockStateId, Identifier};

use crate::chunk_saver::PersistentChunk;

/// One mod's migrations, as `register` declared them (kept in `Registered`).
#[derive(Debug, Default)]
pub struct Migrations {
    /// Old block name → the block it is now.
    pub renames: Vec<(Identifier, Identifier)>,
    /// A block, a property it gained, and the value old saves get.
    pub defaults: Vec<(Identifier, String, String)>,
    /// Mods' blocks with no states, or ones of the mod's own: a saved state that's gone or new loads as the usual one, so a mod can
    /// change them freely.
    pub forgiving: Vec<Forgiving>,
    /// A block, one of its states, and a word of it that was called something else.
    pub states: Vec<(Identifier, String, String, String)>,
    /// Old name → new name of anything else (an attribute, a sound, ..): the registry knows both.
    pub entries: Vec<(Of, Identifier, Identifier)>,
    /// The same for items: an item's own rename, a renamed block's item, a renamed mob's egg.
    pub items: Vec<(Identifier, Identifier)>,
    /// Old name → the dimension it is now.
    pub dimensions: Vec<(Identifier, Identifier)>,
}

/// A block whose saved states needn't match: each of its properties now, the values it can have, and the usual one.
#[derive(Debug)]
pub struct Forgiving {
    pub block: Identifier,
    pub properties: Vec<(&'static str, Vec<&'static str>, &'static str)>,
}

impl Forgiving {
    pub(crate) fn of(block: steel_registry::blocks::BlockRef) -> Self {
        let mut left = usize::from(block.default_state_offset);
        let mut properties: Vec<_> = block
            .properties
            .iter()
            .rev()
            .map(|p| {
                let usual = p.value_name_from_index(left % p.value_count());
                left /= p.value_count();
                (p.get_name(), (0..p.value_count()).map(|i| p.value_name_from_index(i)).collect(), usual)
            })
            .collect();
        properties.reverse();
        Self { block: block.key.clone(), properties }
    }

    /// The saved states as the block has them now.
    fn known<'a>(&'a self, saved: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let value = |name: &str| saved.iter().find(|(p, _)| *p == name).map(|(_, v)| *v);
        self.properties.iter().map(|(name, values, usual)| (*name, value(name).filter(|v| values.contains(v)).unwrap_or(usual))).collect()
    }
}

/// What `migrate_rename` takes: a handle from registering a block, an item, a mob, an attribute, an effect, a potion or a sound.
pub trait Renamed {
    #[doc(hidden)]
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str);
}

impl Renamed for super::ModBlock {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_block(old_name, self);
    }
}

impl Renamed for super::ModItem {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_item(old_name, self);
    }
}

/// Its spawn egg's old name goes along.
impl Renamed for super::mobs::ModMob {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_entry(Of::EntityType, old_name, self.name());
    }
}

/// Land saved under the old name is this biome; its patches stay where the oldest name put them.
impl Renamed for super::biomes::ModBiome {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_entry(Of::Biome, old_name, self.name());
    }
}

/// Its land goes along, and players, beds and compasses in it.
impl Renamed for super::dimensions::ModDimension {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_dimension(old_name, self.name());
    }
}

impl Renamed for super::attributes::ModAttribute {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_entry(Of::Attribute, old_name, self.name());
    }
}

/// An entry of the mod's data files, for `migrate_rename`: `reg.migrate_rename("ruby_finder", Entry::enchantment("gem_finder"))`.
#[derive(Debug, Clone, Copy)]
pub struct Entry<'n>(Of, &'n str);

impl<'n> Entry<'n> {
    /// `data/<mod id>/enchantment/<name>.json`.
    #[must_use]
    pub const fn enchantment(name: &'n str) -> Self {
        Self(Of::Enchantment, name)
    }
    /// `data/<mod id>/damage_type/<name>.json`.
    #[must_use]
    pub const fn damage_type(name: &'n str) -> Self {
        Self(Of::DamageType, name)
    }
    /// `data/<mod id>/trim_material/<name>.json`.
    #[must_use]
    pub const fn trim_material(name: &'n str) -> Self {
        Self(Of::TrimMaterial, name)
    }
    /// `data/<mod id>/trim_pattern/<name>.json`.
    #[must_use]
    pub const fn trim_pattern(name: &'n str) -> Self {
        Self(Of::TrimPattern, name)
    }
    /// `data/<mod id>/jukebox_song/<name>.json`, or the song Weld made for a sound.
    #[must_use]
    pub const fn song(name: &'n str) -> Self {
        Self(Of::Song, name)
    }
    /// `data/<mod id>/banner_pattern/<name>.json`.
    #[must_use]
    pub const fn banner_pattern(name: &'n str) -> Self {
        Self(Of::BannerPattern, name)
    }
}

impl Renamed for Entry<'_> {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_entry(self.0, old_name, self.1);
    }
}

impl Renamed for super::effects::ModEffect {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_entry(Of::Effect, old_name, self.name());
    }
}

impl Renamed for super::effects::ModPotion {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_entry(Of::Potion, old_name, self.name());
    }
}

impl Renamed for super::sounds::Sound {
    fn rename(self, reg: &mut super::Registrar<'_>, old_name: &str) {
        reg.rename_entry(Of::Sound, old_name, self.name());
    }
}

impl Migrations {
    /// The property defaults for one block.
    pub fn defaults_for<'a>(&'a self, block: &'a Identifier) -> impl Iterator<Item = (&'a str, &'a str)> + 'a {
        self.defaults.iter().filter(move |(b, _, _)| b == block).map(|(_, p, v)| (p.as_str(), v.as_str()))
    }

    /// What a saved block is now called, following a rename if there is one.
    #[must_use]
    pub fn renamed<'a>(&'a self, name: &'a Identifier) -> &'a Identifier {
        self.renames.iter().find(|(old, _)| old == name).map_or(name, |(_, new)| new)
    }

    /// Whether `old`, an entry of that registry, only changed its name.
    #[must_use]
    pub fn entry_renamed(&self, of: Of, old: &str) -> bool {
        self.entries.iter().any(|(o, k, _)| *o == of && k.to_string() == old)
    }

    /// A saved block name and properties, as they are now: the name after any rename, and any property
    /// the save lacks filled in from the defaults. `None` when no migration applies.
    #[must_use]
    pub fn apply<'a>(
        &'a self,
        name: &'a Identifier,
        saved: &[(&'a str, &'a str)],
    ) -> Option<(&'a Identifier, Vec<(&'a str, &'a str)>)> {
        let target = self.renamed(name);
        let mut properties = saved.to_vec();
        for (property, value) in self.defaults_for(target) {
            if !properties.iter().any(|(p, _)| *p == property) {
                properties.push((property, value));
            }
        }
        let mut changed = !std::ptr::eq(target, name) || properties.len() != saved.len();
        for (_, state, old, new) in self.states.iter().filter(|(b, ..)| b == target) {
            for (p, v) in properties.iter_mut().filter(|(p, v)| p == state && v == old) {
                (*p, *v) = (state, new);
                changed = true;
            }
        }
        if let Some(own) = self.forgiving.iter().find(|f| f.block == *target) {
            let known = own.known(&properties);
            changed |= known.len() != properties.len() || !known.iter().all(|p| properties.contains(p));
            if changed {
                properties = known;
            }
        }
        changed.then_some((target, properties))
    }
}

/// The blocks a migration may apply to, by saved name, for a quick "nothing to do" in the hook.
static AFFECTED: OnceLock<HashSet<Identifier>> = OnceLock::new();

fn affected() -> &'static HashSet<Identifier> {
    AFFECTED.get_or_init(|| {
        let Some(m) = super::registered().map(|r| &r.migrations) else { return HashSet::new() };
        m.renames.iter().map(|(old, _)| old).chain(m.defaults.iter().map(|(b, _, _)| b)).chain(m.forgiving.iter().map(|f| &f.block)).cloned().collect()
    })
}

/// Hook (`head` on `ChunkStorage::resolve_block_state`): answers for a saved state a migration covers;
/// anything else goes on to SteelMC's own lookup.
pub fn resolve_block_state(chunk: &mut &PersistentChunk<'_>, index: &mut u16) -> Option<io::Result<BlockStateId>> {
    let affected = affected();
    if affected.is_empty() {
        return None;
    }
    let state = chunk.block_states.get(usize::from(*index))?;
    if !affected.contains(&state.name) {
        return None;
    }
    let migrations = &super::registered()?.migrations;
    let (name, properties) = migrations.apply(&state.name, &state.properties)?;
    if state.properties.iter().any(|p| !properties.contains(p)) {
        static SAID: std::sync::Mutex<Vec<Identifier>> = std::sync::Mutex::new(Vec::new());
        let mut said = super::lock(&SAID);
        if !said.contains(name) {
            said.push(name.clone());
            log::warn!("[Weld API] a saved \"{name}\" has states the mod changed since ({:?}): it loads as {properties:?}. Said once per block", state.properties);
        }
    }
    REGISTRY.blocks.state_id_from_properties(name, &properties).map(Ok)
}

#[cfg(test)]
mod tests {
    use steel_utils::Identifier;

    use super::Migrations;

    fn id(s: &str) -> Identifier {
        s.parse().unwrap()
    }

    #[test]
    fn a_state_thats_gone_or_new_loads_as_the_usual_one() {
        let chair = super::Forgiving { block: id("gems:chair"), properties: vec![("cushion", vec!["none", "crimson"], "none"), ("folded", vec!["true", "false"], "false")] };
        let m = Migrations { forgiving: vec![chair], states: vec![(id("gems:chair"), "cushion".into(), "red".into(), "crimson".into())], ..Migrations::default() };
        let name = id("gems:chair");
        let now = |saved: &[(&'static str, &'static str)]| m.apply(&name, saved).map(|(_, p)| p.iter().map(|(p, v)| format!("{p}={v}")).collect::<Vec<_>>().join(" "));
        assert_eq!(now(&[("cushion", "none"), ("folded", "true")]), None, "as saved");
        assert_eq!(now(&[("cushion", "red"), ("folded", "true")]).as_deref(), Some("cushion=crimson folded=true"));
        assert_eq!(now(&[("cushion", "blue"), ("legs", "4")]).as_deref(), Some("cushion=none folded=false"));
        assert_eq!(now(&[]).as_deref(), Some("cushion=none folded=false"));
    }

    #[test]
    fn a_rename_and_a_default_apply_together() {
        let m = Migrations {
            renames: vec![(id("gems:old_lamp"), id("gems:ruby_lamp"))],
            defaults: vec![(id("gems:ruby_lamp"), "lit".into(), "false".into())],
            ..Migrations::default()
        };
        let old = id("gems:old_lamp");
        let (name, props) = m.apply(&old, &[]).expect("both apply");
        assert_eq!(name.to_string(), "gems:ruby_lamp");
        assert_eq!(props, [("lit", "false")]);

        let lamp = id("gems:ruby_lamp");
        assert_eq!(m.apply(&lamp, &[]).unwrap().1, [("lit", "false")], "an unrenamed save gets the default");
        assert!(m.apply(&lamp, &[("lit", "true")]).is_none(), "a save that has the property is left alone");
        assert!(m.apply(&id("gems:other"), &[]).is_none());
    }
}
