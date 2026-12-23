//! Advancements from data files (step9h.md): `data/<mod>/advancement/<path>.json`, vanilla's format. The tree, the packets and
//! the saving are SteelMC's; it earns none of them by playing, so the conditions are read here and watched by
//! `advancements`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use serde_json::{Map, Value};
use steel_registry::RegistryExt as _;
use steel_registry::advancement::display::{AdvancementType, DisplayInfo};
use steel_registry::item_stack_template::ItemStackTemplate;
use steel_utils::Identifier;
use text_components::TextComponent;

use super::super::Registrar;
use super::super::features::{Source, collect_as};
use super::super::sounds::did_you_mean;
use super::loot::{Check, ItemCheck, Look, Obj, Reader, id, join, obj};
use super::{DataFile, Kind};

/// Every advancement of the mods, and what to watch for.
#[derive(Debug, Default)]
pub struct Advancements {
    pub(crate) listeners: Vec<Listener>,
    /// For `/reload`, which goes back to vanilla's.
    pub(crate) all: Vec<steel_registry::advancement::registry::AdvancementHolder>,
}

/// A condition of an advancement that playing can meet.
#[derive(Debug)]
pub(crate) struct Listener {
    pub advancement: Identifier,
    pub criterion: String,
    /// Asked of the player, whatever the trigger.
    pub player: Option<Check>,
    pub on: On,
}

#[derive(Debug)]
pub(crate) enum On {
    Tick,
    /// Once a second.
    Location,
    Inventory { items: Vec<ItemCheck>, slots: Slots },
    Placed(Option<Check>),
    Killed { entity: Option<Check>, blow: Option<Check> },
    KilledBy { entity: Option<Check>, blow: Option<Check> },
    /// Eaten or drunk up.
    Consumed(Option<ItemCheck>),
    /// Taken from a crafting grid or a furnace.
    Crafted { recipes: Vec<Identifier>, ingredients: Vec<ItemCheck> },
    /// Into another dimension.
    Went { from: Option<Identifier>, to: Option<Identifier> },
    Slept,
}

/// How many of the player's slots are taken, full and free.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Slots {
    pub occupied: Bounds,
    pub full: Bounds,
    pub empty: Bounds,
}

#[derive(Debug, Default, PartialEq, Clone, Copy)]
pub(crate) struct Bounds(pub Option<usize>, pub Option<usize>);

impl Bounds {
    pub fn holds(self, n: usize) -> bool {
        self.0.is_none_or(|min| n >= min) && self.1.is_none_or(|max| n <= max)
    }
}

const INSTEAD: &str = "use `minecraft:impossible` and give it in code, `player.award(..)`";

fn trigger(r: &mut Reader<'_>, name: &str, conditions: Option<&Value>, at: &str, trigger_at: &str) -> Result<Option<(Option<Check>, On)>, String> {
    static NONE: LazyLock<Value> = LazyLock::new(|| Value::Object(Map::new()));
    let mut c = obj(conditions.unwrap_or(&NONE), at)?;
    let on = match name.strip_prefix("minecraft:").unwrap_or(name) {
        "impossible" => None,
        "tick" => Some(On::Tick),
        "location" => Some(On::Location),
        "inventory_changed" => {
            let items = item_checks(r, &mut c, "items")?;
            let slots = c.get("slots").map(|v| slots(v, &c.at("slots"))).transpose()?.unwrap_or_default();
            Some(On::Inventory { items, slots })
        }
        "placed_block" => Some(On::Placed(check(r, &mut c, "location", Look::Block)?)),
        "player_killed_entity" => Some(On::Killed { entity: check(r, &mut c, "entity", Look::Entity)?, blow: blow(r, &mut c)? }),
        "entity_killed_player" => Some(On::KilledBy { entity: check(r, &mut c, "entity", Look::Entity)?, blow: blow(r, &mut c)? }),
        "consume_item" => {
            let at = c.at("item");
            Some(On::Consumed(c.get("item").map(|v| r.item_check(v, &at)).transpose()?))
        }
        "recipe_crafted" => {
            let recipes = recipes(r, c.need("recipes")?, &c.at("recipes"))?;
            Some(On::Crafted { recipes, ingredients: item_checks(r, &mut c, "ingredients")? })
        }
        "changed_dimension" => {
            let mut world = |key: &'static str| c.text(key)?.map(|t| id(t, &c.at(key))).transpose();
            let (from, to) = (world("from")?, world("to")?);
            Some(On::Went { from, to })
        }
        "slept_in_bed" => Some(On::Slept),
        _ => return Err(format!("{trigger_at}: SteelMC doesn't have \"{name}\" yet; {INSTEAD}")),
    };
    let player = if on.is_some() { check(r, &mut c, "player", Look::Entity)? } else { None };
    if let Some(k) = c.unread() {
        return Err(format!("{}: Weld doesn't read this condition; {INSTEAD}", c.at(k)));
    }
    Ok(on.map(|on| (player, on)))
}

