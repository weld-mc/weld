//! Attributes a mod adds or changes (design, step9g.md): `reg.attribute("gem_luck").range(0.0, 10.0).on_players()`, and
//! `reg.change_attribute("minecraft:max_health").range(1.0, 4096.0)`.
//!
//! - **Who has one**: SteelMC makes an entity's attributes from its type's list; a `head` hook there (`for_entity`) adds
//!   the mods'. They're never sent as values: the client only needs them for items' tooltips (bundle format 14).
//! - **A vanilla one's range** is changed by putting a changed copy in its place in the registry: SteelMC limits values
//!   by the registry's entry. Weld Client changes its own the same way, as the game works values out again.
//! - **Changes a mod makes** to an entity (`EntityView::change`) are vanilla's modifiers, named `weld:<mod>/<name>`. A mob
//!   saves them itself. SteelMC doesn't save a player's, so Weld keeps those with the player's data (`restore`).
//! - A loaded entity's changes of mods that aren't installed go (bug G15).

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use steel_registry::attribute::{Attribute, AttributeModifierOperation, AttributeRef};
use steel_registry::data_components::components::{ItemAttributeModifierDisplay, ItemAttributeModifierEntry};
use steel_registry::entity_type::EntityTypeRef;
use steel_registry::equipment::EquipmentSlotGroup;
use steel_registry::weld_names::Of;
use steel_registry::{REGISTRY, RegistryExt as _};
use steel_utils::Identifier;

use crate::entity::LivingEntity as _;
use crate::entity::attribute::{AttributeInstance, AttributeMap, AttributeModifier};
use crate::player::Player;

use super::saved::Slot;
use super::sounds::did_you_mean;
use super::{Registered, Registrar};

#[path = "attribute.rs"]
mod words;
pub use words::{AttributeSpec, Change, ModAttribute, WornIn};

/// The namespace of every change a mod makes, so a load can tell them from a datapack's.
const MARK: &str = "weld";
/// Where a player's lasting changes are kept, in Weld's data per player.
const KEPT: &str = "weld:attribute_changes";
/// The largest number an attribute without a range takes.
const LIMIT: f64 = 1e9;

/// A mod's attribute, as the bundle has it.
#[derive(Debug, Clone, PartialEq)]
pub struct AttributeKind {
    pub id: Identifier,
    pub name: String,
    pub default: f64,
    pub range: (f64, f64),
}

/// What mods registered about attributes.
#[derive(Debug, Default)]
pub struct Attributes {
    pub made: Vec<AttributeKind>,
    /// Vanilla's with another range.
    pub ranges: BTreeMap<String, (f64, f64)>,
    /// Per entity type: what it has besides SteelMC's list (or instead of its value there), and which mod says so.
    given: BTreeMap<String, Vec<(Identifier, f64, &'static str)>>,
}

impl Attributes {
    /// What one kind of entity starts with (a mob's own `.attribute(..)`, `mobs`).
    pub(crate) fn start_with(&mut self, kind: &Identifier, attribute: Identifier, value: f64, owner: &'static str) {
        self.given.entry(kind.to_string()).or_default().push((attribute, value, owner));
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.made.is_empty() && self.ranges.is_empty()
    }
}

impl Change {
    pub(crate) const fn operation(self) -> AttributeModifierOperation {
        match self {
            Self::Add => AttributeModifierOperation::AddValue,
            Self::MultiplyBase => AttributeModifierOperation::AddMultipliedBase,
            Self::MultiplyTotal => AttributeModifierOperation::AddMultipliedTotal,
        }
    }
}

impl WornIn {
    pub(crate) const fn group(self) -> EquipmentSlotGroup {
        match self {
            Self::Any => EquipmentSlotGroup::Any,
            Self::MainHand => EquipmentSlotGroup::MainHand,
            Self::OffHand => EquipmentSlotGroup::OffHand,
            Self::Hand => EquipmentSlotGroup::Hand,
            Self::Feet => EquipmentSlotGroup::Feet,
            Self::Legs => EquipmentSlotGroup::Legs,
            Self::Chest => EquipmentSlotGroup::Chest,
            Self::Head => EquipmentSlotGroup::Head,
            Self::Armor => EquipmentSlotGroup::Armor,
            Self::Body => EquipmentSlotGroup::Body,
            Self::Saddle => EquipmentSlotGroup::Saddle,
        }
    }
}

// ---- Registering ----

/// An attribute being added (`Registrar::attribute`).
#[must_use = "finish the attribute with .register()"]
pub struct AttributeBuilder<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    id: String,
    spec: AttributeSpec,
}

