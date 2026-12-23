//! Item components written as JSON, in recipe results and loot tables (step9g.md): `{"minecraft:trim": {"material": ..,
//! "pattern": ..}, "!minecraft:lore": {}}`. The values go through SteelMC's own readers for saved items, so whatever an
//! item can have, a file can give.

use serde_json::Value;
use simdnbt::owned::{NbtCompound, NbtList, NbtTag};
use steel_registry::data_components::DataComponentPatch;
use steel_registry::{Registry, RegistryExt as _};
use steel_utils::Identifier;

use super::super::sounds::did_you_mean;

/// Reads `components`; names in it are looked up in `registry`, which may still be filling.
pub(crate) fn read(v: &Value, at: &str, registry: &Registry) -> Result<DataComponentPatch, String> {
    let Value::Object(all) = v else { return Err(format!("{at}: must be an object")) };
    let mut patch = DataComponentPatch::new();
    for (key, value) in all {
        let here = format!("{at}.{key}");
        let (removed, name) = key.strip_prefix('!').map_or((false, key.as_str()), |name| (true, name));
        let id: Identifier = name.parse().map_err(|e| format!("{here}: {e}"))?;
        let Some(component) = registry.data_components.by_key(&id).filter(|c| c.is_persistent()) else {
            let hint = did_you_mean(&id.to_string(), (0..registry.data_components.len()).filter_map(|n| registry.data_components.by_id(n)).filter(|c| c.is_persistent()).map(|c| &c.key));
            return Err(format!("{here}: \"{id}\" is not an item component{hint}"));
        };
        let set = steel_registry::weld::while_filling(registry, || {
            if removed {
                return value.as_object().is_some_and(serde_json::Map::is_empty) && patch.remove_raw(id.clone());
            }
            component.read_nbt_owned(&plain(value)).is_some_and(|data| patch.set_raw(id.clone(), data))
        });
        if !set {
            let why = if removed { "a component taken away is written as {}" } else { "it doesn't take this value, or the value names something that isn't there" };
            return Err(format!("{here}: {why}: {value}"));
        }
    }
    Ok(patch)
}

/// JSON as NBT where the reader takes any kind of number: whole ones and fractions apart.
pub(super) fn plain(v: &Value) -> NbtTag {
    match v {
        Value::Null => NbtTag::String("".into()),
        Value::Bool(b) => NbtTag::Byte(i8::from(*b)),
        Value::String(s) => NbtTag::String(s.as_str().into()),
        Value::Number(n) => match n.as_i64() {
            Some(n) => i32::try_from(n).map_or(NbtTag::Long(n), NbtTag::Int),
            None => NbtTag::Double(n.as_f64().unwrap_or(f64::NAN)),
        },
        Value::Array(all) if all.is_empty() => NbtTag::List(NbtList::Empty),
        // A list has one kind: `[1, 0.5]` is fractions.
        Value::Array(all) if all.iter().all(Value::is_number) && all.iter().any(|n| n.as_i64().is_none()) => {
            NbtTag::List(NbtList::from(all.iter().map(|n| NbtTag::Double(n.as_f64().unwrap_or(f64::NAN))).collect::<Vec<_>>()))
        }
        Value::Array(all) => NbtTag::List(NbtList::from(all.iter().map(plain).collect::<Vec<_>>())),
        Value::Object(all) => {
            let mut out = NbtCompound::new();
            for (k, v) in all {
                out.insert(k.as_str(), plain(v));
            }
            NbtTag::Compound(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use steel_registry::REGISTRY;
    use steel_registry::data_components::vanilla_components::{CUSTOM_NAME, ENCHANTMENTS, TRIM};
    use steel_registry::item_stack::ItemStack;

    use super::*;

    #[test]
    fn components_read_as_a_saved_item_does_and_mistakes_are_named() {
        crate::bootstrap::init_globals();
        let good = json!({
            "minecraft:trim": { "material": "minecraft:gold", "pattern": "minecraft:bolt" },
            "minecraft:enchantments": { "minecraft:unbreaking": 2 },
            "custom_name": { "text": "Shiny", "italic": false },
            "minecraft:attribute_modifiers": [{ "type": "minecraft:armor", "id": "a:b", "amount": 1.5, "operation": "add_value" }],
            "minecraft:custom_model_data": { "floats": [1, 0.5] },
            "!minecraft:rarity": {},
        });
        let patch = read(&good, "components", &REGISTRY).unwrap();
        assert_eq!(patch.len(), 6);
        let item = ItemStack::with_count_and_patch(&steel_registry::vanilla_items::IRON_CHESTPLATE, 1, patch);
        assert!(item.get(TRIM).is_some() && item.get(CUSTOM_NAME).is_some() && item.get(ENCHANTMENTS).is_some());
        item.validate_strict().expect("an item the server keeps");
        for (json, want) in [
            (json!([]), "c: must be an object"),
            (json!({ "minecraft:trm": 1 }), "\"minecraft:trm\" is not an item component; did you mean \"minecraft:trim\"?"),
            (json!({ "minecraft:trim": { "material": "minecraft:gould", "pattern": "minecraft:bolt" } }), "c.minecraft:trim: it doesn't take this value"),
            (json!({ "!minecraft:trim": 1 }), "written as {}"),
        ] {
            let why = read(&json, "c", &REGISTRY).unwrap_err();
            assert!(why.contains(want), "{want}: {why}");
        }
    }
}
