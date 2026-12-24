use std::borrow::Cow;

use serde_json::json;
use steel_registry::{RegistryExt as _, vanilla_items as i};

use super::*;
use crate::mods::weld_api::data::{DataFile, recipes};

fn file(owner: &'static str, path: &str, json: Value) -> DataFile {
    DataFile { owner, path: path.into(), bytes: Cow::Owned(json.to_string().into_bytes()), lenient: false }
}

fn some(item: ItemRef, n: i32) -> ItemStack {
    ItemStack::with_count(item, n)
}

/// `item count` of each slot; "" for an empty one.
fn says(slots: &[ItemStack]) -> Vec<String> {
    slots.iter().map(|s| if s.is_empty() { String::new() } else { format!("{} {}", s.item.key.path, s.count()) }).collect()
}

/// A kind with recipes, and a screen with a slot, a grid of three and an output of two.
fn made(owner: &'static str, spec: impl FnOnce(RecipeKindBuilder<'_, '_>) -> ModRecipeKind, list: &[(&str, Value)]) -> (KeptLayout, ModRecipeKind) {
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = owner;
    let kind = spec(reg.recipe_kind("mixing"));
    reg.menu("mixer").slot("one", 8, 8).accepts_recipe(kind).slots("many", 8, 30, 3, 1).slots("out", 80, 8, 2, 1).register();
    let files: Vec<DataFile> = list
        .iter()
        .map(|(name, v)| {
            let mut v = v.clone();
            v["type"] = json!(kind.key());
            file(owner, &format!("data/{owner}/recipe/{name}.json"), v)
        })
        .collect();
    recipes::apply(&mut reg, &files);
    finish(&mut reg);
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let layout = KeptLayout::of_menu(&reg.out.menus.last().unwrap().layout);
    publish_too(&reg.out.recipe_kinds);
    (layout, kind)
}

fn find(layout: &KeptLayout, kind: ModRecipeKind, slots: &[ItemStack], names: &[&str], tool: Option<&ItemStack>) -> Option<KindRecipe> {
    let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
    layout.recipe(slots, kind.key(), &names, tool).unwrap()
}

#[test]
fn a_recipe_is_found_by_its_ingredients_wherever_they_are() {
    let (layout, kind) = made("weld_kinds_a", |k| k.inputs(1..=3).number("time", 100).register(), &[
        ("plain", json!({"ingredients": ["minecraft:sand"], "results": [{"id": "minecraft:glass"}]})),
        ("both", json!({"ingredients": ["#minecraft:planks", ["minecraft:coal", "minecraft:oak_planks"]], "results": [{"id": "minecraft:torch", "count": 4}], "time": 30, "experience": 0.5, "container": "minecraft:bowl"})),
        ("nine", json!({"ingredients": [{"id": "minecraft:iron_nugget", "count": 9}], "results": [{"id": "minecraft:iron_ingot"}]})),
        ("three", json!({"ingredients": [{"id": "minecraft:iron_nugget", "count": 3}], "results": [{"id": "minecraft:iron_bars"}]})),
        ("cut", json!({"ingredients": ["minecraft:sand"], "results": [{"id": "minecraft:sandstone"}], "tool": "#minecraft:pickaxes"})),
    ]);
    let none = ItemStack::empty;
    let with = |a, b, c| vec![none(), a, b, c, none(), none()];
    let name = |slots: &[ItemStack], tool: Option<&ItemStack>| find(&layout, kind, slots, &["many"], tool).map(|r| r.id().rsplit(':').next().unwrap().to_owned());
    assert_eq!(name(&with(none(), some(&i::SAND, 5), none()), None).as_deref(), Some("plain"));
    // Oak planks do for both: the coal's place is found whichever comes first.
    for slots in [with(some(&i::OAK_PLANKS, 1), some(&i::COAL, 1), none()), with(some(&i::COAL, 1), none(), some(&i::OAK_PLANKS, 1)), with(some(&i::OAK_PLANKS, 1), some(&i::BIRCH_PLANKS, 1), none())] {
        assert_eq!(name(&slots, None).as_deref(), Some("both"), "{:?}", says(&slots));
    }
    // Something in the way, one too few, nothing at all.
    assert_eq!(name(&with(some(&i::SAND, 1), some(&i::DIRT, 1), none()), None), None);
    assert_eq!(name(&with(some(&i::BIRCH_PLANKS, 1), some(&i::BIRCH_PLANKS, 1), none()), None), None);
    assert_eq!(name(&with(none(), none(), none()), None), None);
    // The one that takes the most first.
    let nuggets = |n| with(some(&i::IRON_NUGGET, n), none(), none());
    assert_eq!([2, 3, 8, 9].map(|n| name(&nuggets(n), None)), [None, Some("three".into()), Some("three".into()), Some("nine".into())]);
    // One with a tool only with it, and before the one without.
    let (pick, stick) = (some(&i::IRON_PICKAXE, 1), some(&i::STICK, 1));
    let sand = with(some(&i::SAND, 1), none(), none());
    assert_eq!([Some(&pick), Some(&stick), Some(&none())].map(|t| name(&sand, t).unwrap()), ["cut", "plain", "plain"]);
    let both = find(&layout, kind, &with(some(&i::OAK_PLANKS, 1), some(&i::COAL, 1), none()), &["one", "many"], None).unwrap();
    assert_eq!((both.number("time"), both.number("tme"), both.experience(), both.container()), (30, 0, 0.5, Some("minecraft:bowl")));
    assert_eq!(both.results(), [RecipeResult { item: "minecraft:torch".into(), count: 4, chance: 1.0 }]);
    assert!(layout.recipe(&sand, "weld_kinds_a:other", &["many".into()], None).unwrap_err().contains("no recipe kind"));
    assert!(layout.recipe(&sand, kind.key(), &["much".into()], None).unwrap_err().contains("no slot"));
}