fn item_checks(r: &Reader<'_>, c: &mut Obj<'_>, key: &'static str) -> Result<Vec<ItemCheck>, String> {
    let at = c.at(key);
    let Some(v) = c.get(key) else { return Ok(Vec::new()) };
    let list = v.as_array().ok_or_else(|| format!("{at}: must be a list"))?;
    list.iter().enumerate().map(|(i, v)| r.item_check(v, &format!("{at}[{i}]"))).collect()
}

/// One recipe's name, or a list of them.
fn recipes(r: &Reader<'_>, v: &Value, at: &str) -> Result<Vec<Identifier>, String> {
    let names = v.as_array().map_or_else(|| std::slice::from_ref(v), Vec::as_slice);
    let mut read = Vec::with_capacity(names.len());
    for name in names {
        let key = id(name.as_str().ok_or_else(|| format!("{at}: must be a recipe's name, or a list of them"))?, at)?;
        if !r.registry.recipes.iter().any(|known| *known.key() == key) {
            return Err(format!("{at}: there's no recipe \"{key}\"{}", did_you_mean(&key.to_string(), r.registry.recipes.iter().map(|known| known.key()))));
        }
        read.push(key);
    }
    Ok(read)
}

fn check(r: &mut Reader<'_>, c: &mut Obj<'_>, key: &'static str, look: Look) -> Result<Option<Check>, String> {
    let at = c.at(key);
    c.get(key).map(|v| r.check(v, &at, look)).transpose()
}

fn blow(r: &mut Reader<'_>, c: &mut Obj<'_>) -> Result<Option<Check>, String> {
    let at = c.at("killing_blow");
    c.get("killing_blow").map(|v| r.damage_check(v, &at)).transpose()
}

fn slots(v: &Value, at: &str) -> Result<Slots, String> {
    let mut o = obj(v, at)?;
    let mut bounds = |key: &'static str| -> Result<Bounds, String> {
        let at = o.at(key);
        let number = |v: &Value| v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(|| format!("{at}: must be a whole number, or an object with `min` and `max`"));
        match o.get(key) {
            None => Ok(Bounds::default()),
            Some(v @ Value::Object(_)) => {
                let mut b = obj(v, &at)?;
                let both = Bounds(b.get("min").map(number).transpose()?, b.get("max").map(number).transpose()?);
                b.done()?;
                Ok(both)
            }
            Some(v) => number(v).map(|n| Bounds(Some(n), Some(n))),
        }
    };
    let read = Slots { occupied: bounds("occupied")?, full: bounds("full")?, empty: bounds("empty")? };
    o.done()?;
    Ok(read)
}

fn text(v: &Value, at: &str) -> Result<TextComponent, String> {
    let read = if v.is_string() || v.is_object() || v.is_array() { TextComponent::from_nbt(&super::components::plain(v)) } else { None };
    read.ok_or_else(|| format!("{at}: isn't a text, such as {{\"translate\": \"advancements.my_mod.title\"}}: {v}"))
}

