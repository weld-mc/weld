use super::*;
use crate::mods::weld_api::asking::tests::field;
use crate::mods::weld_api::entities::said_to;

/// Runs a handler with an answer.
pub(in crate::mods::weld_api) fn tell(def: &FoundDef, player: &Player, what: &str, found: Option<&(Pos, String)>) {
    run(def, player, what, found.map(|(at, name)| ((at.x, at.y, at.z), name.parse().unwrap())));
}

/// The same as Example Gems' compass, for a mod no other test switches off.
pub(in crate::mods::weld_api) fn register_test_search(reg: &mut crate::mods::weld_api::Registrar<'_>) {
    reg.owner = "weld_test_search";
    reg.on_found(|ev| match (ev.found_at(), ev.found()) {
        (Some(at), Some(name)) => ev.tell_player(&format!("The nearest {name} is at {}, {}.", at.x, at.z)),
        _ => ev.tell_player(&format!("There's no {} near.", ev.what())),
    });
}

/// Ticks until the player hears an answer.
fn answer(player: &Player) -> Vec<String> {
    for _ in 0..6_000 {
        tick();
        let said = said_to(player);
        if !said.is_empty() {
            return said;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("no answer in half a minute");
}

/// A biome that's there is found, what isn't there is told too, and one is searched at a time.
#[test]
fn a_search_is_answered_once_and_one_at_a_time() {
    // Any test's tick goes on with all searches.
    let _serial = crate::mods::weld_api::package::tests::one_at_a_time();
    let (t, player) = field("weld_search");
    super::super::saved::test_world(&t.world);
    let me = EntityView::of(player.as_ref());
    let compass = ModSearch(defs().iter().position(|d| d.owner.id() == "weld_test_search").unwrap());
    let from = Pos { x: 8, y: 65, z: 8 };
    let w = World { world: &t.world, owner: "weld_test_search", block: None };
    let here = t.world.chunk_map.world_gen_context.generator.noise_biome(2, 16, 2).key.to_string();
    assert!(!w.find_biome(&compass, "minecraft:no_such", from, &me) && !w.find_structure(&compass, "#minecraft:no_such", from, &me));
    assert!(w.find_biome(&compass, &here, from, &me));
    assert!(!w.find_biome(&compass, &here, from, &me), "one at a time");
    assert!(answer(&player)[0].starts_with(&format!("The nearest {here} is at ")));
    // This world makes no villages.
    assert!(w.find_structure(&compass, "#minecraft:village", from, &me));
    assert_eq!(answer(&player), ["There's no #minecraft:village near."]);
    tick();
    assert!(said_to(&player).is_empty());
}

#[test]
fn a_search_ends_with_its_player() {
    // Any test's tick goes on with all searches.
    let _serial = crate::mods::weld_api::package::tests::one_at_a_time();
    let (t, player) = field("weld_search_left");
    let me = EntityView::of(player.as_ref());
    let compass = ModSearch(defs().iter().position(|d| d.owner.id() == "weld_test_search").unwrap());
    let w = World { world: &t.world, owner: "weld_test_search", block: None };
    // Its world isn't a server's here, so the player isn't found.
    assert!(w.find_structure(&compass, "minecraft:stronghold", Pos { x: 8, y: 65, z: 8 }, &me));
    tick();
    assert!(!lock(&SEARCHES).iter().any(|s| s.player == player.gameprofile.id()));
    assert!(said_to(&player).is_empty());
}
