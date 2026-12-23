//! Tests for the names other than blocks and items that a saved item can hold (step9g.md, "Names on items"; bugs G11
//! and G16). The table itself is in steel-registry (`weld_names`).
//!
//! The removal tests take vanilla's own names out, so SteelMC can read every item before and after.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;

use serde_json::{Value, json};
use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_registry::item_stack::ItemStack;
use steel_registry::weld_names::{COMPONENTS, Of};
use steel_registry::{REGISTRY, RegistryExt as _};
use steel_utils::Identifier;
use steel_utils::weld::decode_scope;

use super::convert::{WorldDir, convert_file};
use super::removal::{self, FileKind, Names};
use crate::player::player_data::{PersistentPlayerData, PersistentSlot};
use crate::player::player_data_storage::{PlayerDataFile, decode_player_file, encode_player_file};
use crate::test_support::{TestPlayerBuilder, fresh_test_world};

fn tag(v: &Value) -> NbtTag {
    match v {
        Value::Bool(b) => NbtTag::Byte(i8::from(*b)),
        Value::Number(n) => n.as_i64().map_or_else(|| NbtTag::Double(n.as_f64().unwrap()), |i| NbtTag::Int(i32::try_from(i).unwrap())),
        Value::String(s) => NbtTag::String(s.as_str().into()),
        Value::Array(a) if a.is_empty() => NbtTag::List(NbtList::Compound(Vec::new())),
        Value::Array(a) if a[0].is_string() => NbtTag::List(NbtList::String(a.iter().map(|s| s.as_str().unwrap().into()).collect())),
        Value::Array(a) => NbtTag::List(NbtList::Compound(a.iter().map(compound).collect())),
        Value::Object(_) => NbtTag::Compound(compound(v)),
        Value::Null => panic!("no null in NBT"),
    }
}

fn compound(v: &Value) -> NbtCompound {
    NbtCompound::from_values(v.as_object().unwrap().iter().map(|(k, v)| (k.as_str().into(), tag(v))).collect())
}

fn bytes(c: &NbtCompound) -> Vec<u8> {
    let mut out = Vec::new();
    c.write(&mut out);
    out
}

fn owned(bytes: &[u8]) -> NbtCompound {
    simdnbt::owned::read_compound(&mut Cursor::new(bytes)).unwrap()
}

/// SteelMC reads the stack, the way a chunk's or a player's items are read.
fn read(stack: &NbtCompound) -> Option<ItemStack> {
    let bytes = bytes(stack);
    let borrowed = simdnbt::borrow::read_compound(&mut Cursor::new(bytes.as_slice())).unwrap();
    let view: simdnbt::borrow::NbtCompound<'_, '_> = (&borrowed).into();
    ItemStack::from_borrowed_compound(&view)
}

fn sword(components: Value) -> Value {
    json!({ "id": "minecraft:diamond_sword", "count": 1, "components": components })
}

fn names(of: Of, name: &str) -> Names {
    Names { entries: [(of, name.to_owned())].into(), ..Names::default() }
}