fn display(r: &Reader<'_>, v: &Value, at: &str) -> Result<DisplayInfo, String> {
    let mut o = obj(v, at)?;
    let title = text(o.need("title")?, &o.at("title"))?;
    let description = text(o.need("description")?, &o.at("description"))?;
    let icon = {
        let at = o.at("icon");
        let mut i = obj(o.need("icon")?, &at)?;
        let name = i.text("id")?.ok_or_else(|| format!("{}: missing", i.at("id")))?;
        let item = r.registry.items.by_key(&id(name, &i.at("id"))?);
        let item = item.ok_or_else(|| format!("{}: \"{name}\" is not an item{}", i.at("id"), did_you_mean(name, r.registry.items.iter().map(|(_, e)| &e.key))))?;
        let count = i.int("count", 1)?;
        let patch = i.get("components").map(|v| super::components::read(v, &i.at("components"), r.registry)).transpose()?;
        i.done()?;
        match patch {
            None => ItemStackTemplate::with_count(item, count),
            Some(patch) => steel_registry::weld::while_filling(r.registry, || ItemStackTemplate::try_with_count_and_patch(item, count, patch)).map_err(|e| format!("{at}: {e:?}"))?,
        }
    };
    let frame_type = match o.text("frame")? {
        None | Some("task") => AdvancementType::Task,
        Some("goal") => AdvancementType::Goal,
        Some("challenge") => AdvancementType::Challenge,
        Some(other) => return Err(format!("{}: \"{other}\" isn't task, goal or challenge", o.at("frame"))),
    };
    let read = DisplayInfo {
        title,
        description,
        icon,
        background: o.text("background")?.map(|t| id(t, &o.at("background"))).transpose()?,
        frame_type,
        show_toast: o.boolean("show_toast", true)?,
        announce_chat: o.boolean("announce_to_chat", true)?,
        hidden: o.boolean("hidden", false)?,
    };
    o.done()?;
    Ok(read)
}

struct Read {
    parent: Option<Identifier>,
    holder: steel_registry::advancement::registry::AdvancementHolder,
    listeners: Vec<Listener>,
}

fn read(r: &mut Reader<'_>, key: &Identifier, v: &Value) -> Result<Read, String> {
    let mut o = obj(v, "")?;
    let parent = o.text("parent")?.map(|p| id(p, "parent")).transpose()?;
    let shown = o.get("display").map(|v| display(r, v, "display")).transpose()?;
    if parent.is_none() && shown.as_ref().is_some_and(|d| d.background.is_none()) {
        return Err("display.background: missing: an advancement without a parent is a tab of its own, which has one, such as \"minecraft:gui/advancements/backgrounds/stone\"".into());
    }
    let criteria = o.need("criteria")?.as_object().filter(|c| !c.is_empty()).ok_or("criteria: must be an object with at least one condition")?;
    let mut listeners = Vec::new();
    for (name, v) in criteria {
        let at = join("criteria", name);
        let mut c = obj(v, &at)?;
        let kind = c.text("trigger")?.ok_or_else(|| format!("{}: missing", c.at("trigger")))?;
        if let Some((player, on)) = trigger(r, kind, c.get("conditions"), &c.at("conditions"), &c.at("trigger"))? {
            listeners.push(Listener { advancement: key.clone(), criterion: name.clone(), player, on });
        }
        c.done()?;
    }
    let requirements: Vec<Vec<String>> = match o.get("requirements") {
        // Vanilla's: all of them.
        None => criteria.keys().map(|k| vec![k.clone()]).collect(),
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| "requirements: must be a list of lists of conditions' names")?,
    };
    if let Some(name) = requirements.iter().flatten().find(|n| !criteria.contains_key(*n)) {
        return Err(format!("requirements: \"{name}\" isn't one of the conditions"));
    }
    if let Some(name) = criteria.keys().find(|k| !requirements.iter().flatten().any(|n| n == *k)) {
        return Err(format!("requirements: the condition \"{name}\" isn't in it"));
    }
    if requirements.iter().any(Vec::is_empty) {
        return Err("requirements: has an empty list".into());
    }
    let (mut experience, mut loot) = (0, Vec::new());
    if let Some(v) = o.get("rewards") {
        let mut w = obj(v, "rewards")?;
        experience = w.int("experience", 0)?;
        for (i, t) in w.get("loot").map_or(Ok(&[][..]), |v| v.as_array().map(Vec::as_slice).ok_or("rewards.loot: must be a list"))?.iter().enumerate() {
            let at = format!("rewards.loot[{i}]");
            let table = id(t.as_str().ok_or_else(|| format!("{at}: must be a loot table's name"))?, &at)?;
            if !r.tables.contains(&table) {
                return Err(format!("{at}: there's no loot table \"{table}\"{}", did_you_mean(&table.to_string(), r.tables.iter())));
            }
            loot.push(table);
        }
        for (key, what) in [("recipes", "recipe book"), ("function", "functions")] {
            if w.get(key).is_some() {
                return Err(format!("rewards.{key}: SteelMC has no {what} yet"));
            }
        }
        w.done()?;
    }
    let telemetry = o.boolean("sends_telemetry_event", false)?;
    o.done()?;
    let names = criteria.keys().cloned().collect();
    let holder = steel_registry::weld::advancement(key.clone(), parent.clone(), names, shown, telemetry, requirements, (experience, loot));
    Ok(Read { parent, holder, listeners })
}

