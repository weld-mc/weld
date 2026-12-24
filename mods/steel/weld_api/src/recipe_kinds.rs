//! Kinds of recipes of a mod's own (step9l.md §7): `reg.recipe_kind("polishing")`, its recipes in the files vanilla's are in
//! (`data/<mod>/recipe/*.json` with `"type": "gems:polishing"`), which other mods add to, and `ctx.recipe(..)`/`ctx.craft(..)` to make them.
//!
//! They're kept here, not in SteelMC's registry: no client is told of them, as vanilla's game knows no other kinds. What a kind's recipes
//! use is an item tag Weld makes, `gems:recipe_kinds/polishing`, so a slot that takes only that is right in the game too.
//!
//! What an ingredient's tag holds is looked up once, when the recipes are read: the tags are final then. Recipes are found by the item in
//! the first full slot, so a machine may ask every tick.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, PoisonError, RwLock};

use rand::RngExt as _;
use serde_json::{Map, Value};
use steel_registry::item_stack::ItemStack;
use steel_registry::item_stack_template::ItemStackTemplate;
use steel_registry::items::ItemRef;
use steel_registry::recipe::Ingredient;
use steel_registry::{Registry, TaggedRegistryExt as _};

use super::Registrar;
use super::kept::KeptLayout;
use super::kept::slots::fill;
pub use super::recipe_model::{KindRecipe, RecipeResult};
use super::recipe_model::KindSpec;

/// The most ingredients, and results, of a kind.
const MOST: (u32, u32) = (27, 9);

/// A kind of recipes a mod registered: `ctx.recipe(polishing, &["input"])`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModRecipeKind(&'static str);

impl ModRecipeKind {
    pub(crate) const fn key(self) -> &'static str {
        self.0
    }

    /// The item tag of all its recipes' ingredients: `example_gems:recipe_kinds/polishing`.
    #[must_use]
    pub fn tag(&self) -> String {
        tag_of(self.0)
    }
}

pub(crate) fn tag_of(kind: &str) -> String {
    kind.replacen(':', ":recipe_kinds/", 1)
}

/// Whether this tag is a kind's, made once the recipes are read.
pub(crate) fn makes_tag(reg: &Registrar<'_>, tag: &steel_utils::Identifier) -> bool {
    let tag = tag.to_string();
    reg.out.recipe_kinds.keys().any(|kind| tag_of(kind) == tag)
}

/// A kind being made; finish with `register`.
#[must_use = "finish with .register()"]
pub struct RecipeKindBuilder<'r, 'a> {
    pub(super) reg: &'r mut Registrar<'a>,
    pub(super) spec: KindSpec,
}

impl RecipeKindBuilder<'_, '_> {
    super::recipe_model::recipe_kind_methods!();

    /// Adds the kind.
    pub fn register(self) -> ModRecipeKind {
        add(self.reg, self.spec)
    }
}

/// Adds a kind; mistakes are told when registration ends.
pub(crate) fn add(reg: &mut Registrar<'_>, spec: KindSpec) -> ModRecipeKind {
    let kind = ModRecipeKind(format!("{}:{}", reg.owner(), spec.name).leak());
    let twice = reg.out.recipe_kinds.contains_key(kind.0);
    let mut wrong = |why: String| reg.error(format_args!("recipe kind \"{}\": {why}", spec.name));
    if !super::menus::valid_name(&spec.name) {
        wrong("is not a valid name (a-z, 0-9, _)".to_owned());
        return kind;
    }
    for ((low, high), most, what) in [(spec.inputs, MOST.0, "inputs"), (spec.results, MOST.1, "results")] {
        if low == 0 || low > high || high > most {
            wrong(format!("{what}({low}..={high}) must be within 1 to {most}"));
        }
    }
    for (i, (name, _)) in spec.numbers.iter().enumerate() {
        if FIELDS.contains(&name.as_str()) || !super::menus::valid_name(name) {
            wrong(format!("number \"{name}\" is not a valid name (a-z, 0-9, _; not one of a recipe's own fields)"));
        } else if spec.numbers[..i].iter().any(|(n, _)| n == name) {
            wrong(format!("two numbers are named \"{name}\""));
        }
    }
    if twice {
        wrong("is registered twice".to_owned());
        return kind;
    }
    reg.out.recipe_kinds.insert(kind.0.to_owned(), Recipes { spec, all: Vec::new(), by_item: HashMap::new() });
    kind
}

/// A recipe's fields besides the kind's numbers and load conditions.
const FIELDS: &[&str] = &["type", "ingredients", "results", "tool", "container", "experience"];

/// Some items (an id, a list or a `#tag`), and how many.
#[derive(Debug, Clone)]
struct Need {
    items: Vec<ItemRef>,
    count: i32,
}

