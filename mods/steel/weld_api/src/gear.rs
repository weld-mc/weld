//! Tools, armour and food of a mod's own (step9l.md §8), on `ItemBuilder`:
//!
//! ```ignore
//! reg.item("ruby_pickaxe").gear(Gear::Pickaxe, Tier::Diamond).made_of("example_gems:ruby").tool_speed(9.0).register();
//! reg.item("ruby_pie").copy_of("minecraft:pumpkin_pie").always_edible().effect("minecraft:regeneration", 100, 1, 1.0).register();
//! ```
//! They're vanilla's items with some components changed, which Weld Client gets as every item's (`settings`): SteelMC and the game go by an
//! item's components, not by which item it is. What goes by tags (enchanting, trims) gets the tags; recipe and looks are made as a set's.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde_json::{Value, json};
use steel_registry::consume_effect::vanilla_consume_effect_types::APPLY_EFFECTS;
use steel_registry::consume_effect::{ApplyStatusEffectsConsumeEffect, ConsumeEffectData};
use steel_registry::data_components::DataComponentMap;
use steel_registry::data_components::components::{
    Consumable, Enchantable, FoodProperties, ItemAttributeModifierDisplay, ItemAttributeModifierEntry, ItemAttributeModifiers, ItemUseAnimation, Repairable, ToolRule,
    UseRemainder,
};
use steel_registry::data_components::vanilla_components::{
    ATTRIBUTE_MODIFIERS, CONSUMABLE, ENCHANTABLE, EQUIPPABLE, FOOD, MAX_DAMAGE, REPAIRABLE, TOOL, USE_REMAINDER,
};
use steel_registry::item_stack_template::ItemStackTemplate;
use steel_registry::items::{Item, ItemRef};
use steel_registry::mob_effect::instance::MobEffectInstance;
use steel_registry::{RegistryExt as _, RegistryHolderSet};
use steel_utils::Identifier;

/// The same file as packages'.
#[path = "gear_model.rs"]
pub(crate) mod words;
pub use words::{Gear, GearSet, GearSpec};
use super::attributes::{Change, WornIn};
use super::data::DataFile;
use super::loot::{Tier, Tool};
use super::sounds::did_you_mean;
use super::{Kind, Registered, Registrar};

impl Gear {
    /// Vanilla's item of it in that tier.
    pub(crate) fn vanilla(self, tier: Tier) -> String {
        let of = match (tier, self.is_armor()) {
            (Tier::Wood, false) => "wooden",
            (Tier::Wood, true) => "leather",
            (Tier::Stone, false) => "stone",
            (Tier::Stone, true) => "chainmail",
            (Tier::Iron, _) => "iron",
            (Tier::Diamond, _) => "diamond",
            (Tier::Netherite, _) => "netherite",
        };
        format!("minecraft:{of}_{}", self.name())
    }

    /// The tags that say what it is; vanilla's others (what enchants it, what's trimmed) hold these.
    const fn tags(self) -> &'static [&'static str] {
        match self {
            Self::Pickaxe => &["minecraft:pickaxes", "minecraft:cluster_max_harvestables"],
            Self::Axe => &["minecraft:axes"],
            Self::Shovel => &["minecraft:shovels"],
            Self::Hoe => &["minecraft:hoes"],
            Self::Sword => &["minecraft:swords"],
            Self::Helmet => &["minecraft:head_armor"],
            Self::Chestplate => &["minecraft:chest_armor"],
            Self::Leggings => &["minecraft:leg_armor"],
            Self::Boots => &["minecraft:foot_armor"],
        }
    }

    /// Vanilla's recipe.
    const fn pattern(self) -> &'static [&'static str] {
        match self {
            Self::Pickaxe => &["###", " / ", " / "],
            Self::Axe => &["##", "#/", " /"],
            Self::Shovel => &["#", "/", "/"],
            Self::Hoe => &["##", " /", " /"],
            Self::Sword => &["#", "#", "/"],
            Self::Helmet => &["###", "# #"],
            Self::Chestplate => &["# #", "###", "###"],
            Self::Leggings => &["###", "# #", "# #"],
            Self::Boots => &["# #", "# #"],
        }
    }

    const fn worn_in(self) -> WornIn {
        match self {
            Self::Helmet => WornIn::Head,
            Self::Chestplate => WornIn::Chest,
            Self::Leggings => WornIn::Legs,
            Self::Boots => WornIn::Feet,
            _ => WornIn::MainHand,
        }
    }
}

