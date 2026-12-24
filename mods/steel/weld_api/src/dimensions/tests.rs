//! Tests of mods' dimensions (step9j.md, 9j-4).

use steel_registry::biome::BiomeRef;
use steel_registry::dimension_type::BedRuleValue;
use steel_registry::{REGISTRY, Registry};
use steel_worldgen::biomes::BiomeSourceKind;

use super::*;
use crate::bootstrap::init_globals;
use crate::chunk_saver::registry::WorldStorageRegistry;
use crate::config::WorldsConfig;
use crate::mods::weld_api::biomes::tests::registered;

pub(super) fn key(name: &str) -> Identifier {
    name.parse().unwrap()
}

/// Registers `code` as the mod `gems`, dimensions too.
pub(super) fn made<'a>(registry: &'a mut Registry, code: impl FnOnce(&mut Registrar<'_>)) -> Registrar<'a> {
    let mut reg = registered(registry, &[], code);
    apply(&mut reg);
    reg
}

pub(super) fn depths() -> &'static Dimension {
    init_globals();
    one(&key("example_gems:ruby_depths")).expect("Example Gems has it")
}

#[test]
fn a_dimension_is_like_its_land() {
    let mut registry = Registry::new_vanilla();
    let reg = made(&mut registry, |reg| {
        reg.dimension("plain").land(Land::Overworld).register();
        reg.dimension("dark").land(Land::Overworld).sky(0x20_00_08).fog(0x40_10_18).night().beds(false).anchors(true).register();
        reg.dimension("cellar").land(Land::Overworld).no_sky().light(0.5).clouds(false).register();
        reg.dimension("isles").land(Land::End).day().scale(4.0).register();
        reg.dimension("pit").land(Land::Nether).fog(0x10_20_30).water_evaporates().register();
    });
    assert!(reg.errors.is_empty(), "{:?}", reg.errors);
    let types = &reg.registry.dimension_types;
    let of = |name: &str| types.by_key(&Identifier::new("gems", name.to_owned())).unwrap();
    let plain = of("plain");
    let kind = |t: DimensionTypeRef| format!("{t:?}").replace("gems", "minecraft");
    let vanillas = DimensionType { mood_sound: None, background_music: None, ..super::kind(&DimensionSpec::default(), key("minecraft:plain"), &OVERWORLD, OVERWORLD.timelines) };
    assert_eq!(kind(plain), format!("{vanillas:?}"));
    let dark = of("dark");
    assert_eq!((dark.timelines, dark.fixed_time, dark.respawn_anchor_works), (Some("gems:dark"), None, true));
    assert_eq!(dark.bed_rule.can_sleep, BedRuleValue::Never);
    let night = reg.registry.timelines.by_key(&key("gems:dark")).unwrap();
    let track = |t: &Timeline, name: &str| t.tracks.iter().find(|t| t.name == name).map(|t| (t.modifier, format!("{:?}", t.keyframes[0].value)));
    assert_eq!(track(night, "minecraft:gameplay/sky_light_level"), Some((Some("multiply"), "Float(0.26666668)".into())));
    assert_eq!(track(night, "minecraft:gameplay/monsters_burn"), Some((Some("or"), "Bool(false)".into())));
    assert_eq!(track(night, "minecraft:visual/sun_angle"), Some((None, "Float(180.0)".into())));
    assert_eq!(track(night, "minecraft:visual/sky_color"), Some((None, "String(\"#200008\")".into())), "as said, not darkened");
    let cellar = of("cellar");
    assert!(!cellar.has_skylight && cellar.timelines.is_none() && cellar.ambient_light == 0.5 && cellar.fixed_time.is_some());
    let isles = of("isles");
    assert!(!isles.has_ender_dragon_fight && isles.coordinate_scale == 4.0 && isles.height == THE_END.height);
    let noon = reg.registry.timelines.by_key(&key("gems:isles")).unwrap();
    assert_eq!(track(noon, "minecraft:gameplay/sky_light_level").unwrap().1, "Float(1.0)");
    // The Nether keeps its own; the colour lies over the biomes'.
    assert_eq!(of("pit").timelines, THE_NETHER.timelines);
    assert_eq!(reg.registry.timelines.by_key(&key("gems:pit")).unwrap().tracks.len(), 1);
}

/// What the players' game gets is vanilla's own file, but for what differs.
#[test]
fn players_get_the_lands_file() {
    init_globals();
    let [overworld, nether, end] = ["overworld", "the_nether", "the_end"].map(|n| vanillas_file(TYPES, n).unwrap());
    let mut same = overworld.clone();
    describe(&DimensionSpec::default(), Land::Overworld, &mut same, &overworld, &nether);
    assert_eq!(same, overworld);
    let mut isles = end.clone();
    let day = DimensionSpec { always: Some(Always::Day), ..DimensionSpec::default() };
    describe(&day, Land::End, &mut isles, &overworld, &nether);
    assert!(!isles.contains_key("skybox"));
    assert_eq!(isles["attributes"]["minecraft:visual/sky_color"], overworld["attributes"]["minecraft:visual/sky_color"]);
    let tracks = tracks(&day, &vanillas_file(TIMELINES, "day").unwrap());
    assert_eq!(tracks.len(), vanillas_file(TIMELINES, "day").unwrap()["tracks"].as_object().unwrap().len());
}

