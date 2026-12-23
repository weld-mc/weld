//! Settings players' clients must know (design, client.md 8a): an item's components beyond its `copy_of`'s
//! (stack size, durability, food, fire resistance) and a block's light.
//!
//! The builder methods change the server's own item, after it copied `copy_of`'s components. The bundle then
//! sends, per item, the value of each component they changed, in vanilla's network form, and Weld Client
//! applies them on top of its own copy of `copy_of`: the two sides can't disagree (bug A1). Light is a few
//! rules (a level for every state, or per a state property), which both sides turn into a level per state.

use steel_registry::blocks::{BlockLightProperties, BlockRef, BlockRegistry};
use steel_registry::data_components::vanilla_components::{
    ATTRIBUTE_MODIFIERS, CONSUMABLE, DAMAGE, DAMAGE_RESISTANT, FOOD, MAX_DAMAGE, MAX_STACK_SIZE,
};
use steel_registry::data_components::components::{FoodProperties, ItemAttributeModifierEntry, ItemAttributeModifiers};
use steel_registry::data_components::{DataComponentMap, DataComponentRegistry};
use steel_registry::items::{Item, ItemRef};
use steel_registry::RegistryExt;
use steel_utils::{BlockStateId, Identifier};

/// The components a bundle may change, and Weld Client may apply (bug A4). Weld Client has the same list
/// (`Components.ALLOWED`); a test on each side checks it against this one's text.
pub const ALLOWED_COMPONENTS: &[&str] = &[
    "minecraft:max_stack_size",
    "minecraft:max_damage",
    "minecraft:damage",
    "minecraft:food",
    "minecraft:consumable",
    "minecraft:damage_resistant",
    "minecraft:attribute_modifiers",
];

/// The largest stack vanilla allows.
pub const MAX_STACK: i32 = 99;

/// An item's settings, as its builder collected them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemSettings {
    pub stack_size: Option<i32>,
    pub durability: Option<i32>,
    pub food: Option<(i32, f32)>,
    pub fire_resistant: bool,
    /// Attribute, how, amount, where (`ItemBuilder::modifier`).
    pub modifiers: Vec<(String, super::attributes::Change, f64, super::attributes::WornIn)>,
}

impl ItemSettings {
    /// Sets them on `item` (which already has `copy_of`'s components), and returns the components changed,
    /// sorted. `vanilla` finds the vanilla items whose components these copy (bread's `consumable`, the
    /// netherite ingot's `damage_resistant`). An error is the whole sentence after the item's name.
    pub fn apply(&self, item: &mut Item, modifiers: Vec<ItemAttributeModifierEntry>, vanilla: impl Fn(&str) -> Option<ItemRef>) -> Result<Vec<Identifier>, String> {
        let mut changed = std::collections::BTreeSet::new();
        let c = &mut item.components;
        if let Some(d) = self.durability {
            if d < 1 {
                return Err(format!("durability({d}) must be at least 1"));
            }
            // As vanilla's `Properties.durability`.
            c.set(MAX_DAMAGE, Some(d));
            c.set(DAMAGE, Some(0));
            c.set(MAX_STACK_SIZE, Some(1));
            changed.extend([MAX_DAMAGE.key().clone(), DAMAGE.key().clone(), MAX_STACK_SIZE.key().clone()]);
        }
        if let Some(n) = self.stack_size {
            if !(1..=MAX_STACK).contains(&n) {
                return Err(format!("stack_size({n}) must be 1 to {MAX_STACK}"));
            }
            c.set(MAX_STACK_SIZE, Some(n));
            changed.insert(MAX_STACK_SIZE.key().clone());
        }
        if let Some((nutrition, saturation)) = self.food {
            if !saturation.is_finite() {
                return Err("food: saturation must be a number".to_owned());
            }
            let food = FoodProperties::new(nutrition, saturation, false).map_err(|e| format!("food({nutrition}, {saturation}): {e}"))?;
            c.set(FOOD, Some(food));
            changed.insert(FOOD.key().clone());
            // As vanilla's `Properties.food`: eaten as any food, unless `copy_of` is eaten its own way already.
            if !c.has(CONSUMABLE) {
                let bread = vanilla("minecraft:bread").ok_or("food: vanilla's bread is missing")?;
                c.set(CONSUMABLE, bread.components.get(CONSUMABLE));
                changed.insert(CONSUMABLE.key().clone());
            }
        }
        if self.fire_resistant {
            // As vanilla's `Properties.fireResistant`: the netherite ingot's.
            let ingot = vanilla("minecraft:netherite_ingot").ok_or("fire_resistant: vanilla's netherite ingot is missing")?;
            c.set(DAMAGE_RESISTANT, ingot.components.get(DAMAGE_RESISTANT));
            changed.insert(DAMAGE_RESISTANT.key().clone());
        }
        if !modifiers.is_empty() {
            let mut all = c.get(ATTRIBUTE_MODIFIERS).map(|m| m.modifiers.clone()).unwrap_or_default();
            all.extend(modifiers);
            c.set(ATTRIBUTE_MODIFIERS, Some(ItemAttributeModifiers { modifiers: all }));
            changed.insert(ATTRIBUTE_MODIFIERS.key().clone());
        }
        check_stackable(c)?;
        let changed: Vec<Identifier> = changed.into_iter().collect();
        if let Some(key) = changed.iter().find(|k| !ALLOWED_COMPONENTS.contains(&k.to_string().as_str())) {
            return Err(format!("it changes component \"{key}\", which Weld Client doesn't take"));
        }
        Ok(changed)
    }
}

