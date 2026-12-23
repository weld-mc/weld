use std::borrow::Cow;

use steel_utils::BlockStateId;
use steel_worldgen::biomes::BiomeSourceKind;

use crate::worldgen::chunk_stage_hashes::empty_proto_chunk;
use crate::worldgen::{ChunkGenerator as _, ChunkGeneratorType, OverworldGenerator};

use super::super::data::loot::tests::vanilla;
use steel_registry::vanilla_template_pools::vanilla_templates;
use steel_worldgen::structure::placement::load_vanilla_structure_sets;

use super::*;

fn file(path: &str, json: &Value) -> DataFile {
    DataFile { owner: "gems", path: path.into(), bytes: Cow::Owned(json.to_string().into_bytes()), lenient: false }
}

/// Example Gems' own: a shrine with a chest, and a stall with a door for a village.
const EXAMPLES: [&str; 2] = ["data/example_gems/structure/ruby_shrine.nbt", "data/example_gems/structure/gem_stall.nbt"];

fn registered(registry: &mut Registry, files: &[DataFile], code: impl FnOnce(&mut Registrar<'_>)) -> (Vec<String>, Structures) {
    crate::bootstrap::init_globals();
    let mut reg = Registrar::new(registry);
    reg.owner = "gems";
    code(&mut reg);
    apply(&mut reg, files);
    (std::mem::take(&mut reg.errors), std::mem::take(&mut reg.out.structures))
}

fn key(name: &str) -> Identifier {
    name.parse().unwrap()
}

/// A template with these blocks, in the names given.
fn small(names: (&str, &str), blocks: &[(&str, &[(&str, &str)])], door: bool) -> Vec<u8> {
    use simdnbt::owned::{BaseNbt, NbtCompound, NbtList, NbtTag};
    use std::io::Write as _;
    let of = |all: Vec<(&str, NbtTag)>| NbtCompound::from_values(all.into_iter().map(|(k, v)| (k.into(), v)).collect());
    let text = |t: &str| NbtTag::String(t.into());
    let mut palette = Vec::new();
    let mut placed = Vec::new();
    for (i, (name, properties)) in blocks.iter().enumerate() {
        let mut entry = vec![(names.0, text(name))];
        if !properties.is_empty() {
            entry.push((names.1, NbtTag::Compound(of(properties.iter().map(|(k, v)| (*k, text(v))).collect()))));
        }
        palette.push(of(entry));
        let i = i32::try_from(i).unwrap();
        let mut block = vec![("state", NbtTag::Int(i)), ("pos", NbtTag::List(NbtList::Int(vec![i, 0, 0])))];
        if door && *name == "minecraft:jigsaw" {
            let settings = [("name", "minecraft:building_entrance"), ("target", "minecraft:building_entrance"), ("pool", "minecraft:village/plains/streets"), ("final_state", "minecraft:oak_stairs[facing=east]")];
            block.push(("nbt", NbtTag::Compound(of(settings.iter().map(|(k, v)| (*k, text(v))).collect()))));
        }
        placed.push(of(block));
    }
    let size = i32::try_from(blocks.len()).unwrap();
    let root = of(vec![
        ("size", NbtTag::List(NbtList::Int(vec![size, 1, 1]))),
        ("palette", NbtTag::List(NbtList::Compound(palette))),
        ("blocks", NbtTag::List(NbtList::Compound(placed))),
    ]);
    let mut plain = Vec::new();
    BaseNbt::new("", root).write(&mut plain);
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(&plain).unwrap();
    packed.finish().unwrap()
}

fn template_file(path: &str, bytes: Vec<u8>) -> DataFile {
    DataFile { owner: "gems", path: path.into(), bytes: Cow::Owned(bytes), lenient: false }
}

/// Every vanilla file, read our way, is what SteelMC's build made of it.
#[test]
fn vanillas_files_read_as_steelmc_compiled_them() {
    crate::bootstrap::init_globals();
    let registry = Registry::new_vanilla();
    let look = |name: &str| biomes_of(&registry, name);
    let (mut pools, mut structures, mut sets) = (0, 0, 0);
    let compiled: HashMap<_, _> = vanilla_template_pools().into_iter().map(|p| (p.key.clone(), p)).collect();
    for (key, json) in vanilla("worldgen/template_pool") {
        let mut wrong = Wrong::default();
        let made = files::pool(&key, &json, &mut wrong);
        assert!(wrong.0.is_empty(), "{key}: {:?}", wrong.0);
        assert_eq!(format!("{:?}", made.unwrap()), format!("{:?}", compiled[&key]), "{key}");
        pools += 1;
    }
    for (key, json) in vanilla("worldgen/structure") {
        let mut wrong = Wrong::default();
        let made = files::structure(&key, &json, &registry, &look, &mut wrong);
        if json["type"] != "minecraft:jigsaw" {
            assert!(wrong.0.len() == 1 && wrong.0[0].contains("vanilla's own buildings"), "{key}: {:?}", wrong.0);
            continue;
        }
        assert!(wrong.0.is_empty(), "{key}: {:?}", wrong.0);
        let (made, theirs) = (made.unwrap(), registry.structures.by_key(&key).unwrap());
        let sorted = |biomes: &[Identifier]| {
            let mut all: Vec<String> = biomes.iter().map(ToString::to_string).collect();
            all.sort();
            all
        };
        let spawns = |s: &StructureData| {
            let mut all: Vec<String> = s.spawn_overrides.iter().map(|o| format!("{o:?}")).collect();
            all.sort();
            all
        };
        assert_eq!(sorted(&made.allowed_biomes), sorted(&theirs.allowed_biomes), "{key}");
        assert_eq!(spawns(&made), spawns(theirs), "{key}");
        let rest = |s: &StructureData| format!("{} {:?} {:?} {:?}", s.structure_type, s.step, s.terrain_adjustment, s.config);
        assert_eq!(rest(&made), rest(theirs), "{key}");
        structures += 1;
    }
    let compiled: HashMap<_, _> = steel_worldgen::weld::vanilla_sets().into_iter().collect();
    for (key, json) in vanilla("worldgen/structure_set") {
        let mut wrong = Wrong::default();
        let mut made = files::set(&json, &look, &mut wrong).unwrap_or_else(|| panic!("{key}: {:?}", wrong.0));
        assert!(wrong.0.is_empty(), "{key}: {:?}", wrong.0);
        let mut theirs = compiled[&key].clone();
        for set in [&mut made, &mut theirs] {
            if let steel_worldgen::structure::placement::PlacementKind::ConcentricRings { preferred_biomes, .. } = &mut set.placement.kind {
                preferred_biomes.sort_by_key(ToString::to_string);
            }
        }
        assert_eq!(format!("{made:?}"), format!("{theirs:?}"), "{key}");
        sets += 1;
    }
    assert!(pools > 150 && structures == 28 && sets > 15, "{pools} {structures} {sets}");
}

/// Every vanilla template too: its size and jigsaws, and (for some) all its blocks.
#[test]
fn vanillas_templates_read_as_steelmc_compiled_them() {
    crate::bootstrap::init_globals();
    let all = vanilla_templates();
    for (i, (name, theirs)) in all.iter().enumerate() {
        let bytes = vanilla_template_nbt_bytes(name).unwrap();
        let mut wrong = Wrong::default();
        let made = files::template(bytes, &steel_registry::REGISTRY, &mut wrong).unwrap_or_else(|| panic!("{name}: {:?}", wrong.0));
        // SteelMC keeps the text whole there, with the properties; nothing reads it.
        let mut theirs = theirs.clone();
        for jigsaw in &mut theirs.jigsaws {
            let block = jigsaw.final_state.to_string().split('[').next().unwrap().to_owned();
            jigsaw.final_state = key(&block);
        }
        assert_eq!(format!("{:?}", made.data), format!("{theirs:?}"), "{name}");
        if i % 25 == 0 {
            let load = |bytes: &[u8]| format!("{:?}", StructureTemplate::load_gzip_nbt(&steel_registry::REGISTRY, bytes, "x").unwrap());
            assert_eq!(load(&made.bytes), load(bytes), "{name}");
        }
    }
    assert!(all.len() > 800, "{}", all.len());
}

/// The three files a building stands for, one of them replaced by the mod's own; a house in a village's pool, a structure in
/// vanilla's set, and one taken out of all.
#[test]
fn buildings_houses_and_sets_reach_the_generators() {
    let mut registry = Registry::new_vanilla();
    let before = registry.structures.iter().count();
    let hut = small(("Name", "Properties"), &[("minecraft:oak_log", &[("axis", "x")]), ("minecraft:stone", &[])], false);
    let house = small(("id", "properties"), &[("minecraft:jigsaw", &[("orientation", "west_up")]), ("minecraft:stone", &[])], true);
    let set = json!({ "structures": [{ "structure": "gems:hut", "weight": 1 }], "placement": { "type": "minecraft:random_spread", "salt": 5, "spacing": 9, "separation": 3 } });
    let files = [
        template_file("data/gems/structure/hut.nbt", hut.clone()),
        template_file("data/gems/structure/cellar.nbt", hut),
        template_file("data/gems/structure/house.nbt", house),
        file("data/gems/worldgen/structure_set/hut.json", &set),
    ];
    let (errors, made) = registered(&mut registry, &files, |reg| {
        reg.building("hut").in_biomes("#minecraft:is_forest").in_biomes("plains").every(24).sunk(1).register();
        reg.building("cellar").underground(-40, 10).processors("minecraft:mossify_20_percent").register();
        reg.add_to_pool("minecraft:village/plains/houses", "house", 3);
        reg.add_to_set("minecraft:villages", "hut", 2);
        reg.dont_generate_structure("minecraft:mansion");
        reg.dont_generate_structure("minecraft:village_desert");
    });
    assert!(errors.is_empty(), "{errors:#?}");

    let hut = registry.structures.by_key(&key("gems:hut")).unwrap();
    assert_eq!(registry.structures.id_from_key(&hut.key).unwrap(), before + 1, "after vanilla's, cellar first");
    assert!(hut.allowed_biomes.contains(&key("minecraft:plains")) && hut.allowed_biomes.contains(&key("minecraft:forest")));
    let config = hut.config.as_jigsaw().unwrap();
    assert!(matches!(config.start_height, steel_registry::structure::StartHeight::Constant(-1)), "{config:?}");
    let pools: Vec<_> = made.generators.pools.iter().map(|p| p.key.to_string()).collect();
    assert_eq!(pools, ["gems:cellar", "gems:hut", "minecraft:village/plains/houses"]);
    let houses = &made.generators.pools[2].elements;
    assert!(matches!(houses.last(), Some((PoolElement::Single { location, .. }, 3)) if *location == key("gems:house")), "{houses:?}");
    assert!(houses.len() > 20, "vanilla's are still there");

    let sets = made.generators.sets.as_ref().unwrap();
    let of = |name: &str| sets.iter().find(|(k, _)| *k == key(name)).map(|(_, s)| s);
    let names = |s: &StructureSet| s.structures.iter().map(|e| (e.structure.to_string(), e.weight)).collect::<Vec<_>>();
    assert_eq!(of("gems:hut").unwrap().placement.salt, 5, "the file's");
    let villages = names(of("minecraft:villages").unwrap());
    assert!(villages.len() == 5 && villages[4] == ("gems:hut".into(), 2) && !villages.iter().any(|(n, _)| n.ends_with("desert")), "{villages:?}");
    assert!(of("minecraft:woodland_mansions").is_none(), "nothing is left in it");
    let cellar = of("gems:cellar").unwrap();
    assert_eq!(cellar.placement.salt, salt("gems:cellar"));
    assert!(matches!(cellar.placement.kind, steel_worldgen::structure::placement::PlacementKind::RandomSpread { spacing: 32, separation: 8, .. }));

    // The older file's names were translated.
    let log = made.templates[&key("gems:hut")].size(steel_utils::Rotation::None);
    assert_eq!(log, glam::IVec3::new(2, 1, 1));
}

/// A mod's tag for a biome reaches vanilla's structures, whose lists were made when SteelMC was built.
#[test]
fn a_changed_biome_tag_moves_vanillas_structures() {
    crate::bootstrap::init_globals();
    let mut registry = Registry::new_vanilla();
    let of = |r: &Registry, name: &str| r.structures.by_key(&key(name)).unwrap().allowed_biomes.clone();
    let (mansion, village) = (of(&registry, "minecraft:mansion"), of(&registry, "minecraft:village_plains"));
    let id = registry.structures.id_from_key(&key("minecraft:village_plains"));
    let mut reg = Registrar::new(&mut registry);
    reg.owner = "gems";
    super::super::data::read_tags(&mut reg, &[file("data/minecraft/tags/worldgen/biome/has_structure/village_plains.json", &json!({ "values": ["minecraft:desert"] }))]);
    reg.resolve_tags(false);
    apply(&mut reg, &[]);
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let now = of(&registry, "minecraft:village_plains");
    assert_eq!(now.len(), village.len() + 1);
    assert!(now.contains(&key("minecraft:desert")));
    assert_eq!(of(&registry, "minecraft:mansion"), mansion, "untouched");
    assert_eq!(registry.structures.id_from_key(&key("minecraft:village_plains")), id, "it keeps its number");
}

/// Everything that would stop the server while a chunk is made, or never show, is an error at start.
#[test]
fn mistakes_are_named_at_start() {
    let hut = || template_file("data/gems/structure/hut.nbt", small(("id", "properties"), &[("minecraft:stone", &[])], false));
    let pool = |element: Value| {
        let element = json!({ "fallback": "minecraft:empty", "elements": [{ "weight": 1, "element": element }] });
        ("data/gems/worldgen/template_pool/x.json", element)
    };
    let single = |change: Value| {
        let mut it = json!({ "element_type": "minecraft:single_pool_element", "location": "gems:hut", "processors": "minecraft:empty", "projection": "rigid" });
        it.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        pool(it)
    };
    let structure = |change: Value| {
        let mut it = json!({
            "type": "minecraft:jigsaw", "biomes": "minecraft:plains", "step": "surface_structures", "start_pool": "minecraft:village/plains/houses", "size": 1,
            "start_height": { "absolute": 0 }, "project_start_to_heightmap": "WORLD_SURFACE_WG", "max_distance_from_center": 80, "use_expansion_hack": false,
        });
        it.as_object_mut().unwrap().extend(change.as_object().unwrap().clone());
        ("data/gems/worldgen/structure/x.json", it)
    };
    let set = |structures: Value, placement: Value| {
        let mut it = json!({ "type": "minecraft:random_spread", "salt": 1, "spacing": 10, "separation": 5 });
        it.as_object_mut().unwrap().extend(placement.as_object().unwrap().clone());
        ("data/gems/worldgen/structure_set/x.json", json!({ "structures": structures, "placement": it }))
    };
    let mansion = || json!([{ "structure": "minecraft:mansion", "weight": 1 }]);
    for ((path, json), want) in [
        (single(json!({ "location": "gems:hutt" })), "elements[0]: there's no structure file \"gems:hutt\" (data/gems/structure/hutt.nbt); did you mean \"gems:hut\""),
        (single(json!({ "processors": "gems:none" })), "there's no processor list \"gems:none\""),
        (single(json!({ "processors": [{ "processor_type": "minecraft:blackstone_replace" }] })), "put these in a file under worldgen/processor_list/"),
        (single(json!({ "projection": "flat" })), "elements[0].element.projection: \"flat\" isn't one of rigid, terrain_matching"),
        (single(json!({ "element_type": "minecraft:double" })), "SteelMC has no pool element \"minecraft:double\""),
        (pool(json!({ "element_type": "minecraft:feature_pool_element", "feature": "minecraft:none", "projection": "rigid" })), "there's no placed feature \"minecraft:none\""),
        (("data/gems/worldgen/template_pool/x.json", json!({ "fallback": "gems:none", "elements": [] })), "fallback: there's no template pool \"gems:none\""),
        (("data/minecraft/worldgen/template_pool/x.json", json!({ "fallback": "minecraft:empty", "elements": [] })), "there's no template pool \"minecraft:x\" to replace"),
        (structure(json!({ "type": "minecraft:igloo" })), "a mod's structure is a \"minecraft:jigsaw\""),
        (structure(json!({ "biomes": "#minecraft:is_dessert" })), "biomes: there's no biome tag \"#minecraft:is_dessert\""),
        (structure(json!({ "start_pool": "minecraft:village/plains/house" })), "start_pool: there's no template pool \"minecraft:village/plains/house\" (worldgen/template_pool); did you mean \"minecraft:village/plains/houses\""),
        (structure(json!({ "project_start_to_heightmap": "OCEAN_FLOOR_WG" })), "SteelMC only has \"WORLD_SURFACE_WG\" here"),
        (structure(json!({ "start_height": { "type": "minecraft:trapezoid" } })), "start_height: SteelMC takes a fixed height"),
        (structure(json!({ "max_distance_from_center": { "horizontal": 80 } })), "SteelMC takes one whole number"),
        (structure(json!({ "terrain_adaptation": "bury", "max_distance_from_center": 120 })), "120 isn't 1 to 116"),
        (structure(json!({ "size": 21 })), "size: 21 isn't 0 to 20"),
        (structure(json!({ "spawn_overrides": { "monsters": { "bounding_box": "full", "spawns": [] } } })), "\"monsters\" isn't one of monster,"),
        (set(json!([]), json!({})), "structures: it needs at least one"),
        (set(json!([{ "structure": "gems:none", "weight": 1 }]), json!({})), "structures[0]: there's no structure \"gems:none\""),
        (set(mansion(), json!({ "separation": 10 })), "a `spacing` of 10 must be more than the `separation`, 10"),
        (set(mansion(), json!({ "exclusion_zone": { "other_set": "gems:none", "chunk_count": 4 } })), "there's no structure set \"gems:none\""),
        (set(mansion(), json!({ "exclusion_zone": { "other_set": "gems:x", "chunk_count": 4 } })), "go in a circle: gems:x -> gems:x"),
    ] {
        let (errors, _) = registered(&mut Registry::new_vanilla(), &[hut(), file(path, &json)], |_| {});
        assert!(errors.len() == 1 && errors[0].contains(want), "{want}: {errors:#?}");
    }
    for (bytes, want) in [
        (b"not a file".to_vec(), "not a structure file"),
        (small(("id", "properties"), &[("minecraft:stonne", &[])], false), "there's no block \"minecraft:stonne\""),
        (small(("id", "properties"), &[("minecraft:oak_log", &[("axis", "w")])], false), "\"axis\" can't be \"w\""),
        (small(("id", "properties"), &[("minecraft:jigsaw", &[("orientation", "west_up")])], false), "the jigsaw block at 0 0 0: it has no settings"),
    ] {
        let (errors, _) = registered(&mut Registry::new_vanilla(), &[template_file("data/gems/structure/x.nbt", bytes)], |_| {});
        assert!(errors.len() == 1 && errors[0].contains(want), "{want}: {errors:#?}");
    }
    let (errors, _) = registered(&mut Registry::new_vanilla(), &[hut()], |reg| {
        reg.building("hut").every(0).underground(5, 1).sunk(2).register();
        reg.building("tower").register();
        reg.building("tower").register();
    });
    for want in ["every 0 chunks", "the lowest comes first", "`.sunk(..)` is for one on the ground", "building \"tower\" is registered twice", "there's no structure file \"gems:tower\""] {
        assert!(errors.iter().any(|e| e.contains(want)), "{want}: {errors:#?}");
    }
    let (errors, _) = registered(&mut Registry::new_vanilla(), &[hut()], |reg| {
        reg.add_to_pool("minecraft:village/plains/houses", "hut", 1);
        reg.add_to_pool("minecraft:village/plains/homes", "hut", 1);
        reg.add_to_set("minecraft:village", "minecraft:mansion", 1);
    });
    for want in ["it has no jigsaw block", "there's no template pool \"minecraft:village/plains/homes\"", "there's no structure set \"minecraft:village\"; did you mean \"minecraft:villages\""] {
        assert!(errors.iter().any(|e| e.contains(want)), "{want}: {errors:#?}");
    }
    assert_eq!(errors.len(), 3, "{errors:#?}");
}

/// The mods of this build: Example Gems' files are read, its shrine and stall are what each world's generator gets.
#[test]
fn example_gems_builds_a_shrine_and_a_stall() {
    crate::bootstrap::init_globals();
    let mut wrong = Wrong::default();
    for path in EXAMPLES {
        let bytes = crate::mods::DATA.iter().find(|(_, p, _)| *p == path).expect("Example Gems is woven").2;
        assert!(files::template(bytes, &steel_registry::REGISTRY, &mut wrong).is_some(), "{:?}", wrong.0);
    }
    let shrine = key("example_gems:ruby_shrine");
    assert!(steel_registry::REGISTRY.structures.by_key(&shrine).is_some());
    assert!(load_vanilla_structure_sets().iter().any(|(k, _)| *k == shrine), "through the hook");
    let assets = steel_worldgen::structure::StructureGeneratorAssets::vanilla();
    let shown = steel_worldgen::weld::names(&assets);
    assert!(shown.0.contains(&shrine) && shown.1.contains(&key("example_gems:gem_stall")));
    let template = StructureTemplate::load_vanilla(&steel_registry::REGISTRY, &shrine).unwrap();
    let blocks = format!("{:?}", template.palettes[0]);
    assert!(blocks.contains("LootTable") && blocks.contains("example_gems:chests/ruby_shrine"), "what the chest is filled from");
}

#[test]
fn a_copied_salt_is_noticed() {
    crate::bootstrap::init_globals();
    let mut sets = steel_worldgen::weld::vanilla_sets();
    assert!(same_places(&sets, |k| k.namespace != "minecraft").is_empty());
    let copy = sets.iter().find(|(k, _)| k.path == "villages").unwrap().1.clone();
    sets.push((key("gems:towns"), copy));
    let (towns, villages) = (key("gems:towns"), key("minecraft:villages"));
    assert_eq!(same_places(&sets, |k| *k == towns), [(&towns, &villages)]);
}

fn overworld(seed: u64) -> ChunkGeneratorType {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap();
    ChunkGeneratorType::Overworld(OverworldGenerator::new(None, BiomeSourceKind::overworld(seed), seed, &pool))
}

/// In a real world's plan: shrines stand in forests, and some villages have the stall.
#[test]
fn shrines_and_stalls_are_planned() {
    crate::bootstrap::init_globals();
    let seed = 13579;
    let sets = steel_worldgen::weld::get().and_then(|m| m.sets.as_ref()).expect("the mods' sets");
    let generator = overworld(seed);
    let starts = |set: &str, around: i32| {
        let set = &sets.iter().find(|(k, _)| *k == key(set)).unwrap().1;
        let places = (-around..around).flat_map(|x| (-around..around).map(move |z| (x, z)));
        let mut tried = 0;
        let mut found = Vec::new();
        for at in places.filter(|(x, z)| set.placement.is_structure_chunk(seed as i64, *x, *z, None)) {
            tried += 1;
            let chunk = empty_proto_chunk(at, 24, -64, 384);
            generator.create_structures(&chunk);
            found.extend(chunk.structure_starts().values().filter(|s| !s.pieces.is_empty()).map(|s| (at, format!("{s:?}"))));
        }
        (tried, found)
    };
    let (tried, found) = starts("example_gems:ruby_shrine", 200);
    let shrines = found.iter().filter(|(_, s)| s.contains("example_gems:ruby_shrine") || s.contains("ruby_shrine")).count();
    println!("{shrines} shrines at {tried} places; {:?}", found.iter().find(|(_, s)| s.contains("ruby_shrine")).map(|(at, _)| at));
    let (tried, found) = starts("minecraft:villages", 300);
    let villages = found.iter().filter(|(_, s)| s.contains("village/plains")).count();
    let stalls = found.iter().filter(|(_, s)| s.contains("gem_stall")).count();
    println!("{stalls} of {villages} plains villages have a stall, at {tried} places");
    assert!(shrines > 10, "{shrines}");
    assert!(stalls > 0 && stalls <= villages, "{stalls} {villages}");
}

/// A saved chunk names what a removed mod had: those parts are left out, and the server goes on.
#[test]
fn what_a_removed_mod_built_is_left_out() {
    crate::bootstrap::init_globals();
    let registry = &*steel_registry::REGISTRY;
    let gone = key("gone:house");
    let template = StructureTemplate::load_vanilla(registry, &gone).expect("no error");
    assert!(template.palettes.is_empty());
    let (mut r, list) = (registry, ProcessorList::Registry(gone));
    assert_eq!(processors_gone(&mut r, &mut &list).map(<[_]>::len), Some(0));
    let kept = ProcessorList::Registry(key("minecraft:mossify_20_percent"));
    assert!(processors_gone(&mut r, &mut &kept).is_none());
}

/// A shrine stands in a real piece of world, whole. Slow, as SteelMC's own test it's made of: run by name, with
/// `STEEL_HASH_DEBUG_DIMENSION=minecraft:overworld`, `STEEL_HASH_DEBUG_CLUSTER=-250794,428715` (forests) and
/// `STEEL_HASH_DEBUG_STAGE=minecraft:features`: buildings shape the land, so without the last it stops before any is placed.
#[test]
#[ignore = "makes chunks; run by name"]
fn a_shrine_is_built_in_the_world() {
    use steel_worldgen::structure::placement::{PlacementKind, SpreadType};
    crate::bootstrap::init_globals();
    let old = steel_worldgen::weld::get().expect("set at registration");
    let mut sets = old.sets.clone().unwrap();
    // One in each chunk of a forest: the piece of world is small.
    let shrines = &mut sets.iter_mut().find(|(k, _)| *k == key("example_gems:ruby_shrine")).unwrap().1;
    shrines.placement.kind = PlacementKind::RandomSpread { spacing: 1, separation: 0, spread_type: SpreadType::Linear };
    steel_worldgen::weld::set(ForGenerators { pools: old.pools.clone(), templates: old.templates.clone(), sets: Some(sets) });
    let seen: Vec<Vec<BlockStateId>> = super::super::features::tests::chunks();
    let count = |name: &str| {
        let wanted = steel_registry::REGISTRY.blocks.by_key(&key(name)).unwrap();
        seen.iter().flatten().filter(|s| steel_registry::REGISTRY.blocks.by_state_id(**s).is_some_and(|b| std::ptr::eq(b, wanted))).count()
    };
    let (rubies, chests, lanterns) = (count("example_gems:ruby_block"), count("minecraft:chest"), count("minecraft:lantern"));
    println!("{rubies} ruby blocks, {chests} chests and {lanterns} lanterns in {} looks at chunks", seen.len());
    // Shrines overlap a little; most are whole.
    assert!(rubies > 10 && chests > 10 && lanterns > rubies * 2);
}