#[test]
fn making_one_takes_all_or_nothing_and_leaves_buckets() {
    let (layout, kind) = made("weld_kinds_b", |k| k.inputs(1..=2).results(1..=2).register(), &[
        ("cake", json!({"ingredients": ["minecraft:milk_bucket", {"id": "minecraft:wheat", "count": 3}], "results": [{"id": "minecraft:cake"}, {"id": "minecraft:egg", "chance": 0.5}]})),
        ("honey", json!({"ingredients": ["minecraft:honey_bottle"], "results": [{"id": "minecraft:sugar"}]})),
    ]);
    let none = ItemStack::empty;
    let at = |r: &KindRecipe, slots: &mut Vec<ItemStack>| layout.craft(slots, r.id(), &r.slots, layout.find_slot("out").unwrap()).unwrap();
    let start = vec![none(), some(&i::WHEAT, 7), some(&i::MILK_BUCKET, 1), none(), none(), none()];
    let cake = find(&layout, kind, &start, &["many"], None).unwrap();
    let (mut with_egg, mut without) = (0, 0);
    for _ in 0..200 {
        let mut slots = start.clone();
        assert!(at(&cake, &mut slots));
        let now = says(&slots);
        assert_eq!(now[..5], ["", "wheat 4", "bucket 1", "", "cake 1"]);
        *(if now[5].is_empty() { &mut without } else { &mut with_egg }) += 1;
    }
    assert!(with_egg > 50 && without > 50, "{with_egg} with, {without} without");
    // No room for the egg: not made, whether or not it would have come.
    let mut full = start.clone();
    full[5] = some(&i::STONE, 1);
    let before = says(&full);
    assert!((0..50).all(|_| !at(&cake, &mut full)) && says(&full) == before);
    // The slots changed since it was found.
    let mut gone = start.clone();
    gone[1] = some(&i::WHEAT, 2);
    assert!(!at(&cake, &mut gone));
    // A stack leaves its bottle in the output: there's no room where it was.
    let mut honey = vec![none(), some(&i::HONEY_BOTTLE, 2), none(), none(), none(), none()];
    let sugar = find(&layout, kind, &honey, &["many"], None).unwrap();
    assert!(at(&sugar, &mut honey));
    assert_eq!(says(&honey)[1..], ["honey_bottle 1", "", "", "glass_bottle 1", "sugar 1"]);
    assert!(layout.craft(&mut honey, "weld_kinds_b:nothing", &[], 0..1).unwrap_err().contains("no recipe"));
}