/// An item with a recipe and looks to make.
#[derive(Debug, Clone)]
pub struct Made {
    owner: &'static str,
    name: String,
    gear: Option<Gear>,
    made_of: Option<String>,
    worn_texture: Option<Identifier>,
}

/// Sets what the spec says on an item that has its `copy_of`'s components and settings, and adds which components changed.
pub(crate) fn apply(reg: &mut Registrar<'_>, key: &Identifier, spec: &GearSpec, item: &mut Item, changed: &mut Vec<Identifier>) -> Result<(), String> {
    if *spec == GearSpec::default() {
        return Ok(());
    }
    let c = &mut item.components;
    let gear = spec.like.map(|(gear, _)| gear);
    tool(spec, c, changed)?;
    if let Some((damage, speed)) = spec.attack {
        for (what, n) in [("damage", damage), ("speed", speed)] {
            if !(n.is_finite() && n >= 0.0) {
                return Err(format!("attack: its {what} must be a number from 0"));
            }
        }
        // A player's own: 1 damage, 4 hits a second.
        modifier(reg, c, "attack_damage", "base_attack_damage", damage - 1.0, WornIn::MainHand)?;
        modifier(reg, c, "attack_speed", "base_attack_speed", speed - 4.0, WornIn::MainHand)?;
        changed.push(ATTRIBUTE_MODIFIERS.key().clone());
    }
    let worn = [("protection", "armor", spec.protection), ("toughness", "armor_toughness", spec.toughness), ("knockback_resistance", "knockback_resistance", spec.steady)];
    for (word, attribute, amount) in worn {
        let Some(amount) = amount else { continue };
        let Some(gear) = gear.filter(|g| g.is_armor()) else { return Err(format!("{word}: only for armour, `.gear(Gear::Helmet, ..)`")) };
        if !(amount.is_finite() && amount >= 0.0) {
            return Err(format!("{word} must be a number from 0"));
        }
        modifier(reg, c, attribute, &format!("armor.{}", gear.name()), amount, gear.worn_in())?;
        changed.push(ATTRIBUTE_MODIFIERS.key().clone());
    }
    if let Some(value) = spec.enchantable {
        let value = i32::try_from(value).ok().and_then(|n| Enchantable::new(n).ok()).ok_or("enchantable must be at least 1")?;
        c.set(ENCHANTABLE, Some(value));
        changed.push(ENCHANTABLE.key().clone());
    }
    if let Some(material) = spec.repaired_with.as_ref().or(spec.made_of.as_ref()) {
        if !c.has(MAX_DAMAGE) {
            return Err("repaired_with: it doesn't wear out: give it `.durability(..)` or `.gear(..)`".to_owned());
        }
        let items = materials(reg, key, material)?;
        c.set(REPAIRABLE, Some(Repairable::new(items)));
        changed.push(REPAIRABLE.key().clone());
    }
    let worn_texture = worn_texture(spec, key, c, changed)?;
    food(reg, spec, c, changed)?;
    if spec.made_of.is_some() && gear.is_none() {
        return Err("made_of: which recipe? It goes with `.gear(..)`; for another item, write its recipe file".to_owned());
    }
    changed.sort_unstable();
    changed.dedup();
    reg.out.gear.push(Made { owner: reg.owner, name: key.path.to_string(), gear, made_of: spec.made_of.clone(), worn_texture });
    Ok(())
}

