//! Tests of mods' biomes (step9j.md).

use std::borrow::Cow;

use steel_registry::vanilla_biomes;
use steel_worldgen::biomes::BiomeSourceKind;
use steel_worldgen::weld::{self, row};

use super::*;
use crate::bootstrap::init_globals;
use crate::entity::ENTITIES;
use crate::worldgen::feature::FeatureDecorationRunner;

pub(super) fn key(name: &str) -> Identifier {
    name.parse().unwrap()
}

fn file(path: &str, json: &Value) -> DataFile {
    DataFile { owner: "gems", path: path.into(), bytes: Cow::Owned(json.to_string().into_bytes()), lenient: false }
}

/// Registers `code` and `files` as the mod `gems`, as `data_and_late_pass` does; the registrar with what came of it.
pub(in crate::mods::weld_api) fn registered<'a>(registry: &'a mut Registry, files: &[DataFile], code: impl FnOnce(&mut Registrar<'_>)) -> Registrar<'a> {
    init_globals();
    let mut reg = Registrar::new(registry);
    reg.owner = "gems";
    code(&mut reg);
    super::super::features::apply(&mut reg, files);
    apply(&mut reg, files);
    reg.resolve_tags(false);
    place(&mut reg, false);
    reg.resolve_tags(true);
    place(&mut reg, true);
    super::super::features::biomes(&mut reg);
    reg
}

/// Our reader against SteelMC's own, on every biome vanilla has.
#[test]
fn every_vanilla_file_reads_as_steelmc_built_it() {
    init_globals();
    let mut seen = 0;
    for (id, theirs) in REGISTRY.biomes.iter().filter(|(_, b)| b.key.namespace == Identifier::VANILLA_NAMESPACE) {
        let json = vanillas_file(&theirs.key).unwrap_or_else(|| panic!("no file for {}", theirs.key));
        let mut reader = Reader { registry: &REGISTRY, wrong: Vec::new() };
        let ours = reader.biome(&theirs.key, &json);
        let creatures = reader.creatures(&json);
        assert!(reader.wrong.is_empty(), "{}: {:?}", theirs.key, reader.wrong);
        let _ = ours.id.set(id);
        assert_eq!(format!("{ours:?}"), format!("{theirs:?}"));
        let known: Vec<_> = ENTITIES.worldgen_creature_spawns(theirs).iter().map(|s| s.creature.placement.entity_type.key.clone()).collect();
        assert!(known.iter().all(|k| creatures.iter().any(|c| c.mob == *k)), "{}: {known:?}", theirs.key);
        seen += 1;
    }
    assert!(seen > 60, "{seen}");
}

/// What a player's game gets for a plain copy is the file itself, but for what the game doesn't know.
#[test]
fn players_get_all_of_a_biome() {
    init_globals();
    let json = vanillas_file(&key("minecraft:basalt_deltas")).unwrap();
    let sent = for_players(&json);
    let attributes = sent["attributes"].as_object().unwrap();
    assert!(attributes.contains_key(PARTICLES) && attributes.contains_key(SOUNDS) && !attributes.contains_key(MOBS), "{attributes:?}");
    assert_eq!(sent["effects"], json["effects"]);
    assert!(sent.get("features").is_none());

    let grove = REGISTRY.biomes.by_key(&key("example_gems:ruby_grove")).expect("Example Gems has it");
    assert_eq!((grove.effects.sky_color, grove.effects.grass_color), (0xe0_a0_b8, Some(0xb0_40_60)));
}

#[test]
fn calls_and_files_are_laid_over_the_copy() {
    let mut registry = Registry::new_vanilla();
    let more = json!({ "downfall": 0.25, "attributes": { "minecraft:visual/fog_color": "#010203" } });
    let reg = registered(&mut registry, &[file("data/gems/worldgen/biome/glade.json", &more)], |reg| {
        let glade = reg
            .biome("glade")
            .copy_of("dark_forest")
            .instead_of("minecraft:plains", 0.5)
            .grass(0x40_50_60)
            .fog(0xff_ff_ff)
            .downfall(1.0)
            .snow()
            .hum("minecraft:ambient.crimson_forest.loop")
            .no_creatures()
            .creature("minecraft:cow", 3, 2..=5)
            .generate("minecraft:amethyst_geode", Step::LocalModifications)
            .dont_generate("minecraft:ore_diamond")
            .in_tag("minecraft:is_savanna")
            .register();
        reg.migrate_rename("oldest_glade", glade);
        reg.migrate_rename("old_glade", glade);
        reg.biome("bare").copy_of("minecraft:plains").in_caves(0.1).no_structures().register();
        // The copied biome's own changes aren't ours; a tag's are.
        reg.generate("minecraft:desert_well", Step::SurfaceStructures, "#minecraft:is_overworld");
    });
    assert!(reg.errors.is_empty(), "{:#?}", reg.errors);
    let biomes = &reg.registry.biomes;
    let glade = biomes.by_key(&key("gems:glade")).unwrap();
    assert_eq!((glade.downfall, glade.temperature, glade.has_precipitation), (0.25, 0.0, true), "the file wins over the call");
    assert_eq!((glade.effects.fog_color, glade.effects.grass_color), (0x01_02_03, Some(0x40_50_60)));
    assert!(matches!(glade.effects.grass_color_modifier, GrassColorModifier::None), "the dark forest mixes its own in");
    assert!(glade.effects.mood_sound.is_some() && glade.effects.ambient_sound.is_some());
    assert!(glade.features[Step::LocalModifications as usize].contains(&key("minecraft:amethyst_geode")));
    assert!(!glade.features.iter().flatten().any(|f| *f == key("minecraft:ore_diamond")));
    for old in ["gems:oldest_glade", "gems:old_glade"] {
        assert!(biomes.by_key(&key(old)).is_some_and(|b| std::ptr::eq(b, glade)), "{old}");
    }
    let is = |name: &str, tag: &str| biomes.is_in_tag(biomes.by_key(&key(name)).unwrap(), &key(tag));
    assert!(is("gems:glade", "minecraft:is_overworld") && is("gems:glade", "minecraft:is_savanna") && is("gems:glade", "minecraft:is_forest"));
    assert!(is("gems:glade", "minecraft:has_structure/woodland_mansion") && is("gems:glade", "minecraft:has_structure/mineshaft"));
    assert!(is("gems:bare", "minecraft:is_overworld") && !is("gems:bare", "minecraft:has_structure/mineshaft"));
    let made = &reg.out.biomes.made[0];
    assert_eq!(made.creatures, [Creature { mob: key("minecraft:cow"), weight: 3, group: (2, 5), asked: true }]);
    assert_eq!((made.base.to_string().as_str(), &made.lands[..]), ("minecraft:dark_forest", &[Land::Overworld][..]));
    assert_eq!(reg.out.features.allowed(made.id, &key("minecraft:desert_well")), Some(true), "over the whole overworld");
    let mut packets = vec![steel_protocol::packets::config::CRegistryData {
        registry: Identifier::vanilla_static(FOLDER),
        entries: vec![steel_protocol::packets::config::RegistryEntry { id: key("gems:glade"), data: None }],
    }];
    super::super::data::entries::put(&reg.out.data, &mut packets);
    let data = format!("{:?}", packets[0].entries[0].data);
    assert!(data.contains("#010203") && data.contains("visual/fog_color") && data.contains("#405060"), "{data}");
}

#[test]
fn mistakes_are_named() {
    let mut registry = Registry::new_vanilla();
    let files = [
        file("data/gems/worldgen/biome/lost.json", &json!({})),
        file("data/gems/worldgen/biome/odd.json", &json!({ "effects": { "water_color": "blue" }, "features": [["minecraft:ore_dimond"]] })),
    ];
    let reg = registered(&mut registry, &files, |reg| {
        reg.biome("none").instead_of("minecraft:plains", 1.5).register();
        reg.biome("typo").copy_of("minecraft:dessert").register();
        reg.biome("odd").copy_of("minecraft:plains").instead_of("minecraft:plians", 0.1).instead_of("#minecraft:is_nowhere", 0.1).register();
        reg.biome("mobs").copy_of("minecraft:plains").creature("minecraft:cwo", 1, 1..=1).creature("minecraft:pig", 0, 3..=1).music("minecraft:music.nope").register();
        reg.biome("mobs").copy_of("minecraft:plains").register();
        reg.biome("far").copy_of("minecraft:plains").generate("minecraft:ore_dimond", Step::UndergroundOres).instead_of("minecraft:plians", 0.1).instead_of("#minecraft:is_nowhere", 0.1).register();
    });
    let all = reg.errors.join("\n");
    for part in ["a copy of which biome", "1.5 isn't", "desert", "registered twice", "\"blue\"", "no mob \"minecraft:cwo\"", "weight of 0", "music.nope", "a biome's file goes with a call", "ore_diamond", "minecraft:plains", "no biome tag \"#minecraft:is_nowhere\""] {
        assert!(all.contains(part), "{part}\n{all}");
    }
}

fn place_of(biome: BiomeRef, name: u64, instead: &[(BiomeRef, f32)], caves: f32) -> Place {
    let mut shares = vec![0.0; 100];
    for (b, share) in instead {
        shares[b.id()] = *share;
    }
    Place { biome, name, size: 400, instead: shares, caves }
}

/// The share is one of the land, patches are wide, and every order and thread sees the same.
#[test]
fn patches_take_their_share() {
    init_globals();
    let (plains, desert, forest): (BiomeRef, BiomeRef, BiomeRef) = (&vanilla_biomes::PLAINS, &vanilla_biomes::DESERT, &vanilla_biomes::FOREST);
    let ours = REGISTRY.biomes.by_key(&key("example_gems:ruby_grove")).unwrap();
    let caves = REGISTRY.biomes.by_key(&key("example_gems:ruby_caves")).unwrap();
    let row = Row::new(vec![place_of(ours, 1, &[(plains, 0.1), (forest, 0.5)], 0.0), place_of(caves, 2, &[], 0.3)], Vec::new());
    let side = 4000; // 16,000 blocks
    let share = |theirs: BiomeRef, which: BiomeRef, deep: bool| {
        let all: Vec<_> = (0..side).step_by(16).flat_map(|x| (0..side).step_by(16).map(move |z| (x - side / 2, z - side / 2))).collect();
        all.iter().filter(|(x, z)| row.choose(7, theirs, *x, *z, deep) == which).count() as f64 / all.len() as f64
    };
    let (a, b) = (share(plains, ours, false), share(forest, ours, false));
    assert!((a - 0.1).abs() < 0.03 && (b - 0.5).abs() < 0.05, "{a} {b}");
    assert!((share(desert, caves, true) - 0.3).abs() < 0.05 && share(desert, caves, false) == 0.0);
    assert!(share(plains, caves, true) > 0.25, "in the caves before in place of plains");
    // The same however it's asked, and few borders.
    let asked = |x: i32, z: i32| row.choose(7, forest, x, z, false) == ours;
    let forwards: Vec<bool> = (0..4000).map(|x| asked(x, 33)).collect();
    let backwards = std::thread::scope(|s| s.spawn(|| { let mut v: Vec<bool> = (0..4000).rev().map(|x| asked(x, 33)).collect(); v.reverse(); v }).join().unwrap());
    assert_eq!(forwards, backwards);
    let borders = forwards.windows(2).filter(|w| w[0] != w[1]).count();
    assert!((8..80).contains(&borders), "{borders} borders in 16,000 blocks");
}

/// The world as it's made: Example Gems' grove stands only where vanilla has a forest, all else is SteelMC's, strongholds too.
#[test]
fn the_worlds_other_land_stays() {
    init_globals();
    let source = BiomeSourceKind::overworld(13579);
    let look = || {
        let mut sampler = source.chunk_sampler();
        let mut out = Vec::new();
        for x in (-1600..1600).step_by(16) {
            for z in (-1600..1600).step_by(16) {
                out.extend([-10, 10, 20].map(|y| sampler.sample(x, y, z)));
            }
        }
        out
    };
    let with = look();
    let without = weld::without_mods(look);
    let (grove, caves) = (key("example_gems:ruby_grove"), key("example_gems:ruby_caves"));
    let mut found = (0, 0);
    for (ours, theirs) in with.iter().zip(&without) {
        if ours.key == grove {
            assert!(theirs.has_tag(&key("minecraft:is_forest")), "{}", theirs.key);
            found.0 += 1;
        } else if ours.key == caves {
            assert!(!CAVES.contains(&&*theirs.key.path));
            found.1 += 1;
        } else if ours.key.namespace == Identifier::VANILLA_NAMESPACE {
            assert_eq!(ours.key, theirs.key);
        }
    }
    assert!(found.0 > 20 && found.1 > 200, "{found:?} of {}", with.len());
    assert!(source.possible_biomes().contains(&grove));
    let mut random = steel_utils::random::legacy_random::LegacyRandom::from_seed(1);
    assert_eq!(source.find_biome_horizontal(0, 0, 6400, &|b: BiomeRef| b.key == grove, &mut random), None, "strongholds don't see it");
    assert!(row(Land::Overworld, 0).is_some(), "and the mark is gone again");
    assert!(row(Land::Nether, 0).is_none());
}

/// Its trees, ores and animals: it isn't a stranger to what decorates a chunk.
#[test]
fn it_has_the_features_and_animals_of_its_copy() {
    init_globals();
    let _alone = super::super::features::tests::one_world_at_a_time();
    let runner = |source: BiomeSourceKind| FeatureDecorationRunner::new(&source.possible_biome_refs(), &REGISTRY);
    let overworld = runner(BiomeSourceKind::overworld(0));
    let id = |name: &str| REGISTRY.biomes.id_from_key(&key(name)).unwrap();
    let (grove, forest, caves) = (id("example_gems:ruby_grove"), id("minecraft:forest"), id("example_gems:ruby_caves"));
    assert!(overworld.source_biome_lookup[grove]);
    let names = |biome: usize| -> Vec<Vec<String>> {
        let of = |s: &crate::worldgen::feature::sorter::FeatureStepData| s.feature_indices_by_biome_id.get(&biome).map(|l| l.iter().map(|i| s.features[*i].key.to_string()).collect()).unwrap_or_default();
        overworld.sorter.steps.iter().map(of).collect()
    };
    assert_eq!(names(grove), names(forest), "the same, at vanilla's numbers");
    let ores = &names(caves)[Step::UndergroundOres as usize];
    assert_eq!(ores.iter().filter(|o| *o == "example_gems:ruby_ore_rich").count(), 1, "{ores:?}");
    assert!(!runner(BiomeSourceKind::nether(0)).source_biome_lookup.get(grove).copied().unwrap_or(false));
    assert!(!runner(BiomeSourceKind::fixed(&vanilla_biomes::PLAINS)).source_biome_lookup.get(grove).copied().unwrap_or(false));

    let animals = |id: usize| ENTITIES.worldgen_creature_spawns(REGISTRY.biomes.by_id(id).unwrap()).iter().map(|s| (s.creature.placement.entity_type.key.path.to_string(), s.cumulative_weight)).collect::<Vec<_>>();
    let (ours, theirs) = (animals(grove), animals(forest));
    assert_eq!(ours[..theirs.len()], theirs);
    assert_eq!(ours.last().unwrap(), &("cow".to_owned(), theirs.last().unwrap().1 + 20));

    let mut ground = u16::try_from(grove).unwrap();
    surface_biome(&(), &mut ground);
    assert_eq!(usize::from(ground), forest);
}

/// What the biomes cost a chunk: `cargo test .. -- --ignored --nocapture`.
#[test]
#[ignore = "measures time"]
fn sampler_timing() {
    init_globals();
    let (forest, grove): (BiomeRef, _) = (&vanilla_biomes::FOREST, REGISTRY.biomes.by_key(&key("example_gems:ruby_grove")).unwrap());
    let places = |n: u64| (0..n).map(|i| place_of(grove, i, &[(forest, 0.05)], 0.05)).collect::<Vec<_>>();
    for n in [1, 20] {
        let row = Row::new(places(n), Vec::new());
        let start = std::time::Instant::now();
        let chunks = 500;
        for c in 0..chunks {
            for i in 0..1536 {
                std::hint::black_box(row.choose(7, forest, c * 4 + (i >> 4 & 3), i & 3, i & 64 != 0));
            }
        }
        println!("{n} biomes: {:.1} µs a chunk", start.elapsed().as_secs_f64() * 1e6 / f64::from(chunks));
    }
}
