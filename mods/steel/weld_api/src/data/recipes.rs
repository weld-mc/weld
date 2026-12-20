//! Recipes from mods' data files (api.md 9a-2): every kind vanilla 26.3's files use, read into SteelMC's own
//! recipe types exactly as its build generator reads vanilla's (`steel-registry/build/recipes`), so crafting a
//! mod's recipe costs what crafting vanilla's does. Checked against all of vanilla's recipe files.
//!
//! Keys come from the path (`data/gems/recipe/tools/x.json` is `gems:tools/x`). A mod's own recipes come first,
//! then the files that override another namespace's (vanilla's or another mod's): an override replaces the
//! recipe, and a file whose load conditions fail removes it (Fabric's "disable a recipe"). Two mods overriding
//! one recipe stop the start with both named. Brewing recipes are refused until SteelMC brews.

use std::collections::HashMap;

use serde_json::{Map, Value};
use steel_registry::data_components::vanilla_components::{FireworkExplosionShape, PotionContents, SuspiciousStewEffect, SuspiciousStewEffects};
use steel_registry::item_stack_template::ItemStackTemplate;
use steel_registry::items::ItemRef;
use steel_registry::recipe::{
    BannerDuplicateRecipe, BookCloningRecipe, CookingBookCategory, CookingRecipe, CraftingBookCategory, CraftingRecipe,
    DecoratedPotRecipe, DyeRecipe, FireworkRocketRecipe, FireworkStarFadeRecipe, FireworkStarRecipe, ImbueRecipe, Ingredient,
    MapExtendingRecipe, PlacementInfo, Recipe, RecipeBookCategoryKind, RecipeBookProperties, RecipeProperties, RepairItemRecipe,
    ShapedRecipe, ShapelessRecipe, ShieldDecorationRecipe, SingleItemRecipeInput, SmithingRecipe,
    SmithingTransformRecipe, SmithingTrimRecipe, StonecuttingRecipe, TransmuteRecipe, vanilla_recipe_types,
};
use steel_registry::{Registry, RegistryExt, RegistryReference, Tag, TaggedRegistryExt};
use steel_utils::Identifier;

use super::{DataFile, Kind, conditions};
use super::super::Registrar;

/// A recipe read from its file, ready to register.
pub(crate) enum Read {
    Crafting(CraftingRecipe),
    Cooking(&'static steel_registry::recipe::RecipeType<CookingRecipe, SingleItemRecipeInput>, CookingRecipe),
    Stonecutting(StonecuttingRecipe),
    Smithing(SmithingRecipe),
}

/// Reads every recipe file into the registry (after the late pass, so recipes may name its items; tags are
/// resolved, so tag conditions and ingredients can be checked).
pub(crate) fn apply(reg: &mut Registrar<'_>, files: &[DataFile]) {
    let mods: Vec<&str> = reg.out.mods.clone();
    let recipes: Vec<(&DataFile, String)> = files
        .iter()
        .filter_map(|f| match super::classify(&f.path) {
            Ok(Kind::Recipe { key }) => Some((f, key)),
            _ => None,
        })
        .collect();
    // A mod's own recipes first, then the overrides of others' (api.md 9a, bug D5b).
    let own = |f: &DataFile, key: &str| key.split_once(':').is_some_and(|(ns, _)| ns == f.owner);
    let ordered = recipes.iter().filter(|(f, k)| own(f, k)).chain(recipes.iter().filter(|(f, k)| !own(f, k)));
    // Who overrode each key (not counting a mod's own recipe): two of them is a conflict.
    let mut overridden: HashMap<String, &'static str> = HashMap::new();
    for (f, key) in ordered {
        let whose = format!("mod `{}`: {}", f.owner, f.path);
        // An old package's file is a warning, so a package that loaded before still loads (bug D19).
        let fail = |reg: &mut Registrar<'_>, why: String| {
            if f.lenient {
                log::warn!("[Weld API] {whose}: {why} (skipped: the package predates data files)");
            } else {
                reg.errors.push(format!("{whose}: {why}"));
            }
        };
        let id: Identifier = key.parse().expect("classify checked the key");
        let mut ctx = conditions::Ctx { mods: &mods, registry: &*reg.registry, tags_ready: true, warnings: Vec::new() };
        let json: Result<Map<String, Value>, String> = serde_json::from_slice::<Value>(&f.bytes)
            .map_err(|e| format!("not valid JSON: {e}"))
            .and_then(|v| match v {
                Value::Object(o) => Ok(o),
                _ => Err("a recipe file must be a JSON object".into()),
            });
        let json = match json {
            Ok(j) => j,
            Err(e) => {
                fail(reg, e);
                continue;
            }
        };
        // Special kinds are code in the server (dyeing, fireworks, ...): their files only tune vanilla's recipes.
        if let Some(kind) = json.get("type").and_then(Value::as_str).filter(|k| is_special(k)) {
            if id.namespace != "minecraft" {
                fail(reg, format!("a {kind} recipe is code in the server; a file may only change vanilla's (minecraft:...)"));
                continue;
            }
        }
        let met = conditions::met(&json, &mut ctx);
        let read = if met { Some(read(&json, &*reg.registry, &mut ctx.warnings)) } else { None };
        for w in ctx.warnings {
            log::warn!("[Weld API] {whose}: {w}");
        }
        let overrides = !own(f, key);
        if overrides {
            if let Some(first) = overridden.get(key.as_str()) {
                fail(reg, format!("recipe {key} is overridden by mods `{first}` and `{}`; only one may change it", f.owner));
                continue;
            }
            overridden.insert(key.clone(), f.owner);
        }
        match read {
            None => {
                if steel_registry::weld::remove_recipe(&mut reg.registry.recipes, &id) {
                    log::info!("[Weld API] {whose}: load conditions not met, so recipe {key} is removed");
                }
            }
            Some(Err(e)) => fail(reg, e),
            Some(Ok(recipe)) => {
                if !overrides && reg.registry.recipes.by_key(&id).is_some() {
                    fail(reg, format!("recipe {key} is registered twice"));
                    continue;
                }
                register(&mut reg.registry.recipes, id, recipe);
            }
        }
    }
}