/// Vanilla's rule (`Item cannot have both durability and be stackable`), which its client checks at join.
fn check_stackable(c: &DataComponentMap) -> Result<(), String> {
    let stack = c.get(MAX_STACK_SIZE).unwrap_or(1);
    if c.has(MAX_DAMAGE) && stack > 1 {
        return Err(format!("has durability and stacks to {stack}; an item with durability stacks to 1 (vanilla's rule)"));
    }
    Ok(())
}

/// A component to send: its key, and its value in vanilla's network form (`None`: removed).
pub type PatchEntry = (Identifier, Option<Vec<u8>>);

/// What a modded item's client copy needs on top of `copy_of`'s components: the values of the components its
/// settings changed (`ItemSettings::apply`); every other one is `copy_of`'s on both sides (bug A1). Encoded
/// when the bundle is built: some of SteelMC's encoders need the finished registry.
pub fn item_patch(item: &Item, changed: &[Identifier], components: &DataComponentRegistry) -> Result<Vec<PatchEntry>, String> {
    changed
        .iter()
        .map(|key| {
            let entry = components.by_key(key).ok_or_else(|| format!("component \"{key}\" isn't registered"))?;
            let Some(data) = item.components.get_raw(key) else { return Ok((key.clone(), None)) };
            let mut bytes = Vec::new();
            entry.write_network(data, &mut bytes).map_err(|e| format!("component \"{key}\": {e}"))?;
            Ok((key.clone(), Some(bytes)))
        })
        .collect()
}

/// A block's light, as its builder set it: a level for every state (`light`), and per a state property's
/// value (`light_when`; the last rule that matches wins). Without `light`, other states give none.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Light {
    pub base: u8,
    pub when: Vec<(String, String, u8)>,
}

impl Light {
    /// The level for a state whose property values `value_of` reads.
    #[must_use]
    pub fn level(&self, value_of: impl Fn(&str) -> Option<&'static str>) -> u8 {
        self.when.iter().rev().find(|(p, v, _)| value_of(p) == Some(v.as_str())).map_or(self.base, |r| r.2)
    }

    /// Checks the levels and that each rule names a property and value `block` has.
    pub fn check(&self, block: BlockRef) -> Result<(), String> {
        if self.base > 15 {
            return Err(format!("light({}) must be 0 to 15", self.base));
        }
        for (p, v, level) in &self.when {
            if *level > 15 {
                return Err(format!("light_when(\"{p}\", \"{v}\", {level}): the level must be 0 to 15"));
            }
            let Some(property) = block.properties.iter().find(|q| q.get_name() == p) else {
                let names: Vec<_> = block.properties.iter().map(|q| q.get_name()).collect();
                return Err(format!("light_when: it has no property \"{p}\" (it has: {})", names.join(", ")));
            };
            let values: Vec<_> = (0..property.value_count()).map(|i| property.value_name_from_index(i)).collect();
            if !values.contains(&v.as_str()) {
                return Err(format!("light_when: property \"{p}\" has no value \"{v}\" (it has: {})", values.join(", ")));
            }
        }
        Ok(())
    }

    /// The light of each of a registered block's states, from `first` on: its copy's dampening and
    /// occlusion, with the emission these rules give.
    #[must_use]
    pub fn table(&self, blocks: &BlockRegistry, first: BlockStateId, count: u16) -> Vec<BlockLightProperties> {
        (0..count)
            .map(|offset| {
                let state = BlockStateId(first.0 + offset);
                let mut props = blocks.get_light_properties(state);
                props.light_emission = self.level(|name| blocks.get_property_str(state, name));
                props
            })
            .collect()
    }
}

/// The bundle format a server sends (design, client.md "Bundle formats"): the floor of its Minecraft
/// version, raised to the newest feature its content uses: 3 for item settings and light (8a), 4 for
/// creative tabs (8b), 5 for mod screens (8c), 6 for HUD elements and keys (8d), 7 for client code (8f), 8 for
/// blocks with `on_used`, which the client lets take the click, 9 for blocks pistons can't move (9f-1), 10 for slot groups
/// and blocks whose item holds what's in them (9f-4), 11 for blocks that show items (9f-6), 12 for sounds and blocks' own (9g-1), 13 for particles (9g-2).
#[must_use]
pub fn bundle_format(uses_settings: bool, uses_tabs: bool, uses_menus: bool, uses_hud_or_keys: bool, uses_code: bool, uses_used: bool, uses_immovable: bool, uses_groups_or_holding: bool, uses_shown: bool, uses_sounds: bool, uses_particles: bool, uses_attributes: bool) -> u32 {
    const FLOOR: u32 = 2; // 26.3's: the format Weld Client 0.1.x's line started at
    let mut format = FLOOR;
    if uses_settings {
        format = format.max(3);
    }
    if uses_tabs {
        format = format.max(4);
    }
    if uses_menus {
        format = format.max(5);
    }
    if uses_hud_or_keys {
        format = format.max(6);
    }
    if uses_code {
        format = format.max(7);
    }
    if uses_used {
        format = format.max(8);
    }
    if uses_immovable {
        format = format.max(9);
    }
    if uses_groups_or_holding {
        format = format.max(10);
    }
    if uses_shown {
        format = format.max(11);
    }
    if uses_sounds {
        format = format.max(12);
    }
    if uses_particles {
        format = format.max(13);
    }
    if uses_attributes {
        format = format.max(14);
    }
    format
}

