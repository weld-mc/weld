use std::borrow::Cow;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use steel_registry::{REGISTRY, vanilla_placed_features};
use steel_utils::BlockStateId;
use steel_worldgen::biomes::BiomeSourceKind;

use crate::chunk::section::Sections;

use super::*;

/// The mods' features stay out of the world: for SteelMC's tests that compare with vanilla's.
pub(crate) static ONLY_VANILLA: AtomicBool = AtomicBool::new(false);

/// Held by tests that switch it for a moment, and by those that would notice.
pub(crate) fn one_world_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Every chunk SteelMC's test took the hash of, in its order, while `WATCHED` is some.
static WATCHED: Mutex<Option<Vec<Vec<BlockStateId>>>> = Mutex::new(None);

/// Hook (`head` on that test): it compares with a vanilla server.
pub fn only_vanilla() -> Option<()> {
    ONLY_VANILLA.store(true, Ordering::Relaxed);
    steel_worldgen::weld::only_vanilla(true);
    None
}

/// The chunks of SteelMC's own test (`STEEL_HASH_DEBUG_CLUSTER`), with the mods' features and structures.
pub(crate) fn chunks() -> Vec<Vec<BlockStateId>> {
    use crate::worldgen::chunk_stage_hashes::chunk_stage_hashes_inner;
    *WATCHED.lock().unwrap() = Some(Vec::new());
    // It ends with the hashes that differ, as they should.
    let _ = std::thread::Builder::new().stack_size(16 << 20).spawn(chunk_stage_hashes_inner).unwrap().join();
    WATCHED.lock().unwrap().take().unwrap()
}

/// Hook (`head` on its `compute_block_hash`).
pub fn watch_blocks(sections: &mut &Sections) -> Option<String> {
    if let Some(all) = WATCHED.lock().unwrap().as_mut() {
        let height = sections.sections.len() * 16;
        let at = |i: usize| sections.get_relative_block(i % 16, i / 256, i / 16 % 16);
        all.push((0..height * 256).map(|i| at(i).unwrap_or(BlockStateId(0))).collect());
    }
    None
}

fn file(path: &str, json: &Value) -> DataFile {
    DataFile { owner: "gems", path: path.into(), bytes: Cow::Owned(json.to_string().into_bytes()), lenient: false }
}