#[test]
fn in_order_each_ingredient_has_its_slot() {
    let (layout, kind) = made("weld_kinds_c", |k| k.inputs(1..=2).in_order().register(), &[
        ("two", json!({"ingredients": ["minecraft:sand", "minecraft:dirt"], "results": [{"id": "minecraft:mud"}]})),
    ]);
    let found = |a: ItemRef, b: ItemRef| {
        let slots = [some(b, 1), some(a, 1), ItemStack::empty(), ItemStack::empty(), ItemStack::empty(), ItemStack::empty()];
        find(&layout, kind, &slots, &["many", "one"], None).is_some()
    };
    // The grid's second slot is asked before "one", and is empty.
    assert!(!found(&i::SAND, &i::DIRT));
    let slots = [some(&i::DIRT, 1), some(&i::SAND, 1), ItemStack::empty(), ItemStack::empty(), ItemStack::empty(), ItemStack::empty()];
    assert!(find(&layout, kind, &slots, &["many.0", "one"], None).is_some() && find(&layout, kind, &slots, &["one", "many.0"], None).is_none());
}

/// Files of two mods: one adds to the other's kind, one replaces a recipe by one of another kind; and what's wrong is told with its file.
#[test]
fn files_of_other_mods_and_mistakes() {
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.out.mods = vec!["a", "b"];
    reg.owner = "a";
    let kind = reg.recipe_kind("mixing").register();
    reg.recipe_kind("mixing").register();
    reg.recipe_kind("bad").inputs(3..=2).number("type", 1).number("time", 1).number("time", 2).register();
    assert_eq!(std::mem::take(&mut reg.errors).len(), 4);
    let mixing = |from: &str| json!({"type": "a:mixing", "ingredients": [from], "results": [{"id": "minecraft:mud"}]});
    let with = |key: &str, v: Value| {
        let mut j = mixing("minecraft:dirt");
        j[key] = v;
        j
    };
    recipes::apply(&mut reg, &[
        file("a", "data/a/recipe/one.json", mixing("minecraft:dirt")),
        file("a", "data/a/recipe/two.json", mixing("minecraft:clay")),
        file("b", "data/b/recipe/theirs.json", mixing("minecraft:sand")),
        // Another kind instead of vanilla's, and vanilla's instead of a mod's.
        file("b", "data/minecraft/recipe/stick.json", mixing("minecraft:bamboo")),
        file("b", "data/a/recipe/one.json", json!({"type": "minecraft:stonecutting", "ingredient": "minecraft:dirt", "result": {"id": "minecraft:mud"}})),
        file("b", "data/a/recipe/two.json", json!({"fabric:load_conditions": [{"condition": "fabric:all_mods_loaded", "values": ["not_here"]}]})),
        file("a", "data/a/recipe/w1.json", json!({"type": "gone:mixing"})),
        file("a", "data/a/recipe/w2.json", with("tme", json!(3))),
        file("a", "data/a/recipe/w3.json", with("ingredients", json!([]))),
        file("a", "data/a/recipe/w4.json", with("results", json!([{"id": "minecraft:mud", "chance": 1.5}]))),
        file("a", "data/a/recipe/w5.json", with("ingredients", json!([{"id": "minecraft:dirt", "cuont": 3}]))),
        file("a", "data/a/recipe/w6.json", with("results", json!([{"id": "a:mudd"}]))),
        // Fine without the mod it's for.
        file("a", "data/a/recipe/w7.json", json!({"fabric:load_conditions": [{"condition": "fabric:all_mods_loaded", "values": ["gone"]}], "type": "gone:mixing"})),
    ]);
    finish(&mut reg);
    let wrong: Vec<_> = reg.errors.iter().map(|e| e.trim_start_matches("mod `a`: data/a/recipe/").to_owned()).collect();
    for (n, want) in ["no mod here adds the recipe kind \"gone:mixing\"", "unknown field \"tme\"", "\"ingredients\" has 0 entries", "results[0].chance", "ingredients[0]: unknown field \"cuont\"", "results[0].id: \"a:mudd\" is not an item"].iter().enumerate() {
        assert!(wrong[n].starts_with(&format!("w{}.json", n + 1)) && wrong[n].contains(want), "{wrong:?}");
    }
    assert_eq!(wrong.len(), 6);
    let recipes = &reg.out.recipe_kinds[kind.key()];
    assert_eq!(recipes.all.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["b:theirs", "minecraft:stick"]);
    let vanilla = |key: &str| reg.registry.recipes.by_key(&key.parse().unwrap()).is_some();
    assert!(!vanilla("minecraft:stick") && vanilla("a:one") && !vanilla("a:two"));
    let mut tag: Vec<_> = reg.registry.items.get_tag(&kind.tag().parse::<steel_utils::Identifier>().unwrap()).unwrap().iter().map(|i| i.key.path.to_string()).collect();
    tag.sort();
    assert_eq!(tag, ["bamboo", "sand"]);
}