/// The kinds whose crafting is code in the server, not the file (api.md 9a, "Special kinds").
fn is_special(kind: &str) -> bool {
    let path = kind.strip_prefix("minecraft:").unwrap_or(kind);
    path.starts_with("crafting_special_") || matches!(path, "crafting_dye" | "crafting_decorated_pot" | "crafting_imbue")
}

/// Registers a recipe, or replaces the one with its key.
fn register(recipes: &mut steel_registry::recipe::RecipeRegistry, key: Identifier, recipe: Read) {
    macro_rules! put {
        ($ty:expr, $data:expr) => {{
            let recipe = Box::leak(Box::new(Recipe::new(key.clone(), $ty, $data)));
            if recipes.replace(recipe).is_none() {
                recipes.register(recipe);
            }
        }};
    }
    match recipe {
        Read::Crafting(d) => put!(&vanilla_recipe_types::CRAFTING, d),
        Read::Cooking(t, d) => put!(t, d),
        Read::Stonecutting(d) => put!(&vanilla_recipe_types::STONECUTTING, d),
        Read::Smithing(d) => put!(&vanilla_recipe_types::SMITHING, d),
    }
}

/// The recipe kinds' fields besides `type` and load conditions.
const BOOK: &[&str] = &["category", "group", "show_notification"];

