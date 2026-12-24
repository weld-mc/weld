//! Tests of portals (step9j.md, 9j-6).

use std::io::Read as _;

use glam::DVec3;
use steel_registry::item_stack::ItemStack;
use steel_registry::{vanilla_block_tags, vanilla_items};
use steel_utils::ChunkPos;
use steel_utils::types::Difficulty;

use super::super::tests::{depths, key, made as made_dimensions};
use super::*;
use crate::entity::LivingEntity as _;
use crate::config::{ResolvedDomainConfig, RuntimeConfig};
use crate::inventory::container::Container as _;
use crate::level_data::GameTimeSource;
use crate::mods::weld_api::events::{Events, set_test_events};
use crate::mods::weld_api::hooks::{Hook, ModRef};
use crate::permission::PermissionSubjectIndex;
use crate::player::game_mode::use_item_on;
use crate::test_support::{TestPlayerBuilder, TestWorld, create_test_world_with_time_source, fresh_test_world_in_domain, insert_ready_full_chunk};

const X: &str = "portals";
const BASE: BlockPos = BlockPos::new(4, 64, 4);

/// A main world and Ruby Depths, with land to stand on around the middle, and their server.
struct Two {
    runtime: tokio::runtime::Runtime,
    main: TestWorld,
    deep: TestWorld,
    server: Arc<Server>,
}