impl Need {
    fn takes(&self, stack: &ItemStack) -> bool {
        stack.count() >= self.count && self.is(stack)
    }

    fn is(&self, stack: &ItemStack) -> bool {
        !stack.is_empty() && self.items.iter().any(|i| std::ptr::eq(*i, stack.item))
    }
}

#[derive(Debug, Clone)]
struct Made {
    stack: ItemStackTemplate,
    chance: f32,
}

#[derive(Debug, Clone)]
pub(crate) struct Recipe {
    id: String,
    needs: Vec<Need>,
    tool: Option<Need>,
    results: Vec<Made>,
    /// In the kind's order.
    numbers: Vec<i32>,
    container: Option<String>,
    experience: f32,
}

/// A kind and its recipes.
#[derive(Debug, Clone)]
pub(crate) struct Recipes {
    spec: KindSpec,
    all: Vec<Recipe>,
    /// Which recipes use an item (by its address).
    by_item: HashMap<usize, Vec<u32>>,
}

fn address(item: ItemRef) -> usize {
    std::ptr::from_ref(item).addr()
}

// ---- Reading ----

/// Reads a recipe of a mod's kind from its file. `ingredient` and `result` are the readers of vanilla's recipes.
pub(crate) fn read(
    recipes: &Recipes,
    id: &str,
    json: &Map<String, Value>,
    registry: &Registry,
    ingredient: impl Fn(&Value, &str) -> Result<Ingredient, String>,
    result: impl Fn(&Map<String, Value>, &str) -> Result<ItemStackTemplate, String>,
) -> Result<Recipe, String> {
    let spec = &recipes.spec;
    if let Some(key) = json.keys().find(|k| !FIELDS.contains(&k.as_str()) && !super::data::conditions::KEYS.contains(&k.as_str()) && !spec.numbers.iter().any(|(n, _)| n == *k)) {
        return Err(format!("unknown field \"{key}\" for this kind of recipe"));
    }
    let list = |name: &str, (low, high): (u32, u32)| {
        let list = json.get(name).and_then(Value::as_array).ok_or_else(|| format!("it has no \"{name}\" list"))?;
        if (low as usize..=high as usize).contains(&list.len()) { Ok(list) } else { Err(format!("\"{name}\" has {} entries; this kind takes {low} to {high}", list.len())) }
    };
    // An id, a list of ids or a "#tag"; with a count as {"id": .., "count": 3}.
    let need = |v: &Value, at: &str| {
        let (what, count) = match v {
            Value::Object(o) => {
                if let Some(k) = o.keys().find(|k| *k != "id" && *k != "count") {
                    return Err(format!("{at}: unknown field \"{k}\" (it takes \"id\" and \"count\")"));
                }
                let count = match o.get("count") {
                    None => 1,
                    Some(c) => c.as_i64().filter(|c| (1..=99).contains(c)).ok_or_else(|| format!("{at}.count must be 1 to 99"))? as i32,
                };
                (o.get("id").ok_or_else(|| format!("{at}: it has no \"id\""))?, count)
            }
            _ => (v, 1),
        };
        let items = match ingredient(what, at)? {
            Ingredient::Item(i) => vec![i],
            Ingredient::Choice(list) => list.to_vec(),
            Ingredient::Tag(tag) => registry.items.get_tag(tag).unwrap_or_default(),
            Ingredient::Empty => Vec::new(),
        };
        Ok(Need { items, count })
    };
    let needs = list("ingredients", spec.inputs)?.iter().enumerate().map(|(i, v)| need(v, &format!("ingredients[{i}]"))).collect::<Result<_, _>>()?;
    let results = list("results", spec.results)?
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let at = format!("results[{i}]");
            let mut o = v.as_object().ok_or_else(|| format!("{at} must be an object with an \"id\""))?.clone();
            let chance = match o.remove("chance") {
                None => 1.0,
                Some(c) => c.as_f64().filter(|c| *c > 0.0 && *c <= 1.0).ok_or_else(|| format!("{at}.chance must be above 0 and at most 1"))? as f32,
            };
            Ok(Made { stack: result(&o, &at)?, chance })
        })
        .collect::<Result<_, String>>()?;
    let numbers = spec
        .numbers
        .iter()
        .map(|(name, usual)| match json.get(name) {
            None => Ok(*usual),
            Some(v) => v.as_i64().and_then(|n| i32::try_from(n).ok()).ok_or_else(|| format!("\"{name}\" must be a whole number")),
        })
        .collect::<Result<_, _>>()?;
    let container = match json.get("container") {
        None => None,
        Some(v) => match ingredient(v, "container")? {
            Ingredient::Item(i) => Some(i.key.to_string()),
            _ => return Err("\"container\" must be one item".to_owned()),
        },
    };
    let experience = match json.get("experience") {
        None => 0.0,
        Some(v) => v.as_f64().filter(|x| *x >= 0.0).ok_or("\"experience\" must be a number, 0 or more")? as f32,
    };
    Ok(Recipe { id: id.to_owned(), needs, tool: json.get("tool").map(|v| need(v, "tool")).transpose()?, results, numbers, container, experience })
}

