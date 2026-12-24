//! Registry entries from mods' data files (step9g.md, "The data files"): `data/<mod>/damage_type/<name>.json` and
//! `data/<mod>/enchantment/<name>.json` (read by `enchantments`), in vanilla 26.3's formats; trims, songs and banner
//! patterns in `decor`.
//!
//! They're read after every mod registered, as they name sounds, effects and attributes, and before the tags, which
//! name them. Nothing goes to Weld Client: the server sends these registries to every game at login.

use std::collections::BTreeMap;

use serde_json::Value;
use simdnbt::owned::NbtTag;
use steel_protocol::packets::config::CRegistryData;
use steel_registry::damage_type::{DamageEffects, DamageScaling, DamageType, DeathMessageType};
use steel_registry::weld_names::Of;
use steel_registry::{Registry, RegistryExt as _};
use steel_utils::Identifier;

use super::super::Registrar;
use super::{DataFile, conditions, enchantments, loot, tags};

/// What the files gave, kept with what registration produced.
#[derive(Debug, Default)]
pub struct FromFiles {
    /// What clients get for an entry, where the file itself is sent: `(registry's folder, entry, data)`.
    nbt: Vec<(&'static str, Identifier, NbtTag)>,
    /// Names made up for entries whose mod gave none: `(mod, text key, text)`.
    pub(super) texts: Vec<(&'static str, String, String)>,
    /// The death message each new damage type needs: `(mod, damage type, text key)`.
    deaths: Vec<(&'static str, Identifier, String)>,
    /// The pictures trims and banner patterns need, and the trim patterns' own, for the file beside them.
    pub(super) pictures: Vec<super::decor::Pictures>,
    pub(super) trims: Vec<Identifier>,
}

impl FromFiles {
    /// What players get for an entry of a registry, in place of what SteelMC would send.
    pub(crate) fn send(&mut self, folder: &'static str, key: Identifier, data: NbtTag) {
        self.nbt.push((folder, key, data));
    }

    /// A name for something the mod may have named itself, in its language file.
    pub(crate) fn add_text(&mut self, owner: &'static str, key: String, text: String) {
        self.texts.push((owner, key, text));
    }
}

/// The folders read here, in reading order: enchantments name damage types.
const FOLDERS: &[(&str, Of)] = &[
    ("damage_type", Of::DamageType),
    ("trim_material", Of::TrimMaterial),
    ("trim_pattern", Of::TrimPattern),
    ("jukebox_song", Of::Song),
    ("banner_pattern", Of::BannerPattern),
    ("enchantment", Of::Enchantment),
];

/// The registry a data folder adds to.
pub(super) fn of_folder(folder: &str) -> Option<Of> {
    FOLDERS.iter().find(|(f, _)| *f == folder).map(|(_, of)| *of)
}

/// The data folder of a registry, where it has one.
pub(crate) fn folder_of(of: Of) -> Option<&'static str> {
    FOLDERS.iter().find(|(_, o)| *o == of).map(|(folder, _)| *folder)
}

/// Reads the files into the registries, with the tags they need.
pub(crate) fn apply(reg: &mut Registrar<'_>, files: &[DataFile]) {
    let mods: Vec<&str> = reg.out.mods.clone();
    let mut replaced: BTreeMap<String, &'static str> = BTreeMap::new();
    for (_, of) in FOLDERS {
        for f in files {
            let Ok(super::Kind::Entry { of: kind, key }) = super::classify(&f.path) else { continue };
            if kind != *of {
                continue;
            }
            let key: Identifier = key.parse().expect("classify checked it");
            match one(reg, &mods, f, *of, &key, &mut replaced) {
                Ok(()) => {}
                Err(why) if f.lenient => log::warn!("[Weld API] mod `{}`: {}: {why} (skipped: the package predates data files)", f.owner, f.path),
                Err(why) => reg.errors.push(format!("mod `{}`: {}: {why}", f.owner, f.path)),
            }
        }
    }
    reg.after_files();
}

fn one(reg: &mut Registrar<'_>, mods: &[&str], f: &DataFile, of: Of, key: &Identifier, replaced: &mut BTreeMap<String, &'static str>) -> Result<(), String> {
    let json: Value = serde_json::from_slice(&f.bytes).map_err(|e| format!("not valid JSON: {e}"))?;
    let Value::Object(map) = &json else { return Err("must be a JSON object".into()) };
    let mut ctx = conditions::Ctx { mods, registry: &*reg.registry, tags_ready: false, warnings: Vec::new() };
    let met = conditions::met(map, &mut ctx);
    for w in ctx.warnings {
        log::warn!("[Weld API] mod `{}`: {}: {w}", f.owner, f.path);
    }
    if !met {
        log::info!("[Weld API] mod `{}`: {}: skipped, its load conditions aren't met", f.owner, f.path);
        return Ok(());
    }
    let there = of.registered(reg.registry, key);
    let own = key.namespace == f.owner;
    if of == Of::DamageType {
        if !own {
            return Err(format!("a damage type goes under the mod's own name (data/{}/damage_type/); SteelMC's code uses its own ones, so changing them wouldn't do anything", f.owner));
        }
        let kind = damage_type(key, &json)?;
        reg.out.data.deaths.push((f.owner, key.clone(), format!("death.attack.{}", kind.message_id)));
        reg.registry.damage_types.register(Box::leak(Box::new(kind)));
        reg.out.entries.push((of, key.clone()));
        return Ok(());
    }
    if of != Of::Enchantment {
        if !own {
            let (word, folder) = (of.word(), folder_of(of).unwrap_or_default());
            return Err(format!("a {word} goes under the mod's own name (data/{}/{folder}/); SteelMC's items hold its own ones, so changing them wouldn't do everything", f.owner));
        }
        // An item named it already, and its file was read then.
        return if there { Ok(()) } else { super::decor::make(reg, f.owner, of, key, map) };
    }
    if !own && !there {
        return Err(format!("there's no enchantment \"{key}\" to replace (the mod's own go under data/{}/enchantment/)", f.owner));
    }
    if there && let Some(first) = replaced.get(&key.to_string()) {
        return Err(format!("enchantment \"{key}\" is replaced by mods `{first}` and `{}`; only one may", f.owner));
    }
    let read = enchantments::read(key, &json, reg.registry)?;
    if !read.cannot.is_empty() {
        let list = read.cannot.iter().map(|w| format!("\n      {w}")).collect::<String>();
        return Err(format!("this enchantment has parts that wouldn't work:{list}\n      Take them out, and do that part in code: `reg.enchantment_code(\"{key}\")` with `.every(..)`, `.on_hit(..)` or `.on_block_broken(..)`"));
    }
    let whose = format!("mod `{}`: {}", f.owner, f.path);
    for (folder, tag) in read.tags {
        reg.tags.need(folder, tag.clone(), format!("{whose}: {folder} tag \"#{tag}\" doesn't exist"));
    }
    for (folder, tag, names) in read.made {
        let values = names.iter().map(tags::Entry::id).collect();
        reg.tags.add(folder, tag, tags::Source { owner: f.owner, file: Some(f.path.clone()), replace: false, values });
    }
    let key_text = enchantments::text_key(key);
    let says = json.get("description").is_none() || json.pointer("/description/translate").and_then(Value::as_str) == Some(&key_text);
    if own && says {
        reg.out.data.texts.push((f.owner, key_text, super::super::title_case(&key.path)));
    }
    let entry: &'static _ = Box::leak(Box::new(read.enchantment));
    if there {
        replaced.insert(key.to_string(), f.owner);
        reg.out.data.nbt.retain(|(folder, k, _)| *folder != "enchantment" || k != key);
        steel_registry::weld::replace_enchantment(reg.registry, entry);
    } else {
        reg.registry.enchantments.register(entry);
        reg.out.entries.push((of, key.clone()));
    }
    reg.out.data.nbt.push(("enchantment", key.clone(), read.nbt));
    Ok(())
}

fn damage_type(key: &Identifier, json: &Value) -> Result<DamageType, String> {
    let mut o = loot::obj(json, "")?;
    let message_id = o.text("message_id")?.ok_or("message_id: missing")?;
    let scaling = match o.text("scaling")?.ok_or("scaling: missing")? {
        "always" => DamageScaling::Always,
        "never" => DamageScaling::Never,
        "when_caused_by_living_non_player" => DamageScaling::WhenCausedByLivingNonPlayer,
        other => return Err(format!("scaling: \"{other}\" is not always, never or when_caused_by_living_non_player")),
    };
    let exhaustion = o.float("exhaustion")?;
    let effects = match o.text("effects")?.unwrap_or("hurt") {
        "hurt" => DamageEffects::Hurt,
        "thorns" => DamageEffects::Thorns,
        "drowning" => DamageEffects::Drowning,
        "burning" => DamageEffects::Burning,
        "poking" => DamageEffects::Poking,
        "freezing" => DamageEffects::Freezing,
        other => return Err(format!("effects: \"{other}\" is not hurt, thorns, drowning, burning, poking or freezing")),
    };
    let death_message_type = match o.text("death_message_type")?.unwrap_or("default") {
        "default" => DeathMessageType::Default,
        "fall_variants" => DeathMessageType::FallVariants,
        "intentional_game_design" => DeathMessageType::IntentionalGameDesign,
        other => return Err(format!("death_message_type: \"{other}\" is not default, fall_variants or intentional_game_design")),
    };
    o.done()?;
    Ok(DamageType { key: key.clone(), message_id: message_id.to_owned().leak(), scaling, exhaustion, effects, death_message_type })
}

/// The bundle's texts: names for what the mods named nowhere.
pub(crate) fn add_files(from: &FromFiles, files: &mut BTreeMap<String, Vec<u8>>) {
    for (owner, key, text) in &from.texts {
        super::super::sounds::add_texts(files, owner, [(key.clone(), text.clone())]);
    }
    super::decor::add_files(&from.trims, files);
}

/// Damage types whose death message no language file has: players would read the key.
pub fn warnings(from: &FromFiles, registry: &Registry, assets: &[(&str, &[u8])]) -> Vec<String> {
    let (mut out, vanilla) = (Vec::new(), registry.damage_types.len() - from.deaths.len());
    for (owner, id, key) in &from.deaths {
        let of_vanilla = registry.damage_types.iter().take(vanilla).any(|(_, d)| key.strip_prefix("death.attack.") == Some(d.message_id));
        let path = format!("assets/{owner}/lang/en_us.json");
        let has = assets.iter().filter(|(p, _)| *p == path).any(|(_, b)| serde_json::from_slice::<Value>(b).is_ok_and(|v| v.get(key).is_some()));
        if !of_vanilla && !has {
            out.push(format!("damage type \"{id}\" has no death message: put \"{key}\": \"%1$s was ..\" in {path} (and \"{key}.player\" with %2$s, who they fought)"));
        }
    }
    out.extend(super::decor::warnings(&from.pictures, assets));
    out
}

/// Hook (`tail` on `RegistryCache::build_registry_packets`): a client reads an entry of a mod's file as the file has it.
pub fn packets(packets: &mut Vec<CRegistryData>) {
    if let Some(registered) = super::super::registered() {
        put(&registered.data, packets);
    }
}

pub(crate) fn put(from: &FromFiles, packets: &mut [CRegistryData]) {
    for (folder, key, data) in &from.nbt {
        let packet = packets.iter_mut().find(|p| p.registry.namespace == "minecraft" && p.registry.path == *folder);
        if let Some(entry) = packet.and_then(|p| p.entries.iter_mut().find(|e| e.id == *key)) {
            entry.data = Some(data.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;

    use serde_json::json;
    use simdnbt::ToNbtTag as _;
    use simdnbt::owned::NbtTag;
    use steel_registry::item_stack::ItemStack;
    use steel_registry::{REGISTRY, vanilla_items};

    use super::*;

    /// NBT without its order, which means nothing.
    fn plain(tag: &NbtTag) -> String {
        match tag {
            NbtTag::Compound(c) => {
                let mut fields: Vec<_> = c.iter().map(|(k, v)| format!("{}: {}", k.to_str(), plain(v))).collect();
                fields.sort();
                format!("{{{}}}", fields.join(", "))
            }
            NbtTag::List(l) => format!("[{}]", l.as_nbt_tags().iter().map(plain).collect::<Vec<_>>().join(", ")),
            other => format!("{other:?}"),
        }
    }

    /// G8 and G13: vanilla's own files, read by Weld, are SteelMC's entries, and what clients get is the same.
    #[test]
    fn every_vanilla_file_reads_as_steelmc_built_it() {
        crate::bootstrap::init_globals();
        let vanilla = Registry::new_vanilla();
        let files = loot::tests::vanilla("enchantment");
        assert!(files.len() >= 43, "{}", files.len());
        for (key, json) in files {
            let ours = enchantments::read(&key, &json, &vanilla).unwrap_or_else(|e| panic!("{key}: {e}"));
            let theirs = vanilla.enchantments.by_key(&key).unwrap();
            let e = &ours.enchantment;
            assert_eq!(format!("{:#?}", e.effects), format!("{:#?}", theirs.effects), "{key}");
            assert_eq!((e.max_level, e.weight, e.anvil_cost, e.slots), (theirs.max_level, theirs.weight, theirs.anvil_cost, theirs.slots), "{key}");
            assert_eq!(format!("{:?}", (e.min_cost, e.max_cost)), format!("{:?}", (theirs.min_cost, theirs.max_cost)), "{key}");
            assert_eq!((e.supported_items, e.primary_items, e.exclusive_set), (theirs.supported_items, theirs.primary_items, theirs.exclusive_set), "{key}");
            assert_eq!(plain(&ours.nbt), plain(&theirs.to_nbt_tag()), "{key}");
        }
        for (key, json) in loot::tests::vanilla("damage_type") {
            let ours = damage_type(&key, &json).unwrap_or_else(|e| panic!("{key}: {e}"));
            let theirs = vanilla.damage_types.by_key(&key).unwrap();
            assert_eq!(plain(&(&ours).to_nbt_tag()), plain(&theirs.to_nbt_tag()), "{key}");
        }
    }

    fn file(path: &str, json: Value) -> DataFile {
        DataFile { owner: "gems", path: path.into(), bytes: Cow::Owned(json.to_string().into_bytes()), lenient: false }
    }

    fn enchantment(effects: Value) -> Value {
        json!({ "max_level": 3, "weight": 2, "anvil_cost": 4, "slots": ["mainhand"], "supported_items": "#minecraft:enchantable/mining",
            "min_cost": { "base": 1, "per_level_above_first": 8 }, "max_cost": { "base": 20, "per_level_above_first": 8 }, "effects": effects })
    }

    fn cannot(effects: Value) -> Vec<String> {
        crate::bootstrap::init_globals();
        let key = Identifier::new_static("gems", "test");
        enchantments::read(&key, &enchantment(effects), &REGISTRY).unwrap_or_else(|e| panic!("{e}")).cannot
    }

    /// G9: whatever SteelMC would leave out without a word is named.
    #[test]
    fn what_steelmc_wouldnt_do_is_named() {
        let add = json!({ "type": "minecraft:add", "value": 1 });
        let one = |part: &str, effect: Value, requirements: Option<Value>| {
            let mut entry = json!({ "effect": effect });
            if part == "minecraft:post_attack" {
                entry["enchanted"] = json!("attacker");
                entry["affected"] = json!("victim");
            }
            if let Some(r) = requirements {
                entry["requirements"] = r;
            }
            cannot(json!({ part: [entry] }))
        };
        let chance = json!({ "type": "minecraft:random_chance", "chance": 0.5 });
        let tool = json!({ "type": "minecraft:match_tool", "predicate": { "items": "#minecraft:swords" } });
        let zombie = json!({ "type": "minecraft:entity_properties", "entity": "this", "predicate": { "type": "minecraft:zombie" } });
        let swimming = json!({ "type": "minecraft:entity_properties", "entity": "this", "predicate": { "flags": { "is_in_water": true } } });
        let ignite = json!({ "type": "minecraft:ignite", "duration": 2 });
        let push = |direction: Value| json!({ "type": "minecraft:apply_impulse", "direction": direction, "coordinate_scale": [1, 1, 1], "magnitude": 1 });
        // what works
        for (part, effect, requirements) in [
            ("minecraft:damage", &add, None),
            ("minecraft:damage", &add, Some(&zombie)),
            ("minecraft:post_attack", &ignite, Some(&chance)),
            ("minecraft:item_damage", &add, Some(&tool)),
            ("minecraft:projectile_count", &add, Some(&swimming)),
            ("minecraft:block_experience", &add, None),
        ] {
            assert_eq!(one(part, effect.clone(), requirements.cloned()), Vec::<String>::new(), "{part}");
        }
        assert!(one("minecraft:post_piercing_attack", push(json!([0, 0, 1])), None).is_empty());
        // what doesn't
        for (part, effect, requirements, want) in [
            ("minecraft:mob_experience", add.clone(), None, "doesn't run this part"),
            ("minecraft:damage", add.clone(), Some(chance.clone()), "`random_chance` in this part"),
            ("minecraft:damage", add.clone(), Some(tool.clone()), "`match_tool` in this part"),
            ("minecraft:damage", add.clone(), Some(swimming), "more than the entity's type"),
            ("minecraft:item_damage", add.clone(), Some(chance.clone()), "`random_chance`"),
            ("minecraft:block_experience", add.clone(), Some(tool), "reads no conditions"),
            ("minecraft:damage", add.clone(), Some(json!({ "type": "minecraft:weather_check", "raining": true })), "`minecraft:weather_check`"),
            ("minecraft:damage", json!({ "type": "minecraft:remove_binomial", "chance": 0.5 }), None, "only in `item_damage`"),
            ("minecraft:post_attack", push(json!([0, 0, 1])), None, "`apply_impulse` in this part"),
            ("minecraft:post_attack", json!({ "type": "minecraft:explode", "radius": 2 }), None, "minecraft:explode"),
            ("minecraft:post_attack", json!({ "type": "minecraft:all_of", "effects": [ignite, { "type": "minecraft:explode" }] }), None, "effects[1]"),
            ("minecraft:post_piercing_attack", push(json!([1, 0, 0])), None, "straight ahead"),
            ("minecraft:post_piercing_attack", json!({ "type": "minecraft:play_sound", "sound": [], "volume": 1, "pitch": 1 }), None, "without sounds"),
        ] {
            let found = one(part, effect, requirements);
            assert!(found.len() == 1 && found[0].contains(want), "{part}, {want}: {found:?}");
        }
        assert_eq!(cannot(json!({ "minecraft:tick": [{ "effect": { "type": "minecraft:explode" } }] })).len(), 1);
    }

    /// G10, G12 and the errors: files make entries and tags, one replaces vanilla's, and mistakes name the field.
    #[test]
    fn files_become_entries_and_mistakes_are_named() {
        crate::bootstrap::init_globals();
        let mut registry = Registry::new_vanilla();
        let sharpness = Identifier::vanilla_static("sharpness");
        let before = registry.enchantments.id_from_key(&sharpness);
        let mut reg = Registrar::new(&mut registry);
        let mut finder = enchantment(json!({}));
        finder["supported_items"] = json!(["minecraft:shears", "minecraft:iron_pickaxe"]);
        finder["exclusive_set"] = json!("minecraft:silk_touch");
        let mut sharper = enchantment(json!({ "minecraft:damage": [{ "effect": { "type": "minecraft:add", "value": 40 } }] }));
        sharper["supported_items"] = json!("#minecraft:enchantable/sharp_weapon");
        let zap = json!({ "message_id": "gems.zap", "scaling": "never", "exhaustion": 0.1 });
        let files = [
            file("data/gems/enchantment/gem_finder.json", finder),
            file("data/minecraft/enchantment/sharpness.json", sharper.clone()),
            file("data/gems/damage_type/zap.json", zap.clone()),
            file("data/gems/enchantment/zapping.json", enchantment(json!({ "minecraft:post_attack": [{ "enchanted": "attacker", "affected": "victim",
                "effect": { "type": "minecraft:damage_entity", "min_damage": 1, "max_damage": 2, "damage_type": "gems:zap" } }] }))),
        ];
        apply(&mut reg, &files);
        reg.resolve_tags(true);
        assert_eq!(reg.errors, Vec::<String>::new());
        let id = |name| Identifier::new_static("gems", name);
        assert_eq!(reg.out.entries, [(Of::DamageType, id("zap")), (Of::Enchantment, id("gem_finder")), (Of::Enchantment, id("zapping"))]);
        assert_eq!(reg.out.data.texts[0], ("gems", "enchantment.gems.gem_finder".to_owned(), "Gem Finder".to_owned()));
        let warned = warnings(&reg.out.data, reg.registry, &[]);
        assert!(warned.len() == 1 && warned[0].contains("death.attack.gems.zap"), "{warned:?}");
        let finder = reg.registry.enchantments.by_key(&id("gem_finder")).unwrap();
        use steel_registry::TaggedRegistryExt as _;
        let fits = |item| reg.registry.items.is_in_tag(item, finder.supported_items);
        assert!(fits(&vanilla_items::SHEARS) && fits(&vanilla_items::IRON_PICKAXE) && !fits(&vanilla_items::DIAMOND_PICKAXE));
        // replaced in its place, and sent as the file has it
        assert_eq!(reg.registry.enchantments.id_from_key(&sharpness), before);
        let replaced = reg.registry.enchantments.by_key(&sharpness).unwrap();
        assert_eq!((replaced.max_level, replaced.effects.damage.len()), (3, 1));
        let data = &reg.out.data.nbt.iter().find(|(_, k, _)| *k == sharpness).unwrap().2;
        assert!(plain(data).contains("Float(40.0)") && plain(data).contains("enchantment.minecraft.sharpness"), "{}", plain(data));

        for (path, json, want) in [
            ("data/minecraft/enchantment/sharpness.json", sharper, None),
            ("data/gems/enchantment/zoom.json", { let mut e = enchantment(json!({})); e["max_level"] = json!(300); e }, Some("max_level: must be 1 to 255")),
            ("data/gems/enchantment/zoom.json", { let mut e = enchantment(json!({})); e["speed"] = json!(3); e }, Some("speed: unknown field")),
            ("data/gems/enchantment/zoom.json", enchantment(json!({ "minecraft:damag": [] })), Some("vanilla has no such part")),
            ("data/gems/enchantment/zoom.json", enchantment(json!({ "minecraft:tick": [{}] })), Some("reg.enchantment_code(\"gems:zoom\")")),
            ("data/minecraft/enchantment/zoom.json", enchantment(json!({})), Some("no enchantment \"minecraft:zoom\" to replace")),
            ("data/minecraft/damage_type/fall.json", zap.clone(), Some("under the mod's own name")),
            ("data/gems/damage_type/zip.json", { let mut z = zap; z["scaling"] = json!("sometimes"); z }, Some("\"sometimes\" is not always")),
        ] {
            let mut registry = Registry::new_vanilla();
            let mut reg = Registrar::new(&mut registry);
            apply(&mut reg, &[file(path, json)]);
            match want {
                None => assert!(reg.errors.is_empty(), "{:?}", reg.errors),
                Some(want) => assert!(reg.errors.len() == 1 && reg.errors[0].contains(want), "{path}, {want}: {:?}", reg.errors),
            }
        }
    }

    /// The server as built: Example Gems' files, on an item and in the login packets.
    #[test]
    fn gem_finder_is_there() {
        crate::bootstrap::init_globals();
        let key: Identifier = "example_gems:gem_finder".parse().unwrap();
        let finder = REGISTRY.enchantments.by_key(&key).expect("Example Gems is woven");
        assert!(finder.can_enchant(&vanilla_items::DIAMOND_PICKAXE) && !finder.can_enchant(&vanilla_items::BOW));
        use steel_registry::TaggedRegistryExt as _;
        assert!(REGISTRY.enchantments.is_in_tag(finder, &Identifier::vanilla_static("in_enchanting_table")));
        assert!(REGISTRY.damage_types.by_key(&"example_gems:polisher".parse().unwrap()).is_some());
        let mut pick = ItemStack::new(&vanilla_items::DIAMOND_PICKAXE);
        pick.upgrade_enchantment(key.clone(), 2);
        assert_eq!(pick.get_enchantment_level(&key), 2);
        let sent = &super::super::super::registered().unwrap().data.nbt;
        assert!(sent.iter().any(|(_, k, data)| *k == key && plain(data).contains("supported_items")));
    }
}