fn two(domain: &'static str) -> Two {
    crate::bootstrap::init_globals();
    let main = fresh_test_world_in_domain(domain, "overworld");
    let time = GameTimeSource::Derived(Arc::clone(&main.world.game_time));
    let deep = create_test_world_with_time_source(Identifier::new_static(domain, "example_gems.ruby_depths"), Difficulty::Normal, depths().kind, time);
    WORLDS.write().unwrap_or_else(PoisonError::into_inner).push(InWorld { world: deep.world.key.clone(), dimension: depths() });
    for world in [&main.world, &deep.world] {
        for (x, z) in (-3..=3).flat_map(|x| (-3..=3).map(move |z| (x, z))) {
            insert_ready_full_chunk(world, ChunkPos::new(x, z));
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let keys = vec![main.world.key.clone(), deep.world.key.clone()];
    let config = ResolvedDomainConfig { name: domain.to_owned(), default_world: main.world.key.clone(), worlds: keys };
    let settings = RuntimeConfig { online_mode: false, encryption: false, compression: None, ..RuntimeConfig::default() };
    let server = runtime
        .block_on(crate::server::test_server_with_worlds_and_config(
            domain.to_owned(),
            &[config],
            &[Arc::clone(&main.world), Arc::clone(&deep.world)],
            PermissionSubjectIndex::new(),
            Arc::new(settings),
        ))
        .expect("a test server");
    Two { runtime, main, deep, server }
}

fn ruby() -> &'static Made {
    depths().portal.as_ref().expect("Example Gems' portal")
}

/// A frame around 2 by 3, along x.
fn frame(world: &Arc<World>, of: BlockRef) {
    for (w, h) in (-1..3).flat_map(|w| (-1..4).map(move |h| (w, h))) {
        if !(0..2).contains(&w) || !(0..3).contains(&h) {
            assert!(world.set_block(BASE.offset(w, h, 0), of.default_state(), UpdateFlags::UPDATE_ALL));
        }
    }
}

fn block(world: &World, pos: BlockPos) -> BlockRef {
    world.get_block_state(pos).get_block()
}

fn click(player: &Arc<Player>, world: &Arc<World>, pos: BlockPos, direction: Direction) -> InteractionResult {
    let at = DVec3::new(f64::from(pos.x()) + 0.5, f64::from(pos.y()) + 0.5, f64::from(pos.z()) + 0.5);
    let hit = BlockHitResult { location: at, direction, block_pos: pos, miss: false, inside: false, world_border_hit: false };
    use_item_on(player, world, InteractionHand::MainHand, &hit)
}

#[test]
fn mistakes_in_a_portal_are_named() {
    let mut registry = steel_registry::Registry::new_vanilla();
    let reg = made_dimensions(&mut registry, |reg| {
        let mut add = |name: &str, portal: Portal| {
            reg.dimension(name).land(Land::Overworld).portal(portal).register();
        };
        add("good", Portal::frame("minecraft:quartz_block").lit_with("minecraft:feather"));
        add("same", Portal::frame("minecraft:quartz_block").lit_with("minecraft:feather"));
        add("other", Portal::frame("minecraft:quartz_block").lit_with("#minecraft:boats"));
        add("nether", Portal::frame("minecraft:obsidian"));
        add("wet", Portal::frame("minecraft:water").color(0x1_00_00_00));
        add("typo", Portal::frame("minecraft:quarts_block").lit_with("minecraft:fether"));
    });
    let wrong = [
        ("same", "a frame of \"minecraft:quartz_block\" lit with \"minecraft:feather\" already leads to \"gems:good\""),
        ("nether", "obsidian lit with \"minecraft:flint_and_steel\" is the Nether's portal"),
        ("wet", "\"minecraft:water\" can't be a frame"),
        ("wet", "color: 0x1000000 isn't a colour"),
        ("typo", "there's no block \"minecraft:quarts_block\"; did you mean \"minecraft:quartz_block\"?"),
        ("typo", "there's no item \"minecraft:fether\"; did you mean \"minecraft:feather\"?"),
    ];
    for (name, why) in wrong {
        assert!(reg.errors.iter().any(|e| e.contains(&format!("\"gems:{name}\"")) && e.contains(why)), "{name}: {why} not in {:#?}", reg.errors);
    }
    assert_eq!(reg.errors.len(), wrong.len(), "{:#?}", reg.errors);
    let with: Vec<&str> = reg.out.dimensions.iter().filter(|d| d.portal.is_some()).map(|d| &*d.key.path).collect();
    assert_eq!(with, ["good", "other"]);
    let good = reg.out.dimensions[0].portal.as_ref().unwrap();
    assert_eq!((good.block.key.to_string().as_str(), good.block.has_tag(vanilla_block_tags::BlockTag::FIRE)), ("gems:good_portal", false));
}

/// Lit by its item in a whole frame only, and gone with the frame.
#[test]
fn a_portal_is_lit_and_breaks() {
    let t = two("portals_lit");
    let world = &t.main.world;
    let player = TestPlayerBuilder::new(Arc::clone(world), "Lighter", 9601).server(&t.server).build();
    let gem = REGISTRY.items.by_key(&key("example_gems:ruby")).unwrap();
    let hold = |stack: ItemStack| player.inventory.lock().set_item(0, stack);
    frame(world, ruby().frame);
    let floor = BASE.below();

    hold(ItemStack::with_count(&vanilla_items::STICK, 3));
    let _ = click(&player, world, floor, Direction::Up);
    assert!(world.get_block_state(BASE).is_air(), "a stick doesn't light it");

    let corner = BASE.offset(2, 1, 0);
    assert!(world.set_block(corner, vanilla_blocks::AIR.default_state(), UpdateFlags::UPDATE_ALL));
    hold(ItemStack::with_count(gem, 3));
    let _ = click(&player, world, floor, Direction::Up);
    assert!(world.get_block_state(BASE).is_air(), "a hole in the frame");

    assert!(world.set_block(corner, ruby().frame.default_state(), UpdateFlags::UPDATE_ALL));
    assert_eq!(click(&player, world, floor, Direction::Up), InteractionResult::SuccessServer);
    for (w, h) in (0..2).flat_map(|w| (0..3).map(move |h| (w, h))) {
        assert_eq!(block(world, BASE.offset(w, h, 0)), ruby().block);
    }
    assert_eq!(player.inventory.lock().get_item(0).count, 3, "a gem isn't used up");

    assert!(world.set_block(corner, vanilla_blocks::AIR.default_state(), UpdateFlags::UPDATE_ALL));
    for (w, h) in (0..2).flat_map(|w| (0..3).map(move |h| (w, h))) {
        assert!(world.get_block_state(BASE.offset(w, h, 0)).is_air(), "{w} {h}");
    }
}

/// Where the dimension has no world, nothing is lit.
#[test]
fn a_portal_to_nowhere_isnt_lit() {
    use crate::mods::weld_api::commands::tests::{PLAIN, Test};
    let t = Test::new("portals_nowhere", Vec::new(), &[]).unwrap();
    let world = &t.fixture.world;
    insert_ready_full_chunk(world, ChunkPos::new(0, 0));
    let player = t.join(PLAIN, "Lost");
    frame(world, ruby().frame);
    player.inventory.lock().set_item(0, ItemStack::new(REGISTRY.items.by_key(&key("example_gems:ruby")).unwrap()));
    assert_eq!(click(&player, world, BASE.below(), Direction::Up), InteractionResult::Fail);
    assert!(world.get_block_state(BASE).is_air());
}

/// The journey there builds a portal of the same, the next one finds it, and the way back leads home; a portal of obsidian stays the Nether's.
#[test]
fn a_journey_there_and_back() {
    let t = two("portals_there");
    let (main, deep) = (&t.main.world, &t.deep.world);
    let _in = t.runtime.enter();
    let player = TestPlayerBuilder::new(Arc::clone(main), "Traveller", 9602).server(&t.server).build();
    player.base().set_position_local(DVec3::new(5.0, 64.0, 4.5));
    let who: SharedEntity = Arc::<Player>::clone(&player);
    frame(main, ruby().frame);
    PortalShape::find_empty_portal_shape(main.as_ref(), BASE, &ruby().shape()).unwrap().place_portal_blocks(main);

    let leads = |from: &Arc<World>, at: BlockPos| {
        let (mut to, mut short) = (None, false);
        target(&t.server, &who, from, &at, &(), &0, &true, &mut to);
        near(&t.server, &who, from, &at, &(), &0, &true, &mut short);
        (to.map(|w| w.key.clone()), short)
    };
    assert_eq!(leads(main, BASE), (Some(deep.key.clone()), true));
    assert_eq!(leads(main, BASE.above_n(20)), (None, false), "not in a portal of ours: SteelMC decides");

    let go = |from: &Arc<World>, to: &Arc<World>, entry: BlockPos| nether_portal::calculate_transition(from, to, player.as_ref(), entry, entry, true);
    let there = go(main, deep, BASE).expect("a way");
    assert!(JOURNEY.get().is_none());
    let at = BlockPos::from(there.position);
    assert_eq!(block(deep, at), ruby().block);
    let poi = REGISTRY.poi_types.type_id_for_state(ruby().block.default_state()).unwrap();
    let count = |world: &World| world.poi_storage.lock().get_in_horizontal_square(&|k| k == poi, BASE, 48, OccupationStatus::Any).len();
    assert_eq!((count(main), count(deep)), (6, 6));
    // There's no ground: a floor of the frame's blocks to step out on, and no obsidian anywhere.
    let feet = at.below();
    let around: Vec<BlockRef> = [(0, 1), (0, -1)].map(|(x, z)| block(deep, feet.offset(x, 0, z))).to_vec();
    assert!(around.iter().all(|b| *b == ruby().frame), "{around:?}");

    let again = go(main, deep, BASE).expect("a way");
    assert_eq!((BlockPos::from(again.position), count(deep)), (at, 6), "the same one");
    assert_eq!(leads(deep, at), (Some(main.key.clone()), true));
    let back = go(deep, main, at).expect("a way back");
    assert_eq!((block(main, BlockPos::from(back.position)), count(main)), (ruby().block, 6));

    // Broken while the land was made: still the dimension's.
    assert!(main.set_block(BASE.below(), vanilla_blocks::AIR.default_state(), UpdateFlags::UPDATE_ALL));
    assert!(main.get_block_state(BASE).is_air());
    assert_eq!(portal_of(main, deep, BASE).map(|p| p.block), Some(ruby().block));
    // The Nether's own is left alone, there too.
    let own = BASE.above_n(40);
    let flags = UpdateFlags::UPDATE_CLIENTS | UpdateFlags::UPDATE_KNOWN_SHAPE;
    assert!(deep.set_block(own, vanilla_blocks::NETHER_PORTAL.default_state(), flags));
    assert!(portal_of(deep, main, own).is_none());
    assert_eq!(leads(deep, own), (None, false));
}

/// What players see: a picture that opens, with its models, unless the mod has its own.
#[test]
fn a_portal_has_a_look() {
    let mut registry = steel_registry::Registry::new_vanilla();
    let reg = made_dimensions(&mut registry, |reg| {
        reg.dimension("deep").land(Land::Overworld).portal(Portal::frame("minecraft:quartz_block").color(0xD0_20_40)).register();
    });
    let mut files = BTreeMap::new();
    add_files(&reg.out, &mut files);
    let names: Vec<&str> = files.keys().map(String::as_str).collect();
    let expected = [
        "assets/gems/blockstates/deep_portal.json",
        "assets/gems/models/block/deep_portal_ew.json",
        "assets/gems/models/block/deep_portal_ns.json",
        "assets/gems/textures/block/deep_portal.png",
        "assets/gems/textures/block/deep_portal.png.mcmeta",
    ];
    assert_eq!(names, expected);
    // Every part of the picture is whole.
    let png = &files[expected[3]];
    let mut rest = &png[8..];
    let mut parts = Vec::new();
    while let [a, b, c, d, more @ ..] = rest {
        let len = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
        let (part, after) = more.split_at(len + 4);
        let mut crc = flate2::Crc::new();
        crc.update(part);
        assert_eq!(after[..4], crc.sum().to_be_bytes());
        parts.push((&part[..4], &part[4..]));
        rest = &after[4..];
    }
    let kinds: Vec<&[u8]> = parts.iter().map(|(k, _)| *k).collect();
    assert_eq!(kinds, [b"IHDR", b"PLTE", b"tRNS", b"IDAT", b"IEND"]);
    let mut pixels = Vec::new();
    flate2::read::ZlibDecoder::new(parts[3].1).read_to_end(&mut pixels).unwrap();
    assert_eq!(pixels.len(), 256 * 17);
    assert!(pixels.chunks(17).all(|row| row[0] == 0 && row[1..].iter().all(|p| *p < 64)));
    assert_eq!(parts[1].1.len(), 64 * 3);
    assert!(parts[1].1.chunks(3).all(|c| c[0] > c[2] && c[2] >= c[1]), "red all the way");

    let mut own: BTreeMap<String, Vec<u8>> = BTreeMap::from([(expected[3].to_owned(), b"mine".to_vec())]);
    add_files(&reg.out, &mut own);
    assert_eq!((own[expected[3]].as_slice(), own.contains_key(expected[4])), (&b"mine"[..], false));
}

/// `on_dimension_changed`: once, a tick after, with both names; not for a respawn.
#[test]
fn a_change_of_dimension_is_told() {
    use crate::mods::weld_api::advancements;
    let t = two("portals_event");
    let _in = t.runtime.enter();
    let told = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut events = Events::default();
    let list = Arc::clone(&told);
    events.dimension_changed.push((
        ModRef::of(X),
        Hook::Native(Arc::new(move |ev| {
            ev.tell_player("welcome");
            list.lock().unwrap().push(format!("{} {}", ev.from(), ev.to()));
        })),
    ));
    let _events = set_test_events(events);
    let player = TestPlayerBuilder::new(Arc::clone(&t.main.world), "Mover", 9603).uuid(uuid::Uuid::from_u128(9603)).server(&t.server).build();
    // As when they join.
    advancements::known(&player);
    advancements::tick(&player);
    advancements::tick(&player);
    assert!(told.lock().unwrap().is_empty());
    player.set_world(Arc::clone(&t.deep.world));
    advancements::tick(&player);
    advancements::tick(&player);
    assert_eq!(*told.lock().unwrap(), ["portals_event:overworld example_gems:ruby_depths"]);
    player.set_health(0.0);
    advancements::tick(&player);
    player.set_world(Arc::clone(&t.main.world));
    player.set_health(20.0);
    advancements::tick(&player);
    assert_eq!(told.lock().unwrap().len(), 1, "a respawn isn't a journey");
    advancements::leave(&player);
}