#[test]
fn another_mods_may_be_missing() {
    let mut registry = Registry::new_vanilla();
    let reg = made(&mut registry, |reg| {
        reg.dimension("d")
            .land(Land::Overworld)
            .biome("minecraft:plains", 1)
            .biome("other:marsh", 5)
            .if_there()
            .replaces("minecraft:stone", "other:slate")
            .if_there()
            .replaces("minecraft:dirt", "minecraft:mud")
            .if_there()
            .register();
        reg.dimension("e").land(Land::Overworld).biome("other:marsh", 5).biome("minecraft:plains", 1).if_there().register();
    });
    assert!(reg.errors.len() == 1 && reg.errors[0].contains("\"gems:e\"") && reg.errors[0].contains("other:marsh"), "{:?}", reg.errors);
    assert!(reg.out.dimensions[0].ground.is_some(), "the last one is there");
}

#[test]
fn mistakes_are_named() {
    let mut registry = Registry::new_vanilla();
    let reg = made(&mut registry, |reg| {
        reg.dimension("no_land").register();
        reg.dimension("twice").land(Land::End).register();
        reg.dimension("twice").land(Land::End).register();
        reg.dimension("a").land(Land::Overworld).biome("minecraft:plain", 1).biome("minecraft:nether_wastes", 0).light(2.0).register();
        reg.dimension("b").land(Land::Nether).night().scale(0.0).sky(0x1_00_00_00).replaces("minecraft:stoen", "minecraft:stone").register();
        reg.biome("wastes").copy_of("minecraft:nether_wastes").register();
        reg.dimension("c").land(Land::Overworld).biome("wastes", 1).register();
        reg.biome("cave").copy_of("minecraft:lush_caves").in_caves_of("cc", 0.5).in_caves_of("b", 0.5).register();
    });
    let all = reg.errors.join("\n");
    for part in [
        "dimension \"gems:no_land\": which land",
        "\"gems:twice\" is registered twice",
        "there's no biome \"minecraft:plain\"; did you mean \"minecraft:plains\"?",
        "\"minecraft:nether_wastes\" isn't one of this land's; make a copy",
        "a weight of 0",
        "light: 2 isn't",
        "the Nether's land has a roof",
        "scale: 0 isn't",
        "sky: 0x1000000 isn't a colour",
        "there's no block \"minecraft:stoen\"",
        "\"wastes\" is a copy of one from another land",
        "in_caves_of: there's no dimension \"cc\"",
        "in_caves_of \"b\": only the overworld's land",
    ] {
        assert!(all.contains(part), "{part}\n--\n{all}");
    }
}

/// `Example Gems`' dimension: its own biomes on dry land, the sea where it was, and none of it in the overworld.
#[test]
fn its_biomes_are_in_its_land_only() {
    let d = depths();
    let seed = 0x5eed_0fd1_u64;
    let source = BiomeSourceKind::overworld(seed);
    let all = |f: &mut dyn FnMut(BiomeRef, BiomeRef)| {
        let (mut with, mut without) = (source.chunk_sampler(), source.chunk_sampler());
        for (x, z) in (-150..150).flat_map(|x| (-150..150).map(move |z| (x * 8, z * 8))) {
            // High up: inside a hill are its caves.
            f(gen_table::without_mods(|| without.sample(x, 60, z)), with.sample(x, 60, z));
        }
    };
    let grove = REGISTRY.biomes.by_key(&key("example_gems:ruby_grove")).unwrap();
    let forest = REGISTRY.biomes.by_key(&key("minecraft:dark_forest")).unwrap();
    // Before there is a world of this seed it's an overworld like any other.
    let mut groves = 0;
    all(&mut |_, now| groves += u32::from(std::ptr::eq(now, grove)));
    gen_table::add_dimension(d.land.into(), seed, d.row);
    let (mut a, mut b, mut wet, mut land) = (0_u32, 0_u32, 0_u32, 0_u32);
    all(&mut |theirs, now| {
        if ["ocean", "river", "beach", "shore"].iter().any(|w| theirs.key.path.contains(w)) {
            assert!(std::ptr::eq(theirs, now), "{}", now.key);
            wet += 1;
            return;
        }
        land += 1;
        a += u32::from(std::ptr::eq(now, grove));
        b += u32::from(std::ptr::eq(now, forest));
        assert!(std::ptr::eq(now, grove) || std::ptr::eq(now, forest), "{}", now.key);
    });
    assert!(wet > 1000 && land > 10_000, "{wet} {land}");
    let share = f64::from(a) / f64::from(land);
    assert!((0.55..0.95).contains(&share), "three to one, but {share}: {a} {b}");
    assert!(groves < a / 3, "in the overworld it's a tenth of the forests: {groves}");
    // Structures ask what there can be.
    let possible = source.possible_biomes();
    assert!(possible.contains(&grove.key) && possible.contains(&forest.key));
    // Another seed isn't it.
    assert!(gen_table::row(gen_table::Land::Nether, seed).is_none_or(|r| !std::ptr::eq(r, d.row)));
}