/// hello_wasm's mill makes its own kind's recipe before its other work.
#[test]
fn a_package_finds_and_makes_them_too() {
    use crate::mods::weld_api::hooks::ModRef;
    use crate::mods::weld_api::kept::{KeptStore, run_block_ticks, work_as};
    use crate::mods::weld_api::package::tests::{load_test_package, one_at_a_time};
    use steel_utils::types::UpdateFlags;
    let _serial = one_at_a_time();
    crate::bootstrap::init_globals();
    crate::behavior::init_behaviors();
    crate::block_entity::init_block_entities();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    if !load_test_package(&mut reg) {
        return;
    }
    crate::mods::weld_api::data_and_late_pass(&mut reg, &["hello_wasm"]);
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    publish_too(&reg.out.recipe_kinds);
    let fixture = crate::test_support::fresh_test_world("weld_kinds_package");
    crate::test_support::insert_ready_full_chunk(&fixture.world, steel_utils::ChunkPos::new(0, 0));
    let pos = steel_utils::BlockPos::new(2, 64, 2);
    let mill = steel_registry::REGISTRY.blocks.by_key(&"weld_test_kept:mill".parse().unwrap()).unwrap();
    assert!(fixture.world.set_block(pos, mill.default_state(), UpdateFlags::UPDATE_ALL));
    let store = KeptStore::at(&fixture.world, pos).unwrap();
    use crate::inventory::container::Container as _;
    store.items().lock().set_item(0, some(&i::FLINT, 5));
    for _ in 0..2 {
        work_as(&fixture.world, pos, Some((ModRef::of("hello_wasm"), 0)));
        run_block_ticks(&fixture.world);
    }
    let items = store.items().lock();
    assert_eq!(says(&[items.get_item(0).clone(), items.get_item(1).clone()]), ["flint 1", "gunpowder 2"]);
    drop(items);
    assert_eq!(store.numbers()[1], 25, "the recipe's number");
}

/// The budget of step9l.md §12, in the optimised build: `--include-ignored recipe_timing --nocapture --test-threads=1`.
#[test]
#[ignore = "a measurement"]
fn recipe_timing() {
    crate::bootstrap::init_globals();
    // Two hundred that all take sand, and then something else: the worst there is.
    let others: Vec<String> = steel_registry::REGISTRY.items.iter().map(|(_, item)| item.key.to_string()).filter(|k| k != "minecraft:air" && k != "minecraft:sand").take(200).collect();
    let names: Vec<String> = (0..200).map(|n| format!("r{n}")).collect();
    let list: Vec<(&str, Value)> =
        names.iter().zip(&others).map(|(name, other)| (name.as_str(), json!({"ingredients": ["minecraft:sand", other], "results": [{"id": "minecraft:glass"}]}))).collect();
    let (layout, kind) = made("weld_kinds_time", |k| k.inputs(1..=3).register(), &list);
    let last = steel_registry::REGISTRY.items.by_key(&others[199].parse().unwrap()).unwrap();
    let slots = [ItemStack::empty(), some(&i::SAND, 3), ItemStack::empty(), some(last, 1), ItemStack::empty(), ItemStack::empty()];
    let start = std::time::Instant::now();
    for _ in 0..20_000 {
        assert!(find(&layout, kind, &slots, &["many"], None).is_some());
    }
    println!("a recipe of 200: {:.0} ns", start.elapsed().as_nanos() as f64 / 20_000.0);
    // Two of what all of them take: each is tried.
    let slots = [some(&i::SAND, 3), some(&i::SAND, 1), ItemStack::empty(), ItemStack::empty(), ItemStack::empty(), ItemStack::empty()];
    let start = std::time::Instant::now();
    for _ in 0..2_000 {
        assert!(find(&layout, kind, &slots, &["many"], None).is_none());
    }
    println!("200 recipes that all might: {:.0} ns", start.elapsed().as_nanos() as f64 / 2_000.0);
}