/// One component naming `@`: what kind that is, a vanilla name of that kind, the value, and the value with the name
/// taken out (null: the component goes).
fn cases() -> Vec<(&'static str, Of, &'static str, Value, Value)> {
    use Of::*;
    let effect = |id: &str| json!({ "id": id, "duration": 5 });
    let stone = json!({ "blocks": "minecraft:stone" });
    let and = |a: &Value, key: &str, b: Value| {
        let mut a = a.clone();
        a[key] = b;
        a
    };
    let sound = "minecraft:entity.pig.ambient";
    vec![
        ("enchantments", Enchantment, "minecraft:sharpness", json!({ "@": 3, "minecraft:unbreaking": 2 }), json!({ "minecraft:unbreaking": 2 })),
        ("enchantments", Enchantment, "minecraft:sharpness", json!({ "@": 3 }), Value::Null),
        ("stored_enchantments", Enchantment, "minecraft:sharpness", json!({ "@": 3 }), Value::Null),
        (
            "attribute_modifiers",
            Attribute,
            "minecraft:armor",
            json!([
                { "type": "@", "id": "a:b", "amount": 1.5, "operation": "add_value" },
                { "type": "minecraft:luck", "id": "a:b", "amount": 1.5, "operation": "add_value" }
            ]),
            json!([{ "type": "minecraft:luck", "id": "a:b", "amount": 1.5, "operation": "add_value" }]),
        ),
        ("attribute_modifiers", Attribute, "minecraft:armor", json!([{ "type": "@", "id": "a:b", "amount": 1.5, "operation": "add_value" }]), json!([])),
        (
            "banner_patterns",
            BannerPattern,
            "minecraft:creeper",
            json!([{ "pattern": "@", "color": "red" }, { "pattern": "minecraft:skull", "color": "white" }]),
            json!([{ "pattern": "minecraft:skull", "color": "white" }]),
        ),
        ("entity_data", EntityType, "minecraft:cow", json!({ "id": "@", "Health": 5.5 }), Value::Null),
        (
            "entity_data",
            EntityType,
            "minecraft:cow",
            json!({ "id": "minecraft:pig", "Passengers": [{ "id": "minecraft:bat" }, { "id": "@" }] }),
            json!({ "id": "minecraft:pig", "Passengers": [{ "id": "minecraft:bat" }] }),
        ),
        (
            "bees",
            EntityType,
            "minecraft:cow",
            json!([
                { "entity_data": { "id": "@" }, "ticks_in_hive": 1, "min_ticks_in_hive": 2 },
                { "entity_data": { "id": "minecraft:bee" }, "ticks_in_hive": 1, "min_ticks_in_hive": 2 }
            ]),
            json!([{ "entity_data": { "id": "minecraft:bee" }, "ticks_in_hive": 1, "min_ticks_in_hive": 2 }]),
        ),
        ("suspicious_stew_effects", Effect, "minecraft:speed", json!([effect("@"), effect("minecraft:luck")]), json!([effect("minecraft:luck")])),
        ("potion_contents", Potion, "minecraft:swiftness", json!("@"), Value::Null),
        ("potion_contents", Potion, "minecraft:swiftness", json!({ "potion": "@", "custom_color": 5 }), json!({ "custom_color": 5 })),
        ("potion_contents", Effect, "minecraft:speed", json!({ "custom_effects": [effect("@")] }), Value::Null),
        (
            "potion_contents",
            Effect,
            "minecraft:speed",
            json!({ "custom_effects": [{ "id": "minecraft:luck", "duration": 5, "hidden_effect": { "id": "@", "duration": 9 } }] }),
            json!({ "custom_effects": [effect("minecraft:luck")] }),
        ),
        ("consumable", Sound, sound, json!({ "sound": "@", "consume_seconds": 2.5 }), json!({ "consume_seconds": 2.5 })),
        (
            "consumable",
            Effect,
            "minecraft:speed",
            json!({ "on_consume_effects": [
                { "type": "minecraft:apply_effects", "effects": [effect("@")] },
                { "type": "minecraft:remove_effects", "effects": ["@", "minecraft:luck"] },
                { "type": "minecraft:remove_effects", "effects": "@" }
            ] }),
            json!({ "on_consume_effects": [{ "type": "minecraft:remove_effects", "effects": ["minecraft:luck"] }] }),
        ),
        ("consumable", Sound, sound, json!({ "on_consume_effects": [{ "type": "minecraft:play_sound", "sound": "@" }] }), json!({})),
        (
            "death_protection",
            Effect,
            "minecraft:speed",
            json!({ "death_effects": [{ "type": "minecraft:clear_all_effects" }, { "type": "minecraft:apply_effects", "effects": [effect("@")] }] }),
            json!({ "death_effects": [{ "type": "minecraft:clear_all_effects" }] }),
        ),
        ("damage_resistant", DamageType, "minecraft:cactus", json!({ "types": ["@", "minecraft:lava"] }), json!({ "types": ["minecraft:lava"] })),
        ("damage_resistant", DamageType, "minecraft:cactus", json!({ "types": "@" }), Value::Null),
        (
            "blocks_attacks",
            DamageType,
            "minecraft:cactus",
            json!({ "damage_reductions": [{ "type": "@", "base": 0.5, "factor": 1.5 }], "bypassed_by": "@" }),
            json!({ "damage_reductions": [] }),
        ),
        ("blocks_attacks", Sound, sound, json!({ "block_sound": "@", "disabled_sound": "@" }), json!({})),
        ("damage_type", DamageType, "minecraft:cactus", json!("@"), Value::Null),
        ("provides_banner_patterns", BannerPattern, "minecraft:creeper", json!(["@", "minecraft:skull"]), json!(["minecraft:skull"])),
        ("provides_trim_material", TrimMaterial, "minecraft:gold", json!("@"), Value::Null),
        ("jukebox_playable", Song, "minecraft:cat", json!("@"), Value::Null),
        ("break_sound", Sound, sound, json!("@"), Value::Null),
        ("trim", TrimMaterial, "minecraft:gold", json!({ "material": "@", "pattern": "minecraft:sentry" }), Value::Null),
        ("trim", TrimPattern, "minecraft:sentry", json!({ "material": "minecraft:gold", "pattern": "@" }), Value::Null),
        ("instrument", Sound, sound, json!({ "sound_event": "@", "use_duration": 1.5, "range": 5.5, "description": "Horn" }), Value::Null),
        ("equippable", Sound, sound, json!({ "slot": "head", "equip_sound": "@", "shearing_sound": "@" }), json!({ "slot": "head" })),
        ("kinetic_weapon", Sound, sound, json!({ "sound": "@", "hit_sound": "@" }), json!({})),
        ("piercing_weapon", Sound, sound, json!({ "sound": "@" }), json!({})),
        (
            "can_break",
            Enchantment,
            "minecraft:sharpness",
            and(&stone, "predicates", json!({ "minecraft:enchantments": [{ "enchantments": "@" }] })),
            Value::Null,
        ),
        (
            "can_place_on",
            Attribute,
            "minecraft:armor",
            json!([and(&stone, "predicates", json!({ "minecraft:attribute_modifiers": { "modifiers": { "contains": [{ "attribute": "@" }] } } })), stone]),
            json!([stone]),
        ),
        ("can_place_on", Song, "minecraft:cat", json!([and(&stone, "components", json!({ "minecraft:jukebox_playable": "@" })), stone]), json!([stone])),
    ]
}