/// The range as an error, or `None` when it's right for `default`.
fn wrong_range((min, max): (f64, f64), default: f64) -> Option<String> {
    if !(min.is_finite() && max.is_finite() && min <= max) {
        return Some(format!("its range {min} to {max} isn't one"));
    }
    (!(min..=max).contains(&default)).then(|| format!("its default {default} isn't in its range {min} to {max}"))
}

/// The living entity types a mod named, each with the value it starts with there.
fn give(reg: &mut Registrar<'_>, id: &Identifier, spec: &AttributeSpec) {
    let types = &reg.registry.entity_types;
    // Only a living entity has attributes at all.
    let living = |t: EntityTypeRef| !t.default_attributes.is_empty();
    let mut to: BTreeMap<String, f64> = BTreeMap::new();
    if spec.on_all {
        to.extend(types.iter().filter(|(_, t)| living(t)).map(|(_, t)| (t.key.to_string(), spec.default)));
    }
    if spec.on_players {
        to.insert("minecraft:player".to_owned(), spec.default);
    }
    let mut errors = Vec::new();
    for (name, value) in &spec.on {
        match name.parse::<Identifier>().ok().and_then(|k| types.by_key(&k)) {
            None => errors.push(format!("attribute \"{id}\": \"{name}\" is not a kind of entity{}", did_you_mean(name, types.iter().map(|(_, t)| &t.key)))),
            Some(t) if !living(t) => errors.push(format!("attribute \"{id}\": \"{name}\" isn't a living entity, so it has no attributes")),
            Some(_) if !value.is_finite() => errors.push(format!("attribute \"{id}\": its value on \"{name}\" isn't a number")),
            Some(t) => {
                to.insert(t.key.to_string(), *value);
            }
        }
    }
    for (kind, value) in to {
        let has = reg.out.attributes.given.entry(kind.clone()).or_default();
        match has.iter().find(|(a, ..)| a == id) {
            Some((_, v, other)) if v.to_bits() != value.to_bits() => {
                errors.push(format!("attribute \"{id}\" starts at {value} on \"{kind}\", but mod `{other}` says {v}"));
            }
            Some(_) => {}
            None => has.push((id.clone(), value, reg.owner)),
        }
    }
    for e in errors {
        reg.error(e);
    }
}

impl<'r, 'a> AttributeBuilder<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, id: name.to_owned(), spec: AttributeSpec::default() }
    }

    words::attribute_words!();

    /// All of it at once (packages send it so).
    pub(crate) fn spec(mut self, spec: AttributeSpec) -> Self {
        self.spec = spec;
        self
    }

    /// Adds the attribute, `<mod id>:<name>`.
    pub fn register(self) -> ModAttribute {
        let Self { reg, id: name, spec } = self;
        let Some(id) = reg.own_key(&name) else { return ModAttribute("") };
        let handle = ModAttribute(Box::leak(id.to_string().into_boxed_str()));
        let range = spec.range.unwrap_or((-LIMIT, LIMIT));
        if let Some(why) = wrong_range(range, spec.default) {
            reg.error(format_args!("attribute \"{id}\": {why}"));
            return handle;
        }
        if reg.registry.attributes.by_key(&id).is_some() {
            reg.error(format_args!("attribute \"{id}\" is registered twice"));
            return handle;
        }
        if !(spec.on_all || spec.on_players) && spec.on.is_empty() {
            reg.error(format_args!("attribute \"{id}\": nothing has it; say who with .on_players(), .on(entity, value) or .on_all()"));
            return handle;
        }
        reg.registry.attributes.register(Box::leak(Box::new(Attribute {
            key: id.clone(),
            translation_key: Box::leak(text_key(&id).into_boxed_str()),
            default_value: spec.default,
            min_value: range.0,
            max_value: range.1,
            syncable: false,
        })));
        give(reg, &id, &spec);
        reg.out.entries.push((Of::Attribute, id.clone()));
        let name = spec.name.unwrap_or_else(|| super::title_case(&name));
        reg.out.attributes.made.push(AttributeKind { id, name, default: spec.default, range });
        handle
    }
}