/// The tags of an item that's registered.
pub(crate) fn tag(reg: &mut Registrar<'_>, spec: &GearSpec, item: super::ModItem) {
    let own = spec.like.map_or(&[][..], |(gear, _)| gear.tags());
    let also = spec.also.iter().flat_map(|t| {
        match t {
            Tool::Pickaxe => Gear::Pickaxe,
            Tool::Axe => Gear::Axe,
            Tool::Shovel => Gear::Shovel,
            Tool::Hoe => Gear::Hoe,
        }
        .tags()
    });
    let mut tags: Vec<_> = own.iter().chain(also).collect();
    tags.sort_unstable();
    tags.dedup();
    for tag in tags {
        reg.item_tag(tag, item);
    }
}

fn tool(spec: &GearSpec, c: &mut DataComponentMap, changed: &mut Vec<Identifier>) -> Result<(), String> {
    if spec.speed.is_none() && spec.also.is_empty() {
        return Ok(());
    }
    let word = if spec.speed.is_some() { "tool_speed" } else { "also_tool" };
    let mut tool = c.get(TOOL).ok_or_else(|| format!("{word}: it's no tool: `.gear(Gear::Pickaxe, ..)`"))?;
    // What a tool of vanilla's is for: its `mineable` tag. A sword's cobwebs and bamboo aren't.
    let mines = |r: &&mut ToolRule| r.correct_for_drops == Some(true) && matches!(&r.blocks, RegistryHolderSet::Tag(tag) if tag.path.starts_with("mineable/"));
    let Some(own) = tool.rules.iter_mut().find(mines) else { return Err(format!("{word}: it mines nothing by itself, as a pickaxe, axe, shovel or hoe does")) };
    if let Some(speed) = spec.speed {
        if !(speed.is_finite() && speed > 0.0) {
            return Err("tool_speed must be more than 0".to_owned());
        }
        own.speed = Some(speed);
    }
    let speed = own.speed.unwrap_or(tool.default_mining_speed);
    for also in &spec.also {
        let tag = also.mineable_tag().parse().expect("vanilla's tag");
        tool.rules.push(ToolRule::mines_and_drops(RegistryHolderSet::from_tag_key(tag), speed));
    }
    c.set(TOOL, Some(tool));
    changed.push(TOOL.key().clone());
    Ok(())
}

/// Changes the one vanilla gives such an item by that id, or adds it.
fn modifier(reg: &Registrar<'_>, c: &mut DataComponentMap, attribute: &str, id: &str, amount: f64, worn_in: WornIn) -> Result<(), String> {
    let attribute = reg.registry.attributes.by_key(&Identifier::vanilla(attribute.to_owned())).ok_or_else(|| format!("there's no attribute minecraft:{attribute}"))?;
    let id = Identifier::vanilla(id.to_owned());
    let mut all = c.get(ATTRIBUTE_MODIFIERS).map(|m| m.modifiers.clone()).unwrap_or_default();
    match all.iter_mut().find(|m| m.id == id && m.attribute.key == attribute.key) {
        Some(m) => m.amount = amount,
        None => all.push(ItemAttributeModifierEntry {
            attribute,
            id,
            amount,
            operation: Change::Add.operation(),
            slot: worn_in.group(),
            display: ItemAttributeModifierDisplay::Default,
        }),
    }
    c.set(ATTRIBUTE_MODIFIERS, Some(ItemAttributeModifiers { modifiers: all }));
    Ok(())
}

fn find_item(reg: &Registrar<'_>, word: &str, name: &str) -> Result<ItemRef, String> {
    name.parse::<Identifier>().ok().and_then(|k| reg.registry.items.by_key(&k)).ok_or_else(|| {
        let hint = did_you_mean(name, reg.registry.items.iter().map(|(_, i)| &i.key));
        format!("{word}: \"{name}\" is not an item yet{hint} (one of the mod's own is registered before; another mod's is there when that mod loads first)")
    })
}

