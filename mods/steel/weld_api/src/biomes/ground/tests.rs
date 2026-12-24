//! Tests of what a mod's biome is made of.

use steel_registry::blocks::block_state_ext::BlockStateExt as _;
use steel_registry::vanilla_blocks;
use steel_worldgen::biomes::BiomeSourceKind;

use super::super::tests::{key, registered};
use super::*;
use crate::bootstrap::init_globals;
use crate::chunk::Chunk;
use crate::chunk::heightmap::HeightmapType;
use crate::worldgen::OverworldGenerator;
use crate::worldgen::chunk_stage_hashes::empty_proto_chunk;

fn blocks(chunk: &Chunk) -> Vec<BlockStateId> {
    let (mut all, mut column) = (Vec::new(), Vec::new());
    for x in 0..16 {
        for z in 0..16 {
            chunk.sections().read_column_into(x, z, &mut column);
            all.extend_from_slice(&column);
        }
    }
    all
}

/// A column from the bottom up: rock, a cave, rock, water or air.
fn column(under_water: bool) -> Vec<BlockStateId> {
    let of = |b: BlockRef, n: usize| vec![b.default_state(); n];
    let above = if under_water { &vanilla_blocks::WATER } else { &vanilla_blocks::AIR };
    [
        of(&vanilla_blocks::BEDROCK, 1),
        of(&vanilla_blocks::STONE, 5),
        of(&vanilla_blocks::AIR, 4),
        of(&vanilla_blocks::STONE, 2),
        of(&vanilla_blocks::DEEPSLATE, 2),
        of(above, 2),
        of(&vanilla_blocks::AIR, 2),
    ]
    .concat()
}

fn names(column: &[BlockStateId]) -> String {
    let short = |s: &BlockStateId| match &*s.get_block().key.path {
        "air" => '.',
        path => path.chars().next().unwrap(),
    };
    column.iter().map(short).collect()
}

#[test]
fn a_column_gets_its_ground() {
    init_globals();
    let mut registry = Registry::new_vanilla();
    let reg = registered(&mut registry, &[], |reg| {
        fn floor<'r, 'a>(b: BiomeBuilder<'r, 'a>) -> BiomeBuilder<'r, 'a> {
            b.copy_of("minecraft:plains").ground("minecraft:moss_block", "minecraft:clay", 2).sea_floor("minecraft:gravel", "minecraft:clay", 1)
        }
        floor(reg.biome("land")).instead_of("minecraft:plains", 0.1).replaces("minecraft:stone", "minecraft:tuff").replaces("#minecraft:base_stone_overworld", "minecraft:andesite").register();
        floor(reg.biome("cave")).in_caves(0.1).register();
    });
    assert!(reg.errors.is_empty(), "{:#?}", reg.errors);
    let ground = |n: usize| reg.out.biomes.made[n].ground.as_ref().unwrap();
    let laid = |n: usize, water: bool, ours: fn(usize) -> bool| {
        let (mut c, mut writes) = (column(water), Vec::new());
        ground(n).lay(&mut c, ours, &mut writes);
        names(&c)
    };
    assert_eq!(names(&column(true)), "bsssss....ssddww..");
    // Everything there is swapped, and the first floor below the sky is laid: moss, then two of clay.
    assert_eq!(laid(0, false, |_| true), "bttttt....tccm....");
    assert_eq!(laid(0, true, |_| true), "bttttt....ttcgww..");
    // A cave biome lays every floor, and only its own blocks.
    assert_eq!(laid(1, false, |_| true), "bssccm....sccm....");
    assert_eq!(laid(1, false, |y| y < 9), "bssccm....ssdd....");
    assert_eq!(laid(1, false, |_| false), names(&column(false)));
}

#[test]
fn grounds_mistakes_are_named() {
    init_globals();
    let mut registry = Registry::new_vanilla();
    let reg = registered(&mut registry, &[], |reg| {
        reg.biome("a").copy_of("minecraft:plains").in_caves(0.1).replaces("minecraft:water", "minecraft:stone").replaces("minecraft:stone", "minecraft:lava").register();
        reg.biome("b").copy_of("minecraft:plains").in_caves(0.1).ground("minecraft:mos_block", "minecraft:short_grass", 2).replaces("#minecraft:no_such", "minecraft:stone").register();
        reg.biome("c").copy_of("minecraft:plains").in_caves(0.1).surface_of("minecraft:basalt_deltas").register();
        reg.biome("d").copy_of("minecraft:plains").in_caves(0.1).ground("minecraft:dirt", "minecraft:dirt", 200).register();
    });
    let all = reg.errors.join("\n");
    for part in ["\"minecraft:water\" isn't something to stand on", "\"minecraft:lava\" isn't", "minecraft:moss_block", "\"minecraft:short_grass\" isn't", "no block tag \"#minecraft:no_such\"", "surface_of \"minecraft:basalt_deltas\"", "200"] {
        assert!(all.contains(part), "{part}\n{all}");
    }
}