/// Reads a recipe's JSON into SteelMC's types. `warnings`: what's allowed but worth saying (an empty tag).
pub(crate) fn read(json: &Map<String, Value>, registry: &Registry, warnings: &mut Vec<String>) -> Result<Read, String> {
    let Some(kind) = json.get("type").and_then(Value::as_str) else { return Err("it has no \"type\"".into()) };
    let r = Reader { json, registry, warnings: std::cell::RefCell::new(warnings) };
    let path = kind.strip_prefix("minecraft:").unwrap_or(kind);
    let fields: &[&str] = match path {
        "crafting_shaped" => &["pattern", "key", "result"],
        "crafting_shapeless" => &["ingredients", "result"],
        "crafting_transmute" => &["input", "material", "material_count", "add_material_count_to_result", "result"],
        "crafting_dye" => &["target", "dye", "result"],
        "crafting_decorated_pot" => &["back", "left", "right", "front", "result"],
        "crafting_imbue" => &["source", "material", "result"],
        "crafting_special_bannerduplicate" => &["banner", "result"],
        "crafting_special_bookcloning" => &["source", "material", "allowed_generations", "result"],
        "crafting_special_firework_rocket" => &["shell", "fuel", "star", "result"],
        "crafting_special_firework_star" => &["shapes", "trail", "twinkle", "fuel", "dye", "result"],
        "crafting_special_firework_star_fade" => &["target", "dye", "result"],
        "crafting_special_mapextending" => &["map", "material", "result"],
        "crafting_special_repairitem" => &[],
        "crafting_special_shielddecoration" => &["banner", "target", "result"],
        "smelting" | "blasting" | "smoking" | "campfire_cooking" => &["ingredient", "result", "experience", "cookingtime"],
        "stonecutting" => &["ingredient", "result"],
        "smithing_transform" => &["template", "base", "addition", "result"],
        "smithing_trim" => &["template", "base", "addition", "pattern"],
        "brewing" => return Err("brewing recipes aren't supported yet (SteelMC has no brewing stand)".into()),
        _ => return Err(format!("\"{kind}\" is not a recipe type Weld reads")),
    };
    if let Some(key) = json.keys().find(|k| *k != "type" && !fields.contains(&k.as_str()) && !BOOK.contains(&k.as_str()) && !conditions::KEYS.contains(&k.as_str())) {
        return Err(format!("unknown field \"{key}\" for a {kind} recipe"));
    }
    let crafting = |d: CraftingRecipe| Ok(Read::Crafting(d));
    let special = RecipeProperties::special;
    match path {
        "crafting_shaped" => {
            let (width, height, pattern) = r.pattern()?;
            crafting(CraftingRecipe::Shaped(ShapedRecipe::new(r.crafting_book()?, width, height, pattern, r.result("result")?)))
        }
        "crafting_shapeless" => {
            let list = r.list("ingredients")?;
            if list.is_empty() || list.len() > 9 {
                return Err(format!("\"ingredients\" has {} entries; a shapeless recipe takes 1 to 9", list.len()));
            }
            let ingredients = list.iter().enumerate().map(|(i, v)| r.ingredient(v, &format!("ingredients[{i}]"))).collect::<Result<Vec<_>, _>>()?;
            crafting(CraftingRecipe::Shapeless(ShapelessRecipe::new(r.crafting_book()?, ingredients.into_boxed_slice(), r.result("result")?)))
        }
        "crafting_transmute" => {
            let (input, material) = (r.ing("input")?, r.ing("material")?);
            let (min, max) = match json.get("material_count") {
                None => (1, 1),
                Some(b) => (r.int_in(b, "min", "material_count.min")? as usize, r.int_in(b, "max", "material_count.max")? as usize),
            };
            let mut properties = r.crafting_book()?;
            let mut placement = vec![input.clone()];
            placement.extend((0..max).map(|_| material.clone()));
            properties.placement = Some(PlacementInfo::from_ingredients(&placement));
            crafting(CraftingRecipe::Transmute(TransmuteRecipe {
                properties,
                input,
                material,
                min_material_count: min,
                max_material_count: max,
                result: r.optional_result("result")?,
                add_material_count_to_result: r.boolean("add_material_count_to_result")?.unwrap_or(false),
            }))
        }
        "crafting_dye" => {
            let (target, dye) = (r.ing("target")?, r.ing("dye")?);
            let mut properties = r.crafting_book()?;
            properties.placement = Some(PlacementInfo::from_ingredients(&[target.clone(), dye.clone()]));
            crafting(CraftingRecipe::Dye(DyeRecipe { properties, target, dye, result: r.result("result")? }))
        }
        "crafting_decorated_pot" => crafting(CraftingRecipe::DecoratedPot(DecoratedPotRecipe {
            properties: special(),
            back: r.ing("back")?,
            left: r.ing("left")?,
            right: r.ing("right")?,
            front: r.ing("front")?,
            result: r.result("result")?,
        })),
        "crafting_imbue" => {
            let (source, material) = (r.ing("source")?, r.ing("material")?);
            let mut properties = r.crafting_book()?;
            let m = || material.clone();
            properties.placement = Some(PlacementInfo::from_ingredients(&[m(), m(), m(), m(), source.clone(), m(), m(), m(), m()]));
            crafting(CraftingRecipe::Imbue(ImbueRecipe { properties, source, material, result: r.result("result")? }))
        }
        "crafting_special_bannerduplicate" => {
            crafting(CraftingRecipe::BannerDuplicate(BannerDuplicateRecipe { properties: special(), banner: r.ing("banner")?, result: r.result("result")? }))
        }
        "crafting_special_bookcloning" => {
            let (min, max) = match json.get("allowed_generations") {
                None => (0, 1),
                Some(b) => (r.int_in(b, "min", "allowed_generations.min")?, r.int_in(b, "max", "allowed_generations.max")?),
            };
            crafting(CraftingRecipe::BookCloning(BookCloningRecipe {
                properties: special(),
                source: r.ing("source")?,
                material: r.ing("material")?,
                min_generation: min,
                max_generation: max,
                result: r.result("result")?,
            }))
        }
        "crafting_special_firework_rocket" => crafting(CraftingRecipe::FireworkRocket(FireworkRocketRecipe {
            properties: special(),
            shell: r.ing("shell")?,
            fuel: r.ing("fuel")?,
            star: r.ing("star")?,
            result: r.result("result")?,
        })),
        "crafting_special_firework_star" => {
            let Some(Value::Object(shapes)) = json.get("shapes") else { return Err("\"shapes\" must be an object".into()) };
            let shapes = shapes
                .iter()
                .map(|(name, v)| {
                    let shape = [FireworkExplosionShape::SmallBall, FireworkExplosionShape::LargeBall, FireworkExplosionShape::Star, FireworkExplosionShape::Creeper, FireworkExplosionShape::Burst]
                        .into_iter()
                        .find(|s| s.serialized_name() == name)
                        .ok_or_else(|| format!("shapes: \"{name}\" is not a firework shape"))?;
                    Ok((shape, r.ingredient(v, &format!("shapes.{name}"))?))
                })
                .collect::<Result<Vec<_>, String>>()?;
            crafting(CraftingRecipe::FireworkStar(FireworkStarRecipe {
                properties: special(),
                shapes: shapes.into_boxed_slice(),
                trail: r.ing("trail")?,
                twinkle: r.ing("twinkle")?,
                fuel: r.ing("fuel")?,
                dye: r.ing("dye")?,
                result: r.result("result")?,
            }))
        }
        "crafting_special_firework_star_fade" => crafting(CraftingRecipe::FireworkStarFade(FireworkStarFadeRecipe {
            properties: special(),
            target: r.ing("target")?,
            dye: r.ing("dye")?,
            result: r.result("result")?,
        })),
        "crafting_special_mapextending" => crafting(CraftingRecipe::MapExtending(MapExtendingRecipe {
            properties: special(),
            map: r.ing("map")?,
            material: r.ing("material")?,
            result: r.optional_result("result")?,
        })),
        "crafting_special_repairitem" => crafting(CraftingRecipe::RepairItem(RepairItemRecipe { properties: special() })),
        "crafting_special_shielddecoration" => crafting(CraftingRecipe::ShieldDecoration(ShieldDecorationRecipe {
            properties: special(),
            banner: r.ing("banner")?,
            target: r.ing("target")?,
            result: r.result("result")?,
        })),
        "smelting" | "blasting" | "smoking" | "campfire_cooking" => {
            let (ty, default_time) = match path {
                "smelting" => (&vanilla_recipe_types::SMELTING, 200),
                "blasting" => (&vanilla_recipe_types::BLASTING, 100),
                "smoking" => (&vanilla_recipe_types::SMOKING, 100),
                _ => (&vanilla_recipe_types::CAMPFIRE_COOKING, 100),
            };
            let ingredient = r.ing("ingredient")?;
            let category = match r.text("category")?.unwrap_or("misc") {
                "food" => CookingBookCategory::Food,
                "blocks" => CookingBookCategory::Blocks,
                "misc" => CookingBookCategory::Misc,
                other => return Err(format!("\"category\": \"{other}\" is not a cooking category (food, blocks, misc)")),
            };
            let mut properties = r.book(RecipeBookCategoryKind::Cooking(category))?;
            properties.placement = Some(PlacementInfo::from_ingredient(ingredient.clone()));
            let experience = match json.get("experience") {
                None => 0.0,
                Some(v) => v.as_f64().ok_or("\"experience\" must be a number")? as f32,
            };
            let cooking_time = match json.get("cookingtime") {
                None => default_time,
                Some(v) => v.as_i64().filter(|t| (1..=i64::from(i32::MAX)).contains(t)).ok_or("\"cookingtime\" must be a whole number above 0")? as i32,
            };
            Ok(Read::Cooking(ty, CookingRecipe { properties, ingredient, result: r.result("result")?, experience, cooking_time }))
        }
        "stonecutting" => {
            let ingredient = r.ing("ingredient")?;
            let mut properties = r.book(RecipeBookCategoryKind::Stonecutter)?;
            properties.placement = Some(PlacementInfo::from_ingredient(ingredient.clone()));
            Ok(Read::Stonecutting(StonecuttingRecipe { properties, ingredient, result: r.result("result")? }))
        }
        "smithing_transform" => {
            let template = json.get("template").map(|v| r.ingredient(v, "template")).transpose()?;
            let base = r.ing("base")?;
            let addition = json.get("addition").map(|v| r.ingredient(v, "addition")).transpose()?;
            let mut properties = r.book(RecipeBookCategoryKind::Smithing)?;
            properties.placement = Some(PlacementInfo::from_optional_ingredients(&[
                template.clone().unwrap_or(Ingredient::Empty),
                base.clone(),
                addition.clone().unwrap_or(Ingredient::Empty),
            ]));
            Ok(Read::Smithing(SmithingRecipe::Transform(SmithingTransformRecipe { properties, template, base, addition, result: r.result("result")? })))
        }
        _ => {
            let (template, base, addition) = (r.ing("template")?, r.ing("base")?, r.ing("addition")?);
            let pattern_id = r.id("pattern")?;
            let pattern = registry.trim_patterns.by_key(&pattern_id).ok_or_else(|| format!("\"pattern\": \"{pattern_id}\" is not a trim pattern"))?;
            let mut properties = r.book(RecipeBookCategoryKind::Smithing)?;
            properties.placement = Some(PlacementInfo::from_ingredients(&[template.clone(), base.clone(), addition.clone()]));
            Ok(Read::Smithing(SmithingRecipe::Trim(SmithingTrimRecipe { properties, template, base, addition, pattern })))
        }
    }
}