/// Reads the files into the registry. Last, as they name items, tags, buildings and loot tables.
pub(crate) fn apply(reg: &mut Registrar<'_>, files: &[DataFile]) {
    let mods: Vec<&str> = reg.out.mods.clone();
    let vanilla: HashSet<Identifier> = reg.registry.advancements.prepare_tree().advancements().map(|a| a.key().clone()).collect();
    let wanted = |kind: Kind| if let Kind::Advancement { key } = kind { Some(key) } else { None };
    let found: BTreeMap<String, Source> = collect_as(reg, &mods, files, ("advancement", "advancement"), true, wanted, |_, k| vanilla.contains(k)).into_iter().collect();
    if found.is_empty() {
        return;
    }
    let (predicates, tables) = std::mem::take(&mut reg.loot_names);
    let mut made: HashMap<Identifier, (String, Read)> = HashMap::new();
    for (name, source) in found {
        let key: Identifier = name.parse().expect("classify checked it");
        let mut reader = Reader::new(reg.registry, &predicates, &tables);
        match read(&mut reader, &key, &source.json) {
            Ok(read) => {
                made.insert(key, (source.whose, read));
            }
            Err(why) => reg.errors.push(format!("{}: {why}", source.whose)),
        }
    }
    // SteelMC leaves out, with a line on the console, whatever hangs on nothing.
    let mut wrong = Vec::new();
    for (key, (whose, read)) in &made {
        let mut at = read.parent.as_ref();
        if let Some(parent) = at
            && !made.contains_key(parent)
            && !vanilla.contains(parent)
        {
            wrong.push(format!("{whose}: parent: there's no advancement \"{parent}\"{}", did_you_mean(&parent.to_string(), made.keys().chain(&vanilla))));
            continue;
        }
        for _ in 0..=made.len() {
            at = at.and_then(|p| made.get(p)).and_then(|(_, r)| r.parent.as_ref());
            if at == Some(key) {
                wrong.push(format!("{whose}: parent: goes round in a circle"));
                break;
            }
        }
    }
    wrong.sort();
    reg.errors.append(&mut wrong);
    let mut made: Vec<_> = made.into_iter().collect();
    made.sort_by(|(a, _), (b, _)| a.cmp(b));
    for (_, (_, read)) in made {
        reg.out.advancements.listeners.extend(read.listeners);
        reg.out.advancements.all.push(read.holder);
    }
    reg.registry.advancements.register_all(&reg.out.advancements.all);
}