fn put(value: &Value, name: &str) -> Value {
    serde_json::from_str(&value.to_string().replace('@', name)).unwrap()
}

/// G11: every component in the table loses the name and nothing else, and the item still reads.
#[test]
fn a_removed_name_leaves_every_component() {
    crate::bootstrap::init_globals();
    let covered: std::collections::BTreeSet<String> = cases().iter().map(|c| format!("minecraft:{}", c.0)).collect();
    assert_eq!(covered, COMPONENTS.iter().map(|c| (*c).to_owned()).collect(), "every component of the table is tried");
    let mut wrong = Vec::new();
    for (component, of, name, value, want) in cases() {
        let key = format!("minecraft:{component}");
        let with = |v: &Value| if v.is_null() { sword(json!({ "minecraft:damage": 7 })) } else { sword(json!({ "minecraft:damage": 7, (key.as_str()): v })) };
        let before = compound(&with(&put(&value, name)));
        let want = compound(&with(&want));
        if read(&before).is_none() {
            wrong.push(format!("{component}: SteelMC can't read the item this test starts from: {value}"));
            continue;
        }
        let mut found = BTreeMap::new();
        removal::walk_compound(&before, &names(of, name), &mut found);
        if !found.contains_key(name) {
            wrong.push(format!("{component}: the scan doesn't see {name}"));
        }
        let mut after = before.clone();
        super::convert::clean_for_tests(&mut after, &names(of, name));
        let mut left = BTreeMap::new();
        removal::walk_compound(&after, &names(of, name), &mut left);
        if !left.is_empty() {
            wrong.push(format!("{component}: still names {left:?}"));
        }
        match (read(&after), read(&want)) {
            (Some(a), Some(b)) if ItemStack::matches(&a, &b) => {}
            (a, b) => wrong.push(format!("{component}: became {a:?}, not {b:?}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Starting without the mod: a name SteelMC doesn't know is noted while a chunk loads (so the chunk stays on disk), and
/// a known one isn't.
#[test]
fn an_unknown_name_is_noted_in_every_component() {
    crate::bootstrap::init_globals();
    let mut wrong = Vec::new();
    for (component, of, name, value, _) in cases() {
        let noted = |name: &str| {
            let key = format!("minecraft:{component}");
            let stack = compound(&sword(json!({ (key): put(&value, name) })));
            decode_scope::open();
            let read = read(&stack);
            (read.is_some(), decode_scope::close())
        };
        let (reads, notes) = noted("gone:thing");
        if !notes.iter().any(|n| *n == format!("{} gone:thing", of.word())) {
            wrong.push(format!("{component}: reads: {reads}, noted {notes:?}"));
        }
        let (_, notes) = noted(name);
        if !notes.is_empty() {
            wrong.push(format!("{component}: {name} is known, but noted {notes:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The components that name nothing a mod can add through Weld. A new one in SteelMC is in neither list, and this test
/// says so: look at what it saves, then put it in the table (`weld_names::COMPONENTS`) or here.
const NAME_NOTHING: &str = "additional_trade_cost attack_animation attack_range axolotl/variant base_color block_entity_data block_state \
    block_transformer brewing_fuel bucket_entity_data bundle_contents cat/collar cat/sound_variant cat/variant charged_projectiles \
    chicken/sound_variant chicken/variant compostable container container_loot cooking_fuel cow/sound_variant cow/variant creative_slot_lock \
    cushion/color custom_data custom_model_data custom_name damage debug_stick_state dye dyed_color enchantable enchantment_glint_override \
    firework_explosion fireworks food fox/variant frog/variant glider horse/variant interact_animation intangible_projectile item_model \
    item_name llama/variant lock lodestone_tracker lore map_color map_decorations map_id map_post_processing max_damage max_stack_size \
    minimum_attack_charge mob_visibility mooshroom/variant note_block_sound ominous_bottle_amplifier painting/variant parrot/variant pig/sound_variant \
    pig/variant pot_decorations potion_duration_scale profile provides_pottery_pattern rabbit/variant rarity recipes repair_cost repairable \
    salmon/size sheep/color shulker/color sign_text_back sign_text_front sulfur_cube_content swing_animation tool tooltip_display tooltip_style \
    tropical_fish/base_color tropical_fish/pattern tropical_fish/pattern_color unbreakable use_cooldown use_effects use_remainder villager/variant \
    villager_food waxed weapon wolf/collar wolf/sound_variant wolf/variant writable_book_content written_book_content zombie_nautilus/variant";

#[test]
fn every_component_was_looked_at() {
    crate::bootstrap::init_globals();
    let known: Vec<String> = NAME_NOTHING.split_whitespace().map(|n| format!("minecraft:{n}")).collect();
    let new: Vec<String> = (0..)
        .map_while(|id| REGISTRY.data_components.get_key_by_id(id))
        .map(ToString::to_string)
        .filter(|k| !COMPONENTS.contains(&k.as_str()) && !known.contains(k))
        .collect();
    assert!(new.is_empty(), "components nobody looked at for names: {new:?}");
}

/// The whole way through a player's file: an enchanted sword in a shulker box in the ender chest, one in the inventory.
#[test]
fn a_players_file_loses_a_removed_enchantment() {
    let fixture = fresh_test_world("names_player");
    let player = TestPlayerBuilder::new(Arc::clone(&fixture.world), "Names", 4321).build();
    let enchanted = sword(json!({ "minecraft:enchantments": { "minecraft:sharpness": 3, "minecraft:unbreaking": 1 } }));
    let shulker = json!({ "id": "minecraft:shulker_box", "count": 1, "components": { "minecraft:container": [{ "slot": 0, "item": enchanted }] } });
    let slot = |v: &Value| PersistentSlot { slot: 0, item: read(&compound(v)).expect("SteelMC reads it") };
    let mut data = PersistentPlayerData::from_player(&player);
    data.inventory = vec![slot(&enchanted)];
    data.ender_items = vec![slot(&shulker)];
    let file = PlayerDataFile::from_persistent(&data).unwrap();
    let dir = std::env::temp_dir().join(format!("weld-names-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("player");
    std::fs::write(&path, encode_player_file(&file).unwrap()).unwrap();
    let no_worlds: [WorldDir; 0] = [];
    let done = convert_file(&path, FileKind::PlayerData, &no_worlds, &names(Of::Enchantment, "minecraft:sharpness")).unwrap();
    assert_eq!(done.removed["minecraft:sharpness"], 2);
    let after = decode_player_file(&std::fs::read(&done.new).unwrap()).unwrap();
    let plain = sword(json!({ "minecraft:enchantments": { "minecraft:unbreaking": 1 } }));
    let shulker = json!({ "id": "minecraft:shulker_box", "count": 1, "components": { "minecraft:container": [{ "slot": 0, "item": plain }] } });
    let same = |saved: &[u8], want: &Value| ItemStack::matches(&read(&owned(saved)).unwrap(), &read(&compound(want)).unwrap());
    assert!(same(&after.inventory[0].item_nbt, &plain) && same(&after.ender_items[0].item_nbt, &shulker));
    let _ = std::fs::remove_dir_all(dir);
}

/// G16, for the kinds mods can add so far: an old name reads as the new one, and is saved as that.
#[test]
fn an_old_name_becomes_the_new_one() {
    crate::bootstrap::init_globals();
    let id = |s: &str| s.parse::<Identifier>().unwrap();
    assert_eq!(REGISTRY.attributes.by_key(&id("weld_test:old_weight")).unwrap().key, id("weld_test:weight"));
    let item = |attribute: &str, sound: &str| {
        compound(&sword(json!({
            "minecraft:attribute_modifiers": [{ "type": attribute, "id": "a:b", "amount": 1.5, "operation": "add_value" }],
            "minecraft:break_sound": sound,
        })))
    };
    let old = read(&item("weld_test:old_weight", "weld_test:old_thud")).expect("old names read");
    let new = read(&item("weld_test:weight", "weld_test:thud")).unwrap();
    assert!(ItemStack::matches(&old, &new));
    let saved = format!("{:?}", old.to_nbt_tag_ref());
    assert!(saved.contains("weld_test:weight") && saved.contains("weld_test:thud") && !saved.contains("old_"), "{saved}");
}