fn config(text: &str) -> Result<ResolvedWorldsConfig, String> {
    init_globals();
    let config: WorldsConfig = toml::from_str(text).unwrap();
    config.validate_and_resolve(&WorldGeneratorRegistry::new_with_builtins().unwrap(), &WorldStorageRegistry::new_with_builtins().unwrap())
}

const MAIN: &str = "save_path = \"nowhere\"\nseed = \"1\"\n[domains.minecraft]\ndefault = true\n[[domains.minecraft.worlds]]\nname = \"overworld\"\ngenerator = \"minecraft:overworld\"\ndefault = true\n";

#[test]
fn its_world_is_beside_the_others() {
    let d = depths();
    let mut plain = config(MAIN).unwrap();
    let found = add_worlds(dimensions(), &mut plain, &BTreeMap::new());
    let w = plain.worlds.iter().find(|w| w.generator == d.key).expect("a world of its own");
    assert_eq!((w.key.to_string().as_str(), w.domain.as_str()), ("minecraft:example_gems.ruby_depths", "minecraft"));
    assert!(plain.domains[0].worlds.contains(&w.key) && found.iter().any(|f| f.world == w.key));
    assert_ne!(w.seed, plain.worlds[0].seed);
    assert_eq!(w.generator_config.dimension_type().key, d.key);

    // Listed: where and with which seed the admin says, once.
    let listed = format!("{MAIN}[[domains.minecraft.worlds]]\nname = \"depths\"\ngenerator = \"example_gems:ruby_depths\"\n[[domains.minecraft.worlds]]\nname = \"other\"\ngenerator = \"example_gems:ruby_depths\"\nseed = \"9\"\n");
    let mut listed = config(&listed).unwrap();
    add_worlds(dimensions(), &mut listed, &BTreeMap::new());
    let its: Vec<_> = listed.worlds.iter().filter(|w| w.generator == d.key).collect();
    assert_eq!(its.iter().map(|w| w.name.as_str()).collect::<Vec<_>>(), ["depths", "other"]);
    assert_eq!(its[0].seed, w.seed, "the default world's, mixed");
    assert_ne!(its[1].seed, its[0].seed);
    let why = config(&format!("{MAIN}[[domains.minecraft.worlds]]\nname = \"depths\"\ngenerator = \"example_gems:ruby_depths\"\nconfig = {{ a = 1 }}\n")).unwrap_err();
    assert!(why.contains("takes no config"), "{why}");

    // Started over with other hills.
    let mut again = config(MAIN).unwrap();
    again.worlds[0].seed = plain.worlds[0].seed;
    add_worlds(dimensions(), &mut again, &[(d.key.to_string(), 7)].into());
    assert_ne!(again.worlds.last().unwrap().seed, plain.worlds.last().unwrap().seed);

    // An older world: the seed it was made with counts, not what worlds.toml says now.
    let dir = std::env::temp_dir().join(format!("weld_dimension_{}", std::process::id()));
    let at = dir.join("minecraft/worlds/overworld");
    std::fs::create_dir_all(&at).unwrap();
    std::fs::write(at.join("level.toml"), "seed = 77\n").unwrap();
    plain.save_path.clone_from(&dir);
    assert_eq!(saved_seed(&dir, &plain.worlds[0]), 77);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The whole of it on SteelMC's own generator: its type, its hills, its stone, no structures where it says so.
#[test]
fn its_generator_makes_its_land() {
    use crate::worldgen::generator::ChunkGenerator as _;

    let d = depths();
    let pool = Arc::new(rayon::ThreadPoolBuilder::new().num_threads(2).build().unwrap());
    let generators = WorldGeneratorRegistry::new_with_builtins().unwrap();
    let empty = toml::Value::Table(toml::Table::new());
    let ours = generators.validate_config(&d.key, &empty).unwrap();
    let seed = seed_of(42, &d.key);
    let made = generators.create(None, &ours, seed, Arc::clone(&pool)).unwrap();
    assert!(std::ptr::eq(made.dimension_type, d.kind));
    assert_eq!((made.sea_level, made.is_flat), (63, false));
    assert_eq!((made.generator.min_y(), made.generator.gen_depth()), (OVERWORLD.min_y, OVERWORLD.height));
    assert!(ground_of(obfuscate_biome_seed(seed)).is_some(), "stone is another there");
    assert!(ground_of(obfuscate_biome_seed(42)).is_none());
    let sets = || steel_worldgen::structure::placement::load_vanilla_structure_sets().len();
    assert!(gen_table::without_structures(sets) == 0 && sets() > 10);
}