fn materials(reg: &mut Registrar<'_>, key: &Identifier, material: &str) -> Result<RegistryHolderSet<Item>, String> {
    let Some(tag) = material.strip_prefix('#') else { return Ok(RegistryHolderSet::Direct(vec![find_item(reg, "repaired_with", material)?])) };
    let tag: Identifier = tag.parse().map_err(|e| format!("repaired_with: \"{material}\": {e}"))?;
    let owner = reg.owner;
    reg.tags.need("item", tag.to_string(), format!("mod `{owner}`: item \"{key}\": repaired_with: tag \"#{tag}\" doesn't exist (data/{}/tags/item/{}.json)", tag.namespace, tag.path));
    Ok(RegistryHolderSet::from_tag_key(tag))
}

fn worn_texture(spec: &GearSpec, key: &Identifier, c: &mut DataComponentMap, changed: &mut Vec<Identifier>) -> Result<Option<Identifier>, String> {
    let Some(name) = &spec.worn_texture else { return Ok(None) };
    let full = if name.contains(':') { name.clone() } else { format!("{}:{name}", key.namespace) };
    let id: Identifier = full.parse().map_err(|e| format!("worn_texture: \"{name}\": {e}"))?;
    let mut worn = c.get(EQUIPPABLE).filter(|w| w.asset_id.is_some()).ok_or("worn_texture: only for armour: `.gear(Gear::Helmet, ..)`")?;
    worn.asset_id = Some(id.clone());
    c.set(EQUIPPABLE, Some(worn));
    changed.push(EQUIPPABLE.key().clone());
    Ok((id.namespace == key.namespace).then_some(id))
}

fn food(reg: &Registrar<'_>, spec: &GearSpec, c: &mut DataComponentMap, changed: &mut Vec<Identifier>) -> Result<(), String> {
    if spec.always_edible {
        let f = c.get(FOOD).ok_or("always_edible: it's no food: `.food(6, 0.8)`")?;
        // Made from the saturation it has, not the modifier `new` takes.
        let modifier = if f.nutrition() == 0 { 0.0 } else { f.saturation() / (f.nutrition() as f32 * 2.0) };
        c.set(FOOD, Some(FoodProperties::new(f.nutrition(), modifier, true).map_err(|e| format!("always_edible: {e}"))?));
        changed.push(FOOD.key().clone());
    }
    if spec.eaten_in.is_some() || spec.drunk || !spec.effects.is_empty() {
        let vanilla = |name: &str| reg.registry.items.by_key(&Identifier::vanilla(name.to_owned())).and_then(|i| i.components.get(CONSUMABLE));
        // How a thing is eaten or drunk that isn't yet: as bread, as a potion.
        let was = c.get(CONSUMABLE);
        if was.is_none() && !spec.drunk {
            return Err("eaten_in and effect: it's not eaten: `.food(6, 0.8)`, or `.drunk()`".to_owned());
        }
        let drink = vanilla("potion").ok_or("vanilla's potion is missing")?;
        let how = if spec.drunk { &drink } else { was.as_ref().unwrap_or(&drink) };
        let mut effects = was.as_ref().map(|w| w.on_consume_effects().to_vec()).unwrap_or_default();
        for (name, ticks, level, chance) in &spec.effects {
            let effect = name.parse::<Identifier>().ok().and_then(|k| reg.registry.mob_effects.by_key(&k)).ok_or_else(|| {
                format!("effect: \"{name}\" is not an effect yet{}", did_you_mean(name, reg.registry.mob_effects.iter().map(|(_, e)| &e.key)))
            })?;
            let (Ok(ticks), 1..=256) = (i32::try_from(*ticks), *level) else { return Err(format!("effect: {name}: its level must be 1 to 256")) };
            let one = MobEffectInstance::simple(effect, ticks, i32::try_from(*level).unwrap_or(1) - 1);
            let gives = ApplyStatusEffectsConsumeEffect::new(vec![one], *chance).map_err(|_| format!("effect: {name}: its chance must be 0.0 to 1.0"))?;
            effects.push(ConsumeEffectData::new(&APPLY_EFFECTS, gives));
        }
        let seconds = spec.eaten_in.map_or_else(|| was.as_ref().map_or(Consumable::DEFAULT_CONSUME_SECONDS, Consumable::consume_seconds), |t| t as f32 / 20.0);
        let animation = if spec.drunk { ItemUseAnimation::Drink } else { how.animation() };
        let made = Consumable::new(seconds, animation, how.sound().clone(), how.has_consume_particles(), effects).map_err(|e| format!("eaten_in: {e}"))?;
        c.set(CONSUMABLE, Some(made));
        changed.push(CONSUMABLE.key().clone());
    }
    if let Some(name) = &spec.leaves {
        if !c.has(CONSUMABLE) {
            return Err("leaves: it's not eaten: `.food(6, 0.8)`, or `.drunk()`".to_owned());
        }
        let item = find_item(reg, "leaves", name)?;
        if item.key == Identifier::vanilla_static("air") {
            return Err("leaves: air is nothing".to_owned());
        }
        c.set(USE_REMAINDER, Some(UseRemainder::new(ItemStackTemplate::new(item))));
        changed.push(USE_REMAINDER.key().clone());
    }
    Ok(())
}