/// Reading one recipe's fields, with errors naming the field.
struct Reader<'j, 'w> {
    json: &'j Map<String, Value>,
    registry: &'j Registry,
    warnings: std::cell::RefCell<&'w mut Vec<String>>,
}

impl Reader<'_, '_> {
    fn field(&self, name: &str) -> Result<&Value, String> {
        self.json.get(name).ok_or_else(|| format!("it has no \"{name}\""))
    }

    fn text(&self, name: &str) -> Result<Option<&str>, String> {
        self.json.get(name).map(|v| v.as_str().ok_or_else(|| format!("\"{name}\" must be text"))).transpose()
    }

    fn boolean(&self, name: &str) -> Result<Option<bool>, String> {
        self.json.get(name).map(|v| v.as_bool().ok_or_else(|| format!("\"{name}\" must be true or false"))).transpose()
    }

    fn list(&self, name: &str) -> Result<&Vec<Value>, String> {
        self.field(name)?.as_array().ok_or_else(|| format!("\"{name}\" must be a list"))
    }

    fn id(&self, name: &str) -> Result<Identifier, String> {
        let text = self.field(name)?.as_str().ok_or_else(|| format!("\"{name}\" must be an id"))?;
        text.parse().map_err(|e| format!("\"{name}\": \"{text}\": {e}"))
    }