/// Registers `code` and `files` as the mod `gems` in a registry of its own; the errors, and what the hooks would get.
fn registered(registry: &mut Registry, files: &[DataFile], code: impl FnOnce(&mut Registrar<'_>)) -> (Vec<String>, Features) {
    crate::bootstrap::init_globals();
    let mut reg = Registrar::new(registry);
    reg.owner = "gems";
    code(&mut reg);
    apply(&mut reg, files);
    reg.resolve_tags(true);
    biomes(&mut reg);
    (std::mem::take(&mut reg.errors), std::mem::take(&mut reg.out.features))
}

fn overworld(registry: &Registry) -> FeatureDecorationRunner {
    FeatureDecorationRunner::new(&BiomeSourceKind::overworld(0).possible_biome_refs(), registry)
}

/// Each step's features in order, and per biome which of them.
type Order = Vec<(Vec<String>, BTreeMap<usize, Vec<usize>>)>;

fn order(runner: &FeatureDecorationRunner) -> Order {
    let step = |s: &FeatureStepData| {
        let names = s.features.iter().map(|f| f.key.to_string()).collect();
        (names, s.feature_indices_by_biome_id.iter().map(|(b, l)| (*b, l.to_vec())).collect())
    };
    runner.sorter.steps.iter().map(step).collect()
}

/// O2: ours come after vanilla's, whose numbers (their randomness) stay, also when one is taken away.
#[test]
fn vanillas_features_keep_their_numbers() {
    let _alone = one_world_at_a_time();
    let mut registry = Registry::new_vanilla();
    let geode = json!({ "feature": "minecraft:amethyst_geode", "placement": [{ "type": "minecraft:biome" }] });
    let (errors, features) = registered(&mut registry, &[file("data/gems/worldgen/placed_feature/geode.json", &geode)], |reg| {
        reg.ore("ruby").replaces("#minecraft:stone_ore_replaceables", "minecraft:emerald_ore").vein(5).per_chunk(6).between(-48, 32).register();
        reg.ore("opal").replaces("minecraft:stone", "minecraft:gold_ore").one_in(3).even().in_biomes("minecraft:desert").in_biomes("plains").register();
        reg.generate("geode", Step::TopLayerModification, "#minecraft:is_overworld");
        reg.dont_generate("minecraft:ore_diamond", "minecraft:desert");
    });
    assert!(errors.is_empty(), "{errors:#?}");
    let plain = {
        let before = ONLY_VANILLA.swap(true, Ordering::Relaxed);
        let plain = overworld(&registry);
        ONLY_VANILLA.store(before, Ordering::Relaxed);
        order(&plain)
    };
    let mut runner = {
        let before = ONLY_VANILLA.swap(true, Ordering::Relaxed);
        let runner = overworld(&registry);
        ONLY_VANILLA.store(before, Ordering::Relaxed);
        runner
    };
    features.add_to(&mut runner);
    let with = order(&runner);
    let biome = |name: &'static str| registry.biomes.id_from_key(&Identifier::vanilla_static(name)).unwrap();
    let (desert, plains, forest) = (biome("desert"), biome("plains"), biome("forest"));

    let ores = Step::UndergroundOres as usize;
    for (at, (vanilla, ours)) in plain.iter().zip(&with).enumerate() {
        assert_eq!(vanilla.0[..], ours.0[..vanilla.0.len()], "step {at}");
    }
    let known = plain[ores].0.len();
    assert_eq!(with[ores].0[known..], ["gems:ruby", "gems:opal"]);
    let diamond = plain[ores].0.iter().position(|n| n == "minecraft:ore_diamond").unwrap();
    let mut wanted = plain[ores].1[&desert].clone();
    wanted.retain(|i| *i != diamond);
    wanted.extend([known, known + 1]);
    assert_eq!(with[ores].1[&desert], wanted);
    assert!(with[ores].1[&plains].contains(&diamond));
    assert_eq!(*with[ores].1[&forest].last().unwrap(), known, "opal isn't in forests");
    assert_eq!(with[Step::TopLayerModification as usize].0.last().unwrap(), "gems:geode");

    // the `minecraft:biome` rule agrees
    let id = |name: &str| name.parse::<Identifier>().unwrap();
    assert_eq!(features.allowed(desert, &id("gems:opal")), Some(true));
    assert_eq!(features.allowed(forest, &id("gems:opal")), None);
    assert_eq!(features.allowed(desert, &id("minecraft:ore_diamond")), Some(false));
    assert_eq!(features.allowed(plains, &id("minecraft:ore_diamond")), None);
}

/// The ore's own numbers come out as vanilla would write them.
#[test]
fn an_ore_is_two_files_and_a_file_wins() {
    let mut registry = Registry::new_vanilla();
    let mine = json!({ "feature": "gems:ruby", "placement": [{ "type": "minecraft:count", "count": 99 }] });
    let (errors, _) = registered(&mut registry, &[file("data/gems/worldgen/placed_feature/ruby.json", &mine)], |reg| {
        reg.ore("ruby").replaces("#minecraft:stone_ore_replaceables", "minecraft:emerald_ore").replaces("minecraft:sand", "minecraft:gold_ore").vein(5).hidden(0.5).register();
    });
    assert!(errors.is_empty(), "{errors:#?}");
    let key: Identifier = "gems:ruby".parse().unwrap();
    let feature = registry.configured_features.by_key(&key).unwrap();
    let ConfiguredFeatureKind::Ore(ore) = &feature.kind else { panic!("{feature:?}") };
    assert_eq!((ore.size, ore.discard_chance_on_air_exposure, ore.targets.len()), (5, 0.5, 2));
    assert_eq!(ore.targets[1].state.block.key.path, "gold_ore");
    assert_eq!(registry.placed_features.by_key(&key).unwrap().data.placement.len(), 1, "the file's");
    registry.freeze();
}

/// Vanilla's other features point straight at a replaced one.
#[test]
fn a_replaced_feature_is_found_by_its_old_address() {
    let mut registry = Registry::new_vanilla();
    let oak = Identifier::vanilla_static("oak");
    let (old, id) = (registry.configured_features.by_key(&oak).unwrap(), registry.configured_features.id_from_key(&oak));
    let placed = Identifier::vanilla_static("ore_diamond");
    let old_placed = registry.placed_features.by_key(&placed).unwrap();
    let files = [
        file("data/minecraft/worldgen/feature/oak.json", &json!({ "type": "minecraft:no_op" })),
        file("data/minecraft/worldgen/placed_feature/ore_diamond.json", &json!({ "feature": "minecraft:oak", "placement": [] })),
    ];
    let (errors, features) = registered(&mut registry, &files, |_| {});
    assert!(errors.is_empty(), "{errors:#?}");
    assert!(matches!(features.kinds[&address(&old.kind)], ConfiguredFeatureKind::NoOp));
    assert!(features.placed[&address(&old_placed.data)].placement.is_empty());
    assert_eq!(registry.configured_features.id_from_key(&oak), id, "it keeps its number");
    assert!(matches!(registry.configured_features.by_key(&oak).unwrap().kind, ConfiguredFeatureKind::NoOp));
    // what a sapling holds is the same entry
    assert_eq!(address(&vanilla_placed_features::ORE_DIAMOND.data), address(&old_placed.data));
    registry.freeze();
}

/// Everything that would stop the server while a chunk is made is an error at start.
#[test]
fn mistakes_are_named_at_start() {
    let feature = |json: Value| ("data/gems/worldgen/feature/x.json", json);
    let placed = |placement: Value| ("data/gems/worldgen/placed_feature/x.json", json!({ "feature": "minecraft:oak", "placement": placement }));
    let simple = |provider: Value| feature(json!({ "type": "minecraft:simple_block", "to_place": provider }));
    let ore = |target: Value| feature(json!({ "type": "minecraft:ore", "size": 4, "discard_chance_on_air_exposure": 0.0, "targets": [{ "state": "minecraft:stone", "target": target }] }));
    for ((path, json), want) in [
        (simple(json!({ "id": "gems:rubby" })), "there's no block \"gems:rubby\""),
        (simple(json!({ "id": "minecraft:oak_log", "properties": { "axes": "x" } })), "has no property \"axes\""),
        (simple(json!({ "id": "minecraft:oak_log", "properties": { "axis": "w" } })), "\"axis\" can't be \"w\""),
        (simple(json!({ "type": "minecraft:wieghted", "entries": [] })), "to_place: SteelMC has no \"minecraft:wieghted\" here"),
        (simple(json!({ "type": "minecraft:rotated_block" })), "to_place: SteelMC has no \"minecraft:rotated_block\" here, or one of its fields"),
        (feature(json!({ "type": "minecraft:ore", "size": 4 })), "\"minecraft:ore\": missing field"),
        (feature(json!({ "type": "minecraft:simple_random_selector", "features": [] })), "`features` is empty"),
        (feature(json!({ "type": "minecraft:simple_random_selector", "features": ["minecraft:ore_diamond"] })), "that has a `minecraft:biome` rule"),
        (feature(json!({ "type": "minecraft:simple_random_selector", "features": ["gems:none"] })), "no placed feature \"gems:none\""),
        (ore(json!({ "predicate_type": "minecraft:random_block_match", "block": "minecraft:stone", "probability": 0.5 })), "SteelMC only knows"),
        (ore(json!({ "predicate_type": "minecraft:tag_match", "tag": "gems:no_tag" })), "block tag \"#gems:no_tag\" doesn't exist"),
        (feature(json!({ "type": "minecraft:nothing_like_it" })), "nothing_like_it"),
        (placed(json!([{ "type": "minecraft:rarity_filter", "chance": 0 }])), "it must be 1 or more"),
        (placed(json!([{ "type": "minecraft:count", "count": { "type": "minecraft:uniform", "min_inclusive": 5, "max_inclusive": 1 } }])), "the lower one comes first"),
        (placed(json!([{ "type": "minecraft:in_square" }, { "type": "minecraft:in_circle" }])), "placement[1]: SteelMC has no \"minecraft:in_circle\""),
        (("data/minecraft/worldgen/feature/nothing.json", json!({ "type": "minecraft:no_op" })), "there's no feature \"minecraft:nothing\" to replace"),
    ] {
        let (errors, _) = registered(&mut Registry::new_vanilla(), &[file(path, &json)], |_| {});
        assert!(errors.len() == 1 && errors[0].contains(want), "{want}: {errors:#?}");
    }
    // a loop is told once, with the way around
    let through = |to: &str| json!({ "type": "minecraft:simple_random_selector", "features": [{ "feature": to, "placement": [] }] });
    let files = [file("data/gems/worldgen/feature/a.json", &through("gems:b")), file("data/gems/worldgen/feature/b.json", &through("gems:a"))];
    let (errors, _) = registered(&mut Registry::new_vanilla(), &files, |_| {});
    assert!(errors.len() == 1 && errors[0].contains("feature gems:a -> feature gems:b -> feature gems:a"), "{errors:#?}");
    // and in code
    let (errors, _) = registered(&mut Registry::new_vanilla(), &[], |reg| {
        reg.ore("a").vein(65).register();
        reg.ore("b").replaces("minecraft:stone", "minecraft:gold_ore").between(5, 1).one_in(0).hidden(2.0).register();
        reg.generate("ore_diamond", Step::UndergroundOres, "minecraft:dessert");
        reg.dont_generate("minecraft:ore_diamond", "#minecraft:is_dessert");
    });
    assert_eq!(errors.len(), 5 + 2, "{errors:#?}");
    for want in ["replaces nothing", "65 blocks", "the lowest comes first", "one in 0", "hidden 2", "no biome \"minecraft:dessert\"; did you mean \"minecraft:desert\"", "no biome tag \"#minecraft:is_dessert\""] {
        assert!(errors.iter().any(|e| e.contains(want)), "{want}: {errors:#?}");
    }
}

/// The world with Example Gems' ore is vanilla's with ruby ore in it. Slow, as SteelMC's own test it's made of: run by
/// name, with `STEEL_HASH_DEBUG_CHUNK` and `STEEL_HASH_DEBUG_DIMENSION` for a few of its chunks.
#[test]
#[ignore = "makes chunks twice; run by name"]
fn the_ore_only_adds_itself() {
    use crate::worldgen::chunk_stage_hashes::chunk_stage_hashes_inner;
    // A building of a mod's would be blocks too.
    steel_worldgen::weld::only_vanilla(true);
    let run = |vanilla: bool| {
        ONLY_VANILLA.store(vanilla, Ordering::Relaxed);
        *WATCHED.lock().unwrap() = Some(Vec::new());
        let done = std::thread::Builder::new().stack_size(16 << 20).spawn(chunk_stage_hashes_inner).unwrap().join();
        assert!(done.is_ok() || !vanilla, "SteelMC's own test fails");
        WATCHED.lock().unwrap().take().unwrap()
    };
    let (vanilla, ours) = (run(true), run(false));
    assert_eq!(vanilla.len(), ours.len());
    let ruby = REGISTRY.blocks.by_key(&"example_gems:ruby_ore".parse().unwrap()).expect("Example Gems is woven");
    let (mut ores, mut others) = (0, BTreeMap::<String, u32>::new());
    for (before, after) in vanilla.iter().zip(&ours) {
        for (a, b) in before.iter().zip(after).filter(|(a, b)| a != b) {
            let (a, b) = (REGISTRY.blocks.by_state_id(*a).unwrap(), REGISTRY.blocks.by_state_id(*b).unwrap());
            if std::ptr::eq(b, ruby) {
                ores += 1;
            } else {
                *others.entry(format!("{} -> {}", a.key, b.key)).or_default() += 1;
            }
        }
    }
    println!("{ores} ruby ore in {} looks at chunks; else: {others:?}", ours.len());
    assert!(ores > 0);
    assert!(others.values().sum::<u32>() * 20 <= ores, "{others:?}");
}