// ---- What a mod would write by hand ----

/// Their recipes, as files of their mods, but those the mods ship.
pub(crate) fn recipes(registered: &Registered, files: &mut Vec<DataFile>) {
    for made in &registered.gear {
        let (Some(gear), Some(of)) = (made.gear, &made.made_of) else { continue };
        let path = format!("data/{}/recipe/{}.json", made.owner, made.name);
        if files.iter().any(|f| f.path == path) {
            continue;
        }
        let mut keys = json!({ "#": of });
        if !gear.is_armor() {
            keys["/"] = json!("minecraft:stick");
        }
        let recipe = json!({ "type": "minecraft:crafting_shaped", "category": "equipment", "key": keys, "pattern": gear.pattern(), "result": { "id": format!("{}:{}", made.owner, made.name) } });
        files.push(DataFile { owner: made.owner, path, bytes: Cow::Owned(recipe.to_string().into_bytes()), lenient: false });
    }
}

const WORN: [&str; 4] = ["humanoid", "humanoid_leggings", "humanoid_baby", "wings"];

/// What's worn in an extra slot and drawn as wings: the item, and the picture's name.
fn wings(registered: &Registered) -> impl Iterator<Item = (&Identifier, &Identifier)> {
    registered.slots.wearable().filter_map(|(_, how)| Some((&how.item, how.wings.as_ref()?)))
}

fn worn_picture(id: &Identifier, layer: &str) -> String {
    format!("assets/{}/textures/entity/equipment/{layer}/{}.png", id.namespace, id.path)
}