/// Takes the recipe with this name out of every kind (a file with the name of another's replaces it); whether there was one.
pub(crate) fn remove(kinds: &mut HashMap<String, Recipes>, id: &str) -> bool {
    kinds.values_mut().fold(false, |any, k| {
        let before = k.all.len();
        k.all.retain(|r| r.id != id);
        any | (k.all.len() < before)
    })
}

impl Recipes {
    pub(crate) fn has(&self, id: &str) -> bool {
        self.all.iter().any(|r| r.id == id)
    }

    pub(crate) fn push(&mut self, recipe: Recipe) {
        self.all.push(recipe);
    }

    /// Every ingredient of its recipes.
    fn items(&self) -> Vec<ItemRef> {
        let mut items: Vec<ItemRef> = Vec::new();
        for item in self.all.iter().flat_map(|r| &r.needs).flat_map(|n| &n.items) {
            if !items.iter().any(|i| std::ptr::eq(*i, *item)) {
                items.push(item);
            }
        }
        items
    }
}

/// All files are read: which recipe is asked first, what uses what, and the kinds' tags.
pub(crate) fn finish(reg: &mut Registrar<'_>) {
    let mut tags = Vec::new();
    for (key, kind) in &mut reg.out.recipe_kinds {
        // The one that takes the most first, so nine nuggets aren't three times three; then by name, the same at every start.
        let size = |r: &Recipe| std::cmp::Reverse((r.tool.is_some(), r.needs.iter().map(|n| n.count).sum::<i32>()));
        kind.all.sort_by(|a, b| size(a).cmp(&size(b)).then_with(|| a.id.cmp(&b.id)));
        kind.by_item.clear();
        for (i, recipe) in kind.all.iter().enumerate() {
            for item in recipe.needs.iter().flat_map(|n| &n.items) {
                let uses = kind.by_item.entry(address(item)).or_default();
                if uses.last() != Some(&(i as u32)) {
                    uses.push(i as u32);
                }
            }
        }
        tags.push((tag_of(key), kind.items()));
    }
    for (tag, items) in tags {
        let id = tag.parse().expect("a kind's name was checked");
        reg.registry.items.modify_tag(&id, |_| items.iter().map(|i| i.key.clone()).collect());
    }
}

// ---- Finding and making ----

static KINDS: RwLock<Option<Arc<HashMap<String, Recipes>>>> = RwLock::new(None);

/// The mods' kinds are read.
pub(crate) fn publish(kinds: HashMap<String, Recipes>) {
    *KINDS.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(kinds));
}

/// As `publish`, beside the kinds already there.
#[cfg(test)]
pub(crate) fn publish_too(kinds: &HashMap<String, Recipes>) {
    let mut all = KINDS.write().unwrap_or_else(PoisonError::into_inner);
    let mut now = all.as_deref().cloned().unwrap_or_default();
    now.extend(kinds.iter().map(|(k, v)| (k.clone(), v.clone())));
    *all = Some(Arc::new(now));
}

fn kinds() -> Arc<HashMap<String, Recipes>> {
    KINDS.read().unwrap_or_else(PoisonError::into_inner).clone().unwrap_or_default()
}

/// Which slot each ingredient comes from: every full slot is used by one, as in a shapeless recipe.
fn fit(recipe: &Recipe, in_order: bool, slots: &[ItemStack], at: &[usize]) -> Option<Vec<usize>> {
    if in_order {
        let (used, rest) = at.split_at_checked(recipe.needs.len())?;
        let fits = recipe.needs.iter().zip(used).all(|(n, i)| n.takes(&slots[*i])) && rest.iter().all(|i| slots[*i].is_empty());
        return fits.then(|| used.to_vec());
    }
    let full: Vec<usize> = at.iter().copied().filter(|i| !slots[*i].is_empty()).collect();
    if full.len() != recipe.needs.len() {
        return None;
    }
    // Each ingredient takes a slot; one that finds them all taken asks the others to move.
    fn place(need: usize, needs: &[Need], slots: &[ItemStack], full: &[usize], holder: &mut [Option<usize>], tried: &mut [bool]) -> bool {
        for s in 0..full.len() {
            if tried[s] || !needs[need].takes(&slots[full[s]]) {
                continue;
            }
            tried[s] = true;
            if holder[s].is_none_or(|other| place(other, needs, slots, full, holder, tried)) {
                holder[s] = Some(need);
                return true;
            }
        }
        false
    }
    let mut holder = vec![None; full.len()];
    for need in 0..recipe.needs.len() {
        if !place(need, &recipe.needs, slots, &full, &mut holder, &mut vec![false; full.len()]) {
            return None;
        }
    }
    let mut from = vec![0; recipe.needs.len()];
    for (s, need) in holder.into_iter().enumerate() {
        from[need?] = full[s];
    }
    Some(from)
}