pub(crate) fn text_key(id: &Identifier) -> String {
    format!("attribute.name.{}.{}", id.namespace, id.path.replace('/', "."))
}

/// A change to one of vanilla's attributes (`Registrar::change_attribute`).
#[must_use = "finish the change with .register()"]
pub struct AttributeChange<'r, 'a> {
    reg: &'r mut Registrar<'a>,
    id: String,
    spec: AttributeSpec,
}

impl<'r, 'a> AttributeChange<'r, 'a> {
    pub(crate) fn new(reg: &'r mut Registrar<'a>, name: &str) -> Self {
        Self { reg, id: name.to_owned(), spec: AttributeSpec::default() }
    }

    /// The least and the most it can be: `("minecraft:max_health")` stops at 1024 in vanilla. With several mods, the
    /// widest of what they ask for.
    pub const fn range(mut self, min: f64, max: f64) -> Self {
        self.spec.range = Some((min, max));
        self
    }
    /// What this kind of living entity starts with, also one that doesn't have the attribute in vanilla.
    pub fn on(mut self, entity: &str, value: f64) -> Self {
        self.spec.on.push((entity.to_owned(), value));
        self
    }

    /// All of it at once (packages send it so).
    pub(crate) fn spec(mut self, spec: AttributeSpec) -> Self {
        self.spec = spec;
        self
    }

    /// Makes the change.
    pub fn register(self) {
        let Self { reg, id: name, spec } = self;
        let attributes = &reg.registry.attributes;
        let found = name.parse::<Identifier>().ok().filter(|k| k.namespace == Identifier::VANILLA_NAMESPACE);
        let Some((at, now)) = found.and_then(|k| Some((attributes.id_from_key(&k)?, attributes.by_key(&k)?))) else {
            let hint = did_you_mean(&name, attributes.iter().map(|(_, a)| &a.key));
            reg.error(format_args!("change_attribute: \"{name}\" is not one of vanilla's attributes{hint}"));
            return;
        };
        if let Some(asked) = spec.range {
            if let Some(why) = wrong_range(asked, now.default_value) {
                reg.error(format_args!("attribute \"{name}\": {why}"));
                return;
            }
            let range = match reg.out.attributes.ranges.get(&name) {
                None => asked,
                Some(&(min, max)) => {
                    log::info!("[Weld API] several mods change the range of {name}: the widest of them is used");
                    (min.min(asked.0), max.max(asked.1))
                }
            };
            let changed = Attribute {
                key: now.key.clone(),
                translation_key: now.translation_key,
                default_value: now.default_value,
                min_value: range.0,
                max_value: range.1,
                syncable: now.syncable,
            };
            let done = reg.registry.attributes.replace(Box::leak(Box::new(changed)), at);
            debug_assert!(done, "its own number");
            reg.out.attributes.ranges.insert(name, range);
        }
        give(reg, &now.key, &spec);
    }
}

/// `ItemBuilder::modifier`'s entry, looked up while the item registers.
pub(crate) fn item_modifier(
    reg: &Registrar<'_>,
    item: &Identifier,
    n: usize,
    (attribute, how, amount, slot): &(String, Change, f64, WornIn),
) -> Result<ItemAttributeModifierEntry, String> {
    let attributes = &reg.registry.attributes;
    let found = attribute.parse::<Identifier>().ok().and_then(|k| attributes.by_key(&k)).ok_or_else(|| {
        let hint = did_you_mean(attribute, attributes.iter().map(|(_, a)| &a.key));
        format!("modifier: \"{attribute}\" is not an attribute yet{hint} (another mod's is there when that mod loads first: `after` in mod.toml)")
    })?;
    if !amount.is_finite() {
        return Err(format!("modifier: its amount for \"{attribute}\" isn't a number"));
    }
    Ok(ItemAttributeModifierEntry {
        attribute: found,
        id: Identifier::new(item.namespace.to_string(), format!("{}.{n}", item.path)),
        amount: *amount,
        operation: how.operation(),
        slot: slot.group(),
        display: ItemAttributeModifierDisplay::Default,
    })
}

// ---- Who has them ----