    fn int_in(&self, v: &Value, key: &str, at: &str) -> Result<i32, String> {
        v.get(key).and_then(Value::as_i64).and_then(|n| i32::try_from(n).ok()).filter(|n| *n >= 0).ok_or_else(|| format!("\"{at}\" must be a whole number, 0 or more"))
    }

    /// The recipe book's settings (SteelMC keeps them, though it sends no recipe book).
    fn book(&self, category: RecipeBookCategoryKind) -> Result<RecipeProperties, String> {
        let group = self.text("group")?.filter(|g| !g.is_empty()).map(str::to_owned);
        let show_notification = self.boolean("show_notification")?.unwrap_or(true);
        Ok(RecipeProperties { special: false, placement: None, recipe_book: Some(RecipeBookProperties { category, group, show_notification }) })
    }

    fn crafting_book(&self) -> Result<RecipeProperties, String> {
        let category = match self.text("category")?.unwrap_or("misc") {
            "building" => CraftingBookCategory::Building,
            "redstone" => CraftingBookCategory::Redstone,
            "equipment" => CraftingBookCategory::Equipment,
            "misc" => CraftingBookCategory::Misc,
            other => return Err(format!("\"category\": \"{other}\" is not a crafting category (building, redstone, equipment, misc)")),
        };
        self.book(RecipeBookCategoryKind::Crafting(category))
    }

    fn ing(&self, name: &str) -> Result<Ingredient, String> {
        self.ingredient(self.field(name)?, name)
    }