/// Two chunks beside each other in the world as it's made, one of them on a border: only blocks in the biome differ from SteelMC's ground,
/// by its uneven border, and the heights stay.
#[test]
fn the_ground_of_a_real_chunk() {
    init_globals();
    let seed = 13579;
    let source = BiomeSourceKind::overworld(seed);
    let grove = REGISTRY.biomes.by_key(&key("example_gems:ruby_grove")).unwrap();
    let id = u16::try_from(grove.id()).unwrap();
    // A chunk that is partly in the grove, at the surface.
    let mut sampler = source.chunk_sampler();
    let mut partly = |cx: i32, cz: i32| {
        let ours = [(0, 0), (3, 0), (0, 3), (3, 3)].iter().filter(|(x, z)| std::ptr::eq(sampler.sample(cx * 4 + x, 18, cz * 4 + z), grove)).count();
        (1..4).contains(&ours)
    };
    let (cx, cz) = (-120..120).flat_map(|x| (-120..120).map(move |z| (x, z))).find(|(x, z)| partly(*x, *z)).expect("a border of a grove");
    let pool = rayon::ThreadPoolBuilder::new().num_threads(1).build().unwrap();
    let generator = OverworldGenerator::new(None, BiomeSourceKind::overworld(seed), seed, &pool);
    let biomes = super::super::biomes().expect("Example Gems has two");
    let near = |q: IVec3| source.chunk_sampler().sample(q.x, q.y, q.z).id() as u16;
    let chunk = empty_proto_chunk((cx, cz), 24, -64, 384);
    generator.create_biomes(&chunk);
    let work = GenerationChunk::<TerrainPhase>::for_test(&chunk);
    generator.fill_from_noise(work, None);
    generator.build_surface(work, &near);
    let before = blocks(&chunk);
    let heights = || (0..256).map(|i| chunk.generation_height_at(HeightmapType::WorldSurfaceWg, i & 15, i >> 4)).collect::<Vec<_>>();
    let high = heights();
    let borders = BORDERS.take().expect("left by the hook on build_surface");
    lay_chunk(biomes, None, borders, work, (cx, cz), &near);
    let after = blocks(&chunk);
    assert_eq!(high, heights());
    let mut changed = 0;
    for (i, (a, b)) in before.iter().zip(&after).enumerate() {
        let pos = BlockPos::new(cx * 16 + (i / 384 / 16) as i32, (i % 384) as i32 - 64, cz * 16 + (i / 384 % 16) as i32);
        if a != b {
            let there = fuzzed_biome_at_block(borders, pos, near);
            // `under` lies below a block of the grove, up to three deep.
            assert!(there == id || (1..=3).any(|up| fuzzed_biome_at_block(borders, BlockPos::new(pos.0.x, pos.0.y + up, pos.0.z), near) == id), "{pos:?}");
            assert!(!b.is_air());
            changed += 1;
        }
    }
    assert!(changed > 0, "chunk {cx} {cz}");
    println!("chunk {cx} {cz}: {changed} blocks changed");
    // Once more gives the same.
    lay_chunk(biomes, None, borders, work, (cx, cz), &near);
    assert_eq!(after, blocks(&chunk));
}

/// What it costs: `cargo test .. -- --ignored --nocapture`.
#[test]
#[ignore = "measures time"]
fn ground_timing() {
    init_globals();
    let biomes = super::super::biomes().unwrap();
    let id = |name: &str| u16::try_from(REGISTRY.biomes.id_from_key(&key(name)).unwrap()).unwrap();
    for (what, biome) in [("a forest", id("minecraft:forest")), ("a grove", id("example_gems:ruby_grove")), ("ruby caves", id("example_gems:ruby_caves"))] {
        let chunk = empty_proto_chunk((0, 0), 24, -64, 384);
        let stone: Vec<_> = (0..130).map(|y| (y, vanilla_blocks::STONE.default_state())).collect();
        for i in 0..256 {
            chunk.sections().write_column_blocks(i & 15, i >> 4, &stone);
        }
        for s in &chunk.sections().sections {
            for i in 0..64 {
                s.write().biomes.set(i & 3, i >> 2 & 3, i >> 4, biome);
            }
        }
        let work = GenerationChunk::<TerrainPhase>::for_test(&chunk);
        lay_chunk(biomes, None, 5, work, (0, 0), &|_| biome);
        let start = std::time::Instant::now();
        for _ in 0..200 {
            lay_chunk(biomes, None, 5, work, (0, 0), &|_| biome);
        }
        println!("{what}: {:.0} µs a chunk", start.elapsed().as_secs_f64() * 1e6 / 200.0);
    }
}