/// Per entity type, by number: the attributes to add, with what they start at.
fn table() -> Option<&'static BTreeMap<String, Vec<(usize, AttributeRef, f64)>>> {
    static TABLE: OnceLock<BTreeMap<String, Vec<(usize, AttributeRef, f64)>>> = OnceLock::new();
    let registered = super::registered().filter(|r| !r.attributes.given.is_empty())?;
    Some(TABLE.get_or_init(|| {
        let find = |(key, value, _): &(Identifier, f64, &str)| Some((REGISTRY.attributes.id_from_key(key)?, REGISTRY.attributes.by_key(key)?, *value));
        registered.attributes.given.iter().map(|(kind, list)| (kind.clone(), list.iter().filter_map(find).collect())).collect()
    }))
}

thread_local! {
    /// Whether `for_entity` is asking SteelMC for the plain list.
    static PLAIN: Cell<bool> = const { Cell::new(false) };
}

/// Hook (`head` on `AttributeMap::new_for_entity`): the type's own attributes, and the mods'.
pub fn for_entity(entity_type: &mut EntityTypeRef) -> Option<AttributeMap> {
    let table = table()?;
    if PLAIN.get() {
        return None;
    }
    let extra = table.get(&entity_type.key.to_string())?;
    PLAIN.set(true);
    let mut map = AttributeMap::new_for_entity(entity_type);
    PLAIN.set(false);
    for &(id, attribute, value) in extra {
        map.instances[id] = Some(AttributeInstance::new(attribute, value));
    }
    Some(map)
}

// ---- Changes a mod makes ----

/// The second part of an effect's changes' names: `weld:<mod>/effect/<effect>`.
const OF_EFFECT: &str = "effect";

/// The name of an effect's change number `n`.
pub(crate) fn effect_change_id(effect: &Identifier, n: usize) -> Identifier {
    let more = if n == 0 { String::new() } else { format!(".{n}") };
    Identifier::new(MARK, format!("{}/{OF_EFFECT}/{}{more}", effect.namespace, effect.path))
}

/// The second part of those of what's worn in extra slots (`worn_code`): never saved.
const OF_WORN: &str = "worn";

/// The name of change number `n` of something worn in a slot.
pub(crate) fn worn_change_id(owner: &str, item: &Identifier, (slot, number): (&str, u32), n: usize) -> Identifier {
    Identifier::new(MARK, format!("{owner}/{OF_WORN}/{}/{}/{}/{number}.{n}", item.namespace, item.path, slot.replace(':', "/")))
}

/// Whether a change is an effect's, or a worn thing's: `kind`.
fn is_of(id: &Identifier, kind: &str) -> bool {
    id.namespace == MARK && id.path.split('/').nth(1) == Some(kind) && id.path.split('/').count() > 2
}

/// Whether a change is an effect's.
fn of_effect(id: &Identifier) -> bool {
    is_of(id, OF_EFFECT)
}

/// Takes the mods' effects' changes off (a load gives those it has again).
pub(crate) fn take_off_effects(map: &mut AttributeMap) {
    take_off(map, of_effect);
}

/// The full name of a mod's change. Names under `effect/` are the effects', under `worn/` the worn things'.
pub(crate) fn change_id(owner: &str, name: &str) -> Option<Identifier> {
    let ok = !name.is_empty() && !name.starts_with("effect/") && !name.starts_with("worn/") && name.chars().all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-' | '.' | '/'));
    ok.then(|| Identifier::new(MARK, format!("{owner}/{name}")))
}

/// Which mod made a change; `None` for one that isn't a mod's.
fn made_by(id: &Identifier) -> Option<&str> {
    if id.namespace != MARK {
        return None;
    }
    id.path.split('/').next()
}

fn installed(owner: &str) -> bool {
    super::registered().is_some_and(|r| r.mods.iter().any(|m| *m == owner))
}

/// Takes off the changes `gone` picks.
fn take_off(map: &mut AttributeMap, gone: impl Fn(&Identifier) -> bool) {
    let found: Vec<(AttributeRef, Identifier)> =
        map.instances.iter().flatten().flat_map(|i| i.permanent_modifiers().filter(|m| gone(&m.id)).map(|m| (i.attribute(), m.id.clone()))).collect();
    for (attribute, id) in found {
        map.remove_modifier(attribute, &id);
    }
}