/// Models of items that ship only their picture, and the file that names the pictures of worn armour.
pub(crate) fn add_files(registered: &Registered, files: &mut BTreeMap<String, Vec<u8>>) {
    let put = |files: &mut BTreeMap<String, Vec<u8>>, path: String, json: Value| {
        files.entry(path).or_insert_with(|| json.to_string().into_bytes());
    };
    for item in registered.client.iter().filter(|e| e.kind == Kind::Item) {
        let (owner, name) = (&item.id.namespace, &item.id.path);
        // A model named by the mod has its definition already.
        let has = |path: String| files.contains_key(&format!("assets/{owner}/{path}"));
        if (has(format!("textures/item/{name}.png")) || has(format!("models/item/{name}.json"))) && !has(format!("items/{name}.json")) {
            let tool = registered.gear.iter().any(|m| m.owner == owner.as_ref() && m.name == name.as_ref() && m.gear.is_some_and(|g| !g.is_armor()));
            let parent = if tool { "handheld" } else { "generated" };
            put(files, format!("assets/{owner}/models/item/{name}.json"), json!({ "parent": format!("minecraft:item/{parent}"), "textures": { "layer0": format!("{owner}:item/{name}") } }));
            put(files, format!("assets/{owner}/items/{name}.json"), json!({ "model": { "type": "minecraft:model", "model": format!("{owner}:item/{name}") } }));
        }
    }
    let mut seen: Vec<&Identifier> = registered.gear.iter().filter_map(|m| m.worn_texture.as_ref()).chain(wings(registered).map(|(_, id)| id)).collect();
    seen.dedup();
    for id in seen {
        let layers: serde_json::Map<String, Value> =
            WORN.iter().filter(|l| files.contains_key(&worn_picture(id, l))).map(|l| ((*l).to_owned(), json!([{ "texture": id.to_string() }]))).collect();
        if !layers.is_empty() {
            put(files, format!("assets/{}/equipment/{}.json", id.namespace, id.path), json!({ "layers": layers }));
        }
    }
}

/// Pictures that aren't there: such an item is a purple square, such armour isn't seen.
pub(crate) fn warnings(registered: &Registered, assets: &[(&str, &[u8])]) -> Vec<String> {
    let has = |path: &str| assets.iter().any(|(p, _)| *p == path);
    let mut out = Vec::new();
    for made in &registered.gear {
        let Some(id) = &made.worn_texture else { continue };
        if has(&format!("assets/{}/equipment/{}.json", id.namespace, id.path)) {
            continue;
        }
        let path = worn_picture(id, if made.gear == Some(Gear::Leggings) { "humanoid_leggings" } else { "humanoid" });
        if !has(&path) {
            out.push(format!("mod `{}`: item \"{}:{}\" isn't seen when worn: there's no {path}", made.owner, made.owner, made.name));
        }
    }
    // Another mod's or vanilla's picture isn't looked for.
    for (item, id) in wings(registered).filter(|(item, id)| item.namespace == id.namespace) {
        let path = worn_picture(id, "wings");
        if !has(&path) && !has(&format!("assets/{}/equipment/{}.json", id.namespace, id.path)) {
            out.push(format!("mod `{}`: the wings of item \"{item}\" aren't seen: there's no {path}", item.namespace));
        }
    }
    out
}

impl<'a> Registrar<'a> {
    /// Tools, armour or both of one material, `<name>_pickaxe` to `<name>_boots`, each as vanilla's of that tier, crafted from and repaired with
    /// the material (an item, or `"#a_mod:a_tag"`). `tune` has the last word on each:
    ///
    /// ```ignore
    /// reg.gear_set("ruby", Tier::Diamond, "example_gems:ruby", &Gear::ALL, |gear, item| match gear {
    ///     Gear::Sword => item.attack(8.0, 1.6),
    ///     _ => item,
    /// });
    /// ```
    /// The mod ships a picture for each, `textures/item/ruby_pickaxe.png`, and for armour `textures/entity/equipment/humanoid/ruby.png` and
    /// `humanoid_leggings/ruby.png`.
    pub fn gear_set(
        &mut self,
        name: &str,
        tier: Tier,
        material: &str,
        pieces: &[Gear],
        tune: impl for<'r> Fn(Gear, super::ItemBuilder<'r, 'a>) -> super::ItemBuilder<'r, 'a>,
    ) -> GearSet<super::ModItem> {
        let mut items = Vec::new();
        for &gear in pieces {
            let mut item = self.item(&format!("{name}_{}", gear.name())).gear(gear, tier).made_of(material);
            if gear.is_armor() {
                item = item.worn_texture(name);
            }
            items.push((gear, tune(gear, item).register()));
        }
        GearSet { items }
    }
}

#[cfg(test)]
mod tests;