impl KeptLayout {
    /// The slots of these names, in order; a grid's are all its slots.
    fn all_slots(&self, names: &[String]) -> Result<Vec<usize>, String> {
        let mut at = Vec::new();
        for name in names {
            at.extend(self.find_slot(name)?);
        }
        Ok(at)
    }

    /// The kind's recipe that fits these slots. One that needs a tool only with that tool.
    pub(crate) fn recipe(&self, slots: &[ItemStack], kind: &str, names: &[String], tool: Option<&ItemStack>) -> Result<Option<KindRecipe>, String> {
        let at = self.all_slots(names)?;
        let kinds = kinds();
        let kind = kinds.get(kind).ok_or_else(|| format!("there's no recipe kind \"{kind}\""))?;
        // A recipe uses every full slot: the item with the fewest recipes says which to try.
        let mut some: Option<&[u32]> = None;
        for stack in at.iter().map(|i| &slots[*i]).filter(|s| !s.is_empty()) {
            let Some(uses) = kind.by_item.get(&address(stack.item)) else { return Ok(None) };
            if some.is_none_or(|s| uses.len() < s.len()) {
                some = Some(uses);
            }
        }
        let Some(some) = some else { return Ok(None) };
        let found = some.iter().map(|i| &kind.all[*i as usize]).find(|r| {
            r.tool.as_ref().is_none_or(|t| tool.is_some_and(|held| t.takes(held))) && fit(r, kind.spec.in_order, slots, &at).is_some()
        });
        Ok(found.map(|r| KindRecipe {
            id: r.id.clone(),
            slots: names.to_vec(),
            numbers: kind.spec.numbers.iter().map(|(n, _)| n.clone()).zip(r.numbers.iter().copied()).collect(),
            results: r
                .results
                .iter()
                .map(|m| {
                    let stack = m.stack.create();
                    RecipeResult { item: stack.item.key.to_string(), count: stack.count(), chance: m.chance }
                })
                .collect(),
            experience: r.experience,
            container: r.container.clone(),
        }))
    }

    /// Takes the ingredients and puts in the results, all or nothing. Room is needed for every result, also one that then doesn't come: a
    /// full slot would otherwise mean rolling until nothing comes.
    pub(crate) fn craft(&self, slots: &mut [ItemStack], id: &str, names: &[String], to: Range<usize>) -> Result<bool, String> {
        let at = self.all_slots(names)?;
        let kinds = kinds();
        let (kind, recipe) = kinds.values().find_map(|k| Some((k, k.all.iter().find(|r| r.id == id)?))).ok_or_else(|| format!("there's no recipe \"{id}\""))?;
        let Some(from) = fit(recipe, kind.spec.in_order, slots, &at) else { return Ok(false) };
        let mut after = slots.to_vec();
        let mut left_over = Vec::new();
        for (need, i) in recipe.needs.iter().zip(from) {
            let mut left = after[i].item.get_crafting_remainder();
            after[i].shrink(need.count);
            if left.is_empty() {
                continue;
            }
            // An empty bucket stays where the full one was, if nothing else is there.
            left = left.copy_with_count(left.count() * need.count);
            if after[i].is_empty() && left.count() <= left.max_stack_size() {
                after[i] = left;
            } else {
                left_over.push(left);
            }
        }
        let put = |after: &mut [ItemStack], mut stack: ItemStack| {
            if !self.takes(&stack) {
                return false;
            }
            fill(after, to.clone(), &mut stack);
            stack.is_empty()
        };
        for left in left_over {
            if !put(&mut after, left) {
                return Ok(false);
            }
        }
        let mut with_all = after.clone();
        if !recipe.results.iter().all(|m| put(&mut with_all, m.stack.create())) {
            return Ok(false);
        }
        let mut rng = rand::rng();
        for made in recipe.results.iter().filter(|m| m.chance >= 1.0 || rng.random::<f32>() < m.chance) {
            put(&mut after, made.stack.create());
        }
        slots.clone_from_slice(&after);
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