/// Hook (`tail` on `AttributeMap::load_vanilla_nbt`): what mods that aren't installed any more left on a saved entity goes.
pub fn attributes_loaded(map: &mut AttributeMap, _result: &mut ()) {
    take_off(map, |id| made_by(id).is_some_and(|owner| !installed(owner)));
}

/// A player's lasting change, as it's kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct KeptChange {
    attribute: String,
    id: String,
    how: String,
    amount: f64,
}

fn slot(player: &Player) -> Slot {
    Slot::Player(player.get_world().domain().to_owned(), player.gameprofile.id())
}

fn kept(player: &Player) -> Vec<KeptChange> {
    super::saved::stored(&slot(player), KEPT).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Takes the changes `mods` made out of a player's saved data (the removal that deletes a mod's data too); how many.
pub(crate) fn forget_changes(entries: &mut super::saved::Entries, mods: &std::collections::BTreeSet<String>) -> usize {
    let Some(mut list) = entries.get(KEPT).and_then(|b| serde_json::from_slice::<Vec<KeptChange>>(b).ok()) else { return 0 };
    let before = list.len();
    list.retain(|k| !k.id.parse::<Identifier>().ok().and_then(|id| made_by(&id).map(|m| mods.contains(m))).unwrap_or(false));
    if list.len() == before {
        return 0;
    }
    if list.is_empty() {
        entries.remove(KEPT);
    } else if let Ok(bytes) = serde_json::to_vec(&list) {
        entries.insert(KEPT.to_owned(), bytes);
    }
    before - list.len()
}

/// Notes a player's lasting change (`None`: it's gone).
fn keep(player: &Player, attribute: AttributeRef, id: &Identifier, to: Option<(Change, f64)>) {
    let mut list = kept(player);
    let (attribute, id) = (attribute.key.to_string(), id.to_string());
    let before = list.clone();
    list.retain(|k| !(k.attribute == attribute && k.id == id));
    if let Some((how, amount)) = to {
        list.push(KeptChange { attribute, id, how: how.operation().name().to_owned(), amount });
    }
    if list != before {
        let bytes = if list.is_empty() { None } else { serde_json::to_vec(&list).ok() };
        super::saved::apply(None, slot(player), KEPT, bytes);
    }
}

/// Puts a player's lasting changes back, those of installed mods, instead of any they had.
fn restore(player: &Player) {
    let list = kept(player);
    let mut map = player.attributes().lock();
    take_off(&mut map, |id| made_by(id).is_some() && !of_effect(id) && !is_of(id, OF_WORN));
    for k in list {
        let Ok(id) = k.id.parse::<Identifier>() else { continue };
        let attribute = k.attribute.parse::<Identifier>().ok().and_then(|a| REGISTRY.attributes.by_key(&a));
        let (Some(attribute), Some(operation)) = (attribute, AttributeModifierOperation::by_name(&k.how)) else { continue };
        if made_by(&id).is_some_and(installed) {
            map.set_modifier(attribute, AttributeModifier { id, amount: k.amount, operation }, true);
        }
    }
}

/// Hook (`tail` on `Player::restore_effect_state`, which runs before a loaded player's health is set): their changes
/// come back first, or extra hearts would be cut off at each login (bug G17).
pub fn effects_restored(player: &Player, _result: &mut ()) {
    restore(player);
    super::worn_code::put_on_quietly(player);
}

/// Hook (`before` `restore_all_respawn_state_from` in `Player::restore_respawn_state_from`): back from the End, their changes come before the health
/// they had, or what's over the plain maximum would be cut off or given for nothing (bug K4).
pub fn end_returning<R>(player: &Player) -> Option<R> {
    restore(player);
    super::worn_code::put_on_quietly(player);
    None
}

/// Hook (`tail` on `Player::restore_respawn_state_from`): the changes last through death; the health is full again. (Back from the End,
/// `end_returning` has done it.)
pub fn respawn_restored(player: &Player, _result: &mut ()) {
    if super::worn_code::is_settled(player) {
        return;
    }
    let full = player.get_health() >= player.get_max_health();
    restore(player);
    super::worn_code::put_on_quietly(player);
    if full {
        player.set_health(player.get_max_health());
    }
}