    /// `"item"`, `"#tag"` or `["item", ...]` (26.3's form).
    fn ingredient(&self, v: &Value, at: &str) -> Result<Ingredient, String> {
        match v {
            Value::String(s) => match s.strip_prefix('#') {
                Some(tag) => {
                    let id: Identifier = tag.parse().map_err(|e| format!("{at}: \"{s}\": {e}"))?;
                    match self.registry.items.get_tag(&id) {
                        None => return Err(format!("{at}: \"{s}\" is not an item tag")),
                        Some(list) if list.is_empty() => self.warnings.borrow_mut().push(format!("{at}: item tag \"{s}\" is empty, so the recipe can't be made")),
                        Some(_) => {}
                    }
                    Ok(Ingredient::Tag(Box::leak(Box::new(Tag::new(id)))))
                }
                None => Ok(Ingredient::Item(self.item(s, at)?)),
            },
            Value::Array(list) if !list.is_empty() => {
                let items = list
                    .iter()
                    .enumerate()
                    .map(|(i, v)| match v.as_str() {
                        Some(s) if !s.starts_with('#') => self.item(s, &format!("{at}[{i}]")),
                        _ => Err(format!("{at}[{i}]: a list of choices holds item ids")),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(Ingredient::Choice(Box::leak(items.into_boxed_slice())))
            }
            Value::Object(_) => Err(format!("{at}: {{\"item\": ...}} is the old form; since 1.21.2 an ingredient is \"id\", \"#tag\" or a list of ids")),
            _ => Err(format!("{at}: must be an item id, \"#tag\" or a list of ids")),
        }
    }

    fn item(&self, s: &str, at: &str) -> Result<ItemRef, String> {
        let id: Identifier = s.parse().map_err(|e| format!("{at}: \"{s}\": {e}"))?;
        self.registry.items.by_key(&id).filter(|i| i.key.path != "air").ok_or_else(|| format!("{at}: \"{s}\" is not an item"))
    }

    fn optional_result(&self, name: &str) -> Result<Option<ItemStackTemplate>, String> {
        match self.field(name)? {
            Value::Object(o) if o.is_empty() => Ok(None),
            _ => self.result(name).map(Some),
        }
    }

    /// `{"id", "count", "components"}`, with the components SteelMC's recipes carry.
    fn result(&self, name: &str) -> Result<ItemStackTemplate, String> {
        let Value::Object(o) = self.field(name)? else { return Err(format!("\"{name}\" must be an object with an \"id\"")) };
        if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "id" | "count" | "components")) {
            return Err(format!("{name}: unknown field \"{k}\""));
        }
        let id = o.get("id").and_then(Value::as_str).ok_or_else(|| format!("{name}: it has no \"id\""))?;
        let item = self.item(id, &format!("{name}.id"))?;
        let count = match o.get("count") {
            None => 1,
            Some(c) => c.as_i64().filter(|c| (1..=99).contains(c)).ok_or_else(|| format!("{name}.count must be 1 to 99"))? as i32,
        };
        let Some(components) = o.get("components") else { return Ok(ItemStackTemplate::with_count(item, count)) };
        let Some(components) = components.as_object() else { return Err(format!("{name}.components must be an object")) };
        let mut entries = components.iter();
        let (Some((key, value)), None) = (entries.next(), entries.next()) else {
            return Err(format!("{name}.components: Weld reads one component on a recipe result"));
        };
        match key.as_str() {
            "minecraft:suspicious_stew_effects" => {
                let list = value.as_array().ok_or_else(|| format!("{name}.components.{key} must be a list"))?;
                let effects = list
                    .iter()
                    .enumerate()
                    .map(|(i, e)| {
                        let at = format!("{name}.components.{key}[{i}]");
                        let eid = e.get("id").and_then(Value::as_str).ok_or_else(|| format!("{at}: it has no \"id\""))?;
                        let eid: Identifier = eid.parse().map_err(|e| format!("{at}: {e}"))?;
                        let effect = self.registry.mob_effects.by_key(&eid).ok_or_else(|| format!("{at}: \"{eid}\" is not an effect"))?;
                        let duration = match e.get("duration") {
                            None => 160,
                            Some(d) => d.as_i64().and_then(|d| i32::try_from(d).ok()).ok_or_else(|| format!("{at}.duration must be a whole number"))?,
                        };
                        Ok(SuspiciousStewEffect::new(effect, duration))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(steel_registry::weld::stew_result(item, count, SuspiciousStewEffects::new(effects)))
            }
            "minecraft:potion_contents" => {
                let potion = value.get("potion").and_then(Value::as_str).filter(|_| value.as_object().is_some_and(|o| o.len() == 1));
                let potion = potion.ok_or_else(|| format!("{name}.components.{key}: Weld reads {{\"potion\": ...}} only"))?;
                let pid: Identifier = potion.parse().map_err(|e| format!("{name}.components.{key}: {e}"))?;
                let potion = self.registry.potions.by_key(&pid).ok_or_else(|| format!("{name}.components.{key}: \"{pid}\" is not a potion"))?;
                Ok(steel_registry::weld::potion_result(item, count, PotionContents::new(Some(RegistryReference::new(potion)), None, Vec::new(), None)))
            }
            other => Err(format!("{name}.components: \"{other}\" isn't supported on a recipe result yet")),
        }
    }

    /// A shaped recipe's pattern and key: rows of one width, at most 3×3, every symbol in the key and every key
    /// used. Spaces around the shape are kept as SteelMC keeps vanilla's (`mace.json`'s `" # "`).
    fn pattern(&self) -> Result<(usize, usize, Box<[Ingredient]>), String> {
        let rows = self.list("pattern")?.iter().map(|r| r.as_str().ok_or("\"pattern\" rows must be text")).collect::<Result<Vec<_>, _>>()?;
        let Some(Value::Object(key)) = self.json.get("key") else { return Err("it has no \"key\" object".into()) };
        if rows.is_empty() || rows.len() > 3 {
            return Err(format!("\"pattern\" has {} rows; a shaped recipe has 1 to 3", rows.len()));
        }
        let width = rows[0].chars().count();
        if width == 0 || width > 3 || rows.iter().any(|r| r.chars().count() != width) {
            return Err("\"pattern\" rows must all be 1 to 3 symbols wide, the same width".into());
        }
        let mut used = std::collections::HashSet::new();
        for c in rows.iter().flat_map(|r| r.chars()).filter(|c| *c != ' ') {
            if !key.contains_key(&c.to_string()) {
                return Err(format!("\"pattern\" uses '{c}', which \"key\" doesn't define"));
            }
            used.insert(c.to_string());
        }
        if let Some(k) = key.keys().find(|k| k.chars().count() != 1 || *k == " ") {
            return Err(format!("\"key\": \"{k}\" must be one symbol, not a space"));
        }
        if let Some(k) = key.keys().find(|k| !used.contains(*k)) {
            return Err(format!("\"key\" defines '{k}', which \"pattern\" doesn't use"));
        }
        if used.is_empty() {
            return Err("\"pattern\" is empty".into());
        }
        let mut cells = Vec::with_capacity(width * rows.len());
        for c in rows.iter().flat_map(|r| r.chars()) {
            cells.push(if c == ' ' { Ingredient::Empty } else { self.ingredient(&key[&c.to_string()], &format!("key.{c}"))? });
        }
        Ok((width, rows.len(), cells.into_boxed_slice()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use steel_registry::REGISTRY;

    use super::*;

    /// Vanilla's recipe files, read from SteelMC's source (`steel-utils/build_assets/...`).
    fn vanilla_files() -> Vec<(String, Map<String, Value>)> {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../steel-utils/build_assets/builtin_datapacks/minecraft/recipe");
        let mut out = Vec::new();
        let mut dirs = vec![root.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension().is_some_and(|e| e == "json") {
                    let key = path.strip_prefix(&root).unwrap().with_extension("").to_string_lossy().replace('\\', "/");
                    let Value::Object(o) = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap() else { panic!("{key}") };
                    out.push((key, o));
                }
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn debug_of(read: Read, key: &Identifier) -> String {
        match read {
            Read::Crafting(d) => format!("{:?}", Recipe::new(key.clone(), &vanilla_recipe_types::CRAFTING, d)),
            Read::Cooking(t, d) => format!("{:?}", Recipe::new(key.clone(), t, d)),
            Read::Stonecutting(d) => format!("{:?}", Recipe::new(key.clone(), &vanilla_recipe_types::STONECUTTING, d)),
            Read::Smithing(d) => format!("{:?}", Recipe::new(key.clone(), &vanilla_recipe_types::SMITHING, d)),
        }
    }

    /// Bug D10, the test that makes the reader trustworthy: every vanilla recipe file reads into exactly the
    /// recipe SteelMC compiled from it (compared field by field through `Debug`); brewing ones are refused.
    #[test]
    fn every_vanilla_recipe_reads_as_steelmc_compiled_it() {
        crate::bootstrap::init_globals();
        let registry = Registry::new_vanilla();
        let (mut same, mut brewing, mut differ) = (0, 0, Vec::new());
        for (key, json) in vanilla_files() {
            let id = Identifier::vanilla(key.clone());
            let mut warnings = Vec::new();
            match read(&json, &registry, &mut warnings) {
                Err(e) if e.contains("brewing") => brewing += 1,
                Err(e) => differ.push(format!("{key}: {e}")),
                Ok(r) => {
                    let ours = debug_of(r, &id);
                    // The same fields; only the wrapper's name differs (`Recipe` here, `UntypedRecipeRef` there).
                    let ours = ours.trim_start_matches("Recipe ").to_owned();
                    let theirs = registry.recipes.by_key(&id).map(|r| format!("{r:?}").trim_start_matches("UntypedRecipeRef ").to_owned());
                    if theirs.as_deref() == Some(ours.as_str()) {
                        same += 1;
                    } else {
                        differ.push(format!("{key}:\n  ours   {ours}\n  theirs {}", theirs.unwrap_or_default()));
                    }
                }
            }
        }
        assert!(differ.is_empty(), "{} differ:\n{}", differ.len(), differ.iter().take(5).cloned().collect::<Vec<_>>().join("\n"));
        assert_eq!((same, brewing), (1763, 279));
    }

    fn file(owner: &'static str, path: &str, json: Value) -> DataFile {
        DataFile { owner, path: path.into(), bytes: std::borrow::Cow::Owned(json.to_string().into_bytes()), lenient: false }
    }

    fn stick_from(item: &str) -> Value {
        json!({"type": "minecraft:crafting_shapeless", "ingredients": [item], "result": {"id": "minecraft:stick"}})
    }

    /// Bugs D11 to D13: an override replaces vanilla's recipe, a file whose conditions fail removes it, a second
    /// override of one recipe is an error naming both mods, and a mod's own special recipe is refused.
    #[test]
    fn files_add_replace_and_remove_recipes() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let mut reg = Registrar::new(&mut registry);
        reg.out.mods = vec!["a", "b"];
        let absent = json!({"fabric:load_conditions": [{"condition": "fabric:all_mods_loaded", "values": ["not_here"]}], "type": "minecraft:crafting_shapeless", "ingredients": ["minecraft:dirt"], "result": {"id": "minecraft:torch"}});
        apply(&mut reg, &[
            file("a", "data/a/recipe/tools/dirt_stick.json", stick_from("minecraft:dirt")),
            file("a", "data/minecraft/recipe/stick.json", stick_from("#minecraft:logs")),
            file("a", "data/minecraft/recipe/torch.json", absent),
            file("b", "data/minecraft/recipe/stick.json", stick_from("minecraft:gravel")),
            file("b", "data/b/recipe/fix.json", json!({"type": "minecraft:crafting_special_repairitem"})),
        ]);
        // Mods' own recipes are read first, then the overrides.
        assert_eq!(reg.errors, [
            "mod `b`: data/b/recipe/fix.json: a minecraft:crafting_special_repairitem recipe is code in the server; a file may only change vanilla's (minecraft:...)",
            "mod `b`: data/minecraft/recipe/stick.json: recipe minecraft:stick is overridden by mods `a` and `b`; only one may change it",
        ]);
        let recipes = &reg.registry.recipes;
        let stick = format!("{:?}", recipes.by_key(&"minecraft:stick".parse().unwrap()).unwrap());
        assert!(stick.contains("Shapeless") && stick.contains("minecraft:logs"), "a's override replaced vanilla's: {stick}");
        assert!(recipes.by_key(&"a:tools/dirt_stick".parse().unwrap()).is_some(), "the key keeps the subfolder");
        assert!(recipes.by_key(&"minecraft:torch".parse().unwrap()).is_none(), "the skipped file removed vanilla's torch");
    }

    fn try_read(json: Value) -> Result<Read, String> {
        crate::bootstrap::init_globals();
        let mut warnings = Vec::new();
        read(json.as_object().unwrap(), &REGISTRY, &mut warnings)
    }

    #[test]
    fn recipes_are_read_strictly_with_the_field_named() {
        let shaped = |pattern: Value, key: Value| json!({"type": "minecraft:crafting_shaped", "pattern": pattern, "key": key, "result": {"id": "minecraft:stick"}});
        for (json, want) in [
            (json!({"type": "minecraft:crafting_shaped"}), "no \"pattern\""),
            (shaped(json!(["##", "#"]), json!({"#": "minecraft:oak_planks"})), "the same width"),
            (shaped(json!(["#X"]), json!({"#": "minecraft:oak_planks"})), "uses 'X'"),
            (shaped(json!(["#"]), json!({"#": "minecraft:oak_planks", "Y": "minecraft:dirt"})), "defines 'Y'"),
            (shaped(json!(["#"]), json!({"#": "gems:rubby"})), "key.#: \"gems:rubby\" is not an item"),
            (shaped(json!(["#"]), json!({"#": "#c:no_such_tag"})), "is not an item tag"),
            (shaped(json!(["#"]), json!({"#": {"item": "minecraft:dirt"}})), "the old form"),
            (json!({"type": "minecraft:crafting_shapeless", "ingredients": [], "result": {"id": "minecraft:stick"}}), "1 to 9"),
            (json!({"type": "minecraft:smelting", "ingredient": "minecraft:dirt", "result": {"id": "minecraft:stick", "count": 100}}), "1 to 99"),
            (json!({"type": "minecraft:smelting", "ingredient": "minecraft:dirt", "result": {"id": "minecraft:stick"}, "cookingtme": 5}), "unknown field \"cookingtme\""),
            (json!({"type": "minecraft:smelting", "ingredient": "minecraft:dirt", "result": {"id": "minecraft:stick"}, "category": "tools"}), "not a cooking category"),
            (json!({"type": "minecraft:brewing"}), "brewing recipes aren't supported"),
            (json!({"type": "create:mixing"}), "not a recipe type"),
        ] {
            let err = try_read(json.clone()).err().unwrap_or_else(|| panic!("{json} should be refused"));
            assert!(err.contains(want), "{json}: {err}");
        }
    }

}
