use std::sync::Arc;

use steel_registry::item_stack::ItemStack;
use steel_registry::{REGISTRY, Registry, TaggedRegistryExt as _, vanilla_blocks as v, vanilla_items};
use steel_utils::types::GameType;

use super::*;
use crate::behavior::ITEM_BEHAVIORS;
use crate::entity::{LivingEntity as _, LivingEntityRef, SharedEntity};
use crate::mods::weld_api::asking::tests::field;
use crate::mods::weld_api::worn_code::tests::{hand, in_hand};

fn own(name: &str) -> ItemRef {
    REGISTRY.items.by_key(&format!("example_gems:{name}").parse().unwrap()).unwrap()
}

fn amounts(item: ItemRef) -> Vec<(String, f64)> {
    item.components.get(ATTRIBUTE_MODIFIERS).unwrap().modifiers.iter().map(|m| (m.attribute.key.path.to_string(), m.amount)).collect()
}

/// A mod's items, with nothing published; the mistakes.
fn mistakes(f: impl FnOnce(&mut Registrar<'_>)) -> Vec<String> {
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "weld_gear";
    f(&mut reg);
    reg.errors.iter().map(|e| e.trim_start_matches("mod `weld_gear`: ").to_owned()).collect()
}

/// Example Gems' set is vanilla's diamond with its changes, in the tags that enchanting and trims go by.
#[test]
fn a_set_is_vanillas_with_its_changes() {
    crate::bootstrap::init_globals();
    let (sword, axe, helmet, boots) = (own("ruby_sword"), own("ruby_axe"), own("ruby_helmet"), own("ruby_boots"));
    assert_eq!(sword.components.get(MAX_DAMAGE), vanilla_items::DIAMOND_SWORD.components.get(MAX_DAMAGE));
    let near = |a: Vec<(String, f64)>, b: &[(&str, f64)]| a.len() == b.len() && a.iter().zip(b).all(|((n, x), (m, y))| n == m && (x - y).abs() < 1e-6);
    assert!(near(amounts(sword), &[("attack_damage", 7.0), ("attack_speed", -2.4)]), "{:?}", amounts(sword));
    assert!(near(amounts(helmet), &[("armor", 3.0), ("armor_toughness", 3.0)]), "{:?}", amounts(helmet));
    assert_eq!(helmet.components.get(EQUIPPABLE).unwrap().asset_id.unwrap().to_string(), "example_gems:ruby");
    let ruby = ItemStack::new(own("ruby"));
    for item in [sword, axe, helmet, boots] {
        assert!(item.components.get(REPAIRABLE).unwrap().is_valid_repair_item(&ruby), "{}", item.key);
        assert!(!item.components.get(REPAIRABLE).unwrap().is_valid_repair_item(&ItemStack::new(&vanilla_items::DIAMOND)));
    }
    let tagged = |tag: &str, item: ItemRef| REGISTRY.items.get_tag(&tag.parse::<Identifier>().unwrap()).unwrap().iter().any(|i| i.key == item.key);
    assert!(tagged("minecraft:swords", sword));
    assert!(tagged("minecraft:enchantable/mining", axe) && tagged("minecraft:enchantable/durability", axe) && tagged("minecraft:trimmable_armor", helmet) && !tagged("minecraft:head_armor", boots));
    // Its recipes are vanilla's shapes.
    for name in ["ruby_sword", "ruby_axe", "ruby_helmet", "ruby_boots"] {
        assert!(REGISTRY.recipes.by_key(&format!("example_gems:{name}").parse().unwrap()).is_some(), "{name}");
    }
    let set = |name: &str| own(name).components.get(TOOL).unwrap();
    let mines = |name: &str, block: steel_registry::blocks::BlockRef| {
        let rules = set(name).rules;
        rules.iter().find(|r| r.matches_block(block.default_state()) && r.speed.is_some()).and_then(|r| r.speed)
    };
    // The shovel digs hay and leaves as a hoe does.
    assert_eq!((mines("ruby_shovel", &v::DIRT), mines("ruby_shovel", &v::HAY_BLOCK), mines("ruby_axe", &v::HAY_BLOCK)), (Some(9.0), Some(9.0), None));
}

/// SteelMC goes by the components: the pie is eaten by somebody who isn't hungry, takes its time, gives its effect and leaves its bowl.
#[test]
fn a_pie_is_eaten_with_all_it_does() {
    let (t, player) = field("weld_gear_pie");
    player.set_game_mode(GameType::Survival);
    let pie = own("ruby_pie");
    let eaten = pie.components.get(CONSUMABLE).unwrap();
    assert_eq!((eaten.consume_ticks(), eaten.animation(), pie.components.get(FOOD).unwrap().can_always_eat()), (20, ItemUseAnimation::Eat, true));
    in_hand(&player, ItemStack::new(pie));
    let (stack, eater) = (ItemStack::new(pie), Arc::clone(&player) as SharedEntity);
    let left = ITEM_BEHAVIORS.get_behavior(pie).finish_using(&mut stack.clone(), &t.world, LivingEntityRef::new(&eater).unwrap());
    in_hand(&player, left);
    assert_eq!(hand(&player), ("bowl".to_owned(), 1));
    assert!(player.has_mob_effect(REGISTRY.mob_effects.by_key(&Identifier::vanilla_static("regeneration")).unwrap()));
}

#[test]
fn mistakes_name_the_word() {
    let wrong = mistakes(|reg| {
        reg.item("a").gear(Gear::Pickaxe, Tier::Iron).copy_of("minecraft:stick").register();
        reg.item("b").copy_of("minecraft:stick").tool_speed(3.0).register();
        reg.item("c").gear(Gear::Sword, Tier::Iron).also_tool(Tool::Axe).register();
        reg.item("d").gear(Gear::Axe, Tier::Iron).protection(2.0).register();
        reg.item("e").gear(Gear::Axe, Tier::Iron).made_of("minecraft:irn_ingot").register();
        reg.item("f").copy_of("minecraft:stick").repaired_with("minecraft:stick").register();
        reg.item("g").copy_of("minecraft:stick").made_of("minecraft:stick").durability(3).register();
        reg.item("h").copy_of("minecraft:stick").worn_texture("x").register();
        reg.item("i").copy_of("minecraft:stick").always_edible().register();
        reg.item("j").copy_of("minecraft:stick").effect("minecraft:speed", 20, 1, 1.0).register();
        reg.item("k").copy_of("minecraft:bread").effect("minecraft:sped", 20, 1, 1.0).register();
        reg.item("l").copy_of("minecraft:bread").effect("minecraft:speed", 20, 0, 1.0).register();
        reg.item("m").copy_of("minecraft:bread").effect("minecraft:speed", 20, 1, 2.0).register();
        reg.item("n").copy_of("minecraft:stick").leaves("minecraft:bowl").register();
        // These are fine.
        reg.item("o").copy_of("minecraft:stick").drunk().effect("minecraft:speed", 20, 1, 1.0).leaves("weld_gear:n0").eaten_in(0).register();
    });
    let want = [
        "both `copy_of` and `gear`", "tool_speed: it's no tool", "also_tool: it mines nothing by itself", "protection: only for armour", "\"minecraft:irn_ingot\" is not an item yet; did you mean \"minecraft:iron_ingot\"",
        "repaired_with: it doesn't wear out", "made_of: which recipe?", "worn_texture: only for armour", "always_edible: it's no food", "eaten_in and effect: it's not eaten", "did you mean \"minecraft:speed\"",
        "its level must be 1 to 256", "its chance must be 0.0 to 1.0", "leaves: it's not eaten", "leaves: \"weld_gear:n0\" is not an item yet",
    ];
    for (i, want) in want.iter().enumerate() {
        assert!(wrong.get(i).is_some_and(|w| w.starts_with(&format!("item \"weld_gear:{}\"", char::from(b'a' + i as u8))) && w.contains(want)), "{want}: {wrong:#?}");
    }
    assert_eq!(wrong.len(), want.len());
}

/// A medicine with no food in it, drunk at once, and what the bundle makes for pictures alone.
#[test]
fn a_medicine_and_the_made_files() {
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "weld_gear";
    let cup = reg.item("cup").copy_of("minecraft:stick").register();
    reg.item("tea").copy_of("minecraft:stick").drunk().eaten_in(0).effect("minecraft:speed", 20, 2, 0.5).leaves("weld_gear:cup").register();
    let set = reg.gear_set("tin", Tier::Stone, "weld_gear:cup", &Gear::ARMOR, |gear, item| if gear == Gear::Boots { item.worn_texture("minecraft:gold") } else { item });
    reg.item("tin_pickaxe").gear(Gear::Pickaxe, Tier::Stone).made_of("#minecraft:planks").register();
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    assert!(cup.0.is_some() && set.item(Gear::Boots).is_some() && set.item(Gear::Axe).is_none() && set.items().count() == 4);
    let tea = reg.registry.items.by_key(&"weld_gear:tea".parse().unwrap()).unwrap();
    let drunk = tea.components.get(CONSUMABLE).unwrap();
    assert_eq!((drunk.consume_ticks(), drunk.animation(), drunk.on_consume_effects().len()), (0, ItemUseAnimation::Drink, 1));
    let mut data = vec![DataFile { owner: "weld_gear", path: "data/weld_gear/recipe/tin_boots.json".into(), bytes: Cow::Borrowed(b"{}"), lenient: false }];
    recipes(&reg.out, &mut data);
    let made = |name: &str| data.iter().find(|f| f.path.ends_with(name)).map(|f| String::from_utf8_lossy(&f.bytes).into_owned()).unwrap();
    assert_eq!((data.len(), made("tin_boots.json").as_str()), (5, "{}"), "the mod's own file wins");
    assert!(made("tin_pickaxe.json").contains("minecraft:stick") && made("tin_pickaxe.json").contains("#minecraft:planks") && !made("tin_helmet.json").contains("minecraft:stick"));
    let png = |p: &str| (format!("assets/weld_gear/textures/{p}.png"), Vec::new());
    let mut files = BTreeMap::from([png("item/tin_pickaxe"), png("item/tin_helmet"), png("entity/equipment/humanoid/tin")]);
    add_files(&reg.out, &mut files);
    let file = |p: &str| files.get(&format!("assets/weld_gear/{p}.json")).map(|b| String::from_utf8_lossy(b).into_owned());
    assert!(file("models/item/tin_pickaxe").unwrap().contains("item/handheld") && file("models/item/tin_helmet").unwrap().contains("item/generated"));
    assert_eq!(file("equipment/tin").unwrap(), r#"{"layers":{"humanoid":[{"texture":"weld_gear:tin"}]}}"#);
    assert!(file("items/tin_boots").is_none() && file("items/tin_helmet").is_some());
    let assets: Vec<(&str, &[u8])> = files.keys().filter(|k| k.ends_with(".png")).map(|k| (k.as_str(), &[][..])).collect();
    let told = warnings(&reg.out, &assets);
    assert!(told.len() == 1 && told[0].contains("tin_leggings") && told[0].contains("humanoid_leggings/tin.png"), "{told:?}");
}

/// A package's words arrive as a woven mod's.
#[test]
fn a_package_says_the_same() {
    use crate::mods::weld_api::package::tests::{load_test_package, one_at_a_time};
    let _serial = one_at_a_time();
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let mut reg = Registrar::new(&mut registry);
    if !load_test_package(&mut reg) {
        return;
    }
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let item = |name: &str| reg.registry.items.by_key(&format!("hello_wasm:{name}").parse().unwrap()).unwrap();
    let (pickaxe, boots, tea) = (item("tin_pickaxe"), item("tin_boots"), item("tin_tea"));
    let rules = pickaxe.components.get(TOOL).unwrap().rules;
    assert_eq!((rules.len(), rules[1].speed, rules[2].speed, pickaxe.components.get(ENCHANTABLE).unwrap().value()), (3, Some(7.0), Some(7.0), 20));
    let near = |a: Vec<(String, f64)>, b: &[(&str, f64)]| a.len() == b.len() && a.iter().zip(b).all(|((n, x), (m, y))| n == m && (x - y).abs() < 1e-6);
    assert!(near(amounts(pickaxe), &[("attack_damage", 2.0), ("attack_speed", -2.5)]), "{:?}", amounts(pickaxe));
    assert!(near(amounts(boots), &[("armor", 2.5), ("armor_toughness", 1.0), ("knockback_resistance", 0.25)]), "{:?}", amounts(boots));
    let drunk = tea.components.get(CONSUMABLE).unwrap();
    assert_eq!((drunk.consume_ticks(), drunk.animation(), drunk.on_consume_effects().len(), tea.components.get(USE_REMAINDER).is_some()), (10, ItemUseAnimation::Drink, 1, true));
    let changed = &reg.out.client.iter().find(|e| e.id == boots.key).unwrap().components;
    assert_eq!(changed.iter().map(|k| &*k.path).collect::<Vec<_>>(), ["attribute_modifiers", "equippable", "repairable"]);
}