/// Makes or ends a change on an entity (`entities::apply`).
pub(crate) fn change(entity: &dyn crate::entity::LivingEntity, owner: &str, attribute: AttributeRef, name: &str, to: Option<(Change, f64)>, lasting: bool) {
    let Some(id) = change_id(owner, name) else {
        log::error!("[Weld API] mod `{owner}`: the change \"{name}\" has a wrong name (use a-z, 0-9, _ - . /, and not `effect/` or `worn/` first), so nothing is changed");
        return;
    };
    {
        let mut map = entity.attributes().lock();
        if !map.has_attribute(attribute) {
            let kind = entity.entity_type().key.to_string();
            super::saved::warn_once(&format!("{owner}/{}/{kind}", attribute.key), || {
                format!("[Weld API] mod `{owner}` changes {} on {kind}, which doesn't have it, so nothing happens", attribute.key)
            });
            return;
        }
        match to {
            Some((how, amount)) => map.set_modifier(attribute, AttributeModifier { id: id.clone(), amount, operation: how.operation() }, lasting),
            None => {
                map.remove_modifier(attribute, &id);
            }
        }
    }
    if let Some(player) = entity.as_player() {
        keep(player, attribute, &id, to.filter(|_| lasting));
    }
    // As vanilla does when the maximum went down.
    if entity.get_health() > entity.get_max_health() {
        entity.set_health(entity.get_max_health());
    }
}

/// The names of the mods' attributes, in the bundle's language files; a mod's own text wins.
pub(crate) fn add_files(registered: &Registered, files: &mut BTreeMap<String, Vec<u8>>) {
    let mut mods: Vec<&str> = registered.attributes.made.iter().map(|a| &*a.id.namespace).collect();
    mods.dedup();
    for owner in mods {
        let texts = registered.attributes.made.iter().filter(|a| a.id.namespace == owner).map(|a| (text_key(&a.id), a.name.clone()));
        super::sounds::add_texts(files, owner, texts);
    }
}

/// The bundle's part (format 14): the mods' attributes, and vanilla's with another range.
pub(crate) fn json(registered: &Registered, vanilla: usize) -> String {
    use serde_json::json;
    let a = &registered.attributes;
    let mut out = String::new();
    if !a.made.is_empty() {
        let made: Vec<_> = a.made.iter().map(|k| json!({ "id": k.id.to_string(), "default": k.default, "min": k.range.0, "max": k.range.1 })).collect();
        out += &format!("  \"vanilla_attributes\": {vanilla},\n  \"attributes\": {},\n", json!(made));
    }
    if !a.ranges.is_empty() {
        let ranges: Vec<_> = a.ranges.iter().map(|(id, (min, max))| json!({ "id": id, "min": min, "max": max })).collect();
        out += &format!("  \"attribute_ranges\": {},\n", json!(ranges));
    }
    out
}

/// For the tests: an attribute every living entity has, with another start on pigs, and a pig's own armor.
#[cfg(test)]
pub(crate) fn register_test_attributes(reg: &mut Registrar<'_>) {
    reg.owner = "weld_test";
    let weight = reg.attribute("weight").default(2.0).range(0.0, 100.0).on_all().on("minecraft:pig", 7.0).register();
    reg.migrate_rename("old_weight", weight);
    let thud = reg.sound("thud").register();
    reg.migrate_rename("old_thud", thud);
    reg.change_attribute("minecraft:max_health").on("minecraft:polar_bear", 14.0).register();
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use steel_registry::{Registry, vanilla_attributes, vanilla_entities};

    use super::*;
    use crate::entity::attribute::AttributeModifierOperation as Op;
    use crate::mods::weld_api::bundle::{Patches, content_json};
    use crate::player::player_data::PersistentPlayerData;
    use crate::test_support::{TestPlayerBuilder, fresh_test_world};

    #[test]
    fn attributes_reach_the_bundle_and_mistakes_are_reported() {
        let mut registry = Registry::new_vanilla();
        let vanilla = registry.attributes.len();
        let mut reg = Registrar::new(&mut registry);
        reg.owner = "gems";
        let luck = reg.attribute("gem_luck").range(0.0, 10.0).on_players().register();
        let _ = reg.attribute("tail/length").default(1.5).name("Tail").on("minecraft:pig", 2.0).register();
        reg.change_attribute("minecraft:max_health").range(1.0, 2000.0).register();
        reg.change_attribute("minecraft:max_health").range(2.0, 1500.0).on("minecraft:pig", 20.0).register();
        let _ = reg.item("charm").copy_of("minecraft:emerald").modifier(luck, Change::Add, 1.0, WornIn::Hand).register();
        assert_eq!((luck.name(), reg.errors.as_slice()), ("gems:gem_luck", [].as_slice() as &[String]));
        let c: serde_json::Value = serde_json::from_str(&content_json(&reg.out, &Patches::new())).unwrap();
        assert_eq!((c["bundle_format"].as_u64(), c["vanilla_attributes"].as_u64()), (Some(14), Some(vanilla as u64)));
        assert_eq!(
            c["attributes"],
            serde_json::json!([
                { "id": "gems:gem_luck", "default": 0.0, "min": 0.0, "max": 10.0 },
                { "id": "gems:tail/length", "default": 1.5, "min": -1e9, "max": 1e9 },
            ])
        );
        assert_eq!(c["attribute_ranges"], serde_json::json!([{ "id": "minecraft:max_health", "min": 1.0, "max": 2000.0 }]), "the widest of both");
        let mut files = BTreeMap::new();
        add_files(&reg.out, &mut files);
        let lang: serde_json::Value = serde_json::from_slice(&files["assets/gems/lang/en_us.json"]).unwrap();
        assert_eq!(lang, serde_json::json!({ "attribute.name.gems.gem_luck": "Gem Luck", "attribute.name.gems.tail.length": "Tail" }));

        let _ = reg.attribute("gem_luck").on_players().register();
        let _ = reg.attribute("nobody").register();
        let _ = reg.attribute("low").range(1.0, 2.0).on_players().register();
        let _ = reg.attribute("on_arrow").on("minecraft:arrow", 1.0).on("minecraft:zombi", 1.0).register();
        reg.change_attribute("minecraft:max_healt").range(1.0, 2.0).register();
        reg.change_attribute("minecraft:max_health").range(30.0, 40.0).register();
        reg.owner = "other";
        reg.change_attribute("minecraft:max_health").on("minecraft:pig", 30.0).register();
        let _ = reg.item("bad").copy_of("minecraft:emerald").modifier("minecraft:lukc", Change::Add, 1.0, WornIn::Hand).register();
        let errors = reg.errors.join("\n");
        for expected in [
            "\"gems:gem_luck\" is registered twice",
            "\"gems:nobody\": nothing has it",
            "\"gems:low\": its default 0 isn't in its range",
            "\"minecraft:arrow\" isn't a living entity",
            "did you mean \"minecraft:zombie\"?",
            "did you mean \"minecraft:max_health\"?",
            "its default 20 isn't in its range 30 to 40",
            "starts at 30 on \"minecraft:pig\", but mod `gems` says 20",
            "did you mean \"minecraft:luck\"?",
        ] {
            assert!(errors.contains(expected), "missing {expected} in:\n{errors}");
        }
    }

    fn attribute(name: &str) -> AttributeRef {
        REGISTRY.attributes.by_key(&name.parse().unwrap()).unwrap()
    }

    /// Bug G6: every entity made has them, as each goes through `new_for_entity`.
    #[test]
    fn entities_have_what_mods_gave_them() {
        crate::bootstrap::init_globals();
        let weight = attribute("weld_test:weight");
        let of = |t: EntityTypeRef| AttributeMap::new_for_entity(t);
        assert_eq!(of(&vanilla_entities::PIG).get_value(weight), Some(7.0));
        assert_eq!(of(&vanilla_entities::PLAYER).get_value(weight), Some(2.0));
        assert_eq!(of(&vanilla_entities::POLAR_BEAR).required_value(vanilla_attributes::MAX_HEALTH), 14.0);
        assert_eq!(of(&vanilla_entities::PIG).required_value(vanilla_attributes::MAX_HEALTH), 10.0, "vanilla's");
        let luck = attribute("example_gems:gem_luck");
        assert_eq!((of(&vanilla_entities::PLAYER).get_value(luck), of(&vanilla_entities::PIG).get_value(luck)), (Some(0.0), None));
        assert_eq!(attribute("minecraft:max_health").max_value, 4096.0, "Example Gems' range");
        assert!(super::super::registered().unwrap().vanilla_attributes < REGISTRY.attributes.len());
    }

    /// Bug G15: a change of a mod that's gone goes when the entity loads; an installed mod's, and a datapack's, stay.
    #[test]
    fn changes_of_missing_mods_go() {
        crate::bootstrap::init_globals();
        let health = vanilla_attributes::MAX_HEALTH;
        let mut map = AttributeMap::new_for_entity(&vanilla_entities::PIG);
        let ids = ["weld:gone/hearts", "weld:example_gems/hearts", "somepack:hearts"].map(|id| id.parse::<Identifier>().unwrap());
        for id in &ids {
            map.set_modifier(health, AttributeModifier { id: id.clone(), amount: 1.0, operation: Op::AddValue }, true);
        }
        attributes_loaded(&mut map, &mut ());
        assert_eq!(ids.map(|id| map.has_modifier(health, &id)), [false, true, true]);
    }

    /// Bug G17: a player's extra hearts are there before their saved health is set, and last through death.
    #[test]
    fn a_players_changes_last() {
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("attributes_player");
        let player = |id| TestPlayerBuilder::new(Arc::clone(&fixture.world), "Hearty", id).uuid(uuid::Uuid::from_u128(4301)).build();
        let before = player(4301);
        let health = vanilla_attributes::MAX_HEALTH;
        change(before.as_ref(), "example_gems", health, "hearts", Some((Change::Add, 20.0)), true);
        change(before.as_ref(), "example_gems", health, "short", Some((Change::Add, 2.0)), false);
        assert_eq!(before.get_max_health(), 42.0);
        before.set_health(30.0);
        let saved = PersistentPlayerData::from_player(&before);

        let after = player(4301);
        assert_eq!(after.get_max_health(), 20.0, "a new player object");
        saved.apply_to_player_without_location(&after);
        saved.apply_to_player_without_location(&after); // admission does it twice
        assert_eq!((after.get_max_health(), after.get_health()), (40.0, 30.0));

        // Back from the End as they were; after death with full health.
        let back = after.new_respawn_replacement(Arc::clone(&fixture.world), true, true, true);
        assert_eq!((back.get_max_health(), back.get_health()), (40.0, 30.0));
        let dead = after.new_respawn_replacement(Arc::clone(&fixture.world), false, false, true);
        assert_eq!((dead.get_max_health(), dead.get_health()), (40.0, 40.0));

        // Taken off: gone for good, and the health with it.
        change(dead.as_ref(), "example_gems", health, "hearts", None, true);
        assert_eq!((dead.get_max_health(), dead.get_health()), (20.0, 20.0));
        assert_eq!(kept(&dead), []);
        // Another mod's name is another change, and a wrong one is none.
        change(dead.as_ref(), "example_gems", health, "Not good", Some((Change::Add, 2.0)), true);
        change(dead.as_ref(), "example_gems", vanilla_attributes::FLYING_SPEED, "x", Some((Change::Add, 2.0)), true);
        assert_eq!((dead.get_max_health(), kept(&dead)), (20.0, Vec::new()));
    }

    #[test]
    fn the_charm_changes_its_holder() {
        use steel_registry::equipment::EquipmentSlot;
        use steel_registry::item_stack::ItemStack;

        use crate::inventory::equipment::EntityEquipment as _;
        crate::bootstrap::init_globals();
        let fixture = fresh_test_world("attributes_charm");
        let player = TestPlayerBuilder::new(Arc::clone(&fixture.world), "Lucky", 4302).build();
        let charm = REGISTRY.items.by_key(&"example_gems:ruby_charm".parse().unwrap()).unwrap();
        let luck = attribute("example_gems:gem_luck");
        for (slot, expected) in [(EquipmentSlot::MainHand, (0.0, 20.0)), (EquipmentSlot::OffHand, (2.0, 24.0))] {
            player.inventory.lock().set(slot, ItemStack::new(charm));
            crate::entity::LivingEntity::detect_equipment_updates(player.as_ref());
            let now = player.attributes().lock().required_value(luck);
            assert_eq!((now, player.get_max_health()), expected, "{slot:?}");
        }
    }
}
